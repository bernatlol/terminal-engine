//! Input (`docs/API.md` §5): keys, the action map, the mouse, typed text and the events that nodes get.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use te_input::{Binding, Gamepads, Input, PadAxis, PadButton};
use te_term::{Backend, Event, Key, KeyKind, MouseButton, MouseKind};

use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.key_down", Group::Base),
    ("te.key_pressed", Group::Base),
    ("te.key_released", Group::Base),
    ("te.axis", Group::Base),
    ("te.bind", Group::Base),
    ("te.action_down", Group::Base),
    ("te.action_pressed", Group::Base),
    ("te.action_released", Group::Base),
    ("te.mouse", Group::Base),
    ("te.mouse.x", Group::Base),
    ("te.mouse.y", Group::Base),
    ("te.mouse.col", Group::Base),
    ("te.mouse.row", Group::Base),
    ("te.mouse.dx", Group::Base),
    ("te.mouse.dy", Group::Base),
    ("te.mouse.wheel", Group::Base),
    ("te.mouse.down", Group::Base),
    ("te.mouse.pressed", Group::Base),
    ("te.mouse.released", Group::Base),
    ("te.mouse.capture", Group::Base),
    ("te.gamepads", Group::Base),
    ("Gamepad.axis", Group::Base),
    ("Gamepad.down", Group::Base),
    ("Gamepad.rumble", Group::Base),
    ("te.text_input", Group::Base),
    ("te.clipboard", Group::Base),
    ("te.clipboard.get", Group::Base),
    ("te.clipboard.set", Group::Base),
    ("Event.type", Group::Base),
    ("Event.key", Group::Base),
    ("Event.pressed", Group::Base),
    ("Event.x", Group::Base),
    ("Event.y", Group::Base),
    ("Event.col", Group::Base),
    ("Event.row", Group::Base),
    ("Event.button", Group::Base),
    ("Event.wheel", Group::Base),
    ("Event.text", Group::Base),
    ("Event.consume", Group::Base),
];

/// The input of a run.
#[derive(Default)]
pub(crate) struct State {
    pub input: Input,
    /// Events for the nodes, not yet delivered.
    pub events: Vec<Rc<InputEvent>>,
    /// Names that `bind` has been called with, bound to something or not.
    actions: HashSet<String>,
    /// Listening to gamepads, from the first time a program asks about one.
    pads: Option<Gamepads>,
    /// What `te.clipboard.set` was last given.
    clipboard: String,
}

/// What an [`InputEvent`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// A key went down, repeated or went up.
    Key,
    /// A mouse button or movement.
    Mouse,
    /// The wheel.
    Wheel,
    /// A character was typed.
    Text,
    /// The screen changed size.
    Resize,
    /// Text was pasted.
    Paste,
}

impl EventKind {
    /// `ev.type`.
    pub fn name(self) -> &'static str {
        match self {
            EventKind::Key => "key",
            EventKind::Mouse => "mouse",
            EventKind::Wheel => "wheel",
            EventKind::Text => "text",
            EventKind::Resize => "resize",
            EventKind::Paste => "paste",
        }
    }
}

/// The event of a node's `input(ev)`. The fields that do not apply to its type are `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct InputEvent {
    /// `ev.type`.
    pub kind: EventKind,
    /// `ev.key`: the name of the key.
    pub key: Option<String>,
    /// `ev.pressed`: `True` when a key or button goes down (or a key repeats), `False` when it goes
    /// up.
    pub pressed: Option<bool>,
    /// The key event is an automatic repeat. Not part of the script's event.
    pub repeat: bool,
    /// `ev.button`: `"left"`, `"right"` or `"middle"`.
    pub button: Option<&'static str>,
    /// `ev.x`, `ev.y`: the mouse, in pixels.
    pub x: Option<f64>,
    /// See [`InputEvent::x`].
    pub y: Option<f64>,
    /// `ev.col`, `ev.row`: the mouse, in cells. For a resize, the new size.
    pub col: Option<u16>,
    /// See [`InputEvent::col`].
    pub row: Option<u16>,
    /// `ev.wheel`: 1 away from the user, -1 towards.
    pub wheel: Option<i64>,
    /// `ev.text`: the character typed, or the text pasted.
    pub text: Option<String>,
    consumed: Cell<bool>,
}

