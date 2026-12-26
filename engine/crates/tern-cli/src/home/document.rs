//! A text file in the editor of Home: read so that saving writes back what was not edited as it was,
//! and written so that a save that fails leaves the old file.
//!
//! The editor of the interface shows tabs as four spaces and has no carriage returns or other control
//! characters. Saving therefore keeps each line that was not edited byte for byte. An edited line is put
//! next to the line it was: what was not changed of it, tabs included, is written as the file had it. New
//! lines are indented with tabs in a file where most indented lines are.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Largest file the editor opens, in bytes.
pub const MOST: u64 = 1 << 20;

/// How many old lines an edited one is compared with, from the last one that was told apart.
const WINDOW: usize = 16;
/// The most work to find what two lines share, in pairs of characters compared.
const MOST_WORK: usize = 1 << 22;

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
    /// Whether most of its indented lines are indented with tabs.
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

/// The leading spaces of a line, four at a time, as tabs.
fn indented_with_tabs(line: &str) -> String {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    format!(
        "{}{}{}",
        "\t".repeat(spaces / 4),
        " ".repeat(spaces % 4),
        &line[spaces..]
    )
}

/// How many spaces a shown line starts with.
fn indent_of(shown: &str) -> usize {
    shown.len() - shown.trim_start_matches(' ').len()
}

/// Splits a line of the file before its first character that is neither a space nor a control character.
fn split_indent(raw: &str) -> (&str, &str) {
    let at = raw
        .find(|c: char| c != ' ' && !c.is_control())
        .unwrap_or(raw.len());
    raw.split_at(at)
}

/// Characters that two lines share: where they start in each, and how many.
type Run = (usize, usize, usize);

/// The runs of characters that two lines share, in order. The common ends first, then the longest run of what is between them, and so on around it.
fn shared_runs(a: &[char], b: &[char]) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut work = MOST_WORK;
    let mut parts = vec![(0..a.len(), 0..b.len())];
    while let Some((x, y)) = parts.pop() {
        let (s, t) = (&a[x.clone()], &b[y.clone()]);
        let start = s.iter().zip(t).take_while(|(s, t)| s == t).count();
        let end = s[start..]
            .iter()
            .rev()
            .zip(t[start..].iter().rev())
            .take_while(|(s, t)| s == t)
            .count();
        runs.push((x.start, y.start, start));
        runs.push((x.end - end, y.end - end, end));
        let (x, y) = (x.start + start..x.end - end, y.start + start..y.end - end);
        let cells = x.len().saturating_mul(y.len());
        if cells == 0 || cells > work {
            continue;
        }
        work -= cells;
        // The length of the run that ends at each pair of characters.
        let mut row = vec![0; y.len() + 1];
        let (mut longest, mut ends) = (0, (0, 0));
        for i in x.clone() {
            for j in y.clone().rev() {
                let k = j - y.start;
                row[k + 1] = if a[i] == b[j] { row[k] + 1 } else { 0 };
                if row[k + 1] > longest {
                    (longest, ends) = (row[k + 1], (i + 1, j + 1));
                }
            }
        }
        if longest > 0 {
            let at = (ends.0 - longest, ends.1 - longest);
            runs.push((at.0, at.1, longest));
            parts.push((x.start..at.0, y.start..at.1));
            parts.push((ends.0..x.end, ends.1..y.end));
        }
    }
    runs.retain(|run| run.2 > 0);
    runs.sort_unstable();
    // Runs that touch on both sides are one: a tab may lie across the two.
    let mut joined: Vec<Run> = Vec::with_capacity(runs.len());
    for (x, y, len) in runs {
        match joined.last_mut() {
            Some(last) if last.0 + last.2 == x && last.1 + last.2 == y => last.2 += len,
            _ => joined.push((x, y, len)),
        }
    }
    joined
}

/// Whether an edited line can be taken for what became of `old`: how much of it, after the indentation,
/// they share (from 0 to 1), and where. `None` if that is less than half of the old one.
fn likeness(old: &Line, new: &str) -> Option<(f64, Vec<Run>)> {
    let old: Vec<char> = old.shown.trim_start_matches(' ').chars().collect();
    let new: Vec<char> = new.trim_start_matches(' ').chars().collect();
    let runs = shared_runs(&old, &new);
    let same: usize = runs.iter().map(|run| run.2).sum();
    (same > 0 && same * 2 >= old.len())
        .then(|| (same as f64 / old.len().max(new.len()) as f64, runs))
}

