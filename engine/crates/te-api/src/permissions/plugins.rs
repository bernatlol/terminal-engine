//! Whether a native plugin may be loaded (`docs/decisions/027-native-plugins.md`).
//!
//! A plugin is native code: once loaded, nothing here holds it back. So all that can be decided is
//! whether it is loaded, and that takes both a `tern.toml` with `native_plugins = true` and a yes
//! of the user to that file as it is, by its SHA-256. A `tern.toml` comes with the project, from
//! whoever wrote it, and is not enough. The file is one of the `plugins` folder of the project,
//! named by the script without a path, and no link.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use ring::rand::SecureRandom;

use super::{Answer, clean, damaged_store, read_store, resolve, shown, write_store};
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::project::MANIFEST;

/// The folder of the project that plugins are loaded from.
pub(super) const FOLDER: &str = "plugins";

/// The key of the remembered plugins of a project in the file of answers.
const REMEMBERED: &str = "plugins";

/// Largest plugin file that is loaded, in bytes.
const LARGEST: u64 = 128 << 20;

/// Most letters of the name of a plugin.
const MAX_NAME: usize = 64;

/// What the user is asked before a plugin is loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginQuestion {
    /// The project folder.
    pub project: PathBuf,
    /// The file that would be loaded.
    pub file: PathBuf,
    /// The SHA-256 of the file, in hexadecimal.
    pub sha256: String,
    /// Whether another file of this name was allowed for good before.
    pub changed: bool,
}

impl PluginQuestion {
    /// The question as text, without the answers to choose from.
    pub fn text(&self) -> String {
        let changed = if self.changed {
            "\nThe file is not the one you allowed before: it has changed."
        } else {
            ""
        };
        format!(
            "The program in {} wants to load a native plugin:\n  {}\n  SHA-256 {}{changed}\nA \
             plugin is a program of its own: once loaded it can do anything that you can, whatever \
             tern.toml says.\nThe SHA-256 is of this file only, not of the libraries that it needs or \
             loads.\nSay yes only if you trust where all of this came from, whatever the program told you \
             before.",
            clean(&self.project),
            clean(&self.file),
            self.sha256
        )
    }
}

/// The digits that a yes about a plugin is typed with. They are drawn for each question, so that
/// a program cannot have had the user type them, or keys that will serve, before they are seen.
pub(super) struct Code(u32);

impl Code {
    /// `None` if the system has no chance to give: then nothing is asked.
    pub(super) fn draw() -> Option<Code> {
        let mut bytes = [0; 4];
        ring::rand::SystemRandom::new().fill(&mut bytes).ok()?;
        Some(Code(1000 + u32::from_le_bytes(bytes) % 9000))
    }

    /// What follows the question.
    pub(super) fn prompt(&self) -> String {
        format!(
            "Type {0} to allow it once, a{0} to allow it always, or n to refuse: ",
            self.0
        )
    }

    /// What a typed line answers, if anything.
    pub(super) fn answer(&self, line: &str) -> Option<Answer> {
        let line = line.trim().to_ascii_lowercase();
        let digits = self.0.to_string();
        match line.strip_prefix('a') {
            _ if line == digits => Some(Answer::Once),
            Some(rest) if rest == digits => Some(Answer::Always),
            _ => matches!(line.as_str(), "n" | "no").then_some(Answer::No),
        }
    }
}

/// What has been answered about plugins in this run. A plugin is told by its name in the project
/// and its SHA-256.
#[derive(Debug, Default)]
pub(super) struct Answers {
    /// `--allow plugin=`.
    given: Vec<String>,
    allowed: Vec<(String, String)>,
    refused: Vec<(String, String)>,
    /// What was handed over to be loaded.
    handed: Vec<(String, String)>,
}

impl Answers {
    pub(super) fn new(given: &[String]) -> Self {
        Answers {
            given: given.to_vec(),
            ..Answers::default()
        }
    }
}

/// A plugin file that the user allows. Keep it while the file is loaded: on Windows it keeps the
/// file from being changed or replaced meanwhile.
#[derive(Debug)]
pub struct PluginFile {
    /// The whole path, with no link in it.
    pub path: PathBuf,
    /// The SHA-256 of what is in it, in hexadecimal.
    pub sha256: String,
    _held: File,
}

impl PluginFile {
    /// The path as the loader of the system takes it.
    pub fn load_path(&self) -> PathBuf {
        PathBuf::from(shown(&self.path))
    }
}

