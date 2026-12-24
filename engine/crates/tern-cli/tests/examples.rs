//! Every example of `examples/tern/` runs without a terminal, shows its help in 80 columns and quits
//! with q and with Esc.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn examples() -> Vec<(String, PathBuf)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/tern");
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(folder)
        .expect("the examples")
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| entry.path().is_dir())
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .collect();
    found.sort();
    let all = [
        "breakout",
        "cube",
        "fps",
        "maze",
        "notes",
        "options",
        "platformer",
        "pong",
        "snake",
        "viewer",
    ];
    for name in all {
        assert!(found.iter().any(|(n, _)| n == name), "{name} is missing");
    }
    found
}

/// Keys that start each example and play it a little.
fn keys(name: &str) -> &'static str {
    match name {
        "pong" => "2:2,10:+w,10:+up,40:-w,60:-up,80:p,90:p",
        "snake" => "2:space,20:down,40:right,60:up,80:p,90:p",
        "breakout" => "2:space,10:space,20:+right,50:-right,60:+left,90:-left",
        "cube" => "2:space,10:space,20:f,30:+left,50:-left,60:4,80:+w,90:-w",
        "maze" => "2:space,10:+up,50:-up,50:+left,70:-left,80:m,90:m,100:n",
        "viewer" => "2:right,10:+,20:+d,40:-d,50:c,60:x,70:2,80:left,90:0",
        "platformer" => "2:space,10:+d,40:space,90:-d,100:r",
        "fps" => "2:space,10:+w,50:-w,60:+left,70:-left,80:space,90:m,100:r",
        "options" => "2:space,10:+left,30:-left,40:esc,50:up,60:up,70:space,80:esc",
        "notes" => "2:ctrl+n,5:a,10:enter,12:b,30:esc,40:ctrl+d,50:right,60:enter",
        _ => "2:space",
    }
}

fn run(name: &str, project: &Path, test: &str, args: &[&str]) -> (PathBuf, Output) {
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("example-{name}-{test}"));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("a folder");
    let output = Command::new(env!("CARGO_BIN_EXE_tern"))
        .args(["run", "--headless", "--size", "80x24", "--snapshot"])
        .arg(&work)
        .args(args)
        .arg(project)
        // What a game saves stays out of the user's folder.
        .env("TERN_DATA_DIR", work.join("data"))
        .output()
        .expect("tern runs");
    (work, output)
}

fn assert_clean(name: &str, output: &Output) {
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success() && said.is_empty(),
        "{name} ({:?}):\n{said}",
        output.status.code()
    );
}

#[test]
fn each_runs_120_frames_and_shows_its_help() {
    for (name, project) in examples() {
        let args = ["--frames", "120", "--keys", keys(&name)];
        let (work, output) = run(&name, &project, "play", &args);
        assert_clean(&name, &output);
        let screen = std::fs::read_to_string(work.join("frame.txt")).expect("a snapshot");
        // The end of the help is how to quit, so it was not cut short.
        let help = screen.lines().last().unwrap_or_default();
        assert!(help.contains("quit"), "{name}: the last row is {help:?}");
    }
}

#[test]
fn each_quits_with_q_and_with_esc() {
    for (name, project) in examples() {
        for key in ["q", "esc"] {
            // Esc opens the menu of this one, which its own test leaves.
            if name == "options" && key == "esc" {
                continue;
            }
            let keys = format!("10:{key}");
            let args = ["--frames", "200", "--every", "50", "--keys", &keys];
            let (work, output) = run(&name, &project, key, &args);
            assert_clean(&name, &output);
            assert!(
                !work.join("frame-000050.txt").exists(),
                "{name} did not quit with {key}"
            );
        }
    }
}

/// The project of one example.
fn example(name: &str) -> PathBuf {
    examples()
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, project)| project)
        .expect("an example")
}

