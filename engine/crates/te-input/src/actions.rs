//! The action map: names such as "jump" bound to keys, mouse buttons and gamepad controls, grouped in
//! contexts that can be stacked (the game, a menu on top of it).

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use te_core::input::{Key, MouseButton};

/// The context that actions go to unless another one is chosen.
pub const DEFAULT_CONTEXT: &str = "default";

/// A gamepad button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadButton {
    /// Bottom face button.
    A,
    /// Right face button.
    B,
    /// Left face button.
    X,
    /// Top face button.
    Y,
    /// Left bumper.
    LeftBumper,
    /// Right bumper.
    RightBumper,
    /// Left trigger, pressed past half.
    LeftTrigger,
    /// Right trigger, pressed past half.
    RightTrigger,
    /// Back or select.
    Back,
    /// Start.
    Start,
    /// Left stick pressed.
    LeftStick,
    /// Right stick pressed.
    RightStick,
    /// D-pad up.
    Up,
    /// D-pad down.
    Down,
    /// D-pad left.
    Left,
    /// D-pad right.
    Right,
}

/// A gamepad stick direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadAxis {
    /// Left stick, horizontal: positive is right.
    LeftX,
    /// Left stick, vertical: positive is up.
    LeftY,
    /// Right stick, horizontal.
    RightX,
    /// Right stick, vertical.
    RightY,
}

const BUTTONS: [(&str, PadButton); 16] = [
    ("a", PadButton::A),
    ("b", PadButton::B),
    ("x", PadButton::X),
    ("y", PadButton::Y),
    ("lb", PadButton::LeftBumper),
    ("rb", PadButton::RightBumper),
    ("lt", PadButton::LeftTrigger),
    ("rt", PadButton::RightTrigger),
    ("back", PadButton::Back),
    ("start", PadButton::Start),
    ("ls", PadButton::LeftStick),
    ("rs", PadButton::RightStick),
    ("up", PadButton::Up),
    ("down", PadButton::Down),
    ("left", PadButton::Left),
    ("right", PadButton::Right),
];

const AXES: [(&str, PadAxis); 4] = [
    ("lx", PadAxis::LeftX),
    ("ly", PadAxis::LeftY),
    ("rx", PadAxis::RightX),
    ("ry", PadAxis::RightY),
];

/// One thing that can trigger an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Binding {
    /// A keyboard key.
    Key(Key),
    /// A mouse button.
    Mouse(MouseButton),
    /// A gamepad button.
    Pad(PadButton),
    /// A stick pushed one way (`true` = positive).
    Stick(PadAxis, bool),
}

/// A binding name that means nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingError(pub String);

impl std::fmt::Display for BindingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown key or button: {:?}", self.0)
    }
}

impl std::error::Error for BindingError {}

impl Binding {
    /// Reads a name: a key (`"space"`, `"a"`), `"mouse:left"`, `"pad:a"` or `"pad:lx+"`.
    pub fn parse(name: &str) -> Result<Binding, BindingError> {
        let error = || BindingError(name.to_string());
        if let Some(button) = name.strip_prefix("mouse:") {
            return match button {
                "left" => Ok(Binding::Mouse(MouseButton::Left)),
                "right" => Ok(Binding::Mouse(MouseButton::Right)),
                "middle" => Ok(Binding::Mouse(MouseButton::Middle)),
                _ => Err(error()),
            };
        }
        if let Some(control) = name.strip_prefix("pad:") {
            if let Some(&(_, button)) = BUTTONS.iter().find(|(n, _)| *n == control) {
                return Ok(Binding::Pad(button));
            }
            let (axis, positive) = if let Some(axis) = control.strip_suffix('+') {
                (axis, true)
            } else if let Some(axis) = control.strip_suffix('-') {
                (axis, false)
            } else {
                return Err(error());
            };
            return AXES
                .iter()
                .find(|(n, _)| *n == axis)
                .map(|&(_, axis)| Binding::Stick(axis, positive))
                .ok_or_else(error);
        }
        Key::from_name(name).map(Binding::Key).ok_or_else(error)
    }

    /// The name of the binding, the reverse of [`Binding::parse`].
    pub fn name(self) -> String {
        match self {
            Binding::Key(key) => key.name(),
            Binding::Mouse(button) => match button {
                MouseButton::Left => "mouse:left",
                MouseButton::Right => "mouse:right",
                MouseButton::Middle => "mouse:middle",
            }
            .into(),
            Binding::Pad(button) => {
                let name = BUTTONS.iter().find(|(_, b)| *b == button);
                format!("pad:{}", name.map_or("?", |(n, _)| n))
            }
            Binding::Stick(axis, positive) => {
                let name = AXES.iter().find(|(_, a)| *a == axis);
                let sign = if positive { "+" } else { "-" };
                format!("pad:{}{sign}", name.map_or("?", |(n, _)| n))
            }
        }
    }
}

