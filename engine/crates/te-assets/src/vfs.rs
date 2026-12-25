//! The virtual file system: one set of names over the project folder, `.ternpak` archives and the
//! files built into the program.
//!
//! A name is a relative path with `/` (a `\` is read as `/`), such as `sprites/hero.png`, or
//! `res://name` for a built-in file. A name cannot reach outside the project: absolute paths, drive
//! letters and `..` that climbs out are refused, and so is a file that a link takes out of the
//! folder.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use zip::ZipArchive;

use crate::AssetError;

/// Largest file that is read whole, from disk or out of an archive.
pub const MAX_FILE: u64 = 256 * 1024 * 1024;

const BUILT_IN: &str = "res://";

/// A mounted archive.
struct Pak {
    archive: Mutex<ZipArchive<BufReader<File>>>,
    /// Position of each file in the archive, by its normalised name.
    names: BTreeMap<String, usize>,
}

/// Where a name was found.
enum Found<'a> {
    BuiltIn(&'a [u8]),
    Disk(PathBuf),
    /// A file of the pak that the program came in (see [`te_pak::mount`]).
    Game(PathBuf),
    /// A link of the project folder that ends outside it.
    Outside,
    Packed(&'a Pak, usize),
}

/// The virtual file system. A file of the project folder wins over the same name in an archive, and
/// an archive mounted later wins over an earlier one.
#[derive(Default)]
pub struct Vfs {
    root: Option<PathBuf>,
    paks: Vec<Pak>,
    built_in: BTreeMap<String, Cow<'static, [u8]>>,
}

impl std::fmt::Debug for Vfs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vfs")
            .field("root", &self.root)
            .field("paks", &self.paks.len())
            .field("built_in", &self.built_in.len())
            .finish()
    }
}

/// Whether following the links of `path`, which is there, ends outside the folder `root`.
fn leads_outside(root: &Path, path: &Path) -> bool {
    // A system that cannot tell where the project is (some virtual drives) is left alone.
    let Ok(root) = std::fs::canonicalize(root) else {
        return false;
    };
    !std::fs::canonicalize(path).is_ok_and(|target| target.starts_with(root))
}

/// The name in its one spelling, or why it cannot be a name.
pub(crate) fn normalise(name: &str) -> Result<String, AssetError> {
    let (prefix, path) = match name.strip_prefix(BUILT_IN) {
        Some(rest) => (BUILT_IN, rest),
        None => ("", name),
    };
    let refuse = |why| Err(AssetError::new(name, why));
    if path.starts_with(['/', '\\']) {
        return refuse("an absolute path: assets are named from the project folder");
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return refuse("outside the project folder");
                }
            }
            // A drive letter, or a hidden stream of a Windows file.
            _ if part.contains([':', '\0']) => return refuse("not a file name"),
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return refuse("not a file name");
    }
    Ok(format!("{prefix}{}", parts.join("/")))
}

fn read_limited(source: impl Read, name: &str) -> Result<Vec<u8>, AssetError> {
    let mut bytes = Vec::new();
    // Not trusting the size an archive declares: a small file can unpack into an enormous one.
    source
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AssetError::new(name, e))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(AssetError::new(name, "larger than 256 MB"));
    }
    Ok(bytes)
}

