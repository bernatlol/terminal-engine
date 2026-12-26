//! What Home opens: the few things it can ask for, the `tern` command each one is, and the loop that shows
//! Home, runs what was chosen in the same terminal and shows Home again.
//!
//! Home cannot name a command. It asks for one of [`Action`] on a path, and the rest is decided here.

use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use te_term::saved::{self, Saved};

/// Set for a program that may end without ever opening a window: then `tern run` waits for Enter, so
/// that what it printed can be read before Home covers it.
pub const WAIT_VARIABLE: &str = "TERN_HOME_WAIT";

/// Names the event log for a `tern` that Home runs outside the folders of the user's programs, so that
/// no `logs/` folder appears where Home was started.
pub const LOG_VARIABLE: &str = "TERN_HOME_LOG";

/// What can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `tern run` of a project folder or a script.
    Run,
    /// `tern view` of a picture, a video, a sound or a model.
    View,
    /// `tern web`, at its start page or on a file.
    Web,
    /// The music player of the examples, with its songs or with a file or folder of the user's.
    Music,
    /// `tern doctor`.
    Doctor,
}

impl Action {
    pub fn parse(name: &str) -> Option<Action> {
        Some(match name {
            "run" => Action::Run,
            "view" => Action::View,
            "web" => Action::Web,
            "music" => Action::Music,
            "doctor" => Action::Doctor,
            _ => return None,
        })
    }
}

/// What Home asked to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub action: Action,
    /// Absolute.
    pub path: Option<PathBuf>,
    /// What to call it in messages.
    pub title: String,
}

/// The `tern` command of a request.
#[derive(Debug, PartialEq, Eq)]
pub struct Launch {
    pub args: Vec<OsString>,
    /// Where it runs, if not where Home does.
    pub folder: Option<PathBuf>,
    /// It may end without having opened a window (see [`WAIT_VARIABLE`]).
    pub may_only_print: bool,
    /// What it says is read before going back, also when all went well.
    pub wait: bool,
}

fn command(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// Makes the command of a request, or says why it cannot be opened. `examples` is the folder of the
/// example games and apps.
pub fn launch(request: &Request, examples: Option<&Path>) -> Result<Launch, String> {
    let path = request.path.as_deref();
    if let Some(path) = path {
        // What `tern` says about a file has its name in it.
        if path.to_string_lossy().chars().any(char::is_control) {
            return Err("Its name has control characters: rename it first.".to_string());
        }
        // Before anything is asked of it: a link may lead to another computer.
        let gone = || "It is not there any more.".to_string();
        let real = te_api::permissions::real_place(path).map_err(|e| match e.kind() {
            io::ErrorKind::PermissionDenied if e.raw_os_error().is_none() => {
                "It leads to another computer, which is not opened.".to_string()
            }
            _ => gone(),
        })?;
        if !real.exists() {
            return Err(gone());
        }
    }
    let needed = || path.ok_or_else(|| "Nothing was chosen.".to_string());
    let mut launch = Launch {
        args: Vec::new(),
        folder: None,
        may_only_print: false,
        wait: false,
    };
    match request.action {
        Action::Run => {
            let path = needed()?;
            let script = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("tern"));
            if !(path.is_dir() || script) {
                return Err("Only a project folder or a .tern script can be run.".to_string());
            }
            launch.args = command(&["run"]);
            launch.args.push(path.into());
            // The user's own programs run from their folder, as when one types `tern run` there.
            if !examples.is_some_and(|examples| path.starts_with(examples)) {
                let folder = if path.is_dir() {
                    Some(path)
                } else {
                    path.parent()
                };
                launch.folder = folder.map(Path::to_path_buf);
                launch.may_only_print = true;
            }
        }
        Action::View => {
            let path = needed()?;
            if !path.is_file() {
                return Err("Only a file can be shown.".to_string());
            }
            launch.args = command(&["view", "--"]);
            launch.args.push(path.into());
        }
        Action::Web => {
            launch.args = command(&["web"]);
            if let Some(path) = path {
                launch.args.push("--".into());
                launch.args.push(path.into());
            }
        }
        Action::Music => {
            let player = examples
                .map(|examples| examples.join("music"))
                .filter(|player| player.join("main.tern").is_file())
                .ok_or("The music player was not found with the examples.")?;
            launch.args = command(&["run"]);
            if let Some(path) = path {
                // Reading what the user chose, for this once: as when it is dropped on the player.
                let mut allow = OsString::from("read=");
                allow.push(path);
                launch.args.push("--allow".into());
                launch.args.push(allow);
            }
            launch.args.push(player.into());
            if let Some(path) = path {
                launch.args.push(path.into());
            }
        }
        Action::Doctor => {
            launch.args = command(&["doctor"]);
            launch.wait = true;
        }
    }
    Ok(launch)
}

/// How what was opened ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Done,
    /// Ctrl+C.
    Interrupted,
    /// It did not start: why.
    NotStarted(String),
    /// An exit status other than 0.
    Failed(String),
    /// Killed, or it crashed: it may have left the terminal as it was using it.
    Crashed(String),
}

