//! `tern view` in a pseudo terminal whose answers are written by the test: what it asks, and what it does
//! with answers that are late, slow or missing and with what is typed meanwhile.
//!
//! And `tern run` with a window in one: what only a terminal shows, such as Ctrl+C and the error
//! screen.

#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// The end of the queries about pictures: DA1 and the wiping of the line.
const ASKED: &[u8] = b"\x1b[c\r\x1b[K";
/// The first thing sent once the viewer takes the screen.
const ENTERED: &[u8] = b"\x1b[?1049h";
/// What an xterm with Sixel says to the queries.
const XTERM: &[u8] = b"\x1bP>|XTerm(390)\x1b\\\x1b[6;20;10t\x1b[4;480;800t\x1b[?1;0;256S\
\x1b[?2;0;1000;1000S\x1b[?63;1;2;4;6;9;15;16;22c";
/// What Kitty says, which has no Sixel.
const KITTY: &[u8] =
    b"\x1b_Gi=31;OK\x1b\\\x1bP>|kitty(0.32.2)\x1b\\\x1b[6;18;9t\x1b[4;396;639t\x1b[?62;c";

/// A folder of its own for one test, with a picture to show.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("terminal-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the folder is made");
    let mut image = te_gfx::Framebuffer::filled(40, 30, te_gfx::Rgba::rgb(200, 40, 40));
    image.rectfill(0, 0, 20, 30, te_gfx::Rgba::rgb(40, 40, 200));
    te_gfx::io::save_png(&image, dir.join("pic.png")).expect("the picture is written");
    dir
}

/// The input, output and local modes of a terminal.
type Modes = (libc::tcflag_t, libc::tcflag_t, libc::tcflag_t);

fn modes(terminal: &OwnedFd) -> Modes {
    // SAFETY: the structure is plain data, filled by the call.
    let mut modes: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: an open terminal and a valid place for its modes.
    let got = unsafe { libc::tcgetattr(terminal.as_raw_fd(), &mut modes) };
    assert_eq!(got, 0, "the modes are read");
    (modes.c_iflag, modes.c_oflag, modes.c_lflag)
}

/// `tern` with a pseudo terminal of 80 x 24 as its terminal.
struct Terminal {
    master: File,
    /// Kept open so that the terminal outlives the program, and to look at its modes.
    slave: OwnedFd,
    /// Its modes before the program started.
    modes_at_start: Modes,
    child: Child,
    output: Vec<u8>,
}

impl Terminal {
    fn start(dir: &std::path::Path, args: &[&str]) -> Self {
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
        let mut command = Command::new(env!("CARGO_BIN_EXE_tern"));
        command
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("HOME", dir)
            .env("TERM", "xterm-256color")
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
        let modes_at_start = modes(&slave);
        let child = command.spawn().expect("tern starts");
        Self {
            master,
            slave,
            modes_at_start,
            child,
            output: Vec::new(),
        }
    }

