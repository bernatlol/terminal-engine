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
    for name in [
        "breakout", "cube", "maze", "music", "pong", "snake", "viewer",
    ] {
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
        "music" => "2:enter,20:p,30:n,40:r,50:-,60:b,70:space,80:tab,90:right",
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

/// The best score a game saved, in the data folder of a run.
fn saved_best(work: &Path, game: &str) -> u64 {
    let saves = std::fs::read_dir(work.join("data/saves")).expect("a folder of saves");
    let file = saves
        .map(|entry| entry.expect("an entry"))
        .find(|entry| entry.file_name().to_string_lossy().starts_with(game))
        .expect("the saves of the game")
        .path()
        .join("best.json");
    let text = std::fs::read_to_string(file).expect("a best score");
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
fn the_music_player_plays_pauses_and_goes_through_the_songs() {
    let project = example("music");
    for (keys, says) in [
        ("2:enter", "Playing: 1 morning"),
        ("2:enter,10:p", "Paused: 1 morning"),
        ("2:enter,10:enter", "Paused: 1 morning"),
        ("2:enter,10:n,20:n", "Playing: 3 chase"),
        ("2:enter,10:b", "Playing: 3 chase"),
        ("2:down,4:enter,10:r", "Playing: 2 lullaby"),
    ] {
        let args = ["--frames", "30", "--keys", keys];
        let (work, output) = run("music", &project, "keys", &args);
        assert_clean(keys, &output);
        let screen = std::fs::read_to_string(work.join("frame.txt")).expect("a snapshot");
        assert!(screen.contains(says), "{keys}: {screen}");
    }
}

/// The songs last 19, 13 and 15 s, and a headless run takes 30 frames a second.
#[test]
fn the_music_player_shows_the_time_and_goes_on_when_a_song_ends() {
    let project = example("music");
    for (frames, keys, says) in [
        ("120", "2:enter", "Playing: 1 morning  0:03 / 0:19"),
        ("650", "2:enter", "Playing: 2 lullaby  0:0"),
        (
            "520",
            "2:down,3:down,4:enter",
            "Ended: 3 chase  0:15 / 0:15",
        ),
        (
            "600",
            "2:down,3:down,4:enter,520:enter",
            "Playing: 3 chase  0:02",
        ),
    ] {
        let args = ["--frames", frames, "--keys", keys];
        let (work, output) = run("music", &project, "ends", &args);
        assert_clean(keys, &output);
        let screen = std::fs::read_to_string(work.join("frame.txt")).expect("a snapshot");
        assert!(screen.contains(says), "{keys} at {frames}: {screen}");
    }
}

/// Songs of the user's own: what can be played, and what is said of the rest.
#[test]
fn the_music_player_takes_files_and_folders_and_says_what_it_cannot_play() {
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("example-music-names");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(work.join("empty")).expect("a folder");
    std::fs::write(work.join("broken.ogg"), "no sound\n").expect("a file");
    for (name, keys, says) in [
        ("broken.ogg", "2:enter", "broken.ogg: "),
        ("empty", "2:enter", "there are no songs in empty"),
        ("gone.txt", "2:enter", "gone.txt was not found"),
    ] {
        let path = work.join(name);
        let output = Command::new(env!("CARGO_BIN_EXE_tern"))
            .args(["run", "--headless", "--size", "80x24", "--frames", "20"])
            .args(["--keys", keys, "--snapshot"])
            .arg(work.join("shot"))
            .arg("--allow")
            .arg(format!("files={}", path.display()))
            .arg(example("music"))
            .arg(&path)
            .env("TERN_DATA_DIR", work.join("data"))
            .output()
            .expect("tern runs");
        assert_clean(name, &output);
        let screen = std::fs::read_to_string(work.join("shot/frame.txt")).expect("a snapshot");
        assert!(screen.contains(says), "{name}: {screen}");
    }
}