/// A file that a game saved, in the data folder of a run.
fn saved(work: &Path, game: &str, name: &str) -> String {
    let saves = std::fs::read_dir(work.join("data/saves")).expect("a folder of saves");
    let file = saves
        .map(|entry| entry.expect("an entry"))
        .find(|entry| entry.file_name().to_string_lossy().starts_with(game))
        .expect("the saves of the game")
        .path()
        .join(name);
    std::fs::read_to_string(file).expect("a saved file")
}

/// The best score a game saved, in the data folder of a run.
fn saved_best(work: &Path, game: &str) -> u64 {
    let text = saved(work, game, "best.json");
    text.trim().parse().expect("a number")
}

#[test]
fn leaving_in_the_middle_of_a_game_keeps_the_best_score() {
    // The first apple is straight ahead, and the ball of breakout goes up into the wall.
    for (name, keys) in [
        ("snake", "2:space,240:q"),
        ("breakout", "2:space,10:space,240:q"),
    ] {
        let args = ["--frames", "300", "--keys", keys];
        let (work, output) = run(name, &example(name), "best", &args);
        assert_clean(name, &output);
        assert!(saved_best(&work, name) > 0, "{name}");
    }
}

#[test]
fn pong_pauses_while_the_ball_waits_to_be_served() {
    let args = ["--frames", "40", "--keys", "2:1,10:p"];
    let (work, output) = run("pong", &example("pong"), "serve-pause", &args);
    assert_clean("pong", &output);
    let screen = std::fs::read_to_string(work.join("frame.txt")).expect("a snapshot");
    assert!(screen.contains("PAUSED"), "{screen}");
}

#[test]
fn the_viewer_says_in_its_window_why_it_has_no_picture() {
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("example-viewer-names");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(work.join("empty")).expect("a folder");
    std::fs::write(work.join("notes.txt"), "no picture\n").expect("a file");
    for (name, says) in [
        ("notes.txt", "notes.txt is not a picture"),
        ("empty", "there are no pictures in empty"),
        ("gone.txt", "gone.txt was not found"),
    ] {
        let path = work.join(name);
        let output = Command::new(env!("CARGO_BIN_EXE_tern"))
            .args(["run", "--headless", "--size", "80x24", "--frames", "5"])
            .args(["--snapshot"])
            .arg(work.join("shot"))
            .arg("--allow")
            .arg(format!("files={}", path.display()))
            .arg(example("viewer"))
            .arg(&path)
            .env("TERN_DATA_DIR", work.join("data"))
            .output()
            .expect("tern runs");
        assert_clean(name, &output);
        let screen = std::fs::read_to_string(work.join("shot/frame.txt")).expect("a snapshot");
        assert!(screen.contains(says), "{name}: {screen}");
    }
}

#[test]
fn esc_opens_and_closes_the_menu_of_the_options_game_and_q_leaves_from_it() {
    let project = example("options");
    for (test, keys, open) in [("open", "10:esc", true), ("closed", "10:esc,20:esc", false)] {
        let args = ["--frames", "40", "--keys", keys];
        let (work, output) = run("options", &project, test, &args);
        assert_clean(test, &output);
        let screen = std::fs::read_to_string(work.join("frame.txt")).expect("a snapshot");
        assert_eq!(screen.contains("Difficulty"), open, "{test}: {screen}");
    }
    let args = ["--frames", "200", "--every", "50", "--keys", "10:esc,20:q"];
    let (work, output) = run("options", &project, "menu-quit", &args);
    assert_clean("options", &output);
    assert!(!work.join("frame-000050.txt").exists());
}

#[test]
fn notes_keep_what_was_typed_just_before_leaving() {
    // Ctrl+Q comes in the same step as the last letter.
    let keys = "2:ctrl+n,5:é,6:!,8:enter,10:x,11:ctrl+q";
    let args = ["--frames", "100", "--keys", keys];
    let (work, output) = run("notes", &example("notes"), "save", &args);
    assert_clean("notes", &output);
    let notes = saved(&work, "notes", "notes.json");
    assert!(notes.contains(r#""title": "é!", "body": "x""#), "{notes}");
}
