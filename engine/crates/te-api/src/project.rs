//! The project of a program: its folder, its `tern.toml` and the user's data folder.

use std::io;
use std::path::{Path, PathBuf};

use crate::config::{ColorChoice, ModeChoice, check_fixed_hz, check_fps, check_size};
use crate::console::without_controls;
use crate::error::{ApiError, ApiResult};
use crate::permissions::{chosen, network_place, resolve, shown};

/// The name of the project file.
pub const MANIFEST: &str = "tern.toml";

/// Largest project file that is read, in bytes.
const MANIFEST_LIMIT: u64 = 1 << 20;

/// What a project declares under `[permissions]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    /// `network`.
    pub network: bool,
    /// `local_network`: an address the program gives may also be of this computer or the local network.
    pub local_network: bool,
    /// `files`: folders and files the program may read and write, relative to the project.
    pub files: Vec<String>,
    /// `browser`.
    pub browser: bool,
    /// `process`.
    pub process: bool,
    /// `native_plugins`.
    pub native_plugins: bool,
}

/// A read `tern.toml`. Every value is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// `[project] name`.
    pub name: Option<String>,
    /// `[project] id`: what tells this game from others of the same name, which `tern new`
    /// draws at random. A packed game keeps its files and saves under its name and this.
    pub id: Option<String>,
    /// `[project] version`.
    pub version: Option<String>,
    /// `[project] main`: the script that `tern run` starts.
    pub main: Option<String>,
    /// `[window] title`.
    pub title: Option<String>,
    /// `[window] mode`.
    pub mode: Option<ModeChoice>,
    /// `[window] fps`.
    pub fps: Option<u32>,
    /// `[window] colors`.
    pub colors: Option<ColorChoice>,
    /// `[window] size`, in cells.
    pub size: Option<(u16, u16)>,
    /// `[window] fixed_hz`.
    pub fixed_hz: Option<u32>,
    /// `[permissions]`.
    pub permissions: Declared,
    /// `[debug] watchdog_ms`; 0 turns the watchdog off.
    pub watchdog_ms: Option<u64>,
    /// `[build] exclude`: what `tern build` leaves out.
    pub build_exclude: Vec<String>,
    /// Keys and tables that mean nothing, to be told to the author.
    pub warnings: Vec<String>,
}

/// A warning on one line. It names what the file holds, which may be anything, and it is shown on
/// the terminal: nothing in it may tell the terminal what to do.
fn plain(mut warning: String) -> String {
    warning.retain(|c| !c.is_control());
    warning
}

fn wrong(table: &str, key: &str, expected: &str) -> ApiError {
    ApiError::value(format!("{MANIFEST}: [{table}] {key} must be {expected}"))
}

/// One table of the file, whose keys are taken one by one; what is left is unknown.
struct Table {
    name: &'static str,
    keys: toml::Table,
}

impl Table {
    fn take(file: &mut toml::Table, name: &'static str) -> ApiResult<Table> {
        let keys = match file.remove(name) {
            None => toml::Table::new(),
            Some(toml::Value::Table(keys)) => keys,
            Some(_) => {
                return Err(ApiError::value(format!(
                    "{MANIFEST}: `{name}` must be a table, [{name}]"
                )));
            }
        };
        Ok(Table { name, keys })
    }

