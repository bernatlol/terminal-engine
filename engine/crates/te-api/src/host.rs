//! The boundary between the engine and a scripting language.
//!
//! A binding wraps its own references to script objects in [`Obj`], converts arguments to Rust types
//! before it calls the API, and implements [`ScriptHost`], which is all the engine can ask of a
//! script.
//!
//! Rules for whoever calls the host inside the engine:
//! 1. Never call it while the engine is borrowed (inside [`crate::Shared`]'s closure): the script may
//!    call back into the API.
//! 2. Never drop an [`Obj`] while the engine is borrowed either: in Python a drop can run a finalizer
//!    that calls the API. Move it out and drop it afterwards.

use std::any::Any;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;

use glam::{DVec2, DVec3, DVec4};
use te_core::color::Rgba;

use crate::error::{ApiError, ErrorKind};
use crate::input::InputEvent;
use crate::session::Reloaded;
use crate::time::{ExternalId, SignalId, TweenId};

/// A strong reference to a script object: whatever the binding puts inside (a handle of the Tern
/// machine, a Python reference). Dropping the last clone releases the object.
#[derive(Clone)]
pub struct Obj(pub Rc<dyn Any>);

impl Obj {
    /// Wraps the binding's reference.
    pub fn new<T: Any>(reference: T) -> Self {
        Obj(Rc::new(reference))
    }

    /// The binding's reference, if it is a `T`.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }

    /// Whether both are clones of one wrapper. It says nothing about two wrappers of one object.
    pub fn same_wrapper(&self, other: &Obj) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Obj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Obj")
    }
}

/// A reference that does not keep the object alive, made by [`ScriptHost::downgrade`].
#[derive(Clone)]
pub struct WeakObj(pub Rc<dyn Any>);

impl fmt::Debug for WeakObj {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WeakObj")
    }
}

/// A value that the engine passes to a script, or gets from an attribute of it.
#[derive(Debug, Clone)]
pub enum Arg {
    /// `None`.
    None,
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// A string.
    Str(String),
    /// A `vec2` of its own (not a view of a property).
    Vec2(DVec2),
    /// A `vec3`.
    Vec3(DVec3),
    /// A `vec4`.
    Vec4(DVec4),
    /// A `color`.
    Color(Rgba),
    /// A script object.
    Obj(Obj),
    /// The event given to a node's `input`. The script's object shares it, so that `consume()` is seen.
    Event(Rc<InputEvent>),
    /// `bytes`.
    Bytes(Rc<[u8]>),
    /// A value of the engine that the binding shows to scripts as an object of its own, such as the
    /// answer of a request. It looks inside with `downcast_ref` to know which.
    Native(Rc<dyn Any>),
}

/// A virtual method of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Virtual {
    /// `ready()`.
    Ready,
    /// `update(dt)`.
    Update,
    /// `fixed_update(dt)`.
    FixedUpdate,
    /// `draw()`.
    Draw,
    /// `input(ev)`.
    Input,
    /// `exit()`.
    Exit,
}

impl Virtual {
    /// All of them.
    pub const ALL: [Virtual; 6] = [
        Virtual::Ready,
        Virtual::Update,
        Virtual::FixedUpdate,
        Virtual::Draw,
        Virtual::Input,
        Virtual::Exit,
    ];

    /// The name of the method in a script.
    pub fn name(self) -> &'static str {
        match self {
            Virtual::Ready => "ready",
            Virtual::Update => "update",
            Virtual::FixedUpdate => "fixed_update",
            Virtual::Draw => "draw",
            Virtual::Input => "input",
            Virtual::Exit => "exit",
        }
    }
}

/// Which virtual methods an object defines for itself. The engine calls only those.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VirtualSet(u8);

impl VirtualSet {
    /// None of them.
    pub const EMPTY: VirtualSet = VirtualSet(0);

    /// Adds one.
    pub fn insert(&mut self, v: Virtual) {
        self.0 |= 1 << v as u8;
    }

    /// Whether it is in the set.
    pub fn contains(self, v: Virtual) -> bool {
        self.0 & (1 << v as u8) != 0
    }
}

impl FromIterator<Virtual> for VirtualSet {
    fn from_iter<I: IntoIterator<Item = Virtual>>(methods: I) -> Self {
        let mut set = VirtualSet::EMPTY;
        methods.into_iter().for_each(|v| set.insert(v));
        set
    }
}

/// How a resumed coroutine stopped.
#[derive(Debug, Clone)]
pub enum Resumed {
    /// It awaits this.
    Await(Wait),
    /// It finished.
    Done,
}

