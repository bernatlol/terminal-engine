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
    Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(["home", "--headless", "--size", "80x24", "--frames", "60"])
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
    // q is only a letter there.
    said(&home(&work, "5:e,10:tab,15:q", &[files.as_os_str()]));
    assert!(screen(&work).contains("Close Esc"), "{}", screen(&work));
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
