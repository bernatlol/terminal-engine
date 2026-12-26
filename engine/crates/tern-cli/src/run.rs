//! `tern run`: runs a Tern script, with the engine's module `te`.

use std::ffi::OsString;
use std::fmt::Display;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use te_api::config::{CliOptions, ColorChoice, ModeChoice, check_size};
use tern_bind::RunRequest;
use tern_lang::SCRIPT_STACK_SIZE;

use crate::{game, packages, script};

/// Arguments of `tern run`.
#[derive(clap::Args)]
pub struct RunArgs {
    /// The script to run (or a folder: then its main.tern, or a .ternpak made by `tern build`),
    /// then its own arguments, which it finds in `sys.argv`. The options of `tern run` go before
    /// the script.
    // One list, so that everything after the script is its own, what looks like an option too.
    #[arg(trailing_var_arg = true, value_name = "FILE [ARGS]")]
    command: Vec<OsString>,
    /// The most memory the script may take, such as 512M or 4G; 0 sets no limit
    #[arg(long, default_value = script::DEFAULT_MEMORY_LIMIT, value_parser = script::parse_size)]
    memory_limit: usize,
    /// Run without a terminal: virtual time, no window
    #[arg(long)]
    headless: bool,
    /// Stop after this many frames
    #[arg(long, value_name = "N")]
    frames: Option<u64>,
    /// The screen in cells, such as 80x24
    #[arg(long, value_name = "COLSxROWS", value_parser = parse_cells)]
    size: Option<(u16, u16)>,
    /// The drawing mode: auto, ascii, half, quadrant, sextant, braille, octant, mosaic or pixel
    #[arg(long, value_parser = |name: &str| ModeChoice::parse(name).map_err(|e| e.message))]
    mode: Option<ModeChoice>,
    /// The colors: auto, truecolor, 256, 16 or mono
    #[arg(long, value_parser = |name: &str| ColorChoice::parse(name).map_err(|e| e.message))]
    colors: Option<ColorChoice>,
    /// Write the last frame to this folder as frame.png, .txt and .ans; runs headless
    #[arg(long, value_name = "DIR")]
    snapshot: Option<PathBuf>,
    /// With --snapshot, also write every Nth frame
    #[arg(long, value_name = "N", requires = "snapshot")]
    every: Option<u64>,
    /// Keys of a headless run, as "10:space,20:+right,60:-right,65:ctrl+s,70:click@12,8"
    #[arg(long, value_name = "SPEC")]
    keys: Option<String>,
    /// The seed of `random`, and of the hash of text without the network (0 in headless runs)
    #[arg(long, value_name = "N")]
    seed: Option<u64>,
    /// Do not reload files that change
    #[arg(long)]
    no_reload: bool,
    /// Run without sound
    #[arg(long)]
    no_audio: bool,
    /// Allow without asking: files=PATH to read and write, read=PATH to read, plugin=SHA256 to load
    /// the native plugin with that digest
    #[arg(long, value_name = "files=PATH", value_parser = parse_allow)]
    allow: Vec<Allowed>,
    /// With --snapshot, draw the error screen into the picture of a script that fails
    #[arg(long, requires = "snapshot")]
    overlay_on_error: bool,
}

fn parse_cells(text: &str) -> Result<(u16, u16), String> {
    let wrong = || format!("'{text}' is not a size in cells: write something like 80x24");
    let (cols, rows) = text.split_once(['x', 'X']).ok_or_else(wrong)?;
    let cols = cols.parse().map_err(|_| wrong())?;
    let rows = rows.parse().map_err(|_| wrong())?;
    check_size(cols, rows).map_err(|e| e.message)
}

/// What an `--allow` gives.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Allowed {
    /// `files=PATH`: reading and writing.
    Files(PathBuf),
    /// `read=PATH`: reading only.
    Read(PathBuf),
    /// `plugin=SHA256`: loading the native plugin whose file has this digest.
    Plugin(String),
}

fn parse_allow(text: &str) -> Result<Allowed, String> {
    match text.split_once('=') {
        Some(("files", path)) if !path.is_empty() => Ok(Allowed::Files(path.into())),
        Some(("read", path)) if !path.is_empty() => Ok(Allowed::Read(path.into())),
        Some(("plugin", digest))
            if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok(Allowed::Plugin(digest.to_ascii_lowercase()))
        }
        Some(("plugin", _)) => Err(
            "write plugin= and the 64 digits of the SHA-256 of the file, \
                                    as the refusal to load it says them"
                .to_string(),
        ),
        _ => Err("write files=PATH, read=PATH or plugin=SHA256".to_string()),
    }
}

impl RunArgs {
    /// Whether no terminal is wanted.
    pub(crate) fn headless(&self) -> bool {
        self.headless || self.snapshot.is_some()
    }

