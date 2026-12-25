//! A text file in the editor of Home: read so that saving writes back what was not edited as it was,
//! and written so that a save that fails leaves the old file.
//!
//! The editor of the interface shows tabs as four spaces and has no carriage returns or other control
//! characters. Saving therefore keeps each line that was not edited byte for byte, and turns the leading
//! spaces of edited lines back into tabs in a file that was indented with them.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Largest file the editor opens, in bytes.
pub const MOST: u64 = 1 << 20;

const BOM: &str = "\u{feff}";

/// A line as it is in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// What the editor shows of it.
    shown: String,
    /// What the file has, without the line ending.
    raw: String,
    /// `"\n"`, `"\r\n"`, `"\r"`, or `""` for the last line.
    ending: &'static str,
}

/// A file that is being edited.
#[derive(Debug, Clone)]
pub struct Document {
    /// Where it is, links followed.
    path: PathBuf,
    /// What the file held when it was read or last saved.
    bytes: Vec<u8>,
    lines: Vec<Line>,
    bom: bool,
    /// The line ending of new lines: the most common one of the file.
    ending: &'static str,
    /// Whether it is indented with tabs.
    tabs: bool,
}

/// How a save ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    Written,
    /// The file is not what it was when it was read: nothing was written.
    Changed,
}

/// What the editor keeps of a line: what `te_ui` accepts in a field of several lines.
fn shown(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Splits at `\n`, `\r\n` and lone `\r`. There is always a last line, whose ending is empty.
fn lines(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let at = rest.find(['\r', '\n']);
        let (raw, ending, after) = match at {
            Some(at) if rest[at..].starts_with("\r\n") => (&rest[..at], "\r\n", &rest[at + 2..]),
            Some(at) if rest[at..].starts_with('\n') => (&rest[..at], "\n", &rest[at + 1..]),
            Some(at) => (&rest[..at], "\r", &rest[at + 1..]),
            None => (rest, "", ""),
        };
        out.push(Line {
            shown: shown(raw),
            raw: raw.to_string(),
            ending,
        });
        if ending.is_empty() {
            return out;
        }
        rest = after;
    }
}

/// The leading spaces of an edited line, four at a time, as tabs.
fn indented_with_tabs(line: &str) -> String {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    format!(
        "{}{}{}",
        "\t".repeat(spaces / 4),
        " ".repeat(spaces % 4),
        &line[spaces..]
    )
}

fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "the file or its folder is not there".to_string(),
        io::ErrorKind::PermissionDenied => "the system does not allow it".to_string(),
        _ => error.to_string(),
    }
}

/// The contents of a file that can be edited.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    // Asked before opening: opening a pipe waits for someone to write to it.
    let found = fs::metadata(path).map_err(|e| format!("Cannot open it: {}.", reason(&e)))?;
    if !found.is_file() {
        return Err("This is not a file.".to_string());
    }
    if found.len() > MOST {
        return Err("This file is over 1 MB: too large for this editor.".to_string());
    }
    fs::read(path).map_err(|e| format!("Cannot open it: {}.", reason(&e)))
}

impl Document {
    /// Reads a file. The error says in words why it cannot be edited.
    pub fn load(path: &Path) -> Result<Document, String> {
        let path = te_api::permissions::real_place(path)
            .map_err(|e| format!("Cannot open it: {}.", reason(&e)))?;
        let bytes = read(&path)?;
        Document::of(path, bytes)
    }

