//! `tern add` and `tern remove`: the packages of a project, in its `packages` folder, locked to a
//! commit and a digest of its files in `tern.lock` (`docs/decisions/026-packages.md`).
//!
//! A package is code from someone else. Nothing of it runs here: its files are written as they are,
//! and everything that comes from it (names, texts, addresses of a `tern.lock`) is checked before
//! it is used or shown.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use te_api::project::{MANIFEST as PROJECT_FILE, Project};

use crate::build::size;
use crate::git::{Entry, Git, STOPPED, Want, ending, stop_asked};
use crate::script;

/// The file of a package that names it.
pub const PACKAGE_FILE: &str = "tern-package.toml";
/// What says which packages a project has, and what each is.
pub const LOCK_FILE: &str = "tern.lock";
/// Where they are, in the project.
pub const FOLDER: &str = "packages";

/// Most files of a package, the largest of them, and all of them together.
const MOST_FILES: usize = 2000;
const MOST_FILE: u64 = 16 << 20;
const MOST_TOTAL: u64 = 64 << 20;
/// Most files and folders that the tree of a commit may have.
const MOST_ENTRIES: usize = 4000;
/// The largest `tern.lock` and `tern-package.toml` that are read.
const LOCK_LIMIT: u64 = 1 << 20;
const PACKAGE_FILE_LIMIT: u64 = 1 << 16;
/// How many of the files of a package are listed when it is added.
const LISTED: usize = 60;

/// Names that no package takes, besides those of the standard library and the words of the
/// language: the engine's own, and those that would be mistaken for them.
const RESERVED: &[&str] = &[
    "te", "te_tern", "te_home", "tern", "builtins", "native", "packages",
];
const KEYWORDS: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
    "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// Arguments of `tern add`.
#[derive(clap::Args)]
pub struct AddArgs {
    /// The git repository of the package, such as https://example.com/name.git; without it, what
    /// tern.lock lists and is not there is fetched
    #[arg(value_name = "GIT-URL")]
    url: Option<String>,
    /// A tag, a branch or the whole id of a commit; what the repository offers when not given
    #[arg(long = "ref", value_name = "NAME", requires = "url")]
    reference: Option<String>,
    /// The project folder; the one with tern.toml here or above when not given
    #[arg(long, value_name = "DIR")]
    project: Option<PathBuf>,
}

/// Arguments of `tern remove`.
#[derive(clap::Args)]
pub struct RemoveArgs {
    /// The name of the package
    #[arg(value_name = "NAME")]
    name: String,
    /// The project folder; the one with tern.toml here or above when not given
    #[arg(long, value_name = "DIR")]
    project: Option<PathBuf>,
}

fn out(line: impl std::fmt::Display) {
    let _ = writeln!(io::stdout(), "{line}");
}

fn say(message: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

/// Whether a character is not seen, or changes the order or the lines that text is shown in.
fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
}

/// A text from someone else as it may be shown on a terminal.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c != '\n' && unseen(c) { '?' } else { c })
        .collect()
}

/// The first line of a text from someone else, cut short.
fn one_line(text: &str) -> String {
    clean(text.lines().next().unwrap_or_default())
        .chars()
        .take(200)
        .collect()
}

pub fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `url` is an address that a package may be fetched from: `https://host/path`,
/// `ssh://[user@]host[:port]/path` or `user@host:path`. Nothing that git would take for an option,
/// a file of this computer or a program of its own.
pub fn check_url(url: &str) -> Result<(), &'static str> {
    const FORMS: &str = "a package is fetched from https://host/path, ssh://[user@]host/path or \
                         user@host:path";
    if url.len() > 1000 {
        return Err("the address is too long");
    }
    if url.starts_with('-') {
        return Err("an address does not start with `-`");
    }
    if !url.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'.' | b'_' | b'~' | b'+' | b'-' | b'/' | b':' | b'@')
    }) {
        return Err("the address has a character that is not allowed in one");
    }
    // `ext::sh -c ...` and every other `transport::address`.
    if url.contains("::") {
        return Err(FORMS);
    }
    let word = |text: &str| {
        !text.is_empty()
            && !text.starts_with(['-', '.'])
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    let host = |text: &str| match text.split_once(':') {
        Some((name, port)) => {
            word(name) && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
        }
        None => word(text),
    };
    let path = |text: &str| !text.is_empty() && !text.starts_with('-') && !text.contains('@');
    let whole = if let Some(rest) = url.strip_prefix("https://") {
        // No `user@`: a name and a password written here would end in tern.lock.
        rest.split_once('/')
            .is_some_and(|(at, rest)| host(at) && path(rest))
    } else if let Some(rest) = url.strip_prefix("ssh://") {
        rest.split_once('/').is_some_and(|(authority, rest)| {
            let (user, at) = match authority.split_once('@') {
                Some((user, at)) => (Some(user), at),
                None => (None, authority),
            };
            user.is_none_or(word) && host(at) && path(rest)
        })
    } else if url.contains("://") {
        false
    } else {
        // Without the `user@` it would be a file of this computer: `C:name`, or `host:path`.
        url.split_once(':').is_some_and(|(authority, rest)| {
            authority
                .split_once('@')
                .is_some_and(|(user, at)| word(user) && word(at) && path(rest))
        })
    };
    if whole { Ok(()) } else { Err(FORMS) }
}

