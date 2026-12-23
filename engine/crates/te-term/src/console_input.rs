//! Keyboard and mouse of a Windows console, read record by record.
//!
//! Reading the records directly gives each key an identity that does not change between press and release
//! (the typed character does, with Shift), reports Shift, Ctrl and Alt as keys of their own, and tells
//! when the window loses the focus, so that no key stays stuck down.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_EXTENDED_FLAGS, ENABLE_MOUSE_INPUT, ENABLE_WINDOW_INPUT,
    FOCUS_EVENT, GetConsoleScreenBufferInfo, GetNumberOfConsoleInputEvents, GetStdHandle,
    INPUT_RECORD, KEY_EVENT, KEY_EVENT_RECORD, MOUSE_EVENT, MOUSE_EVENT_RECORD, ReadConsoleInputW,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind, lower};

// Virtual key codes (see "Virtual-Key Codes" in the Windows documentation).
const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_ESCAPE: u16 = 0x1B;
const VK_SPACE: u16 = 0x20;
const VK_PACKET: u16 = 0xE7;

// Bits of the modifier state.
const RIGHT_ALT: u32 = 0x0001;
const LEFT_ALT: u32 = 0x0002;
const RIGHT_CTRL: u32 = 0x0004;
const LEFT_CTRL: u32 = 0x0008;
const SHIFT: u32 = 0x0010;

// Bits of the button state and of the mouse event flags.
const BUTTONS: [(u32, MouseButton); 3] = [
    (0x0001, MouseButton::Left),
    (0x0002, MouseButton::Right),
    (0x0004, MouseButton::Middle),
];
const MOUSE_MOVED: u32 = 0x0001;
const MOUSE_WHEELED: u32 = 0x0004;
const MOUSE_HWHEELED: u32 = 0x0008;

/// Turns console records into events. It remembers what is held down.
#[derive(Default)]
struct Translator {
    /// Identity each held virtual key was pressed with.
    held: HashMap<u16, Key>,
    /// Mouse buttons held down.
    buttons: u32,
    /// First half of a character outside the basic plane.
    surrogate: Option<u16>,
}

/// The key that a virtual key code and its typed character stand for.
fn identify(vk: u16, typed: Option<char>) -> Key {
    match vk {
        VK_BACK => Key::Backspace,
        VK_TAB => Key::Tab,
        VK_RETURN => Key::Enter,
        VK_SHIFT | 0xA0 | 0xA1 => Key::Shift,
        VK_CONTROL | 0xA2 | 0xA3 => Key::Ctrl,
        VK_MENU | 0xA4 | 0xA5 => Key::Alt,
        VK_ESCAPE => Key::Esc,
        VK_SPACE => Key::Char(' '),
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x23 => Key::End,
        0x24 => Key::Home,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x2D => Key::Insert,
        0x2E => Key::Delete,
        // Digits and letters of the main block, then the numeric pad.
        0x30..=0x39 => Key::Char(char::from(vk as u8)),
        0x41..=0x5A => Key::Char(char::from(vk as u8).to_ascii_lowercase()),
        0x60..=0x69 => Key::Char(char::from(b'0' + (vk - 0x60) as u8)),
        0x70..=0x87 => Key::F((vk - 0x6F) as u8),
        // Punctuation depends on the layout: the character says which key it is.
        _ => typed.map_or(Key::Other, |c| Key::Char(lower(c))),
    }
}