    fn string(&mut self, key: &str) -> ApiResult<Option<String>> {
        match self.keys.remove(key) {
            None => Ok(None),
            Some(toml::Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(wrong(self.name, key, "a string")),
        }
    }

    fn integer(&mut self, key: &str) -> ApiResult<Option<i64>> {
        match self.keys.remove(key) {
            None => Ok(None),
            Some(toml::Value::Integer(i)) => Ok(Some(i)),
            Some(_) => Err(wrong(self.name, key, "a whole number")),
        }
    }

    fn boolean(&mut self, key: &str) -> ApiResult<bool> {
        match self.keys.remove(key) {
            None => Ok(false),
            Some(toml::Value::Boolean(b)) => Ok(b),
            Some(_) => Err(wrong(self.name, key, "true or false")),
        }
    }

    fn finish(self, warnings: &mut Vec<String>) {
        warnings.extend(
            self.keys
                .keys()
                .map(|key| format!("{MANIFEST}: unknown key [{}] {key}", self.name)),
        );
    }
}

impl Manifest {
    /// Reads the text of a `tern.toml`. Unknown keys are warnings; a wrong type is an error.
    /// What either says of the file has no control characters but the line ends of an error.
    pub fn parse(text: &str) -> ApiResult<Manifest> {
        let mut manifest = Manifest::read(text).map_err(|mut error| {
            // It quotes the file.
            error.message = without_controls(&error.message).into_owned();
            error
        })?;
        manifest.warnings = manifest.warnings.into_iter().map(plain).collect();
        Ok(manifest)
    }

    fn read(text: &str) -> ApiResult<Manifest> {
        let mut file: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| ApiError::value(format!("{MANIFEST}: {e}")))?;
        let mut manifest = Manifest::default();
        let in_window =
            |e: ApiError| ApiError::value(format!("{MANIFEST}: [window] {}", e.message));

        let mut project = Table::take(&mut file, "project")?;
        manifest.name = project.string("name")?;
        manifest.id = project.string("id")?;
        if manifest.id.as_deref() == Some("") {
            return Err(wrong("project", "id", "a text that is not empty"));
        }
        manifest.version = project.string("version")?;
        manifest.main = project.string("main")?;
        // Looked at by whoever starts the program, before anything asks the user.
        if manifest
            .main
            .as_deref()
            .is_some_and(|main| network_place(main).is_some())
        {
            return Err(wrong("project", "main", "a file of the project"));
        }
        project.finish(&mut manifest.warnings);

        let mut window = Table::take(&mut file, "window")?;
        manifest.title = window.string("title")?;
        if let Some(mode) = window.string("mode")? {
            manifest.mode = Some(ModeChoice::parse(&mode).map_err(in_window)?);
        }
        if let Some(colors) = window.string("colors")? {
            manifest.colors = Some(ColorChoice::parse(&colors).map_err(in_window)?);
        }
        if let Some(fps) = window.integer("fps")? {
            manifest.fps = Some(check_fps(fps).map_err(in_window)?);
        }
        if let Some(hz) = window.integer("fixed_hz")? {
            manifest.fixed_hz = Some(check_fixed_hz(hz).map_err(in_window)?);
        }
        match window.keys.remove("size") {
            None => {}
            Some(toml::Value::Array(sides)) => match sides.as_slice() {
                [toml::Value::Integer(cols), toml::Value::Integer(rows)] => {
                    manifest.size = Some(check_size(*cols, *rows).map_err(in_window)?);
                }
                _ => return Err(wrong("window", "size", "[columns, rows]")),
            },
            Some(_) => return Err(wrong("window", "size", "[columns, rows]")),
        }
        window.finish(&mut manifest.warnings);

        let mut permissions = Table::take(&mut file, "permissions")?;
        manifest.permissions.network = permissions.boolean("network")?;
        manifest.permissions.local_network = permissions.boolean("local_network")?;
        manifest.permissions.browser = permissions.boolean("browser")?;
        manifest.permissions.process = permissions.boolean("process")?;
        manifest.permissions.native_plugins = permissions.boolean("native_plugins")?;
        match permissions.keys.remove("files") {
            None => {}
            Some(toml::Value::Array(entries)) => {
                for entry in entries {
                    match entry {
                        toml::Value::String(path) => manifest.permissions.files.push(path),
                        _ => return Err(wrong("permissions", "files", "a list of paths")),
                    }
                }
            }
            Some(_) => return Err(wrong("permissions", "files", "a list of paths")),
        }
        permissions.finish(&mut manifest.warnings);

