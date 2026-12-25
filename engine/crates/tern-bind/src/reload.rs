//! Hot reload: an edited module runs again while the program goes on, and what it made this time is
//! compared with what it made before. What differs was edited and is taken; the rest is what the
//! program has done since, and stays (`docs/decisions/019-hot-reload.md`).
//!
//! The main module's body runs as before up to the `te.run` or `app.run` that opened the window,
//! where it is stopped. While it runs, what it registers is only noted and nothing outside the
//! engine is written.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use te_api::app::{self, AppId};
use te_api::config::RunArgs;
use te_api::math::vec::VecRef;
use te_api::node::{self, NodeHandle, NodeId};
use te_api::session::{Callbacks, Reloaded};
use te_api::time::{self, TaskId, TimerId};
use te_api::{Change, ErrorClass, ErrorFrame, Interrupt, Obj, ScriptError, console, input, ledger};
use tern_lang::{
    Fingerprints, Globals, HostValue, ModuleId, PyError, RandomState, Vm, WeakHandle, fingerprints,
};

use crate::context::{Ctx, ctx};
use crate::host::{TernHost, engine_side};

/// The attributes of the engine's nodes that are signals, one per object.
const NODE_SIGNALS: [&str; 4] = ["finished", "timeout", "body_entered", "body_exited"];
/// Properties of a node that follow from others.
const DERIVED: [&str; 3] = ["global_position", "quaternion", "direction"];
/// How deep the values of a body are looked into.
const DEPTH: u32 = 12;
/// A list or a dictionary with more objects than this is compared as a whole only.
const MOST_PARTS: usize = 10_000;

// ----- What is remembered -----

/// A value of the script that is kept strongly while a reload works on it, so that it is rewritten
/// with the rest, and weakly between reloads, so that nothing lives because it was noted.
#[derive(Clone, Default)]
enum Ref {
    Strong(HostValue),
    Weak(WeakHandle),
    #[default]
    Gone,
}

impl Ref {
    fn get(&self, vm: &mut Vm) -> Option<HostValue> {
        match self {
            Ref::Strong(value) => Some(value.clone()),
            Ref::Weak(weak) => vm.upgrade(weak).map(HostValue::Object),
            Ref::Gone => None,
        }
    }

