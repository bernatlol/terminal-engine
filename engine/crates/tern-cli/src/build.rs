//! `tern build`: packs a project into a `.ternpak` and into a standalone program, which is this
//! runtime with the pak at its end (`docs/decisions/025-standalone-builds.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::fs::File;
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use te_api::console::without_controls;
use te_api::project::{Project, build_info, new_id};
use te_pak::exe::{self, Payload};
use te_pak::{BUILD_INFO, MAX_FILE, MAX_FILES, MAX_NAMES, MAX_TOTAL, Pak, Writer, check_name};

use crate::game::RUNTIME_MARK;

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

/// Names of files that hold a private key, whatever is in them.
const KEY_NAMES: &[&str] = &[
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
];
/// Endings of files that hold a private key.
const KEY_ENDINGS: &[&str] = &[".pfx", ".p12", ".ppk"];
/// How much of a file is looked at for the start of a private key.
const KEY_SEARCH: u64 = 1 << 20;

/// Folders of the project's top that are not part of the game, and what each is.
const NOT_THE_GAME: &[(&str, &str)] = &[
    ("dist", "what tern build writes"),
    ("out", "snapshots"),
    ("logs", "logs"),
    ("saves", "saved games"),
    ("target", "build output"),
];
/// Those of them that a game may write into: they go in without what they hold.
const KEPT_EMPTY: &[&str] = &["out", "logs", "saves"];

/// What goes in and what stays out.
struct Contents {
    /// By the name in the pak.
    files: BTreeMap<String, PathBuf>,
    /// The folders that hold none of those files and are to be in the game all the same: one that a
    /// game writes into must be there.
    empty: BTreeSet<String>,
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
/// and one that ends in `/` only for folders. Capital letters do not matter, on any system: what a
/// build leaves out does not depend on where it is made.
fn excluded(pattern: &str, name: &str, is_dir: bool) -> bool {
    let pattern = pattern.replace('\\', "/").to_lowercase();
    let name = name.to_lowercase();
    let name = name.as_str();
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

/// Whether `name` is where a native plugin of the project is: a library in its `plugins` folder.
/// A built game loads none (`docs/decisions/027-native-plugins.md`), and nothing of it is a
/// program that could be written to the disk.
fn is_native_plugin(name: &str) -> bool {
    let name = name.to_lowercase();
    name.strip_prefix("plugins/").is_some_and(|file| {
        !file.contains('/')
            && [".so", ".dll", ".dylib"]
                .iter()
                .any(|ending| file.ends_with(ending))
    })
}

/// Why `name`, a file or folder of the project, is not part of the game.
fn reason(name: &str, is_dir: bool, exclude: &[String]) -> Option<&'static str> {
    let last = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    if last.starts_with('.') {
        return Some("hidden");
    }
    if is_dir {
        let top = |folder: &str| folder.eq_ignore_ascii_case(name);
        if let Some((_, what)) = NOT_THE_GAME.iter().find(|(folder, _)| top(folder)) {
            return Some(what);
        }
        match last.as_str() {
            "__pycache__" => return Some("Python cache"),
            "venv" => return Some("a Python environment"),
            "node_modules" => return Some("packages of Node.js"),
            _ => {}
        }
    } else if last.ends_with(".pyc") {
        return Some("Python cache");
    } else if last.ends_with(".ternpak") {
        return Some("a packed game");
    } else if KEY_NAMES.contains(&last.as_str()) || KEY_ENDINGS.iter().any(|e| last.ends_with(e)) {
        return Some("a private key");
    }
    if !is_dir && is_native_plugin(name) {
        return Some("a native plugin, which a built game cannot load");
    }
    // Without its tern.toml a game has no name, no id and no permissions: no pattern takes it.
    let manifest = !is_dir && name == "tern.toml";
    if !manifest && exclude.iter().any(|p| excluded(p, name, is_dir)) {
        return Some("excluded");
    }
    None
}

/// Whether the file says that it holds a private key, as the text form of keys does.
fn holds_private_key(file: &Path) -> bool {
    // Only a file: opening a pipe waits for someone to write to it.
    if !std::fs::metadata(file).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut bytes = Vec::new();
    let read = File::open(file).and_then(|file| file.take(KEY_SEARCH).read_to_end(&mut bytes));
    let holds = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
    read.is_ok() && holds(b"-----BEGIN ") && holds(b"PRIVATE KEY")
}

/// Whether `name` is the folder of one of the packages that `tern add` installed, or in one. What
/// is there is what `tern.lock` says, and the game is not whole without it: nothing is left out of
/// it for its name or for what it looks like, only what is hidden, which is not of the package, and
/// what the user says to exclude.
fn installed(name: &str, packages: &BTreeSet<String>) -> bool {
    let mut parts = name.split('/');
    matches!(
        (parts.next(), parts.next()),
        (Some(folder), Some(package))
            if folder.eq_ignore_ascii_case(crate::packages::FOLDER) && packages.contains(package)
    )
}

/// [`reason`], and what only a look inside tells: an environment of Python under any name, and a
/// private key in a file whose name may as well be that of a certificate or of data.
fn why_left_out(
    name: &str,
    at: &Path,
    is_dir: bool,
    exclude: &[String],
    packages: &BTreeSet<String>,
) -> Option<&'static str> {
    if installed(name, packages) {
        if name
            .rsplit('/')
            .next()
            .is_some_and(|last| last.starts_with('.'))
        {
            return Some("hidden");
        }
        let excluded = exclude.iter().any(|p| excluded(p, name, is_dir));
        return excluded.then_some("excluded");
    }
    if let Some(why) = reason(name, is_dir, exclude) {
        return Some(why);
    }
    if is_dir {
        return at
            .join("pyvenv.cfg")
            .is_file()
            .then_some("a Python environment");
    }
    let last = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let may_be_a_key = !last.contains('.') || last.ends_with(".pem") || last.ends_with(".key");
    (may_be_a_key && holds_private_key(at)).then_some("a private key")
}

