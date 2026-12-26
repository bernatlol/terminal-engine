//! Running a packed game: a standalone program that `tern build` made, or a `.ternpak` given to
//! `tern run`.
//!
//! The files of the game are read from the pak where it is. The game writes its saves, logs and
//! files in a folder of the user's, which is also its current folder.

use std::ffi::OsString;
use std::fmt::Display;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use te_api::config::CliOptions;
use te_api::console::without_controls;
use te_api::project::{Manifest, Project, user_data_dir};
use te_pak::Pak;
use te_pak::exe::{self, Payload};

use crate::run::{self, RunArgs};

/// The options of `tern run` that a standalone game takes before its own arguments, for testing.
const FLAGS: &[&str] = &[
    "--headless",
    "--no-audio",
    "--no-reload",
    "--overlay-on-error",
];
const WITH_VALUE: &[&str] = &[
    "--memory-limit",
    "--frames",
    "--size",
    "--mode",
    "--colors",
    "--snapshot",
    "--every",
    "--keys",
    "--seed",
    "--allow",
];

/// What `tern build` looks for in the program given with `--runtime`: that it can carry a game, and
/// that it is of this version. An older `tern` would take the pak for nothing and be the plain
/// `tern`.
pub const RUNTIME_MARK: &[u8] =
    concat!("\0tern-runtime ", env!("CARGO_PKG_VERSION"), " pak1\0").as_bytes();

/// Set for a game that opened a terminal for itself.
#[cfg(unix)]
const OWN_TERMINAL: &str = "TERN_GAME_TERMINAL";

#[derive(Parser)]
#[command(name = "game", no_binary_name = true, disable_help_flag = true)]
struct EngineLine {
    #[command(flatten)]
    run: RunArgs,
}

fn say(message: impl Display) {
    let _ = writeln!(io::stderr(), "{message}");
}

/// Whether `tern run` was given a pak rather than a script.
pub fn is_pak(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("ternpak"))
        && path.is_file()
}

/// `tern run game.ternpak args`.
pub fn run_pak(path: &Path, args: &RunArgs) -> ExitCode {
    let file = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let len = match std::fs::metadata(&file) {
        Ok(metadata) => metadata.len(),
        Err(e) => {
            say(format_args!("error: {}: {e}", path.display()));
            return ExitCode::from(2);
        }
    };
    let mut options = args.options();
    absolute_paths(&mut options);
    let mut argv = vec![path.display().to_string()];
    argv.append(&mut options.args);
    match play(file, 0, len, argv, options, args.memory_limit()) {
        Ok(played) => ExitCode::from(played.code),
        Err(message) => {
            say(format_args!("error: {}: {message}", path.display()));
            ExitCode::from(2)
        }
    }
}

/// When this program carries a game, plays it and gives the exit code; `None` when it is the plain
/// `tern`.
pub fn run_if_packed() -> Option<ExitCode> {
    // Keeps the mark whole in the program, where `tern build` of another system looks for it.
    std::hint::black_box(RUNTIME_MARK);
    let program = std::env::current_exe().ok()?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let payload = match exe::find(&program) {
        // A double click on a program that was cut short gives it no arguments.
        Ok(Payload::None) if args.is_empty() && exe::was_cut(&program).unwrap_or(false) => {
            Payload::Damaged
        }
        Ok(Payload::None) | Err(_) => return None,
        Ok(payload) => payload,
    };
    let (engine, _) = split_line(&args);
    let headless = engine.iter().filter_map(|arg| arg.to_str()).any(|arg| {
        let name = arg.split_once('=').map_or(arg, |(name, _)| name);
        matches!(name, "--headless" | "--snapshot")
    });
    if !headless && opened_in_a_terminal(&program, &args) {
        return Some(ExitCode::SUCCESS);
    }
    Some(match payload {
        Payload::Pak { start, len } => standalone(program, start, len, args),
        _ => refuse(
            "this file is damaged or not complete: download it again",
            !headless,
        ),
    })
}

