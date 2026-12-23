//! Nodes that are neither a picture nor a shape on screen: bodies, areas, timers and sounds.

use glam::DVec3;
use te_physics::{CharacterConfig, Shape};

use crate::tree::{NodeKind, Place, StepContext, Transform2, Transform3};

/// How a body moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BodyKind {
    /// Does not move.
    Static,
    /// Moves when the game moves it, with `move_and_slide`.
    #[default]
    Kinematic,
    /// Falls with gravity by itself and stops on what it meets.
    Dynamic,
}

/// A solid thing. Its shape is centered on the node and is not turned or scaled with it.
/// `Body` in 2D, `Body3D` in 3D.
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    /// Its form.
    pub shape: Shape,
    /// How it moves.
    pub kind: BodyKind,
    /// Speed, used by `move_and_slide`.
    pub velocity: DVec3,
    /// Stood on something after the last move.
    pub on_floor: bool,
    /// Touched a wall in the last move.
    pub on_wall: bool,
    /// Touched a ceiling in the last move.
    pub on_ceiling: bool,
    /// The layers it is in.
    pub layer: u32,
    /// The layers it collides with.
    pub mask: u32,
    /// Slopes, steps and such.
    pub config: CharacterConfig,
    planar: bool,
}

impl Body {
    fn new(shape: Shape, kind: BodyKind, planar: bool) -> Self {
        Self {
            shape,
            kind,
            velocity: DVec3::ZERO,
            on_floor: false,
            on_wall: false,
            on_ceiling: false,
            layer: 1,
            mask: 1,
            config: if planar {
                CharacterConfig::new_2d()
            } else {
                CharacterConfig::new_3d()
            },
            planar,
        }
    }

    /// A 2D body.
    pub fn new_2d(shape: Shape, kind: BodyKind) -> Self {
        Self::new(shape, kind, true)
    }

    /// A 3D body.
    pub fn new_3d(shape: Shape, kind: BodyKind) -> Self {
        Self::new(shape, kind, false)
    }

    /// Whether it is a 2D body.
    pub fn is_2d(&self) -> bool {
        self.planar
    }
}

fn place(planar: bool) -> Place {
    if planar {
        Place::D2(Transform2::default())
    } else {
        Place::D3(Transform3::default())
    }
}

impl NodeKind for Body {
    fn type_name(&self) -> &'static str {
        if self.planar { "Body" } else { "Body3D" }
    }

    fn place(&self) -> Place {
        place(self.planar)
    }
}

/// A region that notices the bodies in it (`body_entered`, `body_exited`) and stops nothing.
/// `Area` in 2D, `Area3D` in 3D.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    /// Its form.
    pub shape: Shape,
    /// The layers it is in.
    pub layer: u32,
    /// The layers whose bodies it notices.
    pub mask: u32,
    planar: bool,
}

impl Area {
    /// A 2D area.
    pub fn new_2d(shape: Shape) -> Self {
        Self {
            shape,
            layer: 1,
            mask: 1,
            planar: true,
        }
    }

    /// A 3D area.
    pub fn new_3d(shape: Shape) -> Self {
        Self {
            planar: false,
            ..Self::new_2d(shape)
        }
    }

    /// Whether it is a 2D area.
    pub fn is_2d(&self) -> bool {
        self.planar
    }
}

impl NodeKind for Area {
    fn type_name(&self) -> &'static str {
        if self.planar { "Area" } else { "Area3D" }
    }

    fn place(&self) -> Place {
        place(self.planar)
    }
}

/// Emits `timeout` after `wait_time` seconds, once or again and again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timer {
    /// Seconds to wait.
    pub wait_time: f64,
    /// Stops after the first time.
    pub one_shot: bool,
    elapsed: f64,
    running: bool,
}

impl Timer {
    /// A timer that is not running yet.
    pub fn new(wait_time: f64, one_shot: bool) -> Self {
        Self {
            wait_time,
            one_shot,
            elapsed: 0.0,
            running: false,
        }
    }

    /// Starts counting from zero.
    pub fn start(&mut self) {
        self.elapsed = 0.0;
        self.running = true;
    }

    /// Stops counting.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Whether it is counting.
    pub fn is_running(&self) -> bool {
        self.running
    }
}

impl NodeKind for Timer {
    fn type_name(&self) -> &'static str {
        "Timer"
    }

    fn step(&mut self, context: &mut StepContext<'_>, dt: f64) {
        if !self.running || self.wait_time.is_nan() {
            return;
        }
        self.elapsed += dt;
        // The small extra makes 0.5 s at 60 steps per second exactly 30 steps.
        if self.elapsed + 1.0e-9 < self.wait_time {
            return;
        }
        if self.one_shot {
            self.running = false;
        } else {
            // At most once per step, however short the wait.
            self.elapsed = (self.elapsed - self.wait_time).clamp(0.0, self.wait_time.max(0.0));
        }
        context.emit("timeout");
    }
}

/// A sound in the world. The tree only keeps what should be playing; the audio output is the
/// business of whoever runs the game.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSource {
    /// Name of the sound asset.
    pub sound: String,
    /// Loudness, 1 = as is.
    pub volume: f64,
    /// Speed of playback, 1 = as is.
    pub pitch: f64,
    /// Starts over when it ends.
    pub looped: bool,
    /// Louder and to a side according to where it is.
    pub spatial: bool,
    playing: bool,
    starts: u64,
}

impl AudioSource {
    /// A silent source of a sound.
    pub fn new(sound: impl Into<String>) -> Self {
        Self {
            sound: sound.into(),
            volume: 1.0,
            pitch: 1.0,
            looped: false,
            spatial: false,
            playing: false,
            starts: 0,
        }
    }

    /// Plays from the start.
    pub fn play(&mut self) {
        self.playing = true;
        self.starts += 1;
    }

    /// Stops.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Whether it should be heard.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Changes every time [`AudioSource::play`] is called.
    pub fn starts(&self) -> u64 {
        self.starts
    }
}

impl NodeKind for AudioSource {
    fn type_name(&self) -> &'static str {
        "AudioSource"
    }
}
