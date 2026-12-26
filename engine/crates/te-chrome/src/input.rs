//! Keys and mouse of the terminal as the events the browser is given.

use serde_json::{Value, json};
use te_core::input::{Key, KeyEvent, MouseButton};

const ALT: u8 = 1;
const CTRL: u8 = 2;
const SHIFT: u8 = 8;

/// How far one step of the wheel scrolls, in page pixels.
pub(crate) const WHEEL: f64 = 100.0;

fn modifiers(key: &KeyEvent) -> u8 {
    u8::from(key.alt) * ALT + u8::from(key.ctrl) * CTRL + u8::from(key.shift) * SHIFT
}

/// The name, code and Windows key code of a key that types nothing by itself, and what it types.
fn special(key: Key) -> Option<(String, u16, Option<&'static str>)> {
    let (name, code, text) = match key {
        Key::Enter => ("Enter", 13, Some("\r")),
        Key::Tab => ("Tab", 9, None),
        Key::Backspace => ("Backspace", 8, None),
        Key::Esc => ("Escape", 27, None),
        Key::PageUp => ("PageUp", 33, None),
        Key::PageDown => ("PageDown", 34, None),
        Key::End => ("End", 35, None),
        Key::Home => ("Home", 36, None),
        Key::Left => ("ArrowLeft", 37, None),
        Key::Up => ("ArrowUp", 38, None),
        Key::Right => ("ArrowRight", 39, None),
        Key::Down => ("ArrowDown", 40, None),
        Key::Insert => ("Insert", 45, None),
        Key::Delete => ("Delete", 46, None),
        Key::F(n @ 1..=12) => return Some((format!("F{n}"), 111 + u16::from(n), None)),
        _ => return None,
    };
    Some((name.to_string(), code, text))
}

/// The code of the place of a letter, digit or the space bar, and its Windows key code.
fn place(c: char) -> (String, u32) {
    match c {
        'a'..='z' | 'A'..='Z' => {
            let upper = c.to_ascii_uppercase();
            (format!("Key{upper}"), u32::from(upper))
        }
        '0'..='9' => (format!("Digit{c}"), u32::from(c)),
        ' ' => ("Space".to_string(), 32),
        _ => (String::new(), 0),
    }
}

/// The parameters of the `Input.dispatchKeyEvent` commands for a key pressed once: down and up. Empty
/// for keys a page has no use for on their own, such as Shift.
pub(crate) fn key(event: &KeyEvent) -> Vec<Value> {
    let modifiers = modifiers(event);
    if let Some((name, code, text)) = special(event.key) {
        let mut down = json!({
            "type": "rawKeyDown", "key": name, "code": name, "windowsVirtualKeyCode": code,
            "nativeVirtualKeyCode": code, "modifiers": modifiers,
        });
        if let Some(text) = text.filter(|_| !event.ctrl && !event.alt) {
            down["type"] = "keyDown".into();
            down["text"] = text.into();
            down["unmodifiedText"] = text.into();
        }
        let up = json!({
            "type": "keyUp", "key": name, "code": name, "windowsVirtualKeyCode": code,
            "nativeVirtualKeyCode": code, "modifiers": modifiers,
        });
        return vec![down, up];
    }
    let shortcut = event.ctrl || event.alt;
    let typed = match (event.text, event.key) {
        (Some(c), _) => c,
        (None, Key::Char(c)) => c,
        _ => return Vec::new(),
    };
    if typed.is_control() {
        return Vec::new();
    }
    // The place is that of the key, so that shortcuts work with any layout.
    let (code, virtual_key) = match event.key {
        Key::Char(c) => place(c),
        _ => (String::new(), 0),
    };
    let name = typed.to_string();
    let mut down = json!({
        "type": "rawKeyDown", "key": name, "code": code, "windowsVirtualKeyCode": virtual_key,
        "modifiers": modifiers,
    });
    if !shortcut {
        down["type"] = "keyDown".into();
        down["text"] = name.clone().into();
        down["unmodifiedText"] = name.clone().into();
    } else if event.ctrl && !event.alt {
        // Made-up key events do not run the editing shortcuts by themselves.
        let command = match event.key {
            Key::Char('a') => Some("selectAll"),
            Key::Char('x') => Some("cut"),
            Key::Char('v') => Some("paste"),
            Key::Char('z') => Some("undo"),
            Key::Char('y') => Some("redo"),
            _ => None,
        };
        if let Some(command) = command {
            down["commands"] = json!([command]);
        }
    }
    let up = json!({
        "type": "keyUp", "key": name, "code": code, "windowsVirtualKeyCode": virtual_key,
        "modifiers": modifiers,
    });
    vec![down, up]
}

fn name(button: MouseButton) -> (&'static str, u8) {
    match button {
        MouseButton::Left => ("left", 1),
        MouseButton::Right => ("right", 2),
        MouseButton::Middle => ("middle", 4),
    }
}

/// What the pointer did at a place of the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Pointer {
    Down(MouseButton, u8),
    Up(MouseButton, u8),
    /// Moved, with a button held or not.
    Moved(Option<MouseButton>),
    /// The wheel, by this much across and down.
    Wheel(f64, f64),
}

/// The parameters of the `Input.dispatchMouseEvent` command.
pub(crate) fn mouse(what: Pointer, (x, y): (f64, f64)) -> Value {
    match what {
        Pointer::Down(button, count) => {
            let (button, bit) = name(button);
            json!({ "type": "mousePressed", "x": x, "y": y, "button": button, "buttons": bit,
                    "clickCount": count })
        }
        Pointer::Up(button, count) => {
            let (button, _) = name(button);
            json!({ "type": "mouseReleased", "x": x, "y": y, "button": button, "buttons": 0,
                    "clickCount": count })
        }
        Pointer::Moved(held) => {
            let (button, bit) = held.map_or(("none", 0), name);
            json!({ "type": "mouseMoved", "x": x, "y": y, "button": button, "buttons": bit })
        }
        Pointer::Wheel(across, down) => {
            json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": across, "deltaY": down })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_characters_carry_their_text() {
        let mut shifted = KeyEvent::press(Key::Char('a'));
        shifted.shift = true;
        shifted.text = Some('A');
        let events = key(&shifted);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["type"], "keyDown");
        assert_eq!(events[0]["text"], "A");
        assert_eq!(events[0]["code"], "KeyA");
        assert_eq!(events[0]["modifiers"], 8);
        assert_eq!(events[1]["type"], "keyUp");
        let accented = key(&KeyEvent::press(Key::Char('ñ')));
        assert_eq!(accented[0]["text"], "ñ");
    }

    #[test]
    fn shortcuts_type_nothing_and_special_keys_have_codes() {
        let mut all = KeyEvent::press(Key::Char('a'));
        all.ctrl = true;
        all.text = None;
        let events = key(&all);
        assert_eq!(events[0]["type"], "rawKeyDown");
        assert!(events[0].get("text").is_none());
        assert_eq!(events[0]["commands"], json!(["selectAll"]));
        let enter = key(&KeyEvent::press(Key::Enter));
        assert_eq!(enter[0]["windowsVirtualKeyCode"], 13);
        assert_eq!(enter[0]["text"], "\r");
        let down = key(&KeyEvent::press(Key::PageDown));
        assert_eq!(down[0]["key"], "PageDown");
        assert!(key(&KeyEvent::press(Key::Shift)).is_empty());
        assert_eq!(key(&KeyEvent::press(Key::F(5)))[0]["key"], "F5");
    }
}
