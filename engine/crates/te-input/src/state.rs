//! What is held, what changed since the last logic step, and where the mouse is.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseKind};

use crate::actions::{ActionMap, Binding, BindingError, PadAxis, PadButton};

/// Without release events, how long a key counts as held after it was pressed: the usual delay before the
/// keyboard starts repeating.
const FIRST_REPEAT: Duration = Duration::from_millis(600);
/// ... and after a repeat: a bit more than the time between repeats.
const NEXT_REPEAT: Duration = Duration::from_millis(120);
/// Most bytes of typed text kept for a frame.
const MOST_FRAME_TEXT: usize = 1 << 16;
/// Stick movement smaller than this is ignored.
const DEAD_ZONE: f32 = 0.2;

/// State of one key or button.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    down: bool,
    pressed: bool,
    released: bool,
    /// The same two since the last drawn frame, see [`Input::begin_frame_view`].
    frame_pressed: bool,
    frame_released: bool,
    /// Only used without release events: when it was last pressed or repeated.
    last: Option<Instant>,
    repeating: bool,
}

impl Held {
    fn press(&mut self) {
        if !self.down {
            self.down = true;
            self.pressed = true;
            self.frame_pressed = true;
        }
    }

    fn release(&mut self) {
        if self.down {
            self.down = false;
            self.released = true;
            self.frame_released = true;
        }
    }

    fn forget_edges(&mut self) {
        self.pressed = false;
        self.released = false;
    }

    fn swap_edges(&mut self) {
        std::mem::swap(&mut self.pressed, &mut self.frame_pressed);
        std::mem::swap(&mut self.released, &mut self.frame_released);
    }
}

/// The mouse.
#[derive(Debug, Clone, Default)]
pub struct Mouse {
    /// Column of the pointer.
    pub col: u16,
    /// Row of the pointer.
    pub row: u16,
    /// Horizontal position in pixels of the current drawing mode (center of the cell).
    pub x: f32,
    /// Vertical position in pixels.
    pub y: f32,
    /// Horizontal movement in pixels since the last step.
    pub dx: f32,
    /// Vertical movement in pixels since the last step.
    pub dy: f32,
    /// Wheel steps since the last step: positive away from the user.
    pub wheel: i32,
    /// Movement and wheel since the last drawn frame.
    frame_movement: (f32, f32, i32),
    buttons: [Held; 3],
    /// The position has been reported at least once.
    seen: bool,
}

impl Mouse {
    /// `true` while the button is held.
    pub fn down(&self, button: MouseButton) -> bool {
        self.buttons[index(button)].down
    }

    /// `true` if the button went down since the last step.
    pub fn pressed(&self, button: MouseButton) -> bool {
        self.buttons[index(button)].pressed
    }

    /// `true` if the button went up since the last step.
    pub fn released(&self, button: MouseButton) -> bool {
        self.buttons[index(button)].released
    }
}

fn index(button: MouseButton) -> usize {
    match button {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
        MouseButton::Middle => 2,
    }
}

/// Keyboard, mouse, gamepad and actions.
#[derive(Debug, Clone)]
pub struct Input {
    keys: HashMap<Key, Held>,
    mouse: Mouse,
    pads: HashMap<PadButton, Held>,
    sticks: HashMap<PadAxis, f32>,
    text: String,
    /// What was typed since the last drawn frame.
    frame_text: String,
    releases: bool,
    cell_pixels: (u32, u32),
    /// The action map.
    pub actions: ActionMap,
}

impl Default for Input {
    fn default() -> Self {
        Self::new()
    }
}

impl Input {
    /// Nothing held.
    pub fn new() -> Self {
        Self {
            keys: HashMap::new(),
            mouse: Mouse::default(),
            pads: HashMap::new(),
            sticks: HashMap::new(),
            text: String::new(),
            frame_text: String::new(),
            releases: true,
            cell_pixels: (1, 1),
            actions: ActionMap::default(),
        }
    }

    /// Tells whether the terminal reports key releases. Without them, a key counts as held while its
    /// automatic repeat keeps arriving.
    pub fn set_release_events(&mut self, reported: bool) {
        self.releases = reported;
    }

