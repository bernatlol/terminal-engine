//! What the browser keeps between runs: bookmarks and the history of pages, in a folder of the user.
//! Cookies are saved in the same folder.
//!
//! Every change is written at once, since the browser can be closed at any time: to a file next to the
//! one it replaces, which is then renamed over it.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Largest of these files that is read.
const MAX_FILE: u64 = 8 << 20;
/// Longest title and address kept.
const MAX_TITLE: usize = 200;
const MAX_URL: usize = 8 * 1024;
/// Most bookmarks.
const MAX_BOOKMARKS: usize = 5000;

pub(crate) const BOOKMARKS: &str = "bookmarks.toml";
pub(crate) const HISTORY: &str = "history.tsv";
pub(crate) const COOKIES: &str = "cookies.tsv";

/// The contents of a text file of a reasonable size.
pub(crate) fn read_small(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_FILE).read_to_string(&mut text).ok()?;
    Some(text)
}

fn create(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // Cookies and the history are nobody else's business.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Replaces `path` with `data`, readable only by its owner. A failure is logged: the browser goes on.
pub(crate) fn write_private(path: &Path, data: &[u8]) {
    let temporary = path.with_extension(format!("tmp{}", std::process::id()));
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| create(&temporary)?.write_all(data))
        .and_then(|()| std::fs::rename(&temporary, path));
    if let Err(error) = written {
        tracing::warn!(?path, %error, "not saved");
        // Nothing to do if it was never created.
        let _ = std::fs::remove_file(&temporary);
    }
}

/// A page the user marked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Bookmark {
    pub(crate) title: String,
    pub(crate) url: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct BookmarkFile {
    #[serde(default, rename = "bookmark")]
    bookmarks: Vec<Bookmark>,
}

/// A page that was visited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Past {
    /// Seconds since 1970.
    pub(crate) time: u64,
    pub(crate) url: String,
    pub(crate) title: String,
}

/// A title as one line without tabs, bounded.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TITLE)
        .collect()
}

fn parse_past(line: &str) -> Option<Past> {
    let mut fields = line.splitn(3, '\t');
    let time = fields.next()?.parse().ok()?;
    let url = fields
        .next()
        .filter(|u| !u.is_empty() && u.len() <= MAX_URL)?;
    Some(Past {
        time,
        url: url.to_string(),
        title: one_line(fields.next().unwrap_or("")),
    })
}

/// Bookmarks and history. Without a folder they last only as long as the browser.
#[derive(Debug)]
pub(crate) struct Store {
    dir: Option<PathBuf>,
    bookmarks: Vec<Bookmark>,
    /// The oldest first.
    history: Vec<Past>,
    limit: usize,
}

impl Store {
    pub(crate) fn open(dir: Option<PathBuf>, limit: usize) -> Store {
        let mut store = Store {
            dir,
            bookmarks: Vec::new(),
            history: Vec::new(),
            limit,
        };
        store.bookmarks = store.read_bookmarks().unwrap_or_default();
        if let Some(text) = store.path(HISTORY).and_then(|p| read_small(&p)) {
            store.history = text.lines().filter_map(parse_past).collect();
            let excess = store.history.len().saturating_sub(limit);
            store.history.drain(..excess);
        }
        store
    }