impl Vfs {
    /// Files of the folder `root`, the project. It is remembered as a full path.
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        let root = if root.as_os_str().is_empty() {
            Path::new(".")
        } else {
            root
        };
        Self {
            root: Some(std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf())),
            ..Self::default()
        }
    }

    /// No project folder: only archives and built-in files, as in a packaged program.
    pub fn without_folder() -> Self {
        Self::default()
    }

    /// The project folder.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Adds the files of a `.ternpak` (a zip file).
    pub fn mount_pak(&mut self, path: impl AsRef<Path>) -> Result<(), AssetError> {
        let path = path.as_ref();
        let shown = path.display().to_string();
        let metadata = std::fs::metadata(path).map_err(|e| AssetError::new(&shown, e))?;
        if !metadata.is_file() {
            return Err(AssetError::new(&shown, "not a file"));
        }
        let file = File::open(path).map_err(|e| AssetError::new(&shown, e))?;
        let archive =
            ZipArchive::new(BufReader::new(file)).map_err(|e| AssetError::new(&shown, e))?;
        let mut names = BTreeMap::new();
        for index in 0..archive.len() {
            let Some(Ok(entry)) = archive.name_for_index(index) else {
                continue;
            };
            // Folders, and names that would mean something else on disk, are left out.
            if !entry.ends_with(['/', '\\'])
                && let Ok(name) = normalise(&entry)
                && !name.starts_with(BUILT_IN)
            {
                names.insert(name, index);
            }
        }
        self.paks.push(Pak {
            archive: Mutex::new(archive),
            names,
        });
        Ok(())
    }

    /// Adds the built-in file `res://name`.
    pub fn add_built_in(
        &mut self,
        name: &str,
        bytes: impl Into<Cow<'static, [u8]>>,
    ) -> Result<(), AssetError> {
        let name = name.strip_prefix(BUILT_IN).unwrap_or(name);
        let name = normalise(&format!("{BUILT_IN}{name}"))?;
        self.built_in.insert(name, bytes.into());
        Ok(())
    }

    /// `name` is already normalised.
    fn find(&self, name: &str) -> Option<Found<'_>> {
        if name.starts_with(BUILT_IN) {
            return self.built_in.get(name).map(|b| Found::BuiltIn(b));
        }
        if let Some(root) = &self.root {
            let path = root.join(name);
            // Anything that is there counts, so that a folder or a device is reported as such.
            if path.exists() {
                return Some(if leads_outside(root, &path) {
                    Found::Outside
                } else {
                    Found::Disk(path)
                });
            }
            if te_pak::only_packed(&path) {
                return Some(Found::Game(path));
            }
        }
        self.paks
            .iter()
            .rev()
            .find_map(|pak| pak.names.get(name).map(|&i| Found::Packed(pak, i)))
    }

    /// Whether there is a file called `name`.
    pub fn exists(&self, name: &str) -> bool {
        normalise(name).is_ok_and(|name| match self.find(&name) {
            Some(Found::Disk(path)) => path.is_file(),
            Some(Found::Game(path)) => te_pak::is_file(path),
            Some(Found::BuiltIn(_) | Found::Packed(..)) => true,
            Some(Found::Outside) | None => false,
        })
    }

    /// The contents of the file called `name`.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, AssetError> {
        let name = normalise(name)?;
        match self.find(&name) {
            None => Err(AssetError::new(&name, "no such file")),
            Some(Found::Outside) => Err(AssetError::new(
                &name,
                "a link that leads outside the project folder",
            )),
            Some(Found::BuiltIn(bytes)) => Ok(bytes.to_vec()),
            Some(Found::Game(path)) => te_pak::read(&path).map_err(|e| AssetError::new(&name, e)),
            Some(Found::Disk(path)) => {
                // Asked before opening: opening a pipe waits for someone to write to it.
                let metadata = std::fs::metadata(&path).map_err(|e| AssetError::new(&name, e))?;
                if !metadata.is_file() {
                    return Err(AssetError::new(&name, "not a file"));
                }
                let file = File::open(&path).map_err(|e| AssetError::new(&name, e))?;
                read_limited(file, &name)
            }
            Some(Found::Packed(pak, index)) => {
                let mut archive = pak.archive.lock().unwrap_or_else(PoisonError::into_inner);
                let entry = archive
                    .by_index(index)
                    .map_err(|e| AssetError::new(&name, e))?;
                read_limited(entry, &name)
            }
        }
    }

    /// The path on disk of `name`, when it is a file of the project folder: for what is read as it
    /// is used, and for watching.
    pub fn disk_path(&self, name: &str) -> Option<PathBuf> {
        match self.find(&normalise(name).ok()?)? {
            Found::Disk(path) => Some(path),
            _ => None,
        }
    }

    /// Where `name` would be on disk, whether or not it is there.
    pub(crate) fn would_be_at(&self, name: &str) -> Option<PathBuf> {
        if name.starts_with(BUILT_IN) {
            return None;
        }
        self.root.as_ref().map(|root| root.join(name))
    }
}
