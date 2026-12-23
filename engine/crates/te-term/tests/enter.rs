//! A game with real pictures in a pseudo terminal that answers as Kitty. Behind a slow link, what the
//! terminal answers must never reach the game as typing; and on the way out the picture must be removed,
//! as a Kitty picture outlives the text.
//!
//! Each test runs itself again as the game, with the pseudo terminal as its terminal.

#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use te_core::graphics::KITTY_REMOVE;
use te_term::{
    App, Backend, CellGrid, Control, CrosstermBackend, Event, FrameInfo, Key, Picture, Protocol,
    RunOptions,
};

/// Names the file where the program in the pseudo terminal writes what it got.
const REPORT: &str = "TE_ENTER_REPORT";
/// The bytes of the picture that [`the_picture`] shows.
const PICTURE_BYTES: &str = "TE_PICTURE_BYTES";
/// How a picture starts, and how a whole one ends.
const PICTURE: &[u8] = b"\x1b_Ga=T,q=2;";
const PICTURE_END: &[u8] = b"THEEND\x1b\\";
/// Leaving the alternate screen.
const MAIN_SCREEN: &[u8] = b"\x1b[?1049l";
/// The end of the queries about pictures: DA1 and the wiping of the line.
const PICTURES: &[u8] = b"\x1b[c\r\x1b[K";
/// The queries about the keyboard, which end with DA1 too.
const KEYBOARD: &[u8] = b"\x1b[?u\x1b[c";
/// What Kitty answers to each.
const KITTY: &[u8] =
    b"\x1b_Gi=31;OK\x1b\\\x1bP>|kitty(0.32.2)\x1b\\\x1b[6;20;10t\x1b[4;480;800t\x1b[?62;c";
const NO_ENHANCEMENT: &[u8] = b"\x1b[?0u\x1b[?62;c";

/// The program in the pseudo terminal; nothing when the tests run normally.
#[test]
fn the_game() {
    let Some(report) = std::env::var_os(REPORT) else {
        return;
    };
    let mut backend = CrosstermBackend::enter().expect("the terminal is entered");
    // What the run loop does before the first frame of a game.
    let protocol = backend.graphics().map(|g| g.protocol.name());
    let mut keys = Vec::new();
    let end = Instant::now() + Duration::from_secs(4);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if let Some(Event::Key(key)) = backend.poll_event(left).expect("input is read") {
            keys.push(key.key);
        }
    }
    drop(backend);
    let text = format!("pictures: {protocol:?}\nkeys: {keys:?}\n");
    std::fs::write(report, text).expect("the report is written");
}

/// Starts the test `name` of this program on a pseudo terminal of its own, with `TE_ENTER_REPORT` naming
/// a file. Returns the terminal's side of it, the program, and that file.
fn start(test: &str, folder: &str, variables: &[(&str, String)]) -> (File, Child, PathBuf) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("enter-{folder}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the folder is made");
    let report = dir.join("report.txt");
    let size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: the two descriptors and the size are valid; no name or modes are asked for.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &size,
        )
    };
    assert_eq!(opened, 0, "a pseudo terminal is opened");
    // SAFETY: both descriptors are open and owned by nothing else.
    let (master, slave) = unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    let stdio = || Stdio::from(slave.try_clone().expect("the descriptor is copied"));
    let mut command = Command::new(std::env::current_exe().expect("this program"));
    command
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env_clear()
        .env("HOME", &dir)
        .env("TERM", "xterm-kitty")
        .env(REPORT, &report)
        .envs(variables.iter().map(|(k, v)| (k, v)))
        .stdin(stdio())
        .stdout(stdio())
        .stderr(stdio());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().expect("the game starts");
    (master, child, report)
}