    fn of(path: PathBuf, bytes: Vec<u8>) -> Result<Document, String> {
        let not_text = "This is not a text file (it is not UTF-8 text).";
        if bytes.contains(&0) {
            return Err(not_text.to_string());
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| not_text.to_string())?;
        let (bom, text) = match text.strip_prefix(BOM) {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let lines = lines(text);
        let count = |wanted: &str| lines.iter().filter(|l| l.ending == wanted).count();
        let (unix, windows, old) = (count("\n"), count("\r\n"), count("\r"));
        let ending = if windows > unix && windows >= old {
            "\r\n"
        } else if old > unix && old > windows {
            "\r"
        } else if unix == 0 && windows == 0 && cfg!(windows) {
            "\r\n"
        } else {
            "\n"
        };
        let tabs = lines.iter().any(|l| l.raw.starts_with('\t'));
        Ok(Document {
            path,
            bytes,
            lines,
            bom,
            ending,
            tabs,
        })
    }

    /// Where the file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The text the editor shows: its lines joined by `\n`.
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.shown.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The bytes to write for the text of the editor.
    pub fn compose(&self, text: &str) -> Vec<u8> {
        let new: Vec<&str> = text.split('\n').collect();
        let old = &self.lines;
        let same_at_start = new
            .iter()
            .zip(old)
            .take_while(|(new, old)| **new == old.shown)
            .count();
        let same_at_end = new[same_at_start..]
            .iter()
            .rev()
            .zip(old[same_at_start..].iter().rev())
            .take_while(|(new, old)| **new == old.shown)
            .count();
        // Lines between the two that were only moved keep their bytes too.
        let mut middle: HashMap<&str, VecDeque<&Line>> = HashMap::new();
        for line in &old[same_at_start..old.len() - same_at_end] {
            middle
                .entry(line.shown.as_str())
                .or_default()
                .push_back(line);
        }
        let mut out = String::with_capacity(text.len() + self.bytes.len() / 8);
        if self.bom {
            out.push_str(BOM);
        }
        for (at, line) in new.iter().enumerate() {
            let kept = if at < same_at_start {
                Some(&old[at])
            } else if at >= new.len() - same_at_end {
                Some(&old[old.len() - (new.len() - at)])
            } else {
                middle.get_mut(line).and_then(VecDeque::pop_front)
            };
            match kept {
                Some(kept) => out.push_str(&kept.raw),
                None if self.tabs => out.push_str(&indented_with_tabs(line)),
                None => out.push_str(line),
            }
            if at + 1 < new.len() {
                let ending = kept.map_or("", |kept| kept.ending);
                out.push_str(if ending.is_empty() {
                    self.ending
                } else {
                    ending
                });
            }
        }
        out.into_bytes()
    }

    /// Writes the text of the editor to the file. Unless `overwrite`, a file that changed since it was
    /// read is left as it is. The file is replaced whole: on any error the old one is still there.
    pub fn save(&mut self, text: &str, overwrite: bool) -> Result<Saved, String> {
        let failed = |why: String| format!("Not saved: {why}.");
        let found = match fs::metadata(&self.path) {
            Ok(found) => Some(found),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(failed(reason(&e))),
        };
        if found.as_ref().is_some_and(|found| !found.is_file()) {
            return Err(failed(
                "there is something else with this name now".to_string(),
            ));
        }
        if !overwrite {
            let unchanged = found.is_some() && read(&self.path).is_ok_and(|now| now == self.bytes);
            if !unchanged {
                return Ok(Saved::Changed);
            }
        }
        // Replacing a file needs only the folder on Unix: a file marked read-only stays as it is.
        if found.as_ref().is_some_and(|f| f.permissions().readonly()) {
            return Err(failed("the file is read-only".to_string()));
        }
        let new = self.compose(text);
        replace(&self.path, &new, found.map(|f| f.permissions()))
            .map_err(|e| failed(reason(&e)))?;
        // What is edited from now on is what was written.
        if let Ok(next) = Document::of(self.path.clone(), new) {
            *self = next;
        }
        Ok(Saved::Written)
    }
}

/// Writes `bytes` to a file of its own next to `path` and then puts it in its place.
fn replace(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> io::Result<()> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let folder = path.parent().unwrap_or(Path::new("."));
    let temporary = folder.join(format!(
        ".tern-save-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            if let Some(permissions) = permissions {
                fs::set_permissions(&temporary, permissions)?;
            }
            // On Windows something that looks at new files, such as an antivirus, may hold it a moment.
            let mut tries = 0;
            loop {
                match fs::rename(&temporary, path) {
                    Err(e) if cfg!(windows) && tries < 10 => {
                        tracing::debug!("trying to rename again: {e}");
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    done => return done,
                }
            }
        });
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Makes an empty file in a folder. It never writes over one.
pub fn create(folder: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    if name.is_empty() || name == "." || name == ".." || name.chars().any(bad) {
        return Err("A file name cannot be empty or have / \\ : * ? \" < > | in it.".to_string());
    }
    // Names that Windows keeps for devices, or cuts.
    let stem = name.split('.').next().unwrap_or("").trim_end();
    let device = ["con", "prn", "aux", "nul"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
        || (stem.len() == 4
            && ["com", "lpt"]
                .iter()
                .any(|p| stem.get(..3).is_some_and(|s| s.eq_ignore_ascii_case(p)))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if device || name.ends_with('.') {
        return Err("Windows does not allow that name.".to_string());
    }
    let path = folder.join(name);
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(_) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Err("There is already a file with that name.".to_string())
        }
        Err(e) => Err(format!("Cannot make it: {}.", reason(&e))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tern-home-doc-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file(dir: &Path, contents: &[u8]) -> PathBuf {
        let path = dir.join("a.tern");
        fs::write(&path, contents).unwrap();
        path
    }

    fn only(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn saving_what_was_not_edited_changes_no_byte() {
        let dir = folder("same");
        for contents in [
            &b"\xef\xbb\xbfa = 1\r\n\tb\x0c = 2\r\n"[..],
            b"a\nb\r\nc\rd",
            b"",
            b"\n",
            b"no line end",
            "éü 漢字 🎉\n".as_bytes(),
        ] {
            let path = file(&dir, contents);
            let mut document = Document::load(&path).unwrap();
            let text = document.text();
            assert!(!text.contains(['\r', '\t']), "{text:?}");
            assert_eq!(document.save(&text, false), Ok(Saved::Written));
            assert_eq!(fs::read(&path).unwrap(), contents);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edited_lines_follow_the_file_and_others_are_kept() {
        let dir = folder("edit");
        let path = file(
            &dir,
            b"def f():\r\n\tx = 1\r\n\ty\x0c = 2\r\n\treturn x\r\n",
        );
        let mut document = Document::load(&path).unwrap();
        assert_eq!(
            document.text(),
            "def f():\n    x = 1\n    y = 2\n    return x\n"
        );
        let text = "def f():\n    x = 10\n    y = 2\n    if x:\n        x += 1\n    return x\n";
        assert_eq!(document.save(text, false), Ok(Saved::Written));
        assert_eq!(
            fs::read(&path).unwrap(),
            b"def f():\r\n\tx = 10\r\n\ty\x0c = 2\r\n\tif x:\r\n\t\tx += 1\r\n\treturn x\r\n"
        );
        // What was written is what the next save compares with.
        assert_eq!(document.save(&document.text(), false), Ok(Saved::Written));
        // Removing lines, down to nothing.
        assert_eq!(document.save("", false), Ok(Saved::Written));
        assert_eq!(fs::read(&path).unwrap(), b"");
        assert_eq!(only(&dir), ["a.tern"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_changed_meanwhile_is_not_written_over_unless_asked() {
        let dir = folder("changed");
        let path = file(&dir, b"one\n");
        let mut document = Document::load(&path).unwrap();
        fs::write(&path, b"two\n").unwrap();
        assert_eq!(document.save("mine\n", false), Ok(Saved::Changed));
        assert_eq!(fs::read(&path).unwrap(), b"two\n");
        assert_eq!(document.save("mine\n", true), Ok(Saved::Written));
        assert_eq!(fs::read(&path).unwrap(), b"mine\n");
        // A removed file is a changed one.
        fs::remove_file(&path).unwrap();
        assert_eq!(document.save("mine\n", false), Ok(Saved::Changed));
        assert_eq!(document.save("mine\n", true), Ok(Saved::Written));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_save_that_fails_leaves_the_old_file() {
        let dir = folder("fails");
        let path = file(&dir, b"precious\n");
        let mut document = Document::load(&path).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();
        let error = document.save("lost\n", false).unwrap_err();
        assert!(error.contains("read-only"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"precious\n");
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();

        // The folder is gone, or something else took its place.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(document.save("lost\n", true).is_err());
        assert_eq!(only(&dir), ["a.tern"]);
        fs::remove_dir_all(&dir).unwrap();
        assert!(document.save("lost\n", true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_save_keeps_the_mode_and_writes_through_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("link");
        let path = file(&dir, b"a\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
        std::os::unix::fs::symlink(&path, dir.join("link")).unwrap();
        let mut document = Document::load(&dir.join("link")).unwrap();
        assert_eq!(document.save("b\n", false), Ok(Saved::Written));
        assert_eq!(fs::read(&path).unwrap(), b"b\n");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o751
        );
        assert!(fs::symlink_metadata(dir.join("link")).unwrap().is_symlink());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_not_text_is_not_opened() {
        let dir = folder("binary");
        for contents in [&b"\x00\x01"[..], b"\xff\xfe"] {
            let error = Document::load(&file(&dir, contents)).unwrap_err();
            assert!(error.contains("not a text file"), "{error}");
        }
        let large = file(&dir, &vec![b'a'; MOST as usize + 1]);
        assert!(Document::load(&large).unwrap_err().contains("too large"));
        assert!(Document::load(&dir).is_err());
        assert!(Document::load(&dir.join("missing")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_file_never_writes_over_one() {
        let dir = folder("new");
        let path = create(&dir, " notes.txt ").unwrap();
        assert_eq!(path, dir.join("notes.txt"));
        fs::write(&path, b"mine").unwrap();
        assert!(create(&dir, "notes.txt").unwrap_err().contains("already"));
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        for name in [
            "", "  ", "..", "a/b", "a\\b", "CON", "com1.txt", "x.", "a\u{1b}",
        ] {
            assert!(create(&dir, name).is_err(), "{name:?}");
        }
        assert_eq!(only(&dir), ["notes.txt"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
