//! The engine of this process: how it is made, `te.run`, `te.App`, the console and the end.

use std::cell::RefCell;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, ThreadId};
use std::time::Duration;

use pyo3::exceptions::{PyBaseException, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};
use te_api::app::{self, AppId};
use te_api::config::{
    CliOptions, ColorChoice, ModeChoice, RunArgs, WATCHDOG, check_fixed_hz, check_fps, check_size,
};
use te_api::engine::TerminalFactory;
use te_api::permissions::{self, Answer, Asker, Question};
use te_api::project::Project;
use te_api::session::{self, AfterError, Callbacks};
use te_api::{Error, Launch, Shared, console};

use crate::convert::{self, raise, type_error};
use crate::host::{self, PyHost};
use crate::nodes::NodeRef;
use crate::pinned;

/// The thread of the engine: the first that used `te`.
static OWNER: OnceLock<ThreadId> = OnceLock::new();

thread_local! {
    static ENGINE: RefCell<Option<Shared>> = const { RefCell::new(None) };
    /// The engine was shut down: the interpreter is ending.
    static CLOSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What a signal handler raised while the loop looked for Ctrl+C, to be raised by `te.run`.
    static SIGNALLED: RefCell<Option<PyErr>> = const { RefCell::new(None) };
}

/// This is a fork of a process that had used `te`.
static FORKED: AtomicBool = AtomicBool::new(false);

pub(crate) fn forked_child() -> bool {
    FORKED.load(Ordering::Acquire)
}

/// The error of using `te` in such a process: the engine's threads are not there, and what they
/// held stays held.
pub(crate) fn after_fork() -> PyErr {
    PyRuntimeError::new_err(
        "te cannot be used in a process forked after te was used; start it with multiprocessing's \
         \"spawn\" method, or fork before using te",
    )
}

fn owner() -> PyResult<()> {
    if forked_child() {
        return Err(after_fork());
    }
    thread_local! {
        /// Whether this is the thread of the engine, once it has been asked.
        static MINE: std::cell::OnceCell<bool> = const { std::cell::OnceCell::new() };
    }
    let ask = || {
        let here = thread::current().id();
        *OWNER.get_or_init(|| here) == here
    };
    // While a thread ends its values may be gone, and finalizers still run.
    let mine = MINE
        .try_with(|mine| *mine.get_or_init(ask))
        .unwrap_or_else(|_| ask());
    if mine {
        Ok(())
    } else {
        Err(pinned::wrong_thread())
    }
}

/// What other threads wrote to the streams while the game had the terminal, for the console.
static ELSEWHERE: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());
static WRITTEN: AtomicBool = AtomicBool::new(false);
/// Most writes of other threads that wait; the console keeps fewer lines than this.
const MOST_WAITING: usize = 4096;

fn written_elsewhere(shared: &Shared) {
    if !WRITTEN.load(Ordering::Acquire) {
        return;
    }
    let waiting = ELSEWHERE.lock().map_or_else(
        |_| Vec::new(),
        |mut waiting| {
            WRITTEN.store(false, Ordering::Release);
            std::mem::take(&mut *waiting)
        },
    );
    for (text, error) in waiting {
        write_to_console(shared, &text, error);
    }
}

fn write_to_console(shared: &Shared, text: &str, error: bool) {
    if error {
        console::write_error(shared, text);
    } else {
        console::write(shared, text);
    }
}

/// The engine of this thread if it has one, or `None` if the thread is ending.
fn current() -> Option<Option<Shared>> {
    ENGINE.try_with(|engine| engine.borrow().clone()).ok()
}

/// The engine of this thread, if it has one.
fn existing() -> Option<Shared> {
    current().flatten()
}

/// The engine, made with the settings of a plain `python game.py` if nothing set others.
pub(crate) fn shared() -> PyResult<Shared> {
    owner()?;
    pinned::adopt();
    let Some(current) = current() else {
        return Err(PyRuntimeError::new_err("te: this thread is ending"));
    };
    if let Some(shared) = current {
        written_elsewhere(&shared);
        return Ok(shared);
    }
    Python::attach(|py| {
        let script = host::runtime(py)?
            .call_method0("main_script")?
            .extract::<Option<PathBuf>>()?;
        create(py, script.as_deref(), CliOptions::default())
    })
}

