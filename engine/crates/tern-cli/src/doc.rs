//! `tern doc`: the reference of the module `te` in the terminal or as a Markdown file.

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use tern_lsp::{api, doc};

/// Arguments of `tern doc`.
#[derive(clap::Args)]
pub struct DocArgs {
    /// What to explain, such as `te.text`, `ui.Button`, `Node` or `add`; everything when left out
    name: Option<String>,
    /// Write it as Markdown to this file (`-` for standard output)
    #[arg(long, value_name = "FILE")]
    markdown: Option<PathBuf>,
}

pub fn run_doc(args: &DocArgs) -> ExitCode {
    let name = args.name.as_deref();
    let text = match (&args.markdown, name) {
        (Some(_), _) => doc::markdown(name),
        (None, Some(name)) => doc::text(name),
        (None, None) => Some(doc::overview()),
    };
    let Some(text) = text else {
        let name = name.unwrap_or_default();
        let mut errors = io::stderr().lock();
        let _ = writeln!(errors, "error: the module te has nothing called '{name}'");
        let like = api().like(name);
        if !like.is_empty() {
            let _ = writeln!(errors, "names that look like it: {}", like.join(", "));
        }
        return ExitCode::FAILURE;
    };
    let written = match &args.markdown {
        Some(file) if file.as_os_str() != "-" => {
            std::fs::write(file, &text).map_err(|e| format!("cannot write {}: {e}", file.display()))
        }
        // A closed pipe, such as `tern doc | head`, is not a failure.
        _ => match io::stdout().write_all(text.as_bytes()) {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
            _ => Ok(()),
        },
    };
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "error: {e}");
            ExitCode::FAILURE
        }
    }
}
