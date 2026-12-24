//! [`ScriptHost`] over CPython: how the engine calls scripts.
//!
//! The loop runs with the interpreter released (see [`crate::engine::detached`]), so that other
//! threads of the program go on between callbacks; each method here takes it again. What is simpler
//! to say in Python is in `te._runtime`.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::rc::Rc;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use pyo3::exceptions::{
    PyException, PyKeyboardInterrupt, PyRuntimeError, PyStopIteration, PySystemExit, PyTypeError,
};
use pyo3::ffi;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBool, PyBytes, PyFloat, PyInt, PyString, PyTuple};
use te_api::{
    ApiError, Arg, ErrorClass, ErrorFrame, Interrupt, MemoryStats, Obj, Resumed, ScriptError,
    ScriptHost, TargetKey, Virtual, VirtualSet, WeakObj,
};

use crate::convert;
use crate::values::{PyColor, PyVec};

/// A reference to a Python object that the engine holds. It is released at once when the engine
/// drops it, with the interpreter taken if need be, so that finalizers run where Python would run
/// them.
pub(crate) struct Held(Option<Py<PyAny>>);

impl Held {
    pub fn bind<'py>(&self, py: Python<'py>) -> Bound<'py, PyAny> {
        match &self.0 {
            Some(object) => object.bind(py).clone(),
            None => py.None().into_bound(py),
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let Some(object) = self.0.take() else {
            return;
        };
        // SAFETY: a plain question, allowed at any time.
        if unsafe { ffi::Py_IsInitialized() } == 0 {
            std::mem::forget(object);
        } else {
            Python::attach(|_| drop(object));
        }
    }
}

/// An object of Python as the engine keeps it.
pub(crate) fn obj(value: &Bound<'_, PyAny>) -> Obj {
    Obj::new(Held(Some(value.clone().unbind())))
}

/// The object that a reference of the engine holds.
pub(crate) fn held<'py>(py: Python<'py>, object: &Obj) -> Bound<'py, PyAny> {
    object
        .downcast_ref::<Held>()
        .map_or_else(|| py.None().into_bound(py), |held| held.bind(py))
}

static RUNTIME: PyOnceLock<Py<PyModule>> = PyOnceLock::new();

/// The module `te._runtime`.
pub(crate) fn runtime(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    let module = RUNTIME.get_or_try_init(py, || py.import("te._runtime").map(Bound::unbind))?;
    Ok(module.bind(py).clone())
}

/// An error of a helper that the engine has no way to give to the script. What is not an ordinary
/// error (Ctrl+C that arrived while the helper ran, `sys.exit`, the watchdog) is sent again, so
/// that it is not lost.
pub(crate) fn lost(py: Python<'_>, what: &str, error: PyErr) {
    if error.is_instance_of::<PyException>(py) {
        tracing::error!("{what}: {error}");
    } else if error.is_instance_of::<PyKeyboardInterrupt>(py) {
        // SAFETY: it only raises a flag, as the signal does.
        unsafe { ffi::PyErr_SetInterrupt() };
    } else {
        set_async_exc(py, Some(error.get_type(py).into_any()));
    }
}

// ----- The watchdog, and Ctrl+C in a callback that goes on -----

/// When the running callback was called, in milliseconds since [`now_ms`] was first asked; 0 while
/// none runs.
static SINCE: AtomicU64 = AtomicU64::new(0);
/// How long a callback may run, in milliseconds; 0 turns the watchdog off.
static BUDGET: AtomicU64 = AtomicU64::new(0);
/// The interrupt of the watchdog has been sent to the thread of the engine.
static FIRED: AtomicBool = AtomicBool::new(false);
/// The watchdog has also sent it a SIGINT, to get it out of a call that waits.
static SIGNAL_SENT: AtomicBool = AtomicBool::new(false);
/// Counts the callbacks, to tell one from the next.
static CALL: AtomicU64 = AtomicU64::new(0);
/// A look at the keyboard has been asked of the thread of the engine and not made yet.
static LOOKING: AtomicBool = AtomicBool::new(false);
/// The thread of the engine, as `threading.get_ident()` names it.
static SCRIPT_THREAD: AtomicU64 = AtomicU64::new(0);