    fn weaken(&mut self, vm: &mut Vm) {
        if let Ref::Strong(value) = self {
            *self = match value {
                HostValue::Object(handle) => Ref::Weak(vm.downgrade(handle)),
                _ => Ref::Gone,
            };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Kind {
    /// A number, a string, a color, a vector and the like.
    #[default]
    Plain,
    Function,
    /// A bound method.
    Method,
    Class,
    Node,
    Signal,
    App,
    /// A mesh, a material, a picture, a sound: what it is made of tells it apart.
    Resource,
    /// An object of a class of the script.
    Instance,
    List,
    Tuple,
    Dict,
    Set,
    Other,
}

/// Where a part of a value is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Item(usize),
    Entry(u64),
    Attribute(String),
    Cell(String),
    Receiver,
}

/// A value as a body made it.
#[derive(Clone, Default)]
struct Shape {
    object: Ref,
    class: String,
    kind: Kind,
    /// Stands for what it is: equal for two runs of the same code.
    key: u64,
    /// The object was looked into before, elsewhere: its parts are there.
    repeat: bool,
    parts: Vec<(Part, Shape)>,
}

impl Shape {
    fn part(&self, part: &Part) -> Option<&Shape> {
        self.parts.iter().find(|(p, _)| p == part).map(|(_, s)| s)
    }

    fn weaken(&mut self, vm: &mut Vm) {
        self.object.weaken(vm);
        for (_, part) in &mut self.parts {
            part.weaken(vm);
        }
    }
}

/// A node as a body made it.
#[derive(Clone)]
struct NodeShape {
    object: Ref,
    id: NodeId,
    class: String,
    name: String,
    /// Where its parent is in the list; `None` for the root of an app.
    parent: Option<usize>,
    /// Which app it is in.
    app: usize,
    properties: Vec<(&'static str, Shape)>,
    attributes: Vec<(String, Shape)>,
    groups: Vec<String>,
    /// What it holds besides its properties: the cells of a map.
    content: u64,
}

#[derive(Clone)]
struct Connection {
    module: Option<ModuleId>,
    signal: Ref,
    function: Shape,
    slots: Vec<Slot>,
}

#[derive(Clone)]
struct Timer {
    module: Option<ModuleId>,
    /// The identifier that the script's handle has.
    id: Rc<Cell<TimerId>>,
    handle: Ref,
    callee: Shape,
    name: String,
    seconds: f64,
    repeats: bool,
    slots: Vec<Slot>,
}

#[derive(Clone)]
struct Task {
    module: Option<ModuleId>,
    id: Rc<Cell<TaskId>>,
    handle: Ref,
    coroutine: Ref,
    name: String,
    slots: Vec<Slot>,
}

/// One of the things that a registered callable is about: the object of a method, a variable or a
/// default value of a function, an argument of a coroutine. Two timers of the same method are told
/// apart by them.
#[derive(Clone)]
struct Slot {
    object: Ref,
    /// What it was made of when the body ended.
    key: u64,
    /// An object with a life of its own, so that which one it is matters and not only its value.
    thing: bool,
}

#[derive(Clone)]
struct App {
    module: Option<ModuleId>,
    object: Ref,
    root: Ref,
    id: AppId,
    args: RunArgs,
}

/// What module bodies registered.
#[derive(Clone, Default)]
struct Registered {
    connections: Vec<Connection>,
    timers: Vec<Timer>,
    tasks: Vec<Task>,
    bindings: Vec<(Option<ModuleId>, String, Vec<String>)>,
    on_resize: Option<(Option<ModuleId>, Shape)>,
    apps: Vec<App>,
}

/// What the main body had made when it opened its window.
#[derive(Clone, Default)]
struct Body {
    /// Which of the windows that the body opens it is, from 1.
    run: u32,
    update: Option<Shape>,
    draw: Option<Shape>,
    args: RunArgs,
    nodes: Vec<NodeShape>,
    globals: Vec<(String, Shape)>,
}

/// What `te.run` or `app.run` was called with in a body that runs again.
struct Captured {
    update: Option<HostValue>,
    draw: Option<HostValue>,
    body: Body,
}

/// A body that runs again.
struct Replay {
    /// The objects that there were before it began.
    old: Rc<HashSet<u64>>,
    /// The window at which it stops.
    target: u32,
    runs: u32,
    captured: Option<Captured>,
}

struct Module {
    id: ModuleId,
    file: PathBuf,
    /// As the traceback of an error names it.
    shown: String,
    /// The text that the module runs, and what it says of its names.
    source: String,
    prints: Fingerprints,
    /// Its globals as its body left them.
    globals: Vec<(String, Shape)>,
    /// Why its new text could not be applied.
    broken: Option<ScriptError>,
}

#[derive(Default)]
struct Inner {
    enabled: bool,
    main_file: Option<PathBuf>,
    main: Option<ModuleId>,
    random: Option<RandomState>,
    modules: Vec<Module>,
    /// The reloads begun.
    generation: u64,
    replay: Option<Replay>,
    recording: Option<Registered>,
    applied: Registered,
    body: Option<Body>,
    runs: u32,
    /// Files that a failed reload named and that are not modules: saving one tries again.
    extra: Vec<PathBuf>,
    /// What a reload that another module spoiled has to give the engine when all is well.
    held: Option<Reloaded>,
}

/// The state of hot reload in one machine.
#[derive(Default)]
pub(crate) struct State(RefCell<Inner>);

fn state(ctx: &Ctx) -> std::cell::RefMut<'_, Inner> {
    ctx.reload.0.borrow_mut()
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

// ----- Start and the calls of the natives -----

/// Says that the program's files are to be followed; `main` is its script.
pub(crate) fn enable(vm: &mut Vm, main: &Path) {
    let ctx = ctx(vm);
    let mut state = state(&ctx);
    state.enabled = true;
    state.main_file = Some(real(main));
}

/// Before the body of the main module runs for the first time.
pub(crate) fn start(vm: &mut Vm, main: ModuleId, file: &Path, shown: &str, source: &str) {
    let ctx = ctx(vm);
    if !state(&ctx).enabled {
        return;
    }
    let random = vm.random_state().ok();
    let prints = tern_lang::parse(source, shown).map(|module| fingerprints(&module));
    let mut state = state(&ctx);
    state.main = Some(main);
    state.random = random;
    state.recording = Some(Registered::default());
    state.modules.push(Module {
        id: main,
        file: real(file),
        shown: shown.to_string(),
        source: source.to_string(),
        prints: prints.unwrap_or_default(),
        globals: Vec::new(),
        broken: None,
    });
}

pub(crate) fn enabled(vm: &Vm) -> bool {
    state(&ctx(vm)).enabled
}

/// Whether a module body is running again.
pub(crate) fn replaying(vm: &Vm) -> bool {
    state(&ctx(vm)).replay.is_some()
}

pub(crate) fn generation(vm: &Vm) -> u64 {
    state(&ctx(vm)).generation
}

/// The generation of a signal that `instance` gets now. One that a body which runs again gives to
/// an object that there was counts as old as the object: the body does not connect or emit it.
pub(crate) fn born_for(vm: &mut Vm, instance: &HostValue) -> u64 {
    let id = vm.object_id(instance).unwrap_or_default();
    let ctx = ctx(vm);
    let state = state(&ctx);
    match &state.replay {
        Some(replay) if replay.old.contains(&id) => 0,
        _ => state.generation,
    }
}

/// Notes something that the running body registers.
fn record(vm: &mut Vm, note: impl FnOnce(&mut Vm, Option<ModuleId>, &mut Registered)) {
    let ctx = ctx(vm);
    let Some(mut recording) = state(&ctx).recording.take() else {
        return;
    };
    let module = vm.running_body();
    note(vm, module, &mut recording);
    state(&ctx).recording = Some(recording);
}

fn plain(value: HostValue) -> Shape {
    Shape {
        object: Ref::Strong(value),
        ..Shape::default()
    }
}

fn function_name(vm: &mut Vm, function: &HostValue) -> String {
    match vm.function_info(function) {
        Some(info) => info.qualname,
        None => vm.class_name(function),
    }
}

/// `signal.connect(function)`: whether to connect now. A body that runs again only connects
/// signals that it made itself, so that it goes as the first time; the rest is decided when it has
/// run.
pub(crate) fn connecting(vm: &mut Vm, signal: &HostValue, born: u64, function: &HostValue) -> bool {
    record(vm, |_, module, registered| {
        registered.connections.push(Connection {
            module,
            signal: Ref::Strong(signal.clone()),
            function: plain(function.clone()),
            slots: Vec::new(),
        });
    });
    !(replaying(vm) && born < generation(vm))
}

/// `te.after` or `te.every` gave `handle`, whose identifier is in `id`.
pub(crate) fn timer(
    vm: &mut Vm,
    handle: &HostValue,
    id: Rc<Cell<TimerId>>,
    callee: &HostValue,
    seconds: f64,
    repeats: bool,
) {
    record(vm, |vm, module, registered| {
        registered.timers.push(Timer {
            module,
            id,
            handle: Ref::Strong(handle.clone()),
            name: function_name(vm, callee),
            callee: plain(callee.clone()),
            seconds,
            repeats,
            slots: Vec::new(),
        });
    });
}

/// `te.spawn` gave `handle`.
pub(crate) fn task(vm: &mut Vm, handle: &HostValue, id: Rc<Cell<TaskId>>, coroutine: &HostValue) {
    record(vm, |vm, module, registered| {
        registered.tasks.push(Task {
            module,
            id,
            handle: Ref::Strong(handle.clone()),
            coroutine: Ref::Strong(coroutine.clone()),
            name: function_name(vm, coroutine),
            slots: Vec::new(),
        });
    });
}

pub(crate) fn binding(vm: &mut Vm, action: &str, keys: &[String]) {
    record(vm, |_, module, registered| {
        registered
            .bindings
            .push((module, action.to_string(), keys.to_vec()));
    });
}

pub(crate) fn resize(vm: &mut Vm, function: &HostValue) {
    record(vm, |_, module, registered| {
        registered.on_resize = Some((module, plain(function.clone())));
    });
}

/// `te.App(...)` made an app.
pub(crate) fn app_made(
    vm: &mut Vm,
    object: &HostValue,
    root: &HostValue,
    id: AppId,
    args: &RunArgs,
) {
    record(vm, |_, module, registered| {
        registered.apps.push(App {
            module,
            object: Ref::Strong(object.clone()),
            root: Ref::Strong(root.clone()),
            id,
            args: args.clone(),
        });
    });
}

/// What `te.run` or `app.run` has to do.
pub(crate) enum Flow {
    /// Open the window.
    Open,
    /// Return as if the window had closed: the body that runs again is on its way to a later one.
    Skip,
    /// Raise this, which ends the body that runs again.
    Stop(Box<PyError>),
}

/// The body calls `te.run` (with its functions and settings) or `app.run` (with those of the app).
pub(crate) fn run_called(
    vm: &mut Vm,
    update: Option<&Obj>,
    draw: Option<&Obj>,
    args: &RunArgs,
) -> Flow {
    let ctx = ctx(vm);
    if !state(&ctx).enabled {
        return Flow::Open;
    }
    let held = |object: Option<&Obj>| object.map(crate::host::held);
    let (update, draw) = (held(update), held(draw));
    let stop = {
        let mut state = state(&ctx);
        match &mut state.replay {
            Some(replay) => {
                replay.runs += 1;
                if replay.runs < replay.target {
                    return Flow::Skip;
                }
                Some(replay.runs)
            }
            None => None,
        }
    };
    if let Some(run) = stop {
        let apps = state(&ctx)
            .recording
            .as_ref()
            .map(|r| r.apps.clone())
            .unwrap_or_default();
        let body = snapshot(vm, run, update.clone(), draw.clone(), args, &apps);
        if let Some(replay) = &mut state(&ctx).replay {
            replay.captured = Some(Captured { update, draw, body });
        }
        return Flow::Stop(PyError::interrupt(Interrupt::StopReload.code()));
    }
    // The first run: what the body has made and registered so far is what reloads compare with.
    sync(vm, &[]);
    let (run, recording, mut apps) = {
        let mut state = state(&ctx);
        state.runs += 1;
        let apps = state.applied.apps.clone();
        (state.runs, state.recording.take(), apps)
    };
    let recording = recording.unwrap_or_default();
    apps.extend(recording.apps.iter().cloned());
    let mut body = snapshot(vm, run, update, draw, args, &apps);
    keep_body(vm, &mut body);
    let mut recording = recording;
    seal(vm, &mut recording);
    let mut state = state(&ctx);
    let applied = &mut state.applied;
    applied.connections.extend(recording.connections);
    applied.timers.extend(recording.timers);
    applied.tasks.extend(recording.tasks);
    applied.bindings.extend(recording.bindings);
    applied.on_resize = recording.on_resize.or(applied.on_resize.take());
    applied.apps.extend(recording.apps);
    state.body = Some(body);
    Flow::Open
}

/// The window has closed: the body goes on, and what it registers is noted again.
pub(crate) fn run_returned(vm: &mut Vm) {
    let ctx = ctx(vm);
    let mut state = state(&ctx);
    if state.enabled && state.replay.is_none() {
        state.recording = Some(Registered::default());
    }
}

// ----- Looking at values -----

/// The payload of an object of `te`, if it is of this type.
fn is<T: 'static>(vm: &mut Vm, value: &HostValue) -> bool {
    let HostValue::Object(handle) = value else {
        return false;
    };
    let value = vm.object_value(handle);
    vm.payload::<T>(value).is_some()
}

fn is_script_instance(vm: &mut Vm, value: &HostValue) -> bool {
    match vm.get_attr(value, "__class__") {
        Ok(class) => vm.class_info(&class).is_some(),
        Err(_) => false,
    }
}

fn kind_of(vm: &mut Vm, value: &HostValue) -> (Kind, String) {
    if !matches!(value, HostValue::Object(_)) {
        return (Kind::Plain, String::new());
    }
    let class = vm.class_name(value);
    let kind = if is::<Rc<NodeHandle>>(vm, value) {
        Kind::Node
    } else if is::<VecRef>(vm, value) || is::<crate::math::ColorObject>(vm, value) {
        Kind::Plain
    } else if crate::time::signal_born(vm, value).is_some() {
        Kind::Signal
    } else if is::<crate::app::AppObject>(vm, value) {
        Kind::App
    } else if is::<te_api::mesh::Mesh>(vm, value)
        || is::<crate::mesh::Held>(vm, value)
        || is::<te_api::image::Image>(vm, value)
        || is::<crate::image::Sheet>(vm, value)
        || is::<te_api::audio::Sound>(vm, value)
    {
        Kind::Resource
    } else {
        match class.as_str() {
            "function" => Kind::Function,
            "method" => Kind::Method,
            "list" => Kind::List,
            "tuple" => Kind::Tuple,
            "dict" => Kind::Dict,
            "set" | "frozenset" => Kind::Set,
            "Rect" | "Circle" | "Box" | "Sphere" | "Capsule" | "rect" | "quat" | "mat4" | "Ray" => {
                Kind::Plain
            }
            _ if vm.class_info(value).is_some() => Kind::Class,
            _ if is_script_instance(vm, value) => Kind::Instance,
            _ => Kind::Other,
        }
    };
    (kind, class)
}

fn hash_of(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn pixels_key(image: &te_api::image::Image) -> u64 {
    let pixels = image.pixels();
    let mut hasher = DefaultHasher::new();
    (pixels.width(), pixels.height()).hash(&mut hasher);
    // Two pixels at a time: a large picture is read in a few milliseconds.
    let packed = |c: &te_api::Rgba| u64::from(u32::from_le_bytes([c.r, c.g, c.b, c.a]));
    for two in pixels.pixels().chunks(2) {
        let low = two.first().map_or(0, packed);
        let high = two.get(1).map_or(0, packed);
        hasher.write_u64(low | high << 32);
    }
    hasher.finish()
}

/// The key of a value that is not an object.
fn value_hash(value: &HostValue) -> u64 {
    let mut hasher = DefaultHasher::new();
    std::mem::discriminant(value).hash(&mut hasher);
    match value {
        HostValue::None | HostValue::Object(_) => {}
        HostValue::Bool(b) => b.hash(&mut hasher),
        HostValue::Int(i) => i.hash(&mut hasher),
        HostValue::Float(f) => f.to_bits().hash(&mut hasher),
        HostValue::Str(text) => text.hash(&mut hasher),
    }
    hasher.finish()
}

/// What a mesh, a material, a picture or a sound is made of.
fn resource_key(vm: &mut Vm, value: &HostValue, class: &str) -> u64 {
    let HostValue::Object(handle) = value else {
        return 0;
    };
    let value = vm.object_value(handle);
    if let Some(mesh) = vm.payload::<te_api::mesh::Mesh>(value) {
        return mesh.content_key();
    }
    if let Some(crate::mesh::Held(Some(material))) = vm.payload::<crate::mesh::Held>(value) {
        let look = format!(
            "{:?} {:?} {} {} {}",
            material.color(),
            material.emissive(),
            material.shading(),
            material.double_sided(),
            material.wireframe()
        );
        return hash_of((look, material.texture().as_ref().map(pixels_key)));
    }
    if let Some(image) = vm.payload::<te_api::image::Image>(value) {
        return pixels_key(image);
    }
    if let Some(crate::image::Sheet(Some(sheet))) = vm.payload::<crate::image::Sheet>(value) {
        return hash_of((pixels_key(sheet.image()), sheet.frame_size()));
    }
    if let Some(sound) = vm.payload::<te_api::audio::Sound>(value) {
        return hash_of(sound.path());
    }
    hash_of(class)
}

/// A number that stands for what a value is, alike for two runs of the same code. It runs no code
/// of the script.
pub(crate) fn key_of(vm: &mut Vm, value: &HostValue) -> u64 {
    key(vm, value, 0, &mut HashMap::new())
}

/// [`key_of`], remembering the keys of the objects whose contents it had to read.
fn key(vm: &mut Vm, value: &HostValue, depth: u32, memo: &mut HashMap<u64, u64>) -> u64 {
    if !matches!(value, HostValue::Object(_)) {
        return value_hash(value);
    }
    let id = vm.object_id(value).unwrap_or_default();
    if let Some(&known) = memo.get(&id) {
        return known;
    }
    let (kind, class) = kind_of(vm, value);
    // What holds itself is read once.
    memo.insert(id, hash_of(&class));
    let found = key_by_kind(vm, value, kind, class, depth, memo);
    if matches!(
        kind,
        Kind::Resource | Kind::List | Kind::Tuple | Kind::Dict | Kind::Set
    ) {
        memo.insert(id, found);
    } else {
        memo.remove(&id);
    }
    found
}

fn key_by_kind(
    vm: &mut Vm,
    value: &HostValue,
    kind: Kind,
    class: String,
    depth: u32,
    memo: &mut HashMap<u64, u64>,
) -> u64 {
    match kind {
        Kind::Plain => {
            let HostValue::Object(handle) = value else {
                return value_hash(value);
            };
            let object = vm.object_value(handle);
            let shared = ctx(vm).shared.clone();
            if let Some(vector) = vm.payload::<VecRef>(object) {
                return hash_of(format!("{:?}", vector.get(&shared).ok()));
            }
            if let Some(color) = vm.payload::<crate::math::ColorObject>(object) {
                return hash_of(format!("{:?}", color.0));
            }
            // The native values with a `repr` of their own, which runs nothing of the script.
            hash_of(vm.repr(value).ok())
        }
        Kind::Function | Kind::Method => hash_of((kind == Kind::Method, function_name(vm, value))),
        Kind::Class => hash_of(vm.class_info(value).map(|c| c.qualname)),
        // The member of an enumeration says which one it is.
        Kind::Instance => {
            let attributes = vm.instance_attributes(value).unwrap_or_default();
            match attributes.into_iter().find(|(name, _)| name == "_name_") {
                Some((_, HostValue::Str(name))) => hash_of((class, name)),
                _ => hash_of(class),
            }
        }
        Kind::Node | Kind::Signal | Kind::App | Kind::Other => hash_of(class),
        Kind::Resource => resource_key(vm, value, &class),
        Kind::List | Kind::Tuple | Kind::Set => {
            if depth >= DEPTH {
                return hash_of(class);
            }
            let items = vm.items(value).unwrap_or_default();
            let mut keys: Vec<u64> = items.iter().map(|i| key(vm, i, depth + 1, memo)).collect();
            if kind == Kind::Set {
                keys.sort_unstable();
            }
            hash_of((class, keys))
        }
        Kind::Dict => {
            if depth >= DEPTH {
                return hash_of(class);
            }
            let entries = vm.dict_entries(value).unwrap_or_default();
            let keys: Vec<(u64, u64)> = entries
                .iter()
                .map(|(k, v)| (key(vm, k, depth + 1, memo), key(vm, v, depth + 1, memo)))
                .collect();
            hash_of((class, keys))
        }
    }
}

/// `__name__` and the like: what the machine and the body set anew, not state of the program.
fn set_by_the_machine(name: &str) -> bool {
    name.len() > 4 && name.starts_with("__") && name.ends_with("__")
}

/// Takes the shape of values, each object looked into once.
#[derive(Default)]
struct Builder {
    seen: HashSet<u64>,
    /// The keys of the objects looked at: a picture is read once however often it is held.
    keys: HashMap<u64, u64>,
}

impl Builder {
    fn shape(&mut self, vm: &mut Vm, value: &HostValue, depth: u32) -> Shape {
        let (kind, class) = kind_of(vm, value);
        let id = vm.object_id(value);
        let mut shape = Shape {
            object: Ref::Strong(value.clone()),
            key: key(vm, value, 0, &mut self.keys),
            class,
            kind,
            repeat: false,
            parts: Vec::new(),
        };
        let Some(id) = id else {
            return shape;
        };
        if depth >= DEPTH {
            return shape;
        }
        if !self.seen.insert(id) {
            shape.repeat = true;
            return shape;
        }
        let parts: Vec<(Part, HostValue)> = match kind {
            Kind::Function => vm
                .closure_cells(value)
                .into_iter()
                .filter_map(|(name, _, content)| Some((Part::Cell(name), content?)))
                .collect(),
            Kind::Method => match vm.get_attr(value, "__self__") {
                Ok(receiver) => vec![(Part::Receiver, receiver)],
                Err(_) => Vec::new(),
            },
            // Only objects can be the counterpart of others: the numbers and strings in a
            // container are in its key.
            Kind::List | Kind::Tuple => vm
                .items(value)
                .unwrap_or_default()
                .into_iter()
                .enumerate()
                .filter(|(_, item)| matches!(item, HostValue::Object(_)))
                .map(|(at, item)| (Part::Item(at), item))
                .collect(),
            Kind::Dict => {
                let entries = vm.dict_entries(value).unwrap_or_default();
                entries
                    .into_iter()
                    .filter(|(_, v)| matches!(v, HostValue::Object(_)))
                    .map(|(k, v)| (Part::Entry(key_of(vm, &k)), v))
                    .collect()
            }
            Kind::Instance => vm
                .instance_attributes(value)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, v)| (Part::Attribute(name), v))
                .collect(),
            // The order of a set is not the same from one run to another: its objects are found
            // by what they are made of.
            Kind::Set => vm
                .items(value)
                .unwrap_or_default()
                .into_iter()
                .filter(|item| matches!(item, HostValue::Object(_)))
                .map(|item| (Part::Entry(slot(vm, item.clone()).key), item))
                .collect(),
            _ => Vec::new(),
        };
        if parts.len() > MOST_PARTS {
            return shape;
        }
        shape.parts = parts
            .into_iter()
            .map(|(part, value)| (part, self.shape(vm, &value, depth + 1)))
            .collect();
        shape
    }

    /// The globals of a module, but for those that the machine sets.
    fn globals(&mut self, vm: &mut Vm, module: ModuleId) -> Vec<(String, Shape)> {
        let globals = vm.globals(module);
        globals
            .into_iter()
            .filter(|(name, _)| !set_by_the_machine(name))
            .map(|(name, value)| {
                let shape = self.shape(vm, &value, 0);
                (name, shape)
            })
            .collect()
    }
}

/// A slot for one value, as it is now.
fn slot(vm: &mut Vm, value: HostValue) -> Slot {
    let (kind, class) = kind_of(vm, &value);
    let thing = matches!(
        kind,
        Kind::Node
            | Kind::Signal
            | Kind::App
            | Kind::Instance
            | Kind::List
            | Kind::Dict
            | Kind::Set
            | Kind::Other
    );
    let key = match kind {
        Kind::Instance => {
            let mut attributes: Vec<(String, u64)> = vm
                .instance_attributes(&value)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, value)| (name, key_of(vm, &value)))
                .collect();
            attributes.sort_unstable();
            hash_of((class, attributes))
        }
        Kind::Node => {
            let shared = ctx(vm).shared.clone();
            let name = node_id(vm, &value).map(|id| node::name(&shared, id));
            hash_of((class, name))
        }
        _ => key_of(vm, &value),
    };
    Slot {
        object: Ref::Strong(value),
        key,
        thing,
    }
}