/// What a coroutine can await. The binding's awaitables stand for one of these.
#[derive(Debug, Clone)]
pub enum Wait {
    /// `te.wait(s)`: a time in seconds; zero or less means the next step.
    Seconds(f64),
    /// `te.next_frame()`.
    NextFrame,
    /// `te.until(fn)`: until the function returns a true value; asked once per step.
    Until(Obj),
    /// `await signal`.
    Signal(SignalId),
    /// `await te.tween(...)`.
    Tween(TweenId),
    /// Something the engine completes later by itself (see [`crate::time::complete_external`]):
    /// network requests, media.
    External(ExternalId),
}

/// What a tween animates: two tweens with the same key and property replace each other. A view of a
/// node's vector gives `(node, field)`; anything else gives the object's identity and 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TargetKey(pub u64, pub u32);

/// What the script's heap holds, for the debug overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryStats {
    /// Objects alive.
    pub live_objects: usize,
    /// Bytes they take, estimated.
    pub live_bytes: usize,
    /// Garbage collections done.
    pub collections: u64,
}

/// A file that changed while a program ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The file.
    pub path: PathBuf,
    /// Why an asset could not be loaded again; the old contents stay. Scripts have no error here.
    pub error: Option<String>,
}

/// Why the engine stopped a script in the middle. Such an error passes `except` and `finally`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupt {
    /// It ran longer than the watchdog allows.
    Blocked,
    /// Ctrl+C.
    CtrlC,
    /// The module body called `te.run` while being run again by a hot reload: it stops there.
    StopReload,
    /// F5: the whole program starts again.
    Restart,
}

impl Interrupt {
    /// A number for a binding that stops its machine with a code.
    pub fn code(self) -> u32 {
        match self {
            Interrupt::Blocked => 1,
            Interrupt::CtrlC => 2,
            Interrupt::StopReload => 3,
            Interrupt::Restart => 4,
        }
    }

    /// The interrupt of a [`Interrupt::code`].
    pub fn from_code(code: u32) -> Option<Self> {
        [
            Interrupt::Blocked,
            Interrupt::CtrlC,
            Interrupt::StopReload,
            Interrupt::Restart,
        ]
        .into_iter()
        .find(|i| i.code() == code)
    }
}

/// What kind of error left a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    /// An exception that nothing caught.
    Error,
    /// `SystemExit`, with the status it asks for.
    Exit(i32),
    /// The engine stopped the script.
    Interrupted(Interrupt),
}

/// One line of a traceback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorFrame {
    /// The file.
    pub file: String,
    /// The line, from 1.
    pub line: u32,
    /// The function, or `<module>`.
    pub function: String,
}

/// An error that came out of a script.
#[derive(Debug, Clone)]
pub struct ScriptError {
    /// `str()` of the exception.
    pub message: String,
    /// The whole report, as the language prints it.
    pub traceback: String,
    /// Where it went through, the outermost first.
    pub frames: Vec<ErrorFrame>,
    /// What kind of error it is.
    pub class: ErrorClass,
    /// The binding's error itself, to raise it again as it was.
    pub raised: Option<Obj>,
    /// For an error that the engine made and no script raised: the exception class to raise, with
    /// `message` as its text.
    pub kind: Option<ErrorKind>,
}

impl ScriptError {
    /// An error made by the engine that stops the script.
    pub fn interrupted(interrupt: Interrupt) -> Self {
        let message = match interrupt {
            Interrupt::Blocked => "script blocked",
            Interrupt::CtrlC => "interrupted",
            Interrupt::StopReload => "stopped by a reload",
            Interrupt::Restart => "restart",
        };
        ScriptError {
            message: message.to_string(),
            traceback: message.to_string(),
            frames: Vec::new(),
            class: ErrorClass::Interrupted(interrupt),
            raised: None,
            kind: None,
        }
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.traceback)
    }
}

impl std::error::Error for ScriptError {}

/// All that the engine asks of a scripting language.
///
/// Every method may run script code, which may call the API again; the host is re-entrant. Nothing
/// here is called while the engine is borrowed.
pub trait ScriptHost {
    /// Calls a function. A function that returned a coroutine (an `async def` where a plain function
    /// is expected) is a `TypeError` that says to use `te.spawn`, with the coroutine closed.
    fn call(&mut self, function: &Obj, args: &[Arg]) -> Result<(), ScriptError>;

    /// Calls a test (`te.until`) and gives whether the result is true.
    fn call_truthy(&mut self, function: &Obj) -> Result<bool, ScriptError>;