/// How long a callback runs before the keyboard is looked at for Ctrl+C.
const LOOK_AFTER: u64 = 100;
/// How often the watchdog tries again on a callback that goes on.
const AGAIN: u64 = 500;
/// How long past its time a callback may go on before the program is ended.
const GIVE_UP_AFTER: Duration = Duration::from_secs(5);
/// How often that is looked at.
const TICK: Duration = Duration::from_millis(100);

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1
}

fn set_async_exc(py: Python<'_>, class: Option<Bound<'_, PyAny>>) {
    let thread = SCRIPT_THREAD.load(Ordering::SeqCst);
    let class = class.as_ref().map_or(std::ptr::null_mut(), Bound::as_ptr);
    let _attached = py;
    // SAFETY: the interpreter is held, and `class` is an exception class or null. The thread is
    // named by the number that `threading` gives it, which is what the call takes.
    unsafe { ffi::PyThreadState_SetAsyncExc(thread as std::ffi::c_long, class) };
}

/// Run by the interpreter on the main thread, between two instructions of the program: with the
/// terminal in raw mode Ctrl+C is a key, and the loop is not reading while a callback runs.
extern "C" fn look_for_ctrl_c(_: *mut std::ffi::c_void) -> std::ffi::c_int {
    LOOKING.store(false, Ordering::SeqCst);
    // Only while a callback runs: then the engine is not borrowed.
    if SINCE.load(Ordering::SeqCst) != 0 && crate::engine::ctrl_c_typed() {
        // SAFETY: the interpreter calls this with itself held, and takes -1 for an exception set.
        unsafe { ffi::PyErr_SetNone(ffi::PyExc_KeyboardInterrupt) };
        return -1;
    }
    0
}

/// The thread that watches the callback that runs.
fn watcher() {
    let mut sent_at = 0;
    loop {
        thread::sleep(Duration::from_millis(50));
        let since = SINCE.load(Ordering::SeqCst);
        if since == 0 {
            continue;
        }
        let ran = now_ms().saturating_sub(since);
        if ran >= LOOK_AFTER && !LOOKING.swap(true, Ordering::SeqCst) {
            // Asked with the interpreter held: before CPython 3.13 the main thread does not
            // notice a call added by a thread that does not hold it.
            let asked = Python::attach(|_| {
                // SAFETY: the function takes no argument and follows the rules of the call.
                unsafe { ffi::Py_AddPendingCall(Some(look_for_ctrl_c), std::ptr::null_mut()) }
            });
            if asked != 0 {
                LOOKING.store(false, Ordering::SeqCst);
            }
        }
        let budget = BUDGET.load(Ordering::SeqCst);
        let fired = FIRED.load(Ordering::SeqCst);
        if budget == 0 || ran < budget || (fired && ran < sent_at + AGAIN) {
            continue;
        }
        sent_at = ran;
        Python::attach(|py| {
            // It may have come back while the interpreter was waited for.
            if SINCE.load(Ordering::SeqCst) != since {
                return;
            }
            match blocked(py) {
                Ok(class) => {
                    let again = FIRED.swap(true, Ordering::SeqCst);
                    set_async_exc(py, Some(class));
                    // The last one was caught by the program, or was not seen: it is seen
                    // between two instructions, and the program may be waiting inside one.
                    if again {
                        interrupt(py);
                    }
                }
                Err(error) => tracing::warn!("no watchdog: {error}"),
            }
        });
    }
}

/// Sends the thread of the engine a SIGINT, which ends a wait such as `time.sleep`, where that can
/// be done (see `te._runtime.interrupt`).
fn interrupt(py: Python<'_>) {
    let thread = SCRIPT_THREAD.load(Ordering::SeqCst);
    let sent = runtime(py)
        .and_then(|runtime| runtime.call_method1("interrupt", (thread,)))
        .and_then(|sent| sent.is_truthy());
    match sent {
        Ok(true) => SIGNAL_SENT.store(true, Ordering::SeqCst),
        Ok(false) => {}
        Err(error) => tracing::warn!("cannot interrupt: {error}"),
    }
}

