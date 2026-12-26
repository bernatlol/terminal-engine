//! What a program may touch outside its own assets, and asking the user.
//!
//! Reading assets (pictures, sounds, models, fonts, modules) inside the project folder is always
//! allowed. Everything else — `te.fs`, `open`, writing pictures, and loading assets from outside the
//! project — needs a place listed in `files` under `[permissions]` of `tern.toml`, `--allow`, or a
//! yes from the user. A listed place outside the project folder is not enough by itself: a program
//! from someone else could list the whole disk, so the user is asked about it too.
//!
//! Reading and writing are allowed or refused apart: a yes to reading a file does not let the program
//! write it. An entry of `files` or `--allow` means both.
//!
//! "Always" is remembered under the project folder. For a packed game it is remembered under what
//! is in its pak, so that another game put where it was does not get what was allowed to it; a
//! new version of a game asks again.
//!
//! Paths are compared after following links and `..` as the system would, and what is checked is what
//! is then opened.
//!
//! In a project with packages (`tern.lock`), no program writes what is in its `packages`, nor a
//! `tern.toml`, a `tern.lock` or a `.git` anywhere in it, whatever `files` lists: code from someone
//! else runs with what the project may do, and must not be able to give itself more, or to stay
//! after it is removed from `packages`. So that none of them is changed by way of a folder, such a
//! program does not move or remove the project folder, one above it, or a folder that holds one of
//! those files either.
//!
//! No program whose files are limited writes the file of the remembered answers, nor moves or removes
//! a folder that it is in. (A script with no `tern.toml` is not limited, and reaches what its user
//! does.)
//!
//! Native plugins have rules of their own: see [`plugin`].
//!
//! A place on the network (`\\server\share`) is refused before it is looked at, on every system: on
//! Windows, only asking whether a file is there sends the user's sign-in to that server. The shares
//! that the user chose (the project, `--allow`, the data folder) can be used.

use std::cell::OnceCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use te_term::question::{self, Asked};

mod plugins;

pub use plugins::{PluginFile, PluginQuestion, plugin};

use crate::config::CliOptions;
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::project::{MANIFEST, Project};

/// The file of a project that lists its packages, which `tern add` writes.
const LOCK: &str = "tern.lock";

/// The file of remembered answers, in the user's data folder.
const STORE: &str = "permissions.toml";

/// Most links that are followed to resolve one path.
const MOST_LINKS: u32 = 40;

/// Most files and folders that are looked at to tell whether a folder holds a project file.
const MOST_LOOKED_AT: usize = 100_000;

/// What is to be done with a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reading a resource of the program (an image, a sound, a module): free inside the project.
    Asset,
    /// Reading a file.
    Read,
    /// Writing a file.
    Write,
    /// Removing a file or a folder, or moving it away: writing, and more.
    Delete,
    /// Writing a snapshot: free under `out/` in the project.
    Snapshot,
}

/// The user's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Allowed until the program ends.
    Once,
    /// Allowed now and every time this project runs.
    Always,
    /// Refused until the program ends.
    No,
}

/// What the user is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The project folder, or for a packed game the file it came in.
    pub project: PathBuf,
    /// The file or folder that access is asked for, resolved.
    pub path: PathBuf,
    /// Whether writing is asked for too: the access writes, or `tern.toml` lists the place, which
    /// means both.
    pub write: bool,
    /// Whether `tern.toml` lists it (and it is asked about because it is outside the project).
    pub declared: bool,
}

impl Question {
    /// The question as text, without the answers to choose from.
    pub fn text(&self) -> String {
        let what = if self.write { "read and write" } else { "read" };
        let why = if self.declared {
            " (tern.toml lists it, and it is outside the project)"
        } else {
            ""
        };
        format!(
            "The program in {} wants to {what} {}{why}.",
            clean(&self.project),
            clean(&self.path)
        )
    }
}

/// A path as it is written in a question. Control characters of a file name must not reach the
/// terminal, nor the marks that make text read in another order, which would disguise the name.
fn clean(path: &Path) -> String {
    shown(path)
        .chars()
        .map(|c| {
            if c.is_control() || reorders(c) {
                '?'
            } else {
                c
            }
        })
        .collect()
}

/// Whether a character changes the order or the lines that text is shown in.
fn reorders(c: char) -> bool {
    matches!(
        c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// Where a path is when it is not on a disk of this machine: the server and share of a place on the
/// network, or the device of a path of Windows that names one, in lower case. `None` for an ordinary
/// path, a drive included. Only the text is looked at, and it is read as Windows would on every
/// system, with either slash.
pub(crate) fn network_place(path: &str) -> Option<String> {
    let text = path.replace('\\', "/").to_lowercase();
    let device = ["//?/", "//./", "/??/"]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix));
    let share = match device {
        Some(rest) => {
            if let [letter, b':', after @ ..] = rest.as_bytes()
                && letter.is_ascii_alphabetic()
                && matches!(after.first(), None | Some(b'/'))
            {
                return None;
            }
            match rest.strip_prefix("unc/") {
                Some(share) => share,
                None => return Some(format!("device {}", rest.split('/').next().unwrap_or(""))),
            }
        }
        None => text.strip_prefix("//")?,
    };
    let mut parts = share.split('/').filter(|part| !part.is_empty());
    let (server, share) = (parts.next(), parts.next());
    Some(format!("{}/{}", server.unwrap_or(""), share.unwrap_or("")))
}