/// What a callable, or a coroutine that has not started, is about.
fn slots(vm: &mut Vm, callable: &HostValue) -> Vec<Slot> {
    let values: Vec<HostValue> = match kind_of(vm, callable).0 {
        Kind::Method => vm.get_attr(callable, "__self__").into_iter().collect(),
        Kind::Function => {
            let mut values: Vec<HostValue> = vm
                .closure_cells(callable)
                .into_iter()
                .filter(|(name, ..)| name != "__class__")
                .filter_map(|(_, _, content)| content)
                .collect();
            if let Ok(defaults) = vm.get_attr(callable, "__defaults__")
                && matches!(defaults, HostValue::Object(_))
            {
                values.extend(vm.items(&defaults).unwrap_or_default());
            }
            values
        }
        Kind::Instance => vec![callable.clone()],
        _ => match vm.coroutine_locals(callable) {
            Some(locals) => locals,
            // A method of a list or of the like.
            None => vm.get_attr(callable, "__self__").into_iter().collect(),
        },
    };
    values.into_iter().map(|value| slot(vm, value)).collect()
}

/// The identifiers of every object that these shapes hold.
fn reach(vm: &mut Vm, shape: &Shape, found: &mut HashSet<u64>) {
    if let Some(value) = shape.object.get(vm)
        && let Some(id) = vm.object_id(&value)
    {
        found.insert(id);
    }
    for (_, part) in &shape.parts {
        reach(vm, part, found);
    }
}

/// As [`reach`], for all that a body made.
fn reach_all(vm: &mut Vm, globals: &[(String, Shape)], nodes: &[NodeShape]) -> HashSet<u64> {
    let mut found = HashSet::new();
    for (_, shape) in globals {
        reach(vm, shape, &mut found);
    }
    for node in nodes {
        if let Some(object) = node.object.get(vm) {
            found.extend(vm.object_id(&object));
        }
        for (_, shape) in &node.properties {
            reach(vm, shape, &mut found);
        }
        for (_, shape) in &node.attributes {
            reach(vm, shape, &mut found);
        }
    }
    found
}

/// The names of the properties of a node object that a script can set.
fn properties_of(vm: &mut Vm, object: &HostValue) -> Vec<&'static str> {
    let mut names = vm.settable_properties(object);
    names.retain(|name| !DERIVED.contains(name));
    names
}

fn node_id(vm: &mut Vm, object: &HostValue) -> Option<NodeId> {
    let HostValue::Object(handle) = object else {
        return None;
    };
    let value = vm.object_value(handle);
    vm.payload::<Rc<NodeHandle>>(value).map(|h| h.id())
}

/// The trees of the apps, parents before children.
fn nodes(vm: &mut Vm, builder: &mut Builder, apps: &[App]) -> Vec<NodeShape> {
    let shared = ctx(vm).shared.clone();
    let mut found: Vec<NodeShape> = Vec::new();
    for (app, made) in apps.iter().enumerate() {
        let Some(root) = made.root.get(vm) else {
            continue;
        };
        let mut pending: Vec<(HostValue, Option<usize>)> = vec![(root, None)];
        while let Some((object, parent)) = pending.pop() {
            let Some(id) = node_id(vm, &object) else {
                continue;
            };
            let at = found.len();
            let properties = properties_of(vm, &object)
                .into_iter()
                .filter_map(|name| {
                    let value = vm.get_attr(&object, name).ok()?;
                    Some((name, builder.shape(vm, &value, 1)))
                })
                .collect();
            let attributes = vm
                .instance_attributes(&object)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, value)| (name, builder.shape(vm, &value, 1)))
                .collect();
            found.push(NodeShape {
                id,
                class: vm.class_name(&object),
                name: node::name(&shared, id),
                parent,
                app,
                properties,
                attributes,
                groups: node::groups(&shared, id),
                content: node::content_key(&shared, id),
                object: Ref::Strong(object),
            });
            for child in node::child_ids(&shared, id).into_iter().rev() {
                let child = node::object(&shared, &mut TernHost::new(vm), child);
                if let Some(child) = child {
                    pending.push((crate::host::held(&child), Some(at)));
                }
            }
        }
    }
    found
}

/// What the main module's body has made, at the call that opens a window.
fn snapshot(
    vm: &mut Vm,
    run: u32,
    update: Option<HostValue>,
    draw: Option<HostValue>,
    args: &RunArgs,
    apps: &[App],
) -> Body {
    let ctx = ctx(vm);
    let main = state(&ctx).main;
    let mut builder = Builder::default();
    let globals = match main {
        Some(main) => builder.globals(vm, main),
        None => Vec::new(),
    };
    let nodes = nodes(vm, &mut builder, apps);
    Body {
        run,
        update: update.map(|f| builder.shape(vm, &f, 0)),
        draw: draw.map(|f| builder.shape(vm, &f, 0)),
        args: args.clone(),
        nodes,
        globals,
    }
}

/// Gives the main module its globals as the body left them, takes the shapes of the other
/// modules', and lets go of everything that was held.
fn keep_body(vm: &mut Vm, body: &mut Body) {
    let ctx = ctx(vm);
    let mut modules = std::mem::take(&mut state(&ctx).modules);
    let main = state(&ctx).main;
    for module in &mut modules {
        module.globals = if Some(module.id) == main {
            std::mem::take(&mut body.globals)
        } else {
            Builder::default().globals(vm, module.id)
        };
        for (_, shape) in &mut module.globals {
            shape.weaken(vm);
        }
    }
    state(&ctx).modules = modules;
    for shape in body.update.iter_mut().chain(&mut body.draw) {
        shape.weaken(vm);
    }
    for node in &mut body.nodes {
        weaken_node(vm, node);
    }
}

fn weaken_node(vm: &mut Vm, node: &mut NodeShape) {
    node.object.weaken(vm);
    for (_, shape) in &mut node.properties {
        shape.weaken(vm);
    }
    for (_, shape) in &mut node.attributes {
        shape.weaken(vm);
    }
}

/// Takes the shapes of the callables that were registered and lets go of what was held.
fn seal(vm: &mut Vm, registered: &mut Registered) {
    let callee = |vm: &mut Vm, shape: &mut Shape| {
        if let Some(value) = shape.object.get(vm) {
            *shape = Builder::default().shape(vm, &value, 0);
        }
        shape.weaken(vm);
    };
    let about = |vm: &mut Vm, of: &Ref| {
        let mut found = of.get(vm).map(|of| slots(vm, &of)).unwrap_or_default();
        for slot in &mut found {
            slot.object.weaken(vm);
        }
        found
    };
    for connection in &mut registered.connections {
        connection.slots = about(vm, &connection.function.object);
        callee(vm, &mut connection.function);
        connection.signal.weaken(vm);
    }
    for timer in &mut registered.timers {
        timer.slots = about(vm, &timer.callee.object);
        callee(vm, &mut timer.callee);
        timer.handle.weaken(vm);
    }
    for task in &mut registered.tasks {
        task.slots = about(vm, &task.coroutine);
        task.handle.weaken(vm);
        task.coroutine.weaken(vm);
    }
    if let Some((_, function)) = &mut registered.on_resize {
        callee(vm, function);
    }
    for app in &mut registered.apps {
        app.object.weaken(vm);
        app.root.weaken(vm);
    }
}

/// Learns of the modules that have been imported since it was last asked. One whose file is among
/// `changed` may have been edited since it was read, so it counts as edited.
fn sync(vm: &mut Vm, changed: &[PathBuf]) {
    let ctx = ctx(vm);
    if !state(&ctx).enabled {
        return;
    }
    for (id, _, shown) in vm.script_modules() {
        let known = state(&ctx).modules.iter().any(|m| m.id == id);
        if known || !shown.ends_with(".tern") {
            continue;
        }
        let file = real(Path::new(&shown));
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        let prints = tern_lang::parse(&source, &shown).map(|module| fingerprints(&module));
        let mut globals = Builder::default().globals(vm, id);
        for (_, shape) in &mut globals {
            shape.weaken(vm);
        }
        let mut prints = prints.unwrap_or_default();
        let source = if changed.contains(&file) {
            // What it runs may not be this: it is not known to be the same.
            prints.whole = 0;
            String::new()
        } else {
            source
        };
        state(&ctx).modules.push(Module {
            id,
            file,
            shown,
            source,
            prints,
            globals,
            broken: None,
        });
    }
}

/// The files to watch.
pub(crate) fn sources(vm: &mut Vm) -> Vec<PathBuf> {
    sync(vm, &[]);
    let ctx = ctx(vm);
    let state = state(&ctx);
    if !state.enabled {
        return Vec::new();
    }
    state
        .modules
        .iter()
        .map(|m| m.file.clone())
        .chain(state.main_file.clone())
        .chain(state.extra.iter().cloned())
        .collect()
}

// ----- Reloading -----

/// Applies the files that changed. `errored` says that an error is on screen.
pub(crate) fn poll(
    vm: &mut Vm,
    changes: &[Change],
    errored: bool,
) -> Option<Result<Reloaded, ScriptError>> {
    let ctx = ctx(vm);
    if !state(&ctx).enabled {
        return None;
    }
    let changed: Vec<PathBuf> = changes.iter().map(|c| real(&c.path)).collect();
    let script = |path: &PathBuf| path.extension().is_some_and(|e| e == "tern");
    // Nothing runs to be reloaded: the program failed before it opened a window.
    if state(&ctx).body.is_none() {
        return changed.iter().any(script).then(|| {
            Ok(Reloaded {
                restart: true,
                ..Reloaded::default()
            })
        });
    }
    sync(vm, &changed);
    let todo: Vec<ModuleId> = {
        let state = state(&ctx);
        let extra = state.extra.iter().any(|f| changed.contains(f));
        let touched = state.modules.iter().any(|m| changed.contains(&m.file));
        if !touched && !extra {
            return None;
        }
        state
            .modules
            .iter()
            // Those that are imported later are applied first, and the main one last.
            .rev()
            .filter(|m| {
                if m.broken.is_some() {
                    return true;
                }
                changed.contains(&m.file)
                    && (errored
                        || std::fs::read(&m.file).is_ok_and(|now| now != m.source.as_bytes()))
            })
            .map(|m| m.id)
            .collect()
    };
    if todo.is_empty() {
        return None;
    }
    let mut taken = state(&ctx).held.take().unwrap_or_default();
    let mut failure = None;
    for id in todo {
        let result = reload_module(vm, id);
        let mut state = state(&ctx);
        let Some(module) = state.modules.iter_mut().find(|m| m.id == id) else {
            continue;
        };
        match result {
            Ok(reloaded) => {
                module.broken = None;
                if let Some(reloaded) = reloaded {
                    taken.callbacks = reloaded.callbacks.or(taken.callbacks.take());
                    taken.args = reloaded.args.or(taken.args.take());
                }
            }
            Err((error, fatal)) => {
                module.broken = Some(error.clone());
                failure = Some(error);
                if fatal {
                    break;
                }
            }
        }
    }
    let mut state = state(&ctx);
    let still = state.modules.iter().find_map(|m| m.broken.clone());
    match failure.or(still) {
        Some(error) => {
            state.held = Some(taken);
            Some(Err(error))
        }
        None => {
            state.extra.clear();
            Some(Ok(taken))
        }
    }
}

/// Why a module could not be applied, and whether to stop there.
type Failed = (ScriptError, bool);

fn static_error(message: String, shown: &str, line: Option<u32>) -> ScriptError {
    ScriptError {
        message: message.clone(),
        traceback: message,
        frames: line
            .map(|line| ErrorFrame {
                file: shown.to_string(),
                line,
                function: "<module>".to_string(),
            })
            .into_iter()
            .collect(),
        class: ErrorClass::Error,
        raised: None,
        kind: None,
    }
}

/// Runs one module again. `None` when its file cannot be read now, as while it is being saved.
fn reload_module(vm: &mut Vm, id: ModuleId) -> Result<Option<Reloaded>, Failed> {
    let ctx = ctx(vm);
    let (file, shown, main) = {
        let state = state(&ctx);
        let Some(module) = state.modules.iter().find(|m| m.id == id) else {
            return Ok(None);
        };
        (
            module.file.clone(),
            module.shown.clone(),
            state.main == Some(id),
        )
    };
    let Ok(bytes) = std::fs::read(&file) else {
        return Ok(None);
    };
    let source = String::from_utf8(bytes).map_err(|e| {
        let at = e.utf8_error().valid_up_to();
        let report = format!("error: {shown} is not valid UTF-8 (byte {at})\n");
        (static_error(report, &shown, None), false)
    })?;
    let mistake = |errors: &[tern_lang::Diagnostic]| {
        let report: String = errors.iter().map(|e| e.render(&source)).collect();
        let line = errors.first().map(|e| e.line);
        (static_error(report, &shown, line), false)
    };
    let parsed = tern_lang::parse(&source, &shown).map_err(|errors| mistake(&errors))?;
    let program = vm
        .compile_body(id, &parsed)
        .map_err(|error| mistake(std::slice::from_ref(&*error)))?;
    let prints = fingerprints(&parsed);

    // Everything that there is now: what the body makes is what is not in it.
    let old_objects = vm.object_ids();
    let globals = vm.snapshot_globals(id);
    let now = vm.random_state().ok();
    let (first, target) = {
        let mut state = state(&ctx);
        state.generation += 1;
        state.recording = Some(Registered::default());
        let target = match &state.body {
            Some(body) if main => body.run,
            _ => u32::MAX,
        };
        state.replay = Some(Replay {
            old: Rc::new(old_objects.clone()),
            target,
            runs: 0,
            captured: None,
        });
        (state.random.clone(), target)
    };
    if let Some(first) = &first {
        let _ = vm.set_random_state(first);
    }
    ledger::begin(&ctx.shared, true);
    let ran = {
        let _deadline = ctx.watchdog.scope(3);
        vm.run_body(id, &program, &shown, &source)
    };
    drop(ledger::end(&ctx.shared));
    // What the body opened for writing and keeps was never a file it could write.
    vm.seal_discarded_files();
    if let Some(now) = &now {
        let _ = vm.set_random_state(now);
    }
    let (captured, recording) = {
        let mut state = state(&ctx);
        let replay = state.replay.take();
        (replay.and_then(|r| r.captured), state.recording.take())
    };
    let recording = recording.unwrap_or_default();
    let stopped = Interrupt::StopReload.code();
    match ran {
        Err(error) if error.class != tern_lang::ErrorClass::Interrupted(stopped) => {
            vm.restore_globals(&globals);
            discard(vm, &recording);
            let fatal = error.class != tern_lang::ErrorClass::Error;
            let error = engine_side(error);
            remember_files(&ctx, &error);
            return Err((error, fatal));
        }
        _ => {}
    }
    // Nothing has changed yet: what cannot be applied whole is not applied at all.
    if let Some(why) = refusal(vm, id, &globals) {
        vm.restore_globals(&globals);
        discard(vm, &recording);
        let report = format!(
            "reload: {shown} was not applied, and the program is as it was ({why}). Press F5 to \
             start it again with the change, or take the change back and save.\n"
        );
        return Err((static_error(report, &shown, None), false));
    }
    let mut merge = Merge::new(old_objects);
    // Only comments or layout changed: nothing that the body makes was edited, so the program keeps
    // all it has and only takes the code, for the lines of its errors to be those of the file.
    let same = state(&ctx)
        .modules
        .iter()
        .any(|m| m.id == id && m.prints.whole == prints.whole);
    if same {
        merge.code_only = true;
        merge.globals(vm, id, &globals, &prints);
        merge.apply(vm, &ctx);
        discard(vm, &recording);
        let applied = merge.finish(vm);
        if let Some(module) = state(&ctx).modules.iter_mut().find(|m| m.id == id) {
            module.source = source;
        }
        return match applied {
            Ok(()) => Ok(Some(Reloaded::default())),
            Err(error) => Err((error, false)),
        };
    }
    // A body that no longer reaches its window did not make its world again: nothing can be said
    // of what was edited, so only the code is taken.
    if main && captured.is_none() && target != u32::MAX {
        merge.code_only = true;
        merge.globals(vm, id, &globals, &prints);
        merge.apply(vm, &ctx);
        discard(vm, &recording);
        console::write_error(
            &ctx.shared,
            "reload: the program did not get to its te.run, so only its functions and classes \
             were applied (F5 starts it again)\n",
        );
        return match merge.finish(vm) {
            Ok(()) => Ok(Some(Reloaded::default())),
            Err(error) => Err((error, false)),
        };
    }
    let reloaded = if main {
        merge.main(vm, id, &globals, &prints, recording, captured)
    } else {
        merge.other(vm, id, &globals, &prints, recording)
    };
    let applied = merge.finish(vm);
    let mut state = state(&ctx);
    if let Some(module) = state.modules.iter_mut().find(|m| m.id == id) {
        module.source = source;
        module.prints = prints;
    }
    match applied {
        Ok(()) => Ok(Some(reloaded)),
        Err(error) => Err((error, false)),
    }
}