        let mut debug = Table::take(&mut file, "debug")?;
        if let Some(ms) = debug.integer("watchdog_ms")? {
            let ms = u64::try_from(ms)
                .map_err(|_| wrong("debug", "watchdog_ms", "zero or more milliseconds"))?;
            manifest.watchdog_ms = Some(ms);
        }
        debug.finish(&mut manifest.warnings);

        let mut build = Table::take(&mut file, "build")?;
        match build.keys.remove("exclude") {
            None => {}
            Some(toml::Value::Array(entries)) => {
                for entry in entries {
                    match entry {
                        toml::Value::String(pattern) => manifest.build_exclude.push(pattern),
                        _ => return Err(wrong("build", "exclude", "a list of patterns")),
                    }
                }
            }
            Some(_) => return Err(wrong("build", "exclude", "a list of patterns")),
        }
        build.finish(&mut manifest.warnings);

        manifest.warnings.extend(
            file.keys()
                .map(|key| format!("{MANIFEST}: unknown table or key {key}")),
        );
        Ok(manifest)
    }
}

impl Manifest {
    /// The `tern.toml` of a pak, empty if it has none. A `name` that it does not give is the one
    /// that `tern build` noted.
    pub fn of_pak(pak: &te_pak::Pak) -> ApiResult<Manifest> {
        let text = |name: &str| -> ApiResult<Option<String>> {
            if !pak.has_file(name) {
                return Ok(None);
            }
            if pak.size(name).is_some_and(|size| size > MANIFEST_LIMIT) {
                return Err(ApiError::value(format!("{name} is not a project file")));
            }
            let bytes = pak
                .read(name)
                .map_err(|e| ApiError::os(format!("cannot read {name}: {e}")))?;
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| ApiError::value(format!("{name} is not a project file")))
        };
        let mut manifest = match text(MANIFEST)? {
            Some(text) => Manifest::parse(&text)?,
            None => Manifest::default(),
        };
        if manifest.name.is_none() {
            manifest.name = built_name(text(te_pak::BUILD_INFO)?.as_deref());
        }
        Ok(manifest)
    }
}

/// A new `[project] id`: 32 hex digits drawn at random.
pub fn new_id() -> String {
    let mut bytes = [0u8; 16];
    // A system that gives no random bytes is left with the time and this process.
    if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).is_err() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let nanos = now.map(|since| since.as_nanos()).unwrap_or_default();
        bytes = (nanos ^ (u128::from(std::process::id()) << 96)).to_le_bytes();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What `tern build` notes in a pak about the game.
pub fn build_info(name: &str) -> String {
    let mut table = toml::Table::new();
    table.insert("name".to_string(), toml::Value::String(name.to_string()));
    table.to_string()
}

/// The folder of a program and what it declares.
#[derive(Debug, Clone)]
pub struct Project {
    /// The project folder, absolute.
    pub root: PathBuf,
    /// The script that runs, if there is one.
    pub script: Option<PathBuf>,
    /// Its `tern.toml`, empty if there is none.
    pub manifest: Manifest,
    /// The `.ternpak` or standalone program that this game comes in, if it is a packed one. The
    /// root is then its game folder.
    pub built: Option<PathBuf>,
}

