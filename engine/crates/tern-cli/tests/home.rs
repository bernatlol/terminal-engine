//! `tern home` without a terminal: what is on its screens and which command each thing it offers is. What
//! it does in a terminal is in `terminal.rs`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A folder of its own for one test, with spaces and letters that are not ASCII in its name.
fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("home {name} é"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    dir
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// `tern home --headless` on an 80 x 24 screen, with `keys`, keeping what it saves in `work`.
fn home(work: &Path, keys: &str, args: &[&std::ffi::OsStr]) -> Output {
    home_sized("80x24", work, keys, args)
}

fn home_sized(size: &str, work: &Path, keys: &str, args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(["home", "--headless", "--size", size, "--frames", "60"])
        .args(["--keys", keys, "--snapshot"])
        .arg(work.join("shot"))
        .args(args)
        .env("TERN_DATA_DIR", work.join("data"))
        .output()
        .expect("tern runs")
}

/// What it printed, after checking that it ended well and wrote no error.
fn said(output: &Output) -> String {
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && err.is_empty(),
        "{:?}\n{out}\n{err}",
        output.status.code()
    );
    out.replace('\r', "")
}

fn screen(work: &Path) -> String {
    std::fs::read_to_string(work.join("shot/frame.txt")).expect("a snapshot")
}

/// The command that Home would run, without the folder of the repository.
fn command(output: &str) -> String {
    let line = output
        .strip_prefix("Tern Home would run: tern ")
        .unwrap_or_else(|| panic!("nothing to run: {output:?}"))
        .trim_end();
    line.replace('\\', "/")
}

/// Keys that go `down` times down the list and press Enter.
fn choose(down: usize) -> String {
    let mut keys: Vec<String> = (0..down).map(|i| format!("{}:down", 5 + i)).collect();
    keys.push(format!("{}:enter", 8 + down));
    keys.join(",")
}

#[test]
fn every_example_is_offered() {
    let work = folder("examples");
    let mut offered = Vec::new();
    for (section, items) in [("1", 8), ("2", 8)] {
        for at in 0..items {
            let keys = format!("3:{section},{}", choose(at));
            let printed = said(&home(&work, &keys, &[]));
            // Files and the editor open nothing: they are screens of Home.
            if printed.is_empty() {
                continue;
            }
            let command = command(&printed);
            if let Some((_, name)) = command.split_once("examples/tern/") {
                offered.push(name.to_string());
            }
        }
    }
    offered.sort();
    offered.dedup();
    let mut examples: Vec<String> = std::fs::read_dir(repository().join("examples/tern"))
        .expect("the examples")
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    examples.sort();
    assert_eq!(offered, examples);
}

#[test]
fn the_apps_that_are_not_examples_are_commands_of_tern() {
    let work = folder("apps");
    for (at, expected) in [(4, "view -- "), (6, "web"), (7, "doctor")] {
        let printed = said(&home(&work, &format!("3:2,{}", choose(at)), &[]));
        let command = command(&printed);
        assert!(command.starts_with(expected), "{command}");
        if at == 4 {
            assert!(command.ends_with("examples/assets/house.obj"), "{command}");
        }
    }
}

#[test]
fn files_open_with_the_command_for_their_kind() {
    let work = folder("kinds");
    let files = work.join("my files");
    std::fs::create_dir_all(&files).expect("a folder");
    // In the order they are listed in, after `..`.
    for name in ["a.html", "b ñ.png", "c.obj", "d.ogg"] {
        std::fs::write(files.join(name), "").expect("a file");
    }
    for (at, expected) in ["web -- ", "view -- ", "view -- ", "view -- "]
        .iter()
        .enumerate()
    {
        let printed = said(&home(&work, &choose(at), &[files.as_os_str()]));
        let command = command(&printed);
        assert!(command.starts_with(expected), "{at}: {command}");
    }
    // M on a song plays it in the player of the examples, which may read it and nothing else.
    let printed = said(&home(
        &work,
        "5:down,6:down,7:down,10:m",
        &[files.as_os_str()],
    ));
    let command = command(&printed);
    assert!(
        command.starts_with("run --allow read=") && command.contains("examples/tern/music"),
        "{command}"
    );
}

#[test]
fn a_script_in_no_project_is_asked_about_before_it_runs() {
    let work = folder("trust");
    let files = work.join("files");
    std::fs::create_dir_all(&files).expect("a folder");
    std::fs::write(files.join("s.tern"), "print(1)\n").expect("a script");
    // R, and Enter on the button that has the focus, which cancels.
    let printed = said(&home(&work, "5:r,10:enter", &[files.as_os_str()]));
    assert_eq!(printed, "");
    let printed = said(&home(&work, "5:r", &[files.as_os_str()]));
    assert_eq!(printed, "");
    assert!(
        screen(&work).contains("scripts you trust."),
        "{}",
        screen(&work)
    );
    let printed = said(&home(&work, "5:r,10:right,15:enter", &[files.as_os_str()]));
    assert!(command(&printed).starts_with("run "), "{printed}");
}