/// Where `print` of the program goes while the engine does not own a terminal: the real standard
/// output, which `te._runtime` knows.
struct PyStream;

fn stream(call: &str, args: Option<String>) -> io::Result<()> {
    Python::attach(|py| {
        let written = host::runtime(py).and_then(|runtime| match args {
            Some(text) => runtime.call_method1(call, (text,)),
            None => runtime.call_method0(call),
        });
        written.map(drop).map_err(|error| {
            let failed = io::Error::other(error.to_string());
            host::lost(py, call, error);
            failed
        })
    })
}

impl Write for PyStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(bytes).into_owned();
        stream("write_real", Some(text))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        stream("flush_real", None)
    }
}

/// A question about a permission does not count for the watchdog.
struct Patient(permissions::StdinAsker);

impl Asker for Patient {
    fn ask(&mut self, question: &Question) -> Option<Answer> {
        host::without_deadline(|| self.0.ask(question))
    }

    fn watch_interrupts(&mut self, taken: Rc<dyn Fn() -> bool>) {
        self.0.watch_interrupts(taken);
    }

    fn interrupted(&mut self) -> bool {
        self.0.interrupted()
    }
}

/// Opens the terminal, refusing what is not one.
fn terminal(mut open: TerminalFactory) -> TerminalFactory {
    Box::new(move || {
        if !(io::stdout().is_terminal() && io::stdin().is_terminal()) {
            return Err(io::Error::other(
                "standard input and output are not a terminal (headless=True runs without one)",
            ));
        }
        if let Err(e) = te_core::logging::init_file(Path::new("logs/tern.log")) {
            tracing::warn!("no event log: {e}");
        }
        open()
    })
}

/// Makes the engine of the program whose main file is `script`.
fn create(py: Python<'_>, script: Option<&Path>, options: CliOptions) -> PyResult<Shared> {
    if CLOSED.get() {
        return Err(PyRuntimeError::new_err("te has been shut down"));
    }
    let project = match script {
        Some(script) if script.is_file() => Project::of_script(script),
        Some(folder) => Project::in_folder(folder),
        None => Project::in_folder("."),
    }
    .map_err(raise)?;
    for warning in &project.manifest.warnings {
        let message = format!("warning: {warning}\n");
        py.import("sys")?
            .getattr("stderr")?
            .call_method1("write", (message,))?;
    }
    let mut launch = Launch::new(project);
    launch.options = options;
    launch.stdout = Box::new(PyStream);
    launch.open_terminal = terminal(launch.open_terminal);
    launch.asker = Box::new(Patient(permissions::StdinAsker::default()));
    let shared = Shared::new(launch);
    session::on_ctrl_c_signal(&shared, || {
        Python::attach(|py| match py.check_signals() {
            Ok(()) => false,
            Err(error) => {
                SIGNALLED.set(Some(error));
                true
            }
        })
    });
    ENGINE.set(Some(shared.clone()));
    Ok(shared)
}

/// Whether Ctrl+C was typed, asked while a callback of the program runs.
pub(crate) fn ctrl_c_typed() -> bool {
    owner().is_ok() && existing().is_some_and(|shared| session::poll_ctrl_c(&shared))
}

/// Runs a part of the loop with the interpreter released, so that the other threads of the program
/// go on while the engine waits or draws.
pub(crate) fn detached<R>(py: Python<'_>, f: impl FnOnce() -> R) -> R {
    struct Here<T>(T);
    // SAFETY: `detach` runs the closure on this same thread; the bound only forbids carrying
    // Python references into it, and none is.
    unsafe impl<T> Send for Here<T> {}
    let f = Here(f);
    let result = py.detach(move || {
        let f = f;
        Here((f.0)())
    });
    result.0
}

/// How long a callback of this program may run.
fn budget(shared: &Shared) -> Option<Duration> {
    let ms = shared.project().manifest.watchdog_ms;
    let budget = ms.map_or(WATCHDOG, Duration::from_millis);
    (!budget.is_zero()).then_some(budget)
}

