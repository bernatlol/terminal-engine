//! `tern fmt`: rewrites Tern files in the standard layout, or says which ones would change.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tern_lang::FormatError;

use crate::packages;

/// Arguments of `tern fmt`.
#[derive(clap::Args)]
pub struct FmtArgs {
    /// Files, or folders whose `.tern` files are all formatted, but those in hidden folders, in
    /// `target`, `node_modules`, `logs` and `out`, and in packages that `tern add` installed
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Change nothing: list the files that would change and exit with 1 if there is one
    #[arg(long)]
    check: bool,
}

/// Exit codes: nothing to report, a file that needs attention, one that cannot be read or written.
const FINE: u8 = 0;
const FOUND: u8 = 1;
const FAILED: u8 = 2;

/// Folders that a search does not enter, besides the hidden ones: what builds and runs leave.
const SKIPPED: &[&str] = &["target", "node_modules", "logs", "out"];

pub fn run_fmt(args: &FmtArgs) -> ExitCode {
    let mut files = Vec::new();
    let mut code = FINE;
    for path in &args.paths {
        match fs::metadata(path) {
            Ok(about) if about.is_dir() => code = code.max(search(path, &mut files)),
            Ok(_) => files.push(path.clone()),
            Err(e) => {
                complain(format_args!("error: cannot read {}: {e}", path.display()));
                code = FAILED;
            }
        }
    }
    for file in &files {
        code = code.max(format_file(file, args.check));
    }
    ExitCode::from(code)
}

/// The `.tern` files under a folder, for `tern fmt` and `tern check`. Links to folders are not
/// followed. A folder of `SKIPPED` that has scripts is named, so that they are not taken as seen.
pub(crate) fn search(folder: &Path, files: &mut Vec<PathBuf>) -> u8 {
    let entries = fs::read_dir(folder).and_then(|entries| entries.collect::<io::Result<Vec<_>>>());
    let mut entries = match entries {
        Ok(entries) => entries,
        Err(e) => {
            complain(format_args!("error: cannot read {}: {e}", folder.display()));
            return FAILED;
        }
    };
    entries.sort_by_key(fs::DirEntry::file_name);
    let mut code = FINE;
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if SKIPPED.contains(&&*name) {
                if holds_scripts(&path) {
                    complain(format_args!(
                        "note: {} was not searched: name it to include what is in it",
                        path.display()
                    ));
                }
            } else if packages::is_installed(&path) {
                // Changed, they would no longer be what tern.lock says.
                complain(format_args!(
                    "note: {} was not searched: `tern add` installed it",
                    path.display()
                ));
            } else if !name.starts_with('.') {
                code = code.max(search(&path, files));
            }
        } else if is_script(&path) && path.is_file() {
            files.push(path);
        }
    }
    code
}

/// Windows does not tell `A.TERN` from `a.tern`.
fn is_script(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tern"))
}

/// Whether there is a script somewhere in a folder, looking at no more than a few thousand names.
fn holds_scripts(folder: &Path) -> bool {
    let mut folders = vec![folder.to_path_buf()];
    let mut left = 4000;
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if left == 0 {
                return false;
            }
            left -= 1;
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            } else if is_script(&path) {
                return true;
            }
        }
    }
    false
}

fn complain(message: std::fmt::Arguments) {
    let _ = writeln!(io::stderr(), "{message}");
}

fn format_file(path: &Path, check: bool) -> u8 {
    let name = path.display();
    let source = match fs::read(path).map(String::from_utf8) {
        Ok(Ok(source)) => source,
        Ok(Err(e)) => {
            let at = e.utf8_error().valid_up_to();
            complain(format_args!("error: {name} is not valid UTF-8 (byte {at})"));
            return FOUND;
        }
        Err(e) => {
            complain(format_args!("error: cannot read {name}: {e}"));
            return FAILED;
        }
    };
    let formatted = match tern_lang::format_source(&source, &name.to_string()) {
        Ok(formatted) => formatted,
        Err(FormatError::Syntax(error)) => {
            // The lines are counted with every kind of line break, as the formatter reads them.
            let text = source.replace("\r\n", "\n").replace('\r', "\n");
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let _ = write!(io::stderr(), "{}", error.render(text));
            return FOUND;
        }
        Err(e) => {
            complain(format_args!("error: {name}: {e}"));
            return FOUND;
        }
    };
    if formatted == source {
        return FINE;
    }
    if check {
        let _ = writeln!(io::stdout(), "would reformat {name}");
        return FOUND;
    }
    match replace(path, source.as_bytes(), formatted.as_bytes()) {
        Ok(()) => {
            let _ = writeln!(io::stdout(), "formatted {name}");
            FINE
        }
        Err(e) => {
            complain(format_args!("error: cannot write {name}: {e}"));
            FAILED
        }
    }
}

/// Puts `new` in place of a file that holds `old`, all of it or nothing: it is written next to it
/// and then renamed over it. A link is followed, so that it stays a link.
fn replace(path: &Path, old: &[u8], new: &[u8]) -> io::Result<()> {
    let target = fs::canonicalize(path)?;
    let about = fs::metadata(&target)?;
    // A rename would get past this.
    if about.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let temporary = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let done = file
        .write_all(new)
        .and_then(|()| file.set_permissions(about.permissions()))
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            // An editor may have saved it meanwhile.
            if fs::read(&target)? != old {
                return Err(io::Error::other("it changed while it was being formatted"));
            }
            fs::rename(&temporary, &target)
        });
    if done.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    done
}