impl Ended {
    /// What Home says about it, if anything.
    pub fn message(&self, title: &str) -> Option<String> {
        match self {
            Ended::Done | Ended::Interrupted => None,
            Ended::NotStarted(why) => Some(format!("{title}: {why}")),
            Ended::Failed(code) => Some(format!("{title} ended with an error ({code}).")),
            Ended::Crashed(how) => Some(format!("{title} stopped unexpectedly ({how}).")),
        }
    }
}

fn classify(status: ExitStatus) -> Ended {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            // SIGINT
            return if signal == 2 {
                Ended::Interrupted
            } else {
                Ended::Crashed(format!("signal {signal}"))
            };
        }
    }
    match status.code() {
        Some(0) => Ended::Done,
        Some(130) => Ended::Interrupted,
        Some(code) if cfg!(windows) && code as u32 >= 0x8000_0000 => {
            // STATUS_CONTROL_C_EXIT
            if code as u32 == 0xC000_013A {
                Ended::Interrupted
            } else {
                Ended::Crashed(format!("code 0x{:08X}", code as u32))
            }
        }
        Some(code) => Ended::Failed(format!("exit code {code}")),
        None => Ended::Crashed("no exit code".to_string()),
    }
}

/// Shows `message` under what was printed and waits for Enter, if there is somebody to press it.
pub fn wait_for_enter(message: &str) {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return;
    }
    // What was pressed before the message was there does not answer it.
    saved::flush_input();
    let mut out = io::stdout();
    let _ = write!(out, "\n{message}\nPress Enter to go back to Tern Home. ");
    let _ = out.flush();
    let _ = io::stdin().lock().read_line(&mut String::new());
    let _ = writeln!(out);
}

/// Where Home and what is its own write their log: in the user's data folder.
pub fn log_file(data_dir: Option<PathBuf>) -> Option<PathBuf> {
    data_dir.map(|dir| dir.join("logs").join("tern.log"))
}

/// Runs a command of `tern` in this terminal and waits for it to end. `log` is Home's own.
pub fn run(program: &Path, launch: &Launch, title: &str, log: Option<&Path>) -> Ended {
    let mut command = Command::new(program);
    command.args(&launch.args);
    if let Some(folder) = &launch.folder {
        command.current_dir(folder);
    }
    if launch.may_only_print {
        command.env(WAIT_VARIABLE, "1");
    } else {
        command.env_remove(WAIT_VARIABLE);
    }
    // A program of the user's own runs as `tern run` does in its folder, log and all.
    match log.filter(|_| launch.folder.is_none()) {
        Some(log) => command.env(LOG_VARIABLE, log),
        None => command.env_remove(LOG_VARIABLE),
    };
    let terminal = Saved::take();
    // Ctrl+C is for what runs now, not for Home.
    let _away = crate::script::away();
    let ended = match command.status() {
        Ok(status) => classify(status),
        Err(e) => return Ended::NotStarted(format!("it could not be started: {e}")),
    };
    terminal.restore(matches!(ended, Ended::Crashed(_)));
    match ended.message(title) {
        Some(message) => wait_for_enter(&message),
        None if launch.wait => wait_for_enter(""),
        None => {}
    }
    ended
}

/// How a showing of Home ended.
#[derive(Debug)]
pub enum Shown {
    /// Home was left, with this exit status.
    Quit(u8),
    /// Something is to be opened. `state` is what Home wants back afterwards.
    Open { request: Request, state: String },
}

/// The two things the loop does.
pub trait Desk {
    /// Shows Home, as `state` says it was, with a message about what was opened last.
    fn show(&mut self, state: &str, message: Option<&str>) -> Shown;
    /// Opens what was asked for, and returns when it has ended.
    fn open(&mut self, request: &Request) -> Ended;
}

