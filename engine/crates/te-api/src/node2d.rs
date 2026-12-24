//! The 2D nodes and the game nodes (`Node2D`, `Sprite`, `AnimatedSprite`, `Label`, `TileMap`,
//! `Camera2D`, `Particles`, `AudioSource`, `Timer`). Their script classes are not built yet;
//! `te-scene` has the node kinds.

use crate::engine::{Setup, Shared};
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Node2D", Group::Scene2d),
    ("te.Sprite", Group::Scene2d),
    ("te.AnimatedSprite", Group::Scene2d),
    ("te.Label", Group::Scene2d),
    ("te.TileMap", Group::Scene2d),
    ("te.Camera2D", Group::Scene2d),
    ("te.Particles", Group::Scene2d),
    ("te.AudioSource", Group::Scene2d),
    ("te.Timer", Group::Scene2d),
];

/// The 2D nodes of a run.
pub(crate) struct State {}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {}
    }
}

/// Makes a node of the class `name`. Not built yet.
pub fn create(_shared: &Shared, name: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented(&format!("te.{name}")))
}