    /// Calls a virtual method of a node object. Only ones that [`ScriptHost::overrides`] listed.
    /// A coroutine as a result is a `TypeError`, as for [`ScriptHost::call`].
    fn call_method(
        &mut self,
        object: &Obj,
        method: Virtual,
        args: &[Arg],
    ) -> Result<(), ScriptError>;

    /// Which virtual methods the object defines itself (not the empty ones of the engine's classes).
    fn overrides(&mut self, object: &Obj) -> VirtualSet;

    /// Whether a value is a coroutine, the call of an `async def` function.
    fn is_coroutine(&mut self, value: &Obj) -> bool;

    /// Runs a coroutine until it awaits or returns. `values` are what the awaited signal carried:
    /// none gives `None` to the script, one gives that value, more give a tuple. A coroutine that
    /// yields something that is not an engine awaitable is a `RuntimeError`.
    fn resume(&mut self, coroutine: &Obj, values: &[Arg]) -> Result<Resumed, ScriptError>;

    /// Raises an error inside a coroutine, at the `await` where it stopped, and runs it on as
    /// [`ScriptHost::resume`] does: the script can catch it. It is how something awaited fails (see
    /// [`crate::time::fail_external`]). The exception is of the class of `error.kind`.
    fn throw(&mut self, coroutine: &Obj, error: &ApiError) -> Result<Resumed, ScriptError>;

    /// `close()` of a coroutine: its `finally` clauses run.
    fn close(&mut self, coroutine: &Obj) -> Result<(), ScriptError>;

    /// Emits the signal that `owner` has as attribute `signal`, for a signal the engine emits by itself
    /// (`timeout`, `body_entered`).
    fn emit(&mut self, owner: &Obj, signal: &str, args: &[Arg]) -> Result<(), ScriptError>;

    /// Makes `owner` keep `value` alive, in a way the language's collector sees, so that cycles are
    /// still freed.
    fn keep(&mut self, owner: &Obj, value: &Obj);

    /// Undoes one [`ScriptHost::keep`].
    fn unkeep(&mut self, owner: &Obj, value: &Obj);

    /// A reference that does not keep the object alive.
    fn downgrade(&mut self, object: &Obj) -> WeakObj;

    /// The object of a weak reference, unless it has been freed.
    fn upgrade(&mut self, weak: &WeakObj) -> Option<Obj>;

    /// What a tween of an attribute of this object animates.
    fn target_key(&mut self, object: &Obj) -> TargetKey;

    /// `object.name`.
    fn get_attr(&mut self, object: &Obj, name: &str) -> Result<Arg, ScriptError>;

    /// `object.name = value`.
    fn set_attr(&mut self, object: &Obj, name: &str, value: Arg) -> Result<(), ScriptError>;

    /// Whether an error says that a value was of the wrong type.
    fn is_type_error(&mut self, _error: &ScriptError) -> bool {
        false
    }

    /// Where the running script is, to say it in an error of something that runs later.
    fn call_site(&mut self) -> Option<Obj> {
        None
    }

    /// The error with a place of [`ScriptHost::call_site`] in its traceback.
    fn add_call_site(&mut self, _site: &Obj, error: ScriptError) -> ScriptError {
        error
    }

    /// A number that stands for a value by its content (numbers, text, vectors, colors, resources), so
    /// that a reload can tell whether an edit changed what a module body wrote.
    fn value_key(&mut self, value: &Arg) -> u64;

    /// Applies changed files by running changed modules again, if the language can. `errored`
    /// says that a script error is on screen. `None` means nothing was reloaded. `Some(Ok(_))`
    /// clears the error and says what the engine has to take over; `Some(Err(_))` shows it.
    fn poll_reload(
        &mut self,
        _changes: &[Change],
        _errored: bool,
    ) -> Option<Result<Reloaded, ScriptError>> {
        None
    }

    /// The files of the program that are not assets and should be watched: its modules. Asked
    /// from time to time while a window that can reload is open, since a program can import at any
    /// moment.
    fn sources(&mut self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// Whether a saved file is run again, which the error screen then offers. A host whose
    /// [`ScriptHost::poll_reload`] does nothing answers `false`.
    fn reloads(&self) -> bool {
        false
    }

    /// The engine took the terminal (`true`) or gave it back. While it has it, `input()` and
    /// `sys.stdin` must raise: they would hang the game and take its keys.
    fn terminal_owned(&mut self, _owned: bool) {}

    /// What the script's heap holds.
    fn memory(&self) -> MemoryStats {
        MemoryStats::default()
    }
}