/// The exception of what `te.run` or `app.run` failed with.
fn run_error(py: Python<'_>, result: te_api::Result<()>) -> PyResult<()> {
    let signalled = SIGNALLED
        .try_with(|raised| raised.borrow_mut().take())
        .ok()
        .flatten();
    match result {
        Ok(()) => signalled.map_or(Ok(()), Err),
        Err(Error::Api(error)) => Err(signalled.unwrap_or_else(|| raise(error))),
        Err(Error::Script(error)) => Err(host::raise_script(py, &error)),
    }
}

// ----- What the module offers -----

/// Sets the engine up for a program run by `python -m te`.
#[pyfunction]
fn configure(py: Python<'_>, script: PathBuf, settings: &Bound<'_, PyDict>) -> PyResult<()> {
    owner()?;
    let get = |name: &str| -> PyResult<Option<Bound<'_, PyAny>>> {
        Ok(settings.get_item(name)?.filter(|v| !v.is_none()))
    };
    let flag = |name: &str| -> PyResult<bool> { get(name)?.map_or(Ok(false), |v| v.is_truthy()) };
    let size = match get("size")? {
        Some(value) => {
            let (cols, rows): (i64, i64) = value.extract()?;
            Some(check_size(cols, rows).map_err(raise)?)
        }
        None => None,
    };
    let mode = match get("mode")? {
        Some(v) => Some(ModeChoice::parse(&v.extract::<String>()?).map_err(raise)?),
        None => None,
    };
    let colors = match get("colors")? {
        Some(v) => Some(ColorChoice::parse(&v.extract::<String>()?).map_err(raise)?),
        None => None,
    };
    let number =
        |name: &str| -> PyResult<Option<u64>> { get(name)?.map(|v| v.extract()).transpose() };
    let snapshot: Option<PathBuf> = get("snapshot")?.map(|v| v.extract()).transpose()?;
    let keys: Option<String> = get("keys")?.map(|v| v.extract()).transpose()?;
    if let Some(keys) = &keys {
        te_api::headless::parse_keys(keys).map_err(raise)?;
    }
    let allow_files: Vec<PathBuf> = get("allow")?
        .map(|v| v.extract())
        .transpose()?
        .unwrap_or_default();
    let args: Vec<String> = get("args")?
        .map(|v| v.extract())
        .transpose()?
        .unwrap_or_default();
    let options = CliOptions {
        mode,
        colors,
        size,
        headless: flag("headless")? || snapshot.is_some(),
        frames: number("frames")?,
        snapshot,
        every: number("every")?,
        keys,
        seed: number("seed")?,
        reload: !flag("no_reload")?,
        audio: !flag("no_audio")?,
        allow_files,
        allow_read: Vec::new(),
        // Python has no native plugins: it loads what it needs with its own tools.
        allow_plugins: Vec::new(),
        overlay_on_error: flag("overlay_on_error")?,
        dev_keys: true,
        args,
    };
    if existing().as_ref().is_some_and(session::window_open) {
        return Err(PyRuntimeError::new_err("te: a window is open"));
    }
    drop(ENGINE.take());
    CLOSED.set(false);
    create(py, Some(&script), options)?;
    Ok(())
}

