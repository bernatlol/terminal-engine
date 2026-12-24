//! Running a program from start to end, as `tern run` does.

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use te_api::config::CliOptions;
use te_api::engine::TerminalFactory;
use te_api::permissions::{self, Access};
use te_api::project::Project;
use te_api::{Interrupt, Launch, Shared, session};
use tern_lang::{ErrorClass, Program, Vm};

use crate::print::{Failure, Real, Stream};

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

/// Reads and compiles the script, or says why it cannot and gives the exit code.
fn read(path: &Path) -> Result<Script, u8> {
    let name = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|e| {
        say(format_args!("error: cannot read {name}: {e}"));
        2
    })?;
    let source = String::from_utf8(bytes).map_err(|e| {
        let at = e.utf8_error().valid_up_to();
        say(format_args!("error: {name} is not valid UTF-8 (byte {at})"));
        1
    })?;
    let report = |errors: &[tern_lang::Diagnostic]| {
        let mut stderr = io::stderr().lock();
        for error in errors {
            let _ = write!(stderr, "{}", error.render(&source));
        }
        1
    };
    let module = tern_lang::parse(&source, &name).map_err(|errors| report(&errors))?;
    let program =
        tern_lang::compile(&module).map_err(|error| report(std::slice::from_ref(&*error)))?;
    Ok(Script {
        name,
        source,
        program,
    })
}

/// The script to run when a folder, or nothing, is named.
fn script_path(path: &Path) -> Result<PathBuf, u8> {
    let folder = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    if !folder.is_dir() {
        return Ok(path.to_path_buf());
    }
    let project = Project::in_folder(folder).map_err(|e| {
        say(format_args!("error: {}", e.message));
        2
    })?;
    let main = project.main_script();
    // Shown as it was named, not with the whole path of the disk.
    Ok(match main.strip_prefix(&project.root) {
        Ok(inside) if path.as_os_str().is_empty() => inside.to_path_buf(),
        Ok(inside) => folder.join(inside),
        Err(_) => main,
    })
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

/// Sets what a script may reach and when it has to stop.
fn guard(vm: &mut Vm, shared: &Shared, ctrl_c: Rc<dyn Fn() -> bool>) {
    let watchdog = te_api::watchdog::watchdog(shared);
    let engine = shared.clone();
    vm.set_interrupt_hook(
        1000,
        Box::new(move || {
            let interrupt = if ctrl_c() || session::poll_ctrl_c(&engine) {
                Interrupt::CtrlC
            } else if watchdog.expired() {
                Interrupt::Blocked
            } else {
                return None;
            };
            Some(interrupt.code())
        }),
    );
    // A project with a `tern.toml` says there what its files are; a script on its own reaches
    // what its user does, as with Python.
    if !shared.project().root.join("tern.toml").is_file() {
        return;
    }
    let engine = shared.clone();
    vm.set_permission_hook(Box::new(move |path, access| {
        let access = match access {
            tern_lang::Access::Read | tern_lang::Access::List => Access::Read,
            tern_lang::Access::Write | tern_lang::Access::Delete => Access::Write,
        };
        // Scripts name files from where they were started; the engine from the project.
        std::path::absolute(path).is_ok_and(|path| {
            path.to_str()
                .is_some_and(|path| permissions::check(&engine, "open", path, access).is_ok())
        })
    }));
}

/// Runs a program and gives the exit code of the process: 0 when it ends, 1 for an error of the
/// script, 2 for one of the call, 130 for Ctrl+C, or what `sys.exit` asked for. To be called on a
/// thread with a stack of [`tern_lang::SCRIPT_STACK_SIZE`].
pub fn run_script(request: RunRequest) -> u8 {
    let RunRequest {
        script,
        argv,
        options,
        machine,
        ctrl_c,
        stdout,
        on_window,
    } = request;
    let path = match script_path(&script) {
        Ok(path) => path,
        Err(code) => return code,
    };
    let mut script = match read(&path) {
        Ok(script) => script,
        Err(code) => return code,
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
    let mut launch = Launch::new(project);
    launch.options = options;
    launch.stdout = Box::new(Real {
        out: stdout,
        failure: failure.clone(),
    });
    launch.open_terminal = terminal(launch.open_terminal, on_window);
    let shared = Shared::new(launch);
    let signal = ctrl_c.clone();
    session::on_ctrl_c_signal(&shared, move || signal());
    let folder = path.parent().unwrap_or(Path::new("")).to_path_buf();
    let code = loop {
        let out = Stream::out(shared.clone(), failure.clone());
        let mut vm = machine(Box::new(out), &folder);
        vm.set_stderr(Box::new(Stream::err(shared.clone())));
        vm.set_argv(argv.clone());
        if let Some(seed) = seed {
            vm.set_random_seed(seed);
        }
        crate::register(&mut vm, shared.clone());
        guard(&mut vm, &shared, ctrl_c.clone());
        match execute(&mut vm, &script) {
            Outcome::Ended(code) => break code,
            Outcome::Restart => {
                drop(vm);
                shared.restart();
                script = match read(&path) {
                    Ok(script) => script,
                    Err(code) => break code,
                };
            }
        }
    };
    session::close(&shared);
    code
}

enum Outcome {
    Ended(u8),
    /// F5: run the program again from the start.
    Restart,
}

fn execute(vm: &mut Vm, script: &Script) -> Outcome {
    let module = vm.load_module(&script.program, "__main__", &script.name, &script.source);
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
        ErrorClass::Error if error.type_name == "KeyboardInterrupt" => 130,
        ErrorClass::Error | ErrorClass::Interrupted(_) => 1,
    };
    // An uncaught `SystemExit` says nothing unless it was given a message. The terminal is
    // restored by now.
    if !error.traceback.is_empty() {
        if let ErrorClass::Interrupted(code) = error.class
            && code == Interrupt::Blocked.code()
        {
            say("script blocked: it ran too long without coming back (watchdog_ms in tern.toml)");
        }
        say(&error.traceback);
    }
    Outcome::Ended(code)
}