/// Whether `name` may be asked for as a tag or a branch.
fn check_ref(name: &str) -> Result<(), &'static str> {
    let fine = !name.is_empty()
        && name.len() <= 200
        && !name.starts_with(['-', '.', '/'])
        && !name.ends_with(['.', '/'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-' | b'/'));
    if fine {
        Ok(())
    } else {
        Err("that is not the name of a tag or a branch")
    }
}

/// Whether a package may be called `name`: a name that `import` can write, that is the same on
/// every system, and that is not the name of something else.
pub fn check_package_name(name: &str) -> Result<(), String> {
    let shown = clean(name);
    let plain = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !plain {
        return Err(format!(
            "'{}' cannot name a package: use up to 64 small letters, digits and _, starting with \
             a letter",
            one_line(&shown)
        ));
    }
    let why = if KEYWORDS.contains(&name) {
        "it is a word of the language"
    } else if RESERVED.contains(&name) {
        "it is a name of the engine"
    } else if tern_lang::stdlib_modules().any(|module| module == name) {
        "it is a module of the standard library"
    } else if te_pak::check_name(name).is_err() {
        "Windows keeps that name for a device"
    } else {
        return Ok(());
    };
    Err(format!("'{name}' cannot name a package: {why}"))
}

/// One package of `tern.lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Locked {
    name: String,
    url: String,
    /// The tag or branch that was asked for.
    reference: Option<String>,
    commit: String,
    /// The digest of the files that were written, see [`digest`].
    sha256: String,
}

/// `tern.lock`: the packages by name.
#[derive(Debug, Default, PartialEq, Eq)]
struct Lock(BTreeMap<String, Locked>);

