//! `tern run`: runs a Tern script with the virtual machine and prints what it prints.

use std::ffi::OsString;
use std::fmt::Display;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tern_lang::{Diagnostic, SCRIPT_STACK_SIZE};

use crate::script;

/// Arguments of `tern run`.
#[derive(clap::Args)]
pub struct RunArgs {
    /// The script to run, then its own arguments, which it finds in `sys.argv`
    // One list, so that everything after the script is its own, what looks like an option too.
    #[arg(required = true, trailing_var_arg = true, value_name = "FILE [ARGS]")]
    command: Vec<OsString>,
    /// The most memory the script may take, such as 512M or 4G; 0 sets no limit
    #[arg(long, default_value = script::DEFAULT_MEMORY_LIMIT, value_parser = script::parse_size)]
    memory_limit: usize,
}

/// Runs the script and returns the exit code: 0 when it finishes, 1 when it fails, or what an
/// uncaught `SystemExit` asks for.
pub fn run_script(args: &RunArgs) -> ExitCode {
    // clap asks for one value at least.
    let path = PathBuf::from(args.command.first().cloned().unwrap_or_default());
    let argv: Vec<String> = args
        .command
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let memory_limit = args.memory_limit;
    script::catch_ctrl_c();
    let worker = std::thread::Builder::new()
        .name("tern-script".into())
        .stack_size(SCRIPT_STACK_SIZE)
        .spawn(move || execute(&path, argv, memory_limit));
    match worker.map(|handle| handle.join()) {
        Ok(Ok(code)) => ExitCode::from(code),
        Ok(Err(_)) => {
            say("error: the script thread stopped unexpectedly");
            ExitCode::from(70)
        }
        Err(e) => {
            say(format_args!("error: cannot start the script thread: {e}"));
            ExitCode::from(70)
        }
    }
}

/// A line on standard error. Unlike `eprintln!` it does not panic when that cannot be written, a
/// closed pipe for one: the exit code must still tell how the script ended.
fn say(message: impl Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

fn execute(path: &PathBuf, argv: Vec<String>, memory_limit: usize) -> u8 {
    let name = path.display().to_string();
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => {
            say(format_args!("error: cannot read {name}: {e}"));
            return 2;
        }
    };
    let source = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            say(format_args!(
                "error: {name} is not valid UTF-8 (byte {})",
                e.utf8_error().valid_up_to()
            ));
            return 1;
        }
    };

    let module = match tern_lang::parse(&source, &name) {
        Ok(module) => module,
        Err(errors) => {
            report(&errors, &source);
            return 1;
        }
    };
    let program = match tern_lang::compile(&module) {
        Ok(program) => program,
        Err(error) => {
            report(std::slice::from_ref(&*error), &source);
            return 1;
        }
    };

    // On a terminal every line must show at once; in a pipe, big blocks are faster.
    let stdout = io::stdout();
    let out: Box<dyn Write> = if stdout.is_terminal() {
        Box::new(stdout)
    } else {
        Box::new(BufWriter::with_capacity(64 * 1024, stdout))
    };
    let folder = path.parent().unwrap_or(Path::new(""));
    let mut vm = script::machine(out, folder, memory_limit);
    vm.set_argv(argv);
    match vm.run(&program, &name, &source) {
        Ok(()) => 0,
        Err(e) => {
            // What the script printed before failing comes first.
            let _ = vm.flush();
            match e.exit_status() {
                // An uncaught `SystemExit` says nothing unless it was given a message.
                Some(status) => {
                    let text = e.to_string();
                    if !text.is_empty() {
                        say(text);
                    }
                    // The system keeps the low bits of the status.
                    status as u8
                }
                // Stopped with Ctrl+C.
                None if e.interrupt_code().is_some() => {
                    say(e);
                    130
                }
                None => {
                    say(e);
                    1
                }
            }
        }
    }
}

fn report(errors: &[Diagnostic], source: &str) {
    let mut stderr = io::stderr().lock();
    for error in errors {
        let _ = write!(stderr, "{}", error.render(source));
    }
}
