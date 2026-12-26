//! `tern new`: each template makes a project that runs, and nothing is written over.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// An empty folder of its own for one test.
fn scratch(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("new-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    folder
}

fn tern(folder: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(args)
        .current_dir(folder)
        // What a program saves stays out of the user's folder.
        .env("TERN_DATA_DIR", folder.join("saves"))
        .output()
        .expect("tern runs")
}

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn succeeds(folder: &Path, args: &[&str]) -> String {
    let output = tern(folder, args);
    assert!(output.status.success(), "{args:?}:\n{}", said(&output));
    said(&output)
}

/// Makes a project from a template and runs it with some keys, without a terminal.
fn template(template: &str, keys: &str) -> PathBuf {
    let work = scratch(template);
    let made = succeeds(&work, &["new", "my-game", "--template", template]);
    assert!(made.contains("tern run my-game"), "{made}");
    let project = work.join("my-game");
    for file in ["main.tern", "tern.toml", "assets/.gitkeep", ".gitignore"] {
        assert!(project.join(file).is_file(), "{file}");
    }
    for file in ["main.tern", "tern.toml"] {
        let text = std::fs::read_to_string(project.join(file)).expect("written");
        assert!(!text.contains("{{") && text.contains("my-game"), "{file}");
    }
    // Each project is drawn an identity of its own.
    let id = |folder: &Path| {
        let text = std::fs::read_to_string(folder.join("tern.toml")).expect("written");
        let line = text.lines().find_map(|line| line.strip_prefix("id = "));
        line.expect("an id").to_string()
    };
    succeeds(&work, &["new", "other/my-game", "--template", template]);
    assert_ne!(id(&project), id(&work.join("other/my-game")));
    let run = [
        "run",
        "--headless",
        "--frames",
        "60",
        "--size",
        "80x24",
        "--keys",
        keys,
        "my-game",
    ];
    assert_eq!(succeeds(&work, &run), "", "{template} prints nothing");
    succeeds(&work, &["check", "my-game/main.tern"]);
    work
}

#[test]
fn the_2d_template_runs() {
    template("2d", "2:+right,20:-right,25:+down,40:-down");
}

#[test]
fn the_3d_template_runs() {
    template("3d", "2:+w,20:-w,25:+left,40:-left");
}

#[test]
fn the_app_template_runs_and_saves() {
    // Adds a task, marks it and deletes the one above.
    let keys = "2:a,5:h,8:i,11:enter,14:space,17:up,20:d";
    let work = template("app", keys);
    let saves: Vec<PathBuf> = std::fs::read_dir(work.join("saves/saves"))
        .expect("a folder of saves")
        .map(|entry| entry.expect("an entry").path().join("tasks.json"))
        .collect();
    assert_eq!(saves.len(), 1);
    let tasks = std::fs::read_to_string(&saves[0]).expect("the tasks");
    let tasks: String = tasks.split_whitespace().collect();
    assert_eq!(tasks, r#"[["Readmain.tern",false],["hi",true]]"#);
}

#[test]
fn the_2d_template_is_the_usual_one() {
    let work = scratch("usual");
    succeeds(&work, &["new", "plain"]);
    succeeds(&work, &["new", "named", "--template", "2d"]);
    let script = |name: &str| {
        std::fs::read_to_string(work.join(name).join("main.tern"))
            .expect("the script")
            .replace(name, "?")
    };
    assert_eq!(script("plain"), script("named"));
}

#[test]
fn a_folder_with_spaces_is_quoted_in_the_command() {
    let work = scratch("spaces");
    std::fs::create_dir_all(work.join("my games")).expect("a folder");
    let made = succeeds(&work, &["new", "my games/g1"]);
    assert!(made.contains("tern run \"my games/g1\""), "{made}");
}

#[test]
fn the_2d_template_runs_in_a_tiny_window() {
    let work = scratch("tiny");
    succeeds(&work, &["new", "small"]);
    for size in ["1x1", "10x4", "20x3", "3x20"] {
        let run = [
            "run",
            "--headless",
            "--frames",
            "30",
            "--size",
            size,
            "--keys",
            "2:+right,20:-right",
            "small",
        ];
        assert_eq!(succeeds(&work, &run), "", "{size}");
    }
}

#[test]
fn what_is_there_is_left_alone() {
    let work = scratch("refused");
    std::fs::create_dir_all(work.join("full")).expect("a folder");
    std::fs::write(work.join("full/main.tern"), "mine\n").expect("a file");
    std::fs::write(work.join("file"), "mine\n").expect("a file");
    for name in ["full", "file", "bad name", "..", "nul"] {
        let output = tern(&work, &["new", name]);
        assert_eq!(output.status.code(), Some(2), "{name}: {}", said(&output));
        assert!(said(&output).starts_with("error: "), "{}", said(&output));
    }
    for file in ["full/main.tern", "file"] {
        assert_eq!(
            std::fs::read_to_string(work.join(file)).ok().as_deref(),
            Some("mine\n")
        );
    }
    assert!(!work.join("full/tern.toml").exists());
    // An empty folder is fine.
    std::fs::create_dir_all(work.join("empty")).expect("a folder");
    succeeds(&work, &["new", "empty"]);
}