/// Walks a project.
struct Walk<'a> {
    /// The project folder, canonical.
    root: PathBuf,
    /// The folder that is written to, canonical. Inside the project it may hold nothing of the
    /// game, unless it is the project folder itself.
    out: PathBuf,
    exclude: &'a [String],
    /// The names of the installed packages.
    packages: BTreeSet<String>,
    /// The folders being walked, canonical, so that a link does not go round.
    open: Vec<PathBuf>,
    found: Contents,
    total: u64,
    /// The bytes of the names of the files.
    names: usize,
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
            if let Some(why) = why_left_out(&name, &path, is_dir, self.exclude, &self.packages) {
                if is_dir && KEPT_EMPTY.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
                    self.empty_folder(&name)?;
                }
                self.found.left_out.push((label, why));
                continue;
            }
            if entry.file_name().to_str().is_none() {
                return Err(format!(
                    "{name}: the name is not valid text (or --exclude it)"
                ));
            }
            // Where it really is, which a link to a file or a folder, above it too, makes another
            // place than its name says.
            let real = path.canonicalize().map_err(cannot)?;
            let Ok(inside) = real.strip_prefix(&self.root) else {
                let why = "a link that leads outside the project";
                self.found.left_out.push((label, why));
                continue;
            };
            // A link must not bring in under another name what is left out under its own.
            if inside != Path::new(&name) && self.left_out_where_it_is(inside) {
                let why = "a link to something left out";
                self.found.left_out.push((label, why));
                continue;
            }
            if is_dir {
                if self.open.contains(&real) {
                    self.found
                        .left_out
                        .push((label, "a link to a folder above"));
                } else {
                    let into = self.out != self.root && real.starts_with(&self.out);
                    let before = (self.found.files.len(), self.found.empty.len());
                    self.open.push(real);
                    self.folder(&path, &format!("{name}/"))?;
                    self.open.pop();
                    if !into && before == (self.found.files.len(), self.found.empty.len()) {
                        self.empty_folder(&name)?;
                    }
                }
            } else if metadata.is_file() {
                self.file(name, path, &real, metadata.len())?;
            } else {
                self.found.left_out.push((label, "not a file"));
            }
        }
        Ok(())
    }

    /// Whether what is at `inside`, a path from the project folder with no link in it, is left out,
    /// itself or by a folder above it.
    fn left_out_where_it_is(&self, inside: &Path) -> bool {
        let mut at = self.root.clone();
        let mut name = String::new();
        inside.components().any(|part| {
            // Part by part: a canonical path of Windows takes no `/`.
            at.push(part);
            name.push_str(&part.as_os_str().to_string_lossy());
            let left_out =
                why_left_out(&name, &at, at.is_dir(), self.exclude, &self.packages).is_some();
            name.push('/');
            left_out
        })
    }

    fn file(&mut self, name: String, path: PathBuf, real: &Path, len: u64) -> Result<(), String> {
        match exe::find(&path) {
            Ok(Payload::None) => {}
            Ok(_) if installed(&name, &self.packages) => {}
            Ok(_) => {
                self.found.left_out.push((name, "a built game"));
                return Ok(());
            }
            // Never left out in silence: the game would be built without it.
            Err(e) => return Err(format!("cannot read {name}: {e} (or --exclude it)")),
        }
        let out_is_a_folder_of_the_project =
            self.out != self.root && self.out.starts_with(&self.root);
        if out_is_a_folder_of_the_project && real.starts_with(&self.out) {
            return Err(format!(
                "{name} is in the folder to build into, and would be left out of the game: build \
                 into a folder that holds nothing else (or --exclude it)"
            ));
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
        let length = name.len();
        self.found.files.insert(name, path);
        self.count(length)
    }

    /// A folder to be in the game with nothing in it. One whose name a pak cannot have is let go:
    /// no file of the game is lost with it.
    fn empty_folder(&mut self, name: &str) -> Result<(), String> {
        if check_name(name).is_err() || !self.found.empty.insert(name.to_string()) {
            return Ok(());
        }
        // In the pak it ends in `/`.
        self.count(name.len() + 1)
    }

    /// Holds what was added to the limits of a pak, which has the note of the build besides.
    fn count(&mut self, name: usize) -> Result<(), String> {
        self.names += name;
        if self.names > MAX_NAMES - BUILD_INFO.len() {
            return Err("the names of the files take more than 2 MB (--exclude some)".to_string());
        }
        if self.found.files.len() + self.found.empty.len() >= MAX_FILES {
            return Err(format!(
                "more than {MAX_FILES} files and empty folders (--exclude some)"
            ));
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
    let mut clean: String = name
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
    // Systems count the bytes of a file name, and take some 250: room is left for what is added.
    while clean.len() > 200 {
        clean.pop();
    }
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        "game".to_string()
    } else if check_name(clean).is_ok() {
        clean.to_string()
    } else if check_name(&format!("{clean}_")).is_ok() {
        format!("{clean}_")
    } else {
        // A device with an ending, as `con.old`, is one whatever follows.
        format!("_{clean}")
    }
}

pub(crate) fn size(bytes: u64) -> String {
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
        // A new file: never through a link that is there under this name.
        let _ = std::fs::remove_file(&temporary);
        let mut file = File::create_new(&temporary)?;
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

/// Fails when what is at `path` is not for a build to write over: anything but the program or the
/// `.ternpak` of an earlier one.
fn may_replace(path: &Path, is_program: bool) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        _ => {}
    }
    let built = if is_program {
        matches!(exe::find(path), Ok(Payload::Pak { .. }))
    } else {
        Pak::open(path).is_ok_and(|pak| pak.has_file(BUILD_INFO))
    };
    if built {
        Ok(())
    } else {
        Err(format!(
            "{} is there and is not something tern build wrote: move it, or build into another \
             folder (--out)",
            path.display()
        ))
    }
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
    // What goes to the players is what tern.lock says.
    crate::packages::verify(&project.root)?;
    let name = project.manifest.name.clone().unwrap_or_else(|| {
        let folder = project.root.file_name().unwrap_or_default();
        folder.to_string_lossy().into_owned()
    });
    let out = args.out.clone().unwrap_or_else(|| folder.join("dist"));
    std::fs::create_dir_all(&out).map_err(|e| format!("cannot make {}: {e}", out.display()))?;
    let real_out = out.canonicalize().map_err(|e| e.to_string())?;
    // A project from someone else may bring a `dist` that is a link: it does not choose where on
    // the disk this writes.
    if args.out.is_none() && !real_out.starts_with(&root) {
        return Err(format!(
            "{} is a link that leads outside the project: remove it, or say where to build with \
             --out",
            out.display()
        ));
    }

    let mut exclude = project.manifest.build_exclude.clone();
    exclude.extend(args.exclude.iter().cloned());
    let mut walk = Walk {
        root: root.clone(),
        // Writing into the project folder itself leaves out only the files that are written.
        out: real_out.clone(),
        exclude: &exclude,
        packages: crate::packages::listed(&project.root)?,
        open: vec![root.clone()],
        found: Contents {
            files: BTreeMap::new(),
            empty: BTreeSet::new(),
            left_out: Vec::new(),
        },
        total: 0,
        names: 0,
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
        let mark = std::hint::black_box(RUNTIME_MARK);
        if args.runtime.is_some() && !bytes.windows(mark.len()).any(|found| found == mark) {
            return Err(format!(
                "{} cannot carry a game: --runtime takes a `tern` of the same version as this one \
                 ({}), built from its source",
                from.display(),
                env!("CARGO_PKG_VERSION")
            ));
        }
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
        may_replace(&to, true)?;
        Some((to, bytes))
    };
    may_replace(&pak_file, false)?;
    walk.folder(&root, "")?;
    let found = walk.found;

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
            "the game would not start: {} is not among its files (see [project] main in \
             tern.toml)",
            without_controls(main)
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

    if project.manifest.permissions.native_plugins {
        say(
            "warning: tern.toml: native_plugins: a built game cannot load native plugins, so \
             te_tern.load_plugin raises PermissionError in it",
        );
    }

    if project.manifest.id.is_none() {
        say(format_args!(
            "warning: tern.toml has no `id`, so the built game keeps its files and saves by its \
             name alone, and shares them with any other game of that name. Before you give the game \
             to anyone, add this line under [project] (changing it later starts players afresh):\n  \
             id = \"{}\"",
            new_id()
        ));
    }

    let mut pak = Writer::new(Cursor::new(Vec::new()));
    let fail = |e: te_pak::PakError| format!("cannot make the pak: {e}");
    pak.add(BUILD_INFO, build_info(&name).as_bytes())
        .map_err(fail)?;
    out_line(format_args!("Packing {name}"));
    for name in &found.empty {
        pak.add_folder(name).map_err(fail)?;
    }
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
    if let Some((to, runtime)) = program {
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
            ("Private/", "private", true),
            ("*.PSD", "art/hero.psd", false),
            ("art/*.png", "Art/a.PNG", false),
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
            ("Old.TernPak", false),
            ("Saves", true),
            ("Logs", true),
            ("Dist", true),
            ("x/__PyCache__", true),
            ("venv", true),
            ("tools/Venv", true),
            ("node_modules", true),
            ("web/node_modules", true),
            ("id_rsa", false),
            ("keys/ID_ED25519", false),
            ("cert.PFX", false),
            ("a/b.p12", false),
            ("mine.ppk", false),
        ] {
            assert!(reason(name, is_dir, &[]).is_some(), "{name}");
        }
        for (name, is_dir) in [
            ("assets/out", true),
            ("logs", false),
            ("target.png", false),
            ("venv", false),
            ("id_rsa.pub", false),
            ("door.key", false),
            ("server.pem", false),
        ] {
            assert_eq!(reason(name, is_dir, &[]), None, "{name}");
        }
        let toml = ["*.toml".to_string()];
        assert_eq!(reason("tern.toml", false, &toml), None);
        assert!(reason("data/tern.toml", false, &toml).is_some());
        assert!(reason("levels.toml", false, &toml).is_some());
    }

    #[test]
    fn names_of_the_files_written() {
        assert_eq!(file_name("Vault Run"), "Vault Run");
        assert_eq!(file_name("../a:b?"), "_a_b_");
        assert_eq!(file_name(" . "), "game");
        assert_eq!(file_name("con"), "con_");
        assert_eq!(file_name("con.old"), "_con.old");
        assert_eq!(file_name(&"界".repeat(100)), "界".repeat(66));
        assert_eq!(file_name("Niño"), "Niño");
    }
}