impl InputEvent {
    fn new(kind: EventKind) -> Self {
        InputEvent {
            kind,
            key: None,
            pressed: None,
            repeat: false,
            button: None,
            x: None,
            y: None,
            col: None,
            row: None,
            wheel: None,
            text: None,
            consumed: Cell::new(false),
        }
    }

    /// `ev.consume()`: no other node gets the event. Polling the keys is not affected.
    pub fn consume(&self) {
        self.consumed.set(true);
    }

    /// Whether it was consumed.
    pub fn consumed(&self) -> bool {
        self.consumed.get()
    }

    /// The events that nodes get for a terminal event, with the mouse in pixels of `cell` pixels per
    /// cell.
    fn of(event: &Event, cell: (u32, u32)) -> Vec<InputEvent> {
        match event {
            Event::Key(k) => {
                let mut key = InputEvent::new(EventKind::Key);
                key.key = Some(k.key.name());
                key.pressed = Some(k.kind != KeyKind::Release);
                key.repeat = k.kind == KeyKind::Repeat;
                let typed = k
                    .text
                    .filter(|c| k.kind != KeyKind::Release && !c.is_control());
                let mut events = vec![key];
                if let Some(c) = typed {
                    let mut text = InputEvent::new(EventKind::Text);
                    text.text = Some(c.to_string());
                    events.push(text);
                }
                events
            }
            Event::Mouse(m) => {
                let wheel = match m.kind {
                    MouseKind::WheelUp => Some(1),
                    MouseKind::WheelDown => Some(-1),
                    _ => None,
                };
                let mut out = InputEvent::new(match wheel {
                    Some(_) => EventKind::Wheel,
                    None => EventKind::Mouse,
                });
                out.wheel = wheel;
                (out.button, out.pressed) = match m.kind {
                    MouseKind::Down(b) => (Some(button_name(b)), Some(true)),
                    MouseKind::Up(b) => (Some(button_name(b)), Some(false)),
                    _ => (None, None),
                };
                (out.col, out.row) = (Some(m.col), Some(m.row));
                let center =
                    |at: u16, side: u32| f64::from(at) * f64::from(side) + f64::from(side) / 2.0;
                (out.x, out.y) = (Some(center(m.col, cell.0)), Some(center(m.row, cell.1)));
                vec![out]
            }
            Event::Resize { cols, rows } => {
                let mut out = InputEvent::new(EventKind::Resize);
                (out.col, out.row) = (Some(*cols), Some(*rows));
                vec![out]
            }
            Event::FocusGained | Event::FocusLost => Vec::new(),
            Event::Paste(pasted) => {
                let mut out = InputEvent::new(EventKind::Paste);
                out.text = Some(pasted.to_string());
                vec![out]
            }
        }
    }
}

fn button_name(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
    }
}

/// Takes an event of the terminal in: the state that is polled, and the events for nodes.
pub(crate) fn handle(shared: &Shared, event: &Event, now: Instant) {
    shared.with(|e| {
        let cell = e.screen.screen.cell_pixels();
        e.input.input.set_cell_pixels(cell);
        e.input.input.handle(event, now);
        let new = InputEvent::of(event, cell).into_iter().map(Rc::new);
        e.input.events.extend(new);
    });
}

/// Once per frame, before the steps: what happened on the gamepads.
pub(crate) fn frame(shared: &Shared) {
    shared.with(|e| {
        // A headless window after pads were opened does not hear them.
        if e.session.headless {
            return;
        }
        let state = &mut e.input;
        if let Some(pads) = &mut state.pads {
            pads.poll(&mut state.input);
        }
    });
}

/// Starts listening to gamepads, the first time the program asks about one. Headless runs have none,
/// so that they are the same on every machine.
fn listen(shared: &Shared) {
    shared.with(|e| {
        let headless = e.options.headless || e.session.headless;
        if !headless && e.input.pads.is_none() {
            let mut pads = Gamepads::open();
            pads.poll(&mut e.input.input);
            e.input.pads = Some(pads);
        }
    });
}

/// Whether one of these names is a button or a stick of a gamepad.
fn names_a_pad<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    names.into_iter().any(|name| name.starts_with("pad:"))
}

/// The events not yet given to nodes.
pub(crate) fn take_events(shared: &Shared) -> Vec<Rc<InputEvent>> {
    shared.with(|e| std::mem::take(&mut e.input.events))
}

/// Ends a logic step: "pressed", "released", the wheel, the movement and the typed text start over.
pub(crate) fn advance(shared: &Shared) {
    shared.with(|e| e.input.input.advance());
}