/// Whether `path` is on the network and not in one of the places of `trusted`.
fn far(path: &Path, trusted: &[String]) -> bool {
    network_place(&path.to_string_lossy()).is_some_and(|place| !trusted.contains(&place))
}

fn leads_away() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "it is a place on the network",
    )
}

/// The path that opening `path`, which the user chose, would reach: links followed. A link that
/// leads to another computer is an error, and nothing is sent to it. For a file browser.
pub fn real_place(path: &Path) -> io::Result<PathBuf> {
    resolve(path, &chosen(path)).map(|found| PathBuf::from(shown(&found)))
}

/// The place on the network of a path the user chose, to be trusted.
pub(crate) fn chosen(path: &Path) -> Vec<String> {
    network_place(&path.to_string_lossy()).into_iter().collect()
}

/// Asks the user while no window is open.
pub trait Asker {
    /// The answer, or `None` if there is nobody to ask.
    fn ask(&mut self, question: &Question) -> Option<Answer>;

    /// Gives the way to know that Ctrl+C arrived while waiting for an answer: `taken` says
    /// whether it did since it was last asked.
    fn watch_interrupts(&mut self, _taken: Rc<dyn Fn() -> bool>) {}

    /// The answer to whether a native plugin may be loaded, or `None` if there is nobody to ask.
    /// One who does not say otherwise is not asked, and the plugin is not loaded.
    fn ask_plugin(&mut self, _question: &PluginQuestion) -> Option<Answer> {
        None
    }

    /// Whether Ctrl+C ended the last question, which [`Asker::ask`] then answered with `None`.
    fn interrupted(&mut self) -> bool {
        false
    }
}

/// Asks on the terminal, if the program has one for input and for output.
#[derive(Clone, Default)]
pub struct StdinAsker {
    taken: Option<Rc<dyn Fn() -> bool>>,
    interrupted: bool,
}

impl fmt::Debug for StdinAsker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StdinAsker")
    }
}

/// What follows a question, until it is answered.
const PROMPT: &str = "Allow? [o]nce / [a]lways / [n]o: ";

impl Asker for StdinAsker {
    fn watch_interrupts(&mut self, taken: Rc<dyn Fn() -> bool>) {
        self.taken = Some(taken);
    }

    fn interrupted(&mut self) -> bool {
        std::mem::take(&mut self.interrupted)
    }

    fn ask(&mut self, question: &Question) -> Option<Answer> {
        self.on_terminal(&question.text(), PROMPT, parse_answer)
    }

    fn ask_plugin(&mut self, question: &PluginQuestion) -> Option<Answer> {
        // A yes has to be typed with digits that nothing said before the question can know.
        let code = plugins::Code::draw()?;
        self.on_terminal(&question.text(), &code.prompt(), |line| code.answer(line))
    }
}

impl StdinAsker {
    /// Asks on the terminal, in the one way that the engine asks there: see [`question::ask`].
    fn on_terminal(
        &mut self,
        text: &str,
        prompt: &str,
        answer: impl Fn(&str) -> Option<Answer>,
    ) -> Option<Answer> {
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return None;
        }
        let taken = self.taken.clone();
        let taken = || taken.as_ref().is_some_and(|taken| taken());
        match question::ask(text, prompt, answer, &taken) {
            Ok(Asked::Answered(answer)) => Some(answer),
            Ok(Asked::Interrupted) => {
                self.interrupted = true;
                None
            }
            Ok(Asked::Closed) => None,
            Err(e) => {
                let _ = writeln!(io::stderr(), "{text}\nThis was not asked: {e}.");
                None
            }
        }
    }
}

/// Reads `o`, `a`, `n` or the whole word.
pub fn parse_answer(text: &str) -> Option<Answer> {
    match text.trim().to_ascii_lowercase().as_str() {
        "o" | "once" => Some(Answer::Once),
        "a" | "always" => Some(Answer::Always),
        "n" | "no" => Some(Answer::No),
        _ => None,
    }
}

/// Answers no without asking.
#[derive(Debug, Clone, Copy, Default)]
pub struct Deny;

impl Asker for Deny {
    fn ask(&mut self, _question: &Question) -> Option<Answer> {
        None
    }
}

/// `path` without the prefix that Windows puts on canonical paths.
pub(crate) fn shown(path: &Path) -> String {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => rest.to_string(),
        },
        None => text,
    }
}

/// One step of a path still to be walked.
enum Step {
    Root(OsString),
    Up,
    Name(OsString),
}