fn absolute(path: &Path) -> PathBuf {
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The `name` that `tern build` noted in the pak.
fn built_name(info: Option<&str>) -> Option<String> {
    let table: toml::Table = info?.parse().ok()?;
    Some(table.get("name")?.as_str()?.to_string())
}

/// Whether a relative path goes above the folder it starts from. A path from the root of a disk is
/// not relative: it says where it is.
fn climbs_out(path: &Path) -> bool {
    use std::path::Component;
    if path.has_root() {
        return false;
    }
    let mut depth = 0usize;
    path.components().any(|part| match part {
        // `C:name` is from whatever folder that drive is in.
        Component::Prefix(_) => true,
        Component::ParentDir => match depth.checked_sub(1) {
            Some(up) => {
                depth = up;
                false
            }
            None => true,
        },
        Component::Normal(_) => {
            depth += 1;
            false
        }
        Component::RootDir | Component::CurDir => false,
    })
}

/// The path with its links followed and `..` applied to where they lead, so that a file or a folder
/// is the same one however it is spelled. It is a path that the user chose, so it may be on a share
/// of the network.
fn real(path: &Path) -> io::Result<PathBuf> {
    let path = absolute(path);
    resolve(&path, &chosen(&path)).map(|found| PathBuf::from(shown(&found)))
}

/// Whether the folder has a project file.
fn has_manifest(folder: &Path) -> bool {
    let file = folder.join(MANIFEST);
    match std::fs::symlink_metadata(&file) {
        // A link that cannot be followed counts, so that reading it says why.
        Ok(found) if found.is_symlink() => {
            resolve(&file, &chosen(folder)).map_or(true, |target| target.is_file())
        }
        Ok(found) => found.is_file(),
        Err(_) => false,
    }
}

fn read_manifest(path: &Path) -> ApiResult<Manifest> {
    let shown = path.display();
    let metadata =
        std::fs::metadata(path).map_err(|e| ApiError::os(format!("cannot read {shown}: {e}")))?;
    if !metadata.is_file() || metadata.len() > MANIFEST_LIMIT {
        return Err(ApiError::os(format!("{shown} is not a project file")));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| ApiError::os(format!("cannot read {shown}: {e}")))?;
    let manifest = Manifest::parse(&text)?;
    for warning in &manifest.warnings {
        tracing::warn!("{warning}");
    }
    Ok(manifest)
}

impl Project {
    /// A folder with no project file, whatever is in it.
    pub fn bare(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Project {
            root: real(root).unwrap_or_else(|_| absolute(root)),
            script: None,
            manifest: Manifest::default(),
            built: None,
        }
    }

    /// The project of a packed game: its `tern.toml` is the one in the pak, and its folder is the
    /// game folder. Places of `files` that are written from the project folder upwards, which in the
    /// pak lead nowhere, are left out.
    pub fn packed(game: &te_pak::Game) -> ApiResult<Self> {
        let mut manifest = Manifest::of_pak(game.pak())?;
        let mut left_out = Vec::new();
        manifest.permissions.files.retain(|entry| {
            let climbs = climbs_out(Path::new(entry));
            if climbs {
                left_out.push(plain(format!(
                    "{MANIFEST}: files: {entry}: leads out of the game, so it is left out"
                )));
            }
            !climbs
        });
        manifest.warnings.append(&mut left_out);
        Ok(Project {
            root: game.root().to_path_buf(),
            script: None,
            manifest,
            built: Some(game.file().to_path_buf()),
        })
    }

    /// The project of a folder: with its `tern.toml`, if it has one.
    pub fn in_folder(root: impl AsRef<Path>) -> ApiResult<Self> {
        let mut project = Project::bare(root);
        let file = project.root.join(MANIFEST);
        match resolve(&file, &chosen(&project.root)) {
            Ok(target) if target.exists() => project.manifest = read_manifest(&file)?,
            // A link to another machine: only looking would tell it who the user is.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && e.raw_os_error().is_none() => {
                return Err(ApiError::os(format!("cannot read {}: {e}", file.display())));
            }
            Ok(_) | Err(_) => {}
        }
        Ok(project)
    }

    /// The project of a script: the nearest folder upwards from it with a `tern.toml`, or else the
    /// folder of the script. The search follows where the script really is, and it stops before the
    /// user's home folder and the root of the disk: a `tern.toml` left in one of them is only the
    /// project of the scripts next to it.
    pub fn of_script(script: impl AsRef<Path>) -> ApiResult<Self> {
        let given = script.as_ref();
        let script = real(given)
            .map_err(|e| ApiError::os(format!("cannot use {}: {e}", given.display())))?;
        if let Some(game) = te_pak::game().filter(|game| game.name_of(&script).is_some()) {
            let mut project = Project::packed(game)?;
            project.script = Some(script);
            return Ok(project);
        }
        let folder = script.parent().map(Path::to_path_buf).unwrap_or_default();
        let home = home_dir().and_then(|home| real(&home).ok());
        let found = folder
            .ancestors()
            .enumerate()
            .take_while(|&(up, above)| {
                up == 0 || (above.parent().is_some() && Some(above) != home.as_deref())
            })
            .map(|(_, above)| above)
            .find(|above| has_manifest(above));
        let mut project = Project::in_folder(found.unwrap_or(&folder))?;
        project.script = Some(script);
        Ok(project)
    }

    /// The script of the folder that `tern run` starts when none is named: `[project] main`, else
    /// `main.tern`.
    pub fn main_script(&self) -> PathBuf {
        self.root
            .join(self.manifest.main.as_deref().unwrap_or("main.tern"))
    }

    /// The name of the program: the declared one, else that of the script, else that of the folder.
    pub fn name(&self) -> String {
        let of = |path: Option<&std::ffi::OsStr>| path.map(|s| s.to_string_lossy().into_owned());
        self.manifest
            .name
            .clone()
            .or_else(|| of(self.script.as_deref().and_then(Path::file_stem)))
            .or_else(|| of(self.root.file_name()))
            .unwrap_or_else(|| "program".to_string())
    }
}