/// Before the drawing callbacks: "pressed" and the like are now since the last drawn frame.
pub(crate) fn begin_draw(shared: &Shared) {
    shared.with(|e| e.input.input.begin_frame_view());
}

/// After them.
pub(crate) fn end_draw(shared: &Shared) {
    shared.with(|e| e.input.input.end_frame_view());
}

/// Lets go of everything and forgets what happened, for a step and for a frame.
pub(crate) fn forget(input: &mut Input) {
    input.release_all();
    input.advance();
    input.begin_frame_view();
    input.end_frame_view();
}

/// Without release events a key is let go when it stops repeating. Once per frame of real time.
pub(crate) fn expire(shared: &Shared, now: Instant) {
    shared.with(|e| e.input.input.expire(now));
}

fn key(function: &str, name: &str) -> ApiResult<Key> {
    Key::from_name(name)
        .ok_or_else(|| ApiError::value(format!("{function}: unknown key: {name:?}")))
}

/// `te.key_down(k)`.
pub fn key_down(shared: &Shared, name: &str) -> ApiResult<bool> {
    let key = key("te.key_down", name)?;
    Ok(shared.with(|e| e.input.input.key_down(key)))
}

/// `te.key_pressed(k)`: it went down since the last step.
pub fn key_pressed(shared: &Shared, name: &str) -> ApiResult<bool> {
    let key = key("te.key_pressed", name)?;
    Ok(shared.with(|e| e.input.input.key_pressed(key)))
}

/// `te.key_released(k)`.
pub fn key_released(shared: &Shared, name: &str) -> ApiResult<bool> {
    let key = key("te.key_released", name)?;
    Ok(shared.with(|e| e.input.input.key_released(key)))
}

/// `te.axis(neg, pos)`: -1, 0 or 1, or in between with a stick. Each name is an action, or a key or
/// button.
pub fn axis(shared: &Shared, negative: &str, positive: &str) -> ApiResult<f64> {
    if names_a_pad([negative, positive]) {
        listen(shared);
    }
    shared.with(|e| {
        for name in [negative, positive] {
            if !e.input.actions.contains(name) && Binding::parse(name).is_err() {
                return Err(ApiError::value(format!(
                    "te.axis: unknown key or action: {name:?}"
                )));
            }
        }
        Ok(f64::from(e.input.input.axis(negative, positive)))
    })
}

/// `te.bind(action, keys)`: keys as in `"space"`, `"mouse:left"`, `"pad:a"`, `"pad:lx+"`. It replaces
/// what the action had; no keys unbinds it.
pub fn bind(shared: &Shared, action: &str, keys: &[String]) -> ApiResult<()> {
    let names: Vec<&str> = keys.iter().map(String::as_str).collect();
    let wrong = |error| ApiError::value(format!("te.bind: {error}"));
    // A module body that a reload runs again only says what it wants bound, once it is checked.
    if crate::ledger::reloading(shared) {
        te_input::ActionMap::default()
            .bind_in("", action, &names)
            .map_err(wrong)?;
        note_binding(shared, action, keys);
        return Ok(());
    }
    note_binding(shared, action, keys);
    if names_a_pad(names.iter().copied()) {
        listen(shared);
    }
    shared.with(|e| {
        e.input.input.bind(action, &names).map_err(wrong)?;
        e.input.actions.insert(action.to_string());
        Ok(())
    })
}

fn note_binding(shared: &Shared, action: &str, keys: &[String]) {
    crate::ledger::note(shared, || crate::ledger::Entry::Binding {
        action: action.to_string(),
        keys: keys.to_vec(),
    });
}

/// `te.action_down(a)`; an action that was never bound is not down.
pub fn action_down(shared: &Shared, action: &str) -> bool {
    shared.with(|e| e.input.input.action_down(action))
}

/// `te.action_pressed(a)`.
pub fn action_pressed(shared: &Shared, action: &str) -> bool {
    shared.with(|e| e.input.input.action_pressed(action))
}

/// `te.action_released(a)`.
pub fn action_released(shared: &Shared, action: &str) -> bool {
    shared.with(|e| e.input.input.action_released(action))
}

/// `te.text_input()`: what was typed since the last step.
pub fn text_input(shared: &Shared) -> String {
    shared.with(|e| e.input.input.text().to_string())
}