/// What a callback failed with. After the watchdog's own SIGINT whatever comes out is the watchdog:
/// a `KeyboardInterrupt`, or what the interrupted code made of it (`threading.Event.wait` can raise
/// a `RuntimeError` about its lock).
fn stopped(py: Python<'_>, error: PyErr) -> PyErr {
    if !SIGNAL_SENT.swap(false, Ordering::SeqCst) || error.is_instance_of::<PySystemExit>(py) {
        return error;
    }
    match blocked(py).and_then(|class| class.call0()) {
        Ok(value) => {
            let blocked = PyErr::from_value(value);
            blocked.set_traceback(py, error.traceback(py));
            blocked
        }
        Err(e) => e,
    }
}

/// The thread of last resort. It never takes the interpreter, so that nothing of the program can
/// hold it up: a callback that the watchdog could not stop (it catches everything, or waits where
/// nothing reaches it) ends the program, with the terminal given back.
fn last_resort() {
    let (mut call, mut over) = (0, 0);
    loop {
        thread::sleep(TICK);
        let since = SINCE.load(Ordering::SeqCst);
        let budget = BUDGET.load(Ordering::SeqCst);
        // Not counting now.
        if since == 0 {
            continue;
        }
        let current = CALL.load(Ordering::SeqCst);
        if current != call || budget == 0 || now_ms().saturating_sub(since) < budget {
            (call, over) = (current, 0);
            continue;
        }
        // Ticks seen, not time gone: a program that was stopped (Ctrl+Z) has had no chance.
        over += 1;
        if TICK * over >= GIVE_UP_AFTER {
            te_term::terminal::give_back();
            let message = "te: script blocked: a callback ran too long and could not be stopped \
                           (watchdog_ms in tern.toml); the program was ended";
            tracing::error!("{message}");
            let _ = writeln!(std::io::stderr(), "{message}");
            std::process::exit(1);
        }
    }
}

/// Sets how long a callback may run and starts the threads that watch it.
pub(crate) fn watch(py: Python<'_>, budget: Option<Duration>) -> PyResult<()> {
    let budget = budget.map_or(0, |b| u64::try_from(b.as_millis()).unwrap_or(0));
    BUDGET.store(budget, Ordering::SeqCst);
    let ident: u64 = py
        .import("threading")?
        .call_method0("get_ident")?
        .extract()?;
    SCRIPT_THREAD.store(ident, Ordering::SeqCst);
    static THREADS: Once = Once::new();
    THREADS.call_once(|| {
        for (name, watch) in [
            ("te-watchdog", watcher as fn()),
            ("te-last-resort", last_resort),
        ] {
            if let Err(error) = thread::Builder::new().name(name.into()).spawn(watch) {
                tracing::warn!("no watchdog: {error}");
            }
        }
    });
    Ok(())
}

/// The exception that stops a callback which ran too long.
fn blocked(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    runtime(py)?.getattr("ScriptBlocked")
}

/// One call into a script, for the watcher. Only the outermost one counts.
pub(crate) struct Deadline {
    outer: bool,
}

impl Deadline {
    pub fn start() -> Self {
        if SINCE.load(Ordering::SeqCst) != 0 {
            return Deadline { outer: false };
        }
        CALL.fetch_add(1, Ordering::SeqCst);
        SIGNAL_SENT.store(false, Ordering::SeqCst);
        SINCE.store(now_ms(), Ordering::SeqCst);
        Deadline { outer: true }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        if !self.outer {
            return;
        }
        SINCE.store(0, Ordering::SeqCst);
        if FIRED.swap(false, Ordering::SeqCst) {
            // One that has not been delivered must not fall on something else.
            Python::attach(|py| set_async_exc(py, None));
        }
    }
}

/// Runs what the engine waits for something else in, without counting it against the callback.
pub(crate) fn not_counted<R>(f: impl FnOnce() -> R) -> R {
    let was = SINCE.swap(0, Ordering::SeqCst);
    let start = now_ms();
    let result = f();
    if was != 0 {
        SINCE.store(was + (now_ms() - start), Ordering::SeqCst);
    }
    result
}

/// Stops the clock while the engine waits for an answer of the user.
pub(crate) fn without_deadline<R>(f: impl FnOnce() -> R) -> R {
    let was = SINCE.swap(0, Ordering::SeqCst);
    let result = f();
    if was != 0 {
        SINCE.store(now_ms(), Ordering::SeqCst);
    }
    result
}

// ----- Errors -----

fn leave_fork(py: Python<'_>, error: Option<&PyErr>) {
    let error = error.map(|e| e.value(py).clone());
    if let Err(e) = runtime(py).and_then(|r| r.call_method1("leave_fork", (error,))) {
        tracing::error!("leave_fork: {e}");
    }
}

