//! Noticing that files changed.
//!
//! The system is asked to report changes (`notify`), which is quick. The files are also looked at
//! twice a second, which catches what the reports miss: network drives, folders that were removed
//! and made again, or a system that has run out of watches.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

/// A changed file is read once it has been left alone this long: programs write in pieces.
const SETTLE: Duration = Duration::from_millis(100);
/// Time between two looks at all the files.
const SCAN: Duration = Duration::from_millis(500);

/// What tells one version of a file from another: when it was written and how long it is.
pub(crate) type Stamp = Option<(SystemTime, u64)>;

pub(crate) fn stamp(path: &Path) -> Stamp {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some((metadata.modified().ok()?, metadata.len()))
}

struct File {
    path: PathBuf,
    /// The folder as the system reports it, and the name in it.
    folder: PathBuf,
    name: OsString,
    seen: Stamp,
    changed: Option<Instant>,
}

pub(crate) struct Watcher {
    system: Option<RecommendedWatcher>,
    events: mpsc::Receiver<notify::Result<Event>>,
    folders: HashSet<PathBuf>,
    files: HashMap<String, File>,
    scanned: Instant,
}

impl Watcher {
    pub(crate) fn new() -> Self {
        let (send, events) = mpsc::channel();
        let system = notify::recommended_watcher(send)
            .inspect_err(|e| tracing::warn!("files are only looked at, not watched: {e}"))
            .ok();
        Self {
            system,
            events,
            folders: HashSet::new(),
            files: HashMap::new(),
            scanned: Instant::now(),
        }
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// Follows the file at `path`, known as `name`. `seen` is the version that the program has.
    pub(crate) fn add(&mut self, name: &str, path: PathBuf, seen: Stamp) {
        let parent = path.parent().unwrap_or(Path::new("."));
        let folder = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        if !self.folders.contains(&folder)
            && let Some(system) = self.system.as_mut()
        {
            // The folder, not the file: many programs save by putting a new file in its place.
            match system.watch(&folder, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    self.folders.insert(folder.clone());
                }
                Err(e) => tracing::warn!("cannot watch {}: {e}", folder.display()),
            }
        }
        let file_name = path.file_name().unwrap_or_default().to_os_string();
        self.files.insert(
            name.to_string(),
            File {
                path,
                folder,
                name: file_name,
                seen,
                changed: None,
            },
        );
    }

    pub(crate) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.files.retain(|name, _| keep(name));
    }

    /// The names of the files that changed and have settled, each with the version that is there now.
    pub(crate) fn changed(&mut self) -> Vec<(String, Stamp)> {
        let now = Instant::now();
        while let Ok(event) = self.events.try_recv() {
            let Ok(event) = event else { continue };
            // Reading a file is an event too: answering it would read it again, without end.
            if matches!(event.kind, EventKind::Access(_)) {
                continue;
            }
            for path in &event.paths {
                let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                    continue;
                };
                for file in self.files.values_mut() {
                    if file.name == name && file.folder == folder {
                        file.changed = Some(now);
                    }
                }
            }
        }
        if now.duration_since(self.scanned) >= SCAN {
            self.scanned = now;
            for file in self.files.values_mut() {
                if file.changed.is_none() && stamp(&file.path) != file.seen {
                    file.changed = Some(now);
                }
            }
        }
        let mut ready = Vec::new();
        for (name, file) in &mut self.files {
            if file
                .changed
                .is_none_or(|at| now.duration_since(at) < SETTLE)
            {
                continue;
            }
            file.changed = None;
            let there = stamp(&file.path);
            // A file that is gone keeps its old contents until it is back.
            if there.is_some() {
                ready.push((name.clone(), there));
            }
            file.seen = there;
        }
        ready.sort_by(|a, b| a.0.cmp(&b.0));
        ready
    }
}