/// Home, what it opens, Home again, until it is left.
pub fn desktop(desk: &mut impl Desk) -> u8 {
    let mut state = String::new();
    let mut message = None;
    loop {
        match desk.show(&state, message.as_deref()) {
            Shown::Quit(code) => return code,
            Shown::Open {
                request,
                state: kept,
            } => {
                state = kept;
                message = desk.open(&request).message(&request.title);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        shows: Vec<Shown>,
        seen: Vec<(String, Option<String>)>,
        ends: Vec<Ended>,
        opened: Vec<Action>,
    }

    impl Desk for Fake {
        fn show(&mut self, state: &str, message: Option<&str>) -> Shown {
            self.seen
                .push((state.to_string(), message.map(str::to_string)));
            self.shows.remove(0)
        }
        fn open(&mut self, request: &Request) -> Ended {
            self.opened.push(request.action);
            self.ends.remove(0)
        }
    }

    fn ask(action: Action, state: &str) -> Shown {
        Shown::Open {
            request: Request {
                action,
                path: None,
                title: "Pong".to_string(),
            },
            state: state.to_string(),
        }
    }

    #[test]
    fn home_comes_back_where_it_was_and_says_what_failed() {
        let mut fake = Fake {
            shows: vec![
                ask(Action::Run, "games"),
                ask(Action::Web, "apps"),
                ask(Action::View, "files"),
                ask(Action::Doctor, "apps"),
                Shown::Quit(3),
            ],
            seen: Vec::new(),
            ends: vec![
                Ended::Failed("exit code 1".to_string()),
                Ended::Done,
                Ended::Crashed("signal 9".to_string()),
                Ended::Interrupted,
            ],
            opened: Vec::new(),
        };
        assert_eq!(desktop(&mut fake), 3);
        let seen: Vec<(&str, Option<&str>)> = fake
            .seen
            .iter()
            .map(|(s, m)| (s.as_str(), m.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                ("", None),
                ("games", Some("Pong ended with an error (exit code 1).")),
                ("apps", None),
                ("files", Some("Pong stopped unexpectedly (signal 9).")),
                ("apps", None),
            ]
        );
        assert_eq!(
            fake.opened,
            [Action::Run, Action::Web, Action::View, Action::Doctor]
        );
    }

    fn request(action: Action, path: Option<&Path>) -> Request {
        Request {
            action,
            path: path.map(Path::to_path_buf),
            title: "it".to_string(),
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tern-home-launch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_request_is_one_command_of_tern() {
        let dir = folder("commands é");
        let examples = dir.join("examples");
        std::fs::create_dir_all(examples.join("music")).unwrap();
        std::fs::create_dir_all(examples.join("pong")).unwrap();
        std::fs::write(examples.join("music/main.tern"), "").unwrap();
        let mine = dir.join("my games");
        std::fs::create_dir(&mine).unwrap();
        std::fs::write(mine.join("game.tern"), "").unwrap();
        std::fs::write(mine.join("-x.png"), "").unwrap();
        let make = |action, path: Option<&Path>| {
            launch(&request(action, path), Some(&examples)).expect("a command")
        };
        let args = |launch: &Launch| -> Vec<String> {
            launch
                .args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let text = |path: &Path| path.to_string_lossy().into_owned();

        let example = make(Action::Run, Some(&examples.join("pong")));
        assert_eq!(args(&example), ["run", &text(&examples.join("pong"))]);
        assert_eq!((example.folder, example.may_only_print), (None, false));
        let own = make(Action::Run, Some(&mine.join("game.tern")));
        assert_eq!(args(&own), ["run", &text(&mine.join("game.tern"))]);
        assert_eq!(
            (own.folder.as_deref(), own.may_only_print),
            (Some(&*mine), true)
        );
        // A user's program gets no permission: it has what its own `tern.toml` says.
        assert!(!args(&make(Action::Run, Some(&mine))).contains(&"--allow".to_string()));
        assert_eq!(
            args(&make(Action::View, Some(&mine.join("-x.png")))),
            ["view", "--", &text(&mine.join("-x.png"))]
        );
        assert_eq!(args(&make(Action::Web, None)), ["web"]);
        assert_eq!(
            args(&make(Action::Music, None)),
            ["run", &text(&examples.join("music"))]
        );
        assert_eq!(
            args(&make(Action::Music, Some(&mine))),
            [
                "run",
                "--allow",
                &format!("read={}", text(&mine)),
                &text(&examples.join("music")),
                &text(&mine),
            ]
        );
        let doctor = make(Action::Doctor, None);
        assert_eq!(
            (args(&doctor), doctor.wait),
            (vec!["doctor".to_string()], true)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_cannot_be_opened_says_why() {
        let dir = folder("refused");
        std::fs::write(dir.join("a.txt"), "").unwrap();
        for (action, path, why) in [
            (Action::Run, Some(dir.join("a.txt")), "script"),
            (Action::Run, Some(dir.join("gone.tern")), "not there"),
            (Action::Run, None, "Nothing"),
            (Action::View, Some(dir.clone()), "file"),
            (Action::Music, None, "music player"),
            (Action::View, Some(dir.join("a\x1bb")), "control characters"),
        ] {
            let error = launch(&request(action, path.as_deref()), None).unwrap_err();
            assert!(error.contains(why), "{action:?}: {error}");
        }
        #[cfg(unix)]
        {
            let away = dir.join("away.png");
            std::os::unix::fs::symlink("//host.invalid/share/x.png", &away).unwrap();
            let error = launch(&request(Action::View, Some(&away)), None).unwrap_err();
            assert!(error.contains("another computer"), "{error}");
        }
        assert!(Action::parse("shell").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_program_that_cannot_be_started_is_said() {
        let launch = Launch {
            args: Vec::new(),
            folder: None,
            may_only_print: false,
            wait: false,
        };
        let ended = run(Path::new("/nowhere/tern"), &launch, "Pong", None);
        assert!(matches!(ended, Ended::NotStarted(_)), "{ended:?}");
    }
}