/// The folder for saves and remembered permissions: `TERN_DATA_DIR`, or `.tern` in the user's home.
pub fn user_data_dir() -> Option<PathBuf> {
    if let Some(dir) = set("TERN_DATA_DIR") {
        return Some(absolute(Path::new(&dir)));
    }
    home_dir().map(|home| home.join(".tern"))
}

fn set(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

/// The user's home folder.
fn home_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) {
        set("USERPROFILE").or_else(|| set("HOME"))
    } else {
        set("HOME")
    };
    home.map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use te_gfx::encode::Mode;

    use super::*;
    use crate::error::ErrorKind;

    #[test]
    fn a_whole_project_file() {
        let manifest = Manifest::parse(
            "[project]\nname = \"pong\"\nid = \"4f2a\"\nversion = \"0.1.0\"\nmain = \"game.tern\"\n\
             [window]\ntitle = \"Pong\"\nmode = \"braille\"\nfps = 30\ncolors = \"256\"\n\
             size = [80, 30]\nfixed_hz = 120\n\
             [permissions]\nnetwork = true\nfiles = [\"./data\"]\nbrowser = false\n\
             [debug]\nwatchdog_ms = 0\n[build]\nexclude = [\"*.psd\"]\n",
        )
        .unwrap();
        assert_eq!(manifest.name.as_deref(), Some("pong"));
        assert_eq!(manifest.id.as_deref(), Some("4f2a"));
        assert_ne!(new_id(), new_id());
        assert_eq!(new_id().len(), 32);
        assert_eq!(manifest.main.as_deref(), Some("game.tern"));
        assert_eq!(manifest.mode, Some(ModeChoice::Fixed(Mode::Braille)));
        assert_eq!(manifest.fps, Some(30));
        assert_eq!(manifest.size, Some((80, 30)));
        assert_eq!(manifest.fixed_hz, Some(120));
        assert!(manifest.permissions.network && !manifest.permissions.browser);
        assert_eq!(manifest.permissions.files, ["./data"]);
        assert_eq!(manifest.watchdog_ms, Some(0));
        assert_eq!(manifest.build_exclude, ["*.psd"]);
        assert!(manifest.warnings.is_empty(), "{:?}", manifest.warnings);
    }

    #[test]
    fn unknown_keys_warn_and_wrong_types_fail() {
        let manifest = Manifest::parse("colour = 1\n[window]\nsise = 3\n[extra]\n").unwrap();
        assert_eq!(manifest.warnings.len(), 3, "{:?}", manifest.warnings);
        for wrong in [
            "[project]\nid = 7",
            "[project]\nid = \"\"",
            "[window]\nfps = \"fast\"",
            "[window]\nfps = -1",
            "[window]\nmode = \"hd\"",
            "[window]\ncolors = \"8\"",
            "[window]\nsize = [80]",
            "[window]\nsize = [0, 30]",
            "[window]\nfixed_hz = 0",
            "[permissions]\nfiles = \"./data\"",
            "[permissions]\nfiles = [1]",
            "[permissions]\nnetwork = \"yes\"",
            "[debug]\nwatchdog_ms = -5",
            "window = 3",
            "[window",
        ] {
            let error = Manifest::parse(wrong).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Value, "{wrong}");
            assert!(error.message.starts_with("tern.toml"), "{}", error.message);
        }
    }

    #[test]
    fn what_is_said_of_a_file_gives_the_terminal_no_orders() {
        let manifest =
            Manifest::parse("\"\\u001b]0;x\\u0007\\nkey\" = 1\n[window]\n\"\\u009b2J\" = 1\n")
                .unwrap();
        assert_eq!(
            manifest.warnings,
            [
                "tern.toml: unknown key [window] 2J",
                "tern.toml: unknown table or key ]0;xkey",
            ]
        );
        // A mistake of the file is shown with the line it is in, and so is a value that is refused.
        for wrong in [
            "a = \"\u{1b}]0;x\u{7}\"",
            "[window]\nmode = \"\\u001b]0;x\\u0007\"",
        ] {
            let message = Manifest::parse(wrong).unwrap_err().message;
            assert!(message.contains("]0;x"), "{message:?}");
            assert!(
                !message.chars().any(|c| c.is_control() && c != '\n'),
                "{message:?}"
            );
        }
    }

    #[test]
    fn the_program_to_start_is_not_on_the_network() {
        for main in [r"\\\\host\\share\\x.tern", "//host/share/x.tern"] {
            let text = format!("[project]\nmain = \"{main}\"\n");
            let error = Manifest::parse(&text).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Value, "{main}");
        }
    }

    #[test]
    fn a_packed_game_does_not_reach_above_its_folder() {
        for path in ["..", "../x", "a/../../b", "./.."] {
            assert!(climbs_out(Path::new(path)), "{path}");
        }
        for path in [".", "data", "./data", "a/../b", "/abs/../x"] {
            assert!(!climbs_out(Path::new(path)), "{path}");
        }
        let noted = build_info("A \"quoted\" name\n");
        assert_eq!(
            built_name(Some(&noted)).as_deref(),
            Some("A \"quoted\" name\n")
        );
        assert_eq!(built_name(Some("name = 3")), None);
    }

    #[test]
    fn the_project_of_a_script_is_the_nearest_folder_with_a_file() {
        let temp = real(&std::env::temp_dir()).unwrap();
        let base = temp.join(format!("te-api-project-{}", std::process::id()));
        let inner = base.join("game/scripts");
        std::fs::create_dir_all(&inner).unwrap();
        let script = inner.join("main.tern");
        std::fs::write(&script, "").unwrap();
        let project = Project::of_script(&script).unwrap();
        // No file anywhere: the folder of the script (unless the machine has one above).
        if !base.ancestors().any(|a| a.join(MANIFEST).is_file()) {
            assert_eq!(project.root, inner);
            assert_eq!(project.name(), "main");
        }
        std::fs::write(
            base.join("game").join(MANIFEST),
            "[project]\nname = \"g\"\n",
        )
        .unwrap();
        let project = Project::of_script(&script).unwrap();
        assert_eq!(project.root, base.join("game"));
        assert_eq!(project.name(), "g");
        assert_eq!(project.main_script(), base.join("game/main.tern"));
        std::fs::remove_dir_all(base).unwrap();
    }
}
