//! The module `te_home` (`docs/API.md` §15), which only the script of `tern home` has: it is added to the
//! machine that runs that script and to no other.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use te_api::project::Project;
use tern_lang::{Args, ExcKind, HostValue, ModuleSpec, Native, PyError, Value, Vm, VmResult};

use super::document::{self, Document, Saved};
use super::files::{self, Kind, Projects};
use super::launch::{Action, Request};

/// What the script of Home works on while it runs.
pub struct Home {
    /// What the last showing asked to be given back.
    pub state: String,
    /// What to say about what was opened last.
    pub message: Option<String>,
    /// What this showing asks to open.
    pub request: Option<Request>,
    /// The state to give back after it.
    pub keep: String,
    /// The folder of the example games and apps.
    pub examples: Option<PathBuf>,
    /// The folder named on the command line.
    pub start: Option<PathBuf>,
    pub projects: Projects,
    /// The file in the editor.
    pub document: Option<Document>,
}

thread_local! {
    /// Of the thread that runs the script.
    static HOME: RefCell<Option<Home>> = const { RefCell::new(None) };
}

/// Gives the script of this thread what it works on.
pub fn enter(home: Home) {
    HOME.with_borrow_mut(|slot| *slot = Some(home));
}

/// Takes it back once the script has ended.
pub fn leave() -> Option<Home> {
    HOME.with_borrow_mut(Option::take)
}

fn with<T>(f: impl FnOnce(&mut Home) -> VmResult<T>) -> VmResult<T> {
    HOME.with_borrow_mut(|home| match home {
        Some(home) => f(home),
        None => Err(error(ExcKind::RuntimeError, "te_home: Home is not running")),
    })
}

fn error(kind: ExcKind, message: impl Into<String>) -> Box<PyError> {
    PyError::new(kind, message.into())
}

fn os_error(message: impl Into<String>) -> Box<PyError> {
    error(ExcKind::OSError, message)
}

fn string(vm: &mut Vm, value: Value, what: &str) -> VmResult<String> {
    match vm.to_host(value) {
        HostValue::Str(text) => Ok(text),
        _ => Err(error(ExcKind::TypeError, format!("{what} must be a str"))),
    }
}

/// An argument that may be left out, which is as if it were empty.
fn optional(vm: &mut Vm, value: Value, what: &str) -> VmResult<String> {
    match value {
        Value::Undefined | Value::None => Ok(String::new()),
        value => string(vm, value, what),
    }
}

fn give(vm: &mut Vm, value: HostValue) -> VmResult<Value> {
    Ok(vm.to_value(&value))
}

/// A path as a `str`. One that is not text cannot be given to a script.
fn text(path: &Path) -> HostValue {
    HostValue::Str(path.to_string_lossy().into_owned())
}

fn path_text(path: Option<&Path>) -> HostValue {
    match path {
        Some(path) if path.to_str().is_some() => text(path),
        _ => HostValue::None,
    }
}

/// The absolute path of what the script names.
fn absolute(path: &str) -> VmResult<PathBuf> {
    if path.is_empty() || path.contains('\0') {
        return Err(error(ExcKind::ValueError, "not a file name"));
    }
    std::path::absolute(path).map_err(|e| os_error(e.to_string()))
}

/// `te_home.state()`.
fn state(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.state", 0, &[], 0, &[])?;
    let state = with(|home| Ok(home.state.clone()))?;
    give(vm, HostValue::Str(state))
}

/// `te_home.message()`.
fn message(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.message", 0, &[], 0, &[])?;
    let message = with(|home| Ok(home.message.clone()))?;
    give(vm, message.map_or(HostValue::None, HostValue::Str))
}

