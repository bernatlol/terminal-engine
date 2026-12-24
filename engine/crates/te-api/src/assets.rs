//! Loading the files of a program: inside the project through `te-assets` (shared, reloaded when they
//! change), and permitted files outside it directly (not reloaded).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use te_assets::{Asset, Assets, MAX_FILE, Vfs};
use te_audio::Sound;
use te_gfx::Framebuffer;

use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::host::Change;
use crate::permissions::{self, Access};
use crate::project::Project;

/// The assets of a run.
pub(crate) struct State {
    pub assets: Assets,
}

impl State {
    pub(crate) fn new(project: &Project) -> Self {
        State {
            assets: Assets::new(Vfs::new(&project.root)),
        }
    }
}

/// Where a file that a script names is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A file of the project, by its asset name.
    Project(String),
    /// A permitted file outside the project folder.
    Outside(PathBuf),
}

/// Finds the file that a script names, checking the permission for one outside the project.
pub fn source(shared: &Shared, function: &str, path: &str) -> ApiResult<Source> {
    if path.starts_with("res://") {
        return Ok(Source::Project(path.to_string()));
    }
    let resolved = permissions::check(shared, function, path, Access::Asset)?;
    let root = shared.with(|e| e.permissions.root.clone());
    match resolved.strip_prefix(&root) {
        Ok(name) => {
            let name = name.to_str().ok_or_else(|| {
                ApiError::value(format!("{function}: the name is not valid text: {path}"))
            })?;
            Ok(Source::Project(name.replace('\\', "/")))
        }
        Err(_) => Ok(Source::Outside(resolved)),
    }
}

fn missing(function: &str, path: &str) -> ApiError {
    ApiError::file_not_found(format!("{function}: no such file: {path}"))
}

/// The bytes of a permitted file outside the project.
fn read_outside(function: &str, path: &Path) -> ApiResult<Vec<u8>> {
    let shown = permissions::shown(path);
    let metadata = std::fs::metadata(path).map_err(|_| missing(function, &shown))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return Err(ApiError::os(format!("{function}: cannot read {shown}")));
    }
    std::fs::read(path).map_err(|e| ApiError::os(format!("{function}: {shown}: {e}")))
}

/// A decoded file: an asset of the project, or the value of a file from outside it.
#[derive(Debug, Clone)]
pub enum Loaded<T> {
    /// Shared, and replaced when the file changes.
    Asset(Asset<T>),
    /// Fixed.
    Owned(Arc<T>),
}

impl<T> Loaded<T> {
    /// The contents as they are now.
    pub fn get(&self) -> Arc<T> {
        match self {
            Loaded::Asset(asset) => asset.get(),
            Loaded::Owned(value) => value.clone(),
        }
    }

    /// Goes up each time the contents change.
    pub fn version(&self) -> u64 {
        match self {
            Loaded::Asset(asset) => asset.version(),
            Loaded::Owned(_) => 0,
        }
    }
}

fn load<T>(
    shared: &Shared,
    function: &str,
    path: &str,
    from_project: impl FnOnce(&mut Assets, &str) -> Result<Asset<T>, te_assets::AssetError>,
    from_bytes: impl FnOnce(Vec<u8>) -> Result<T, String>,
) -> ApiResult<Loaded<T>> {
    match source(shared, function, path)? {
        Source::Project(name) => shared.with(|e| {
            let assets = &mut e.assets.assets;
            let exists = assets.vfs().exists(&name);
            from_project(assets, &name)
                .map(Loaded::Asset)
                .map_err(|error| {
                    if exists {
                        ApiError::value(format!("{function}: {error}"))
                    } else {
                        missing(function, path)
                    }
                })
        }),
        Source::Outside(file) => {
            let bytes = read_outside(function, &file)?;
            // A decoder that panics on a damaged file must not take the program with it.
            te_core::panic::contain(|| from_bytes(bytes))
                .unwrap_or_else(|| Err("this file cannot be decoded".into()))
                .map(|value| Loaded::Owned(Arc::new(value)))
                .map_err(|error| ApiError::value(format!("{function}: {path}: {error}")))
        }
    }
}

/// Loads a picture.
pub fn image(shared: &Shared, function: &str, path: &str) -> ApiResult<Loaded<Framebuffer>> {
    load(shared, function, path, Assets::image, |bytes| {
        te_gfx::io::load_bytes(&bytes, path).map_err(|e| e.to_string())
    })
}

/// Loads a sound.
pub fn sound(shared: &Shared, function: &str, path: &str) -> ApiResult<Loaded<Sound>> {
    load(shared, function, path, Assets::sound, |bytes| {
        Sound::from_bytes(bytes).map_err(|e| e.to_string())
    })
}

/// Loads a file as it is (fonts, data).
pub fn bytes(shared: &Shared, function: &str, path: &str) -> ApiResult<Loaded<Vec<u8>>> {
    load(shared, function, path, Assets::bytes, Ok)
}

/// Turns on hot reload of assets.
pub(crate) fn watch(shared: &Shared) {
    shared.with(|e| e.assets.assets.watch());
}

/// Asks to be told when a file of the project changes, such as a script.
pub fn watch_file(shared: &Shared, name: &str) -> ApiResult<()> {
    shared
        .with(|e| e.assets.assets.watch_file(name))
        .map_err(|e| ApiError::value(e.to_string()))
}

/// Reloads what changed on disk and says what did.
pub(crate) fn poll(shared: &Shared) -> Vec<Change> {
    shared.with(|e| {
        let changes = e.assets.assets.poll();
        changes
            .into_iter()
            .map(|change| Change {
                path: e.permissions.root.join(change.path),
                error: change.error,
            })
            .collect()
    })
}