fn steps(path: &Path) -> impl Iterator<Item = Step> + '_ {
    path.components().filter_map(|part| match part {
        Component::Prefix(p) => Some(Step::Root(p.as_os_str().to_os_string())),
        Component::RootDir => Some(Step::Root(OsString::from(std::path::MAIN_SEPARATOR_STR))),
        Component::CurDir => None,
        Component::ParentDir => Some(Step::Up),
        Component::Normal(name) => Some(Step::Name(name.to_os_string())),
    })
}

/// The absolute path that opening `path` would reach: every link on the way followed, dangling ones
/// too, and `..` applied to where the links led. The file itself need not exist.
///
/// A place on the network that is not in `trusted`, given or reached through a link, is an error of
/// kind `PermissionDenied`, and it is not touched.
pub(crate) fn resolve(path: &Path, trusted: &[String]) -> io::Result<PathBuf> {
    // A canonical path of Windows (`\\?\C:\...`) takes `/` and `..` as parts of a name: a path that
    // was joined to one goes back to the ordinary spelling first.
    let path = if cfg!(windows) {
        PathBuf::from(shown(path))
    } else {
        path.to_path_buf()
    };
    if far(&path, trusted) {
        return Err(leads_away());
    }
    let absolute = std::path::absolute(path)?;
    let mut pending: VecDeque<Step> = steps(&absolute).collect();
    let mut reached = PathBuf::new();
    let mut links = 0;
    while let Some(step) = pending.pop_front() {
        match step {
            Step::Root(part) => reached.push(part),
            Step::Up => {
                reached.pop();
            }
            Step::Name(name) => {
                let next = reached.join(&name);
                let is_link = std::fs::symlink_metadata(&next).is_ok_and(|m| m.is_symlink());
                if !is_link {
                    reached = next;
                    continue;
                }
                links += 1;
                if links > MOST_LINKS {
                    return Err(io::Error::other("too many links"));
                }
                let target = std::fs::read_link(&next)?;
                if far(&target, trusted) {
                    return Err(leads_away());
                }
                if target.has_root() {
                    reached = PathBuf::new();
                }
                for (at, step) in steps(&target).enumerate() {
                    pending.insert(at, step);
                }
            }
        }
    }
    // The system has the last word on what exists (junctions, letter case, short names).
    let mut existing = reached.as_path();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            let rest = reached.strip_prefix(existing).unwrap_or(Path::new(""));
            return Ok(if rest.as_os_str().is_empty() {
                canonical
            } else {
                canonical.join(rest)
            });
        }
        match existing.parent() {
            Some(parent) => existing = parent,
            None => return Ok(reached),
        }
    }
}

/// The permissions of a run.
pub(crate) struct State {
    /// The project folder, resolved.
    pub root: PathBuf,
    /// Whether the project has packages: see [`State::keeps`].
    packages: bool,
    /// Where the `tern.toml`, the `tern.lock` and the `.git` of a project with packages really
    /// are, when one of them is a link.
    linked: Vec<PathBuf>,
    /// What the user knows the program by: the project folder, or for a packed game the file it
    /// came in.
    known_as: PathBuf,
    /// For a packed game, the file it came in.
    packed: Option<PathBuf>,
    /// What remembered answers are kept under, worked out when it is first needed: see
    /// [`State::key`].
    key: OnceCell<Option<String>>,
    /// The places on the network that the user chose, which may be looked at.
    pub(crate) networks: Vec<String>,
    /// What `tern.toml` lists, resolved.
    declared: Vec<PathBuf>,
    /// Allowed without asking.
    granted: Places,
    /// Refused in this run, not to be asked again.
    refused: Places,
    /// Whether the project declares `native_plugins`, and is not a packed game.
    native_plugins: bool,
    /// What was answered about native plugins.
    plugins: plugins::Answers,
    /// Where answers are remembered.
    store: Option<PathBuf>,
    asker: Option<Box<dyn Asker>>,
}

/// Places that an answer was given about: those for reading only, and those for reading and writing.
#[derive(Debug, Default)]
struct Places {
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
}

impl Places {
    fn add(&mut self, place: PathBuf, write: bool) {
        if write {
            self.write.push(place);
        } else {
            self.read.push(place);
        }
    }
}

/// What the engine decides without the user.
enum Decision {
    Allow,
    Deny,
    /// No program does this, whatever it was allowed, for the reason given.
    Forbidden(&'static str),
    Ask(Question),
}

fn covered(places: &[PathBuf], path: &Path) -> bool {
    places.iter().any(|place| path.starts_with(place))
}

/// What `path` is called inside `folder`, if it is in it; both resolved. A system that ignores
/// capital letters spells one folder in many ways, so the disk is asked too.
fn within<'a>(path: &'a Path, folder: &Path) -> Option<&'a Path> {
    if let Ok(inside) = path.strip_prefix(folder) {
        return Some(inside);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |path: &Path| std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
        let wanted = id(folder)?;
        let above = path.ancestors().find(|above| id(above) == Some(wanted))?;
        path.strip_prefix(above).ok()
    }
    // Windows gives each folder that is there one spelling, which `resolve` took.
    #[cfg(not(unix))]
    None
}

