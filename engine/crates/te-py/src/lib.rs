//! The Python extension module `te._core`: the engine's API (`docs/API.md`) over [`te_api`].
//!
//! Like `tern-bind`, this crate only converts: values of Python to Rust and back, errors of the
//! engine to exceptions, and the engine's calls into scripts ([`host`]). What a function does is in
//! `te-api`. What is naturally Python (the node classes, signals, awaitables and the runner) is in
//! the package `te` of `python/`, so that every object a script makes is one that Python's collector
//! sees.
//!
//! The engine holds Python objects only as the callbacks and coroutines it was given, which are
//! roots like any other; no class of this module holds one.
//!
//! Without the feature `python` there is nothing here, so that the workspace builds on a machine
//! with no Python. See `docs/decisions/022-python-package.md`.

#[cfg(feature = "python")]
mod convert;
#[cfg(feature = "python")]
mod engine;
#[cfg(feature = "python")]
mod host;
#[cfg(feature = "python")]
mod input;
#[cfg(feature = "python")]
mod media;
#[cfg(feature = "python")]
mod nodes;
#[cfg(feature = "python")]
mod pinned;
#[cfg(feature = "python")]
mod screen;
#[cfg(feature = "python")]
mod time;
#[cfg(feature = "python")]
mod values;
#[cfg(feature = "python")]
mod video;

#[cfg(feature = "python")]
use pyo3::prelude::*;

/// The module `te._core`.
#[cfg(feature = "python")]
#[pymodule]
fn _core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    engine::register(module)?;
    values::register(module)?;
    screen::register(module)?;
    input::register(module)?;
    time::register(module)?;
    media::register(module)?;
    video::register(module)?;
    nodes::register(module)?;
    Ok(())
}
