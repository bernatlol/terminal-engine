//! `Mesh`, `Material` and `GridMap` (`docs/API.md` §8). Not built yet.

use crate::engine::Shared;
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
#[derive(Default)]
pub(crate) struct State {}

/// `Mesh.load(path)`. Not built yet.
pub fn load(_shared: &Shared, _path: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented("Mesh.load"))
}