/// Waits a moment for the program to write, and adds what it wrote to `output`.
fn read_into(master: &mut File, output: &mut Vec<u8>) {
    let mut poll = libc::pollfd {
        fd: master.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid entry is passed, as the count says.
    if unsafe { libc::poll(&mut poll, 1, 5) } <= 0 {
        return;
    }
    let mut chunk = [0u8; 4096];
    if let Ok(n) = master.read(&mut chunk) {
        output.extend_from_slice(&chunk[..n]);
    }
}

/// Runs [`the_game`] on a terminal that answers each query `delay` after it arrives. Returns what the
/// game reported and everything it wrote to the terminal.
fn play(name: &str, delay: Duration) -> (String, Vec<u8>) {
    let (mut master, mut child, report) = start("the_game", name, &[]);

    let mut output = Vec::new();
    let mut queries: [(&[u8], &[u8], bool); 2] =
        [(PICTURES, KITTY, false), (KEYBOARD, NO_ENHANCEMENT, false)];
    let mut due: Vec<(Instant, &[u8])> = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the game is waited for") {
            break Some(status);
        }
        if Instant::now() > end {
            break None;
        }
        while due.first().is_some_and(|(at, _)| *at <= Instant::now()) {
            master
                .write_all(due.remove(0).1)
                .expect("the answer is sent");
        }
        read_into(&mut master, &mut output);
        for (query, answer, seen) in &mut queries {
            if !*seen && find(&output, query).is_some() {
                *seen = true;
                due.push((Instant::now() + delay, answer));
            }
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        status.is_some_and(|s| s.success()),
        "{status:?}: {:?}",
        String::from_utf8_lossy(&output)
    );
    let report = std::fs::read_to_string(&report).expect("the game reported");
    (report, output)
}

fn find(output: &[u8], what: &[u8]) -> Option<usize> {
    output.windows(what.len()).position(|w| w == what)
}

/// The keyboard question ends with the same query as the one about pictures: asked first, its late answer
/// was taken for the end of the second, and the real answers for typing.
#[test]
fn a_terminal_behind_a_slow_link_types_nothing_into_a_game() {
    let (report, output) = play("slow", Duration::from_millis(2500));
    // Too slow to be waited for: the environment says it is Kitty.
    assert_eq!(report, "pictures: Some(\"kitty\")\nkeys: []\n");
    let pictures = find(&output, PICTURES).expect("pictures are asked about");
    let keyboard = find(&output, KEYBOARD).expect("the keyboard is asked about");
    assert!(pictures < keyboard, "{pictures} {keyboard}");
}

#[test]
fn a_terminal_that_answers_in_time_is_believed() {
    let (report, _) = play("quick", Duration::from_millis(100));
    assert_eq!(report, "pictures: Some(\"kitty\")\nkeys: []\n");
}

/// A game that shows one Kitty picture until `q` is pressed.
struct Shows(Arc<Vec<u8>>);

impl App for Shows {
    fn event(&mut self, event: &Event) -> Control {
        match event {
            Event::Key(key) if key.key == Key::Char('q') => Control::Quit,
            _ => Control::Continue,
        }
    }

    fn frame(&mut self, _grid: &mut CellGrid, _info: &FrameInfo) -> Control {
        Control::Continue
    }

    fn picture(&mut self) -> Option<Picture> {
        Some(Picture {
            col: 0,
            row: 0,
            cols: 4,
            rows: 2,
            protocol: Protocol::Kitty,
            data: self.0.clone(),
        })
    }
}

/// The program in the pseudo terminal; nothing when the tests run normally.
#[test]
fn the_picture() {
    let Ok(bytes) = std::env::var(PICTURE_BYTES) else {
        return;
    };
    let mut data = PICTURE.to_vec();
    data.resize(bytes.parse().expect("a number"), b'A');
    data.extend_from_slice(PICTURE_END);
    let mut backend = CrosstermBackend::enter().expect("the terminal is entered");
    let options = RunOptions {
        fps: 30,
        max_frames: None,
        max_duration: Some(Duration::from_secs(20)),
    };
    te_term::run(&mut backend, &mut Shows(Arc::new(data)), options).expect("the game runs");
}

/// How [`show_and_leave`] makes the program leave.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Quit,
    Terminate,
    /// Like [`Way::Terminate`], while the picture is on its way and the terminal stops taking bytes.
    Cut,
}

/// Runs [`the_picture`], ends it and returns everything it wrote.
fn show_and_leave(name: &str, bytes: usize, way: Way) -> Vec<u8> {
    let variables = [(PICTURE_BYTES, bytes.to_string())];
    let (mut master, mut child, _) = start("the_picture", name, &variables);
    let mut output = Vec::new();
    let mut queries: [(&[u8], &[u8], bool); 2] =
        [(PICTURES, KITTY, false), (KEYBOARD, NO_ENHANCEMENT, false)];
    let mut left = false;
    let end = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the game is waited for") {
            break Some(status);
        }
        if Instant::now() > end {
            break None;
        }
        read_into(&mut master, &mut output);
        for (query, answer, seen) in &mut queries {
            if !*seen && find(&output, query).is_some() {
                *seen = true;
                master.write_all(answer).expect("the answer is sent");
            }
        }
        let wanted = if way == Way::Cut {
            PICTURE
        } else {
            PICTURE_END
        };
        if !left && find(&output, wanted).is_some() {
            left = true;
            if way == Way::Quit {
                master.write_all(b"q").expect("the key is sent");
                continue;
            }
            let pid = libc::pid_t::try_from(child.id()).expect("a process id");
            // SAFETY: no pointers; it is our own child, which has not been waited for.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            if way == Way::Cut {
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    };
    // What was still on its way.
    loop {
        let before = output.len();
        read_into(&mut master, &mut output);
        if output.len() == before {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let status = status.expect("the program ends");
    match way {
        Way::Quit => assert!(status.success(), "{status:?}"),
        _ => assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(libc::SIGTERM),
            "{status:?}"
        ),
    }
    output
}

