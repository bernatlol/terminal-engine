//! `te.debug` (`docs/API.md` §13) and the F3 overlay.

use glam::DVec3;
use te_gfx::Rgba;
use te_term::CellGrid;

use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::host::MemoryStats;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.debug.overlay", Group::Base),
    ("te.debug.log", Group::Base),
    ("te.debug.draw_line3d", Group::Base),
    ("te.debug.watch", Group::Base),
    ("te.debug.snapshot", Group::Base),
];

/// The debug settings of a run.
#[derive(Default)]
pub(crate) struct State {
    overlay: bool,
}

/// `te.debug.overlay(on)`.
pub fn overlay_on(shared: &Shared, on: bool) {
    shared.with(|e| e.debug.overlay = on);
}

/// F3.
pub(crate) fn toggle(shared: &Shared) {
    shared.with(|e| e.debug.overlay = !e.debug.overlay);
}

/// The F3 panel: frames per second, frame number, steps, nodes and the script's objects.
pub(crate) fn overlay(shared: &Shared, grid: &mut CellGrid, steps: u32, memory: MemoryStats) {
    let lines = shared.with(|e| {
        e.debug.overlay.then(|| {
            vec![
                format!(" fps    {:8.1} ", e.time.fps),
                format!(" frame  {:8} ", e.time.frame),
                format!(" steps  {steps:8} "),
                format!(" nodes  {:8} ", e.node.tree.len()),
                format!(" objects{:8} ", memory.live_objects),
            ]
        })
    });
    if let Some(lines) = lines {
        te_scene::draw_panel(grid, &lines);
    }
}

/// `te.debug.log(...)`: to the console and the log, never to standard output.
pub fn log(shared: &Shared, message: &str) {
    tracing::info!(target: "script", "{message}");
    let owned = shared.with(|e| e.session.window_open());
    if owned {
        crate::console::write(shared, &format!("{message}\n"));
    }
}

/// `te.debug.draw_line3d(a, b, c)`: a line in the 3D world, for one frame (a line asked for in
/// `update` stays until the next logic step). The raycaster does not draw lines.
pub fn draw_line3d(shared: &Shared, a: DVec3, b: DVec3, color: Rgba) -> ApiResult<()> {
    let end = |v: DVec3| {
        (v.is_finite() && v.abs().max_element() <= 1.0e9)
            .then(|| v.as_vec3())
            .ok_or_else(|| {
                ApiError::value(
                    "te.debug.draw_line3d: a coordinate is not a number from -1000000000 to \
                     1000000000",
                )
            })
    };
    let (a, b) = (end(a)?, end(b)?);
    shared.with(|e| e.render3d.add_line(a, b, color));
    Ok(())
}

/// `te.debug.watch(name, value)`. Not built yet.
pub fn watch(_shared: &Shared, _name: &str, _value: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.debug.watch"))
}

/// `te.debug.snapshot(path)`. Not built yet.
pub fn snapshot(_shared: &Shared, _path: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.debug.snapshot"))
}
