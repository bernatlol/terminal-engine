//! `tern web --full` as a process, against a real Edge, Chrome or Chromium.
//!
//! Without a browser these tests say so and pass. `TE_BROWSER` names one that is not in the usual
//! places, and `TE_REQUIRE_BROWSER=1` makes a missing one a failure.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Written past the capture of the test runner, so that a skipped test is seen.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn required() -> bool {
    std::env::var_os("TE_REQUIRE_BROWSER").is_some_and(|v| v == "1")
}

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("web-full-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tmp")).expect("the folder is made");
    // A browser on Windows looks for these in the home it is given.
    for data in ["home/AppData/Local", "home/AppData/Roaming"] {
        std::fs::create_dir_all(dir.join(data)).expect("the folder is made");
    }
    dir
}

/// `tern web --full` in `dir`, with its temporary folder there too.
fn tern(dir: &Path, program: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tern"));
    command
        .args(["web", "--full", "--browser"])
        .arg(program)
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .env("USERPROFILE", dir.join("home"))
        .env("TMPDIR", dir.join("tmp"))
        .env("TMP", dir.join("tmp"))
        .env("TEMP", dir.join("tmp"));
    command
}

/// The browser to test with, or `None` after saying why there is none. `test` is the name of the
/// test that asks: tests run side by side, and each tries the browser in a folder of its own.
fn program(test: &str) -> Option<PathBuf> {
    let named = std::env::var_os("TE_BROWSER").map(PathBuf::from);
    let Some(program) = named.or_else(te_chrome::find) else {
        assert!(!required(), "no browser, and TE_REQUIRE_BROWSER is set");
        say("skipped: no Edge, Chrome or Chromium here (TE_BROWSER names one)");
        return None;
    };
    let dir = folder(&format!("probe-{test}"));
    let output = tern(&dir, &program, &["about:blank", "--text", "probe.txt"])
        .output()
        .expect("tern runs");
    // A system that does not let the browser make its sandbox: it is never started without it.
    let error = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() && error.contains("sandbox") && !required() {
        say(&format!("skipped: the browser cannot start here: {error}"));
        return None;
    }
    Some(program)
}

fn succeeded(output: &Output) -> bool {
    output.status.success()
}

/// The profiles left in the temporary folder of a run.
fn profiles(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir.join("tmp"))
        .expect("the temporary folder")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("tern-browser-"))
        })
        .collect()
}

#[test]
fn a_page_with_scripts_rendered_to_files() {
    let Some(program) = program("files") else {
        return;
    };
    let dir = folder("files");
    std::fs::write(
        dir.join("page.html"),
        "<title>A page</title><body><p id=p>no scripts</p>\
         <script>p.textContent='written by a script'</script>",
    )
    .expect("written");
    let output = tern(
        &dir,
        &program,
        &[
            "page.html",
            "--size",
            "60x12",
            "--text",
            "shot.txt",
            "--snapshot",
            "shot.png",
        ],
    )
    .output()
    .expect("tern runs");
    assert!(succeeded(&output), "{output:?}");
    let text = std::fs::read_to_string(dir.join("shot.txt")).expect("the text");
    assert!(text.contains("written by a script"), "{text}");
    assert!(text.contains("A page"), "{text}");
    assert!(
        std::fs::read(dir.join("shot.png"))
            .expect("the picture")
            .starts_with(b"\x89PNG")
    );
    // The real picture, as a Sixel terminal would get it.
    let output = tern(
        &dir,
        &program,
        &[
            "page.html",
            "--size",
            "60x12",
            "--mode",
            "pixel",
            "--ansi",
            "shot.ans",
        ],
    )
    .output()
    .expect("tern runs");
    assert!(succeeded(&output), "{output:?}");
    let ansi = std::fs::read(dir.join("shot.ans")).expect("the colored text");
    assert!(ansi.windows(2).any(|w| w == b"\x1bP"), "no picture");
    assert_eq!(profiles(&dir), Vec::<PathBuf>::new());
}

#[test]
fn what_cannot_be_opened_is_said_before_a_browser_starts() {
    let dir = folder("refused");
    let program = dir.join("no-such-browser");
    for (program, address) in [
        (program.as_path(), "page.html"),
        (Path::new("relative"), "about:blank"),
        (program.as_path(), "javascript:alert(1)"),
        (program.as_path(), "chrome://settings"),
    ] {
        let output = tern(&dir, program, &[address, "--text", "shot.txt"])
            .output()
            .expect("tern runs");
        assert!(!output.status.success(), "{address}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.starts_with("error: "), "{error:?}");
    }
    assert_eq!(profiles(&dir), Vec::<PathBuf>::new());
}

#[cfg(target_os = "linux")]
mod signals {
    use std::net::TcpListener;
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Child, Stdio};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(30);

    /// The processes whose command line names `folder`.
    fn processes(folder: &Path) -> Vec<u32> {
        let folder = folder.to_string_lossy().into_owned();
        std::fs::read_dir("/proc")
            .expect("/proc")
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|id| {
                std::fs::read(format!("/proc/{id}/cmdline"))
                    .is_ok_and(|line| String::from_utf8_lossy(&line).contains(&folder))
            })
            .collect()
    }

    /// Starts `tern` on a page that never arrives, and waits for its browser to run.
    // The caller, which is given the process, waits for it.
    #[allow(clippy::zombie_processes)]
    fn waiting(dir: &Path, program: &Path, address: &str) -> (Child, PathBuf) {
        let mut child = tern(dir, program, &[address, "--text", "shot.txt"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("tern starts");
        let start = Instant::now();
        loop {
            if let Some(profile) = profiles(dir).pop()
                && processes(&profile).len() > 1
            {
                // Past the start, in the wait for the page.
                sleep(Duration::from_millis(1500));
                return (child, profile);
            }
            if start.elapsed() >= PATIENCE {
                let _ = child.kill();
                let _ = child.wait();
                panic!("no browser started");
            }
            sleep(Duration::from_millis(50));
        }
    }

    fn gone(profile: &Path) {
        let start = Instant::now();
        while !processes(profile).is_empty() {
            assert!(start.elapsed() < PATIENCE, "{:?}", processes(profile));
            sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_program_ended_by_a_signal_leaves_no_browser_and_no_profile() {
        let Some(program) = program("signal") else {
            return;
        };
        let dir = folder("signal");
        // It takes the connection and never answers.
        let silent = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}/", silent.local_addr().expect("its address"));

        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            let (mut child, profile) = waiting(&dir, &program, &address);
            // SAFETY: no pointers; the child has not been waited for.
            unsafe { libc::kill(child.id() as i32, signal) };
            let status = child.wait().expect("waited for");
            assert_eq!(status.signal(), Some(signal), "{status:?}");
            assert!(!profile.exists(), "{}", profile.display());
            gone(&profile);
        }

        // Killed outright, the browser still ends, and the next run deletes the profile.
        let (mut child, profile) = waiting(&dir, &program, &address);
        child.kill().expect("killed");
        child.wait().expect("waited for");
        gone(&profile);
        assert!(profile.exists());
        let output = tern(&dir, &program, &["about:blank", "--text", "after.txt"])
            .output()
            .expect("tern runs");
        assert!(succeeded(&output), "{output:?}");
        assert_eq!(profiles(&dir), Vec::<PathBuf>::new());
    }
}
