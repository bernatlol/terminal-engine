//! `tern build`: packs a project into a `.ternpak` and into a standalone program, which is this
//! runtime with the pak at its end (`docs/decisions/025-standalone-builds.md`).

use std::collections::BTreeMap;
use std::fmt::Display;
use std::fs::File;
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use te_api::project::{Project, build_info};
use te_pak::exe::{self, Payload};
use te_pak::{BUILD_INFO, MAX_FILE, MAX_FILES, MAX_TOTAL, Pak, Writer, check_name};

/// Arguments of `tern build`.
#[derive(clap::Args)]
pub struct BuildArgs {
    /// The project folder
    #[arg(value_name = "PROJECT", default_value = ".")]
    project: PathBuf,
    /// The folder to write to; `dist` in the project when not given
    #[arg(short, long, value_name = "DIR")]
    out: Option<PathBuf>,
    /// Write only the .ternpak, no standalone program
    #[arg(long)]
    pak_only: bool,
    /// The `tern` program to make the standalone program from, such as the one of another system;
    /// this one when not given
    #[arg(long, value_name = "FILE", conflicts_with = "pak_only")]
    runtime: Option<PathBuf>,
    /// Leave out what matches, such as *.psd or art/ (also `exclude` under [build] in tern.toml)
    #[arg(long, value_name = "PATTERN")]
    exclude: Vec<String>,
}

/// Folders of the project's top that are not part of the game, and what each is.
const NOT_THE_GAME: &[(&str, &str)] = &[
    ("dist", "what tern build writes"),
    ("out", "snapshots"),
    ("logs", "logs"),
    ("saves", "saved games"),
    ("target", "build output"),
];

/// What goes in and what stays out.
struct Contents {
    /// By the name in the pak.
    files: BTreeMap<String, PathBuf>,
    /// Names (folders end in `/`) and why.
    left_out: Vec<(String, &'static str)>,
}

fn out_line(line: impl Display) {
    let _ = writeln!(io::stdout(), "{line}");
}

fn say(message: impl Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

pub fn run_build(args: &BuildArgs) -> ExitCode {
    match build(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            say(format_args!("error: {message}"));
            ExitCode::FAILURE
        }
    }
}

/// Whether a name matches a pattern: `*` is any run of characters but `/`, `?` one of them, and `**`
/// any run, `/` too.
fn glob(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    // `reached[p]`: the first `p` characters of the pattern match what has been read of the name.
    let skip_stars = |reached: &mut Vec<bool>| {
        for p in 0..pattern.len() {
            if reached[p] && pattern[p] == '*' {
                reached[p + 1] = true;
                // `**/` also matches no folder at all.
                if pattern.get(p + 1) == Some(&'*') && pattern.get(p + 2) == Some(&'/') {
                    reached[p + 3] = true;
                }
            }
        }
    };
    let mut reached = vec![false; pattern.len() + 1];
    reached[0] = true;
    skip_stars(&mut reached);
    for &c in &name {
        let mut next = vec![false; pattern.len() + 1];
        for p in 0..pattern.len() {
            if !reached[p] {
                continue;
            }
            match pattern[p] {
                '*' => {
                    let double =
                        pattern.get(p + 1) == Some(&'*') || (p > 0 && pattern[p - 1] == '*');
                    if double || c != '/' {
                        next[p] = true;
                    }
                }
                '?' if c != '/' => next[p + 1] = true,
                wanted if wanted == c => next[p + 1] = true,
                _ => {}
            }
        }
        reached = next;
        skip_stars(&mut reached);
    }
    reached[pattern.len()]
}

/// Whether a pattern of `exclude` leaves out what has this name in the project. One without `/`
/// is for a file or folder of that name anywhere, one with `/` for the path from the project folder,
/// and one that ends in `/` only for folders.
fn excluded(pattern: &str, name: &str, is_dir: bool) -> bool {
    let pattern = pattern.replace('\\', "/");
    let (pattern, only_folders) = match pattern.strip_suffix('/') {
        Some(folder) => (folder, true),
        None => (pattern.as_str(), false),
    };
    if only_folders && !is_dir {
        return false;
    }
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    if pattern.contains('/') {
        glob(pattern.strip_prefix('/').unwrap_or(pattern), name)
    } else {
        glob(pattern, name.rsplit('/').next().unwrap_or(name))
    }
}

/// Why `name`, a file or folder of the project, is not part of the game.
fn reason(name: &str, is_dir: bool, exclude: &[String]) -> Option<&'static str> {
    let last = name.rsplit('/').next().unwrap_or(name);
    if last.starts_with('.') {
        return Some("hidden");
    }
    if is_dir && let Some((_, what)) = NOT_THE_GAME.iter().find(|(top, _)| *top == name) {
        return Some(what);
    }
    if (is_dir && last == "__pycache__") || (!is_dir && last.ends_with(".pyc")) {
        return Some("Python cache");
    }
    if !is_dir && last.ends_with(".ternpak") {
        return Some("a packed game");
    }
    if exclude.iter().any(|p| excluded(p, name, is_dir)) {
        return Some("excluded");
    }
    None
}

