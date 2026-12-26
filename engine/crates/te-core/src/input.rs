//! Input events, as the terminal backends deliver them. The state built from them lives in `te-input`.

use std::sync::Arc;

/// A key, identified by what it is rather than by what it types: with Shift held, the `a` key is still
/// `Char('a')` (what it typed is in [`KeyEvent::text`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// A letter (lower case), digit, punctuation mark or the space bar.
    Char(char),
    /// Enter.
    Enter,
    /// Esc.
    Esc,
    /// Tab.
    Tab,
    /// Backspace.
    Backspace,
    /// Up arrow.
    Up,
    /// Down arrow.
    Down,
    /// Left arrow.
    Left,
    /// Right arrow.
    Right,
    /// Either Shift key.
    Shift,
    /// Either Ctrl key.
    Ctrl,
    /// Either Alt key.
    Alt,
    /// A function key, F1 to F24.
    F(u8),
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Insert.
    Insert,
    /// Delete.
    Delete,
    /// Any other key.
    Other,
}

/// Keys with a name of their own, besides single characters and `f1` to `f24`.
const NAMED: [(&str, Key); 17] = [
    ("space", Key::Char(' ')),
    ("enter", Key::Enter),
    ("esc", Key::Esc),
    ("tab", Key::Tab),
    ("backspace", Key::Backspace),
    ("up", Key::Up),
    ("down", Key::Down),
    ("left", Key::Left),
    ("right", Key::Right),
    ("shift", Key::Shift),
    ("ctrl", Key::Ctrl),
    ("alt", Key::Alt),
    ("home", Key::Home),
    ("end", Key::End),
    ("pageup", Key::PageUp),
    ("pagedown", Key::PageDown),
    ("insert", Key::Insert),
];

impl Key {
    /// The key called `name` in the scripting API: `"a"`, `"7"`, `"space"`, `"up"`, `"f5"`...
    /// Letter case does not matter.
    pub fn from_name(name: &str) -> Option<Key> {
        let mut chars = name.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return (!c.is_control()).then(|| Key::Char(lower(c)));
        }
        let name = name.to_ascii_lowercase();
        if name == "delete" {
            return Some(Key::Delete);
        }
        if let Some(number) = name.strip_prefix('f')
            && let Ok(n @ 1..=24) = number.parse::<u8>()
        {
            return Some(Key::F(n));
        }
        NAMED.iter().find(|(n, _)| *n == name).map(|&(_, key)| key)
    }

    /// The name of the key, the reverse of [`Key::from_name`].
    pub fn name(self) -> String {
        match self {
            Key::Delete => "delete".into(),
            Key::F(n) => format!("f{n}"),
            Key::Other => "other".into(),
            Key::Char(c) if c != ' ' => c.to_string(),
            key => NAMED
                .iter()
                .find(|(_, k)| *k == key)
                .map_or("other", |(n, _)| n)
                .into(),
        }
    }
}

/// The lower case form of a character, when it is a single character.
pub fn lower(c: char) -> char {
    let mut lowered = c.to_lowercase();
    match (lowered.next(), lowered.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Whether the key was pressed, repeated or released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// Pressed.
    Press,
    /// Automatic repeat while held down.
    Repeat,
    /// Released. Terminals that cannot report releases never send it.
    Release,
}

/// A keyboard event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    /// The key.
    pub key: Key,
    /// `true` if Ctrl was held.
    pub ctrl: bool,
    /// `true` if Alt was held.
    pub alt: bool,
    /// `true` if Shift was held.
    pub shift: bool,
    /// Pressed, repeated or released.
    pub kind: KeyKind,
    /// The character it types, taking layout and Shift into account. `None` on release.
    pub text: Option<char>,
}

impl KeyEvent {
    /// A press of `key` without modifiers, typing its character if it has one.
    pub fn press(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            alt: false,
            shift: false,
            kind: KeyKind::Press,
            text: match key {
                Key::Char(c) => Some(c),
                _ => None,
            },
        }
    }

    /// A release of `key`.
    pub fn release(key: Key) -> Self {
        Self {
            kind: KeyKind::Release,
            text: None,
            ..Self::press(key)
        }
    }

    /// `true` if this is Ctrl+C. In raw mode it arrives as a key, not as a signal.
    pub fn is_ctrl_c(&self) -> bool {
        self.kind == KeyKind::Press
            && ((self.ctrl && self.key == Key::Char('c')) || self.key == Key::Char('\u{3}'))
    }
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// Left button.
    Left,
    /// Right button.
    Right,
    /// Middle button, often the wheel.
    Middle,
}

/// What the mouse did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    /// A button went down.
    Down(MouseButton),
    /// A button went up.
    Up(MouseButton),
    /// The pointer moved.
    Moved,
    /// The wheel turned away from the user.
    WheelUp,
    /// The wheel turned towards the user.
    WheelDown,
    /// The wheel tilted left.
    WheelLeft,
    /// The wheel tilted right.
    WheelRight,
}

/// A mouse event, at a cell of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    /// Column of the pointer.
    pub col: u16,
    /// Row of the pointer.
    pub row: u16,
    /// What happened.
    pub kind: MouseKind,
}

/// An input event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A key was pressed or released.
    Key(KeyEvent),
    /// The mouse did something.
    Mouse(MouseEvent),
    /// The screen changed size (in cells).
    Resize {
        /// New number of columns.
        cols: u16,
        /// New number of rows.
        rows: u16,
    },
    /// The terminal got the keyboard focus.
    FocusGained,
    /// The terminal lost the keyboard focus: keys released outside are not reported.
    FocusLost,
    /// Text pasted into the terminal, all at once, with `\n` between its lines: what it holds is
    /// not keys that were pressed. Terminals that do not tell a paste apart send it as typing.
    Paste(Arc<str>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        let keys = [
            Key::Char('a'),
            Key::Char('ñ'),
            Key::Char(' '),
            Key::Enter,
            Key::Esc,
            Key::Shift,
            Key::F(1),
            Key::F(12),
            Key::Delete,
            Key::PageDown,
            Key::Up,
        ];
        for key in keys {
            assert_eq!(Key::from_name(&key.name()), Some(key), "{}", key.name());
        }
        assert_eq!(Key::from_name("A"), Some(Key::Char('a')));
        assert_eq!(Key::from_name("F5"), Some(Key::F(5)));
        assert_eq!(Key::from_name("f"), Some(Key::Char('f')));
        assert_eq!(Key::from_name("f25"), None);
        assert_eq!(Key::from_name("f0"), None);
        assert_eq!(Key::from_name("banana"), None);
        assert_eq!(Key::from_name(""), None);
    }

    #[test]
    fn ctrl_c() {
        let mut c = KeyEvent::press(Key::Char('c'));
        assert!(!c.is_ctrl_c());
        c.ctrl = true;
        assert!(c.is_ctrl_c());
        c.kind = KeyKind::Release;
        assert!(!c.is_ctrl_c());
    }
}
