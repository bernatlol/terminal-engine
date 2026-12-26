//! Running a program from start to end, as `tern run` does.

use std::cell::Cell;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use te_api::config::CliOptions;
use te_api::console::without_controls;
use te_api::engine::TerminalFactory;
use te_api::permissions::{self, Access};
use te_api::project::Project;
use te_api::session::AfterError;
use te_api::{
    ApiResult, ErrorFrame, ErrorKind, Interrupt, Launch, ScriptError, ScriptHost, Shared, ledger,
    session,
};
use tern_lang::{ErrorClass, Permission, Program, Vm};

use crate::host::TernHost;
use crate::print::{Failure, Real, Stream};
use crate::reload;

/// Makes a machine that imports from a folder, the script's, and writes to the given stream.
pub type Machine = Box<dyn Fn(Box<dyn Write>, &Path) -> Vm>;

/// What the program that runs a script gives.
pub struct RunRequest {
    /// The script, or a folder: then its `[project] main`, else its `main.tern`.
    pub script: PathBuf,
    /// What the script finds in `sys.argv`.
    pub argv: Vec<String>,
    /// The options of the command line.
    pub options: CliOptions,
    /// Makes a machine that imports from the folder of the script.
    pub machine: Machine,
    /// Whether Ctrl+C arrived as a signal since the last time it was asked.
    pub ctrl_c: Rc<dyn Fn() -> bool>,
    /// The real standard output.
    pub stdout: Box<dyn Write>,
    /// Called before the terminal is taken, to start the log.
    pub on_window: Box<dyn FnMut()>,
}