#[test]
fn a_project_is_added_run_and_removed() {
    let work = folder("projects");
    let game = work.join("files").join("my game ü");
    std::fs::create_dir_all(&game).expect("a folder");
    std::fs::write(game.join("tern.toml"), "").expect("a project file");
    std::fs::write(game.join("main.tern"), "print(1)\n").expect("a script");
    let files = work.join("files");
    // A adds the selected project; it is then in the third section.
    assert_eq!(said(&home(&work, "5:a,10:3", &[files.as_os_str()])), "");
    assert!(screen(&work).contains("my game ü"), "{}", screen(&work));
    let printed = said(&home(&work, "3:3,10:enter", &[]));
    assert!(command(&printed).ends_with("files/my game ü"), "{printed}");
    // A folder that has gone is said, not run.
    std::fs::rename(&game, work.join("moved")).expect("moved");
    assert_eq!(said(&home(&work, "3:3,10:enter", &[])), "");
    assert!(screen(&work).contains("(missing)"), "{}", screen(&work));
    assert_eq!(said(&home(&work, "3:3,10:delete", &[])), "");
    assert!(
        screen(&work).contains("No projects yet"),
        "{}",
        screen(&work)
    );
}

#[test]
fn what_cannot_be_opened_is_said_on_the_screen() {
    let work = folder("broken");
    let empty = work.join("no examples");
    std::fs::create_dir_all(&empty).expect("a folder");
    let printed = said(&home(
        &work,
        "5:enter",
        &["--examples".as_ref(), empty.as_os_str()],
    ));
    assert_eq!(printed, "");
    assert!(
        screen(&work).contains("snake is not in the examples folder."),
        "{}",
        screen(&work)
    );

    let files = work.join("files");
    std::fs::create_dir_all(&files).expect("a folder");
    std::fs::write(files.join("a.bin"), [0u8, 1, 2]).expect("a file");
    assert_eq!(said(&home(&work, "5:enter", &[files.as_os_str()])), "");
    assert!(
        screen(&work).contains("not a text file"),
        "{}",
        screen(&work)
    );

    // A video, with no ffmpeg to be found.
    std::fs::remove_file(files.join("a.bin")).expect("removed");
    std::fs::write(files.join("a.mp4"), "").expect("a file");
    let output = Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(["home", "--headless", "--size", "80x24", "--frames", "30"])
        .args(["--keys", "5:enter", "--snapshot"])
        .arg(work.join("shot"))
        .arg(&files)
        .env("TERN_DATA_DIR", work.join("data"))
        .env("PATH", &empty)
        .output()
        .expect("tern runs");
    assert_eq!(said(&output), "");
    assert!(
        screen(&work).contains("needs ffmpeg to play"),
        "{}",
        screen(&work)
    );
}

#[test]
fn the_editor_saves_what_was_typed_and_keeps_the_rest() {
    let work = folder("editor");
    let files = work.join("files");
    std::fs::create_dir_all(&files).expect("a folder");
    let file = files.join("notes ñ.txt");
    std::fs::write(&file, "one\r\n\ttwo\r\n").expect("a file");
    let printed = said(&home(&work, "5:e,10:x,15:ctrl+s", &[files.as_os_str()]));
    assert_eq!(printed, "");
    assert_eq!(
        std::fs::read(&file).expect("the file"),
        b"xone\r\n\ttwo\r\n"
    );
    assert!(screen(&work).contains("Saved."), "{}", screen(&work));
    // Nothing else is left in the folder.
    assert_eq!(std::fs::read_dir(&files).expect("listed").count(), 1);
    // Leaving with a change that is not saved asks, and keeps the file meanwhile.
    said(&home(&work, "5:e,10:y,15:esc", &[files.as_os_str()]));
    assert!(
        screen(&work).contains("Discard changes"),
        "{}",
        screen(&work)
    );
    assert_eq!(
        std::fs::read(&file).expect("the file"),
        b"xone\r\n\ttwo\r\n"
    );
    // q is only a letter there, and on the buttons nothing.
    for keys in ["5:e,10:tab,15:q", "5:e,10:shift+tab,15:q"] {
        said(&home(&work, keys, &[files.as_os_str()]));
        assert!(screen(&work).contains("Close Esc"), "{}", screen(&work));
    }
}

