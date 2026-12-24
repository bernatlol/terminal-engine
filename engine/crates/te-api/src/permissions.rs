//! What a program may touch outside its own assets, and asking the user.
//!
//! Reading assets (pictures, sounds, models, fonts, modules) inside the project folder is always
//! allowed. Everything else — `te.fs`, `open`, writing pictures, and loading assets from outside the
//! project — needs a place listed in `files` under `[permissions]` of `tern.toml`, `--allow`, or a
//! yes from the user. A listed place outside the project folder is not enough by itself: a program
//! from someone else could list the whole disk, so the user is asked about it too.
//!
//! Paths are compared after following links and `..` as the system would, and what is checked is what
//! is then opened.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};

use crate::config::CliOptions;
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::project::{MANIFEST, Project};

/// The file of remembered answers, in the user's data folder.
const STORE: &str = "permissions.toml";

/// Most links that are followed to resolve one path.
const MOST_LINKS: u32 = 40;

/// What is to be done with a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reading a resource of the program (an image, a sound, a module): free inside the project.
    Asset,
    /// Reading a file.
    Read,
    /// Writing a file.
    Write,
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
    /// The project folder.
    pub project: PathBuf,
    /// The file or folder that access is asked for, resolved.
    pub path: PathBuf,
    /// Whether it would be written.
    pub write: bool,
    /// Whether `tern.toml` lists it (and it is asked about because it is outside the project).
    pub declared: bool,
}