/// Why the classes that the new body wrote cannot take the place of those there are.
fn refusal(vm: &mut Vm, id: ModuleId, globals: &Globals) -> Option<String> {
    let ctx = ctx(vm);
    let shapes = state(&ctx)
        .modules
        .iter()
        .find(|m| m.id == id)
        .map(|m| m.globals.clone())
        .unwrap_or_default();
    for (name, new) in vm.globals(id) {
        let Some(info) = vm.class_info(&new) else {
            continue;
        };
        let live = vm.snapshot_value(globals, &name);
        let made = shapes.iter().find(|(n, _)| *n == name);
        let made = made.and_then(|(_, shape)| shape.object.get(vm));
        for old in made.into_iter().chain(live) {
            if vm
                .class_info(&old)
                .is_some_and(|o| o.qualname == info.qualname)
                && let Some(why) = vm.patch_refusal(&old, &new)
            {
                return Some(why);
            }
        }
    }
    None
}

/// The files that a missing module of an error would be, so that writing one tries again.
fn would_be(state: &Inner, error: &ScriptError) -> Vec<PathBuf> {
    let Some(root) = state.main_file.as_deref().and_then(Path::parent) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for rest in error.message.split("No module named '").skip(1) {
        let Some((name, _)) = rest.split_once('\'') else {
            continue;
        };
        let path = root.join(name.replace('.', "/"));
        found.push(path.with_extension("tern"));
        found.push(path.join("__init__.tern"));
    }
    found
}

/// Files that an error names and that are not modules yet, such as one that does not compile.
fn remember_files(ctx: &Ctx, error: &ScriptError) {
    let mut state = state(ctx);
    for file in would_be(&state, error) {
        if !state.extra.contains(&file) {
            state.extra.push(file);
        }
    }
    for frame in &error.frames {
        let file = real(Path::new(&frame.file));
        let known = state.modules.iter().any(|m| m.file == file);
        if !known && file.is_file() && !state.extra.contains(&file) {
            state.extra.push(file);
        }
    }
}

/// Forgets what a body that failed had made.
fn discard(vm: &mut Vm, recording: &Registered) {
    let ctx = ctx(vm);
    for task in &recording.tasks {
        if let Some(coroutine) = task.coroutine.get(vm) {
            let _ = vm.close(&coroutine);
        }
    }
    for made in &recording.apps {
        app::forget(&ctx.shared, made.id);
    }
}

// ----- Merging -----

/// A node to move once the new objects have given way to the old.
struct Move {
    node: HostValue,
    parent: HostValue,
}

/// What a reload has decided, to be done in order.
struct Merge {
    /// What there was before the body ran.
    old: HashSet<u64>,
    /// New objects and the old ones that take their places.
    pairs: Vec<(HostValue, HostValue)>,
    paired: HashMap<u64, u64>,
    /// Old signals that a new one gave way to.
    signals: HashSet<u64>,
    visited: HashSet<u64>,
    /// Nodes of the new run that stand where an old one did.
    hints: HashMap<u64, u64>,
    attributes: Vec<(HostValue, String, HostValue)>,
    cells: Vec<(HostValue, HostValue)>,
    groups: Vec<(NodeId, Vec<String>, Vec<String>)>,
    /// Maps to take from a new node into an old one.
    contents: Vec<(NodeId, NodeId)>,
    /// New nodes to put in the tree, old ones to move and to take out.
    additions: Vec<Move>,
    moves: Vec<Move>,
    removals: Vec<NodeId>,
    /// Lists that stay, with the one the body made this time and what it put in it before.
    lists: Vec<(Vec<HostValue>, HostValue, Vec<HostValue>)>,
    /// Nodes of this run that come into the running tree, and old ones that leave it.
    added: HashSet<u64>,
    removed: Vec<HostValue>,
    error: Option<ScriptError>,
    /// Data and names stay as they are; only functions and classes are taken.
    code_only: bool,
    /// What the console is told.
    notes: Vec<String>,
    /// Old objects that a new one already gives way to: one stands for no more than one.
    claimed: HashSet<u64>,
    /// What the new body put in globals whose statements were edited.
    edited: HashSet<u64>,
    /// The shape with its parts of each old object.
    full: HashMap<u64, Rc<Shape>>,
    /// What the old body and the new one hold in globals and nodes.
    reach_old: HashSet<u64>,
    reach_new: HashSet<u64>,
    /// Items of lists and dictionaries that follow an edit.
    items: Vec<(HostValue, HostValue, HostValue)>,
    /// Which old timer, task and connection each new one goes on as.
    timer_matches: Vec<Option<usize>>,
    task_matches: Vec<Option<usize>>,
    connection_matches: Vec<Option<usize>>,
    /// The handles of timers and tasks that a surviving name had, for the new ones that stand
    /// where they were made.
    handles: HashMap<u64, HostValue>,
    /// New nodes that a global holds itself.
    held: HashSet<u64>,
}

impl Merge {
    fn new(old: HashSet<u64>) -> Self {
        Merge {
            old,
            pairs: Vec::new(),
            paired: HashMap::new(),
            signals: HashSet::new(),
            visited: HashSet::new(),
            hints: HashMap::new(),
            attributes: Vec::new(),
            cells: Vec::new(),
            groups: Vec::new(),
            contents: Vec::new(),
            additions: Vec::new(),
            moves: Vec::new(),
            removals: Vec::new(),
            lists: Vec::new(),
            added: HashSet::new(),
            removed: Vec::new(),
            error: None,
            code_only: false,
            notes: Vec::new(),
            claimed: HashSet::new(),
            edited: HashSet::new(),
            full: HashMap::new(),
            reach_old: HashSet::new(),
            reach_new: HashSet::new(),
            items: Vec::new(),
            timer_matches: Vec::new(),
            task_matches: Vec::new(),
            connection_matches: Vec::new(),
            handles: HashMap::new(),
            held: HashSet::new(),
        }
    }

    /// Whether this run of the body made it.
    fn fresh(&self, vm: &mut Vm, value: &HostValue) -> bool {
        vm.object_id(value)
            .is_some_and(|id| !self.old.contains(&id))
    }

    /// Puts `old` wherever `new` is.
    fn pair(&mut self, vm: &mut Vm, new: &HostValue, old: &HostValue) {
        let (Some(from), Some(to)) = (vm.object_id(new), vm.object_id(old)) else {
            return;
        };
        if from == to || self.old.contains(&from) || self.paired.contains_key(&from) {
            return;
        }
        if vm.class_name(new) != vm.class_name(old)
            || self.claimed.contains(&to)
            || !vm.substitutable(new, old)
        {
            return;
        }
        self.claimed.insert(to);
        self.paired.insert(from, to);
        self.pairs.push((new.clone(), old.clone()));
        if crate::time::signal_born(vm, old).is_some() {
            self.signals.insert(to);
        }
    }

    /// Whether the body made this time something else than what `old` stands for.
    fn differs(&self, vm: &mut Vm, new: &HostValue, old: &Shape) -> bool {
        if key_of(vm, new) != old.key {
            return true;
        }
        // Another object of the same class that has a counterpart of its own.
        let paired = vm
            .object_id(new)
            .and_then(|id| self.paired.get(&id).copied());
        let counterpart = old.object.get(vm).and_then(|o| vm.object_id(&o));
        paired.is_some() && counterpart.is_some() && paired != counterpart
    }

    /// The shape with its parts of what `shape` stands for, when this one has none because the
    /// object was looked into elsewhere.
    fn whole(&self, vm: &mut Vm, shape: &Shape) -> Option<Rc<Shape>> {
        if !shape.repeat {
            return None;
        }
        let id = shape.object.get(vm).and_then(|o| vm.object_id(&o))?;
        self.full.get(&id).cloned()
    }