impl Translator {
    fn key(&mut self, record: &KeyEventRecord, out: &mut VecDeque<Event>) {
        let KeyEventRecord {
            down,
            vk,
            unit,
            state,
        } = *record;
        // A character outside the basic plane arrives as two records.
        let typed = match unit {
            0xD800..=0xDBFF => {
                if down {
                    self.surrogate = Some(unit);
                }
                return;
            }
            0xDC00..=0xDFFF => {
                if !down {
                    return;
                }
                self.surrogate
                    .take()
                    .and_then(|high| char::decode_utf16([high, unit]).next().and_then(Result::ok))
            }
            _ => char::from_u32(u32::from(unit)),
        }
        .filter(|c| !c.is_control());

        // AltGr arrives as Ctrl + right Alt: what it types is not a shortcut.
        let alt_gr = state & RIGHT_ALT != 0 && state & LEFT_CTRL != 0 && typed.is_some();
        let ctrl = state & (LEFT_CTRL | RIGHT_CTRL) != 0 && !alt_gr;
        let alt = state & (LEFT_ALT | RIGHT_ALT) != 0 && !alt_gr;
        let shift = state & SHIFT != 0;

        // Releasing Alt after typing a code on the numeric pad delivers the character.
        let alt_code = vk == VK_MENU && !down && typed.is_some();

        // Pasted and composed text comes with no key of its own: each character stands alone.
        let tracked = vk != 0 && vk != VK_PACKET;
        let (key, kind) = if down {
            match self.held.get(&vk) {
                Some(&key) => (key, KeyKind::Repeat),
                None => {
                    let key = identify(vk, typed);
                    if tracked {
                        self.held.insert(vk, key);
                    }
                    (key, KeyKind::Press)
                }
            }
        } else {
            let key = self.held.remove(&vk).unwrap_or_else(|| identify(vk, typed));
            (key, KeyKind::Release)
        };
        let modifier = matches!(key, Key::Shift | Key::Ctrl | Key::Alt);
        let text = typed.filter(|_| down && !modifier && !ctrl);
        out.push_back(Event::Key(KeyEvent {
            key,
            ctrl,
            alt,
            shift,
            kind,
            text,
        }));
        if alt_code {
            out.push_back(Event::Key(KeyEvent {
                key: Key::Other,
                ctrl: false,
                alt: false,
                shift,
                kind: KeyKind::Press,
                text: typed,
            }));
        }
    }

    fn mouse(&mut self, record: &MouseRecord, out: &mut VecDeque<Event>) {
        let MouseRecord {
            col,
            row,
            buttons,
            flags,
        } = *record;
        let mut push = |kind| out.push_back(Event::Mouse(MouseEvent { col, row, kind }));
        // The high half of the button state says which way the wheel turned.
        let turn = (buttons >> 16) as u16 as i16;
        if flags & MOUSE_WHEELED != 0 {
            push(if turn > 0 {
                MouseKind::WheelUp
            } else {
                MouseKind::WheelDown
            });
            return;
        }
        if flags & MOUSE_HWHEELED != 0 {
            push(if turn > 0 {
                MouseKind::WheelRight
            } else {
                MouseKind::WheelLeft
            });
            return;
        }
        if flags & MOUSE_MOVED != 0 {
            push(MouseKind::Moved);
        }
        for (bit, button) in BUTTONS {
            match (self.buttons & bit != 0, buttons & bit != 0) {
                (false, true) => push(MouseKind::Down(button)),
                (true, false) => push(MouseKind::Up(button)),
                _ => {}
            }
        }
        self.buttons = buttons & 0xFFFF;
    }

    /// The window lost the focus: releases that happen elsewhere will not be reported.
    fn forget(&mut self) {
        self.held.clear();
        self.buttons = 0;
    }
}

/// The parts of a key record that are used.
#[derive(Debug, Clone, Copy)]
struct KeyEventRecord {
    down: bool,
    vk: u16,
    unit: u16,
    state: u32,
}

/// The parts of a mouse record that are used, with the position relative to the window.
#[derive(Debug, Clone, Copy)]
struct MouseRecord {
    col: u16,
    row: u16,
    buttons: u32,
    flags: u32,
}

/// The console input, set up for games. `console::restore_input_mode` puts the previous mode back.
pub(crate) struct ConsoleInput {
    handle: HANDLE,
    translator: Translator,
    pending: VecDeque<Event>,
}

/// Top left cell of the visible window inside the screen buffer.
fn window_origin() -> (i16, i16, u16, u16) {
    // SAFETY: the structure is plain data, filled by the call.
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid place for the result.
    let ok = unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) };
    if ok == 0 {
        return (0, 0, 80, 25);
    }
    let window = info.srWindow;
    let side = |from: i16, to: i16| u16::try_from(to - from + 1).unwrap_or(1);
    (
        window.Left,
        window.Top,
        side(window.Left, window.Right),
        side(window.Top, window.Bottom),
    )
}