/// A line on standard error. Unlike `eprintln!` it does not panic when that cannot be written.
fn say(message: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

/// A script that has been read and compiled.
struct Script {
    name: String,
    source: String,
    program: Program,
}

/// Why a script cannot run.
struct Unreadable {
    /// The exit code.
    code: u8,
    report: String,
    /// The line of the first mistake.
    line: Option<u32>,
}

/// Reads and compiles the script.
fn read(path: &Path) -> Result<Script, Unreadable> {
    let name = path.display().to_string();
    let unreadable = |code, report| Unreadable {
        code,
        report,
        line: None,
    };
    // The name may be the one that a stranger's tern.toml gives, and it goes to the terminal.
    let said = without_controls(&name);
    let bytes = te_pak::code_read(path)
        .map_err(|e| unreadable(2, format!("error: cannot read {said}: {e}\n")))?;
    let source = String::from_utf8(bytes).map_err(|e| {
        let at = e.utf8_error().valid_up_to();
        unreadable(1, format!("error: {said} is not valid UTF-8 (byte {at})\n"))
    })?;
    let mistakes = |errors: &[tern_lang::Diagnostic]| Unreadable {
        code: 1,
        report: errors.iter().map(|error| error.render(&source)).collect(),
        line: errors.first().map(|error| error.line),
    };
    let module = tern_lang::parse(&source, &name).map_err(|errors| mistakes(&errors))?;
    let program =
        tern_lang::compile(&module).map_err(|error| mistakes(std::slice::from_ref(&*error)))?;
    Ok(Script {
        name,
        source,
        program,
    })
}

/// An error on standard error, which by now is not the screen of a game.
fn report(text: &str) {
    // For a packed game, whose window may close with it: the log keeps what went wrong.
    tracing::error!("{}", text.trim_end());
    let _ = write!(io::stderr(), "{text}");
}

/// The script that `tern run` starts when a script, a folder, or nothing, is named: named as it
/// was, with no link followed.
pub fn script_of(path: &Path) -> ApiResult<PathBuf> {
    let folder = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    if !folder.is_dir() {
        return Ok(path.to_path_buf());
    }
    let project = Project::in_folder(folder)?;
    let main = project.main_script();
    // Shown as it was named, not with the whole path of the disk.
    Ok(match main.strip_prefix(&project.root) {
        Ok(inside) if path.as_os_str().is_empty() => inside.to_path_buf(),
        Ok(inside) => folder.join(inside),
        Err(_) => main,
    })
}

/// Whether the files that a program of this project reaches are limited to what a `tern.toml` says.
fn limits_files(project: &Project) -> bool {
    // A packed game is always held to its `tern.toml`: who runs it did not write it.
    project.built.is_some() || project.root.join("tern.toml").is_file()
}

/// Whether what `tern run` starts for `path`, a script or a project folder, is limited to what a
/// `tern.toml` says about files; if not, it reaches what its user does. Also `true` for what
/// `tern run` refuses to start because of its project, since nothing runs then.
pub fn runs_limited(path: &Path) -> bool {
    script_of(path)
        .and_then(Project::of_script)
        .map_or(true, |project| limits_files(&project))
}

/// Opens the terminal, refusing what is not one.
fn terminal(mut open: TerminalFactory, mut on_window: Box<dyn FnMut()>) -> TerminalFactory {
    Box::new(move || {
        if !(io::stdout().is_terminal() && io::stdin().is_terminal()) {
            return Err(io::Error::other(
                "standard input and output are not a terminal (--headless runs without one)",
            ));
        }
        on_window();
        open()
    })
}

/// Sets what a script may reach and when it has to stop. `limited` says whether its files are
/// limited, and `stopped` is raised by a Ctrl+C that ended a question about a permission where no
/// exception can say so.
fn guard(
    vm: &mut Vm,
    shared: &Shared,
    limited: bool,
    ctrl_c: Rc<dyn Fn() -> bool>,
    stopped: Rc<Cell<bool>>,
) {
    let watchdog = te_api::watchdog::watchdog(shared);
    let engine = shared.clone();
    let asked = stopped.clone();
    vm.set_interrupt_hook(
        1000,
        Box::new(move || {
            let interrupt = if asked.take() || ctrl_c() || session::poll_ctrl_c(&engine) {
                Interrupt::CtrlC
            } else if watchdog.expired() {
                Interrupt::Blocked
            } else {
                return None;
            };
            Some(interrupt.code())
        }),
    );
    let engine = shared.clone();
    vm.set_file_hook(Box::new(move |path, access| {
        let access = match access {
            tern_lang::Access::Read | tern_lang::Access::List => Access::Read,
            tern_lang::Access::Write => Access::Write,
            tern_lang::Access::Delete => Access::Delete,
        };
        // Scripts name files from where they were started; the engine from the project.
        let allowed = !limited
            || std::path::absolute(path).is_ok_and(|path| {
                path.to_str().is_some_and(|path| {
                    let checked = permissions::check(&engine, "open", path, access);
                    if matches!(&checked, Err(e) if e.kind == ErrorKind::KeyboardInterrupt) {
                        stopped.set(true);
                    }
                    checked.is_ok()
                })
            });
        match allowed {
            false => Permission::Denied,
            // A module body that a reload runs again does not write twice.
            true if matches!(access, Access::Write | Access::Delete)
                && ledger::reloading(&engine) =>
            {
                Permission::Discard
            }
            true => Permission::Allowed,
        }
    }));
}

/// Runs a program and gives the exit code of the process: 0 when it ends, 1 for an error of the
/// script, 2 for one of the call, 130 for Ctrl+C, or what `sys.exit` asked for. To be called on a
/// thread with a stack of [`tern_lang::SCRIPT_STACK_SIZE`].
pub fn run_script(request: RunRequest) -> u8 {
    run_script_with(request, |_| {})
}

/// As [`run_script`], with a last word on what the engine is given: a test brings its own terminal
/// and watches the frames.
pub fn run_script_with(request: RunRequest, adjust: impl FnOnce(&mut Launch)) -> u8 {
    let RunRequest {
        script,
        argv,
        options,
        machine,
        ctrl_c,
        stdout,
        on_window,
    } = request;
    let path = match script_of(&script) {
        Ok(path) => path,
        Err(e) => {
            say(format_args!("error: {}", e.message));
            return 2;
        }
    };
    let script = match read(&path) {
        Ok(script) => script,
        Err(unreadable) => {
            report(&unreadable.report);
            return unreadable.code;
        }
    };
    let project = match Project::of_script(&path) {
        Ok(project) => project,
        Err(e) => {
            say(format_args!("error: {}", e.message));
            return 2;
        }
    };
    for warning in &project.manifest.warnings {
        say(format_args!("warning: {warning}"));
    }
    let failure = Failure::default();
    let seed = options.seed.or(options.headless.then_some(0));
    // A program with the network takes data from others, who must not be able to choose keys that
    // collide: its runs are not reproducible anyway.
    let network = project.manifest.permissions.network;
    let mut launch = Launch::new(project);
    launch.options = options;
    launch.stdout = Box::new(Real {
        out: stdout,
        failure: failure.clone(),
    });
    launch.open_terminal = terminal(launch.open_terminal, on_window);
    adjust(&mut launch);
    let reload = launch.options.reload;
    let shared = Shared::new(launch);
    let signal = ctrl_c.clone();
    session::on_ctrl_c_signal(&shared, move || signal());
    let folder = path.parent().unwrap_or(Path::new("")).to_path_buf();
    // A project with a `tern.toml` says there what its files are; a script on its own reaches
    // what its user does, as with Python. Looked at once, before the program runs: one that was
    // limited stays so after F5, whatever it did to its `tern.toml` meanwhile.
    let limited = limits_files(&shared.project());
    let mut script = Ok(script);
    let code = loop {
        let out = Stream::out(shared.clone(), failure.clone());
        let mut vm = machine(Box::new(out), &folder);
        vm.set_stderr(Box::new(Stream::err(shared.clone())));
        vm.set_argv(argv.clone());
        if let Some(seed) = seed {
            vm.set_random_seed(seed);
        }
        match (network, seed) {
            (true, _) => vm.salt_tuple_hashes(),
            (false, Some(seed)) => vm.set_hash_seed(seed),
            (false, None) => {}
        }
        crate::register(&mut vm, shared.clone());
        if reload {
            reload::enable(&mut vm, &path);
        }
        let stopped = Rc::new(Cell::new(false));
        guard(&mut vm, &shared, limited, ctrl_c.clone(), stopped.clone());
        // After F5 the terminal is still the game's.
        if session::window_open(&shared) {
            TernHost::new(&mut vm).terminal_owned(true);
        }
        let outcome = match &script {
            Ok(script) => execute(&mut vm, &shared, &path, script),
            Err(unreadable) => unreadable_outcome(&mut vm, &shared, &path, unreadable),
        };
        match outcome {
            // The script ended before it could be stopped.
            Outcome::Ended(0) if stopped.get() => {
                say("KeyboardInterrupt");
                break 130;
            }
            Outcome::Ended(code) => break code,
            Outcome::Failed(code, text) => {
                session::close(&shared);
                report(&text);
                break code;
            }
            Outcome::Restart => {
                drop(vm);
                shared.restart();
                script = read(&path);
            }
        }
    };
    session::close(&shared);
    code
}

enum Outcome {
    Ended(u8),
    /// An error that is still to be reported, once the terminal is given back.
    Failed(u8, String),
    /// F5: run the program again from the start.
    Restart,
}

/// Shows an error that came with the terminal open and no window, so that the file can be put right
/// and run again with F5. Without a terminal it is only reported.
fn show(vm: &mut Vm, shared: &Shared, error: ScriptError, code: u8, text: String) -> Outcome {
    match session::show_error(shared, &mut TernHost::new(vm), error) {
        Ok(Some(AfterError::Restart)) => Outcome::Restart,
        Ok(Some(AfterError::Quit) | None) => Outcome::Failed(code, text),
        // As from the error screen of a window: the error is reported, and Ctrl+C is Ctrl+C.
        Ok(Some(AfterError::Interrupted)) => {
            Outcome::Failed(130, format!("{text}KeyboardInterrupt\n"))
        }
        Err(failed) => Outcome::Failed(code, format!("{text}{failed}\n")),
    }
}

/// What F5 does with a file that cannot run.
fn unreadable_outcome(
    vm: &mut Vm,
    shared: &Shared,
    path: &Path,
    unreadable: &Unreadable,
) -> Outcome {
    let frames = unreadable
        .line
        .map(|line| ErrorFrame {
            file: path.display().to_string(),
            line,
            function: "<module>".to_string(),
        })
        .into_iter()
        .collect();
    let error = ScriptError {
        message: unreadable.report.clone(),
        traceback: unreadable.report.clone(),
        frames,
        class: te_api::ErrorClass::Error,
        raised: None,
        kind: None,
    };
    show(
        vm,
        shared,
        error,
        unreadable.code,
        unreadable.report.clone(),
    )
}

fn execute(vm: &mut Vm, shared: &Shared, path: &Path, script: &Script) -> Outcome {
    let module = vm.load_module(&script.program, "__main__", &script.name, &script.source);
    reload::start(vm, module, path, &script.name, &script.source);
    let ran = vm.execute(module);
    // What the script printed before failing comes first.
    let flushed = vm.flush();
    let error = match ran {
        Ok(()) => {
            return Outcome::Ended(match flushed {
                Ok(()) => 0,
                Err(e) => {
                    say(e);
                    1
                }
            });
        }
        Err(error) => error,
    };
    let code = match error.class {
        ErrorClass::Interrupted(code) if code == Interrupt::Restart.code() => {
            return Outcome::Restart;
        }
        ErrorClass::Interrupted(code) if code == Interrupt::CtrlC.code() => 130,
        // The system keeps the low bits of the status.
        ErrorClass::Exit(status) => status as u8,
        ErrorClass::Error if error.keyboard_interrupt => 130,
        ErrorClass::Error | ErrorClass::Interrupted(_) => 1,
    };
    // With the terminal still open, this would be written on a screen that is about to go.
    let showable = code == 1 && session::window_open(shared);
    // An uncaught `SystemExit` says nothing unless it was given a message. The terminal is
    // restored by now.
    if error.traceback.is_empty() {
        return Outcome::Ended(code);
    }
    let blocked =
        matches!(error.class, ErrorClass::Interrupted(code) if code == Interrupt::Blocked.code());
    let mut text = String::new();
    if blocked {
        text.push_str(
            "script blocked: it ran too long without coming back (watchdog_ms in tern.toml)\n",
        );
    }
    text.push_str(error.traceback.trim_end_matches('\n'));
    text.push('\n');
    if showable {
        let shown = crate::host::engine_side(error);
        return show(vm, shared, shown, code, text);
    }
    // The terminal may still be open for an exit status of the script's own.
    Outcome::Failed(code, text)
}
