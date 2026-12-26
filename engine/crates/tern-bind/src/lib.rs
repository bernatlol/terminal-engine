//! The Tern module `te`: the engine's API (`docs/API.md`) over [`te_api`].
//!
//! This crate only converts: values of scripts to Rust and back, errors of the engine to
//! exceptions, and the engine's calls into scripts ([`host`]). What a function does is in `te-api`.
//!
//! Native plugins are not part of `te`, since Python has no use for them: they are loaded with the
//! module `te_tern` (`plugins.rs`).
//!
//! Each area of the API has a file with its classes and functions and a `register` of its own.
//! [`run_script`] runs a program as `tern run` does; [`register`] adds `te` to a machine of the
//! caller's.

mod app;
mod audio;
mod context;
mod convert;
mod debug;
mod draw;
mod fs;
mod host;
mod image;
mod input;
mod later;
mod math;
mod memory;
mod mesh;
mod node;
mod node2d;
mod node3d;
mod physics;
mod plugins;
mod print;
mod reload;
mod run;
mod screen;
mod text;
mod time;
mod ui;
mod video;

use te_api::Shared;
use tern_lang::{ModuleSpec, Vm};

pub use run::{Machine, RunRequest, run_script, run_script_with, runs_limited, script_of};

static TE: ModuleSpec = ModuleSpec {
    name: "te",
    functions: &[],
    computed: time::COMPUTED,
};

/// Adds the modules `te` and `te_tern` over an engine to a machine. It takes the machine's host state.
pub fn register(vm: &mut Vm, shared: Shared) {
    let ctx = context::Ctx::new(shared);
    vm.set_host(ctx.clone());
    ctx.load_prelude(vm);
    let te = context::module(vm, &TE);
    math::register(vm, &te);
    time::register(vm, &te);
    node::register(vm, &te);
    app::register(vm, &te);
    screen::register(vm, &te);
    draw::register(vm, &te);
    text::register(vm, &te);
    input::register(vm, &te);
    image::register(vm, &te);
    node3d::register(vm, &te);
    node2d::register(vm, &te);
    physics::register(vm, &te);
    ui::register(vm, &te);
    mesh::register(vm, &te);
    audio::register(vm, &te);
    fs::register(vm, &te);
    debug::register(vm, &te);
    video::register(vm, &te);
    later::register(vm, &te);
    plugins::register(vm);
}