    pub(crate) fn memory_limit(&self) -> usize {
        self.memory_limit
    }

    pub(crate) fn options(&self) -> CliOptions {
        CliOptions {
            mode: self.mode,
            colors: self.colors,
            size: self.size,
            headless: self.headless(),
            frames: self.frames,
            snapshot: self.snapshot.clone(),
            every: self.every,
            keys: self.keys.clone(),
            seed: self.seed,
            reload: !self.no_reload,
            audio: !self.no_audio,
            allow_files: self
                .allow
                .iter()
                .filter_map(|allowed| match allowed {
                    Allowed::Files(path) => Some(path.clone()),
                    Allowed::Read(_) | Allowed::Plugin(_) => None,
                })
                .collect(),
            allow_read: self
                .allow
                .iter()
                .filter_map(|allowed| match allowed {
                    Allowed::Read(path) => Some(path.clone()),
                    Allowed::Files(_) | Allowed::Plugin(_) => None,
                })
                .collect(),
            allow_plugins: self
                .allow
                .iter()
                .filter_map(|allowed| match allowed {
                    Allowed::Plugin(digest) => Some(digest.clone()),
                    Allowed::Files(_) | Allowed::Read(_) => None,
                })
                .collect(),
            overlay_on_error: self.overlay_on_error,
            dev_keys: true,
            args: self
                .command
                .iter()
                .skip(1)
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
        }
    }
}

/// Runs the script and returns the exit code: 0 when it finishes, 1 when it fails, 2 for a wrong
/// call, or what an uncaught `SystemExit` asks for.
pub fn run_script(args: &RunArgs) -> ExitCode {
    let path = PathBuf::from(args.command.first().cloned().unwrap_or_default());
    let mut argv: Vec<String> = args
        .command
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    if argv.is_empty() {
        argv.push("main.tern".to_string());
    }
    if game::is_pak(&path) {
        return game::run_pak(&path, args);
    }
    // Code of a package that is not what was added does not run.
    if let Err(message) = packages::verify_for(&path) {
        say(format_args!("error: {message}"));
        return ExitCode::FAILURE;
    }
    let windowed = Arc::new(AtomicBool::new(false));
    let opened = windowed.clone();
    let code = start(
        path,
        argv,
        args.options(),
        args.memory_limit,
        Box::new(move || {
            opened.store(true, Ordering::SeqCst);
            crate::init_log();
        }),
    );
    // Under `tern home`, which would cover at once what a program without a window printed.
    // Home itself waits after one that failed.
    if code == 0
        && !windowed.load(Ordering::SeqCst)
        && std::env::var_os(crate::home::WAIT_VARIABLE).is_some()
    {
        crate::home::wait_for_enter("The program ended.");
    }
    ExitCode::from(code)
}

/// Runs a script on a thread of its own, with a stack as large as the language needs, and gives the
/// exit code.
pub(crate) fn start(
    path: PathBuf,
    argv: Vec<String>,
    options: CliOptions,
    memory_limit: usize,
    on_window: Box<dyn FnMut() + Send>,
) -> u8 {
    if let Some(Err(e)) = options.keys.as_deref().map(te_api::headless::parse_keys) {
        say(format_args!("error: {}", e.message));
        return 2;
    }
    script::catch_ctrl_c();
    let worker = std::thread::Builder::new()
        .name("tern-script".into())
        .stack_size(SCRIPT_STACK_SIZE)
        .spawn(move || execute(path, argv, options, memory_limit, on_window));
    match worker.map(|handle| handle.join()) {
        Ok(Ok(code)) => code,
        Ok(Err(_)) => {
            say("error: the script thread stopped unexpectedly");
            70
        }
        Err(e) => {
            say(format_args!("error: cannot start the script thread: {e}"));
            70
        }
    }
}

/// A line on standard error. Unlike `eprintln!` it does not panic when that cannot be written, a
/// closed pipe for one: the exit code must still tell how the script ended.
fn say(message: impl Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

fn execute(
    path: PathBuf,
    argv: Vec<String>,
    options: CliOptions,
    memory_limit: usize,
    on_window: Box<dyn FnMut()>,
) -> u8 {
    // On a terminal every line must show at once; in a pipe, big blocks are faster.
    let stdout = io::stdout();
    let stdout: Box<dyn Write> = if stdout.is_terminal() {
        Box::new(stdout)
    } else {
        Box::new(BufWriter::with_capacity(64 * 1024, stdout))
    };
    tern_bind::run_script(RunRequest {
        script: path,
        argv,
        options,
        machine: Box::new(move |out, folder| script::machine(out, folder, memory_limit)),
        ctrl_c: Rc::new(script::take_ctrl_c),
        stdout,
        on_window,
    })
}