/// `te_home.open(action, path="", *, title="", state="")`.
fn open(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind(
        "te_home.open",
        0,
        &["action", "path"],
        1,
        &["title", "state"],
    )?;
    let action = string(vm, values[0], "te_home.open: action")?;
    let path = optional(vm, values[1], "te_home.open: path")?;
    let title = optional(vm, values[2], "te_home.open: title")?;
    let state = optional(vm, values[3], "te_home.open: state")?;
    let action = Action::parse(&action).ok_or_else(|| {
        error(
            ExcKind::ValueError,
            format!("te_home.open: unknown action {action:?}"),
        )
    })?;
    let path = if path.is_empty() {
        None
    } else {
        Some(absolute(&path)?)
    };
    let request = Request {
        action,
        path,
        title: files::shown(&title),
    };
    with(|home| {
        // What cannot be opened is said now, on Home's own screen.
        super::launch::launch(&request, home.examples.as_deref()).map_err(os_error)?;
        home.request = Some(request);
        home.keep = state;
        Ok(())
    })?;
    Ok(Value::None)
}

/// `te_home.examples()`.
fn examples(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.examples", 0, &[], 0, &[])?;
    let found = with(|home| Ok(path_text(home.examples.as_deref())))?;
    give(vm, found)
}

/// `te_home.start()`.
fn start(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.start", 0, &[], 0, &[])?;
    let found = with(|home| Ok(path_text(home.start.as_deref())))?;
    give(vm, found)
}

/// `te_home.places()`.
fn places(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.places", 0, &[], 0, &[])?;
    let start = with(|home| Ok(home.start.clone()))?;
    let mut places = Vec::new();
    for (name, path) in files::places(start.as_deref()) {
        if path.to_str().is_some() {
            let pair = [HostValue::Str(name), text(&path)];
            places.push(vm.new_tuple(&pair));
        }
    }
    let list = vm.new_list(&places);
    give(vm, list)
}

/// `te_home.list(folder, hidden=False)`: `(folder, parent, entries, left_out, hidden)`.
fn list(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.list", 0, &["folder", "hidden"], 1, &[])?;
    let folder = string(vm, values[0], "te_home.list: folder")?;
    let hidden_too = matches!(values[1], Value::Bool(true));
    let folder = absolute(&folder)?;
    let listing = files::list(&folder, hidden_too).map_err(|e| {
        let why = match e.kind() {
            std::io::ErrorKind::NotFound => "it is not there".to_string(),
            std::io::ErrorKind::PermissionDenied => "the system does not allow it".to_string(),
            _ => e.to_string(),
        };
        os_error(format!("Cannot open that folder: {why}."))
    })?;
    let mut entries = Vec::with_capacity(listing.entries.len());
    for entry in listing.entries {
        let size = i64::try_from(entry.size).unwrap_or(i64::MAX);
        let parts = [
            HostValue::Str(entry.name),
            HostValue::Str(entry.shown),
            HostValue::Str(entry.kind.name().to_string()),
            HostValue::Int(size),
        ];
        entries.push(vm.new_tuple(&parts));
    }
    let entries = vm.new_list(&entries);
    let parts = [
        text(&listing.folder),
        path_text(listing.folder.parent()),
        entries,
        HostValue::Int(listing.left_out as i64),
        HostValue::Int(listing.hidden as i64),
    ];
    let answer = vm.new_tuple(&parts);
    give(vm, answer)
}

/// `te_home.kind(path)`: `"project"`, `"folder"`, `"file"` or `None`.
fn kind(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.kind", 0, &["path"], 1, &[])?;
    let path = string(vm, values[0], "te_home.kind: path")?;
    let kind = absolute(&path)
        .ok()
        .and_then(|path| te_api::permissions::real_place(&path).ok())
        .and_then(|path| {
            let found = std::fs::metadata(&path).ok()?;
            Some(match found.is_dir() {
                true if files::is_project(&path) => Kind::Project,
                true => Kind::Folder,
                false => Kind::File,
            })
        });
    give(
        vm,
        kind.map_or(HostValue::None, |k| HostValue::Str(k.name().to_string())),
    )
}

/// `te_home.limited(script)`: whether running it is limited to what a `tern.toml` says. A script in no
/// project reaches what its user does.
fn limited(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.limited", 0, &["script"], 1, &[])?;
    let script = string(vm, values[0], "te_home.limited: script")?;
    let script = absolute(&script)?;
    // As `tern run` finds it.
    let limited =
        Project::of_script(&script).is_ok_and(|project| project.root.join("tern.toml").is_file());
    Ok(Value::Bool(limited))
}