impl Question {
    /// The question as text, without the answers to choose from.
    pub fn text(&self) -> String {
        let what = if self.write { "read and write" } else { "read" };
        // Control characters of a file name must not reach the terminal.
        let clean = |path: &Path| -> String {
            shown(path)
                .chars()
                .map(|c| if c.is_control() { '?' } else { c })
                .collect()
        };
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

/// Asks the user while no window is open.
pub trait Asker {
    /// The answer, or `None` if there is nobody to ask.
    fn ask(&mut self, question: &Question) -> Option<Answer>;
}

/// Asks on the terminal, if the program has one for input and for output.
#[derive(Debug, Clone, Copy, Default)]
pub struct StdinAsker;

impl Asker for StdinAsker {
    fn ask(&mut self, question: &Question) -> Option<Answer> {
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return None;
        }
        let mut err = io::stderr().lock();
        loop {
            write!(
                err,
                "{}\nAllow? [o]nce / [a]lways / [n]o: ",
                question.text()
            )
            .ok()?;
            err.flush().ok()?;
            let mut line = String::new();
            if io::stdin().lock().read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Some(answer) = parse_answer(&line) {
                return Some(answer);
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
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => text,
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
pub(crate) fn resolve(path: &Path) -> io::Result<PathBuf> {
    // A canonical path of Windows (`\\?\C:\...`) takes `/` and `..` as parts of a name: a path that
    // was joined to one goes back to the ordinary spelling first.
    let path = if cfg!(windows) {
        PathBuf::from(shown(path))
    } else {
        path.to_path_buf()
    };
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
    /// What `tern.toml` lists, resolved.
    declared: Vec<PathBuf>,
    /// Allowed without asking: `--allow`, remembered answers and answers of this run.
    granted: Vec<PathBuf>,
    /// Refused in this run, not to be asked again.
    refused: Vec<PathBuf>,
    /// Where answers are remembered.
    store: Option<PathBuf>,
    asker: Option<Box<dyn Asker>>,
}

/// What the engine decides without the user.
enum Decision {
    Allow,
    Deny,
    Ask(Question),
}

impl State {
    pub(crate) fn new(
        project: &Project,
        options: &CliOptions,
        data_dir: Option<&Path>,
        asker: Box<dyn Asker>,
    ) -> Self {
        let root = resolve(&project.root).unwrap_or_else(|_| project.root.clone());
        let declared = project
            .manifest
            .permissions
            .files
            .iter()
            .filter_map(|entry| resolve(&root.join(entry)).ok())
            .collect();
        let mut granted: Vec<PathBuf> = options
            .allow_files
            .iter()
            .filter_map(|path| resolve(path).ok())
            .collect();
        let store = data_dir.and_then(|dir| resolve(&dir.join(STORE)).ok());
        if let Some(store) = &store {
            granted.extend(remembered(store, &root));
        }
        State {
            root,
            declared,
            granted,
            refused: Vec::new(),
            store,
            asker: Some(asker),
        }
    }

    /// Whether `path`, resolved, is inside the project folder.
    pub(crate) fn inside(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }

    fn decide(&self, path: &Path, access: Access) -> Decision {
        let write = matches!(access, Access::Write | Access::Snapshot);
        // The answers file is never the program's to write.
        if write && self.store.as_deref() == Some(path) {
            return Decision::Deny;
        }
        let free = match access {
            Access::Asset => self.inside(path),
            Access::Snapshot => path.starts_with(self.root.join("out")),
            Access::Read | Access::Write => false,
        };
        let covered = |places: &[PathBuf]| places.iter().any(|place| path.starts_with(place));
        if free || covered(&self.granted) {
            return Decision::Allow;
        }
        if covered(&self.refused) {
            return Decision::Deny;
        }
        let question = |place: &Path, declared| {
            Decision::Ask(Question {
                project: self.root.clone(),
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
                Some(place) => question(place, true),
                None => question(path, false),
            },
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

/// The places remembered for a project.
fn remembered(store: &Path, root: &Path) -> Vec<PathBuf> {
    let Some(file) = read_store(store) else {
        return Vec::new();
    };
    let Some(key) = root.to_str() else {
        return Vec::new();
    };
    let entries = file.get(key).and_then(|p| p.get("files"));
    let entries = entries.and_then(toml::Value::as_array);
    entries
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .filter_map(|path| resolve(Path::new(path)).ok())
        .collect()
}

fn read_store(store: &Path) -> Option<toml::Table> {
    let text = std::fs::read_to_string(store).ok()?;
    text.parse()
        .inspect_err(|e| tracing::warn!("{}: {e}", store.display()))
        .ok()
}

/// Adds a place to the remembered ones of a project.
fn remember(store: &Path, root: &Path, place: &Path) -> io::Result<()> {
    let (Some(key), Some(place)) = (root.to_str(), place.to_str()) else {
        return Err(io::Error::other("the path is not valid text"));
    };
    let mut file = read_store(store).unwrap_or_default();
    let project = file
        .entry(key)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let Some(project) = project.as_table_mut() else {
        return Err(io::Error::other("the file is damaged"));
    };
    let files = project
        .entry("files")
        .or_insert_with(|| toml::Value::Array(Vec::new()));
    let Some(files) = files.as_array_mut() else {
        return Err(io::Error::other("the file is damaged"));
    };
    let place = toml::Value::String(place.to_string());
    if !files.contains(&place) {
        files.push(place);
    }
    if let Some(folder) = store.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(store, file.to_string())
}

/// Asks while the window is open. Not built yet: the access is refused.
fn ask_modal(_shared: &Shared, _question: &Question) -> Option<Answer> {
    None
}

/// Whether a file that a resource names (a model its materials and textures) may be read without
/// asking: it is in the project or in a place already allowed. The user is never asked about such a
/// file, or a model could ask without end.
pub(crate) fn permitted(shared: &Shared, path: &Path) -> bool {
    resolve(path).is_ok_and(|path| {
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
    let root = shared.with(|e| e.permissions.root.clone());
    let resolved = resolve(&root.join(path))
        .map_err(|e| ApiError::os(format!("{function}: cannot use {path}: {e}")))?;
    let decision = shared.with(|e| e.permissions.decide(&resolved, access));
    let window_open = shared.with(|e| e.session.window_open());
    let refused =
        |shared: &Shared| shared.with(|e| e.permissions.refusal(function, &resolved, window_open));
    let question = match decision {
        Decision::Allow => return Ok(resolved),
        Decision::Deny => return Err(refused(shared)),
        Decision::Ask(question) => question,
    };
    if shared.with(|e| e.options.headless || e.session.headless) {
        return Err(refused(shared));
    }
    let answer = if window_open {
        ask_modal(shared, &question)
    } else {
        // The time the user takes to answer is not the script's.
        let _not_counted = crate::watchdog::watchdog(shared).pause();
        // Out of the engine while it waits for the user.
        let mut asker = shared.with(|e| e.permissions.asker.take());
        let answer = asker.as_mut().and_then(|asker| asker.ask(&question));
        shared.with(|e| e.permissions.asker = asker);
        answer
    };
    match answer {
        Some(answer @ (Answer::Once | Answer::Always)) => shared.with(|e| {
            let state = &mut e.permissions;
            state.granted.push(question.path.clone());
            if answer == Answer::Always
                && let Some(store) = &state.store
                && let Err(error) = remember(store, &state.root, &question.path)
            {
                tracing::warn!("the permission could not be remembered: {error}");
            }
            Ok(resolved.clone())
        }),
        Some(Answer::No) => {
            shared.with(|e| e.permissions.refused.push(question.path.clone()));
            Err(refused(shared))
        }
        None => Err(refused(shared)),
    }
}
