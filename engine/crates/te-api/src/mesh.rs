//! `Mesh`, `Material` and `GridMap` (`docs/API.md` §8). Not built yet.

use crate::engine::{Setup, Shared};
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Mesh", Group::Base),
    ("Mesh.cube", Group::Base),
    ("Mesh.sphere", Group::Base),
    ("Mesh.plane", Group::Base),
    ("Mesh.cylinder", Group::Base),
    ("Mesh.load", Group::Base),
    ("Mesh.from_arrays", Group::Base),
    ("te.Material", Group::Base),
    ("te.GridMap", Group::Base),
];

/// The meshes of a run.
pub(crate) struct State {}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {}
    }
}

/// `Mesh.load(path)`. Not built yet.
pub fn load(_shared: &Shared, _path: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented("Mesh.load"))
}