/// `te_home.shown(text)`.
fn shown(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.shown", 0, &["text"], 1, &[])?;
    let name = string(vm, values[0], "te_home.shown: text")?;
    give(vm, HostValue::Str(files::shown(&name)))
}

/// `te_home.projects()`.
fn projects(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.projects", 0, &[], 0, &[])?;
    let folders = with(|home| Ok(home.projects.list()))?;
    let folders: Vec<HostValue> = folders.into_iter().map(HostValue::Str).collect();
    let list = vm.new_list(&folders);
    give(vm, list)
}

/// `te_home.add_project(folder)`.
fn add_project(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.add_project", 0, &["folder"], 1, &[])?;
    let folder = string(vm, values[0], "te_home.add_project: folder")?;
    let folder = absolute(&folder)?;
    with(|home| home.projects.add(&folder).map_err(os_error))?;
    Ok(Value::None)
}

/// `te_home.remove_project(folder)`.
fn remove_project(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.remove_project", 0, &["folder"], 1, &[])?;
    let folder = string(vm, values[0], "te_home.remove_project: folder")?;
    with(|home| home.projects.remove(&folder).map_err(os_error))?;
    Ok(Value::None)
}

/// `te_home.load(path)`.
fn load(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.load", 0, &["path"], 1, &[])?;
    let path = string(vm, values[0], "te_home.load: path")?;
    let path = absolute(&path)?;
    let text = with(|home| {
        let document = Document::load(&path).map_err(os_error)?;
        let text = document.text();
        home.document = Some(document);
        Ok(text)
    })?;
    give(vm, HostValue::Str(text))
}

/// `te_home.save(text, *, overwrite=False)`: `"saved"` or `"changed"`.
fn save(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.save", 0, &["text"], 1, &["overwrite"])?;
    let text = string(vm, values[0], "te_home.save: text")?;
    let overwrite = matches!(values[1], Value::Bool(true));
    let saved = with(|home| {
        let document = home
            .document
            .as_mut()
            .ok_or_else(|| error(ExcKind::RuntimeError, "te_home.save: nothing was loaded"))?;
        document.save(&text, overwrite).map_err(os_error)
    })?;
    let word = match saved {
        Saved::Written => "saved",
        Saved::Changed => "changed",
    };
    give(vm, HostValue::Str(word.to_string()))
}

/// `te_home.file()`: where the loaded file is, links followed.
fn file(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.file", 0, &[], 0, &[])?;
    let found = with(|home| Ok(path_text(home.document.as_ref().map(Document::path))))?;
    give(vm, found)
}

/// `te_home.create(folder, name)`: a new empty file.
fn create(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te_home.create", 0, &["folder", "name"], 2, &[])?;
    let folder = string(vm, values[0], "te_home.create: folder")?;
    let name = string(vm, values[1], "te_home.create: name")?;
    let folder = absolute(&folder)?;
    let path = document::create(&folder, &name).map_err(os_error)?;
    give(vm, text(&path))
}

/// `te_home.ffmpeg()`: whether videos can be played.
fn ffmpeg(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te_home.ffmpeg", 0, &[], 0, &[])?;
    give(vm, HostValue::Bool(te_media::Tools::find().is_some()))
}

macro_rules! functions {
    ($($name:ident),*) => {
        &[$(Native { name: stringify!($name), func: $name }),*]
    };
}

static MODULE: ModuleSpec = ModuleSpec {
    name: "te_home",
    functions: functions!(
        state,
        message,
        open,
        examples,
        start,
        places,
        list,
        kind,
        limited,
        shown,
        projects,
        add_project,
        remove_project,
        load,
        save,
        file,
        create,
        ffmpeg
    ),
    computed: &[],
};

/// Adds `te_home` to the machine that runs the script of Home.
pub fn register(vm: &mut Vm) {
    vm.register_module(&MODULE);
}