/// Walks a project.
struct Walk<'a> {
    /// The project folder, canonical.
    root: PathBuf,
    /// The folder that is written to, canonical, which is never part of the game.
    out: PathBuf,
    exclude: &'a [String],
    /// The folders being walked, canonical, so that a link does not go round.
    open: Vec<PathBuf>,
    found: Contents,
    total: u64,
}

impl Walk<'_> {
    fn folder(&mut self, folder: &Path, prefix: &str) -> Result<(), String> {
        let cannot = |e: io::Error| format!("cannot read {}: {e}", folder.display());
        let mut entries: Vec<_> = std::fs::read_dir(folder)
            .map_err(cannot)?
            .collect::<io::Result<_>>()
            .map_err(cannot)?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let shown = entry.file_name().to_string_lossy().into_owned();
            let name = format!("{prefix}{shown}");
            let link = entry.file_type().map_err(cannot)?.is_symlink();
            let Ok(metadata) = std::fs::metadata(&path) else {
                self.found
                    .left_out
                    .push((name, "a link that leads nowhere"));
                continue;
            };
            let is_dir = metadata.is_dir();
            let label = if is_dir {
                format!("{name}/")
            } else {
                name.clone()
            };
            if let Some(why) = reason(&name, is_dir, self.exclude) {
                self.found.left_out.push((label, why));
                continue;
            }
            if entry.file_name().to_str().is_none() {
                return Err(format!(
                    "{name}: the name is not valid text (or --exclude it)"
                ));
            }
            let real = path.canonicalize().map_err(cannot)?;
            if link {
                let Ok(inside) = real.strip_prefix(&self.root) else {
                    let why = "a link that leads outside the project";
                    self.found.left_out.push((label, why));
                    continue;
                };
                // A link must not bring in under another name what is left out under its own.
                let mut above = String::new();
                let hidden = inside.components().any(|part| {
                    above.push_str(&part.as_os_str().to_string_lossy());
                    let folder = self.root.join(&above).is_dir();
                    let left_out = reason(&above, folder, self.exclude).is_some();
                    above.push('/');
                    left_out
                });
                if hidden {
                    let why = "a link to something left out";
                    self.found.left_out.push((label, why));
                    continue;
                }
            }
            if is_dir {
                if real == self.out {
                    self.found.left_out.push((label, "the output folder"));
                } else if self.open.contains(&real) {
                    self.found
                        .left_out
                        .push((label, "a link to a folder above"));
                } else {
                    self.open.push(real);
                    self.folder(&path, &format!("{name}/"))?;
                    self.open.pop();
                }
            } else if metadata.is_file() {
                self.file(name, path, metadata.len())?;
            } else {
                self.found.left_out.push((label, "not a file"));
            }
        }
        Ok(())
    }

    fn file(&mut self, name: String, path: PathBuf, len: u64) -> Result<(), String> {
        if !matches!(exe::find(&path), Ok(Payload::None)) {
            self.found.left_out.push((name, "a built game"));
            return Ok(());
        }
        check_name(&name).map_err(|why| {
            format!("{name} cannot be packed: {why} (rename it, or --exclude it)")
        })?;
        if len > MAX_FILE {
            return Err(format!("{name} is larger than 256 MB (--exclude it)"));
        }
        self.total = self.total.saturating_add(len);
        if self.total > MAX_TOTAL {
            return Err("the files take more than 2 GB".to_string());
        }
        self.found.files.insert(name, path);
        if self.found.files.len() >= MAX_FILES {
            return Err(format!("more than {MAX_FILES} files (--exclude some)"));
        }
        Ok(())
    }
}

/// Names that differ only in capital letters are one file on Windows.
fn twins<'a>(names: impl Iterator<Item = &'a String>) -> Option<(&'a str, &'a str)> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for name in names {
        if let Some(other) = seen.insert(name.to_lowercase(), name) {
            return Some((other, name));
        }
    }
    None
}