/// The name of a file as it is compared with those that are kept: in small letters, and as Windows
/// reads a name of a file that is not there yet.
fn plain_name(name: &std::ffi::OsStr) -> String {
    let mut name = name.to_string_lossy().to_lowercase();
    if cfg!(windows) {
        let stream = name.find(':').unwrap_or(name.len());
        name.truncate(stream);
        name.truncate(name.trim_end_matches([' ', '.']).len());
    }
    name
}

/// Whether the folder at `path` holds, at any depth, a file that says what a program may do or what
/// it runs, or the folder of git. Also `true` when that cannot be told.
fn holds_project_files(path: &Path) -> bool {
    if !std::fs::symlink_metadata(path).is_ok_and(|about| about.is_dir()) {
        return false;
    }
    let mut folders = vec![path.to_path_buf()];
    let mut left = MOST_LOOKED_AT;
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            return true;
        };
        for entry in entries {
            let Ok((entry, kind)) = entry.and_then(|entry| {
                let kind = entry.file_type()?;
                Ok((entry, kind))
            }) else {
                return true;
            };
            let name = plain_name(&entry.file_name());
            if left == 0 || matches!(name.as_str(), MANIFEST | LOCK | ".git" | STORE) {
                return true;
            }
            left -= 1;
            // A link is not followed: it is moved as it is.
            if kind.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    false
}

/// `path` with the links of the folders it is in followed, and not one that it is itself: removing
/// a link, or putting a file over it, changes the folder that the link is in.
fn entry_of(path: &Path, trusted: &[String]) -> Option<PathBuf> {
    let name = path.file_name()?;
    Some(resolve(path.parent()?, trusted).ok()?.join(name))
}

impl State {
    pub(crate) fn new(
        project: &Project,
        options: &CliOptions,
        data_dir: Option<&Path>,
        asker: Box<dyn Asker>,
    ) -> Self {
        // What the user chose says which shares of the network may be used; what the program
        // declares does not.
        let mut networks = Vec::new();
        let mut choose = |path: &Path| {
            let mut trusted = chosen(path);
            let resolved = resolve(path, &trusted);
            if let Ok(resolved) = &resolved {
                // A mapped drive of Windows turns into its share.
                trusted.extend(chosen(resolved));
            }
            networks.extend(trusted);
            resolved
        };
        let root = choose(&project.root).unwrap_or_else(|_| project.root.clone());
        // `--allow` is for reading and writing.
        let allowed: Vec<PathBuf> = options
            .allow_files
            .iter()
            .filter_map(|path| choose(path).ok())
            .collect();
        // `--allow read=` is for reading only.
        let readable: Vec<PathBuf> = options
            .allow_read
            .iter()
            .filter_map(|path| choose(path).ok())
            .collect();
        let store = data_dir.and_then(|dir| choose(&dir.join(STORE)).ok());
        // Packed also when the way to the file cannot be followed, as through a link to a share:
        // a game is never remembered by its folder, which another one of its name and id has too.
        let packed = project
            .built
            .as_ref()
            .map(|file| choose(file).unwrap_or_else(|_| file.clone()));
        let known_as = packed.clone().unwrap_or_else(|| root.clone());
        let declared = project
            .manifest
            .permissions
            .files
            .iter()
            .filter_map(|entry| {
                let place = root.join(entry);
                // The entry itself too: joined to the project it may no longer look like a share.
                let away = far(Path::new(entry), &networks);
                (!away)
                    .then(|| resolve(&place, &networks))?
                    .inspect_err(|e| tracing::warn!("{MANIFEST}: files: {entry}: {e}"))
                    .ok()
            })
            .collect();
        // A share is found by its name and again by where the name led: once is enough.
        networks.sort();
        networks.dedup();
        // A packed game reads its code and its `tern.toml` from the pak, which nothing writes.
        let packages = packed.is_none() && root.join(LOCK).is_file();
        let linked = [MANIFEST, LOCK, ".git"]
            .iter()
            .filter(|_| packages)
            .map(|name| root.join(name))
            .filter(|file| std::fs::symlink_metadata(file).is_ok_and(|about| about.is_symlink()))
            .filter_map(|file| resolve(&file, &networks).ok())
            .collect();
        let native_plugins = packed.is_none() && project.manifest.permissions.native_plugins;
        let mut state = State {
            native_plugins,
            plugins: plugins::Answers::new(&options.allow_plugins),
            packages,
            linked,
            root,
            known_as,
            packed,
            key: OnceCell::new(),
            networks,
            declared,
            granted: Places::default(),
            refused: Places::default(),
            store,
            asker: Some(asker),
        };
        state.granted = state.remembered();
        state.granted.write.extend(allowed);
        state.granted.read.extend(readable);
        state
    }

    /// The key of the remembered answers: the project folder, or for a packed game a digest of
    /// its pak. `None` when there is none to be had, and then nothing is remembered.
    fn key(&self) -> Option<&str> {
        let key = self.key.get_or_init(|| match &self.packed {
            Some(file) => pak_key(file)
                .inspect_err(|e| tracing::warn!("{}: {e}", file.display()))
                .ok(),
            None => self.root.to_str().map(str::to_string),
        });
        key.as_deref()
    }

