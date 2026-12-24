//! Input (`docs/API.md` §5): keys, the action map, the mouse, typed text and the events that nodes get.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use te_input::{Binding, Input};
use te_term::{Event, Key, KeyKind, MouseButton, MouseKind};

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
    /// `ev.text`: the character typed.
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

/// Once per frame, before the steps: where gamepads will be polled.
pub(crate) fn frame(_shared: &Shared) {}

/// The events not yet given to nodes.
pub(crate) fn take_events(shared: &Shared) -> Vec<Rc<InputEvent>> {
    shared.with(|e| std::mem::take(&mut e.input.events))
}

/// Ends a logic step: "pressed", "released", the wheel, the movement and the typed text start over.
pub(crate) fn advance(shared: &Shared) {
    shared.with(|e| e.input.input.advance());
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
    crate::ledger::note(shared, || crate::ledger::Entry::Binding(action.to_string()));
    shared.with(|e| {
        e.input
            .input
            .bind(action, &names)
            .map_err(|error| ApiError::value(format!("te.bind: {error}")))?;
        e.input.actions.insert(action.to_string());
        Ok(())
    })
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

/// `te.gamepads()`. Not built yet.
pub fn gamepads(_shared: &Shared) -> ApiResult<usize> {
    Err(ApiError::not_implemented("te.gamepads"))
}

/// `te.clipboard.get()`. Not built yet.
pub fn clipboard_get(_shared: &Shared) -> ApiResult<String> {
    Err(ApiError::not_implemented("te.clipboard"))
}

/// `te.clipboard.set(s)`. Not built yet.
pub fn clipboard_set(_shared: &Shared, _text: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.clipboard"))
}
