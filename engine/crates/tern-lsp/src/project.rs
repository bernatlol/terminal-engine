//! Finding the modules of a project from the folder of a file, as `tern run` would from the folder
//! of its script (`docs/LANGUAGE.md` §9).

use std::path::{Path, PathBuf};

/// Without a `tern.toml`, the script that imports a file may be some folders above it.
const ABOVE: usize = 4;

/// The folders a module of this file may be in: its own, those up to the project's, and the
/// `packages` of each.
pub(crate) fn roots(folder: &Path) -> Vec<PathBuf> {
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    let project = folder
        .ancestors()
        .position(|dir| dir.join("tern.toml").is_file());
    let mut found = Vec::new();
    for dir in folder.ancestors().take(project.unwrap_or(ABOVE) + 1) {
        found.push(dir.to_path_buf());
        found.push(dir.join("packages"));
    }
    found
}

/// Whether the folder has an entry with exactly this name: capital letters count, also where the
/// file system ignores them.
fn has_entry(folder: &Path, name: &str) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_str() == Some(name))
    })
}

/// A module of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// The file that runs: `name.tern` or the `__init__.tern` of a package.
    pub file: PathBuf,
    /// The folder of a package, where its modules are.
    pub package: Option<PathBuf>,
}

/// The folders whose modules are offered while typing: without a `tern.toml`, only the file's own.
pub(crate) fn near(folder: &Path) -> Vec<PathBuf> {
    let mut found = roots(folder);
    if !found.iter().any(|dir| dir.join("tern.toml").is_file()) {
        found.truncate(2);
    }
    found
}

/// The module or package with this name directly in a folder.
fn in_folder(folder: &Path, name: &str) -> Option<Found> {
    let package = folder.join(name);
    if package.join("__init__.tern").is_file() && has_entry(folder, name) {
        return Some(Found {
            file: package.join("__init__.tern"),
            package: Some(package),
        });
    }
    let file = folder.join(format!("{name}.tern"));
    (file.is_file() && has_entry(folder, &format!("{name}.tern"))).then_some(Found {
        file,
        package: None,
    })
}

/// `a.b.c` in the first folder that has `a`.
pub(crate) fn find(roots: &[PathBuf], dotted: &str) -> Option<Found> {
    let mut parts = dotted.split('.');
    let first = parts.next()?;
    let mut found = roots.iter().find_map(|root| in_folder(root, first))?;
    for part in parts {
        found = in_folder(found.package.as_deref()?, part)?;
    }
    Some(found)
}