    /// Size of a cell in pixels of the drawing mode, for the mouse position.
    pub fn set_cell_pixels(&mut self, pixels: (u32, u32)) {
        self.cell_pixels = (pixels.0.max(1), pixels.1.max(1));
    }

    /// Takes in one event.
    pub fn handle(&mut self, event: &Event, now: Instant) {
        match event {
            Event::Key(key) => self.key(key, now),
            Event::Mouse(mouse) => {
                let (w, h) = self.cell_pixels;
                let x = f32::from(mouse.col) * w as f32 + w as f32 / 2.0;
                let y = f32::from(mouse.row) * h as f32 + h as f32 / 2.0;
                let m = &mut self.mouse;
                if m.seen {
                    m.dx += x - m.x;
                    m.dy += y - m.y;
                    m.frame_movement.0 += x - m.x;
                    m.frame_movement.1 += y - m.y;
                }
                m.seen = true;
                (m.col, m.row, m.x, m.y) = (mouse.col, mouse.row, x, y);
                match mouse.kind {
                    MouseKind::Down(b) => m.buttons[index(b)].press(),
                    MouseKind::Up(b) => m.buttons[index(b)].release(),
                    MouseKind::WheelUp => {
                        m.wheel += 1;
                        m.frame_movement.2 += 1;
                    }
                    MouseKind::WheelDown => {
                        m.wheel -= 1;
                        m.frame_movement.2 -= 1;
                    }
                    MouseKind::Moved | MouseKind::WheelLeft | MouseKind::WheelRight => {}
                }
            }
            Event::FocusLost => self.release_all(),
            Event::FocusGained | Event::Resize { .. } => {}
            Event::Paste(text) => {
                // Pasted text is typed text, for a program that writes its own fields. Its lines
                // and tabs are spaces there, as there is no key to tell them apart.
                for c in text.chars() {
                    match c {
                        '\n' | '\t' => self.type_char(' '),
                        c if !c.is_control() => self.type_char(c),
                        _ => {}
                    }
                }
            }
        }
    }

    fn type_char(&mut self, c: char) {
        self.text.push(c);
        // Bounded, for a program that never looks at its frames.
        if self.frame_text.len() < MOST_FRAME_TEXT {
            self.frame_text.push(c);
        }
    }

    fn key(&mut self, event: &KeyEvent, now: Instant) {
        if let Some(c) = event.text
            && event.kind != KeyKind::Release
            && !c.is_control()
        {
            self.type_char(c);
        }
        let held = self.keys.entry(event.key).or_default();
        match event.kind {
            KeyKind::Press | KeyKind::Repeat => {
                held.repeating = held.down;
                held.press();
                held.last = Some(now);
            }
            KeyKind::Release => held.release(),
        }
    }

    /// Lets go of every key and button, for when releases may go unnoticed.
    pub fn release_all(&mut self) {
        self.keys.values_mut().for_each(Held::release);
        self.mouse.buttons.iter_mut().for_each(Held::release);
        self.pads.values_mut().for_each(Held::release);
        self.sticks.clear();
    }

    /// Without release events, lets go of the keys that stopped repeating. Call it before each step.
    pub fn expire(&mut self, now: Instant) {
        if self.releases {
            return;
        }
        for held in self.keys.values_mut() {
            let wait = if held.repeating {
                NEXT_REPEAT
            } else {
                FIRST_REPEAT
            };
            if held
                .last
                .is_some_and(|t| now.saturating_duration_since(t) > wait)
            {
                held.release();
            }
        }
    }

    /// Ends a logic step: "pressed", "released", the wheel, the movement and the typed text start over.
    pub fn advance(&mut self) {
        self.keys.values_mut().for_each(Held::forget_edges);
        self.keys
            .retain(|_, h| h.down || h.frame_pressed || h.frame_released);
        self.mouse.buttons.iter_mut().for_each(Held::forget_edges);
        self.pads.values_mut().for_each(Held::forget_edges);
        (self.mouse.dx, self.mouse.dy, self.mouse.wheel) = (0.0, 0.0, 0);
        self.text.clear();
    }

    /// Turns what "pressed", "released", the wheel, the movement and the typed text answer from
    /// "since the last step" to "since the last drawn frame", for the code that draws: several
    /// steps, or none, may come between two frames, and it must see each press once. To be followed
    /// by [`Input::end_frame_view`].
    pub fn begin_frame_view(&mut self) {
        self.swap_views();
    }