    /// Where a file of the store is, if anything is kept.
    pub(crate) fn path(&self, name: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join(name))
    }

    fn read_bookmarks(&self) -> Option<Vec<Bookmark>> {
        let text = read_small(&self.path(BOOKMARKS)?)?;
        match toml::from_str::<BookmarkFile>(&text) {
            Ok(mut file) => {
                file.bookmarks.truncate(MAX_BOOKMARKS);
                Some(file.bookmarks)
            }
            Err(error) => {
                tracing::warn!(%error, "the bookmarks cannot be read");
                None
            }
        }
    }

    pub(crate) fn bookmarks(&self) -> &[Bookmark] {
        &self.bookmarks
    }

    /// The visits, the oldest first.
    pub(crate) fn history(&self) -> &[Past] {
        &self.history
    }

    /// Changes the bookmarks on top of what is in the file now, which another browser may have written.
    fn change_bookmarks(&mut self, change: impl FnOnce(&mut Vec<Bookmark>)) {
        if let Some(path) = self.path(BOOKMARKS) {
            match self.read_bookmarks() {
                Some(current) => self.bookmarks = current,
                // A file that cannot be read is not written over.
                None if path.exists() => {
                    change(&mut self.bookmarks);
                    return;
                }
                None => {}
            }
        }
        change(&mut self.bookmarks);
        if let Some(path) = self.path(BOOKMARKS) {
            let file = BookmarkFile {
                bookmarks: self.bookmarks.clone(),
            };
            match toml::to_string(&file) {
                Ok(text) => write_private(&path, text.as_bytes()),
                Err(error) => tracing::warn!(%error, "bookmarks not saved"),
            }
        }
    }

    /// Marks a page, or unmarks it if it was. Says whether it is marked now.
    pub(crate) fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        let mut marked = false;
        self.change_bookmarks(|all| {
            let before = all.len();
            all.retain(|b| b.url != url);
            if all.len() == before && all.len() < MAX_BOOKMARKS {
                all.push(Bookmark {
                    title: one_line(title),
                    url: url.to_string(),
                });
                marked = true;
            }
        });
        marked
    }

    pub(crate) fn remove_bookmark(&mut self, url: &str) {
        self.change_bookmarks(|all| all.retain(|b| b.url != url));
    }

    /// Notes a visit.
    pub(crate) fn visit(&mut self, url: &str, title: &str) {
        if url.len() > MAX_URL || url.contains(['\t', '\n', '\r']) {
            return;
        }
        // Loading the same page again is one visit.
        if self.history.last().is_some_and(|p| p.url == url) {
            return;
        }
        let past = Past {
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            url: url.to_string(),
            title: one_line(title),
        };
        let line = format!("{}\t{}\t{}\n", past.time, past.url, past.title);
        self.history.push(past);
        let Some(path) = self.path(HISTORY) else {
            let excess = self.history.len().saturating_sub(self.limit);
            self.history.drain(..excess);
            return;
        };
        if self.history.len() > self.limit + self.limit / 10 {
            // Cut back now and then, not at every page.
            let excess = self.history.len() - self.limit;
            self.history.drain(..excess);
            let text: String = self
                .history
                .iter()
                .map(|p| format!("{}\t{}\t{}\n", p.time, p.url, p.title))
                .collect();
            write_private(&path, text.as_bytes());
            return;
        }
        // Appending keeps what other browsers add.
        let mut options = std::fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| options.open(&path)?.write_all(line.as_bytes()));
        if let Err(error) = written {
            tracing::warn!(%error, "history not saved");
        }
    }

    pub(crate) fn clear_history(&mut self) {
        self.history.clear();
        if let Some(path) = self.path(HISTORY) {
            write_private(&path, b"");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("te-web-store-{}-{name}", std::process::id()));
        // Left over from a run that failed, if at all.
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn bookmarks_and_history_stay_between_runs() {
        let dir = folder("stay");
        let mut store = Store::open(Some(dir.clone()), 10);
        let mut other = Store::open(Some(dir.clone()), 10);
        assert!(store.toggle_bookmark("https://a.org/", "A \"quoted\"\ttitle"));
        // The other one does not undo it.
        assert!(other.toggle_bookmark("https://b.org/", "B"));
        for i in 0..30 {
            store.visit(&format!("https://a.org/{i}"), "page");
        }
        store.visit("https://a.org/29", "page");
        let again = Store::open(Some(dir.clone()), 10);
        let titles: Vec<&str> = again.bookmarks().iter().map(|b| &*b.title).collect();
        assert_eq!(titles, ["A \"quoted\" title", "B"]);
        assert_eq!(again.history().len(), 10);
        assert_eq!(again.history()[9].url, "https://a.org/29");
        assert!(!store.toggle_bookmark("https://a.org/", "A"));
        store.clear_history();
        let again = Store::open(Some(dir.clone()), 10);
        assert_eq!(again.bookmarks().len(), 1);
        assert!(again.history().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_broken_bookmark_file_is_left_alone() {
        let dir = folder("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(BOOKMARKS), "not [ toml").unwrap();
        let mut store = Store::open(Some(dir.clone()), 10);
        store.toggle_bookmark("https://a.org/", "A");
        assert_eq!(store.bookmarks().len(), 1);
        assert_eq!(
            std::fs::read_to_string(dir.join(BOOKMARKS)).unwrap(),
            "not [ toml"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_a_folder_nothing_is_written() {
        let mut store = Store::open(None, 3);
        store.toggle_bookmark("https://a.org/", "A");
        for i in 0..9 {
            store.visit(&format!("https://a.org/{i}"), "");
        }
        assert_eq!((store.bookmarks().len(), store.history().len()), (1, 3));
        assert_eq!(store.path(COOKIES), None);
    }
}