impl ConsoleInput {
    /// Takes over the console input, with mouse and resize events. Fails if stdin is not a console.
    /// Call it after raw mode is on.
    pub(crate) fn open(mouse: bool) -> io::Result<Self> {
        // SAFETY: no pointers involved; an invalid handle is rejected by the next call.
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        // Extended flags without quick edit: otherwise selecting with the mouse freezes the output.
        let mut mode = ENABLE_EXTENDED_FLAGS | ENABLE_WINDOW_INPUT;
        if mouse {
            mode |= ENABLE_MOUSE_INPUT;
        }
        // SAFETY: valid console handle and mode bits.
        if unsafe { SetConsoleMode(handle, mode) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            handle,
            translator: Translator::default(),
            pending: VecDeque::new(),
        })
    }

    /// The next event, waiting up to `timeout` for one.
    pub(crate) fn poll(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        let start = Instant::now();
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Ok(Some(event));
            }
            let left = timeout.saturating_sub(start.elapsed());
            let ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX - 1);
            // SAFETY: waiting on a valid handle.
            match unsafe { WaitForSingleObject(self.handle, ms) } {
                WAIT_OBJECT_0 => self.read()?,
                WAIT_FAILED => return Err(io::Error::last_os_error()),
                _ => return Ok(None),
            }
            if self.pending.is_empty() && left.is_zero() {
                return Ok(None);
            }
        }
    }

    /// Reads the records that are waiting and translates them.
    fn read(&mut self) -> io::Result<()> {
        let mut available = 0;
        // SAFETY: `available` is a valid place for the result.
        if unsafe { GetNumberOfConsoleInputEvents(self.handle, &mut available) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if available == 0 {
            return Ok(());
        }
        // SAFETY: the record is plain data.
        let mut records: [INPUT_RECORD; 64] = unsafe { std::mem::zeroed() };
        let mut read = 0;
        // SAFETY: the buffer holds as many records as the length passed, and `read` is valid.
        let ok = unsafe {
            ReadConsoleInputW(
                self.handle,
                records.as_mut_ptr(),
                records.len() as u32,
                &mut read,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        for record in records.iter().take(read as usize) {
            self.record(record);
        }
        Ok(())
    }

    fn record(&mut self, record: &INPUT_RECORD) {
        match u32::from(record.EventType) {
            KEY_EVENT => {
                // SAFETY: the event type says which member of the union was written.
                let key: KEY_EVENT_RECORD = unsafe { record.Event.KeyEvent };
                let record = KeyEventRecord {
                    down: key.bKeyDown != 0,
                    vk: key.wVirtualKeyCode,
                    // SAFETY: both members of the character union are plain integers.
                    unit: unsafe { key.uChar.UnicodeChar },
                    state: key.dwControlKeyState,
                };
                self.translator.key(&record, &mut self.pending);
            }
            MOUSE_EVENT => {
                // SAFETY: the event type says which member of the union was written.
                let mouse: MOUSE_EVENT_RECORD = unsafe { record.Event.MouseEvent };
                let (left, top, _, _) = window_origin();
                let cell = |v: i16| u16::try_from(v).unwrap_or(0);
                let record = MouseRecord {
                    col: cell(mouse.dwMousePosition.X - left),
                    row: cell(mouse.dwMousePosition.Y - top),
                    buttons: mouse.dwButtonState,
                    flags: mouse.dwEventFlags,
                };
                self.translator.mouse(&record, &mut self.pending);
            }
            WINDOW_BUFFER_SIZE_EVENT => {
                // The record holds the buffer size; what is visible is the window.
                let (_, _, cols, rows) = window_origin();
                self.pending.push_back(Event::Resize { cols, rows });
            }
            FOCUS_EVENT => {
                // SAFETY: the event type says which member of the union was written.
                let focused = unsafe { record.Event.FocusEvent }.bSetFocus != 0;
                if focused {
                    self.pending.push_back(Event::FocusGained);
                } else {
                    self.translator.forget();
                    self.pending.push_back(Event::FocusLost);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(records: &[(bool, u16, char, u32)]) -> Vec<KeyEvent> {
        let mut translator = Translator::default();
        let mut out = VecDeque::new();
        for &(down, vk, c, state) in records {
            let record = KeyEventRecord {
                down,
                vk,
                unit: c as u16,
                state,
            };
            translator.key(&record, &mut out);
        }
        out.into_iter()
            .map(|e| match e {
                Event::Key(k) => k,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_key_keeps_its_identity_when_shift_changes_what_it_types() {
        let got = keys(&[
            (true, 0x57, 'w', 0),
            (true, VK_SHIFT, '\0', SHIFT),
            (true, 0x57, 'W', SHIFT),
            (false, 0x57, 'W', SHIFT),
        ]);
        assert_eq!(got[0].key, Key::Char('w'));
        assert_eq!((got[0].kind, got[0].text), (KeyKind::Press, Some('w')));
        assert_eq!(got[1].key, Key::Shift);
        assert_eq!(got[1].text, None);
        assert_eq!((got[2].key, got[2].kind), (Key::Char('w'), KeyKind::Repeat));
        assert_eq!(got[2].text, Some('W'));
        assert_eq!(
            (got[3].key, got[3].kind),
            (Key::Char('w'), KeyKind::Release)
        );
        assert_eq!(got[3].text, None);
    }

    #[test]
    fn ctrl_c_and_alt_gr() {
        let got = keys(&[(true, 0x43, '\u{3}', LEFT_CTRL)]);
        assert!(got[0].is_ctrl_c());
        assert_eq!(got[0].text, None);
        // AltGr + 2 types @ on a Spanish keyboard: it is text, not a shortcut.
        let got = keys(&[(true, 0x32, '@', RIGHT_ALT | LEFT_CTRL)]);
        assert_eq!(got[0].key, Key::Char('2'));
        assert_eq!(got[0].text, Some('@'));
        assert!(!got[0].ctrl && !got[0].alt);
    }

    #[test]
    fn special_keys_and_punctuation() {
        let got = keys(&[
            (true, VK_SPACE, ' ', 0),
            (true, 0x25, '\0', 0),
            (true, 0x74, '\0', 0),
            (true, 0xBA, 'Ñ', SHIFT),
            (true, 0x63, '3', 0),
        ]);
        let found: Vec<Key> = got.iter().map(|k| k.key).collect();
        assert_eq!(
            found,
            [
                Key::Char(' '),
                Key::Left,
                Key::F(5),
                Key::Char('ñ'),
                Key::Char('3')
            ]
        );
    }

    #[test]
    fn characters_outside_the_basic_plane_arrive_in_two_halves() {
        let mut translator = Translator::default();
        let mut out = VecDeque::new();
        for unit in [0xD83D, 0xDE00] {
            let record = KeyEventRecord {
                down: true,
                vk: 0,
                unit,
                state: 0,
            };
            translator.key(&record, &mut out);
        }
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Event::Key(k) if k.text == Some('😀')));
    }

    #[test]
    fn mouse_buttons_wheel_and_movement() {
        let mut translator = Translator::default();
        let mut out = VecDeque::new();
        let mut send = |buttons: u32, flags: u32| {
            let record = MouseRecord {
                col: 3,
                row: 2,
                buttons,
                flags,
            };
            translator.mouse(&record, &mut out);
        };
        send(1, 0);
        send(1, MOUSE_MOVED);
        send(0, 0);
        send(0x0078_0000, MOUSE_WHEELED);
        send(0xFF88_0000, MOUSE_WHEELED);
        let kinds: Vec<MouseKind> = out
            .iter()
            .map(|e| match e {
                Event::Mouse(m) => m.kind,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                MouseKind::Down(MouseButton::Left),
                MouseKind::Moved,
                MouseKind::Up(MouseButton::Left),
                MouseKind::WheelUp,
                MouseKind::WheelDown
            ]
        );
    }
}