    /// Ends [`Input::begin_frame_view`]: what the frame saw is forgotten.
    pub fn end_frame_view(&mut self) {
        self.keys.values_mut().for_each(Held::forget_edges);
        self.mouse.buttons.iter_mut().for_each(Held::forget_edges);
        self.pads.values_mut().for_each(Held::forget_edges);
        (self.mouse.dx, self.mouse.dy, self.mouse.wheel) = (0.0, 0.0, 0);
        self.text.clear();
        self.swap_views();
    }

    fn swap_views(&mut self) {
        self.keys.values_mut().for_each(Held::swap_edges);
        self.mouse.buttons.iter_mut().for_each(Held::swap_edges);
        self.pads.values_mut().for_each(Held::swap_edges);
        let m = &mut self.mouse;
        std::mem::swap(&mut m.dx, &mut m.frame_movement.0);
        std::mem::swap(&mut m.dy, &mut m.frame_movement.1);
        std::mem::swap(&mut m.wheel, &mut m.frame_movement.2);
        std::mem::swap(&mut self.text, &mut self.frame_text);
    }

    /// `true` while the key is held.
    pub fn key_down(&self, key: Key) -> bool {
        self.keys.get(&key).is_some_and(|h| h.down)
    }

    /// `true` if the key went down since the last step (automatic repeats do not count).
    pub fn key_pressed(&self, key: Key) -> bool {
        self.keys.get(&key).is_some_and(|h| h.pressed)
    }

    /// `true` if the key went up since the last step.
    pub fn key_released(&self, key: Key) -> bool {
        self.keys.get(&key).is_some_and(|h| h.released)
    }

    /// Every key that is held, in no particular order.
    pub fn keys_down(&self) -> impl Iterator<Item = Key> + '_ {
        self.keys.iter().filter(|(_, h)| h.down).map(|(&k, _)| k)
    }

    /// Characters typed since the last step.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The mouse.
    pub fn mouse(&self) -> &Mouse {
        &self.mouse
    }

    /// Records a gamepad button.
    pub fn pad_button(&mut self, button: PadButton, down: bool) {
        let held = self.pads.entry(button).or_default();
        if down {
            held.press();
        } else {
            held.release();
        }
    }

    /// Records a stick position, from -1 to 1.
    pub fn pad_axis(&mut self, axis: PadAxis, value: f32) {
        self.sticks.insert(axis, value.clamp(-1.0, 1.0));
    }

    /// `true` while the gamepad button is held.
    pub fn pad_down(&self, button: PadButton) -> bool {
        self.pads.get(&button).is_some_and(|h| h.down)
    }

    /// Where a stick is, from -1 to 1, with no dead zone applied.
    pub fn pad_value(&self, axis: PadAxis) -> f32 {
        self.sticks.get(&axis).copied().unwrap_or(0.0)
    }

    /// How far a stick is pushed in one direction, from 0 to 1, past the dead zone.
    fn stick(&self, axis: PadAxis, positive: bool) -> f32 {
        let value = self.sticks.get(&axis).copied().unwrap_or(0.0);
        let value = if positive { value } else { -value };
        if value > DEAD_ZONE { value } else { 0.0 }
    }

    /// (held, pressed, released) of one binding, and how strongly it is pushed.
    fn binding(&self, binding: Binding) -> (bool, bool, bool, f32) {
        let held = match binding {
            Binding::Key(key) => self.keys.get(&key).copied().unwrap_or_default(),
            Binding::Mouse(button) => self.mouse.buttons[index(button)],
            Binding::Pad(button) => self.pads.get(&button).copied().unwrap_or_default(),
            Binding::Stick(axis, positive) => {
                let value = self.stick(axis, positive);
                return (value > 0.0, false, false, value);
            }
        };
        let strength = if held.down { 1.0 } else { 0.0 };
        (held.down, held.pressed, held.released, strength)
    }

    /// Binds an action of the current context to keys and buttons (see [`Binding::parse`]).
    pub fn bind(&mut self, action: &str, names: &[&str]) -> Result<(), BindingError> {
        let context = self.actions.context().to_string();
        self.actions.bind_in(&context, action, names)
    }

    /// Forgets the bindings of an action of the current context.
    pub fn unbind(&mut self, action: &str) {
        let context = self.actions.context().to_string();
        self.actions.unbind_in(&context, action);
    }

    /// `true` while anything bound to the action is held.
    pub fn action_down(&self, action: &str) -> bool {
        let bindings = self.actions.bindings(action);
        bindings.iter().any(|&b| self.binding(b).0)
    }

    /// `true` if anything bound to the action went down since the last step.
    pub fn action_pressed(&self, action: &str) -> bool {
        let bindings = self.actions.bindings(action);
        bindings.iter().any(|&b| self.binding(b).1)
    }

    /// `true` if something bound to the action went up and nothing else holds it.
    pub fn action_released(&self, action: &str) -> bool {
        let bindings = self.actions.bindings(action);
        bindings.iter().any(|&b| self.binding(b).2) && !self.action_down(action)
    }

    /// From -1 to 1: how much `positive` is held minus how much `negative` is. Each side is the name of an
    /// action of the current context, or of a key or button.
    pub fn axis(&self, negative: &str, positive: &str) -> f32 {
        self.strength(positive) - self.strength(negative)
    }

    fn strength(&self, name: &str) -> f32 {
        let bindings = self.actions.bindings(name);
        if bindings.is_empty() {
            return Binding::parse(name).map_or(0.0, |b| self.binding(b).3);
        }
        bindings
            .iter()
            .map(|&b| self.binding(b).3)
            .fold(0.0, f32::max)
    }
}