/// Makes the paths of the command line whole, before the current folder is another one.
fn absolute_paths(options: &mut CliOptions) {
    let paths = options
        .snapshot
        .iter_mut()
        .chain(&mut options.allow_files)
        .chain(&mut options.allow_read);
    for path in paths {
        if let Ok(whole) = std::path::absolute(&path) {
            *path = whole;
        }
    }
}

/// Says why the game cannot start, and waits if the window would take the message with it.
fn refuse(message: &str, wait: bool) -> ExitCode {
    say(format_args!("error: {message}"));
    if wait {
        hold();
    }
    ExitCode::from(2)
}

/// Splits a command line into the options for the engine and the arguments of the game, which begin
/// at the first one that is not an option of the engine, or after `--`.
fn split_line(args: &[OsString]) -> (&[OsString], &[OsString]) {
    let mut at = 0;
    while let Some(arg) = args.get(at).and_then(|arg| arg.to_str()) {
        if arg == "--" {
            return (&args[..at], &args[at + 1..]);
        }
        let name = arg.split_once('=').map_or(arg, |(name, _)| name);
        if FLAGS.contains(&arg) || (name != arg && WITH_VALUE.contains(&name)) {
            at += 1;
        } else if WITH_VALUE.contains(&arg) {
            at += 2;
        } else {
            break;
        }
    }
    let at = at.min(args.len());
    (&args[..at], &args[at..])
}

fn standalone(program: PathBuf, start: u64, len: u64, args: Vec<OsString>) -> ExitCode {
    let (engine, game) = split_line(&args);
    let line = match EngineLine::try_parse_from(engine) {
        Ok(line) => line.run,
        Err(e) => {
            let _ = e.print();
            hold();
            return ExitCode::from(2);
        }
    };
    let mut options = line.options();
    absolute_paths(&mut options);
    let mut argv = vec![program.display().to_string()];
    argv.extend(game.iter().map(|arg| arg.to_string_lossy().into_owned()));
    let headless = line.headless();
    let played = play(program, start, len, argv, options, line.memory_limit());
    match played {
        Ok(played) => {
            let failed = !matches!(played.code, 0 | 130);
            // What a program without a window printed would be gone with the console.
            if !headless && (failed || !played.window) {
                if failed {
                    say(format_args!(
                        "\nThe game stopped with an error. It is also written in {}",
                        played.folder.join("logs").join("tern.log").display()
                    ));
                }
                hold();
            }
            ExitCode::from(played.code)
        }
        Err(message) => refuse(&message, !headless),
    }
}

/// How a game ended.
struct Played {
    code: u8,
    /// The game folder.
    folder: PathBuf,
    /// Whether it took over the terminal.
    window: bool,
}