fn check_name(function: &str, name: &str) -> ApiResult<()> {
    let fine = name.len() <= MAX_NAME
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && te_pak::check_name(name).is_ok();
    if fine {
        Ok(())
    } else {
        Err(ApiError::value(format!(
            "{function}: a plugin is named with up to 64 small letters, digits and _, starting \
             with a letter, and without a path or an ending"
        )))
    }
}

/// Opens the file to be read, and on Windows keeps others from writing or replacing it for as long
/// as it is open.
fn open_held(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ, and neither writing nor deleting.
        options.share_mode(1);
    }
    options.open(path)
}

fn digest_of(file: &File) -> io::Result<String> {
    let mut source = file.take(LARGEST + 1);
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 1 << 16];
    let mut length = 0;
    loop {
        match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                length += count as u64;
                digest.update(&buffer[..count]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    if length > LARGEST {
        return Err(io::Error::other("it is larger than 128 MB"));
    }
    let digest = digest.finish();
    Ok(digest.as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// Reads the file at `path`, which is `relative` in the project, and holds it.
fn read_and_hold(
    function: &str,
    relative: &str,
    path: &Path,
    networks: &[String],
) -> ApiResult<PluginFile> {
    let missing = || {
        ApiError::file_not_found(format!(
            "{function}: there is no {relative} in the project ({})",
            shown(path)
        ))
    };
    let cannot = |e: io::Error| ApiError::os(format!("{function}: cannot use {relative}: {e}"));
    let resolved = resolve(path, networks).map_err(cannot)?;
    if std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        return Err(missing());
    }
    // No link, neither the file nor `plugins`: what is loaded is in the project, where it is
    // seen to be, and no program writes there.
    if resolved != path {
        return Err(ApiError::permission(format!(
            "{function}: {relative} is a link, is reached through one, or has other capital \
             letters: a plugin is a file of the plugins folder itself"
        )));
    }
    if !std::fs::metadata(path).is_ok_and(|about| about.is_file()) {
        return Err(missing());
    }
    let held = open_held(path).map_err(cannot)?;
    let sha256 = digest_of(&held).map_err(cannot)?;
    Ok(PluginFile {
        path: path.to_path_buf(),
        sha256,
        _held: held,
    })
}

/// The SHA-256 remembered for the plugin called `name` of a project.
fn remembered(store: &Path, key: &str, name: &str) -> Option<String> {
    let file = read_store(store)
        .inspect_err(|e| tracing::warn!("{}: {e}", store.display()))
        .ok()?;
    let digest = file.get(key)?.get(REMEMBERED)?.get(name)?.as_str()?;
    Some(digest.to_string())
}

fn remember(store: &Path, key: &str, name: &str, digest: &str) -> io::Result<()> {
    let mut file = read_store(store)?;
    file.entry(key)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(damaged_store)?
        .entry(REMEMBERED)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(damaged_store)?
        .insert(name.to_string(), toml::Value::String(digest.to_string()));
    write_store(store, &file)
}

/// Finds the plugin that a script names, `plugins/NAME.so` (`.dll`, `.dylib`) of the project, and
/// makes sure it may be loaded, asking the user if need be. `function` names the call in errors.
pub fn plugin(shared: &Shared, function: &str, name: &str) -> ApiResult<PluginFile> {
    check_name(function, name)?;
    let (root, networks, packed, declared) = shared.with(|e| {
        let state = &e.permissions;
        (
            state.root.clone(),
            state.networks.clone(),
            state.packed.is_some(),
            state.native_plugins,
        )
    });
    if packed {
        return Err(ApiError::permission(format!(
            "{function}: a built game cannot load native plugins"
        )));
    }
    if !declared {
        return Err(ApiError::permission(format!(
            "{function}: native plugins are off: a project turns them on with native_plugins = \
             true under [permissions] in its {MANIFEST}, and then its user is asked about each file"
        )));
    }
    let relative = format!("{FOLDER}/{name}{}", std::env::consts::DLL_SUFFIX);
    let path = root
        .join(FOLDER)
        .join(format!("{name}{}", std::env::consts::DLL_SUFFIX));
    let read = || read_and_hold(function, &relative, &path, &networks);
    let file = read()?;
    let sha256 = file.sha256.clone();

    let entry = (relative.clone(), sha256.clone());
    let refused = || {
        ApiError::permission(format!(
            "{function}: the user did not allow {relative} to load"
        ))
    };
    // What was handed over once is what the program has loaded, or tried to: the system would
    // give that library again, whatever the file holds now. So there is nothing to ask about.
    let changed_since = shared.with(|e| {
        let handed = &e.permissions.plugins.handed;
        handed
            .iter()
            .any(|(at, digest)| *at == relative && *digest != sha256)
    });
    if changed_since {
        return Err(ApiError::permission(format!(
            "{function}: {relative} has changed since the program loaded it: start the program \
             again"
        )));
    }
    // The file that is about to be loaded, read again: it may have been replaced while the
    // question about it was on the screen.
    let still = || {
        let now = read()?;
        if now.sha256 != sha256 {
            return Err(ApiError::permission(format!(
                "{function}: {relative} changed while it was being allowed: nothing was loaded"
            )));
        }
        Ok(now)
    };
    let hand_over = |file: PluginFile| {
        // For a crash of the plugin while a window is open.
        te_term::restore_on_crash();
        shared.with(|e| e.permissions.plugins.handed.push(entry.clone()));
        Ok(file)
    };
    let (answered, store, key, window_open, headless) = shared.with(|e| {
        let state = &e.permissions;
        let answers = &state.plugins;
        let answered = if answers.refused.contains(&entry) {
            Some(false)
        } else if answers.given.contains(&sha256) || answers.allowed.contains(&entry) {
            Some(true)
        } else {
            None
        };
        (
            answered,
            state.store.clone(),
            state.key().map(str::to_string),
            e.session.window_open(),
            e.options.headless || e.session.headless,
        )
    });
    match answered {
        Some(true) => return hand_over(still()?),
        Some(false) => return Err(refused()),
        None => {}
    }
    let before = match (&store, &key) {
        (Some(store), Some(key)) => remembered(store, key, &relative),
        _ => None,
    };
    if before.as_ref() == Some(&sha256) {
        return hand_over(still()?);
    }

    let unanswered = |why: &str| {
        ApiError::permission(format!(
            "{function}: {relative} is not allowed to load: you have not said yes to this file{why} \
             (or pass --allow plugin={sha256} to tern run)"
        ))
    };
    if headless {
        return Err(unanswered(": run the program in a terminal to be asked"));
    }
    if window_open {
        return Err(unanswered(
            ", and the engine cannot ask while the window is open: load it before, at the top of \
             the script",
        ));
    }
    let question = PluginQuestion {
        project: PathBuf::from(shown(&root)),
        file: file.load_path(),
        sha256: sha256.clone(),
        changed: before.is_some(),
    };
    let mut interrupted = false;
    let answer = {
        // The time the user takes to answer is not the program's.
        let _not_counted = crate::watchdog::watchdog(shared).pause();
        // Out of the engine while it waits for the user.
        let mut asker = shared.with(|e| e.permissions.asker.take());
        let answer = asker.as_mut().and_then(|asker| asker.ask_plugin(&question));
        interrupted |= asker.as_mut().is_some_and(|asker| asker.interrupted());
        shared.with(|e| e.permissions.asker = asker);
        answer
    };
    if interrupted {
        // The question is left on a line of its own.
        let _ = writeln!(io::stderr());
        shared.with(|e| e.permissions.plugins.refused.push(entry));
        return Err(ApiError::stopped_at_question());
    }
    let file = match answer {
        Some(Answer::Once) => still()?,
        Some(Answer::Always) => {
            let file = still()?;
            if let (Some(store), Some(key)) = (&store, &key)
                && let Err(e) = remember(store, key, &relative, &sha256)
            {
                tracing::warn!("the permission could not be remembered: {e}");
            }
            file
        }
        Some(Answer::No) => {
            shared.with(|e| e.permissions.plugins.refused.push(entry.clone()));
            return Err(refused());
        }
        None => return Err(unanswered(": there is no terminal to ask in")),
    };
    shared.with(|e| e.permissions.plugins.allowed.push(entry.clone()));
    hand_over(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_digits_drawn_for_the_question_say_yes() {
        let code = Code(4821);
        assert!(code.prompt().contains("Type 4821") && code.prompt().contains("a4821"));
        assert_eq!(code.answer("4821\n"), Some(Answer::Once));
        assert_eq!(code.answer(" a4821 \r\n"), Some(Answer::Always));
        assert_eq!(code.answer("A4821"), Some(Answer::Always));
        assert_eq!(code.answer("n"), Some(Answer::No));
        for line in [
            "", "a", "o", "y", "yes", "once", "always", "4822", "a 4821", "aa4821", "48210",
        ] {
            assert_eq!(code.answer(line), None, "{line:?}");
        }
        for _ in 0..100 {
            let drawn = Code::draw().expect("chance").0;
            assert!((1000..10000).contains(&drawn), "{drawn}");
        }
    }
}