#[cfg(test)]
mod tests {
    use te_core::input::MouseEvent;

    use super::*;

    const W: Key = Key::Char('w');

    fn press(input: &mut Input, key: Key, now: Instant) {
        input.handle(&Event::Key(KeyEvent::press(key)), now);
    }

    fn release(input: &mut Input, key: Key, now: Instant) {
        input.handle(&Event::Key(KeyEvent::release(key)), now);
    }

    #[test]
    fn pressed_lasts_one_step_and_down_until_released() {
        let mut input = Input::new();
        let now = Instant::now();
        press(&mut input, W, now);
        assert!(input.key_down(W) && input.key_pressed(W) && !input.key_released(W));
        input.advance();
        press(&mut input, W, now); // automatic repeat
        assert!(input.key_down(W) && !input.key_pressed(W));
        input.advance();
        release(&mut input, W, now);
        assert!(!input.key_down(W) && input.key_released(W));
        input.advance();
        assert!(!input.key_released(W));
    }

    #[test]
    fn a_tap_between_two_steps_is_not_lost() {
        let mut input = Input::new();
        let now = Instant::now();
        press(&mut input, W, now);
        release(&mut input, W, now);
        assert!(input.key_pressed(W) && input.key_released(W) && !input.key_down(W));
    }

    #[test]
    fn a_frame_sees_each_press_once_however_many_steps_it_has() {
        let mut input = Input::new();
        let now = Instant::now();
        press(&mut input, W, now);
        release(&mut input, W, now);
        // Steps before the frame is drawn.
        input.advance();
        input.advance();
        assert!(!input.key_pressed(W));
        input.begin_frame_view();
        assert!(input.key_pressed(W) && input.key_released(W));
        input.end_frame_view();
        input.begin_frame_view();
        assert!(!input.key_pressed(W) && !input.key_released(W));
        input.end_frame_view();
        // A frame without a step: the step that comes later still sees it.
        press(&mut input, W, now);
        input.begin_frame_view();
        assert!(input.key_pressed(W));
        input.end_frame_view();
        assert!(input.key_pressed(W));
        input.advance();
        input.begin_frame_view();
        assert!(!input.key_pressed(W) && input.key_down(W));
        input.end_frame_view();
    }

    #[test]
    fn several_keys_at_once_make_diagonals() {
        let mut input = Input::new();
        let now = Instant::now();
        press(&mut input, W, now);
        press(&mut input, Key::Char('d'), now);
        assert_eq!(input.axis("a", "d"), 1.0);
        assert_eq!(input.axis("s", "w"), 1.0);
        press(&mut input, Key::Char('a'), now);
        assert_eq!(input.axis("a", "d"), 0.0);
    }

