//! `tern home`: a desktop inside the terminal.
//!
//! What is on the screen is a Tern program, `home/home.tern`, kept inside `tern`. To open something it
//! asks for one of a few actions ([`launch::Action`]) and closes its window; this command then runs that
//! `tern` command in the same terminal and, when it ends, runs the program again (ADR 028).

mod document;
mod files;
mod launch;
mod module;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use te_api::config::CliOptions;
use te_api::engine::TerminalFactory;
use te_api::project::Project;
use te_api::session;
use te_api::{Interrupt, Launch, Shared};
use tern_lang::{ErrorClass, SCRIPT_STACK_SIZE, Vm};

use crate::script;
use launch::{Desk, Ended, Request, Shown};

pub use launch::{LOG_VARIABLE, WAIT_VARIABLE, wait_for_enter};

/// The program of Home.
const SOURCE: &str = include_str!("../home/home.tern");

/// The name of its file in tracebacks.
const NAME: &str = "home.tern";

/// Arguments of `tern home`.
#[derive(clap::Args)]
pub struct HomeArgs {
    /// A folder to show in the file explorer
    folder: Option<PathBuf>,
    /// The folder of the example games and apps [default: examples/tern of the engine]
    #[arg(long, value_name = "DIR")]
    examples: Option<PathBuf>,
    /// Run without a terminal; what Home would open is printed instead of opened
    #[arg(long)]
    headless: bool,
    /// Stop after this many frames
    #[arg(long, value_name = "N")]
    frames: Option<u64>,
    /// The screen in cells, such as 80x24
    #[arg(long, value_name = "COLSxROWS", value_parser = crate::output::parse_size)]
    size: Option<(u16, u16)>,
    /// Write the last frame to this folder as frame.png, .txt and .ans; runs headless
    #[arg(long, value_name = "DIR")]
    snapshot: Option<PathBuf>,
    /// Keys of a headless run, as for `tern run`
    #[arg(long, value_name = "SPEC")]
    keys: Option<String>,
}

impl HomeArgs {
    fn headless(&self) -> bool {
        self.headless || self.snapshot.is_some()
    }

    fn options(&self) -> CliOptions {
        CliOptions {
            headless: self.headless(),
            frames: self.frames,
            size: self.size,
            snapshot: self.snapshot.clone(),
            keys: self.keys.clone(),
            seed: self.headless().then_some(0),
            reload: false,
            ..CliOptions::default()
        }
    }
}

/// The folders that may hold `examples/tern` for a program: its own, the repository whose `target` folder
/// it is in, and the one where it was built. Not every folder above it: one of those, such as the root of a
/// disk, may be anybody's to write in.
fn example_places(program: Option<&Path>, built: &Path) -> Vec<PathBuf> {
    let mut places = Vec::new();
    if let Some(own) = program.and_then(Path::parent) {
        places.push(own.to_path_buf());
        // `engine/target/release/tern`, or with the name of a target before the profile.
        let repository = own
            .ancestors()
            .skip(1)
            .take(2)
            .find(|folder| folder.ends_with("engine/target"))
            .and_then(|target| target.ancestors().nth(2));
        places.extend(repository.map(Path::to_path_buf));
    }
    places.push(built.to_path_buf());
    places
}

/// The folder of the examples: the one named, else the `examples/tern` of [`example_places`]. Never one
/// found from the current folder, which may be anybody's.
fn examples(named: Option<&Path>) -> Option<PathBuf> {
    let absolute = |path: &Path| std::path::absolute(path).ok();
    if let Some(named) = named {
        return absolute(named).filter(|path| path.is_dir());
    }
    let program = std::env::current_exe().ok();
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    example_places(program.as_deref(), &built)
        .into_iter()
        .map(|folder| folder.join("examples").join("tern"))
        .find(|folder| folder.join("pong").join("main.tern").is_file())
        .and_then(|folder| te_api::permissions::real_place(&folder).ok())
}