/// The settings that `te.run` and `te.App` share, from their arguments in this order: `title`,
/// `mode`, `fps`, `colors`, `size`, `fixed_hz`, `headless`. One that was left out stays unset, so
/// that `tern.toml` applies.
fn run_args(values: &[convert::Bound_<'_>], function: &str) -> PyResult<RunArgs> {
    let [title, mode, fps, colors, size, fixed_hz, headless] = values else {
        return Err(type_error("seven settings"));
    };
    let what = |name: &str| format!("{function}: {name}");
    let mut args = RunArgs {
        title: convert::optional_string(title, &what("title"))?,
        ..RunArgs::default()
    };
    if let Some(mode) = convert::optional_string(mode, &what("mode"))? {
        args.mode = Some(ModeChoice::parse(&mode).map_err(raise)?);
    }
    if let Some(fps) = convert::optional_integer(fps, &what("fps"))? {
        args.fps = Some(check_fps(fps).map_err(raise)?);
    }
    if let Some(colors) = convert::optional_string(colors, &what("colors"))? {
        args.colors = Some(ColorChoice::parse(&colors).map_err(raise)?);
    }
    if let Some(size) = size.as_ref().filter(|v| !v.is_none()) {
        let parts = convert::items(size)?;
        let [cols, rows] = &parts[..] else {
            return Err(type_error(what("size must be (cols, rows)")));
        };
        let cols = convert::integer(cols, &what("size"))?;
        let rows = convert::integer(rows, &what("size"))?;
        args.size = Some(check_size(cols, rows).map_err(raise)?);
    }
    if let Some(hz) = convert::optional_integer(fixed_hz, &what("fixed_hz"))? {
        args.fixed_hz = Some(check_fixed_hz(hz).map_err(raise)?);
    }
    if headless.as_ref().is_some_and(|v| !v.is_none()) {
        args.headless = Some(convert::truth_or(headless, false)?);
    }
    Ok(args)
}

/// `te.run(update=None, draw=None, *, ...)`.
#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn run(
    py: Python<'_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = convert::bind(
        args,
        kwargs,
        "te.run",
        &["update", "draw"],
        0,
        &[
            "title", "mode", "fps", "colors", "size", "fixed_hz", "headless",
        ],
    )?;
    let callbacks = Callbacks {
        update: convert::callback(&values[0], "te.run: update")?,
        draw: convert::callback(&values[1], "te.run: draw")?,
    };
    let settings = run_args(&values[2..], "te.run")?;
    let shared = shared()?;
    host::watch(py, budget(&shared))?;
    let result = detached(py, || {
        session::run(&shared, &mut PyHost, callbacks, settings)
    });
    run_error(py, result)
}

/// The payload of a `te.App`.
#[pyclass(frozen, module = "te._core")]
struct AppRef(AppId);

#[pyfunction]
#[pyo3(signature = (root, root_object, args, kwargs))]
fn app_new(
    root: &Bound<'_, NodeRef>,
    root_object: &Bound<'_, PyAny>,
    args: &Bound<'_, PyTuple>,
    kwargs: &Bound<'_, PyDict>,
) -> PyResult<AppRef> {
    let values = convert::bind(
        args,
        Some(kwargs),
        "te.App",
        &["title", "mode", "fps", "colors", "fixed_hz", "headless"],
        0,
        &[],
    )?;
    let mut values = values;
    values.insert(4, None);
    let settings = run_args(&values, "te.App")?;
    let shared = shared()?;
    let node = root.get().id()?;
    let object = host::obj(root_object);
    te_api::node::bind(&shared, &mut PyHost, node, &object);
    Ok(AppRef(app::new_app(&shared, node, settings)))
}

#[pyfunction]
fn app_run(
    py: Python<'_>,
    app: &Bound<'_, AppRef>,
    root_object: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let id = app.get().0;
    let root = host::obj(root_object);
    let shared = shared()?;
    host::watch(py, budget(&shared))?;
    let result = detached(py, || session::run_app(&shared, &mut PyHost, id, root));
    run_error(py, result)
}

#[pyfunction]
fn app_quit(app: &Bound<'_, AppRef>) -> PyResult<()> {
    app::quit_app(&shared()?, app.get().0);
    Ok(())
}

#[pyfunction]
fn app_paused(app: &Bound<'_, AppRef>) -> PyResult<bool> {
    Ok(app::paused(&shared()?, app.get().0))
}