    #[test]
    fn without_release_events_keys_expire() {
        let mut input = Input::new();
        input.set_release_events(false);
        let start = Instant::now();
        let ms = Duration::from_millis;
        press(&mut input, W, start);
        input.expire(start + ms(500));
        assert!(input.key_down(W), "still waiting for the first repeat");
        press(&mut input, W, start + ms(550));
        input.expire(start + ms(600));
        assert!(input.key_down(W));
        input.expire(start + ms(800));
        assert!(!input.key_down(W) && input.key_released(W));
    }

    #[test]
    fn losing_the_focus_releases_everything() {
        let mut input = Input::new();
        press(&mut input, W, Instant::now());
        input.pad_button(PadButton::A, true);
        input.advance();
        input.handle(&Event::FocusLost, Instant::now());
        assert!(!input.key_down(W) && input.key_released(W));
        input.bind("jump", &["pad:a"]).unwrap();
        assert!(!input.action_down("jump") && input.action_released("jump"));
    }

    #[test]
    fn mouse_position_is_in_mode_pixels() {
        let mut input = Input::new();
        input.set_cell_pixels((2, 4));
        let mut at = |col, row, kind| {
            let event = Event::Mouse(MouseEvent { col, row, kind });
            input.handle(&event, Instant::now());
        };
        at(3, 1, MouseKind::Moved);
        at(5, 2, MouseKind::Down(MouseButton::Left));
        at(5, 2, MouseKind::WheelUp);
        let mouse = input.mouse();
        assert_eq!((mouse.x, mouse.y), (11.0, 10.0));
        assert_eq!((mouse.dx, mouse.dy), (4.0, 4.0));
        assert_eq!(mouse.wheel, 1);
        assert!(mouse.down(MouseButton::Left) && mouse.pressed(MouseButton::Left));
        input.advance();
        assert_eq!(input.mouse().dx, 0.0);
        assert!(!input.mouse().pressed(MouseButton::Left));
    }

    #[test]
    fn actions_combine_bindings() {
        let mut input = Input::new();
        let now = Instant::now();
        input
            .bind("fire", &["space", "mouse:left", "pad:rt"])
            .unwrap();
        press(&mut input, Key::Char(' '), now);
        input.pad_button(PadButton::RightTrigger, true);
        assert!(input.action_down("fire") && input.action_pressed("fire"));
        input.advance();
        release(&mut input, Key::Char(' '), now);
        // The trigger still holds it.
        assert!(input.action_down("fire") && !input.action_released("fire"));
        input.pad_button(PadButton::RightTrigger, false);
        assert!(input.action_released("fire"));
    }

    #[test]
    fn sticks_are_analog_and_have_a_dead_zone() {
        let mut input = Input::new();
        input.pad_axis(PadAxis::LeftX, 0.1);
        assert_eq!(input.axis("pad:lx-", "pad:lx+"), 0.0);
        input.pad_axis(PadAxis::LeftX, -0.5);
        assert_eq!(input.axis("pad:lx-", "pad:lx+"), -0.5);
        input.bind("left", &["a", "pad:lx-"]).unwrap();
        input.bind("right", &["d", "pad:lx+"]).unwrap();
        assert_eq!(input.axis("left", "right"), -0.5);
    }

    #[test]
    fn gamepad_state_can_be_read_and_actions_unbound() {
        let mut input = Input::new();
        input.pad_button(PadButton::Start, true);
        input.pad_axis(PadAxis::RightY, 0.1);
        assert!(input.pad_down(PadButton::Start) && !input.pad_down(PadButton::A));
        assert_eq!(input.pad_value(PadAxis::RightY), 0.1);
        assert_eq!(input.pad_value(PadAxis::LeftX), 0.0);
        input.bind("menu", &["pad:start"]).unwrap();
        assert!(input.action_down("menu"));
        input.unbind("menu");
        assert!(!input.action_down("menu"));
    }

    #[test]
    fn typed_text_is_collected() {
        let mut input = Input::new();
        for c in "Hi".chars() {
            let mut event = KeyEvent::press(Key::Char(te_core::input::lower(c)));
            event.text = Some(c);
            input.handle(&Event::Key(event), Instant::now());
        }
        assert_eq!(input.text(), "Hi");
        input.advance();
        assert_eq!(input.text(), "");
    }
}