/// What `te.mouse` reads.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MouseView {
    /// Position in pixels of the drawing mode.
    pub x: f64,
    /// See [`MouseView::x`].
    pub y: f64,
    /// Position in cells.
    pub col: u16,
    /// See [`MouseView::col`].
    pub row: u16,
    /// Movement in pixels since the last step.
    pub dx: f64,
    /// See [`MouseView::dx`].
    pub dy: f64,
    /// Wheel steps since the last step.
    pub wheel: i64,
}

/// `te.mouse`.
pub fn mouse(shared: &Shared) -> MouseView {
    shared.with(|e| {
        let m = e.input.input.mouse();
        MouseView {
            x: f64::from(m.x),
            y: f64::from(m.y),
            col: m.col,
            row: m.row,
            dx: f64::from(m.dx),
            dy: f64::from(m.dy),
            wheel: i64::from(m.wheel),
        }
    })
}

fn button(function: &str, name: &str) -> ApiResult<MouseButton> {
    match name {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        _ => Err(ApiError::value(format!(
            "{function}: a mouse button is \"left\", \"right\" or \"middle\", not {name:?}"
        ))),
    }
}

/// `te.mouse.down(b)`.
pub fn mouse_down(shared: &Shared, name: &str) -> ApiResult<bool> {
    let button = button("te.mouse.down", name)?;
    Ok(shared.with(|e| e.input.input.mouse().down(button)))
}

/// `te.mouse.pressed(b)`.
pub fn mouse_pressed(shared: &Shared, name: &str) -> ApiResult<bool> {
    let button = button("te.mouse.pressed", name)?;
    Ok(shared.with(|e| e.input.input.mouse().pressed(button)))
}

/// `te.mouse.released(b)`.
pub fn mouse_released(shared: &Shared, name: &str) -> ApiResult<bool> {
    let button = button("te.mouse.released", name)?;
    Ok(shared.with(|e| e.input.input.mouse().released(button)))
}

/// `te.mouse.capture(b)`: relative mouse, which no supported terminal gives; `False`.
pub fn mouse_capture(_shared: &Shared, _capture: bool) -> bool {
    false
}

/// Stick movement smaller than this reads as none, as for `te.axis`.
const DEAD_ZONE: f64 = 0.2;

/// `te.gamepads()`: how many pads the list has. Every connected gamepad drives one, so it is 0 or 1.
/// Headless runs have none.
pub fn gamepads(shared: &Shared) -> usize {
    listen(shared);
    shared.with(|e| {
        let headless = e.options.headless || e.session.headless;
        let connected = e.input.pads.as_ref().map_or(0, Gamepads::connected);
        usize::from(!headless && connected > 0)
    })
}

fn pad_button(name: &str) -> ApiResult<PadButton> {
    let full = name.strip_prefix("pad:").unwrap_or(name);
    match Binding::parse(&format!("pad:{full}")) {
        Ok(Binding::Pad(button)) => Ok(button),
        _ => Err(ApiError::value(format!(
            "Gamepad.down: unknown button: {name:?}"
        ))),
    }
}

fn pad_axis(name: &str) -> ApiResult<PadAxis> {
    let full = name.strip_prefix("pad:").unwrap_or(name);
    match Binding::parse(&format!("pad:{full}+")) {
        Ok(Binding::Stick(axis, _)) => Ok(axis),
        _ => Err(ApiError::value(format!(
            "Gamepad.axis: an axis is \"lx\", \"ly\", \"rx\" or \"ry\", not {name:?}"
        ))),
    }
}

/// `Gamepad.axis(name)`: where a stick is, from -1 to 1 (`"lx"`, `"ly"`, `"rx"`, `"ry"`).
pub fn gamepad_axis(shared: &Shared, name: &str) -> ApiResult<f64> {
    let axis = pad_axis(name)?;
    let value = shared.with(|e| f64::from(e.input.input.pad_value(axis)));
    Ok(if value.abs() > DEAD_ZONE { value } else { 0.0 })
}

/// `Gamepad.down(button)`: `"a"`, `"b"`, `"x"`, `"y"`, `"lb"`, `"rb"`, `"lt"`, `"rt"`, `"back"`,
/// `"start"`, `"ls"`, `"rs"`, `"up"`, `"down"`, `"left"` or `"right"`.
pub fn gamepad_down(shared: &Shared, name: &str) -> ApiResult<bool> {
    let button = pad_button(name)?;
    Ok(shared.with(|e| e.input.input.pad_down(button)))
}

