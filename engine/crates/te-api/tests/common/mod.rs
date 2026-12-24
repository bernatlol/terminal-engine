//! What the tests share: folders, engines and a way to look at frames.

#![allow(dead_code)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use te_api::project::Project;
use te_api::session::{HookActions, RunHooks};
use te_api::{Launch, Shared};
use te_term::CellGrid;

/// A canonical path spelled as the engine gives paths to programs: without the `\\?\` that
/// Windows puts in front, after which `/` and `..` are no longer read.
fn ordinary(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) => PathBuf::from(rest),
        None => path,
    }
}

/// A folder of its own, removed when dropped.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Folder {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let n = MADE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("te-api-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        // Without links on the way, so that paths compare as the engine resolves them.
        Folder(ordinary(std::fs::canonicalize(path).unwrap()))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A headless engine that stops after `frames` frames.
pub fn headless(frames: u64) -> Launch {
    let mut launch = Launch::headless(Project::bare(std::env::temp_dir()));
    launch.options.frames = Some(frames);
    launch
}

pub fn engine(frames: u64) -> Shared {
    Shared::new(headless(frames))
}

/// Keeps every frame.
#[derive(Clone, Default)]
pub struct Frames(pub Rc<RefCell<Vec<CellGrid>>>);

impl RunHooks for Frames {
    fn after_frame(&mut self, _frame: u64, grid: &CellGrid) -> HookActions {
        self.0.borrow_mut().push(grid.clone());
        HookActions::default()
    }
}

impl Frames {
    pub fn last(&self) -> CellGrid {
        self.0.borrow().last().expect("no frame").clone()
    }

    pub fn text(&self) -> String {
        te_gfx::raster::to_text(&self.last())
    }
}

/// Runs a closure as the hooks.
pub struct Hook<F: FnMut(u64, &CellGrid) -> HookActions>(pub F);

impl<F: FnMut(u64, &CellGrid) -> HookActions> RunHooks for Hook<F> {
    fn after_frame(&mut self, frame: u64, grid: &CellGrid) -> HookActions {
        (self.0)(frame, grid)
    }
}

/// Compares the picture of a grid with the reference called `name`.
pub fn golden(name: &str, grid: &CellGrid) {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let reference = repository.join(format!("tests/golden/{name}.png"));
    let picture = te_gfx::raster::render(grid);
    if std::env::var_os("TE_UPDATE_GOLDEN").is_some() {
        te_gfx::io::save_png(&picture, &reference).unwrap();
        return;
    }
    if te_gfx::io::load(&reference).ok().as_ref() != Some(&picture) {
        let out = repository.join("out/golden");
        std::fs::create_dir_all(&out).unwrap();
        te_gfx::io::save_png(&picture, out.join(format!("{name}.png"))).unwrap();
        panic!("{name} differs from the reference; see {}", out.display());
    }
}