/// An exception of a script as the engine keeps it, with the exception itself to raise it again.
pub(crate) fn script_error(py: Python<'_>, error: PyErr) -> ScriptError {
    let value = error.into_value(py).into_bound(py).into_any();
    let described = runtime(py)
        .and_then(|runtime| runtime.call_method1("describe_error", (&value,)))
        .and_then(|d| d.extract::<(String, String, Vec<(String, u32, String)>, String, i32)>());
    let (message, traceback, frames, class, status) = described.unwrap_or_else(|e| {
        lost(py, "cannot describe an error", e);
        let text = value.to_string();
        (text.clone(), text, Vec::new(), "error".to_string(), 0)
    });
    let class = match class.as_str() {
        "exit" => ErrorClass::Exit(status),
        "interrupt" => ErrorClass::Interrupted(Interrupt::CtrlC),
        "blocked" => ErrorClass::Interrupted(Interrupt::Blocked),
        "restart" => ErrorClass::Interrupted(Interrupt::Restart),
        _ => ErrorClass::Error,
    };
    ScriptError {
        message,
        traceback,
        frames: frames
            .into_iter()
            .map(|(file, line, function)| ErrorFrame {
                file,
                line,
                function,
            })
            .collect(),
        class,
        raised: Some(obj(&value)),
        kind: None,
    }
}

/// An error that came out of the engine or of a callback, to be raised.
pub(crate) fn raise_script(py: Python<'_>, error: &ScriptError) -> PyErr {
    if let Some(raised) = &error.raised {
        return PyErr::from_value(held(py, raised));
    }
    match error.class {
        ErrorClass::Interrupted(Interrupt::Restart) => restart_error(py),
        ErrorClass::Interrupted(Interrupt::Blocked) => {
            match blocked(py).and_then(|class| class.call0()) {
                Ok(value) => PyErr::from_value(value),
                Err(e) => e,
            }
        }
        ErrorClass::Interrupted(_) => {
            convert::exception(te_api::ErrorKind::KeyboardInterrupt, error.message.clone())
        }
        ErrorClass::Error | ErrorClass::Exit(_) => convert::exception(
            error.kind.unwrap_or(te_api::ErrorKind::Runtime),
            error.message.clone(),
        ),
    }
}

/// The exception that says F5 was pressed: the runner starts the program again.
fn restart_error(py: Python<'_>) -> PyErr {
    match runtime(py)
        .and_then(|runtime| runtime.getattr("Restart"))
        .and_then(|class| class.call0())
    {
        Ok(value) => PyErr::from_value(value),
        Err(e) => e,
    }
}

/// What a call of the engine that runs script code failed with: the script's own error goes on as
/// it was.
pub(crate) fn engine_error(py: Python<'_>, error: te_api::Error) -> PyErr {
    match error {
        te_api::Error::Api(error) => convert::raise(error),
        te_api::Error::Script(error) => raise_script(py, &error),
    }
}

// ----- Values -----

/// A value that the engine passes to a script, as an object of the script.
pub(crate) fn from_arg<'py>(py: Python<'py>, arg: &Arg) -> PyResult<Bound<'py, PyAny>> {
    Ok(match arg {
        Arg::None => py.None().into_bound(py),
        Arg::Bool(b) => PyBool::new(py, *b).to_owned().into_any(),
        Arg::Int(i) => PyInt::new(py, *i).into_any(),
        Arg::Float(f) => PyFloat::new(py, *f).into_any(),
        Arg::Str(text) => PyString::new(py, text).into_any(),
        Arg::Vec2(v) => PyVec::owned(py, te_api::math::Vector::V2(*v))?.into_any(),
        Arg::Vec3(v) => PyVec::owned(py, te_api::math::Vector::V3(*v))?.into_any(),
        Arg::Vec4(v) => PyVec::owned(py, te_api::math::Vector::V4(*v))?.into_any(),
        Arg::Color(color) => Bound::new(py, PyColor(*color))?.into_any(),
        Arg::Obj(object) => held(py, object),
        Arg::Event(event) => crate::input::event_object(py, event.clone())?,
        Arg::Bytes(bytes) => PyBytes::new(py, bytes).into_any(),
        // Nothing of the engine gives these to a script yet.
        Arg::Native(_) => py.None().into_bound(py),
    })
}