/// `Gamepad.rumble(...)`: no gamepad is made to shake yet, so it does nothing.
pub fn gamepad_rumble(_shared: &Shared) {}

/// Longest text that is sent to the terminal's clipboard; terminals refuse long ones anyway.
const MOST_SENT: usize = 1 << 20;

/// `te.clipboard.get()`: what the program last set. The system's clipboard is not read.
pub fn clipboard_get(shared: &Shared) -> String {
    shared.with(|e| e.input.clipboard.clone())
}

/// `te.clipboard.set(s)`: kept for `get` and, while a window is open, sent to the terminal (OSC 52),
/// which puts it on the system's clipboard if it allows that.
pub fn clipboard_set(shared: &Shared, text: &str) {
    if shared.with(|e| e.ledger.discards_writes()) {
        return;
    }
    let old = shared.with(|e| std::mem::replace(&mut e.input.clipboard, text.to_string()));
    drop(old);
    if text.len() > MOST_SENT {
        tracing::warn!("the text is too long for the terminal's clipboard");
        return;
    }
    if let Some(mut terminal) = crate::session::backend(shared) {
        let sequence = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
        if let Err(error) = terminal.present(sequence.into_bytes()) {
            tracing::warn!("the clipboard could not be set: {error}");
        }
    }
}

/// Base64 with padding, as OSC 52 takes it.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = byte(0) << 16 | byte(1) << 8 | byte(2);
        for digit in 0..4 {
            if digit <= chunk.len() {
                out.push(char::from(DIGITS[(n >> (18 - 6 * digit) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Launch;
    use crate::error::ErrorKind;
    use crate::project::Project;

    #[test]
    fn a_paste_is_one_event_of_its_own_and_typed_text() {
        let events = InputEvent::of(&Event::Paste("a\tb\nc".into()), (1, 1));
        let [paste] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(
            (
                paste.kind.name(),
                paste.text.as_deref(),
                paste.key.as_deref()
            ),
            ("paste", Some("a\tb\nc"), None)
        );
        let shared = Shared::new(Launch::headless(Project::bare(".")));
        handle(
            &shared,
            &Event::Paste("a\tb\nc\u{1b}".into()),
            Instant::now(),
        );
        assert_eq!(text_input(&shared), "a b c");
        assert!(!key_down(&shared, "tab").unwrap() && !key_pressed(&shared, "enter").unwrap());
    }

    #[test]
    fn base64_as_the_standard_writes_it() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }

    #[test]
    fn the_pad_is_read_and_drives_actions() {
        let shared = Shared::new(Launch::headless(Project::bare(".")));
        assert_eq!(gamepads(&shared), 0);
        bind(&shared, "jump", &["pad:a".to_string()]).unwrap();
        bind(&shared, "go", &["pad:lx+".to_string()]).unwrap();
        bind(&shared, "back", &["pad:lx-".to_string()]).unwrap();
        assert!(!gamepad_down(&shared, "a").unwrap());
        // As a gamepad would.
        shared.with(|e| {
            e.input.input.pad_button(PadButton::A, true);
            e.input.input.pad_axis(PadAxis::LeftX, 0.5);
            e.input.input.pad_axis(PadAxis::LeftY, 0.1);
        });
        frame(&shared);
        assert!(gamepad_down(&shared, "a").unwrap() && gamepad_down(&shared, "pad:a").unwrap());
        assert!(!gamepad_down(&shared, "b").unwrap());
        assert_eq!(gamepad_axis(&shared, "lx").unwrap(), 0.5);
        assert_eq!(gamepad_axis(&shared, "ly").unwrap(), 0.0, "the dead zone");
        assert_eq!(gamepad_axis(&shared, "pad:rx").unwrap(), 0.0);
        assert!(action_down(&shared, "jump") && action_pressed(&shared, "jump"));
        assert_eq!(axis(&shared, "back", "go").unwrap(), 0.5);
        assert_eq!(axis(&shared, "pad:lx-", "pad:lx+").unwrap(), 0.5);
        gamepad_rumble(&shared);
        for wrong in ["", "z", "lx+", "lx"] {
            assert_eq!(
                gamepad_down(&shared, wrong).unwrap_err().kind,
                ErrorKind::Value
            );
        }
        for wrong in ["", "a", "lz", "lx+"] {
            assert_eq!(
                gamepad_axis(&shared, wrong).unwrap_err().kind,
                ErrorKind::Value
            );
        }
    }
}
