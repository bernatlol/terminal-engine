//! The 3D nodes (`docs/API.md` §8): `Node3D`, `Camera3D`, `MeshInstance`, lights, `Billboard` and
//! `Environment`. Their script classes are not built yet; `te-scene` has the node kinds.

use crate::engine::{Setup, Shared};
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Node3D", Group::Base),
    ("te.Camera3D", Group::Base),
    ("te.MeshInstance", Group::Base),
    ("te.DirectionalLight", Group::Base),
    ("te.PointLight", Group::Base),
    ("te.SpotLight", Group::Base),
    ("te.AmbientLight", Group::Base),
    ("te.Billboard", Group::Base),
    ("te.Environment", Group::Base),
];

/// The 3D nodes of a run.
pub(crate) struct State {}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {}
    }
}

/// Marks the camera that draws the tree. Not built yet.
pub(crate) fn choose_camera(_e: &mut crate::engine::Engine) {}

/// Makes a 3D node of the class `name`. Not built yet.
pub fn create(_shared: &Shared, name: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented(&format!("te.{name}")))
}
