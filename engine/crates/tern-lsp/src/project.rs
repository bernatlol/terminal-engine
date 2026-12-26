//! Finding the modules of a project from the folder of a file, as `tern run` would from the folder
//! of its script (`docs/LANGUAGE.md` §9).

use std::path::{Path, PathBuf};

/// Without a `tern.toml`, the script that imports a file may be some folders above it.
const ABOVE: usize = 4;

/// The folders a module of this file may be in: its own and those up to the project's, and then,
/// after them all as `tern run` does, the `packages` of each.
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
    let above = || folder.ancestors().take(project.unwrap_or(ABOVE) + 1);
    let own = above().map(Path::to_path_buf);
    own.chain(above().map(|dir| dir.join("packages"))).collect()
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
    let found = roots(folder);
    if found.iter().any(|dir| dir.join("tern.toml").is_file()) {
        return found;
    }
    // The file's own folder, and its `packages`.
    match found.into_iter().next() {
        Some(own) => vec![own.clone(), own.join("packages")],
        None => Vec::new(),
    }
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
    // What is in `packages` never takes the name of a module of the library, or that of `te`.
    let taken = first == "te" || tern_lang::stdlib_modules().any(|module| module == first);
    let mut found = roots
        .iter()
        .filter(|root| !(taken && root.ends_with("packages")))
        .find_map(|root| in_folder(root, first))?;
    for part in parts {
        found = in_folder(found.package.as_deref()?, part)?;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As `tern run`: `packages` is looked in last, and never for a name of the library or `te`.
    #[test]
    fn what_is_in_packages_comes_after_everything_else() {
        let project = std::env::temp_dir().join(format!("tern-lsp-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&project);
        let write = |name: &str| {
            let file = project.join(name);
            std::fs::create_dir_all(file.parent().expect("a parent")).expect("a folder");
            std::fs::write(file, "").expect("written");
        };
        for name in [
            "tern.toml",
            "own.tern",
            "src/main.tern",
            "packages/own.tern",
            "packages/json.tern",
            "packages/te/__init__.tern",
            "packages/added/__init__.tern",
            "src/packages/added.tern",
        ] {
            write(name);
        }
        let roots = roots(&project.join("src"));
        let file = |name: &str| find(&roots, name).map(|found| found.file);
        assert_eq!(file("own"), Some(project.join("own.tern")));
        assert_eq!(file("json"), None);
        assert_eq!(file("te"), None);
        assert_eq!(file("added"), Some(project.join("src/packages/added.tern")));
        std::fs::remove_dir_all(project).expect("removed");
    }
}