#[test]
fn tab_in_the_editor_indents_and_presses_no_button() {
    let work = folder("tab");
    let files = work.join("files");
    std::fs::create_dir_all(&files).expect("a folder");
    let file = files.join("a.tern");
    std::fs::write(&file, "keep\n").expect("a file");
    // Once with the focus on "Save", Space saved.
    said(&home(
        &work,
        "5:e,10:x,15:tab,20:space",
        &[files.as_os_str()],
    ));
    assert_eq!(std::fs::read(&file).expect("the file"), b"keep\n");
    // Column 1 goes to column 4, and the space follows.
    assert!(screen(&work).contains("x    keep"), "{}", screen(&work));
    assert!(
        screen(&work).contains("Shift+Tab: buttons") && screen(&work).contains("(not saved)"),
        "{}",
        screen(&work)
    );
    // Shift+Tab leaves the text: the last button closes, which asks.
    said(&home(
        &work,
        "5:e,10:x,15:shift+tab,20:enter",
        &[files.as_os_str()],
    ));
    assert!(
        screen(&work).contains("Discard changes"),
        "{}",
        screen(&work)
    );
}

/// Lays out, in `work`, project folders whose program no `tern.toml` limits, each alone with the folder
/// that holds it: what is returned is the folder to start in.
fn unlimited(work: &Path, how: &str) -> PathBuf {
    let start = work.join(how).join("start");
    let project = start.join("project");
    let other = work.join(how).join("other");
    std::fs::create_dir_all(&project).expect("a folder");
    std::fs::create_dir_all(&other).expect("a folder");
    let write = |path: PathBuf, text: &str| std::fs::write(path, text).expect("a file");
    match how {
        "a main outside" => {
            write(
                project.join("tern.toml"),
                "[project]\nmain = \"../../other/start.tern\"\n",
            );
            write(other.join("start.tern"), "print(1)\n");
        }
        #[cfg(unix)]
        "a dangling tern.toml" => {
            std::os::unix::fs::symlink("nowhere", project.join("tern.toml")).expect("a link");
            write(project.join("main.tern"), "print(1)\n");
        }
        #[cfg(unix)]
        "a main that is a link" => {
            write(project.join("tern.toml"), "");
            write(other.join("main.tern"), "print(1)\n");
            std::os::unix::fs::symlink("../../other/main.tern", project.join("main.tern"))
                .expect("a link");
        }
        _ => unreachable!("{how}"),
    }
    start
}

#[test]
fn a_project_that_no_tern_toml_limits_is_asked_about() {
    let work = folder("unlimited");
    let cases: &[&str] = if cfg!(unix) {
        &[
            "a main outside",
            "a dangling tern.toml",
            "a main that is a link",
        ]
    } else {
        &["a main outside"]
    };
    for how in cases {
        let start = unlimited(&work, how);
        let start = [start.as_os_str()];
        // Its own list of projects, so that the one run from My projects is this case's.
        let work = work.join(how);
        // R, the Run button, and My projects after adding it.
        for keys in [
            "5:r",
            "5:tab,7:tab,9:tab,11:tab,13:enter",
            "5:a,10:3,15:enter",
        ] {
            let printed = said(&home(&work, keys, &start));
            assert_eq!(printed, "", "{how}, {keys}");
            assert!(
                screen(&work).contains("Run a script"),
                "{how}, {keys}: {}",
                screen(&work)
            );
        }
        // It runs once that is said.
        let printed = said(&home(&work, "5:r,10:right,15:enter", &start));
        assert!(command(&printed).starts_with("run "), "{how}: {printed}");
    }
}

#[test]
fn music_asks_before_it_reads_the_folder_shown() {
    let work = folder("music");
    let files = work.join("files");
    std::fs::create_dir_all(&files).expect("a folder");
    std::fs::write(files.join("a.txt"), "").expect("a file");
    // On a file that is no song, and on "..".
    for keys in ["5:m", "5:up,10:m"] {
        let printed = said(&home(&work, keys, &[files.as_os_str()]));
        assert_eq!(printed, "", "{keys}");
        assert!(
            screen(&work).contains("able to read everything in"),
            "{}",
            screen(&work)
        );
    }
    let printed = said(&home(&work, "5:m,10:right,15:enter", &[files.as_os_str()]));
    let command = command(&printed);
    assert!(
        command.starts_with("run --allow read=") && command.ends_with("/files"),
        "{command}"
    );
}

#[test]
fn an_error_goes_when_the_selection_moves() {
    let work = folder("stale");
    let files = work.join("files");
    std::fs::create_dir_all(&files).expect("a folder");
    std::fs::write(files.join("a.bin"), [0u8, 1, 2]).expect("a file");
    std::fs::write(files.join("b.txt"), "").expect("a file");
    said(&home(&work, "5:enter", &[files.as_os_str()]));
    assert!(
        screen(&work).contains("not a text file"),
        "{}",
        screen(&work)
    );
    for keys in ["5:enter,15:down", "5:enter,15:1"] {
        said(&home(&work, keys, &[files.as_os_str()]));
        assert!(
            !screen(&work).contains("not a text file"),
            "{keys}: {}",
            screen(&work)
        );
    }
}