/// A name for the folder of a game: readable, and told apart from others that read the same. With
/// an `id` it is told apart from others of the same name too, and its longer hash is never the
/// folder of a game without one.
fn folder_name(name: &str, id: Option<&str>) -> String {
    let readable: String = name
        .chars()
        .take(40)
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let Some(id) = id else {
        let hash = name.bytes().fold(0x811c_9dc5u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        return format!("{readable}-{hash:08x}");
    };
    // FNV-1a of 64 bits, with a byte between the two that neither text can hold.
    let bytes = name.bytes().chain([0xff]).chain(id.bytes());
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{readable}-{hash:016x}")
}

/// An argument that names a file or folder of the current folder, as its whole path: the game runs
/// in another folder.
fn whole(arg: String) -> String {
    let path = Path::new(&arg);
    if path.is_relative()
        && !arg.starts_with('-')
        && path.exists()
        && let Ok(whole) = std::path::absolute(path)
    {
        return whole.display().to_string();
    }
    arg
}

/// Mounts the pak that takes `len` bytes of `file` from `start` on, and runs its main script.
/// `argv[0]` is the game, and the rest its arguments.
fn play(
    file: PathBuf,
    start: u64,
    len: u64,
    mut argv: Vec<String>,
    mut options: CliOptions,
    memory_limit: usize,
) -> Result<Played, String> {
    let pak = Pak::open_range(&file, start, len).map_err(|e| e.to_string())?;
    let manifest = Manifest::of_pak(&pak).map_err(|e| e.message)?;
    let name = manifest.name.unwrap_or_else(|| {
        let stem = file.file_stem().unwrap_or_default();
        stem.to_string_lossy().into_owned()
    });
    let data = user_data_dir().ok_or(
        "there is no user folder to keep the files of the game in: set TERN_DATA_DIR to a folder",
    )?;
    let folder = data
        .join("games")
        .join(folder_name(&name, manifest.id.as_deref()));
    let cannot = |e: io::Error| format!("cannot use {}: {e}", folder.display());
    std::fs::create_dir_all(&folder).map_err(cannot)?;
    let root = Project::bare(&folder).root;
    argv = argv
        .into_iter()
        .enumerate()
        .map(|(at, arg)| if at == 0 { arg } else { whole(arg) })
        .collect();
    // What finds the user folder later must find the same one from the game folder.
    // SAFETY: no other thread has been started yet, so none can be reading the environment.
    unsafe { std::env::set_var("TERN_DATA_DIR", &data) };
    std::env::set_current_dir(&root).map_err(cannot)?;
    if !te_pak::mount(root.clone(), pak, file) {
        return Err("another game is mounted already".to_string());
    }
    let game = te_pak::game().ok_or("the game could not be mounted")?;
    let project = Project::packed(game).map_err(|e| e.message)?;
    let main = project.main_script();
    let name = game
        .name_of(&main)
        .filter(|name| game.pak().has_file(name))
        .ok_or_else(|| {
            // The name is the pak's to choose, and this goes to the terminal.
            let main = project.manifest.main.as_deref().unwrap_or("main.tern");
            format!("there is no {} in the game", without_controls(main))
        })?;
    crate::init_log();
    options.reload = false;
    options.args = argv.iter().skip(1).cloned().collect();
    let window = Arc::new(AtomicBool::new(false));
    let opened = window.clone();
    let code = run::start(
        PathBuf::from(name),
        argv,
        options,
        memory_limit,
        Box::new(move || opened.store(true, Ordering::Relaxed)),
    );
    Ok(Played {
        code,
        folder: root,
        window: window.load(Ordering::Relaxed),
    })
}

/// Waits for Enter when the window of the console closes as soon as this program ends, as after a
/// double click.
fn hold() {
    if !(io::stdin().is_terminal() && io::stderr().is_terminal() && console_is_ours()) {
        return;
    }
    say("\nPress Enter to close.");
    let _ = io::stdin().read_line(&mut String::new());
}

/// Whether no other program, such as a shell, is on the console: it was opened for this one.
#[cfg(windows)]
fn console_is_ours() -> bool {
    let mut processes = [0u32; 2];
    // SAFETY: the list has room for the two that are asked for.
    let count = unsafe {
        windows_sys::Win32::System::Console::GetConsoleProcessList(processes.as_mut_ptr(), 2)
    };
    count == 1
}

/// Whether the terminal was opened to run this program: then it leads its session, which it does not
/// when a shell started it.
#[cfg(unix)]
fn console_is_ours() -> bool {
    // SAFETY: neither call takes or gives anything but numbers.
    let leads = unsafe { libc::getsid(0) == libc::getpid() };
    leads || std::env::var_os(OWN_TERMINAL).is_some()
}

/// A double click in a file manager of Linux starts a program with no terminal at all. When that is
/// what happened, starts the game again in a new terminal and says so.
#[cfg(target_os = "linux")]
fn opened_in_a_terminal(program: &Path, args: &[OsString]) -> bool {
    use std::os::unix::fs::FileTypeExt;
    use std::process::Command;

    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let terminal =
        io::stdin().is_terminal() || io::stdout().is_terminal() || io::stderr().is_terminal();
    // A file manager gives no input at all; a script that runs the game gives a pipe or a file.
    let no_input =
        std::fs::metadata("/proc/self/fd/0").is_ok_and(|m| m.file_type().is_char_device());
    if terminal || !no_input || set(OWN_TERMINAL) || !(set("DISPLAY") || set("WAYLAND_DISPLAY")) {
        return false;
    }
    if output_is_redirected() {
        return false;
    }
    // Each with what goes before the command to run.
    const TERMINALS: &[(&str, &[&str])] = &[
        ("xdg-terminal-exec", &[]),
        ("x-terminal-emulator", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("konsole", &["-e"]),
        ("xfce4-terminal", &["-x"]),
        ("kitty", &[]),
        ("alacritty", &["-e"]),
        ("foot", &[]),
        ("xterm", &["-e"]),
    ];
    TERMINALS.iter().any(|(terminal, before)| {
        Command::new(terminal)
            .args(*before)
            .arg(program)
            .args(args)
            .env(OWN_TERMINAL, "1")
            .spawn()
            .is_ok()
    })
}

/// Whether standard output was sent to a file on purpose, where it is to stay. A desktop session
/// may send that of all it starts to its log, errors included: a log that has something in it.
#[cfg(target_os = "linux")]
fn output_is_redirected() -> bool {
    use std::os::unix::fs::MetadataExt;

    let file = |number: u8| std::fs::metadata(format!("/proc/self/fd/{number}")).ok();
    let Some(out) = file(1).filter(std::fs::Metadata::is_file) else {
        return false;
    };
    let errors_too = file(2).is_some_and(|e| (e.dev(), e.ino()) == (out.dev(), out.ino()));
    !errors_too || out.len() == 0
}

#[cfg(not(target_os = "linux"))]
fn opened_in_a_terminal(_program: &Path, _args: &[OsString]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_of_the_engine_come_first() {
        let line = |args: &[&str]| {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            let (engine, game) = split_line(&args);
            let text = |part: &[OsString]| {
                part.iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            (text(engine), text(game))
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(line(&[]), pair("", ""));
        assert_eq!(
            line(&[
                "--headless",
                "--frames",
                "3",
                "--size=80x24",
                "a",
                "--headless"
            ]),
            pair("--headless --frames 3 --size=80x24", "a --headless")
        );
        assert_eq!(line(&["--level", "2"]), pair("", "--level 2"));
        assert_eq!(
            line(&["--headless", "--", "--seed", "1"]),
            pair("--headless", "--seed 1")
        );
        assert_eq!(line(&["--frames"]), pair("--frames", ""));
    }

    #[test]
    fn folders_of_games_keep_their_names_apart() {
        let folder = |name: &str| folder_name(name, None);
        let name = folder("My Game: 2/..");
        assert!(name.starts_with("My_Game__2___-"), "{name}");
        assert_ne!(folder("a b"), folder("a_b"));
        assert!(folder(&"x".repeat(500)).len() < 60);
        assert!(te_pak::check_name(&folder("CON")).is_ok());

        // The same name with an id is another game, and each id is one.
        let notes = folder("notes");
        let first = folder_name("notes", Some("1"));
        assert!(first.starts_with("notes-") && first != notes, "{first}");
        assert_ne!(first, folder_name("notes", Some("2")));
        assert_ne!(first, folder_name("other", Some("1")));
        assert_eq!(first, folder_name("notes", Some("1")));
        assert!(folder_name(&"x".repeat(500), Some(&"y".repeat(500))).len() < 60);
    }

    #[test]
    fn every_option_of_the_list_is_one_of_tern_run() {
        for flag in FLAGS {
            // `--overlay-on-error` asks for `--snapshot`.
            let args = [*flag, "--snapshot", "x"];
            assert!(EngineLine::try_parse_from(args).is_ok(), "{flag}");
        }
        for option in WITH_VALUE {
            let value = match *option {
                "--size" => "80x24",
                "--mode" => "ascii",
                "--colors" => "256",
                "--allow" => "files=x",
                _ => "1",
            };
            // `--every` asks for `--snapshot`.
            let args = ["--snapshot", "x", option, value];
            let args = if *option == "--snapshot" {
                &args[2..]
            } else {
                &args[..]
            };
            assert!(EngineLine::try_parse_from(args).is_ok(), "{option}");
        }
    }
}