/// Actions and their bindings, per context.
#[derive(Debug, Clone, Default)]
pub struct ActionMap {
    contexts: HashMap<String, HashMap<String, Vec<Binding>>>,
    /// Active contexts, the last one on top. Empty means only the default one.
    stack: Vec<String>,
}

/// The saved form: context, then action, then binding names.
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct Saved(BTreeMap<String, BTreeMap<String, Vec<String>>>);

fn parse_all<S: AsRef<str>>(names: &[S]) -> Result<Vec<Binding>, BindingError> {
    names.iter().map(|n| Binding::parse(n.as_ref())).collect()
}

impl ActionMap {
    /// Binds `action` in `context` to the named keys and buttons, replacing its previous bindings.
    pub fn bind_in(
        &mut self,
        context: &str,
        action: &str,
        names: &[&str],
    ) -> Result<(), BindingError> {
        let bindings = parse_all(names)?;
        self.contexts
            .entry(context.to_string())
            .or_default()
            .insert(action.to_string(), bindings);
        Ok(())
    }

    /// Forgets the bindings of `action` in `context`.
    pub fn unbind_in(&mut self, context: &str, action: &str) {
        if let Some(actions) = self.contexts.get_mut(context) {
            actions.remove(action);
        }
    }

    /// The context on top of the stack.
    pub fn context(&self) -> &str {
        self.stack.last().map_or(DEFAULT_CONTEXT, String::as_str)
    }

    /// Puts a context on top: its actions are the ones that answer.
    pub fn push_context(&mut self, context: &str) {
        self.stack.push(context.to_string());
    }

    /// Goes back to the context below.
    pub fn pop_context(&mut self) {
        self.stack.pop();
    }

    /// The bindings of `action` in the current context (none if it is not bound there).
    pub fn bindings(&self, action: &str) -> &[Binding] {
        self.contexts
            .get(self.context())
            .and_then(|actions| actions.get(action))
            .map_or(&[], Vec::as_slice)
    }

    /// The whole map as TOML, to save the player's choices.
    pub fn to_toml(&self) -> String {
        let saved = Saved(
            self.contexts
                .iter()
                .map(|(context, actions)| {
                    let actions = actions
                        .iter()
                        .map(|(a, b)| (a.clone(), b.iter().map(|b| b.name()).collect()))
                        .collect();
                    (context.clone(), actions)
                })
                .collect(),
        );
        toml::to_string(&saved).unwrap_or_default()
    }

    /// Replaces the actions saved with [`ActionMap::to_toml`] (actions not in the text stay). A text with
    /// a mistake changes nothing.
    pub fn load_toml(&mut self, text: &str) -> Result<(), BindingError> {
        let saved: Saved = toml::from_str(text).map_err(|e| BindingError(e.to_string()))?;
        let mut loaded = self.contexts.clone();
        for (context, actions) in saved.0 {
            for (action, names) in actions {
                let bindings = parse_all(&names)?;
                loaded
                    .entry(context.clone())
                    .or_default()
                    .insert(action, bindings);
            }
        }
        self.contexts = loaded;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_names_round_trip() {
        for name in [
            "space",
            "a",
            "f3",
            "mouse:left",
            "mouse:middle",
            "pad:a",
            "pad:start",
            "pad:left",
            "pad:lx+",
            "pad:ry-",
        ] {
            assert_eq!(Binding::parse(name).unwrap().name(), name);
        }
        for bad in [
            "",
            "banana",
            "mouse:four",
            "pad:",
            "pad:lx",
            "pad:zz+",
            "pad:é",
        ] {
            assert!(Binding::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn contexts_stack() {
        let mut map = ActionMap::default();
        map.bind_in(DEFAULT_CONTEXT, "ok", &["space"]).unwrap();
        map.bind_in("menu", "ok", &["enter"]).unwrap();
        assert_eq!(map.bindings("ok"), [Binding::Key(Key::Char(' '))]);
        map.push_context("menu");
        assert_eq!(map.bindings("ok"), [Binding::Key(Key::Enter)]);
        assert!(map.bindings("jump").is_empty());
        map.pop_context();
        map.pop_context();
        assert_eq!(map.context(), DEFAULT_CONTEXT);
    }

    #[test]
    fn save_and_load() {
        let mut map = ActionMap::default();
        map.bind_in(DEFAULT_CONTEXT, "jump", &["space", "pad:a"])
            .unwrap();
        map.bind_in("menu", "back", &["esc"]).unwrap();
        let text = map.to_toml();
        let mut other = ActionMap::default();
        other.load_toml(&text).unwrap();
        assert_eq!(other.bindings("jump"), map.bindings("jump"));
        assert!(other.load_toml("[default]\njump = [\"nope\"]").is_err());
        assert!(other.load_toml("not toml [").is_err());
        assert_eq!(other.bindings("jump").len(), 2);
    }
}