/// A value of a script as the engine takes it: numbers, text, vectors and colors by value,
/// anything else by reference.
pub(crate) fn to_arg(value: &Bound<'_, PyAny>) -> Arg {
    if value.is_none() {
        return Arg::None;
    }
    if let Ok(b) = value.cast::<PyBool>() {
        return Arg::Bool(b.is_true());
    }
    if value.cast_exact::<PyInt>().is_ok()
        && let Ok(i) = value.extract::<i64>()
    {
        return Arg::Int(i);
    }
    if let Ok(f) = value.cast_exact::<PyFloat>() {
        return Arg::Float(f.value());
    }
    if let Ok(text) = value.cast_exact::<PyString>() {
        return Arg::Str(text.to_string_lossy().into_owned());
    }
    if let Ok(vector) = value.cast::<PyVec>() {
        if let Ok(vector) = vector.get().value() {
            return vector.to_arg();
        }
    } else if let Ok(color) = value.cast::<PyColor>() {
        return Arg::Color(color.get().0);
    }
    Arg::Obj(obj(value))
}

/// The engine's view of Python. It has no state: a function called from a callback makes another.
pub(crate) struct PyHost;

impl PyHost {
    /// Runs `f` with the interpreter and a deadline, and keeps its error as the engine does.
    fn script<R>(f: impl for<'py> FnOnce(Python<'py>) -> PyResult<R>) -> Result<R, ScriptError> {
        Python::attach(|py| {
            let result = {
                let _deadline = Deadline::start();
                f(py).map_err(|e| stopped(py, e))
            };
            // The callback forked, and this is the child.
            if crate::engine::forked_child() {
                leave_fork(py, result.as_ref().err());
            }
            result.map_err(|e| script_error(py, e))
        })
    }

    fn arguments<'py>(py: Python<'py>, args: &[Arg]) -> PyResult<Bound<'py, PyTuple>> {
        let args: PyResult<Vec<_>> = args.iter().map(|arg| from_arg(py, arg)).collect();
        PyTuple::new(py, args?)
    }

    fn coroutine_step(
        &mut self,
        py: Python<'_>,
        coroutine: &Bound<'_, PyAny>,
        step: PyResult<Bound<'_, PyAny>>,
    ) -> PyResult<Resumed> {
        match step {
            Err(e) if e.is_instance_of::<PyStopIteration>(py) => Ok(Resumed::Done),
            Err(e) => Err(e),
            Ok(yielded) => {
                if let Some(wait) = crate::time::wait_of(&yielded)? {
                    return Ok(Resumed::Await(wait));
                }
                coroutine.call_method0("close")?;
                Err(PyRuntimeError::new_err(
                    "a task can only await what the engine gives: te.wait, te.next_frame, \
                     te.until, a signal or a tween",
                ))
            }
        }
    }
}

/// A function that returned a coroutine where a plain one is expected.
fn not_a_coroutine(result: &Bound<'_, PyAny>, what: impl FnOnce() -> String) -> PyResult<()> {
    let py = result.py();
    let is: bool = runtime(py)?
        .call_method1("is_coroutine", (result,))?
        .extract()?;
    if !is {
        return Ok(());
    }
    result.call_method0("close")?;
    Err(PyTypeError::new_err(format!(
        "{} must be a plain function, not an async one: start a coroutine with te.spawn()",
        what()
    )))
}

fn name_of(function: &Bound<'_, PyAny>) -> String {
    function
        .getattr("__name__")
        .and_then(|name| name.extract::<String>())
        .map_or_else(|_| "the callback".to_string(), |name| format!("{name}()"))
}

impl ScriptHost for PyHost {
    fn call(&mut self, function: &Obj, args: &[Arg]) -> Result<(), ScriptError> {
        Self::script(|py| {
            let function = held(py, function);
            let result = function.call1(Self::arguments(py, args)?)?;
            if result.is_none() {
                return Ok(());
            }
            not_a_coroutine(&result, || name_of(&function))
        })
    }

    fn call_truthy(&mut self, function: &Obj) -> Result<bool, ScriptError> {
        Self::script(|py| {
            let function = held(py, function);
            let result = function.call0()?;
            not_a_coroutine(&result, || name_of(&function))?;
            result.is_truthy()
        })
    }