/// A name for the files to write, from the name of the game.
fn file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\<>:"|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(100)
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        "game".to_string()
    } else if check_name(clean).is_err() {
        format!("{clean}_")
    } else {
        clean.to_string()
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// Fails on the first script that does not compile.
fn check_script(name: &str, bytes: &[u8]) -> Result<(), String> {
    let source = std::str::from_utf8(bytes).map_err(|_| format!("{name} is not valid UTF-8"))?;
    let report = |errors: &[tern_lang::Diagnostic]| -> String {
        let text: String = errors.iter().map(|e| e.render(source)).collect();
        format!(
            "{name} does not compile (mend it, or --exclude it)\n{}",
            text.trim_end()
        )
    };
    let module = tern_lang::parse(source, name).map_err(|errors| report(&errors))?;
    tern_lang::compile(&module).map_err(|error| report(std::slice::from_ref(&*error)))?;
    Ok(())
}

/// Writes a file whole or not at all.
fn write_whole(
    path: &Path,
    executable: bool,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<(), String> {
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let result = (|| {
        let mut file = File::create(&temporary)?;
        write(&mut file)?;
        file.sync_all()?;
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(not(unix))]
        let _ = executable;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    result.map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot write {}: {e}", path.display())
    })
}

/// The bytes of the runtime in `program`, and whether it is a program for Windows.
fn runtime(program: &Path) -> Result<(Vec<u8>, bool), String> {
    let cannot = |e: io::Error| format!("cannot use {} as the runtime: {e}", program.display());
    let len = exe::runtime_len(program).map_err(cannot)?;
    let mut bytes = Vec::new();
    File::open(program)
        .map_err(cannot)?
        .take(len)
        .read_to_end(&mut bytes)
        .map_err(cannot)?;
    let windows = bytes.starts_with(b"MZ");
    let other = [&b"\x7fELF"[..], b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe"];
    if !(windows || other.iter().any(|start| bytes.starts_with(start))) {
        return Err(format!("{} is not a program", program.display()));
    }
    Ok((bytes, windows))
}

fn build(args: &BuildArgs) -> Result<(), String> {
    let folder = &args.project;
    if !folder.is_dir() {
        return Err(format!("{} is not a project folder", folder.display()));
    }
    let project = Project::in_folder(folder).map_err(|e| e.message)?;
    for warning in &project.manifest.warnings {
        say(format_args!("warning: {warning}"));
    }
    let root = project.root.canonicalize().map_err(|e| e.to_string())?;
    let name = project.manifest.name.clone().unwrap_or_else(|| {
        let folder = project.root.file_name().unwrap_or_default();
        folder.to_string_lossy().into_owned()
    });
    let out = args.out.clone().unwrap_or_else(|| folder.join("dist"));
    std::fs::create_dir_all(&out).map_err(|e| format!("cannot make {}: {e}", out.display()))?;
    let real_out = out.canonicalize().map_err(|e| e.to_string())?;

    let mut exclude = project.manifest.build_exclude.clone();
    exclude.extend(args.exclude.iter().cloned());
    let mut walk = Walk {
        root: root.clone(),
        // Writing into the project folder itself leaves out only the files that are written.
        out: real_out.clone(),
        exclude: &exclude,
        open: vec![root.clone()],
        found: Contents {
            files: BTreeMap::new(),
            left_out: Vec::new(),
        },
        total: 0,
    };

    // The files that will be written must not go into themselves.
    let base = file_name(&name);
    let pak_file = out.join(format!("{base}.ternpak"));
    let program = if args.pak_only {
        None
    } else {
        let from = match &args.runtime {
            Some(path) => path.clone(),
            None => std::env::current_exe()
                .map_err(|e| format!("cannot find this program to copy it: {e}"))?,
        };
        let (bytes, windows) = runtime(&from)?;
        let ending = if windows { ".exe" } else { "" };
        let to = out.join(format!("{base}{ending}"));
        if to
            .canonicalize()
            .is_ok_and(|to| from.canonicalize().is_ok_and(|from| to == from))
        {
            return Err(format!(
                "{} is the program that is being copied: build into another folder",
                to.display()
            ));
        }
        Some((to, bytes, from))
    };
    walk.folder(&root, "")?;
    let mut found = walk.found;
    if real_out.starts_with(&root)
        && let Ok(inside) = real_out.strip_prefix(&root)
    {
        let prefix = inside.to_string_lossy().replace('\\', "/");
        if prefix.is_empty()
            && let Some((to, ..)) = &program
        {
            let written = to.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            found.files.remove(written);
        }
    }

    if let Some((one, other)) = twins(found.files.keys()) {
        return Err(format!(
            "{one} and {other} differ only in capital letters, which Windows does not tell apart"
        ));
    }
    let main = project.manifest.main.as_deref().unwrap_or("main.tern");
    let main_name = main.replace('\\', "/");
    let main_name = main_name.strip_prefix("./").unwrap_or(&main_name);
    if !found.files.contains_key(main_name) {
        return Err(format!(
            "the game would not start: {main} is not among its files (see [project] main in \
             tern.toml)"
        ));
    }
    if !found.files.contains_key("tern.toml") {
        say(
            "warning: there is no tern.toml, so the built game may read and write no files of its \
             own with `open` or `te.fs`; `tern run` does not hold a script without one back",
        );
    }
    for entry in &project.manifest.permissions.files {
        let path = Path::new(entry);
        if path.has_root() || path.components().any(|c| c.as_os_str() == "..") {
            say(format_args!(
                "warning: tern.toml: files: {entry}: a place outside the project is not in the \
                 build; the player of a built game is asked about an absolute path, and a `..` out \
                 of the game is left out"
            ));
        }
    }

    let mut pak = Writer::new(Cursor::new(Vec::new()));
    let fail = |e: te_pak::PakError| format!("cannot make the pak: {e}");
    pak.add(BUILD_INFO, build_info(&name).as_bytes())
        .map_err(fail)?;
    out_line(format_args!("Packing {name}"));
    let mut unpacked = 0;
    for (name, path) in &found.files {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(format!("{name} is larger than 256 MB"));
        }
        if name.ends_with(".tern") {
            check_script(name, &bytes)?;
        }
        unpacked += bytes.len() as u64;
        out_line(format_args!("  {:>9}  {name}", size(bytes.len() as u64)));
        pak.add(name, &bytes).map_err(fail)?;
    }
    let pak = pak.finish().map_err(fail)?.into_inner();
    if !found.left_out.is_empty() {
        out_line("Left out:");
        for (name, why) in &found.left_out {
            out_line(format_args!("  {name}  ({why})"));
        }
    }
    let count = found.files.len();
    let files = if count == 1 { "file" } else { "files" };
    out_line(format_args!("{count} {files}, {}", size(unpacked)));

    write_whole(&pak_file, false, |file| file.write_all(&pak))?;
    // Read back as the game will read it.
    Pak::open(&pak_file).map_err(|e| format!("{}: {e}", pak_file.display()))?;
    out_line(format_args!(
        "Wrote {}  ({})",
        pak_file.display(),
        size(pak.len() as u64)
    ));
    if let Some((to, runtime, _)) = program {
        write_whole(&to, true, |file| exe::write(file, &runtime, &pak))?;
        let total = std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0);
        out_line(format_args!(
            "Wrote {}  ({}, of which the runtime is {})",
            to.display(),
            size(total),
            size(runtime.len() as u64)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_of_exclude() {
        for (pattern, name, is_dir) in [
            ("*.psd", "art/hero.psd", false),
            ("hero.*", "art/hero.psd", false),
            ("art", "deep/art", true),
            ("art/", "art", true),
            ("art/*.png", "art/a.png", false),
            ("/notes.txt", "notes.txt", false),
            ("**/*.wav", "a.wav", false),
            ("**/*.wav", "a/b/c.wav", false),
            ("art/**", "art/a/b", false),
            ("a?c", "abc", false),
            (r"art\raw", "art/raw", true),
        ] {
            assert!(excluded(pattern, name, is_dir), "{pattern} {name}");
        }
        for (pattern, name, is_dir) in [
            ("*.psd", "hero.psd.png", false),
            ("art/", "art", false),
            ("art/*.png", "art/old/a.png", false),
            ("art/*.png", "more/art/a.png", false),
            ("/notes.txt", "sub/notes.txt", false),
            ("a?c", "a/c", false),
            ("", "a", false),
        ] {
            assert!(!excluded(pattern, name, is_dir), "{pattern} {name}");
        }
        // A pattern made to make a slow matcher run for ever.
        assert!(!glob(&"*a".repeat(200), &"a".repeat(150)));
    }

    #[test]
    fn files_that_are_never_part_of_a_game() {
        for (name, is_dir) in [
            (".git", true),
            ("sub/.git", true),
            (".env", false),
            ("logs", true),
            ("out", true),
            ("dist", true),
            ("saves", true),
            ("target", true),
            ("x/__pycache__", true),
            ("old.ternpak", false),
        ] {
            assert!(reason(name, is_dir, &[]).is_some(), "{name}");
        }
        for (name, is_dir) in [("assets/out", true), ("logs", false), ("target.png", false)] {
            assert_eq!(reason(name, is_dir, &[]), None, "{name}");
        }
    }

    #[test]
    fn names_of_the_files_written() {
        assert_eq!(file_name("Vault Run"), "Vault Run");
        assert_eq!(file_name("../a:b?"), "_a_b_");
        assert_eq!(file_name(" . "), "game");
        assert_eq!(file_name("con"), "con_");
        assert_eq!(file_name("Niño"), "Niño");
    }
}