/// The line to write for `new`, which was `old`: the indentation and the characters that were not changed
/// as the file had them, with their tabs. `runs` are those of [`likeness`]; `tabs` says how the file
/// indents, for a line that had no indentation of its own.
fn rebuild(old: &Line, new: &str, runs: &[Run], tabs: bool) -> String {
    let (indent, body) = split_indent(&old.raw);
    let (old_width, new_width) = (indent_of(&old.shown), indent_of(new));
    let mut out = if old_width == new_width {
        indent.to_string()
    } else {
        let mut out: String = indent.chars().filter(|&c| c != ' ' && c != '\t').collect();
        let spaces = &new[..new_width];
        if indent.contains('\t') || (!indent.contains(' ') && tabs) {
            out.push_str(&indented_with_tabs(spaces));
        } else {
            out.push_str(spaces);
        }
        out
    };
    // Where each character of the old line is shown, and how wide.
    let mut at = 0;
    let mut spans = body
        .chars()
        .map(|c| {
            let width = match c {
                '\t' => 4,
                c if c.is_control() => 0,
                _ => 1,
            };
            let start = at;
            at += width;
            (start, width, c)
        })
        .peekable();
    let new: Vec<char> = new[new_width..].chars().collect();
    let mut written = 0;
    for &(old_at, new_at, len) in runs {
        out.extend(&new[written..new_at]);
        let mut column = old_at;
        loop {
            while spans.peek().is_some_and(|span| span.0 < column) {
                spans.next();
            }
            match spans.peek() {
                Some(&(start, width, c)) if start == column && start + width <= old_at + len => {
                    out.push(c);
                    column += width;
                    spans.next();
                }
                // Part of a tab that was cut: the spaces that are left of it.
                _ if column < old_at + len => {
                    out.push(new[new_at + column - old_at]);
                    column += 1;
                }
                _ => break,
            }
        }
        written = new_at + len;
    }
    out.extend(&new[written..]);
    out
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
        // A tab in a string or on a blank line says nothing about how the file is indented.
        let indented = |first: char| {
            lines
                .iter()
                .filter(|l| l.raw.starts_with(first) && !l.raw.trim().is_empty())
                .count()
        };
        let tabs = indented('\t') > indented(' ');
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
        let middle = same_at_start..new.len() - same_at_end;
        // The old line of each new one that is the same.
        let mut kept: Vec<Option<&Line>> = vec![None; new.len()];
        for (at, line) in kept.iter_mut().enumerate() {
            if at < same_at_start {
                *line = Some(&old[at]);
            } else if at >= middle.end {
                *line = Some(&old[old.len() - (new.len() - at)]);
            }
        }
        // Lines between the two that were only moved keep their bytes too.
        let between = same_at_start..old.len() - same_at_end;
        let mut moved: HashMap<&str, VecDeque<usize>> = HashMap::new();
        for at in between.clone() {
            moved
                .entry(old[at].shown.as_str())
                .or_default()
                .push_back(at);
        }
        let mut taken = vec![false; old.len()];
        for at in middle.clone() {
            if let Some(was) = moved.get_mut(new[at]).and_then(VecDeque::pop_front) {
                kept[at] = Some(&old[was]);
                taken[was] = true;
            }
        }
        // What is left on both sides was edited, added or removed. In order, each edited line is put next
        // to the old line it is most like, if there is one.
        let gone: Vec<&Line> = between
            .filter(|&at| !taken[at] && !old[at].shown.trim_start_matches(' ').is_empty())
            .map(|at| &old[at])
            .collect();
        let mut next = 0;
        let mut edited: Vec<Option<String>> = vec![None; new.len()];
        for at in middle {
            if kept[at].is_some() {
                continue;
            }
            let mut best: Option<(f64, usize, Vec<Run>)> = None;
            for (i, was) in gone.iter().enumerate().skip(next).take(WINDOW) {
                let Some((score, runs)) = likeness(was, new[at]) else {
                    continue;
                };
                if best.as_ref().is_none_or(|(most, ..)| score > *most) {
                    best = Some((score, i, runs));
                }
                if score >= 1.0 {
                    break;
                }
            }
            if let Some((_, i, runs)) = best {
                edited[at] = Some(rebuild(gone[i], new[at], &runs, self.tabs));
                next = i + 1;
            }
        }
        let mut out = String::with_capacity(text.len() + self.bytes.len() / 8);
        if self.bom {
            out.push_str(BOM);
        }
        for (at, line) in new.iter().enumerate() {
            match (kept[at], edited[at].take()) {
                (Some(kept), _) => out.push_str(&kept.raw),
                (None, Some(edited)) => out.push_str(&edited),
                (None, None) if self.tabs => out.push_str(&indented_with_tabs(line)),
                (None, None) => out.push_str(line),
            }
            if at + 1 < new.len() {
                let ending = match kept[at].map_or("", |kept| kept.ending) {
                    "" => self.ending,
                    ending => ending,
                };
                // An empty line after a lone `\r` cannot end in `\n`: the two would be read as one end.
                out.push_str(if ending == "\n" && out.ends_with('\r') {
                    "\r\n"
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

/// Makes a new file to write to. A `private` one can be read by its owner only, from the start: what
/// goes into it may be as secret as the file it will replace.
fn new_file(path: &Path, private: bool) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    options.open(path)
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
    // It takes the permissions of the file it replaces before it takes its place.
    let mut file = new_file(&temporary, permissions.is_some())?;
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

    /// The bytes after editing `before`, whose text in the editor is replaced by `text`.
    fn edited(before: &str, text: &str) -> String {
        let document = Document::of(PathBuf::from("x"), before.as_bytes().to_vec()).unwrap();
        String::from_utf8(document.compose(text)).unwrap()
    }

    #[test]
    fn one_tab_does_not_turn_the_indentation_of_a_file_into_tabs() {
        // A line of a string that starts with a tab, and a blank line that holds one.
        for before in [
            "def f():\n    a = \"\"\"\n\tx\"\"\"\n    return a\n",
            "def f():\n    a = 1\n\t\n    return a\n",
        ] {
            let text = Document::of(PathBuf::from("x"), before.into())
                .unwrap()
                .text();
            let more = text.replace("    return a", "    a += 1\n    return a + 1");
            let after = edited(before, &more);
            assert_eq!(
                after,
                before.replace("    return a", "    a += 1\n    return a + 1")
            );
        }
        // Where most indented lines use tabs, new ones do.
        assert_eq!(
            edited("a:\n\tb\n\tc\n  d\n", "a:\n    b\n    c\n  d\n    e\n"),
            "a:\n\tb\n\tc\n  d\n\te\n"
        );
        // An edited line keeps its own way, in either kind of file.
        assert_eq!(
            edited(
                "    a\n    b\n\tin a string\n",
                "    a\n    b\n    in the string\n"
            ),
            "    a\n    b\n\tin the string\n"
        );
        assert_eq!(
            edited(
                "\ta\n\tb\n    spaced out\n",
                "    a\n    b\n    spaced far out\n"
            ),
            "\ta\n\tb\n    spaced far out\n"
        );
    }

    #[test]
    fn an_edited_line_keeps_the_tabs_that_were_not_changed() {
        let table = "id\tname\tvalue\n1\tfoo\t10\n2\tbar\t20\n";
        let shown = |id: &str, name: &str, value: &str| format!("{id}    {name}    {value}");
        let head = shown("id", "name", "value");
        let first = shown("1", "foo", "10");
        // A change in one field, at either end or in the middle, and in two of them.
        for (line, raw) in [
            (shown("1", "foo", "11"), "1\tfoo\t11"),
            (shown("7", "foo", "10"), "7\tfoo\t10"),
            (shown("1", "food", "10"), "1\tfood\t10"),
            (shown("1", "", "10"), "1\t\t10"),
            (shown("17", "foo", "100"), "17\tfoo\t100"),
            (shown("1", "foo", "10") + "    new", "1\tfoo\t10    new"),
        ] {
            let text = format!("{head}\n{line}\n{}\n", shown("2", "bar", "20"));
            assert_eq!(edited(table, &text), table.replace("1\tfoo\t10", raw));
        }
        // A line added before an edited one, and a line removed.
        let text = format!("{head}\nnote\n{}\n", shown("2", "bar", "21"));
        assert_eq!(edited(table, &text), "id\tname\tvalue\nnote\n2\tbar\t21\n");
        // What is left of a tab that was cut is spaces.
        let text = format!("{head}\n{}\n", first.replacen("    ", "  ", 1));
        assert_eq!(
            edited("id\tname\tvalue\n1\tfoo\t10\n", &text),
            "id\tname\tvalue\n1  foo\t10\n"
        );
        // Other control characters too.
        assert_eq!(edited("a\x0cb = 1\n", "ab = 2\n"), "a\x0cb = 2\n");
        assert_eq!(edited("\x0c\tx = 1\n", "    x = 2\n"), "\x0c\tx = 2\n");
    }

    #[test]
    fn a_blank_line_after_a_lone_carriage_return_stays_a_line() {
        assert_eq!(edited("a\rx\nb", "a\n\nb"), "a\r\r\nb");
        // Also when the lines that become neighbours were not edited.
        assert_eq!(edited("a\rx\n\nb", "a\n\nb"), "a\r\r\nb");
    }

    #[test]
    fn a_line_indented_again_keeps_the_rest_of_it() {
        assert_eq!(
            edited("\tif a:\n\tb\t= 1\n", "    if a:\n        b    = 1\n"),
            "\tif a:\n\t\tb\t= 1\n"
        );
    }

    #[test]
    fn whatever_is_edited_what_is_written_shows_as_the_editor_did() {
        let pieces = [
            "a", "b", " ", "    ", "\t", "\t", "\x0c", "漢", "=", "\n", "\r\n", "\r",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        for round in 0..3000 {
            let before: String = (0..random(40))
                .map(|_| pieces[random(pieces.len())])
                .collect();
            let document = Document::of(PathBuf::from("x"), before.clone().into_bytes()).unwrap();
            let mut text: Vec<char> = document.text().chars().collect();
            for _ in 0..1 + random(4) {
                let at = random(text.len() + 1);
                match random(3) {
                    0 => drop(text.drain(at..(at + random(6)).min(text.len()))),
                    _ => {
                        let typed = ["a", " ", "    ", "\n", "漢b"][random(5)];
                        text.splice(at..at, typed.chars());
                    }
                }
            }
            let text: String = text.into_iter().collect();
            let after = Document::of(PathBuf::from("x"), document.compose(&text)).unwrap();
            assert_eq!(after.text(), text, "round {round}: {before:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn what_replaces_a_file_is_private_from_the_start() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("private");
        let made = new_file(&dir.join("new"), true).unwrap();
        assert_eq!(made.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_dir_all(dir).unwrap();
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