    /// What was allowed to this program for good.
    fn remembered(&self) -> Places {
        let Some(store) = &self.store else {
            return Places::default();
        };
        let file = match read_store(store) {
            Ok(file) => file,
            Err(error) => {
                tracing::warn!("{}: {error}", store.display());
                return Places::default();
            }
        };
        // The whole pak is read for its key: only when an answer may be kept under one.
        if self.packed.is_some() && !file.keys().any(|key| key.starts_with(PAK_KEY)) {
            return Places::default();
        }
        self.key()
            .map(|key| remembered(&file, key))
            .unwrap_or_default()
    }

    /// Whether `path`, resolved, is inside the project folder.
    pub(crate) fn inside(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }

    /// Whether `path`, resolved, is one of the places of a project with packages that its program
    /// does not write: they say what the project may do and what code it runs.
    fn keeps(&self, path: &Path) -> bool {
        if !self.packages {
            return false;
        }
        if covered(&self.linked, path) {
            return true;
        }
        let Some(inside) = within(path, &self.root) else {
            return false;
        };
        inside.components().enumerate().any(|(depth, part)| {
            match plain_name(part.as_os_str()).as_str() {
                "packages" => depth == 0,
                // Anywhere: a `tern.toml` next to a script makes that folder its project, with
                // permissions of its own.
                MANIFEST | LOCK | ".git" => true,
                _ => false,
            }
        })
    }

    /// Why no program does this to `path`, resolved, whatever it was allowed.
    fn forbids(&self, path: &Path, access: Access) -> Option<&'static str> {
        if matches!(access, Access::Asset | Access::Read) {
            return None;
        }
        // What is loaded from there is native code, which a program must not be able to put.
        if self.native_plugins
            && within(path, &self.root).is_some_and(|inside| {
                inside
                    .components()
                    .next()
                    .is_some_and(|first| plain_name(first.as_os_str()) == plugins::FOLDER)
            })
        {
            return Some(
                "cannot be written: it is where the native plugins of the project are loaded from",
            );
        }
        if self.keeps(path) {
            return Some(
                "cannot be written: in a project with packages, packages/ and any tern.toml, \
                 tern.lock or .git are not the program's to change",
            );
        }
        if access != Access::Delete {
            return None;
        }
        // Another folder could be put where one of these was, with other files in it.
        if let Some(store) = &self.store
            && within(store, path).is_some()
        {
            return Some(
                "cannot be moved or removed: what you have allowed programs to do is kept in it",
            );
        }
        let takes_along = self.packages
            && (within(&self.root, path).is_some()
                || self.linked.iter().any(|kept| kept.starts_with(path))
                || holds_project_files(path));
        takes_along.then_some(
            "cannot be moved or removed: in a project with packages, a program does not move or \
             remove its project folder, one above it, or a folder that holds a tern.toml, a \
             tern.lock or a .git",
        )
    }

    fn decide(&self, path: &Path, access: Access) -> Decision {
        let write = matches!(access, Access::Write | Access::Delete | Access::Snapshot);
        // The answers file is never the program's to write.
        if write && self.store.as_deref() == Some(path) {
            return Decision::Deny;
        }
        if let Some(why) = self.forbids(path, access) {
            return Decision::Forbidden(why);
        }
        let free = match access {
            Access::Asset => self.inside(path),
            Access::Snapshot => path.starts_with(self.root.join("out")),
            Access::Read | Access::Write | Access::Delete => false,
        };
        // Leave to write is leave to read; leave to read is not leave to write.
        if free
            || covered(&self.granted.write, path)
            || (!write && covered(&self.granted.read, path))
        {
            return Decision::Allow;
        }
        // Who may not read may not write either.
        if covered(&self.refused.read, path) || (write && covered(&self.refused.write, path)) {
            return Decision::Deny;
        }
        let question = |place: &Path, write, declared| {
            Decision::Ask(Question {
                project: self.known_as.clone(),
                path: place.to_path_buf(),
                write,
                declared,
            })
        };
        let listed = self.declared.iter().filter(|place| path.starts_with(place));
        // The narrowest listed place, unless one inside the project covers the path.
        match listed.clone().find(|place| self.inside(place)) {
            Some(_) => Decision::Allow,
            None => match listed.max_by_key(|place| place.as_os_str().len()) {
                // An entry of `files` is for reading and writing, and is asked about as such.
                Some(place) => question(place, true, true),
                None => question(path, write, false),
            },
        }
    }

    /// Keeps what the user answered.
    fn answered(&mut self, question: &Question, answer: Answer) {
        let place = question.path.clone();
        match answer {
            Answer::Once | Answer::Always => {
                self.granted.add(place.clone(), question.write);
                if answer == Answer::Always
                    && let Some(store) = &self.store
                    && let Some(key) = self.key()
                    && let Err(error) = remember(store, key, &place, question.write)
                {
                    tracing::warn!("the permission could not be remembered: {error}");
                }
            }
            // A no to a listed place, or to reading, is a no to everything there. A no to writing a
            // file leaves reading it to be asked.
            Answer::No => self
                .refused
                .add(place, question.write && !question.declared),
        }
    }

    /// Tells the asker how to know of Ctrl+C.
    pub(crate) fn watch_interrupts(&mut self, taken: Rc<dyn Fn() -> bool>) {
        if let Some(asker) = &mut self.asker {
            asker.watch_interrupts(taken);
        }
    }

    /// The `PermissionError` for a refused access, which says how to allow it.
    fn refusal(&self, function: &str, path: &Path, window_open: bool) -> ApiError {
        let entry = match path.strip_prefix(&self.root) {
            Ok(rest) if !rest.as_os_str().is_empty() => {
                format!("./{}", rest.display().to_string().replace('\\', "/"))
            }
            _ => shown(path).replace('\\', "/"),
        };
        let mut message = format!("{function}: access to {} is not allowed", shown(path));
        if self.inside(path) {
            message.push_str(&format!(
                "; add \"{entry}\" to files under [permissions] in {MANIFEST}"
            ));
        } else {
            message.push_str(&format!(
                "; run with --allow files={entry}, or list it in {MANIFEST} and answer yes"
            ));
        }
        if window_open {
            message.push_str(" (the engine cannot ask while the window is open yet)");
        }
        ApiError::permission(message)
    }
}

