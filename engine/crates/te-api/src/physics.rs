//! Collisions (`docs/API.md` §8: areas, bodies, shapes and queries). The loop already moves dynamic
//! bodies and notices areas through `te_scene::Space`; the script names are not built yet.

use te_scene::Space;

use crate::engine::{Setup, Shared};
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Area", Group::Scene2d),
    ("te.Area3D", Group::Scene2d),
    ("te.Body", Group::Scene2d),
    ("te.Body3D", Group::Scene2d),
    ("te.shapes.Rect", Group::Scene2d),
    ("te.shapes.Circle", Group::Scene2d),
    ("te.shapes.Box", Group::Scene2d),
    ("te.shapes.Sphere", Group::Scene2d),
    ("te.shapes.Capsule", Group::Scene2d),
    ("te.physics.raycast", Group::Scene2d),
    ("te.physics.overlap", Group::Scene2d),
];

/// The physics of a run.
pub(crate) struct State {
    space: Space,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {
            space: Space::default(),
        }
    }
}

/// One step: the signals it causes are delivered by the caller.
pub(crate) fn step(shared: &Shared, dt: f64) {
    shared.with(|e| e.physics.space.step(&mut e.node.tree, dt));
}

/// `te.physics.raycast(...)`. Not built yet.
pub fn raycast(_shared: &Shared) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.physics.raycast"))
}

/// `te.physics.overlap(...)`. Not built yet.
pub fn overlap(_shared: &Shared) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.physics.overlap"))
}