#[pyfunction]
fn app_set_paused(app: &Bound<'_, AppRef>, paused: &Bound<'_, PyAny>) -> PyResult<()> {
    app::set_paused(&shared()?, app.get().0, paused.is_truthy()?);
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn quit(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    convert::bind(args, kwargs, "te.quit", &[], 0, &[])?;
    app::quit(&shared()?);
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn on_resize(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = convert::bind(args, kwargs, "te.on_resize", &["fn"], 1, &[])?;
    let function = convert::callback(&values[0], "te.on_resize: fn")?;
    app::on_resize(&shared()?, function);
    Ok(())
}

/// What the program writes to `sys.stdout` or `sys.stderr` while the engine's streams are in place.
/// From another thread than the engine's it waits for that thread.
#[pyfunction]
fn console_write(text: &str, error: bool) -> PyResult<()> {
    if on_engine_thread() {
        write_to_console(&shared()?, text, error);
    } else if let Ok(mut waiting) = ELSEWHERE.lock()
        && waiting.len() < MOST_WAITING
    {
        waiting.push((text.to_string(), error));
        WRITTEN.store(true, Ordering::Release);
    }
    Ok(())
}

/// Whether this is the thread of the engine, or no thread has used it yet. Asking does not make
/// this one the engine's.
#[pyfunction]
fn on_engine_thread() -> bool {
    // A fork that cannot use the engine has no console: what it writes goes to the real streams.
    !forked_child()
        && OWNER
            .get()
            .is_none_or(|owner| *owner == thread::current().id())
}

#[pyfunction]
fn console_flush() -> PyResult<()> {
    console::flush(&shared()?);
    Ok(())
}

/// Whether the engine owns a terminal now.
#[pyfunction]
fn window_open() -> bool {
    owner().is_ok() && existing().as_ref().is_some_and(session::window_open)
}

/// Ready to run the program again from the start (F5).
#[pyfunction]
fn restart() -> PyResult<()> {
    shared()?.restart();
    Ok(())
}

/// Shows an error that came with the terminal open and no window. Gives `"restart"`, `"quit"`,
/// `"interrupted"`, or `None` if there is no terminal.
#[pyfunction]
fn show_error(
    py: Python<'_>,
    error: &Bound<'_, PyBaseException>,
) -> PyResult<Option<&'static str>> {
    let shared = shared()?;
    let error = host::script_error(py, PyErr::from_value(error.clone().into_any()));
    host::watch(py, budget(&shared))?;
    let shown = detached(py, || session::show_error(&shared, &mut PyHost, error));
    match shown {
        Ok(after) => Ok(after.map(|after| match after {
            AfterError::Restart => "restart",
            AfterError::Quit => "quit",
            AfterError::Interrupted => "interrupted",
        })),
        Err(e) => Err(PyRuntimeError::new_err(e.to_string())),
    }
}

/// Gives back the terminal, if the engine has it.
#[pyfunction]
fn close() {
    if owner().is_ok()
        && let Some(shared) = existing()
    {
        session::close(&shared);
    }
}

/// Lets the engine and all it holds go, before the interpreter ends.
#[pyfunction]
fn shutdown() {
    if owner().is_err() {
        return;
    }
    close();
    CLOSED.set(true);
    drop(ENGINE.take());
    SIGNALLED.set(None);
}

/// Run in the child of a fork. If `te` had been used, the child cannot use it, and leaves alone
/// what belongs to its parent: the engine is not dropped, which would wait for threads that are not
/// there and end the decoders of the parent's videos. Says whether that is so.
#[pyfunction]
fn forked() -> bool {
    if OWNER.get().is_none() {
        return false;
    }
    FORKED.store(true, Ordering::Release);
    let _ = ENGINE.try_with(|engine| {
        if let Ok(mut engine) = engine.try_borrow_mut() {
            std::mem::forget(engine.take());
        }
    });
    true
}

/// Every name of `docs/API.md`, as the engine lists them.
#[pyfunction]
fn api_names() -> Vec<(&'static str, &'static str)> {
    use te_api::names::Group;
    te_api::names::all()
        .map(|(name, group)| {
            let group = match group {
                Group::Base => "base",
                Group::Scene2d => "scene2d",
                Group::Ui => "ui",
                Group::Later => "later",
            };
            (name, group)
        })
        .collect()
}

#[pyfunction]
fn check_keys(spec: &str) -> PyResult<()> {
    te_api::headless::parse_keys(spec)
        .map(drop)
        .map_err(|e| PyValueError::new_err(e.message))
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<AppRef>()?;
    macro_rules! add {
        ($($f:ident),*) => {
            $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
        };
    }
    add!(
        configure,
        run,
        app_new,
        app_run,
        app_quit,
        app_paused,
        app_set_paused,
        quit,
        on_resize,
        console_write,
        console_flush,
        on_engine_thread,
        window_open,
        restart,
        show_error,
        close,
        shutdown,
        forked,
        api_names,
        check_keys
    );
    Ok(())
}
