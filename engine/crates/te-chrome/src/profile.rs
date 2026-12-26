//! The browser's own folder, made for one run and deleted after it. The profile of the user is never
//! used.
//!
//! The folder is `tern-browser-<process>-<random>` in the temporary folder, readable only by its owner.
//! If the program ends without being able to delete it (killed outright, power cut), the next run does.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// How the names of the folders start.
const PREFIX: &str = "tern-browser-";
/// A file that says a folder is one of ours.
const MARKER: &str = "tern-profile";
/// Where the browser is told to put what it keeps about a crash, which names the pages open then, and
/// what it would keep in the user's folder of settings.
const CRASHES: &str = "crashes";
const CONFIG: &str = "config";
/// Longest time spent trying to delete a folder.
const DELETING: Duration = Duration::from_secs(10);

/// Creates the folder of a new profile in `parent`.
pub(crate) fn create(parent: &Path) -> io::Result<PathBuf> {
    let parent = std::path::absolute(parent)?;
    let process = std::process::id();
    for _ in 0..16 {
        // The keys of a `RandomState` are random, so the name cannot be guessed.
        let random = RandomState::new().build_hasher().finish();
        let path = parent.join(format!("{PREFIX}{process}-{random:016x}"));
        match make_private(&path) {
            Ok(()) => {
                if let Err(e) = fill(&path) {
                    remove(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("no folder for the browser could be made"))
}

/// Makes a folder that must not exist yet, for its owner only. On Windows the temporary folder is
/// already the user's own.
fn make_private(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}

/// The variables that keep in the profile what the browser would else leave outside of it. The first
/// moves the reports of crashes on every system it is known to; the second what Chrome and Chromium on
/// Linux keep beside the profile they are given.
pub(crate) fn variables(profile: &Path) -> [(&'static str, PathBuf); 2] {
    [
        ("BREAKPAD_DUMP_LOCATION", profile.join(CRASHES)),
        ("CHROME_CONFIG_HOME", profile.join(CONFIG)),
    ]
}

/// The marker, the folder for files and the settings the browser starts with.
fn fill(profile: &Path) -> io::Result<()> {
    fs::write(profile.join(MARKER), b"")?;
    let downloads = profile.join("downloads");
    make_private(&downloads)?;
    make_private(&profile.join("Default"))?;
    make_private(&profile.join(CRASHES))?;
    make_private(&profile.join(CONFIG))?;
    // Downloads are refused over the control connection. Should one get through all the same, it stays
    // in this folder and goes with it.
    let folder = serde_json::json!(downloads.to_string_lossy());
    let settings = serde_json::json!({
        "download": { "default_directory": folder, "prompt_for_download": false },
        "savefile": { "default_directory": folder },
    });
    fs::write(profile.join("Default/Preferences"), settings.to_string())
}

/// Deletes the folder. A browser that has just ended may still be letting go of its files, so it is
/// tried for a while.
pub(crate) fn remove(profile: &Path) {
    let start = Instant::now();
    loop {
        match fs::remove_dir_all(profile) {
            Ok(()) => return,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(e) if start.elapsed() >= DELETING => {
                tracing::warn!("could not delete {}: {e}", profile.display());
                return;
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The process that made the folder of this name.
fn owner(name: &str) -> Option<u32> {
    let (process, random) = name.strip_prefix(PREFIX)?.split_once('-')?;
    (random.len() == 16 && random.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| process.parse().ok())
        .flatten()
}

/// Deletes the folders in `parent` that runs which are over have left behind.
pub(crate) fn sweep(parent: &Path, alive: impl Fn(u32) -> bool) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(process) = entry.file_name().to_str().and_then(owner) else {
            continue;
        };
        let path = entry.path();
        // Not a link to somewhere else, and on Unix not the folder of another user.
        let Ok(found) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !found.is_dir() || !is_mine(&found) || alive(process) || !path.join(MARKER).is_file() {
            continue;
        }
        tracing::info!("deleting a profile left behind: {}", path.display());
        remove(&path);
    }
}

#[cfg(unix)]
fn is_mine(found: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: no arguments.
    found.uid() == unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn is_mine(_found: &fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("te-chrome-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn each_profile_is_new_private_and_removed() {
        let parent = scratch("create");
        let one = create(&parent).unwrap();
        let two = create(&parent).unwrap();
        assert_ne!(one, two);
        let name = one.file_name().unwrap().to_str().unwrap();
        assert_eq!(owner(name), Some(std::process::id()));
        assert!(one.join("Default/Preferences").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&one).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        remove(&one);
        remove(&two);
        assert!(!one.exists() && !two.exists());
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn only_the_folders_of_runs_that_are_over_are_swept() {
        let parent = scratch("sweep");
        let gone = create(&parent).unwrap();
        let other = parent.join("tern-browser-mine");
        let unmarked = parent.join(format!("{PREFIX}1-0123456789abcdef"));
        fs::create_dir(&other).unwrap();
        fs::create_dir(&unmarked).unwrap();
        sweep(&parent, |_| true);
        assert!(gone.exists());
        sweep(&parent, |_| false);
        assert!(!gone.exists());
        assert!(other.exists() && unmarked.exists());
        fs::remove_dir_all(parent).unwrap();
    }
}
