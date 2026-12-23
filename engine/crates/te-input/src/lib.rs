//! Input state of Terminal Engine: which keys and buttons are held, what changed since the last logic
//! step, where the mouse is, gamepads, and the action map.
//!
//! Feed every event to [`Input::handle`], and call [`Input::advance`] after each logic step: "pressed"
//! and "released" are true for exactly one step.

pub mod actions;
mod gamepad;
mod state;

pub use actions::{ActionMap, Binding, BindingError, PadAxis, PadButton};
pub use gamepad::Gamepads;
pub use state::{Input, Mouse};
pub use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};
