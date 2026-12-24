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
    for name in ["breakout", "cube", "maze", "pong", "snake", "viewer"] {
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