/// What a key of the remembered answers of a packed game starts with.
const PAK_KEY: &str = "pak:";

/// The key of a packed game: the digest of its pak, which is the same in the `.ternpak` and in
/// the standalone program made from it.
fn pak_key(file: &Path) -> io::Result<String> {
    let (start, len) = match te_pak::exe::find(file)? {
        te_pak::exe::Payload::Pak { start, len } => (start, len),
        _ => (0, u64::MAX),
    };
    let mut source = std::fs::File::open(file)?;
    source.seek(SeekFrom::Start(start))?;
    let mut source = source.take(len);
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 1 << 16];
    loop {
        match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => digest.update(&buffer[..count]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let digest = digest.finish();
    let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{PAK_KEY}{hex}"))
}

/// The places remembered for a project: `files` for reading and writing, `read` for reading.
///
/// They are compared as they are written, without following links: what was allowed is the place
/// that was there, and a link put in its way later leads somewhere that was not.
fn remembered(file: &toml::Table, key: &str) -> Places {
    let mut places = Places::default();
    let Some(project) = file.get(key) else {
        return places;
    };
    let entries = |key: &str| -> Vec<PathBuf> {
        let list = project.get(key).and_then(toml::Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .collect()
    };
    places.write = entries("files");
    places.read = entries("read");
    places
}

/// The remembered answers: empty if there is no file yet, an error if it cannot be read.
fn read_store(store: &Path) -> io::Result<toml::Table> {
    match std::fs::read_to_string(store) {
        Ok(text) => text
            .parse()
            .map_err(|_| io::Error::other("the file is damaged; it is left as it is")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(e),
    }
}

/// Adds a place to the remembered ones of a project. A file that cannot be read is not written over:
/// it holds the answers of other projects too.
fn remember(store: &Path, key: &str, place: &Path, write: bool) -> io::Result<()> {
    let Some(place) = place.to_str() else {
        return Err(io::Error::other("the path is not valid text"));
    };
    let damaged = damaged_store;
    let mut file = read_store(store)?;
    let project = file
        .entry(key)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(damaged)?;
    let places = project
        .entry(if write { "files" } else { "read" })
        .or_insert_with(|| toml::Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(damaged)?;
    let place = toml::Value::String(place.to_string());
    if !places.contains(&place) {
        places.push(place);
    }
    write_store(store, &file)
}

fn damaged_store() -> io::Error {
    io::Error::other("the file is damaged; it is left as it is")
}

fn write_store(store: &Path, file: &toml::Table) -> io::Result<()> {
    if let Some(folder) = store.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Whole or not at all.
    let temporary = store.with_extension(format!("toml.{}", std::process::id()));
    std::fs::write(&temporary, file.to_string())?;
    std::fs::rename(&temporary, store).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Asks while the window is open. Not built yet: the access is refused.
fn ask_modal(_shared: &Shared, _question: &Question) -> Option<Answer> {
    None
}

/// Whether a file that a resource names (a model its materials and textures) may be read without
/// asking: it is in the project or in a place already allowed. The user is never asked about such a
/// file, or a model could ask without end.
pub(crate) fn permitted(shared: &Shared, path: &Path) -> bool {
    let networks = shared.with(|e| e.permissions.networks.clone());
    resolve(path, &networks).is_ok_and(|path| {
        shared.with(|e| matches!(e.permissions.decide(&path, Access::Asset), Decision::Allow))
    })
}

/// Checks an access to a path as a script gave it (relative paths are of the project folder), asking
/// the user if need be. Gives the resolved path, which is the one to open. `function` names the call
/// in the error.
pub fn check(shared: &Shared, function: &str, path: &str, access: Access) -> ApiResult<PathBuf> {
    if path.is_empty() || path.contains('\0') {
        return Err(ApiError::value(format!("{function}: not a file name")));
    }
    let (root, networks) =
        shared.with(|e| (e.permissions.root.clone(), e.permissions.networks.clone()));
    let away = || {
        ApiError::permission(format!(
            "{function}: {path} is a place on the network, which a program cannot use"
        ))
    };
    // As the script wrote it too: joined to the project it may no longer look like a share.
    if far(Path::new(path), &networks) {
        return Err(away());
    }
    let resolved = resolve(&root.join(path), &networks).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied if e.raw_os_error().is_none() => away(),
        _ => ApiError::os(format!("{function}: cannot use {path}: {e}")),
    })?;
    // Said apart from other refusals: listing it in `files` would not help.
    let forbidden =
        |path: &Path, why: &str| ApiError::permission(format!("{function}: {} {why}", shown(path)));
    // The path as it is named too, when it is a link: what is removed or replaced is the link.
    if !matches!(access, Access::Asset | Access::Read)
        && let Some(entry) = entry_of(&root.join(path), &networks)
        && entry != resolved
        && let Some(why) = shared.with(|e| e.permissions.forbids(&entry, access))
    {
        return Err(forbidden(&entry, why));
    }
    let decision = shared.with(|e| e.permissions.decide(&resolved, access));
    let window_open = shared.with(|e| e.session.window_open());
    let refused =
        |shared: &Shared| shared.with(|e| e.permissions.refusal(function, &resolved, window_open));
    let question = match decision {
        Decision::Allow => return Ok(resolved),
        Decision::Deny => return Err(refused(shared)),
        Decision::Forbidden(why) => return Err(forbidden(&resolved, why)),
        Decision::Ask(question) => question,
    };
    if shared.with(|e| e.options.headless || e.session.headless) {
        return Err(refused(shared));
    }
    let mut interrupted = false;
    let answer = {
        // The time the user takes to answer is not the program's.
        let _not_counted = crate::watchdog::watchdog(shared).pause();
        if window_open {
            ask_modal(shared, &question)
        } else {
            // What the program printed goes out before the question.
            crate::console::flush(shared);
            // Out of the engine while it waits for the user.
            let mut asker = shared.with(|e| e.permissions.asker.take());
            let answer = asker.as_mut().and_then(|asker| asker.ask(&question));
            interrupted = asker.as_mut().is_some_and(|asker| asker.interrupted());
            shared.with(|e| e.permissions.asker = asker);
            answer
        }
    };
    // Ctrl+C at the question is a no, and stops the program.
    let answer = if interrupted {
        Some(Answer::No)
    } else {
        answer
    };
    if let Some(answer) = answer {
        shared.with(|e| e.permissions.answered(&question, answer));
    }
    if interrupted {
        // The question is left on a line of its own.
        let _ = writeln!(io::stderr());
        return Err(ApiError::stopped_at_question());
    }
    match answer {
        Some(Answer::Once | Answer::Always) => Ok(resolved),
        Some(Answer::No) | None => Err(refused(shared)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_on_the_network_are_told_by_their_text() {
        for (path, place) in [
            (r"\\Host\Share\a.txt", "host/share"),
            ("//host/share", "host/share"),
            (r"\/host/share\x", "host/share"),
            (r"\\?\UNC\host\share\a", "host/share"),
            (r"\??\UNC\host\share\a", "host/share"),
            ("//./unc/host/share", "host/share"),
            (r"\\host", "host/"),
            (r"\\.\pipe\x", "device pipe"),
            (r"\\?\GLOBALROOT\Device\Mup\host\share", "device globalroot"),
        ] {
            assert_eq!(network_place(path).as_deref(), Some(place), "{path}");
        }
        for path in [
            "a.txt",
            "/etc/passwd",
            r"\a",
            r"data\\a",
            "data//a",
            "../a",
            r"C:\a",
            r"\\?\C:\a",
            r"\??\c:\a",
            r"\\?\C:",
        ] {
            assert_eq!(network_place(path), None, "{path}");
        }
    }

    #[test]
    fn canonical_paths_of_windows_are_shown_in_the_ordinary_way() {
        for (canonical, ordinary) in [
            (r"\\?\C:\a\b", r"C:\a\b"),
            (r"\\?\UNC\host\share\a", r"\\host\share\a"),
            ("/a/b", "/a/b"),
        ] {
            assert_eq!(shown(Path::new(canonical)), ordinary);
        }
    }

    #[test]
    fn a_project_with_packages_keeps_what_says_which_code_runs() {
        let folder = std::env::temp_dir().join(format!("te-api-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("packages/p")).unwrap();
        std::fs::write(folder.join(MANIFEST), "[permissions]\nfiles = [\".\"]\n").unwrap();
        let state = || {
            let project = Project::in_folder(&folder).unwrap();
            State::new(&project, &CliOptions::default(), None, Box::new(Deny))
        };
        let allowed = |state: &State, name: &str, access| {
            let path = resolve(&state.root.join(name), &[]).unwrap();
            matches!(state.decide(&path, access), Decision::Allow)
        };
        let kept = [
            MANIFEST,
            LOCK,
            "packages",
            "packages/p/__init__.tern",
            "packages/new.tern",
            "Packages/p/x",
            "TERN.TOML",
            ".git/hooks/pre-commit",
            "src/tern.toml",
            "src/deeper/tern.lock",
        ];
        // Without a tern.lock these are files as any other.
        let before = state();
        for name in kept {
            assert!(allowed(&before, name, Access::Write), "{name}");
        }
        std::fs::write(folder.join(LOCK), "version = 1\n").unwrap();
        let with = state();
        for name in kept {
            assert!(!allowed(&with, name, Access::Write), "{name}");
            assert!(allowed(&with, name, Access::Read), "{name}");
        }
        for name in ["data/packages/x", "notes.txt", "tern.toml.bak"] {
            assert!(allowed(&with, name, Access::Write), "{name}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_packed_game_is_named_by_its_file_and_remembered_by_what_is_in_it() {
        let folder = std::env::temp_dir().join(format!("te-api-packed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("game")).unwrap();
        std::fs::write(folder.join("one.game"), "one").unwrap();
        std::fs::write(folder.join("two.game"), "two").unwrap();
        let asked = folder.join("notes.txt");
        let options = CliOptions::default();
        let state = |file: &str| {
            let mut project = Project::bare(folder.join("game"));
            project.built = Some(folder.join(file));
            State::new(&project, &options, Some(&folder), Box::new(Deny))
        };

        let mut first = state("one.game");
        let asked = resolve(&asked, &[]).unwrap();
        let Decision::Ask(question) = first.decide(&asked, Access::Read) else {
            panic!("outside the game folder");
        };
        assert!(question.project.ends_with("one.game"), "{question:?}");
        first.answered(&question, Answer::Always);

        // The same game folder, another file: what was allowed to the first is not for it.
        assert!(matches!(
            state("one.game").decide(&asked, Access::Read),
            Decision::Allow
        ));
        assert!(matches!(
            state("two.game").decide(&asked, Access::Read),
            Decision::Ask(_)
        ));

        // A copy of the game is the same game; another one in the place of the first is not.
        std::fs::copy(folder.join("one.game"), folder.join("copy.game")).unwrap();
        assert!(matches!(
            state("copy.game").decide(&asked, Access::Read),
            Decision::Allow
        ));
        std::fs::copy(folder.join("two.game"), folder.join("one.game")).unwrap();
        assert!(matches!(
            state("one.game").decide(&asked, Access::Read),
            Decision::Ask(_)
        ));

        // A standalone program and the pak in it are one game.
        let mut program = Vec::new();
        te_pak::exe::write(&mut program, b"a runtime", b"one").unwrap();
        std::fs::write(folder.join("program.game"), program).unwrap();
        assert!(matches!(
            state("program.game").decide(&asked, Access::Read),
            Decision::Allow
        ));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_game_whose_file_cannot_be_followed_is_not_remembered_by_its_folder() {
        let folder = std::env::temp_dir().join(format!("te-api-lost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("game")).unwrap();
        // A link to itself stands for any way that cannot be followed.
        std::os::unix::fs::symlink("lost.game", folder.join("lost.game")).unwrap();
        let options = CliOptions::default();
        let state = |built: Option<&str>| {
            let mut project = Project::bare(folder.join("game"));
            project.built = built.map(|file| folder.join(file));
            State::new(&project, &options, Some(&folder), Box::new(Deny))
        };
        let asked = resolve(&folder, &[]).unwrap().join("notes.txt");
        let mut first = state(Some("lost.game"));
        let Decision::Ask(question) = first.decide(&asked, Access::Read) else {
            panic!("outside the game folder");
        };
        assert!(question.project.ends_with("lost.game"), "{question:?}");
        first.answered(&question, Answer::Always);
        for built in [None, Some("lost.game")] {
            assert!(matches!(
                state(built).decide(&asked, Access::Read),
                Decision::Ask(_)
            ));
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_project_file_cannot_list_a_place_on_the_network() {
        let mut project = Project::bare(std::env::temp_dir());
        project.manifest.permissions.files = vec![
            r"\\host.invalid\share".to_string(),
            "//host.invalid/share".to_string(),
            r"\??\UNC\host.invalid\share".to_string(),
            "data".to_string(),
        ];
        let options = CliOptions::default();
        let state = State::new(&project, &options, None, Box::new(Deny));
        assert_eq!(state.declared, [state.root.join("data")]);
        assert!(state.networks.is_empty());

        // What the user allows on the command line is the user's choice.
        let options = CliOptions {
            allow_files: vec![PathBuf::from("//host.invalid/share/x")],
            ..CliOptions::default()
        };
        let state = State::new(&project, &options, None, Box::new(Deny));
        assert_eq!(state.networks, ["host.invalid/share"]);
    }
}