    /// Reads what the program writes for up to `time`, or until `what` has been written.
    fn read(&mut self, time: Duration, what: Option<&[u8]>) -> bool {
        let end = Instant::now() + time;
        loop {
            if what.is_some_and(|what| self.wrote(what)) {
                return true;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let mut poll = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid entry is passed, as the count says.
            if unsafe { libc::poll(&mut poll, 1, left.as_millis().min(20) as i32) } <= 0 {
                continue;
            }
            let mut chunk = [0u8; 4096];
            match self.master.read(&mut chunk) {
                Ok(n) if n > 0 => self.output.extend_from_slice(&chunk[..n]),
                _ => sleep(Duration::from_millis(5)),
            }
        }
    }

    fn wrote(&self, what: &[u8]) -> bool {
        self.output.windows(what.len()).any(|w| w == what)
    }

    /// Waits for `what` to be written.
    fn expect(&mut self, what: &[u8]) {
        assert!(
            self.read(Duration::from_secs(20), Some(what)),
            "{:?} was not written, only {:?}",
            String::from_utf8_lossy(what),
            String::from_utf8_lossy(&self.output)
        );
    }

    fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).expect("the terminal takes it");
    }

    /// Waits for the program to end.
    fn wait(&mut self) -> Option<ExitStatus> {
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().expect("the program is waited for") {
                self.read(Duration::from_millis(100), None);
                return Some(status);
            }
            self.read(Duration::from_millis(20), None);
        }
        None
    }

    /// Waits until the viewer has the screen, answering what it asks about the keyboard by then.
    fn entered(&mut self) {
        self.expect(ENTERED);
        self.expect(b"\x1b[?u\x1b[c");
        self.send(b"\x1b[?62c");
    }

    /// Makes the program draw the whole screen again, and returns what it writes for it.
    fn redraw(&mut self) -> String {
        self.read(Duration::from_millis(500), None);
        self.output.clear();
        let size = libc::winsize {
            ws_row: 25,
            ws_col: 90,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: the size is valid.
        let set = unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        assert_eq!(set, 0, "the size is changed");
        self.read(Duration::from_secs(1), None);
        String::from_utf8_lossy(&self.output).into_owned()
    }

    fn quit(mut self) {
        self.send(b"q");
        let status = self.wait().expect("q ends the viewer");
        assert!(status.success(), "{status}");
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_slow_answer_is_waited_for() {
    let dir = folder("slow");
    let mut terminal = Terminal::start(&dir, &["view", "pic.png"]);
    terminal.expect(ASKED);
    // A character at a time, for longer than a silent terminal is waited for.
    for byte in XTERM {
        sleep(Duration::from_millis(30));
        terminal.send(&[*byte]);
    }
    terminal.entered();
    let screen = terminal.redraw();
    assert!(screen.contains("pixel (sixel)"), "{screen:?}");
    terminal.quit();
}

#[test]
fn an_answer_after_the_wait_is_not_typed_into_the_viewer() {
    for (name, reply) in [("late-xterm", XTERM), ("late-kitty", KITTY)] {
        let dir = folder(name);
        let mut terminal = Terminal::start(&dir, &["view", "pic.png"]);
        terminal.expect(ASKED);
        sleep(Duration::from_millis(2600));
        terminal.send(reply);
        terminal.entered();
        let screen = terminal.redraw();
        assert!(
            screen.contains("pic.png · mosaic · 256 colors"),
            "{name}: {screen:?}"
        );
        terminal.quit();
    }
}

#[test]
fn saving_to_files_does_not_touch_the_terminal() {
    let dir = folder("files");
    std::fs::write(dir.join("t.obj"), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").expect("a model");
    for args in [
        &["view", "pic.png", "--snapshot", "s.png"][..],
        &["view", "pic.png", "--text", "s.txt"],
        &["view", "pic.png", "--ansi", "s.ans"],
        &["view", "pic.png", "--mode", "half", "--snapshot", "s.png"],
        &["view", "pic.png", "--mode", "pixel", "--snapshot", "s.png"],
        &["view", "t.obj", "--mode", "pixel", "--snapshot", "s.png"],
    ] {
        let mut terminal = Terminal::start(&dir, args);
        let status = terminal.wait().expect("the program ends");
        assert!(status.success(), "{args:?}: {status}");
        assert!(terminal.wrote(b"saved: s."), "{args:?}");
        assert!(
            !terminal.wrote(b"\x1b"),
            "{args:?} wrote {:?}",
            String::from_utf8_lossy(&terminal.output)
        );
    }
}

#[test]
fn keys_typed_while_the_terminal_is_silent_are_not_lost() {
    // Ctrl+C ends the wait and the program, without ever taking the screen.
    let dir = folder("ctrl-c");
    let mut terminal = Terminal::start(&dir, &["view", "pic.png"]);
    terminal.expect(ASKED);
    let asked = Instant::now();
    sleep(Duration::from_millis(300));
    terminal.send(b"\x03");
    let status = terminal.wait().expect("Ctrl+C ends the viewer");
    assert!(status.success(), "{status}");
    assert!(
        asked.elapsed() < Duration::from_millis(1500),
        "{:?}",
        asked.elapsed()
    );
    assert!(!terminal.wrote(ENTERED));
    // q and Esc reach the viewer once it starts.
    for (name, key) in [("typed-q", &b"q"[..]), ("typed-esc", b"\x1b")] {
        let dir = folder(name);
        let mut terminal = Terminal::start(&dir, &["view", "pic.png"]);
        terminal.expect(ASKED);
        sleep(Duration::from_millis(300));
        terminal.send(key);
        terminal.entered();
        let status = terminal.wait().expect("the key ends the viewer");
        assert!(status.success(), "{name}: {status}");
    }
}

#[test]
fn a_signal_while_the_terminal_is_asked_leaves_it_as_it_was() {
    for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        let dir = folder(&format!("signal-{signal}"));
        let mut terminal = Terminal::start(&dir, &["view", "pic.png"]);
        terminal.expect(ASKED);
        sleep(Duration::from_millis(300));
        let before = terminal.modes_at_start;
        assert_ne!(modes(&terminal.slave), before, "asking needs raw mode");
        // SAFETY: the program started by this test.
        unsafe { libc::kill(terminal.child.id() as libc::pid_t, signal) };
        let status = terminal.wait().expect("the signal ends the program");
        assert_eq!(status.signal(), Some(signal), "{status}");
        assert_eq!(modes(&terminal.slave), before, "after signal {signal}");
        assert!(!terminal.wrote(ENTERED));
    }
}

/// What a terminal without any pictures says to the queries.
const NO_PICTURES: &[u8] = b"\x1b[?62;22c";

#[test]
fn pixel_mode_by_name_believes_a_terminal_that_says_it_has_no_pictures() {
    let dir = folder("insisted-no");
    std::fs::write(dir.join("t.obj"), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").expect("a model");
    for file in ["pic.png", "t.obj"] {
        let mut terminal = Terminal::start(&dir, &["view", file, "--mode", "pixel"]);
        terminal.expect(ASKED);
        terminal.send(NO_PICTURES);
        terminal.entered();
        terminal.expect(b"no real pictures here");
        let screen = terminal.redraw();
        assert!(screen.contains("mosaic"), "{file}: {screen:?}");
        assert!(!terminal.wrote(b"\x1bP"), "{file}: {screen:?}");
        terminal.quit();
    }
}

/// A folder with scripts, for `tern run` on a terminal.
fn scripts(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = folder(name);
    for (name, source) in files {
        std::fs::write(dir.join(name), source).expect("a script");
    }
    dir
}

impl Terminal {
    /// What was written after the terminal was last given back, as text.
    fn after_the_window(&self) -> String {
        let text = String::from_utf8_lossy(&self.output).into_owned();
        let last = text.rsplit("\x1b[?1049l").next().expect("a part");
        last.replace('\r', "")
    }

    fn signal(&mut self, signal: libc::c_int) {
        // SAFETY: the program started by this test.
        unsafe { libc::kill(self.child.id() as libc::pid_t, signal) };
    }

    /// Waits until a game has the screen and is drawing: `what` is on it.
    fn playing(&mut self, what: &[u8]) {
        self.entered();
        self.expect(what);
    }
}

#[test]
fn ctrl_c_leaves_a_program_that_opens_one_window_after_another() {
    let menu = "import te\n\
        def menu():\n\
        \x20   te.text(1, 1, 'MENU')\n\
        \x20   if te.key_pressed('enter'):\n\
        \x20       te.quit()\n\
        def game():\n\
        \x20   te.text(1, 1, 'GAME')\n\
        while True:\n\
        \x20   te.run(draw=menu)\n\
        \x20   te.run(draw=game)\n";
    let dir = scripts("run-ctrl-c", &[("menu.tern", menu)]);
    let mut terminal = Terminal::start(&dir, &["run", "menu.tern"]);
    terminal.playing(b"MENU");
    terminal.send(b"\x03");
    let status = terminal.wait().expect("Ctrl+C ends the program");
    assert_eq!(status.code(), Some(130), "{status}");
    let said = terminal.after_the_window();
    assert!(said.ends_with("KeyboardInterrupt\n"), "{said:?}");
}

#[test]
fn a_signal_closes_a_window_with_no_script_to_stop() {
    let bare = "import te\nte.run(title='bare')\n";
    let caught = "import te\n\
        try:\n\
        \x20   te.run()\n\
        except KeyboardInterrupt:\n\
        \x20   print('caught')\n";
    let dir = scripts(
        "run-signal",
        &[("bare.tern", bare), ("caught.tern", caught)],
    );
    for (file, code, said) in [
        ("bare.tern", 130, "KeyboardInterrupt\n"),
        ("caught.tern", 0, "caught\n"),
    ] {
        let mut terminal = Terminal::start(&dir, &["run", file]);
        terminal.entered();
        terminal.read(Duration::from_millis(500), None);
        terminal.signal(libc::SIGINT);
        let status = terminal.wait().expect("the signal ends the program");
        assert_eq!(status.code(), Some(code), "{file}: {status}");
        let after = terminal.after_the_window();
        assert!(after.ends_with(said), "{file}: {after:?}");
    }
}

#[test]
fn ctrl_c_on_the_error_screen_reports_the_error_and_leaves() {
    let broken = "import te\n\
        def draw():\n\
        \x20   boom()\n\
        while True:\n\
        \x20   try:\n\
        \x20       te.run(draw=draw)\n\
        \x20   except Exception:\n\
        \x20       pass\n";
    let dir = scripts("run-error-ctrl-c", &[("broken.tern", broken)]);
    let mut terminal = Terminal::start(&dir, &["run", "broken.tern"]);
    terminal.playing(b"Script error");
    terminal.send(b"\x03");
    let status = terminal.wait().expect("Ctrl+C ends the program");
    assert_eq!(status.code(), Some(130), "{status}");
    let said = terminal.after_the_window();
    assert!(
        said.contains("NameError: name 'boom' is not defined"),
        "{said:?}"
    );
    assert!(said.ends_with("KeyboardInterrupt\n"), "{said:?}");
}

/// F5 on the error screen with a file that does not compile, then with one whose top level fails:
/// both are shown, and F5 goes on once the file is right.
#[test]
fn f5_shows_what_is_wrong_with_the_file_and_waits() {
    let game = "import te\ndef draw():\n\x20   boom()\nte.run(draw=draw)\n";
    let dir = scripts("run-f5", &[("game.tern", game)]);
    let mut terminal = Terminal::start(&dir, &["run", "game.tern"]);
    terminal.playing(b"NameError");
    for (source, shown) in [
        ("def (:\n", &b"SyntaxError"[..]),
        ("x = 1 / 0\n", b"ZeroDivisionError"),
        (
            "import te\ndef draw():\n\x20   te.text(1, 1, 'MENDED')\nte.run(draw=draw)\n",
            b"MENDED",
        ),
    ] {
        std::fs::write(dir.join("game.tern"), source).expect("the script");
        terminal.output.clear();
        // F5.
        terminal.send(b"\x1b[15~");
        terminal.expect(shown);
        terminal.read(Duration::from_millis(500), None);
        let running = terminal.child.try_wait().expect("asked");
        assert!(running.is_none(), "{source}: {running:?}");
        assert!(!terminal.wrote(b"\x1b[?1049l"), "{source}");
    }
    terminal.send(b"\x03");
    let status = terminal.wait().expect("Ctrl+C ends the game");
    assert_eq!(status.code(), Some(130), "{status}");
}

/// Ctrl+C on that screen is Ctrl+C: status 130, after saying what was wrong.
#[test]
fn ctrl_c_after_f5_leaves_as_interrupted() {
    let game = "import te\ndef draw():\n\x20   boom()\nte.run(draw=draw)\n";
    let dir = scripts("run-f5-ctrl-c", &[("game.tern", game)]);
    let mut terminal = Terminal::start(&dir, &["run", "game.tern"]);
    terminal.playing(b"NameError");
    std::fs::write(dir.join("game.tern"), "x = 1 / 0\n").expect("the script");
    terminal.output.clear();
    terminal.send(b"\x1b[15~");
    terminal.expect(b"ZeroDivisionError");
    terminal.read(Duration::from_millis(300), None);
    terminal.send(b"\x03");
    let status = terminal.wait().expect("Ctrl+C ends the program");
    assert_eq!(status.code(), Some(130), "{status}");
    let said = terminal.after_the_window();
    assert!(said.contains("ZeroDivisionError"), "{said:?}");
    assert!(said.ends_with("KeyboardInterrupt\n"), "{said:?}");
}

/// Esc on that screen leaves, and then says what was wrong.
#[test]
fn esc_after_f5_leaves_with_the_error() {
    let game = "import te\ndef draw():\n\x20   boom()\nte.run(draw=draw)\n";
    let dir = scripts("run-f5-esc", &[("game.tern", game)]);
    let mut terminal = Terminal::start(&dir, &["run", "game.tern"]);
    terminal.playing(b"NameError");
    std::fs::write(dir.join("game.tern"), "def (:\n").expect("the script");
    terminal.output.clear();
    terminal.send(b"\x1b[15~");
    terminal.expect(b"SyntaxError");
    terminal.read(Duration::from_millis(300), None);
    terminal.send(b"\x1b");
    let status = terminal.wait().expect("Esc ends the program");
    assert_eq!(status.code(), Some(1), "{status}");
    let said = terminal.after_the_window();
    assert!(said.contains("SyntaxError"), "{said:?}");
}

/// A terminal that does not say when a key is let go: the key is let go when it stops repeating,
/// and the next tap is a press again.
#[test]
fn a_key_tapped_twice_is_pressed_twice() {
    let game = "import te\n\
        taps = []\n\
        def update(dt):\n\
        \x20   if te.key_pressed('enter'):\n\
        \x20       taps.append(1)\n\
        \x20       if len(taps) == 2:\n\
        \x20           te.quit()\n\
        \x20   te.text(1, 1, 'READY')\n\
        te.run(update)\n\
        print('twice', te.key_down('q'))\n";
    let dir = scripts("run-taps", &[("taps.tern", game)]);
    let mut terminal = Terminal::start(&dir, &["run", "taps.tern"]);
    terminal.playing(b"READY");
    terminal.send(b"\r");
    // Longer than a key is waited for before its first repeat.
    terminal.read(Duration::from_millis(1200), None);
    terminal.send(b"\r");
    let status = terminal.wait().expect("the second tap ends the game");
    assert!(status.success(), "{status}");
    assert!(terminal.after_the_window().contains("twice"));
}

/// Ctrl+C at the question about a permission is a no, and the program stops: typed, or sent from
/// outside, asked by `te.fs` or by `open`.
#[test]
fn ctrl_c_at_the_permission_question_stops_the_program() {
    let by_te = "import te\n\
        try:\n\
        \x20   te.fs.read_text('../secret.txt')\n\
        except PermissionError:\n\
        \x20   pass\n\
        print('went on')\n";
    let by_open = "try:\n\
        \x20   open('../secret.txt')\n\
        except PermissionError:\n\
        \x20   pass\n\
        for i in range(100000):\n\
        \x20   pass\n\
        print('went on')\n";
    let dir = scripts("run-ask", &[("secret.txt", "hidden\n")]);
    std::fs::create_dir_all(dir.join("game")).expect("a folder");
    for (name, source) in [
        ("tern.toml", ""),
        ("reads.tern", by_te),
        ("opens.tern", by_open),
    ] {
        std::fs::write(dir.join("game").join(name), source).expect("a file");
    }
    for (file, typed) in [
        ("reads.tern", true),
        ("reads.tern", false),
        ("opens.tern", true),
    ] {
        let mut terminal = Terminal::start(&dir.join("game"), &["run", file]);
        terminal.expect(b"Allow?");
        terminal.read(Duration::from_millis(200), None);
        if typed {
            terminal.send(b"\x03");
        } else {
            terminal.signal(libc::SIGINT);
        }
        let status = terminal.wait().expect("Ctrl+C ends the program");
        assert_eq!(status.code(), Some(130), "{file} {typed}: {status}");
        assert!(terminal.wrote(b"KeyboardInterrupt"), "{file} {typed}");
        assert!(!terminal.wrote(b"went on"), "{file} {typed}");
    }
}