/// The picture is removed after it was last sent, and before the screen is left.
fn assert_removed(output: &[u8]) {
    let last = |what: &[u8]| output.windows(what.len()).rposition(|w| w == what);
    let shown = last(PICTURE).expect("the picture is shown");
    let removed = last(KITTY_REMOVE).expect("the picture is removed");
    let main = last(MAIN_SCREEN).expect("the screen is left");
    assert!(
        shown < removed && removed < main,
        "{shown} {removed} {main}"
    );
}

#[test]
fn quitting_removes_the_picture() {
    assert_removed(&show_and_leave("quit", 100, Way::Quit));
}

#[test]
fn a_signal_removes_the_picture() {
    assert_removed(&show_and_leave("signal", 100, Way::Terminate));
}

/// A string cut short takes in what follows until its terminator: the removal must not be part of it.
#[test]
fn a_picture_cut_short_is_closed_before_it_is_removed() {
    let output = show_and_leave("cut", 4_000_000, Way::Cut);
    assert!(
        find(&output, PICTURE_END).is_none(),
        "the picture was not cut"
    );
    assert_removed(&output);
    let removed = find(&output, KITTY_REMOVE).expect("removed");
    let terminator = output[..removed].windows(2).rposition(|w| w == b"\x1b\\");
    let picture = find(&output, PICTURE).expect("shown");
    assert!(
        terminator.is_some_and(|at| at > picture),
        "the string of the picture was left open: {:?}",
        String::from_utf8_lossy(&output[output.len().saturating_sub(100)..])
    );
}

/// Stopped with Ctrl+Z, the program removes the picture with the screen, and sends it again when it has
/// the screen back.
#[test]
fn a_picture_comes_back_after_the_program_is_stopped() {
    let variables = [(PICTURE_BYTES, "100".to_string())];
    let (mut master, mut child, _) = start("the_picture", "stop", &variables);
    let mut output = Vec::new();
    let mut queries: [(&[u8], &[u8], bool); 2] =
        [(PICTURES, KITTY, false), (KEYBOARD, NO_ENHANCEMENT, false)];
    let shown = |output: &[u8]| {
        output
            .windows(PICTURE_END.len())
            .filter(|w| *w == PICTURE_END)
            .count()
    };
    let (mut stopped, mut quit) = (false, false);
    let end = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the game is waited for") {
            break Some(status);
        }
        if Instant::now() > end {
            break None;
        }
        read_into(&mut master, &mut output);
        for (query, answer, seen) in &mut queries {
            if !*seen && find(&output, query).is_some() {
                *seen = true;
                master.write_all(answer).expect("the answer is sent");
            }
        }
        if !stopped && shown(&output) == 1 {
            stopped = true;
            let pid = libc::pid_t::try_from(child.id()).expect("a process id");
            // No shell is there to continue it, so the system does not stop it: the program leaves the
            // screen and sets it up again, as when it is continued.
            // SAFETY: no pointers; it is our own child, which has not been waited for.
            unsafe { libc::kill(pid, libc::SIGTSTP) };
        }
        if !quit && shown(&output) == 2 {
            quit = true;
            master.write_all(b"q").expect("the key is sent");
        }
    };
    // What was still on its way.
    loop {
        let before = output.len();
        read_into(&mut master, &mut output);
        if output.len() == before {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        status.is_some_and(|s| s.success()),
        "{status:?}: {:?}",
        String::from_utf8_lossy(&output)
    );
    let first = find(&output, KITTY_REMOVE).expect("removed when stopped");
    assert_eq!(
        (shown(&output[..first]), shown(&output[first..])),
        (1, 1),
        "sent again afterwards"
    );
    assert_removed(&output);
}
