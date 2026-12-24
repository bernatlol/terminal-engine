//! `te.debug` (`docs/API.md` §13) and the F3 overlay.

use std::path::{Path, PathBuf};

use glam::DVec3;
use te_gfx::{Rgba, raster};
use te_term::CellGrid;

use crate::console::{cut, printable};
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::host::MemoryStats;
use crate::permissions::{self, Access};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.debug.overlay", Group::Base),
    ("te.debug.log", Group::Base),
    ("te.debug.draw_line3d", Group::Base),
    ("te.debug.watch", Group::Base),
    ("te.debug.snapshot", Group::Base),
];

/// Most names that `watch` keeps.
const MOST_WATCHED: usize = 64;
/// Widest line of a watched value, in cells.
const WATCH_WIDTH: usize = 48;
/// Most snapshots asked for in one frame.
const MOST_SNAPSHOTS: usize = 16;

/// The kinds of file that `te.debug.snapshot` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Png,
    Text,
    Ansi,
}

/// The debug settings of a run.
#[derive(Default)]
pub(crate) struct State {
    overlay: bool,
    /// Names and values of `watch`, in the order first given.
    watched: Vec<(String, String)>,
    /// Snapshots to be written when the frame has been composed.
    snapshots: Vec<(PathBuf, Format)>,
}

/// `te.debug.overlay(on)`.
pub fn overlay_on(shared: &Shared, on: bool) {
    shared.with(|e| e.debug.overlay = on);
}

/// F3.
pub(crate) fn toggle(shared: &Shared) {
    shared.with(|e| e.debug.overlay = !e.debug.overlay);
}

/// The F3 panel: frames per second, frame number, steps, nodes, the script's objects and the watched
/// values. It is the last thing put on a frame, so what `snapshot` asked for is written here.
pub(crate) fn overlay(shared: &Shared, grid: &mut CellGrid, steps: u32, memory: MemoryStats) {
    let lines = shared.with(|e| {
        e.debug.overlay.then(|| {
            let mut lines = vec![
                format!(" fps    {:8.1} ", e.time.fps),
                format!(" frame  {:8} ", e.time.frame),
                format!(" steps  {steps:8} "),
                format!(" nodes  {:8} ", e.node.tree.len()),
                format!(" objects{:8} ", memory.live_objects),
            ];
            for (name, value) in &e.debug.watched {
                let line = cut(&format!("{name}  {value}"), WATCH_WIDTH);
                lines.push(format!(" {line} "));
            }
            // One block: every line as wide as the widest.
            let width = lines.iter().map(|l| te_ui::text::text_width(l)).max();
            for line in &mut lines {
                let short = width.unwrap_or(0) - te_ui::text::text_width(line);
                line.extend(std::iter::repeat_n(' ', short));
            }
            lines
        })
    });
    if let Some(lines) = lines {
        te_scene::draw_panel(grid, &lines);
    }
    let asked = shared.with(|e| std::mem::take(&mut e.debug.snapshots));
    write_all(shared, asked, grid);
}

/// Writes what was asked for after the last frame, in `exit` for instance.
pub(crate) fn window_closed(shared: &Shared) {
    let asked = shared.with(|e| std::mem::take(&mut e.debug.snapshots));
    if asked.is_empty() {
        return;
    }
    let grid = screen_now(shared);
    write_all(shared, asked, &grid);
}

/// The screen as it is, with the text written so far, for when no frame is being made.
fn screen_now(shared: &Shared) -> CellGrid {
    shared.with(|e| {
        let depth = e.screen.depth();
        e.text.clone().flush(&mut e.screen.screen, depth);
        let screen = &e.screen.screen;
        let mut grid = CellGrid::new(screen.cols(), screen.rows());
        e.screen.compose(&mut grid);
        grid
    })
}

/// Writes snapshots of a window; a failure can only be told.
fn write_all(shared: &Shared, asked: Vec<(PathBuf, Format)>, grid: &CellGrid) {
    for (file, format) in asked {
        if let Err(error) = write(&file, format, grid) {
            let message = format!("te.debug.snapshot: {}: {error}\n", file.display());
            tracing::warn!("{message}");
            crate::console::write_error(shared, &message);
        }
    }
}

fn write(file: &Path, format: Format, grid: &CellGrid) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    match format {
        Format::Png => {
            te_gfx::io::save_png(&raster::render(grid), file).map_err(std::io::Error::other)
        }
        Format::Text => std::fs::write(file, raster::to_text(grid)),
        Format::Ansi => std::fs::write(file, crate::headless::ansi(grid)),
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

/// `te.debug.watch(name, value)`: shown in the F3 panel with the last value given for the name. The
/// binding passes the value as `str()` shows it.
pub fn watch(shared: &Shared, name: &str, value: &str) {
    // Only what can show is kept.
    let short = |text: &str, most: usize| {
        let text: String = text.chars().take(4 * most).collect();
        printable(&text.replace('\n', " "))
            .chars()
            .take(most)
            .collect::<String>()
    };
    let (name, value) = (short(name, 32), short(value, 200));
    shared.with(|e| {
        let watched = &mut e.debug.watched;
        match watched.iter().position(|(n, _)| *n == name) {
            Some(at) => watched[at].1 = value,
            None if watched.len() < MOST_WATCHED => watched.push((name, value)),
            None => {}
        }
    });
}

/// `te.debug.snapshot(path)`: what is on the screen, as a PNG picture (`.png`), plain text (`.txt`) or
/// colored text (`.ans`). While a window is open it is written when the frame being made is ready,
/// overlays included; a failure then goes to the console. Under `out/` of the project no permission is
/// needed.
pub fn snapshot(shared: &Shared, path: &str) -> ApiResult<()> {
    let function = "te.debug.snapshot";
    let extension = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let format = match extension.as_deref() {
        Some("png") => Format::Png,
        Some("txt") => Format::Text,
        Some("ans") => Format::Ansi,
        _ => {
            return Err(ApiError::value(format!(
                "{function}: the name must end in .png, .txt or .ans, not {path:?}"
            )));
        }
    };
    let file = permissions::check(shared, function, path, Access::Snapshot)?;
    if shared.with(|e| e.ledger.discards_writes()) {
        return Ok(());
    }
    if crate::app::running(shared) {
        shared.with(|e| {
            if e.debug.snapshots.len() < MOST_SNAPSHOTS {
                e.debug.snapshots.push((file, format));
            }
        });
        return Ok(());
    }
    write(&file, format, &screen_now(shared))
        .map_err(|e| ApiError::os(format!("{function}: {path}: {e}")))
}
