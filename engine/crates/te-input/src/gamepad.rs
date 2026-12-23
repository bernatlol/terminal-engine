//! Gamepads, through gilrs. Without the `gamepad` feature, or if the system has no gamepad support, this
//! does nothing.

use crate::state::Input;

/// The connected gamepads. All of them drive the same [`Input`].
#[derive(Default)]
pub struct Gamepads {
    #[cfg(feature = "gamepad")]
    library: Option<gilrs::Gilrs>,
}

impl std::fmt::Debug for Gamepads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gamepads")
    }
}

impl Gamepads {
    /// Starts listening for gamepads.
    pub fn open() -> Self {
        #[cfg(feature = "gamepad")]
        {
            let library = gilrs::Gilrs::new()
                .inspect_err(|e| tracing::warn!("no gamepad support: {e}"))
                .ok();
            Self { library }
        }
        #[cfg(not(feature = "gamepad"))]
        Self {}
    }

    /// How many gamepads are connected. They all drive the same [`Input`].
    pub fn connected(&self) -> usize {
        #[cfg(feature = "gamepad")]
        {
            self.library.as_ref().map_or(0, |library| {
                library
                    .gamepads()
                    .filter(|(_, pad)| pad.is_connected())
                    .count()
            })
        }
        #[cfg(not(feature = "gamepad"))]
        0
    }

    /// Passes what happened on the gamepads to `input`. Call it once per frame.
    pub fn poll(&mut self, input: &mut Input) {
        #[cfg(feature = "gamepad")]
        if let Some(library) = self.library.as_mut() {
            while let Some(event) = library.next_event() {
                apply(event.event, input);
            }
        }
        #[cfg(not(feature = "gamepad"))]
        let _ = input;
    }
}

#[cfg(feature = "gamepad")]
fn apply(event: gilrs::EventType, input: &mut Input) {
    use gilrs::EventType as E;
    match event {
        E::ButtonPressed(button, _) => {
            if let Some(button) = button_of(button) {
                input.pad_button(button, true);
            }
        }
        E::ButtonReleased(button, _) => {
            if let Some(button) = button_of(button) {
                input.pad_button(button, false);
            }
        }
        E::AxisChanged(axis, value, _) => {
            if let Some(axis) = axis_of(axis) {
                input.pad_axis(axis, value);
            }
        }
        E::Disconnected => input.release_all(),
        _ => {}
    }
}

#[cfg(feature = "gamepad")]
fn button_of(button: gilrs::Button) -> Option<crate::actions::PadButton> {
    use crate::actions::PadButton as P;
    use gilrs::Button as B;
    Some(match button {
        B::South => P::A,
        B::East => P::B,
        B::West => P::X,
        B::North => P::Y,
        // gilrs calls the bumpers "trigger" and the triggers "trigger 2".
        B::LeftTrigger => P::LeftBumper,
        B::RightTrigger => P::RightBumper,
        B::LeftTrigger2 => P::LeftTrigger,
        B::RightTrigger2 => P::RightTrigger,
        B::Select => P::Back,
        B::Start => P::Start,
        B::LeftThumb => P::LeftStick,
        B::RightThumb => P::RightStick,
        B::DPadUp => P::Up,
        B::DPadDown => P::Down,
        B::DPadLeft => P::Left,
        B::DPadRight => P::Right,
        _ => return None,
    })
}

#[cfg(feature = "gamepad")]
fn axis_of(axis: gilrs::Axis) -> Option<crate::actions::PadAxis> {
    use crate::actions::PadAxis as P;
    use gilrs::Axis as A;
    Some(match axis {
        A::LeftStickX => P::LeftX,
        A::LeftStickY => P::LeftY,
        A::RightStickX => P::RightX,
        A::RightStickY => P::RightY,
        _ => return None,
    })
}