    /// Whether `new` was made from something else than what `old` stands for.
    fn made_differently(&self, vm: &mut Vm, new: &HostValue, old: &Shape) -> bool {
        match old.kind {
            Kind::Instance => {
                let mut now: Vec<(String, u64)> = vm
                    .instance_attributes(new)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, value)| (name, key_of(vm, &value)))
                    .collect();
                let mut had: Vec<(String, u64)> = old
                    .parts
                    .iter()
                    .filter_map(|(part, shape)| match part {
                        Part::Attribute(name) => Some((name.clone(), shape.key)),
                        _ => None,
                    })
                    .collect();
                now.sort_unstable();
                had.sort_unstable();
                now != had
            }
            Kind::Function => {
                let cells = vm.closure_cells(new);
                cells.into_iter().any(|(name, _, content)| {
                    let had = old.part(&Part::Cell(name)).map(|shape| shape.key);
                    content.is_some_and(|c| had.is_some_and(|had| key_of(vm, &c) != had))
                })
            }
            Kind::Node => false,
            _ => key_of(vm, new) != old.key,
        }
    }

    /// `new` was made where the body made `old` before: the old one goes on in its place, and takes
    /// from the new one what was edited. True when it must not: `new` is what an edited statement
    /// made, and takes the place of `old` wherever the program still has what the body put there.
    fn reconcile(&mut self, vm: &mut Vm, new: &HostValue, old: &Shape) -> bool {
        if !self.fresh(vm, new) {
            return false;
        }
        let Some(target) = old.object.get(vm) else {
            return false;
        };
        let (kind, class) = kind_of(vm, new);
        if kind != old.kind || class != old.class {
            return false;
        }
        let Some(id) = vm.object_id(new) else {
            return false;
        };
        // Seen already, and not something that an edit made, which every reference follows.
        if self.visited.contains(&id) && !self.edited.contains(&id) {
            return false;
        }
        let full = self.whole(vm, old);
        let old = full.as_deref().unwrap_or(old);
        if is_handle(vm, new) {
            self.handles.insert(id, target);
            return false;
        }
        if self.edited.contains(&id) && self.made_differently(vm, new, old) {
            return true;
        }
        if !self.visited.insert(id) {
            return false;
        }
        match kind {
            Kind::Function => self.adopt(vm, &target, new, old),
            Kind::Method => {
                if let (Ok(receiver), Some(part)) =
                    (vm.get_attr(new, "__self__"), old.part(&Part::Receiver))
                {
                    self.reconcile(vm, &receiver, part);
                }
                // What a body makes and no other object stands for is gone with that run, and
                // the next reload would not know the old one.
                // Only when their code is that of one function: that of a class that was patched.
                let code = |vm: &mut Vm, method| {
                    let function = vm.function_of(method)?;
                    vm.object_id(&function)
                };
                if let (Some(a), Some(b)) = (code(vm, new), code(vm, &target))
                    && (a == b || self.paired.get(&a) == Some(&b))
                {
                    self.pair(vm, new, &target);
                }
            }
            Kind::Signal | Kind::App => self.pair(vm, new, &target),
            Kind::Node => {
                if let Some(to) = vm.object_id(&target) {
                    self.hints.insert(id, to);
                }
            }
            Kind::Instance => {
                if key_of(vm, new) != old.key {
                    return false;
                }
                self.pair(vm, new, &target);
                self.class_signals(vm, new, &target);
                let parts: Vec<(&str, &Shape)> = old
                    .parts
                    .iter()
                    .filter_map(|(part, shape)| match part {
                        Part::Attribute(name) => Some((name.as_str(), shape)),
                        _ => None,
                    })
                    .collect();
                self.merge_attributes(vm, new, &target, &parts);
            }
            Kind::List | Kind::Tuple => {
                if kind == Kind::List {
                    self.pair(vm, new, &target);
                    let had = (0..old.parts.len())
                        .filter_map(|at| old.parts[at].1.object.get(vm))
                        .collect();
                    // What the body put in it, before the old list takes the place of this one.
                    let made = vm.items(new).unwrap_or_default();
                    self.lists.push((made, target.clone(), had));
                }
                let now = vm.items(&target).unwrap_or_default();
                let mut follows = false;
                let items = vm.items(new).unwrap_or_default();
                let places = self.places(vm, &items, old);
                for (item, place) in items.iter().zip(places) {
                    let Some((at, part)) = place.and_then(|at| {
                        let part = old.part(&Part::Item(at))?;
                        Some((at, part))
                    }) else {
                        continue;
                    };
                    if !self.reconcile(vm, item, part) {
                        continue;
                    }
                    follows = true;
                    let Some(had) = part.object.get(vm) else {
                        continue;
                    };
                    let there = now.get(at).is_some_and(|o| vm.identical(o, &had));
                    let found = match there {
                        true => Some(at),
                        false => now.iter().position(|o| vm.identical(o, &had)),
                    };
                    if kind == Kind::List
                        && let Some(found) = found
                    {
                        let key = HostValue::Int(found as i64);
                        self.items.push((target.clone(), key, item.clone()));
                    }
                }
                // A tuple cannot be changed: it follows as a whole.
                if kind == Kind::Tuple {
                    if !follows && key_of(vm, new) == old.key {
                        self.pair(vm, new, &target);
                    }
                    return follows;
                }
            }
            Kind::Dict => {
                self.pair(vm, new, &target);
                let now = vm.dict_entries(&target).unwrap_or_default();
                for (k, v) in vm.dict_entries(new).unwrap_or_default() {
                    let at = key_of(vm, &k);
                    let Some(part) = old.part(&Part::Entry(at)) else {
                        continue;
                    };
                    if !self.reconcile(vm, &v, part) {
                        continue;
                    }
                    let Some(had) = part.object.get(vm) else {
                        continue;
                    };
                    let live = now
                        .iter()
                        .any(|(key, value)| key_of(vm, key) == at && vm.identical(value, &had));
                    if live {
                        self.items.push((target.clone(), k, v));
                    }
                }
            }
            Kind::Set => {
                self.pair(vm, new, &target);
                for item in vm.items(new).unwrap_or_default() {
                    let made = Part::Entry(slot(vm, item.clone()).key);
                    if let Some(part) = old.part(&made) {
                        self.reconcile(vm, &item, part);
                    }
                }
            }
            Kind::Resource => {
                if key_of(vm, new) == old.key {
                    self.pair(vm, new, &target);
                }
            }
            Kind::Class => {
                let qualnames = (vm.class_info(&target), vm.class_info(new));
                if let (Some(a), Some(b)) = qualnames
                    && a.qualname == b.qualname
                {
                    match vm.patch_class(&target, new, &[], &[]) {
                        Ok(patched) => {
                            for (new, old) in patched {
                                self.pair(vm, &new, &old);
                            }
                        }
                        Err(error) => tracing::warn!("{}", error.message),
                    }
                }
            }
            // Such as a queue that a timer takes from.
            Kind::Other => self.pair(vm, new, &target),
            Kind::Plain => {}
        }
        false
    }

    /// Which item of the old list or tuple each new one is: one made of the same, else the one in
    /// its place, unless it is another by its `name` or items were put in or taken out.
    fn places(&mut self, vm: &mut Vm, items: &[HostValue], old: &Shape) -> Vec<Option<usize>> {
        let had: Vec<(usize, Shape)> = old
            .parts
            .iter()
            .filter_map(|(part, shape)| match part {
                Part::Item(at) => {
                    let full = self.whole(vm, shape);
                    Some((*at, full.as_deref().unwrap_or(shape).clone()))
                }
                _ => None,
            })
            .collect();
        let most = had.iter().map(|(at, _)| at + 1).max().unwrap_or(0);
        let same_length = most == items.len();
        let instances = items.iter().any(|item| is_script_instance(vm, item));
        if !instances {
            return (0..items.len()).map(Some).collect();
        }
        let mut found = vec![None; items.len()];
        let mut taken = HashSet::new();
        for in_place in [true, false] {
            for (at, item) in items.iter().enumerate() {
                if found[at].is_some() {
                    continue;
                }
                let alike = had.iter().find(|(j, shape)| {
                    (!in_place || *j == at)
                        && !taken.contains(j)
                        && shape.kind == Kind::Instance
                        && !self.made_differently(vm, item, shape)
                });
                if let Some((j, _)) = alike {
                    found[at] = Some(*j);
                    taken.insert(*j);
                }
            }
        }
        for (at, item) in items.iter().enumerate() {
            if found[at].is_some() || taken.contains(&at) {
                continue;
            }
            let Some((_, shape)) = had.iter().find(|(j, _)| *j == at) else {
                continue;
            };
            // One that an edited statement made is followed by the references to the old one.
            let written = vm
                .object_id(item)
                .is_some_and(|id| self.edited.contains(&id));
            let name = shape.part(&Part::Attribute("name".to_string()));
            let other = !written
                && match name {
                    Some(name) => vm
                        .instance_attributes(item)
                        .unwrap_or_default()
                        .into_iter()
                        .any(|(n, value)| n == "name" && key_of(vm, &value) != name.key),
                    None => !same_length && shape.kind == Kind::Instance,
                };
            if !other {
                found[at] = Some(at);
                taken.insert(at);
            }
        }
        found
    }

    /// [`Merge::reconcile`] for a reference that `live` says the program still has.
    fn follows(&mut self, vm: &mut Vm, new: &HostValue, old: &Shape, live: &HostValue) -> bool {
        self.reconcile(vm, new, old)
            && old
                .object
                .get(vm)
                .is_some_and(|had| vm.identical(&had, live))
    }

    /// Puts the code of the function `new` into `target`, which goes on with its variables.
    fn adopt(&mut self, vm: &mut Vm, target: &HostValue, new: &HostValue, old: &Shape) {
        if function_name(vm, target) != function_name(vm, new) {
            return;
        }
        // Code goes into one function from one other.
        if vm
            .object_id(target)
            .is_some_and(|id| self.claimed.contains(&id))
        {
            return;
        }
        let before = vm.closure_cells(target);
        let after = vm.closure_cells(new);
        if !vm.adopt_code(target, new) {
            return;
        }
        self.pair(vm, new, target);
        for (name, cell, content) in after {
            let Some((_, kept, now)) = before.iter().find(|(n, ..)| *n == name) else {
                continue;
            };
            if name == "__class__" {
                continue;
            }
            self.pair(vm, &cell, kept);
            if self.code_only {
                continue;
            }
            let Some(content) = content else {
                continue;
            };
            match old.part(&Part::Cell(name)) {
                Some(part) => {
                    if self.fresh_or_plain(vm, &content) && self.differs(vm, &content, part) {
                        // The body gives the variable something else than it did: it was edited.
                        self.cells.push((kept.clone(), content));
                    } else if let Some(now) = now
                        && self.follows(vm, &content, part, now)
                    {
                        self.cells.push((kept.clone(), content));
                    } else {
                        self.reconcile(vm, &content, part);
                    }
                }
                None => {
                    if let Some(now) = now {
                        let shape = Builder::default().shape(vm, now, 0);
                        self.reconcile(vm, &content, &shape);
                    }
                }
            }
        }
    }

    fn fresh_or_plain(&self, vm: &mut Vm, value: &HostValue) -> bool {
        !matches!(value, HostValue::Object(_)) || self.fresh(vm, value)
    }

    /// Gives `target` the attributes of `new` that the body made differently from `before`.
    fn merge_attributes(
        &mut self,
        vm: &mut Vm,
        new: &HostValue,
        target: &HostValue,
        before: &[(&str, &Shape)],
    ) {
        let had = vm.instance_attributes(target).unwrap_or_default();
        for (name, value) in vm.instance_attributes(new).unwrap_or_default() {
            match before.iter().find(|(n, _)| *n == name) {
                Some((_, shape)) => {
                    if self.differs(vm, &value, shape) {
                        self.attributes.push((target.clone(), name, value));
                    } else if let Some((_, live)) = had.iter().find(|(n, _)| *n == name)
                        && self.follows(vm, &value, shape, live)
                    {
                        self.attributes.push((target.clone(), name, value));
                    } else {
                        self.reconcile(vm, &value, shape);
                    }
                }
                // A field that the class did not have.
                None => {
                    if !had.iter().any(|(n, _)| *n == name) {
                        self.attributes.push((target.clone(), name, value));
                    }
                }
            }
        }
    }

    /// Pairs the signals that each object of a class has of its own.
    fn class_signals(&mut self, vm: &mut Vm, new: &HostValue, target: &HostValue) {
        let mut names: Vec<String> = Vec::new();
        if is::<Rc<NodeHandle>>(vm, new) {
            names.extend(NODE_SIGNALS.map(str::to_string));
        }
        let mut class = vm.get_attr(new, "__class__").ok();
        while let Some(at) = class {
            let Some(attributes) = vm.class_attributes(&at) else {
                break;
            };
            for (name, value) in attributes {
                if crate::time::signal_born(vm, &value).is_some() {
                    names.push(name);
                }
            }
            class = vm.class_info(&at).and_then(|info| info.base);
        }
        for name in names {
            let (a, b) = (vm.get_attr(new, &name), vm.get_attr(target, &name));
            if let (Ok(a), Ok(b)) = (a, b)
                && crate::time::signal_born(vm, &a).is_some()
                && crate::time::signal_born(vm, &b).is_some()
            {
                self.pair(vm, &a, &b);
            }
        }
    }

    /// Notes where the parts of each old object are.
    fn index(&mut self, vm: &mut Vm, shape: &Shape) {
        if !shape.repeat
            && !shape.parts.is_empty()
            && let Some(value) = shape.object.get(vm)
            && let Some(id) = vm.object_id(&value)
        {
            self.full
                .entry(id)
                .or_insert_with(|| Rc::new(shape.clone()));
        }
        for (_, part) in &shape.parts {
            self.index(vm, part);
        }
    }

    /// The globals of a module: keeps or takes back each one.
    fn globals(&mut self, vm: &mut Vm, id: ModuleId, globals: &Globals, prints: &Fingerprints) {
        let ctx = ctx(vm);
        let (before, shapes) = {
            let state = state(&ctx);
            match state.modules.iter().find(|m| m.id == id) {
                Some(module) => (module.prints.clone(), module.globals.clone()),
                None => return,
            }
        };
        for (_, shape) in &shapes {
            self.index(vm, shape);
        }
        // What the edited statements made, before anything is paired.
        let mut edited = Builder::default();
        for (name, new) in vm.globals(id) {
            let written = before.names.get(&name) != prints.names.get(&name);
            let code = prints.functions.contains_key(&name) || prints.classes.contains_key(&name);
            if written && !code && !set_by_the_machine(&name) {
                let shape = edited.shape(vm, &new, 0);
                reach(vm, &shape, &mut self.edited);
            }
        }
        for (name, new) in vm.globals(id) {
            if set_by_the_machine(&name) {
                continue;
            }
            self.held.extend(vm.object_id(&new));
            let Some(old) = vm.snapshot_value(globals, &name) else {
                continue;
            };
            if vm.identical(&old, &new) {
                continue;
            }
            let shape = shapes.iter().find(|(n, _)| *n == name).map(|(_, s)| s);
            let same_source = before.names.get(&name) == prints.names.get(&name);
            let ((was, _), (is, _)) = (kind_of(vm, &old), kind_of(vm, &new));
            let fresh = self.fresh(vm, &new);
            // What the body made the last time: the code goes into that, whatever the program has
            // put in the global since.
            let made = shape.and_then(|shape| shape.object.get(vm));
            let defined = prints.functions.contains_key(&name);
            // A function that an edited statement made otherwise, such as `make(2)` for `make(1)`,
            // is not taken for the one that another global has.
            let other = !defined
                && is == Kind::Function
                && vm
                    .object_id(&new)
                    .is_some_and(|id| self.edited.contains(&id))
                && shape.is_some_and(|shape| {
                    let full = self.whole(vm, shape);
                    self.made_differently(vm, &new, full.as_deref().unwrap_or(shape))
                });
            if was == Kind::Class && is == Kind::Class && fresh {
                let made = made.clone().unwrap_or_else(|| old.clone());
                if self.patch(vm, &made, &new, &before, prints) {
                    vm.restore_global(globals, &name);
                    continue;
                }
            } else if is == Kind::Function && fresh && !other && (same_source || defined) {
                let named = function_name(vm, &new);
                let target = match made.clone() {
                    Some(made) if function_name(vm, &made) == named => Some(made),
                    // A `def` whose function is gone: the one of its name that is there.
                    _ => (defined && was == Kind::Function && function_name(vm, &old) == named)
                        .then(|| old.clone()),
                };
                if let Some(target) = target {
                    let shape = shape.map(|shape| {
                        let full = self.whole(vm, shape);
                        full.as_deref().unwrap_or(shape).clone()
                    });
                    let mut shape = shape.unwrap_or_default();
                    shape.object = Ref::Strong(target.clone());
                    self.visited.extend(vm.object_id(&new));
                    self.adopt(vm, &target, &new, &shape);
                    vm.restore_global(globals, &name);
                    continue;
                }
            }
            if self.code_only {
                vm.restore_global(globals, &name);
                continue;
            }
            if matches!(was, Kind::Signal | Kind::App) && was == is {
                vm.restore_global(globals, &name);
                self.pair(vm, &new, &old);
                continue;
            }
            // A file that the body opened while it ran again cannot be written: the one that the
            // program has goes on.
            if vm.is_sealed_file(&new) {
                vm.restore_global(globals, &name);
                if !same_source {
                    self.notes.push(format!(
                        "reload: `{name}` keeps the file that is open; F5 opens the new one"
                    ));
                }
                continue;
            }
            let remade = is_resource(vm, &new, 0)
                && shape.is_some_and(|shape| key_of(vm, &new) != shape.key);
            if !same_source || remade {
                continue;
            }
            match shape {
                Some(shape) if shape.object.get(vm).is_some() => {
                    if !self.follows(vm, &new, shape, &old) {
                        vm.restore_global(globals, &name);
                        self.reconcile(vm, &new, shape);
                    }
                }
                // What the body made then is gone: what is there now takes its place.
                _ => {
                    vm.restore_global(globals, &name);
                    let object =
                        matches!(is, Kind::Instance | Kind::List | Kind::Dict | Kind::Other);
                    if was == is && object && !is_handle(vm, &new) {
                        self.pair(vm, &new, &old);
                    }
                }
            }
        }
        if self.code_only {
            return;
        }
        let gone = before
            .names
            .keys()
            .filter(|name| !prints.names.contains_key(*name));
        for name in gone {
            vm.delete_global(id, name);
        }
    }

    /// Makes the class `old` what `new` is; false when it cannot be.
    fn patch(
        &mut self,
        vm: &mut Vm,
        old: &HostValue,
        new: &HostValue,
        before: &Fingerprints,
        after: &Fingerprints,
    ) -> bool {
        let (Some(a), Some(b)) = (vm.class_info(old), vm.class_info(new)) else {
            return false;
        };
        if a.qualname != b.qualname {
            return false;
        }
        let (keep, remove) = attributes_of(before, after, &a.qualname);
        let keep: Vec<&str> = keep.iter().map(String::as_str).collect();
        let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
        match vm.patch_class(old, new, &keep, &remove) {
            Ok(patched) => {
                for (new, old) in patched {
                    self.pair(vm, &new, &old);
                }
                true
            }
            Err(error) => {
                tracing::warn!("{}: what was made of the old class keeps it", error.message);
                false
            }
        }
    }

    // ----- Nodes -----

    /// Which old node each new one is.
    fn match_nodes(
        &mut self,
        vm: &mut Vm,
        old: &[NodeShape],
        new: &[NodeShape],
    ) -> Vec<Option<usize>> {
        let old_ids: Vec<Option<u64>> = old
            .iter()
            .map(|n| n.object.get(vm).and_then(|o| vm.object_id(&o)))
            .collect();
        let new_ids: Vec<Option<u64>> = new
            .iter()
            .map(|n| n.object.get(vm).and_then(|o| vm.object_id(&o)))
            .collect();
        let mut matched: Vec<Option<usize>> = vec![None; new.len()];
        let mut taken = vec![false; old.len()];
        // The roots, app by app.
        for (n, node) in new.iter().enumerate() {
            if node.parent.is_none()
                && let Some(o) = old
                    .iter()
                    .position(|o| o.parent.is_none() && o.app == node.app)
            {
                (matched[n], taken[o]) = (Some(o), true);
            }
        }
        let alike = |a: &NodeShape, b: &NodeShape| {
            let same = |x: &[(&str, u64)], y: &[(&str, u64)]| x == y;
            let properties = |n: &NodeShape| -> Vec<(&'static str, u64)> {
                n.properties.iter().map(|(p, s)| (*p, s.key)).collect()
            };
            let attributes = |n: &NodeShape| -> Vec<(String, u64)> {
                n.attributes
                    .iter()
                    .map(|(a, s)| (a.clone(), s.key))
                    .collect()
            };
            a.content == b.content
                && same(&properties(a), &properties(b))
                && attributes(a) == attributes(b)
        };
        // What a variable or a place in a list says, as long as the name agrees.
        let hints: Vec<Option<usize>> = new_ids
            .iter()
            .enumerate()
            .map(|(n, id)| {
                let to = id.and_then(|id| self.hints.get(&id).copied())?;
                let o = old_ids.iter().position(|&id| id == Some(to))?;
                (old[o].class == new[n].class).then_some(o)
            })
            .collect();
        for n in 0..new.len() {
            if matched[n].is_none()
                && let Some(o) = hints[n]
                && !taken[o]
                && old[o].name == new[n].name
                && alike(&old[o], &new[n])
            {
                (matched[n], taken[o]) = (Some(o), true);
            }
        }
        // From the surest to the least.
        for (properties, parent) in [(true, true), (true, false), (false, true), (false, false)] {
            for n in 0..new.len() {
                if matched[n].is_some() {
                    continue;
                }
                let above = new[n].parent.and_then(|p| matched[p]);
                let fits = |o: usize, candidate: &NodeShape, taken: &[bool]| {
                    !taken[o]
                        && candidate.parent.is_some()
                        && candidate.class == new[n].class
                        && candidate.name == new[n].name
                        && (!properties || alike(candidate, &new[n]))
                        && (!parent || (above.is_some() && candidate.parent == above))
                };
                let found = hints[n]
                    .filter(|&o| fits(o, &old[o], &taken))
                    .or_else(|| (0..old.len()).find(|&o| fits(o, &old[o], &taken)));
                if let Some(o) = found {
                    (matched[n], taken[o]) = (Some(o), true);
                }
            }
        }
        // One that a global holds itself and was renamed.
        for n in 0..new.len() {
            if matched[n].is_none()
                && let Some(o) = hints[n]
                && !taken[o]
                && new_ids[n].is_some_and(|id| self.held.contains(&id))
            {
                (matched[n], taken[o]) = (Some(o), true);
            }
        }
        matched
    }

    /// Brings the trees of the running apps up to what the body made this time.
    fn tree(&mut self, vm: &mut Vm, old: &[NodeShape], new: &[NodeShape]) {
        let shared = ctx(vm).shared.clone();
        for node in old {
            for (_, shape) in node.properties.iter() {
                self.index(vm, shape);
            }
            for (_, shape) in &node.attributes {
                self.index(vm, shape);
            }
        }
        let matched = self.match_nodes(vm, old, new);
        let targets: Vec<Option<HostValue>> = matched
            .iter()
            .map(|o| o.and_then(|o| old[o].object.get(vm)))
            .collect();
        for (n, target) in targets.iter().enumerate() {
            if let (Some(target), Some(object)) = (target, new[n].object.get(vm)) {
                self.pair(vm, &object, target);
                self.class_signals(vm, &object, target);
                self.visited.extend(vm.object_id(&object));
            }
        }
        for (n, target) in targets.iter().enumerate() {
            let (Some(target), Some(o), Some(object)) = (target, matched[n], new[n].object.get(vm))
            else {
                continue;
            };
            let before = &old[o];
            for (name, _) in &new[n].properties {
                let Ok(value) = vm.get_attr(&object, name) else {
                    continue;
                };
                let Some((_, shape)) = before.properties.iter().find(|(p, _)| p == name) else {
                    continue;
                };
                let live = vm.get_attr(target, name).ok();
                if self.differs(vm, &value, shape)
                    || live.is_some_and(|live| self.follows(vm, &value, shape, &live))
                {
                    self.attributes
                        .push((target.clone(), name.to_string(), value));
                }
            }
            let attributes: Vec<(&str, &Shape)> = before
                .attributes
                .iter()
                .map(|(name, shape)| (name.as_str(), shape))
                .collect();
            self.merge_attributes(vm, &object, target, &attributes);
            if let Some(id) = node_id(vm, target) {
                if new[n].content != before.content {
                    self.contents.push((new[n].id, id));
                }
                self.groups
                    .push((id, before.groups.clone(), new[n].groups.clone()));
            }
        }
        // New nodes leave the tree of this run before they give way to the old ones or move into
        // the running tree.
        for (n, node) in new.iter().enumerate() {
            let Some(parent) = node.parent else {
                continue;
            };
            if matched[n].is_some() || matched[parent].is_some() {
                let removed =
                    node::remove(&shared, &mut TernHost::new(vm), new[parent].id, node.id);
                if let Err(error) = removed {
                    tracing::warn!("reload: {error}");
                }
            }
        }
        for (n, node) in new.iter().enumerate() {
            let Some(parent) = node.parent else {
                continue;
            };
            // Where its parent is now: the old node, or the new one that comes in.
            let above = match matched[parent] {
                Some(_) => targets[parent].clone(),
                None => new[parent].object.get(vm),
            };
            let Some(above) = above else {
                continue;
            };
            match matched[n] {
                None => {
                    if matched[parent].is_some()
                        && let Some(object) = node.object.get(vm)
                    {
                        self.additions.push(Move {
                            node: object,
                            parent: above,
                        });
                    }
                }
                Some(o) => {
                    if matched[parent] != old[o].parent
                        && let Some(target) = &targets[n]
                    {
                        self.moves.push(Move {
                            node: target.clone(),
                            parent: above,
                        });
                    }
                }
            }
        }
        // Parents come before their children: a new node comes in if its parent is an old one
        // or comes in too.
        let mut coming = vec![false; new.len()];
        for (n, node) in new.iter().enumerate() {
            coming[n] = matched[n].is_none()
                && node
                    .parent
                    .is_some_and(|p| coming[p] || targets[p].is_some());
            if coming[n]
                && let Some(object) = node.object.get(vm)
            {
                self.added.extend(vm.object_id(&object));
            }
        }
        for (o, node) in old.iter().enumerate() {
            if node.parent.is_some()
                && !matched.contains(&Some(o))
                && let Some(object) = node.object.get(vm)
                && let Some(id) = node_id(vm, &object)
            {
                self.removals.push(id);
                self.removed.push(object);
            }
        }
    }

    // ----- The main module -----

    fn main(
        &mut self,
        vm: &mut Vm,
        id: ModuleId,
        globals: &Globals,
        prints: &Fingerprints,
        mut recording: Registered,
        captured: Option<Captured>,
    ) -> Reloaded {
        let ctx = ctx(vm);
        self.globals(vm, id, globals, prints);
        let (body, mut applied, before) = {
            let state = state(&ctx);
            let prints = state.modules.iter().find(|m| m.id == id);
            (
                state.body.clone().unwrap_or_default(),
                state.applied.clone(),
                prints.map(|m| m.prints.clone()).unwrap_or_default(),
            )
        };
        let mut reloaded = Reloaded::default();
        // The apps of this run give way to those that there are, in the order they were made.
        let mine = applied.apps.iter().filter(|a| a.module == Some(id));
        let mine: Vec<App> = mine.cloned().collect();
        let remade = recording.apps.iter().filter(|a| a.module == Some(id));
        let mut args_changed = None;
        for (old, new) in mine.iter().zip(remade) {
            if let (Some(a), Some(b)) = (old.object.get(vm), new.object.get(vm)) {
                self.pair(vm, &b, &a);
                if let (Some(a), Some(b)) = (old.root.get(vm), new.root.get(vm)) {
                    self.pair(vm, &b, &a);
                }
                app::forget(&ctx.shared, new.id);
            }
            if old.args != new.args {
                args_changed = Some(new.args.clone());
                if let Some(kept) = applied.apps.iter_mut().find(|a| a.id == old.id) {
                    kept.args = new.args.clone();
                }
            }
        }
        let kept = state(&ctx)
            .modules
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.globals.clone());
        self.reach_old = reach_all(vm, &kept.unwrap_or_default(), &body.nodes);
        self.reach_new = match &captured {
            Some(captured) => reach_all(vm, &captured.body.globals, &captured.body.nodes),
            None => HashSet::new(),
        };
        let mut next = None;
        if let Some(captured) = captured {
            let Captured {
                update,
                draw,
                body: new,
            } = captured;
            self.tree(vm, &body.nodes, &new.nodes);
            for (function, shape) in [(&update, &body.update), (&draw, &body.draw)] {
                if let (Some(function), Some(shape)) = (function, shape) {
                    self.reconcile(vm, function, shape);
                }
            }
            let callbacks = update.is_some() || draw.is_some();
            if callbacks || body.update.is_some() || body.draw.is_some() {
                reloaded.callbacks = Some(Callbacks {
                    update: update.map(Obj::new),
                    draw: draw.map(Obj::new),
                });
            }
            if new.args != body.args {
                args_changed = Some(new.args.clone());
            }
            next = Some(new);
        }
        self.callables(vm, id, &applied, &mut recording);
        reloaded.args = args_changed;
        self.apply(vm, &ctx);
        self.registrations(vm, id, &mut applied, &mut recording, &before, prints);
        // What the next reload compares with: what the body made this time.
        state(&ctx).applied = applied;
        if let Some(mut next) = next {
            let at = state(&ctx).modules.iter().position(|m| m.id == id);
            if let Some(at) = at {
                let mut shapes = std::mem::take(&mut next.globals);
                for (_, shape) in &mut shapes {
                    shape.weaken(vm);
                }
                state(&ctx).modules[at].globals = shapes;
            }
            for shape in next.update.iter_mut().chain(&mut next.draw) {
                shape.weaken(vm);
            }
            for node in &mut next.nodes {
                if let Some(object) = node.object.get(vm)
                    && let Some(id) = node_id(vm, &object)
                {
                    node.id = id;
                }
                weaken_node(vm, node);
            }
            state(&ctx).body = Some(next);
        }
        reloaded
    }

    /// A module that the program imports: its globals, and what its body registers that it did not.
    fn other(
        &mut self,
        vm: &mut Vm,
        id: ModuleId,
        globals: &Globals,
        prints: &Fingerprints,
        mut recording: Registered,
    ) -> Reloaded {
        let ctx = ctx(vm);
        self.globals(vm, id, globals, prints);
        let before = state(&ctx)
            .modules
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.prints.clone())
            .unwrap_or_default();
        let registered = state(&ctx).applied.clone();
        for task in &registered.tasks {
            let edited = before.functions.get(&task.name) != prints.functions.get(&task.name);
            if task.module != Some(id) && before.functions.contains_key(&task.name) && edited {
                self.notes.push(format!(
                    "reload: a task running `{}` goes on with its old code; F5 starts it again",
                    task.name
                ));
            }
        }
        let kept = state(&ctx)
            .modules
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.globals.clone());
        self.reach_old = reach_all(vm, &kept.unwrap_or_default(), &[]);
        let made = Builder::default().globals(vm, id);
        self.reach_new = reach_all(vm, &made, &[]);
        drop(made);
        self.callables(vm, id, &registered, &mut recording);
        let shapes = {
            let mut shapes = Builder::default().globals(vm, id);
            self.apply(vm, &ctx);
            for (_, shape) in &mut shapes {
                shape.weaken(vm);
            }
            shapes
        };
        let mut applied = state(&ctx).applied.clone();
        self.registrations(vm, id, &mut applied, &mut recording, &before, prints);
        let mut state = state(&ctx);
        state.applied = applied;
        if let Some(module) = state.modules.iter_mut().find(|m| m.id == id) {
            module.globals = shapes;
        }
        Reloaded::default()
    }

    /// Puts the old objects where the new ones are, then changes what has to change.
    fn apply(&mut self, vm: &mut Vm, ctx: &Ctx) {
        let pairs = std::mem::take(&mut self.pairs);
        if let Err(error) = vm.substitute(&pairs) {
            self.error = Some(engine_side(error));
        }
        let shared = ctx.shared.clone();
        for (target, value) in std::mem::take(&mut self.cells) {
            vm.set_closure_cell(&target, &value);
        }
        for (target, name, value) in std::mem::take(&mut self.attributes) {
            if let Err(error) = vm.set_attr(&target, &name, &value) {
                tracing::warn!("reload: {name}: {}", error.message);
            }
        }
        for (container, key, value) in std::mem::take(&mut self.items) {
            if let Err(error) = vm.write_item(&container, &key, &value) {
                tracing::warn!("reload: {}", error.message);
            }
        }
        for note in std::mem::take(&mut self.notes) {
            console::write_error(&ctx.shared, &format!("{note}\n"));
        }
        for (from, to) in std::mem::take(&mut self.contents) {
            node::copy_content(&shared, from, to);
        }
        for (id, before, after) in std::mem::take(&mut self.groups) {
            for group in after.iter().filter(|g| !before.contains(g)) {
                node::add_to_group(&shared, id, group);
            }
            for group in before.iter().filter(|g| !after.contains(g)) {
                node::remove_from_group(&shared, id, group);
            }
        }
        // A list that the body filled, such as one of the enemies it made, gets those that were
        // added and loses those that are no longer written.
        for (made, list, had) in std::mem::take(&mut self.lists) {
            let now = vm.items(&list).unwrap_or_default();
            for item in made {
                let added = vm
                    .object_id(&item)
                    .is_some_and(|id| self.added.contains(&id));
                if added && !now.iter().any(|other| vm.identical(other, &item)) {
                    self.call(vm, &list, "append", item);
                }
            }
            for item in had {
                let removed = self.removed.iter().any(|gone| vm.identical(gone, &item));
                if removed && now.iter().any(|other| vm.identical(other, &item)) {
                    self.call(vm, &list, "remove", item);
                }
            }
        }
        node::refresh_virtuals(&shared, &mut TernHost::new(vm));
        for Move { node, parent } in std::mem::take(&mut self.additions) {
            let (Some(above), Some(below)) = (node_id(vm, &parent), node_id(vm, &node)) else {
                continue;
            };
            let (above_object, below_object) = (Obj::new(parent), Obj::new(node));
            let added = node::add(
                &shared,
                &mut TernHost::new(vm),
                (above, &above_object),
                (below, &below_object),
            );
            self.note(added);
        }
        for Move { node, parent } in std::mem::take(&mut self.moves) {
            let (Some(above), Some(below)) = (node_id(vm, &parent), node_id(vm, &node)) else {
                continue;
            };
            // One that the program took out stays out.
            if node::parent_id(&shared, below).is_none() {
                continue;
            }
            let moved = node::reparent(&shared, &mut TernHost::new(vm), below, above);
            self.note(moved);
        }
        for id in std::mem::take(&mut self.removals) {
            if let Some(parent) = node::parent_id(&shared, id) {
                let removed = node::remove(&shared, &mut TernHost::new(vm), parent, id);
                self.note(removed);
            }
        }
    }

    fn call(&mut self, vm: &mut Vm, object: &HostValue, method: &str, argument: HostValue) {
        if let Err(error) = vm.invoke_method(object, method, std::slice::from_ref(&argument)) {
            tracing::warn!("reload: {}", error.message);
        }
    }

    fn note(&mut self, result: te_api::Result<()>) {
        match result {
            Ok(()) => {}
            Err(te_api::Error::Script(error)) => self.error = Some(*error),
            Err(error) => tracing::warn!("reload: {error}"),
        }
    }

    /// Which of the old callables each new one is: first by what it is about, so that the timer
    /// of one object never goes on as that of another.
    fn match_calls(&self, vm: &mut Vm, old: &[Call], new: &[Call]) -> Vec<Option<usize>> {
        let ids = |vm: &mut Vm, call: &Call| -> Vec<Option<u64>> {
            call.slots
                .iter()
                .map(|slot| slot.object.get(vm).and_then(|o| vm.object_id(&o)))
                .collect()
        };
        let had: Vec<Vec<Option<u64>>> = old.iter().map(|call| ids(vm, call)).collect();
        let has: Vec<Vec<Option<u64>>> = new.iter().map(|call| ids(vm, call)).collect();
        // Whether a slot of a new call is that of an old one. `loose` also takes, for one that is
        // held by nothing but the call, one like it that nothing else holds either.
        let same = |n: &Slot, id: Option<u64>, o: &Slot, of: Option<u64>, loose: bool| {
            if !n.thing {
                return !o.thing && n.key == o.key;
            }
            let Some(id) = id.filter(|_| o.thing) else {
                return false;
            };
            let counterpart = match self.paired.get(&id) {
                Some(&to) => Some(to),
                None => self.old.contains(&id).then_some(id),
            };
            if counterpart.is_some() && counterpart == of {
                return true;
            }
            if !loose || n.key != o.key {
                return false;
            }
            match of {
                // What was is gone: it can only be this one.
                None => true,
                Some(of) => {
                    counterpart.is_none()
                        && !self.reach_new.contains(&id)
                        && !self.reach_old.contains(&of)
                }
            }
        };
        let mut taken = vec![false; old.len()];
        let mut found = vec![None; new.len()];
        for (loose, timed) in [(false, true), (false, false), (true, true), (true, false)] {
            for (n, call) in new.iter().enumerate() {
                if found[n].is_some() {
                    continue;
                }
                let at = old.iter().enumerate().position(|(o, was)| {
                    !taken[o]
                        && was.name == call.name
                        && was.repeats == call.repeats
                        && (!timed || was.seconds == call.seconds)
                        && was.slots.len() == call.slots.len()
                        && (0..call.slots.len()).all(|at| {
                            let (a, b) = (&call.slots[at], &was.slots[at]);
                            same(a, has[n][at], b, had[o][at], loose)
                        })
                });
                if let Some(at) = at {
                    (found[n], taken[at]) = (Some(at), true);
                }
            }
        }
        found
    }

    /// Finds which of the old timers, tasks and connections each new one is, and gives their
    /// functions the new code: the ones that a module's global does not name, such as those
    /// written inside a function. The handles of timers and tasks that there were go on too.
    fn callables(&mut self, vm: &mut Vm, id: ModuleId, old: &Registered, new: &mut Registered) {
        let mine = |module: &Option<ModuleId>| *module == Some(id);
        for timer in &mut new.timers {
            if let Some(callee) = timer.callee.object.get(vm) {
                timer.slots = slots(vm, &callee);
            }
        }
        for task in &mut new.tasks {
            if let Some(coroutine) = task.coroutine.get(vm) {
                task.slots = slots(vm, &coroutine);
            }
        }
        for connection in &mut new.connections {
            if let Some(function) = connection.function.object.get(vm) {
                connection.slots = slots(vm, &function);
            }
        }

        let timers: Vec<&Timer> = old.timers.iter().filter(|t| mine(&t.module)).collect();
        let calls: Vec<Call> = timers.iter().map(|t| Call::timer(t)).collect();
        let news: Vec<Call> = new.timers.iter().map(Call::timer).collect();
        self.timer_matches = self.match_calls(vm, &calls, &news);
        for (new, found) in new.timers.iter().zip(self.timer_matches.clone()) {
            let Some(old) = found.map(|at| timers[at]).filter(|_| mine(&new.module)) else {
                continue;
            };
            let callee = (new.callee.object.get(vm), old.callee.object.get(vm));
            if let (Some(callee), Some(_)) = callee {
                self.code(vm, &callee, &old.callee);
            }
        }
        let had: Vec<Option<HostValue>> = timers.iter().map(|t| t.handle.get(vm)).collect();
        let has: Vec<(bool, Option<HostValue>)> = new
            .timers
            .iter()
            .map(|t| (mine(&t.module), t.handle.get(vm)))
            .collect();
        self.pair_handles(vm, id, &had, &has, &self.timer_matches.clone());

        let tasks: Vec<&Task> = old.tasks.iter().filter(|t| mine(&t.module)).collect();
        let calls: Vec<Call> = tasks.iter().map(|t| Call::task(t)).collect();
        let news: Vec<Call> = new.tasks.iter().map(Call::task).collect();
        self.task_matches = self.match_calls(vm, &calls, &news);
        let had: Vec<Option<HostValue>> = tasks.iter().map(|t| t.handle.get(vm)).collect();
        let has: Vec<(bool, Option<HostValue>)> = new
            .tasks
            .iter()
            .map(|t| (mine(&t.module), t.handle.get(vm)))
            .collect();
        self.pair_handles(vm, id, &had, &has, &self.task_matches.clone());

        let connections: Vec<&Connection> =
            old.connections.iter().filter(|c| mine(&c.module)).collect();
        let calls: Vec<Call> = connections
            .iter()
            .map(|c| Call::connection(vm, c))
            .collect();
        let news: Vec<Call> = new
            .connections
            .iter()
            .map(|c| Call::connection(vm, c))
            .collect();
        self.connection_matches = self.match_calls(vm, &calls, &news);
        for (new, found) in new.connections.iter().zip(self.connection_matches.clone()) {
            let Some(old) = found
                .map(|at| connections[at])
                .filter(|_| mine(&new.module))
            else {
                continue;
            };
            if let Some(function) = new.function.object.get(vm) {
                self.code(vm, &function, &old.function);
            }
        }

        if let (Some((_, old)), Some((module, new))) = (&old.on_resize, &new.on_resize)
            && mine(module)
            && let Some(function) = new.object.get(vm)
        {
            self.code(vm, &function, old);
        }
    }

    /// Puts the handle that the program has in the place of each new one: the one that the same
    /// name had, else that of the timer or task that goes on as this one. An imported module
    /// keeps running what is not matched, so only the main one takes a handle from another.
    fn pair_handles(
        &mut self,
        vm: &mut Vm,
        id: ModuleId,
        had: &[Option<HostValue>],
        has: &[(bool, Option<HostValue>)],
        matches: &[Option<usize>],
    ) {
        let whole = state(&ctx(vm)).main == Some(id);
        for (n, (mine, new)) in has.iter().enumerate() {
            let Some(new) = new.as_ref().filter(|_| *mine) else {
                continue;
            };
            let matched = matches.get(n).copied().flatten();
            let named = vm
                .object_id(new)
                .and_then(|id| self.handles.get(&id).cloned())
                .filter(|_| whole || matched.is_some());
            if let Some(old) = named.or_else(|| matched.and_then(|at| had[at].clone())) {
                self.pair(vm, new, &old);
            }
        }
    }

    /// The new code of a registered callable, for the old one. A method has it from its class, and
    /// the objects of two methods are not taken for one another because they were registered alike.
    fn code(&mut self, vm: &mut Vm, new: &HostValue, old: &Shape) {
        if old.kind == Kind::Function {
            self.reconcile(vm, new, old);
        }
    }

    /// Replaces what the module's body had registered by what it registered this time.
    #[allow(clippy::too_many_arguments)]
    fn registrations(
        &mut self,
        vm: &mut Vm,
        id: ModuleId,
        applied: &mut Registered,
        new: &mut Registered,
        before: &Fingerprints,
        after: &Fingerprints,
    ) {
        let ctx = ctx(vm);
        let whole = state(&ctx).main == Some(id);
        self.timers(vm, id, whole, applied, new);
        self.tasks(vm, id, whole, applied, new, before, after);
        self.connections(vm, id, whole, applied, new);
        bindings(vm, id, whole, applied, new);
        let old = applied.on_resize.as_ref().filter(|(m, _)| *m == Some(id));
        match (&new.on_resize, old.is_some()) {
            (Some((module, function)), _) => {
                let function = function.clone();
                if let Some(value) = function.object.get(vm) {
                    app::set_on_resize(&ctx.shared, Some(Obj::new(value)));
                }
                applied.on_resize = Some((*module, function));
            }
            (None, true) => {
                app::set_on_resize(&ctx.shared, None);
                applied.on_resize = None;
            }
            (None, false) => {}
        }
        if let Some((_, function)) = &mut applied.on_resize {
            function.weaken(vm);
        }
        // Apps that this run made and that there was nothing to match with stay.
        let had = applied.apps.iter().filter(|a| a.module == Some(id)).count();
        let extra: Vec<App> = new
            .apps
            .iter()
            .filter(|a| a.module == Some(id))
            .skip(had)
            .cloned()
            .collect();
        for mut made in extra {
            made.object.weaken(vm);
            made.root.weaken(vm);
            applied.apps.push(made);
        }
    }

    fn timers(
        &self,
        vm: &mut Vm,
        id: ModuleId,
        whole: bool,
        applied: &mut Registered,
        new: &mut Registered,
    ) {
        let ctx = ctx(vm);
        let shared = &ctx.shared;
        let (mut mine, others): (Vec<Timer>, Vec<Timer>) = std::mem::take(&mut applied.timers)
            .into_iter()
            .partition(|t| t.module == Some(id));
        let mut kept = others;
        let mut old_timers: Vec<Option<Timer>> = mine.drain(..).map(Some).collect();
        let timers = std::mem::take(&mut new.timers);
        let matches: Vec<Option<usize>> = (0..timers.len())
            .map(|n| {
                let found = self.timer_matches.get(n).copied().flatten();
                found.filter(|_| timers[n].module == Some(id))
            })
            .collect();
        // Those that are gone, before their handles are given the identifiers of others.
        if whole {
            for (at, old) in old_timers.iter().enumerate() {
                if let Some(old) = old
                    && !matches.contains(&Some(at))
                {
                    time::cancel_timer(shared, old.id.get());
                }
            }
        }
        for (mut timer, found) in timers.into_iter().zip(matches.clone()) {
            let Some(callee) = timer.callee.object.get(vm) else {
                continue;
            };
            let old = found.and_then(|at| old_timers[at].take());
            // One that the program cancelled, or that has had its turn, is left as it is: only one
            // that ended with an error is made again.
            let goes_on = old.as_ref().is_some_and(|old| {
                old.seconds == timer.seconds && !time::timer_failed(shared, old.id.get())
            });
            // What it calls stays that of the object it was about.
            let kept_callee = old.as_ref().and_then(|old| old.callee.object.get(vm));
            // What it was about may be gone: then so is the timer.
            let new_id = timer.id.get();
            let number = match &old {
                Some(old) if goes_on || kept_callee.is_none() => old.id.get(),
                _ => {
                    if let Some(old) = &old {
                        time::cancel_timer(shared, old.id.get());
                    }
                    let called = kept_callee.clone().unwrap_or_else(|| callee.clone());
                    time::install_timer(
                        shared,
                        new_id,
                        timer.seconds,
                        timer.repeats,
                        Obj::new(called),
                    );
                    new_id
                }
            };
            // The handle that the program reaches now stands for it, and so does the old one.
            let reached = timer.handle.get(vm);
            if let Some(old) = &old {
                old.id.set(number);
                timer.id = old.id.clone();
                timer.handle = old.handle.clone();
            }
            if let Some(handle) = reached
                && let Some(cell) = crate::time::timer_cell(vm, &handle)
            {
                cell.set(number);
                timer.id = cell;
                timer.handle = Ref::Strong(handle);
            }
            timer.id.set(number);
            let callee = match old {
                Some(old) => {
                    // The same objects, as the body made them this time.
                    for (slot, was) in timer.slots.iter_mut().zip(old.slots) {
                        slot.object = was.object;
                    }
                    kept_callee.unwrap_or(callee)
                }
                None => callee,
            };
            timer.callee = Builder::default().shape(vm, &callee, 0);
            timer.callee.weaken(vm);
            timer.handle.weaken(vm);
            for slot in &mut timer.slots {
                slot.object.weaken(vm);
            }
            kept.push(timer);
        }
        if !whole {
            kept.extend(old_timers.into_iter().flatten());
        }
        applied.timers = kept;
    }

    #[allow(clippy::too_many_arguments)]
    fn tasks(
        &mut self,
        vm: &mut Vm,
        id: ModuleId,
        whole: bool,
        applied: &mut Registered,
        new: &mut Registered,
        before: &Fingerprints,
        after: &Fingerprints,
    ) {
        let ctx = ctx(vm);
        let shared = ctx.shared.clone();
        let (mut mine, others): (Vec<Task>, Vec<Task>) = std::mem::take(&mut applied.tasks)
            .into_iter()
            .partition(|t| t.module == Some(id));
        let mut kept = others;
        let mut mine_at: Vec<Option<Task>> = mine.drain(..).map(Some).collect();
        let tasks = std::mem::take(&mut new.tasks);
        let matches: Vec<Option<usize>> = (0..tasks.len())
            .map(|n| {
                let found = self.task_matches.get(n).copied().flatten();
                found.filter(|_| tasks[n].module == Some(id))
            })
            .collect();
        // Those that are gone, before their handles are given the identifiers of others.
        if whole {
            for (at, old) in mine_at.iter().enumerate() {
                if let Some(old) = old
                    && !matches.contains(&Some(at))
                {
                    let cancelled =
                        time::cancel_task(&shared, &mut TernHost::new(vm), old.id.get());
                    self.note(cancelled);
                }
            }
        }
        for (mut task, found) in tasks.into_iter().zip(matches.clone()) {
            let old = found.and_then(|at| mine_at[at].take());
            let Some(coroutine) = task.coroutine.get(vm) else {
                continue;
            };
            let unchanged = before.functions.get(&task.name) == after.functions.get(&task.name);
            let goes_on = old
                .as_ref()
                .is_some_and(|old| unchanged && !time::task_failed(&shared, old.id.get()));
            let reached = task.handle.get(vm);
            let number = match &old {
                Some(old) if goes_on => {
                    let _ = vm.close(&coroutine);
                    old.id.get()
                }
                _ => {
                    if let Some(old) = &old {
                        let cancelled =
                            time::cancel_task(&shared, &mut TernHost::new(vm), old.id.get());
                        self.note(cancelled);
                    }
                    let number = task.id.get();
                    time::install_task(&shared, number, Obj::new(coroutine));
                    number
                }
            };
            // The handle that the program reaches now stands for it, and so does the old one.
            if let Some(old) = old {
                old.id.set(number);
                task.id = old.id;
                task.handle = old.handle;
                if goes_on {
                    task.coroutine = old.coroutine;
                }
            }
            if let Some(handle) = reached
                && let Some(cell) = crate::time::task_cell(vm, &handle)
            {
                cell.set(number);
                task.id = cell;
                task.handle = Ref::Strong(handle);
            }
            task.id.set(number);
            task.handle.weaken(vm);
            task.coroutine.weaken(vm);
            for slot in &mut task.slots {
                slot.object.weaken(vm);
            }
            kept.push(task);
        }
        if !whole {
            kept.extend(mine_at.into_iter().flatten());
        }
        applied.tasks = kept;
    }

    fn connections(
        &mut self,
        vm: &mut Vm,
        id: ModuleId,
        whole: bool,
        applied: &mut Registered,
        new: &mut Registered,
    ) {
        let (mine, others): (Vec<Connection>, Vec<Connection>) =
            std::mem::take(&mut applied.connections)
                .into_iter()
                .partition(|c| c.module == Some(id));
        let mut kept = others;
        let new = std::mem::take(&mut new.connections);
        let new: Vec<(usize, Connection, HostValue, HostValue)> = new
            .into_iter()
            .enumerate()
            .filter_map(|(n, c)| {
                let (signal, function) = (c.signal.get(vm)?, c.function.object.get(vm)?);
                Some((n, c, signal, function))
            })
            .collect();
        let old: Vec<(Option<HostValue>, Option<HostValue>)> = mine
            .iter()
            .map(|c| (c.signal.get(vm), c.function.object.get(vm)))
            .collect();
        let equal = |vm: &mut Vm, a: &HostValue, b: &HostValue| vm.are_equal(a, b).unwrap_or(false);
        let mut stays = vec![false; old.len()];
        for (n, made, signal, function) in &new {
            let was = old.iter().position(|(s, f)| {
                matches!((s, f), (Some(s), Some(f))
                    if vm.identical(s, signal) && equal(vm, f, function))
            });
            // Or the one of the same function and objects, when no name holds them: its method is
            // then not equal to the new one, and what is connected stays connected.
            let matched = self.connection_matches.get(*n).copied().flatten();
            let matched = matched.filter(|&at| {
                made.module == Some(id)
                    && !stays[at]
                    && old[at].1.is_some()
                    && old[at].0.as_ref().is_some_and(|s| vm.identical(s, signal))
            });
            let mut function = function.clone();
            let mut held = None;
            match was.or(matched) {
                // Left as the program has it: it may have disconnected it.
                Some(at) => {
                    stays[at] = true;
                    if was.is_none()
                        && let Some(kept) = old[at].1.clone()
                    {
                        function = kept;
                        held = Some(mine[at].slots.clone());
                    }
                }
                None => {
                    let connected =
                        vm.invoke_method(signal, "connect", std::slice::from_ref(&function));
                    if let Err(error) = connected {
                        self.error = Some(engine_side(error));
                    }
                }
            }
            let mut slots = slots(vm, &function);
            // The same objects, as the body made them this time.
            if let Some(held) = held {
                for (slot, (was, now)) in slots.iter_mut().zip(held.into_iter().zip(&made.slots)) {
                    slot.object = was.object;
                    slot.key = now.key;
                }
            }
            let mut connection = Connection {
                module: made.module,
                signal: Ref::Strong(signal.clone()),
                function: Builder::default().shape(vm, &function, 0),
                slots,
            };
            for slot in &mut connection.slots {
                slot.object.weaken(vm);
            }
            connection.signal.weaken(vm);
            connection.function.weaken(vm);
            kept.push(connection);
        }
        for ((signal, function), (stays, connection)) in
            old.into_iter().zip(stays.into_iter().zip(mine))
        {
            if stays {
                continue;
            }
            let (Some(signal), Some(function)) = (signal, function) else {
                continue;
            };
            // A signal with no counterpart in this run keeps what is still connected somewhere.
            let found = vm
                .object_id(&signal)
                .is_some_and(|id| self.signals.contains(&id));
            let still = !found && new.iter().any(|(.., f)| equal(vm, f, &function));
            if !whole || still {
                kept.push(connection);
                continue;
            }
            let gone = vm.invoke_method(&signal, "disconnect", std::slice::from_ref(&function));
            if let Err(error) = gone {
                tracing::warn!("reload: {}", error.message);
            }
        }
        applied.connections = kept;
    }

    fn finish(self, vm: &mut Vm) -> Result<(), ScriptError> {
        let ctx = ctx(vm);
        node::collect(&ctx.shared);
        time::collect(&ctx.shared);
        match self.error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// A registered callable as [`Merge::match_calls`] compares it.
struct Call {
    name: String,
    repeats: bool,
    seconds: f64,
    slots: Vec<Slot>,
}

impl Call {
    fn timer(timer: &Timer) -> Self {
        Call {
            name: timer.name.clone(),
            repeats: timer.repeats,
            seconds: timer.seconds,
            slots: timer.slots.clone(),
        }
    }

    fn task(task: &Task) -> Self {
        Call {
            name: task.name.clone(),
            repeats: false,
            seconds: 0.0,
            slots: task.slots.clone(),
        }
    }

    fn connection(vm: &mut Vm, connection: &Connection) -> Self {
        let name = connection.function.object.get(vm);
        Call {
            name: name.map(|f| function_name(vm, &f)).unwrap_or_default(),
            repeats: false,
            seconds: 0.0,
            slots: connection.slots.clone(),
        }
    }
}

/// Whether a value is the handle of a timer or a task.
fn is_handle(vm: &mut Vm, value: &HostValue) -> bool {
    crate::time::timer_cell(vm, value).is_some() || crate::time::task_cell(vm, value).is_some()
}

/// Whether a value is made of meshes, materials, pictures and sounds only.
fn is_resource(vm: &mut Vm, value: &HostValue, depth: u32) -> bool {
    match kind_of(vm, value).0 {
        Kind::Resource => true,
        Kind::List | Kind::Tuple if depth < DEPTH => {
            let items = vm.items(value).unwrap_or_default();
            !items.is_empty() && items.iter().all(|i| is_resource(vm, i, depth + 1))
        }
        _ => false,
    }
}

/// Applies the bindings that the body asks for differently than before.
fn bindings(
    vm: &mut Vm,
    id: ModuleId,
    whole: bool,
    applied: &mut Registered,
    new: &mut Registered,
) {
    let ctx = ctx(vm);
    let (mine, mut others): (Vec<_>, Vec<_>) = std::mem::take(&mut applied.bindings)
        .into_iter()
        .partition(|(module, ..)| *module == Some(id));
    let last = |list: &[(Option<ModuleId>, String, Vec<String>)]| {
        list.iter()
            .map(|(_, action, keys)| (action.clone(), keys.clone()))
            .collect::<HashMap<_, _>>()
    };
    let asked = std::mem::take(&mut new.bindings);
    let (before, now) = (last(&mine), last(&asked));
    for (action, keys) in &now {
        if before.get(action) != Some(keys)
            && let Err(error) = input::bind(&ctx.shared, action, keys)
        {
            tracing::warn!("reload: {error}");
        }
    }
    if whole {
        for action in before.keys() {
            let elsewhere = others.iter().any(|(_, a, _)| a == action);
            if !now.contains_key(action)
                && !elsewhere
                && let Err(error) = input::bind(&ctx.shared, action, &[])
            {
                tracing::warn!("reload: {error}");
            }
        }
    } else {
        others.extend(
            mine.into_iter()
                .filter(|(_, action, _)| !now.contains_key(action)),
        );
    }
    others.extend(asked);
    applied.bindings = others;
}

/// What a class and the classes written in it keep and lose: the data attributes whose source is
/// the same, and those that are no longer written.
fn attributes_of(
    before: &Fingerprints,
    after: &Fingerprints,
    class: &str,
) -> (Vec<String>, Vec<String>) {
    let (mut keep, mut remove) = (Vec::new(), Vec::new());
    for (qualname, had) in &before.classes {
        let Some(inner) = qualname.strip_prefix(class) else {
            continue;
        };
        if !inner.is_empty() && !inner.starts_with('.') {
            continue;
        }
        let path = |attribute: &str| match inner.strip_prefix('.') {
            Some(inner) => format!("{inner}.{attribute}"),
            None => attribute.to_string(),
        };
        let has = after.classes.get(qualname);
        for (attribute, hash) in had {
            let full = format!("{qualname}.{attribute}");
            match has.and_then(|has| has.get(attribute)) {
                None => remove.push(path(attribute)),
                Some(now)
                    if now == hash
                        && !after.functions.contains_key(&full)
                        && !after.classes.contains_key(&full) =>
                {
                    keep.push(path(attribute));
                }
                Some(_) => {}
            }
        }
    }
    (keep, remove)
}