#[test]
fn keys_and_buttons_fit_narrow_and_wide_screens() {
    let work = folder("sizes");
    let project = work.join("files").join("game");
    std::fs::create_dir_all(&project).expect("a folder");
    std::fs::write(project.join("tern.toml"), "").expect("a project file");
    let files = work.join("files");
    for size in ["60x18", "80x24", "120x30", "150x40"] {
        said(&home_sized(size, &work, "3:4", &[files.as_os_str()]));
        let shown = screen(&work);
        for button in ["Open", "Run", "Add project", "Music", "Places", "Up"] {
            assert!(shown.contains(&format!("[ {button} ]")), "{size}: {shown}");
        }
        assert!(
            shown.contains("Q: leave") || shown.contains("Q quit"),
            "{size}: {shown}"
        );
        for section in ["3:1", "3:2"] {
            said(&home_sized(size, &work, section, &[]));
            let shown = screen(&work);
            assert!(shown.contains("Q or Esc: leave"), "{size}: {shown}");
        }
        // The project that the first size adds stays listed.
        said(&home_sized(size, &work, "5:a,10:3", &[files.as_os_str()]));
        let shown = screen(&work);
        for button in ["Run", "Edit", "Folder", "Remove"] {
            assert!(shown.contains(&format!("[ {button} ]")), "{size}: {shown}");
        }
        assert!(shown.contains("Q: leave"), "{size}: {shown}");
    }
}

#[test]
fn a_new_file_is_made_and_edited() {
    let work = folder("new");
    let files = work.join("files");
    std::fs::create_dir_all(&files).expect("a folder");
    let printed = said(&home(
        &work,
        "5:n,10:a,11:.,12:p,13:y,15:enter,25:z,30:ctrl+s",
        &[files.as_os_str()],
    ));
    assert_eq!(printed, "");
    assert_eq!(std::fs::read(files.join("a.py")).expect("the file"), b"z");
}

#[test]
fn only_home_has_te_home() {
    let work = folder("module");
    let script = work.join("main.tern");
    std::fs::write(&script, "import te_home\n").expect("a script");
    std::fs::write(work.join("tern.toml"), "").expect("a project file");
    let output = Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(["run", "--headless"])
        .arg(&work)
        .env("TERN_DATA_DIR", work.join("data"))
        .output()
        .expect("tern runs");
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        said.contains("ModuleNotFoundError: No module named 'te_home'"),
        "{said}"
    );
}

#[test]
fn home_asks_for_a_terminal_and_a_folder_that_is_there() {
    for (args, word) in [
        (&["home"][..], "needs a terminal"),
        (&["home", "--headless", "no such folder"], "no folder"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tern"))
            .args(args)
            .output()
            .expect("tern runs");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(said.contains(word), "{said}");
    }
}

/// What `cmd` does with a launcher cannot be run on every system: these are the lines that matter,
/// in every launcher that takes what is dragged onto it.
#[test]
fn the_launcher_pauses_after_a_crash_and_runs_nothing_that_follows_it() {
    for name in [
        "Terminal Engine.bat",
        "View picture.bat",
        "View model.bat",
        "Web browser.bat",
        "Full web browser.bat",
        "Tern picture viewer.bat",
        "Music player.bat",
    ] {
        let text =
            std::fs::read_to_string(repository().join("play").join(name)).expect("the launcher");
        assert_eq!(
            text.matches('\n').count(),
            text.matches("\r\n").count(),
            "{name}"
        );
        let lines: Vec<&str> = text.lines().collect();
        let at = |line: &str| {
            lines
                .iter()
                .position(|&l| l == line)
                .unwrap_or_else(|| panic!("{name}: no line {line:?}"))
        };
        // A crash has a negative code, which "if errorlevel 1" lets pass.
        assert!(at("set \"CODE=%errorlevel%\"") < at("if not \"%CODE%\"==\"0\" pause"));
        // Every way out goes through the end, where a cmd started for this file is ended: a dropped
        // folder named `a&calc` arrives as the folder `a` and the command `calc`.
        let end = at(":end");
        assert!(
            lines[..end]
                .iter()
                .all(|line| !line.trim_start().starts_with("exit")),
            "{name}:\n{text}"
        );
        // The command line has quotes, which would otherwise be part of what is compared.
        assert!(end < at("set \"STARTED=!STARTED:\"=!\""));
        assert!(
            at("set \"STARTED=!STARTED:\"=!\"")
                < at("if not \"!STARTED:/c =!\"==\"!STARTED!\" exit %CODE%")
        );
    }
}
