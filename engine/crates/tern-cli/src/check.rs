//! `tern check` and `tern lsp`: the developer tools of `tern-lsp` on the command line.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Arguments of `tern check`.
#[derive(clap::Args)]
pub struct CheckArgs {
    /// Files, or folders whose `.tern` files are all checked
    #[arg(required = true)]
    files: Vec<PathBuf>,
}

/// Arguments of `tern lsp`.
#[derive(clap::Args)]
pub struct LspArgs {
    /// Accepted because some editors pass it; standard input and output is the only transport
    #[arg(long)]
    stdio: bool,
}

/// Deeply nested files are walked recursively.
const STACK_SIZE: usize = 16 * 1024 * 1024;

/// Exit code 0 when there is nothing to report, 1 when a file has errors, 2 when one cannot be read.
pub fn run_check(args: &CheckArgs) -> ExitCode {
    let files = args.files.clone();
    let worker = std::thread::Builder::new()
        .name("tern-check".into())
        .stack_size(STACK_SIZE)
        .spawn(move || check_all(&files));
    match worker.map(|handle| handle.join()) {
        Ok(Ok(code)) => ExitCode::from(code),
        _ => {
            let _ = writeln!(io::stderr(), "error: the check stopped unexpectedly");
            ExitCode::from(70)
        }
    }
}

fn check_all(paths: &[PathBuf]) -> u8 {
    let mut files = Vec::new();
    let mut code = 0;
    for path in paths {
        if path.is_dir() {
            code = code.max(crate::fmt::search(path, &mut files));
        } else {
            files.push(path.clone());
        }
    }
    files.iter().map(|f| check_file(f)).fold(code, u8::max)
}

fn check_file(path: &Path) -> u8 {
    let name = path.display().to_string();
    let mut errors = io::stderr().lock();
    let source = match std::fs::read(path).map(String::from_utf8) {
        Ok(Ok(source)) => source,
        Ok(Err(e)) => {
            let at = e.utf8_error().valid_up_to();
            let _ = writeln!(errors, "error: {name} is not valid UTF-8 (byte {at})");
            return 1;
        }
        Err(e) => {
            let _ = writeln!(errors, "error: cannot read {name}: {e}");
            return 2;
        }
    };
    let problems = tern_lsp::check_in(&source, &name, path.parent());
    for problem in &problems {
        let _ = write!(errors, "{}", problem.render(&name, &source));
    }
    u8::from(!problems.is_empty())
}

pub fn run_lsp() -> ExitCode {
    match tern_lsp::serve_stdio() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            let _ = writeln!(io::stderr(), "error: {e}");
            ExitCode::FAILURE
        }
    }
}