impl Lock {
    /// What it says. It may come with a project from someone else: what is in it is checked as
    /// what a user types is.
    fn parse(text: &str) -> Result<Lock, String> {
        let wrong = |what: &str| format!("{LOCK_FILE}: {what}");
        let file: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| wrong(&clean(&e.to_string())))?;
        if file.get("version").and_then(toml::Value::as_integer) != Some(1) {
            return Err(wrong("it was written by another version of tern"));
        }
        let mut lock = Lock::default();
        let none = Vec::new();
        let list = match file.get("package") {
            None => &none,
            Some(toml::Value::Array(list)) => list,
            Some(_) => return Err(wrong("`package` must be a list, [[package]]")),
        };
        for entry in list {
            let text = |key: &str| {
                entry
                    .get(key)
                    .and_then(toml::Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| wrong(&format!("a package has no `{key}`")))
            };
            let locked = Locked {
                name: text("name")?,
                url: text("url")?,
                reference: entry.get("ref").map(|_| text("ref")).transpose()?,
                commit: text("commit")?,
                sha256: text("sha256")?,
            };
            check_package_name(&locked.name).map_err(|why| wrong(&why))?;
            let of = |why: &str| wrong(&format!("{}: {why}", locked.name));
            check_url(&locked.url).map_err(of)?;
            if let Some(reference) = &locked.reference {
                check_ref(reference).map_err(of)?;
            }
            if !is_commit(&locked.commit) {
                return Err(of("`commit` must be the whole id of a commit"));
            }
            if lock.0.insert(locked.name.clone(), locked).is_some() {
                return Err(wrong("a package is listed twice"));
            }
        }
        Ok(lock)
    }

    fn text(&self) -> String {
        let quoted = |text: &str| toml::Value::String(text.to_string()).to_string();
        let mut text = String::from(
            "# The packages of this project, written by `tern add` and `tern remove`.\n\
             # Keep it with the project: it says where each comes from and what its files are.\n\
             version = 1\n",
        );
        for locked in self.0.values() {
            let _ = write!(text, "\n[[package]]\nname = {}\n", quoted(&locked.name));
            let _ = writeln!(text, "url = {}", quoted(&locked.url));
            if let Some(reference) = &locked.reference {
                let _ = writeln!(text, "ref = {}", quoted(reference));
            }
            let _ = writeln!(text, "commit = {}", quoted(&locked.commit));
            let _ = writeln!(text, "sha256 = {}", quoted(&locked.sha256));
        }
        text
    }

    /// The lock of the project in `root`, empty if it has none.
    fn read(root: &Path) -> Result<Lock, String> {
        let file = root.join(LOCK_FILE);
        let cannot = |e: io::Error| format!("cannot read {}: {e}", file.display());
        match std::fs::metadata(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Lock::default()),
            Err(e) => return Err(cannot(e)),
            Ok(about) if !about.is_file() || about.len() > LOCK_LIMIT => {
                return Err(format!("{} is not a lock file", file.display()));
            }
            Ok(_) => {}
        }
        Lock::parse(&std::fs::read_to_string(&file).map_err(cannot)?)
    }

    /// Writes it whole or not at all; with no packages there is no file.
    fn write(&self, root: &Path) -> Result<(), String> {
        let file = root.join(LOCK_FILE);
        let cannot = |e: io::Error| format!("cannot write {}: {e}", file.display());
        if self.0.is_empty() {
            return match std::fs::remove_file(&file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(cannot(e)),
                _ => Ok(()),
            };
        }
        let temporary = root.join(format!(".{LOCK_FILE}.{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&temporary);
        File::create_new(&temporary)
            .and_then(|mut new| new.write_all(self.text().as_bytes()))
            // Over a link that may be there, never through it.
            .and_then(|()| std::fs::rename(&temporary, &file))
            .map_err(|e| {
                let _ = std::fs::remove_file(&temporary);
                cannot(e)
            })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// The digest of a package: the SHA-256 of a line `<sha256 of the file>  <path>` for each file, in
/// the order of the paths, as `sha256sum` writes them.
fn digest(files: &BTreeMap<String, String>) -> String {
    let mut lines = String::new();
    for (path, hash) in files {
        let _ = writeln!(lines, "{hash}  {path}");
    }
    sha256(lines.as_bytes())
}

/// Files that are not counted in a package: hidden ones, and what a file manager leaves.
fn not_counted(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("thumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini")
}

/// The digest of what is in the folder of a package now.
fn folder_digest(folder: &Path) -> Result<String, String> {
    fn walk(
        folder: &Path,
        prefix: &str,
        files: &mut BTreeMap<String, String>,
        left: &mut (usize, u64),
    ) -> Result<(), String> {
        let cannot = |e: io::Error| format!("cannot read {}: {e}", folder.display());
        for entry in std::fs::read_dir(folder).map_err(cannot)? {
            let entry = entry.map_err(cannot)?;
            let name = entry.file_name();
            let name = name.to_str().ok_or("a name in it is not valid text")?;
            if not_counted(name) {
                continue;
            }
            // No package has one, and a line end in a name would make one file read as two in
            // what the digest is made of.
            if name.chars().any(unseen) {
                return Err("a name in it has characters that are not seen".to_string());
            }
            // Of the entry itself: a link is not followed.
            let kind = entry.file_type().map_err(cannot)?;
            left.0 = left
                .0
                .checked_sub(1)
                .ok_or("it has files that were not there")?;
            if kind.is_dir() {
                walk(&entry.path(), &format!("{prefix}{name}/"), files, left)?;
            } else if kind.is_file() {
                let mut bytes = Vec::new();
                File::open(entry.path())
                    .and_then(|file| file.take(MOST_FILE + 1).read_to_end(&mut bytes))
                    .map_err(cannot)?;
                left.1 = left
                    .1
                    .checked_sub(bytes.len() as u64)
                    .ok_or("it is larger than it was")?;
                files.insert(format!("{prefix}{name}"), sha256(&bytes));
            } else {
                return Err("it has a link in it".to_string());
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    walk(folder, "", &mut files, &mut (MOST_ENTRIES, MOST_TOTAL))?;
    Ok(digest(&files))
}

/// How the folder of a package is, against the lock.
#[derive(Debug, PartialEq, Eq)]
enum State {
    Same,
    Missing,
    Changed(String),
}

fn state(root: &Path, locked: &Locked) -> State {
    let folder = root.join(FOLDER).join(&locked.name);
    let real_folder = |path: &Path| std::fs::symlink_metadata(path).map(|about| about.is_dir());
    match real_folder(&folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return State::Missing,
        Ok(true) if real_folder(&root.join(FOLDER)).unwrap_or(false) => {}
        _ => return State::Changed("it is not a folder of the project".to_string()),
    }
    match folder_digest(&folder) {
        Ok(found) if found == locked.sha256 => State::Same,
        Ok(_) => State::Changed("its files are not those that were added".to_string()),
        Err(why) => State::Changed(why),
    }
}

fn changed(name: &str, why: &str) -> String {
    format!(
        "{FOLDER}/{name} is not what {LOCK_FILE} says: {why}. To have it as it was, delete the \
         folder and run `tern add`; to keep your changes, take its entry out of {LOCK_FILE}, and \
         it is code of your own"
    )
}

/// Checks that each package that the project in `root` lists is there, and is what was added.
pub fn verify(root: &Path) -> Result<(), String> {
    let lock = Lock::read(root)?;
    for locked in lock.0.values() {
        match state(root, locked) {
            State::Same => {}
            State::Missing => {
                return Err(format!(
                    "the package {} is not in {FOLDER}/: run `tern add` to fetch what {LOCK_FILE} \
                     lists",
                    locked.name
                ));
            }
            State::Changed(why) => return Err(changed(&locked.name, &why)),
        }
    }
    Ok(())
}

/// The names of the packages that the project in `root` lists.
pub fn listed(root: &Path) -> Result<BTreeSet<String>, String> {
    Ok(Lock::read(root)?.0.into_keys().collect())
}

/// Checks the packages that `tern run` lets the script at `path`, or in the folder `path`, import:
/// that they are what was added, and that the script is limited by the `tern.toml` of their project.
pub fn verify_for(path: &Path) -> Result<(), String> {
    // Named as `tern run` names it: `import` goes by that name, and not by where its links lead.
    // A project file that cannot be read is told of when the script is run.
    let Ok(script) = tern_bind::script_of(path) else {
        return Ok(());
    };
    let folder = script.parent().unwrap_or(Path::new(""));
    let Some(root) = script::project_root(folder) else {
        return Ok(());
    };
    verify(&root)?;
    if listed(&root)?.is_empty() {
        return Ok(());
    }
    // What limits a script goes by where it really is, and never looks up to the home folder: it
    // must come to the same project, or the packages would run with no limit, or with that of
    // another one.
    match Project::of_script(&script) {
        Ok(limits) if limits.root.canonicalize().ok() != root.canonicalize().ok() => Err(format!(
            "{} would import the packages of {}, and is not limited by its {PROJECT_FILE}: it is \
             reached through a link that leads out of that folder, or that folder is your home and \
             the script is in a folder of it. Run a script that is really in the project",
            clean(&script.display().to_string()),
            clean(&root.display().to_string()),
        )),
        // What cannot be used is told of when the script is run.
        _ => Ok(()),
    }
}

/// Whether `folder` is that of a package that `tern add` put there.
pub fn is_installed(folder: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else {
        return false;
    };
    let Some(packages) = folder.parent() else {
        return false;
    };
    let named = |path: &Path| {
        path.file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    };
    let (Some(FOLDER), Some(name), Some(root)) = (
        named(packages).as_deref(),
        named(&folder),
        packages.parent(),
    ) else {
        return false;
    };
    Lock::read(root).is_ok_and(|lock| lock.0.contains_key(&name))
}

/// What a commit holds of a package.
#[derive(Debug, Default)]
struct Files {
    /// Path, id of the object, bytes.
    taken: Vec<(String, String, u64)>,
    left_out: Vec<(String, &'static str)>,
}

/// Whether git, or a system that reads names its own way, takes `part` for the folder of git.
fn is_git(part: &str) -> bool {
    part.eq_ignore_ascii_case(".git") || part.eq_ignore_ascii_case("git~1")
}

/// Goes through the tree of a commit, and refuses it whole for anything that could be written
/// elsewhere than it says, or is not the same on every system.
fn sort_tree(entries: Vec<Entry>) -> Result<Files, String> {
    let mut files = Files::default();
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut total = 0u64;
    for entry in entries {
        let path = String::from_utf8(entry.path).map_err(|_| "a name in it is not valid text")?;
        let shown = clean(&path);
        if path.chars().any(unseen) {
            return Err(format!(
                "{shown}: the name has characters that are not seen"
            ));
        }
        // As it will be in the project, two folders down, so that a game can be built with it.
        te_pak::check_name(&format!("{FOLDER}/p/{path}"))
            .map_err(|why| format!("{shown}: {why}"))?;
        if path.split('/').any(is_git) {
            return Err(format!("{shown}: git keeps that name for itself"));
        }
        if let Some(other) = seen.insert(path.to_lowercase(), path.clone()) {
            return Err(format!(
                "{} and {shown} differ at most in capital letters, which Windows does not tell \
                 apart",
                clean(&other)
            ));
        }
        match entry.mode.as_str() {
            "040000" => continue,
            "100644" | "100755" => {}
            "120000" => return Err(format!("{shown} is a link: a package is plain files")),
            "160000" => {
                return Err(format!(
                    "{shown} is a submodule, which tern does not fetch: a package holds its own \
                     files"
                ));
            }
            _ => return Err(format!("{shown} is not a plain file")),
        }
        let last = path.rsplit('/').next().unwrap_or(&path);
        let why = if path.split('/').any(|part| part.starts_with('.')) {
            Some("hidden")
        } else if last.eq_ignore_ascii_case(PROJECT_FILE) || last.eq_ignore_ascii_case(LOCK_FILE) {
            // Nothing in a package says what may be done, or what is run.
            Some("a package brings no project file")
        } else if not_counted(last) {
            Some("left by a file manager")
        } else {
            None
        };
        if let Some(why) = why {
            files.left_out.push((path, why));
            continue;
        }
        if entry.size > MOST_FILE {
            return Err(format!("{shown} is larger than 16 MB"));
        }
        total = total.saturating_add(entry.size);
        if total > MOST_TOTAL {
            return Err("its files take more than 64 MB".to_string());
        }
        files.taken.push((path, entry.id, entry.size));
        if files.taken.len() > MOST_FILES {
            return Err(format!("it has more than {MOST_FILES} files"));
        }
    }
    Ok(files)
}

/// What a commit says it is.
struct Package {
    name: String,
    version: Option<String>,
    description: Option<String>,
    files: Files,
}

/// Reads the package of a commit, and checks all of it before anything is written.
fn read_package(git: &Git, commit: &str) -> Result<Package, String> {
    let files = sort_tree(git.tree(commit, MOST_ENTRIES)?)?;
    let find = |name: &str| files.taken.iter().find(|(path, ..)| path == name);
    let Some((_, id, len)) = find(PACKAGE_FILE) else {
        return Err(format!(
            "it is not a Tern package: there is no {PACKAGE_FILE} at its top"
        ));
    };
    if find("__init__.tern").is_none() {
        return Err("it is not a Tern package: there is no __init__.tern at its top".to_string());
    }
    if *len > PACKAGE_FILE_LIMIT {
        return Err(format!("{PACKAGE_FILE} is too large"));
    }
    let text = String::from_utf8(git.objects()?.read(id, *len)?)
        .map_err(|_| format!("{PACKAGE_FILE} is not valid UTF-8"))?;
    let table: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| format!("{PACKAGE_FILE}: {}", clean(&e.to_string())))?;
    let package = table.get("package").and_then(toml::Value::as_table);
    let text = |key: &str| {
        package
            .and_then(|package| package.get(key))
            .and_then(toml::Value::as_str)
    };
    let name = text("name")
        .ok_or_else(|| format!("{PACKAGE_FILE} has no `name` under [package]"))?
        .to_string();
    check_package_name(&name)?;
    Ok(Package {
        name,
        version: text("version").map(one_line),
        description: text("description").map(one_line),
        files,
    })
}

/// The `packages` folder of the project, made if need be. Never a link: a project from someone
/// else does not choose where on the disk `tern add` writes.
fn packages_folder(root: &Path) -> Result<PathBuf, String> {
    let folder = root.join(FOLDER);
    let cannot = |e: io::Error| format!("cannot use {}: {e}", folder.display());
    match std::fs::symlink_metadata(&folder) {
        Ok(about) if about.is_dir() => {}
        Ok(_) => {
            return Err(format!(
                "{} is not a folder of the project (it is a link or a file)",
                folder.display()
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            std::fs::create_dir(&folder).map_err(cannot)?;
        }
        Err(e) => return Err(cannot(e)),
    }
    // Git would change the line ends of a package in a project that it keeps, on Windows.
    if let Ok(mut new) = File::create_new(folder.join(".gitattributes")) {
        new.write_all(b"# Byte for byte: tern.lock holds a digest of each package.\n* -text\n")
            .map_err(cannot)?;
    }
    Ok(folder)
}

/// A package written next to where it goes, not yet in its place.
struct Staged {
    folder: PathBuf,
    sha256: String,
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Nothing when it was moved into its place.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Writes the files of a package in a new folder of `packages`.
fn stage(git: &Git, packages: &Path, package: &Package) -> Result<Staged, String> {
    let folder = packages.join(format!(".new-{}-{}", package.name, std::process::id()));
    let cannot = |e: io::Error| format!("cannot write {}: {e}", folder.display());
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir(&folder).map_err(cannot)?;
    let mut staged = Staged {
        folder: folder.clone(),
        sha256: String::new(),
    };
    let mut objects = git.objects()?;
    let mut hashes = BTreeMap::new();
    for (path, id, len) in &package.files.taken {
        if stop_asked() {
            return Err(STOPPED.to_string());
        }
        let bytes = objects.read(id, *len)?;
        let file = folder.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(cannot)?;
        }
        File::create_new(&file)
            .and_then(|mut new| new.write_all(&bytes))
            .map_err(cannot)?;
        hashes.insert(path.clone(), sha256(&bytes));
    }
    staged.sha256 = digest(&hashes);
    Ok(staged)
}

/// Puts a staged package in its place, over what was there, and then does `after`; if that fails,
/// what was there is put back.
fn put(
    packages: &Path,
    name: &str,
    staged: &Staged,
    after: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let place = packages.join(name);
    let old = packages.join(format!(".old-{name}-{}", std::process::id()));
    let cannot = |e: io::Error| format!("cannot write {}: {e}", place.display());
    let _ = std::fs::remove_dir_all(&old);
    let was = std::fs::symlink_metadata(&place).is_ok();
    if was {
        std::fs::rename(&place, &old).map_err(cannot)?;
    }
    let done = std::fs::rename(&staged.folder, &place)
        .map_err(cannot)
        .and_then(|()| after().inspect_err(|_| drop(std::fs::remove_dir_all(&place))));
    match &done {
        Ok(()) if was => {
            let _ = std::fs::remove_dir_all(&old);
        }
        Err(_) if was => {
            let _ = std::fs::rename(&old, &place);
        }
        _ => {}
    }
    done
}

/// The project that packages are added to: one with a `tern.toml`.
fn project(given: Option<&Path>) -> Result<Project, String> {
    let project = match given {
        Some(folder) => Project::in_folder(folder),
        // As for a script of the current folder.
        None => Project::of_script("main.tern"),
    }
    .map_err(|e| e.message)?;
    if !project.root.join(PROJECT_FILE).is_file() {
        return Err(format!(
            "there is no {PROJECT_FILE} {}: packages are added to a project (`tern new` makes one)",
            match given {
                Some(folder) => format!("in {}", folder.display()),
                None => "here or above".to_string(),
            }
        ));
    }
    for warning in &project.manifest.warnings {
        say(format_args!("warning: {warning}"));
    }
    Ok(project)
}

/// A module of the project that `import name` would find instead of the package.
fn taken_by_the_project(project: &Project, name: &str) -> Option<PathBuf> {
    let main = project.main_script();
    let folders = [Some(project.root.as_path()), main.parent()];
    folders.into_iter().flatten().find_map(|folder| {
        std::fs::read_dir(folder)
            .ok()?
            .flatten()
            .find(|entry| {
                let found = entry.file_name().to_string_lossy().to_lowercase();
                found == format!("{name}.tern")
                    || (found == name && entry.path().join("__init__.tern").is_file())
            })
            .map(|entry| entry.path())
    })
}

/// What is in `packages` under this name, in any capital letters, as a folder or a file.
fn there_already(packages: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(packages)
        .ok()?
        .flatten()
        .find(|entry| {
            let found = entry.file_name().to_string_lossy().to_lowercase();
            found == name || found == format!("{name}.tern")
        })
        .map(|entry| entry.path())
}

/// Says what was added, and what its code may do.
fn report(project: &Project, package: &Package, locked: &Locked) {
    let name = &package.name;
    let version = package.version.as_deref().unwrap_or("(no version)");
    out(format_args!("{name} {version}"));
    if let Some(description) = &package.description {
        out(format_args!("  {description}"));
    }
    out(format_args!("  from    {}", locked.url));
    out(format_args!("  commit  {}", locked.commit));
    let files = &package.files.taken;
    for (path, _, len) in files.iter().take(LISTED) {
        out(format_args!("  {:>9}  {path}", size(*len)));
    }
    if files.len() > LISTED {
        out(format_args!("  ... and {} more", files.len() - LISTED));
    }
    for (path, why) in package.files.left_out.iter().take(LISTED) {
        out(format_args!("  left out: {path}  ({why})"));
    }
    let total = files.iter().map(|(_, _, len)| len).sum();
    let count = files.len();
    out(format_args!("  {count} files, {}", size(total)));

    let permissions = &project.manifest.permissions;
    // Each entry whole, on a line of its own: none is to be missed. A line end in one must not
    // pass for a line of the report.
    let listed: Vec<String> = permissions
        .files
        .iter()
        .map(|entry| clean(entry).replace('\n', "?"))
        .collect();
    let listed = if listed.is_empty() {
        "none listed; it can ask you, as your code can".to_string()
    } else {
        listed.join("\n           ")
    };
    out("\nNothing of it has run. When your program imports it, its code runs as your own does,");
    out("with all that this project may do, and what you have answered \"always\" to:");
    out(format_args!("  files    {listed}"));
    let network = match (permissions.network, permissions.local_network) {
        (false, _) => "no",
        (true, false) => "yes, addresses of the internet",
        (true, true) => "yes, of the internet, of this computer and of the local network",
    };
    out(format_args!("  network  {network}"));
    let declared = [
        ("browser", permissions.browser),
        ("process", permissions.process),
        ("native_plugins", permissions.native_plugins),
    ];
    let declared: Vec<&str> = declared
        .iter()
        .filter_map(|&(name, on)| on.then_some(name))
        .collect();
    if !declared.is_empty() {
        out(format_args!(
            "  and what {PROJECT_FILE} turns on: {}",
            declared.join(", ")
        ));
    }
    out("A package cannot add to that. Read its code before you run the program.");
    out("`tern repl` limits nothing: what is imported there may do whatever you can.");
}

/// `tern add URL`.
fn add(project: &Project, url: &str, reference: Option<&str>) -> Result<(), String> {
    check_url(url).map_err(|why| format!("{}: {why}", one_line(url)))?;
    let want = match reference {
        None => Want::Head,
        Some(id) if is_commit(id) => Want::Commit(id),
        Some(name) => {
            check_ref(name).map_err(|why| format!("--ref {}: {why}", one_line(name)))?;
            Want::Named(name)
        }
    };
    let root = &project.root;
    let mut lock = Lock::read(root)?;
    let git = Git::new()?;
    out(format_args!("Fetching {url}"));
    let commit = git.fetch(url, &want)?;
    let package = read_package(&git, &commit)?;
    let name = package.name.as_str();

    if let Some(other) = taken_by_the_project(project, name) {
        return Err(format!(
            "the project has {} already, and `import {name}` would find that and not the package",
            other.strip_prefix(root).unwrap_or(&other).display()
        ));
    }
    let packages = packages_folder(root)?;
    let was = lock.0.get(name).cloned();
    match &was {
        Some(locked) if locked.url != url => {
            return Err(format!(
                "there is a package called {name} already, from {}: `tern remove {name}` first",
                locked.url
            ));
        }
        Some(locked) => {
            if let State::Changed(why) = state(root, locked) {
                return Err(changed(name, &why));
            }
        }
        None => {
            if let Some(other) = there_already(&packages, name) {
                return Err(format!(
                    "{} is there already, and `tern add` did not put it there: move it away first",
                    other.strip_prefix(root).unwrap_or(&other).display()
                ));
            }
        }
    }
    let staged = stage(&git, &packages, &package)?;
    let locked = Locked {
        name: name.to_string(),
        url: url.to_string(),
        reference: reference.filter(|r| !is_commit(r)).map(str::to_string),
        commit,
        sha256: staged.sha256.clone(),
    };
    lock.0.insert(name.to_string(), locked.clone());
    put(&packages, name, &staged, || lock.write(root))?;
    report(project, &package, &locked);
    match was {
        Some(was) if was.commit != locked.commit => {
            out(format_args!("Updated {name}, which was at {}.", was.commit));
        }
        Some(_) => out(format_args!("{name} was at that commit already.")),
        None => out(format_args!("Added. Use it with: import {name}")),
    }
    Ok(())
}

/// Fetches again the commit that a lock names, into its place.
fn fetch_locked(root: &Path, locked: &Locked) -> Result<(), String> {
    let git = Git::new()?;
    out(format_args!("Fetching {} from {}", locked.name, locked.url));
    let commit = git.fetch(&locked.url, &Want::Commit(&locked.commit))?;
    let package = read_package(&git, &commit)?;
    if commit != locked.commit || package.name != locked.name {
        return Err(format!(
            "that commit is of the package {}, not of {}",
            package.name, locked.name
        ));
    }
    let packages = packages_folder(root)?;
    let staged = stage(&git, &packages, &package)?;
    if staged.sha256 != locked.sha256 {
        return Err(format!(
            "the files of that commit are not those that {LOCK_FILE} has the digest of: it was \
             changed, and nothing was written"
        ));
    }
    put(&packages, &locked.name, &staged, || Ok(()))
}

/// `tern add` with no address: every package of the lock is there as it says.
fn restore(project: &Project) -> Result<(), String> {
    let root = &project.root;
    let lock = Lock::read(root)?;
    if lock.0.is_empty() {
        out(format_args!("{LOCK_FILE} lists no packages."));
        return Ok(());
    }
    let mut failed = false;
    for locked in lock.0.values() {
        let done = match state(root, locked) {
            State::Same => {
                out(format_args!("{}: as {LOCK_FILE} says", locked.name));
                Ok(())
            }
            State::Missing => fetch_locked(root, locked).map(|()| {
                out(format_args!(
                    "{}: fetched, at commit {}",
                    locked.name, locked.commit
                ));
            }),
            State::Changed(why) => Err(changed(&locked.name, &why)),
        };
        if let Err(message) = done {
            say(format_args!("error: {}: {message}", locked.name));
            failed = true;
        }
    }
    if failed {
        Err("not every package is there".to_string())
    } else {
        Ok(())
    }
}

/// `tern remove NAME`.
fn remove(project: &Project, name: &str) -> Result<(), String> {
    check_package_name(name)?;
    let root = &project.root;
    let mut lock = Lock::read(root)?;
    let Some(locked) = lock.0.remove(name) else {
        return Err(format!(
            "{LOCK_FILE} has no package called {name}; `tern remove` deletes only what `tern add` \
             put there"
        ));
    };
    let folder = root.join(FOLDER).join(name);
    let real = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|about| about.is_dir());
    // A link in the way is left alone, and so is all it leads to.
    let ours = real(&root.join(FOLDER)) && real(&folder);
    // What was changed may be the user's work, which deleting would lose.
    if ours && let State::Changed(why) = state(root, &locked) {
        return Err(format!(
            "{FOLDER}/{name} is not what {LOCK_FILE} says: {why}. Nothing was removed: delete the \
             folder yourself and run `tern remove {name}` again, or take its entry out of \
             {LOCK_FILE} to keep it as code of your own"
        ));
    }
    if ours {
        std::fs::remove_dir_all(&folder)
            .map_err(|e| format!("cannot remove {}: {e}", folder.display()))?;
    } else if std::fs::symlink_metadata(&folder).is_ok() {
        say(format_args!(
            "warning: {} is not a folder of the project, and is left as it is",
            folder.display()
        ));
    }
    lock.write(root)?;
    out(format_args!("Removed {name}."));
    Ok(())
}

fn exit(done: Result<(), String>) -> ExitCode {
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            say(format_args!("error: {message}"));
            // As `tern run` ends after Ctrl+C.
            if message == STOPPED {
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

pub fn run_add(args: &AddArgs) -> ExitCode {
    script::catch_ctrl_c();
    ending::catch();
    let code = exit(
        project(args.project.as_deref()).and_then(|project| match &args.url {
            Some(url) => add(&project, url, args.reference.as_deref()),
            None => restore(&project),
        }),
    );
    // All that was made for the command is gone by now.
    ending::as_asked();
    code
}

pub fn run_remove(args: &RemoveArgs) -> ExitCode {
    exit(project(args.project.as_deref()).and_then(|project| remove(&project, &args.name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line end in a name would make one file stand for two in what the digest is made of.
    #[cfg(unix)]
    #[test]
    fn one_file_does_not_stand_for_two() {
        let folder = std::env::temp_dir().join(format!("tern-digest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).expect("a folder");
        std::fs::write(folder.join("a"), "one").expect("written");
        std::fs::write(folder.join("b"), "two").expect("written");
        let two = folder_digest(&folder).expect("a digest");
        std::fs::remove_file(folder.join("a")).expect("removed");
        std::fs::remove_file(folder.join("b")).expect("removed");
        // The line of `a`, whose end and the start of that of `b` are in the name of one file.
        let name = format!("a\n{}  b", sha256(b"two"));
        std::fs::write(folder.join(name), "one").expect("written");
        assert_ne!(folder_digest(&folder), Ok(two));
        std::fs::remove_dir_all(folder).expect("removed");
    }

    #[test]
    fn addresses_that_a_package_is_fetched_from() {
        for url in [
            "https://github.com/someone/particles.git",
            "https://example.com:8443/a/b",
            "ssh://git@example.com/a/b.git",
            "ssh://example.com:22/~me/b",
            "git@github.com:someone/particles.git",
            "me@host.example:path/to/repo",
        ] {
            assert_eq!(check_url(url), Ok(()), "{url}");
        }
        for url in [
            "",
            "-u",
            "--upload-pack=touch /tmp/x",
            "file:///tmp/repo",
            "FILE:///tmp/repo",
            "/tmp/repo",
            "./repo",
            "../repo",
            "repo",
            "C:/repo",
            "C:\\repo",
            "\\\\host\\share\\repo",
            "//host/share/repo",
            "host:repo",
            "ext::sh -c touch%20x",
            "ext::sh",
            "fd::3",
            "transport::https://example.com/a",
            "https://example.com/a::b",
            "http://example.com/a",
            "git://example.com/a",
            "ftp://example.com/a",
            "https://user:secret@example.com/a",
            "https://user@example.com/a",
            "https://example.com",
            "https://example.com/",
            "https://-host/a",
            "https://host:port/a",
            "ssh://-oProxyCommand=calc/a",
            "ssh://-user@host/a",
            "ssh://user@-host/a",
            "ssh://%2doProxyCommand=calc/a",
            "ssh://host/-a",
            "-oProxyCommand@host:a",
            "user@-oProxyCommand:a",
            "user@host:-a",
            "user@host:",
            "a/b@host:c",
            "https://example.com/a b",
            "https://example.com/a\n",
            "https://example.com/a?x=1",
            "https://exa\u{2024}mple.com/a",
        ] {
            assert!(check_url(url).is_err(), "{url:?}");
        }
    }

    #[test]
    fn names_of_tags_and_branches() {
        for name in ["main", "v1.0", "release/2", "a+b"] {
            assert_eq!(check_ref(name), Ok(()), "{name}");
        }
        for name in [
            "",
            "-x",
            "--upload-pack=x",
            "a..b",
            "a:b",
            "+a:b",
            "a b",
            "a^",
            "a@{1}",
            "a.lock",
            "/a",
            "a/",
            "refs/*",
        ] {
            assert!(check_ref(name).is_err(), "{name}");
        }
    }

    #[test]
    fn names_of_packages() {
        for name in ["particles", "ai_2", "con_"] {
            assert_eq!(check_package_name(name), Ok(()), "{name}");
        }
        for name in [
            "",
            "Particles",
            "2d",
            "_x",
            "a-b",
            "a.b",
            "a/b",
            "..",
            "con",
            "com1",
            "nul",
            "te",
            "tern",
            "packages",
            "json",
            "sys",
            "math",
            "os",
            "import",
            "class",
            "__init__",
            "né",
        ] {
            assert!(check_package_name(name).is_err(), "{name}");
        }
        assert!(check_package_name(&"a".repeat(65)).is_err());
    }

    fn entry(mode: &str, path: &str) -> Entry {
        Entry {
            mode: mode.to_string(),
            id: "a".repeat(40),
            size: 1,
            path: path.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_tree_is_taken_whole_or_refused() {
        let files = sort_tree(vec![
            entry("100644", "__init__.tern"),
            entry("040000", "art"),
            entry("100755", "art/a.png"),
            entry("100644", ".gitignore"),
            entry("040000", ".github"),
            entry("100644", ".github/x.yml"),
            entry("040000", "demo"),
            entry("100644", "demo/Tern.toml"),
            entry("100644", "demo/tern.lock"),
            entry("100644", "Thumbs.db"),
        ])
        .unwrap();
        let taken: Vec<&str> = files.taken.iter().map(|(path, ..)| path.as_str()).collect();
        assert_eq!(taken, ["__init__.tern", "art/a.png"]);
        assert_eq!(files.left_out.len(), 5, "{:?}", files.left_out);

        for bad in [
            vec![entry("100644", "../x")],
            vec![entry("100644", "a/../../x")],
            vec![entry("100644", "a/./x")],
            vec![entry("100644", "/x")],
            vec![entry("040000", ".."), entry("100644", "../x")],
            vec![entry("040000", ".git")],
            vec![entry("100644", "a/.GIT/config")],
            vec![entry("100644", "git~1/config")],
            vec![entry("100644", ".git./config")],
            vec![entry("100644", ".git::$INDEX_ALLOCATION/config")],
            vec![entry("100644", ".g\u{200c}it/config")],
            vec![entry("100644", "a\\..\\x")],
            vec![entry("100644", "C:x")],
            vec![entry("100644", "CON.tern")],
            vec![entry("100644", "art/nul")],
            vec![entry("100644", "a.")],
            vec![entry("100644", "a ")],
            vec![entry("100644", "a\u{202e}b")],
            vec![entry("100644", "a\nb")],
            vec![entry("100644", "a.tern"), entry("100644", "A.tern")],
            vec![entry("040000", "Lib"), entry("040000", "lib")],
            vec![entry("100644", "x"), entry("100644", "x")],
            vec![entry("120000", "a")],
            vec![entry("120000", ".hidden")],
            vec![entry("160000", "sub")],
            vec![entry("100600", "a")],
        ] {
            let shown = format!("{bad:?}");
            assert!(sort_tree(bad).is_err(), "{shown}");
        }
    }

    #[test]
    fn a_tree_has_bounds() {
        let large = |size| Entry {
            size,
            ..entry("100644", "a")
        };
        assert!(sort_tree(vec![large(MOST_FILE)]).is_ok());
        assert!(sort_tree(vec![large(MOST_FILE + 1)]).is_err());
        let many = |count: usize, size| {
            (0..count)
                .map(|n| Entry {
                    size,
                    ..entry("100644", &format!("f{n}"))
                })
                .collect::<Vec<_>>()
        };
        assert!(sort_tree(many(MOST_FILES, 1)).is_ok());
        assert!(sort_tree(many(MOST_FILES + 1, 1)).is_err());
        assert!(sort_tree(many(5, MOST_FILE)).is_err());
    }

    #[test]
    fn a_lock_is_read_as_it_is_written() {
        let mut lock = Lock::default();
        lock.0.insert(
            "particles".into(),
            Locked {
                name: "particles".into(),
                url: "https://example.com/p.git".into(),
                reference: Some("v1".into()),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                sha256: sha256(b""),
            },
        );
        assert_eq!(Lock::parse(&lock.text()).unwrap(), lock);
        let good = lock.text();
        for (from, to) in [
            ("version = 1", "version = 2"),
            ("name = \"particles\"", "name = \"../x\""),
            ("name = \"particles\"", "name = \"json\""),
            ("https://example.com/p.git", "ext::sh"),
            ("https://example.com/p.git", "--upload-pack=x"),
            ("https://example.com/p.git", "file:///x"),
            ("ref = \"v1\"", "ref = \"-x\""),
            ("commit = \"0", "commit = \"-"),
            ("sha256 = ", "other = "),
        ] {
            let bad = good.replace(from, to);
            assert_ne!(bad, good, "{from}");
            assert!(Lock::parse(&bad).is_err(), "{to}");
        }
        assert!(Lock::parse(&format!("{good}\n{}", &good[good.find("[[").unwrap()..])).is_err());
    }

    #[test]
    fn a_digest_is_of_names_and_contents() {
        let files = |list: &[(&str, &str)]| {
            digest(
                &list
                    .iter()
                    .map(|(path, text)| (path.to_string(), sha256(text.as_bytes())))
                    .collect(),
            )
        };
        let one = files(&[("a", "1"), ("b", "2")]);
        assert_eq!(one, files(&[("b", "2"), ("a", "1")]));
        for other in [
            &[("a", "1")][..],
            &[("a", "2"), ("b", "1")],
            &[("a", "1"), ("c", "2")],
            &[("a", "1"), ("b", "2 ")],
        ] {
            assert_ne!(one, files(other), "{other:?}");
        }
    }

    #[test]
    fn what_is_shown_holds_nothing_that_moves_the_terminal() {
        assert_eq!(clean("a\u{1b}[2Jb\u{202e}c\r\nd\u{9b}"), "a?[2Jb?c?\nd?");
        assert_eq!(one_line("one\ntwo"), "one");
    }
}