    fn call_method(
        &mut self,
        object: &Obj,
        method: Virtual,
        args: &[Arg],
    ) -> Result<(), ScriptError> {
        Self::script(|py| {
            let object = held(py, object);
            let args = Self::arguments(py, args)?;
            let result = object.call_method1(method.name(), args)?;
            if result.is_none() {
                return Ok(());
            }
            not_a_coroutine(&result, || format!("{}()", method.name()))
        })
    }

    fn overrides(&mut self, object: &Obj) -> VirtualSet {
        Python::attach(|py| {
            let object = held(py, object);
            Virtual::ALL
                .into_iter()
                .filter(|v| {
                    runtime(py)
                        .and_then(|r| r.call_method1("overrides", (&object, v.name())))
                        .and_then(|b| b.is_truthy())
                        .unwrap_or_else(|e| {
                            lost(py, "overrides", e);
                            false
                        })
                })
                .collect()
        })
    }

    fn is_coroutine(&mut self, value: &Obj) -> bool {
        Python::attach(|py| {
            runtime(py)
                .and_then(|r| r.call_method1("is_coroutine", (held(py, value),)))
                .and_then(|b| b.is_truthy())
                .unwrap_or_else(|e| {
                    lost(py, "is_coroutine", e);
                    false
                })
        })
    }

    fn resume(&mut self, coroutine: &Obj, values: &[Arg]) -> Result<Resumed, ScriptError> {
        Self::script(|py| {
            let coroutine = held(py, coroutine);
            let sent = match values {
                [] => py.None().into_bound(py),
                [one] => from_arg(py, one)?,
                many => Self::arguments(py, many)?.into_any(),
            };
            let step = coroutine.call_method1("send", (sent,));
            self.coroutine_step(py, &coroutine, step)
        })
    }

    fn throw(&mut self, coroutine: &Obj, error: &ApiError) -> Result<Resumed, ScriptError> {
        Self::script(|py| {
            let coroutine = held(py, coroutine);
            let raised = convert::exception(error.kind, error.message.clone()).into_value(py);
            let step = coroutine.call_method1("throw", (raised,));
            self.coroutine_step(py, &coroutine, step)
        })
    }

    fn close(&mut self, coroutine: &Obj) -> Result<(), ScriptError> {
        Self::script(|py| {
            held(py, coroutine).call_method0("close")?;
            Ok(())
        })
    }

    fn emit(&mut self, owner: &Obj, signal: &str, args: &[Arg]) -> Result<(), ScriptError> {
        Self::script(|py| {
            let signal = held(py, owner).getattr(signal)?;
            signal.call_method1("emit", Self::arguments(py, args)?)?;
            Ok(())
        })
    }

    fn keep(&mut self, owner: &Obj, value: &Obj) {
        Python::attach(|py| {
            let kept = runtime(py)
                .and_then(|r| r.call_method1("keep", (held(py, owner), held(py, value))));
            if let Err(error) = kept {
                lost(py, "keep", error);
            }
        });
    }

    fn unkeep(&mut self, owner: &Obj, value: &Obj) {
        Python::attach(|py| {
            let gone = runtime(py)
                .and_then(|r| r.call_method1("unkeep", (held(py, owner), held(py, value))));
            if let Err(error) = gone {
                lost(py, "unkeep", error);
            }
        });
    }

    fn downgrade(&mut self, object: &Obj) -> WeakObj {
        Python::attach(|py| {
            let object = held(py, object);
            // A weak reference, or the object itself for what has none.
            let weak = runtime(py).and_then(|r| r.call_method1("downgrade", (&object,)));
            WeakObj(Rc::new(match weak {
                Ok(weak) => Held(Some(weak.unbind())),
                Err(error) => {
                    lost(py, "downgrade", error);
                    Held(None)
                }
            }))
        })
    }

    fn upgrade(&mut self, weak: &WeakObj) -> Option<Obj> {
        let weak = weak.0.downcast_ref::<Held>()?;
        Python::attach(|py| match weak.bind(py).call0() {
            Ok(object) => (!object.is_none()).then(|| obj(&object)),
            Err(error) => {
                lost(py, "upgrade", error);
                None
            }
        })
    }