fn say(message: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

/// One showing of Home: its script, run from start to end.
fn script_run(options: CliOptions, mut home: module::Home) -> Shown {
    loop {
        // The folder of no project: Home reads no files of its own.
        let mut project = Project::bare(std::env::temp_dir());
        // Listing a large or slow folder is not a program that hangs.
        project.manifest.watchdog_ms = Some(0);
        let mut launch = Launch::new(project);
        launch.options = options.clone();
        launch.open_terminal = logged(launch.open_terminal);
        let shared = Shared::new(launch);
        session::on_ctrl_c_signal(&shared, script::take_ctrl_c);

        let mut vm = Vm::new(Box::new(io::stderr()));
        vm.set_memory_limit(Some(1 << 30));
        let engine = shared.clone();
        vm.set_interrupt_hook(
            1000,
            Box::new(move || {
                (script::take_ctrl_c() || session::poll_ctrl_c(&engine))
                    .then(|| Interrupt::CtrlC.code())
            }),
        );
        tern_bind::register(&mut vm, shared.clone());
        module::register(&mut vm);
        module::enter(home);

        let program = tern_lang::parse(SOURCE, NAME)
            .ok()
            .and_then(|module| tern_lang::compile(&module).ok())
            .expect("the script of Home compiles");
        let script = vm.load_module(&program, "__main__", NAME, SOURCE);
        let ran = vm.execute(script);
        let _ = vm.flush();
        session::close(&shared);
        drop(vm);
        home = module::leave().expect("Home was entered");

        let error = match ran {
            Ok(()) => {
                return match home.request.take() {
                    Some(request) => Shown::Open {
                        request,
                        state: std::mem::take(&mut home.keep),
                    },
                    None => Shown::Quit(0),
                };
            }
            Err(error) => error,
        };
        return match error.class {
            // F5 on the error screen.
            ErrorClass::Interrupted(code) if code == Interrupt::Restart.code() => {
                home.request = None;
                continue;
            }
            ErrorClass::Interrupted(_) => Shown::Quit(130),
            ErrorClass::Exit(status) => Shown::Quit(status as u8),
            ErrorClass::Error => {
                say(error.traceback.trim_end());
                Shown::Quit(if error.keyboard_interrupt { 130 } else { 1 })
            }
        };
    }
}

/// The log of Home, which is not in the folder it was started from.
fn log_file() -> Option<PathBuf> {
    launch::log_file(te_api::project::user_data_dir())
}

/// Opens the terminal, with the log started first.
fn logged(mut open: TerminalFactory) -> TerminalFactory {
    Box::new(move || {
        if let Some(log) = log_file()
            && let Err(e) = te_core::logging::init_file(&log)
        {
            say(format_args!("warning: no event log: {e}"));
        }
        open()
    })
}

/// Home on the terminal.
struct Terminal {
    options: CliOptions,
    examples: Option<PathBuf>,
    start: Option<PathBuf>,
    /// The `tern` to run.
    program: PathBuf,
}

impl Desk for Terminal {
    fn show(&mut self, state: &str, message: Option<&str>) -> Shown {
        script::forget_ctrl_c();
        let home = module::Home {
            state: state.to_string(),
            message: message.map(str::to_string),
            request: None,
            keep: String::new(),
            examples: self.examples.clone(),
            start: self.start.clone(),
            projects: files::Projects::new(te_api::project::user_data_dir()),
            document: None,
        };
        let options = self.options.clone();
        let shown = std::thread::Builder::new()
            .name("tern-home".into())
            .stack_size(SCRIPT_STACK_SIZE)
            .spawn(move || script_run(options, home))
            .map(std::thread::JoinHandle::join);
        let shown = match shown {
            Ok(Ok(shown)) => shown,
            Ok(Err(_)) => {
                say("error: Tern Home stopped unexpectedly");
                return Shown::Quit(70);
            }
            Err(e) => {
                say(format_args!("error: cannot start Tern Home: {e}"));
                return Shown::Quit(70);
            }
        };
        // Without a terminal nothing can be opened: it is said instead.
        match shown {
            Shown::Open { request, .. } if self.options.headless => {
                match launch::launch(&request, self.examples.as_deref()) {
                    Ok(launch) => {
                        let words: Vec<_> = launch
                            .args
                            .iter()
                            .map(|word| word.to_string_lossy())
                            .collect();
                        println!("Tern Home would run: tern {}", words.join(" "));
                        Shown::Quit(0)
                    }
                    Err(why) => {
                        say(format_args!("error: {why}"));
                        Shown::Quit(1)
                    }
                }
            }
            shown => shown,
        }
    }

    fn open(&mut self, request: &Request) -> Ended {
        match launch::launch(request, self.examples.as_deref()) {
            Ok(command) => launch::run(
                &self.program,
                &command,
                &request.title,
                log_file().as_deref(),
            ),
            Err(why) => Ended::NotStarted(why),
        }
    }
}

/// Runs `tern home` until it is left.
pub fn run_home(args: &HomeArgs) -> ExitCode {
    if let Some(Err(e)) = args.keys.as_deref().map(te_api::headless::parse_keys) {
        say(format_args!("error: {}", e.message));
        return ExitCode::from(2);
    }
    let start = match &args.folder {
        None => None,
        Some(folder) => match std::path::absolute(folder) {
            // A file that was dropped on the launcher: its folder.
            Ok(path) if path.is_file() => path.parent().map(Path::to_path_buf),
            Ok(path) if path.is_dir() => Some(path),
            _ => {
                say(format_args!(
                    "error: there is no folder {}",
                    files::shown(&folder.to_string_lossy())
                ));
                return ExitCode::from(2);
            }
        },
    };
    if !(args.headless() || io::stdout().is_terminal() && io::stdin().is_terminal()) {
        say(
            "error: tern home needs a terminal: standard input and output are not one \
             (--headless runs without one)",
        );
        return ExitCode::from(2);
    }
    if args.examples.as_ref().is_some_and(|path| !path.is_dir()) {
        say("error: --examples must name a folder");
        return ExitCode::from(2);
    }
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(e) => {
            say(format_args!("error: cannot find tern itself: {e}"));
            return ExitCode::from(70);
        }
    };
    script::catch_ctrl_c();
    let mut desk = Terminal {
        options: args.options(),
        examples: examples(args.examples.as_deref()),
        start,
        program,
    };
    ExitCode::from(launch::desktop(&mut desk))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_examples_are_not_looked_for_in_every_folder_above_the_program() {
        let built = Path::new("/built");
        let places = |program: &str| example_places(Some(Path::new(program)), built);
        let paths =
            |folders: &[&str]| -> Vec<PathBuf> { folders.iter().map(PathBuf::from).collect() };
        assert_eq!(
            places("/home/a/tools/tern"),
            paths(&["/home/a/tools", "/built"])
        );
        assert_eq!(
            places("/a/repo/engine/target/release/tern"),
            paths(&["/a/repo/engine/target/release", "/a/repo", "/built"])
        );
        assert_eq!(
            places("/a/repo/engine/target/some-triple/debug/tern"),
            paths(&[
                "/a/repo/engine/target/some-triple/debug",
                "/a/repo",
                "/built"
            ])
        );
        assert_eq!(example_places(None, built), paths(&["/built"]));
    }
}