    fn target_key(&mut self, object: &Obj) -> TargetKey {
        Python::attach(|py| {
            let object = held(py, object);
            if let Ok(vector) = object.cast::<PyVec>()
                && let Some(key) = vector.get().target_key()
            {
                return key;
            }
            let node = runtime(py).and_then(|r| r.call_method1("node_of", (&object,)));
            if let Ok(node) = node
                && let Ok(node) = node.cast::<crate::nodes::NodeRef>()
                && let Ok(id) = node.get().id()
            {
                return TargetKey(id.to_bits(), 0);
            }
            // Objects do not move, so where one is stands for which it is.
            TargetKey(object.as_ptr() as usize as u64, u32::MAX)
        })
    }

    fn get_attr(&mut self, object: &Obj, name: &str) -> Result<Arg, ScriptError> {
        Self::script(|py| Ok(to_arg(&held(py, object).getattr(name)?)))
    }

    fn set_attr(&mut self, object: &Obj, name: &str, value: Arg) -> Result<(), ScriptError> {
        Self::script(|py| held(py, object).setattr(name, from_arg(py, &value)?))
    }

    fn is_type_error(&mut self, error: &ScriptError) -> bool {
        Python::attach(|py| {
            error
                .raised
                .as_ref()
                .is_some_and(|raised| held(py, raised).cast::<PyTypeError>().is_ok())
        })
    }

    fn call_site(&mut self) -> Option<Obj> {
        Python::attach(
            |py| match runtime(py).and_then(|r| r.call_method0("call_site")) {
                Ok(site) => (!site.is_none()).then(|| obj(&site)),
                Err(error) => {
                    lost(py, "call_site", error);
                    None
                }
            },
        )
    }

    fn add_call_site(&mut self, site: &Obj, error: ScriptError) -> ScriptError {
        Python::attach(|py| {
            // What stops the program is left as it is.
            if error.class != ErrorClass::Error {
                return error;
            }
            let value = match &error.raised {
                Some(raised) => held(py, raised),
                // An error that the engine made: its exception object is made here.
                None => match error.kind {
                    Some(kind) => convert::exception(kind, error.message.clone())
                        .into_value(py)
                        .into_bound(py)
                        .into_any(),
                    None => return error,
                },
            };
            let noted =
                runtime(py).and_then(|r| r.call_method1("add_call_site", (&value, held(py, site))));
            match noted {
                Ok(_) => script_error(py, PyErr::from_value(value)),
                Err(e) => {
                    lost(py, "add_call_site", e);
                    error
                }
            }
        })
    }

    fn value_key(&mut self, value: &Arg) -> u64 {
        let text = Python::attach(|py| match value {
            Arg::Obj(object) => format!("{:p}", held(py, object).as_ptr()),
            other => format!("{other:?}"),
        });
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    }

    fn terminal_owned(&mut self, owned: bool) {
        // The engine may be on a daemon thread while the interpreter ends: then there are no
        // streams left to move.
        Python::try_attach(|py| {
            let told = runtime(py).and_then(|r| r.call_method1("terminal_owned", (owned,)));
            if let Err(error) = told {
                lost(py, "terminal_owned", error);
            }
        });
    }

    /// Asked every frame, so it runs no code of Python's own: a signal would be handled in it.
    fn memory(&self) -> MemoryStats {
        static FUNCTIONS: PyOnceLock<(Py<PyAny>, Py<PyAny>)> = PyOnceLock::new();
        Python::attach(|py| {
            let counted = FUNCTIONS
                .get_or_try_init(py, || {
                    let blocks = py.import("sys")?.getattr("getallocatedblocks")?;
                    let stats = py.import("gc")?.getattr("get_stats")?;
                    PyResult::Ok((blocks.unbind(), stats.unbind()))
                })
                .and_then(|(blocks, stats)| {
                    let live_objects = blocks.call0(py)?.extract(py)?;
                    let mut collections = 0;
                    for generation in stats.call0(py)?.bind(py).try_iter()? {
                        collections += generation?.get_item("collections")?.extract::<u64>()?;
                    }
                    Ok((live_objects, collections))
                });
            match counted {
                Ok((live_objects, collections)) => MemoryStats {
                    live_objects,
                    live_bytes: 0,
                    collections,
                },
                Err(error) => {
                    lost(py, "memory", error);
                    MemoryStats::default()
                }
            }
        })
    }
}
