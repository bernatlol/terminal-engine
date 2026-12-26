//! `tern view` in a pseudo terminal whose answers are written by the test: what it asks, and what it does
//! with answers that are late, slow or missing and with what is typed meanwhile.
//!
//! And `tern run` with a window in one: what only a terminal shows, such as Ctrl+C and the error
//! screen.

#![cfg(target_os = "linux")]

mod compiler;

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

/// The kitty keyboard protocol never reports that Enter, Tab or Backspace are let go.
#[test]
fn enter_tab_and_backspace_are_held_and_let_go_with_the_kitty_keyboard() {
    let game = "import te\n\
        names = ['enter', 'tab', 'backspace']\n\
        held = [False, False, False]\n\
        ups = [0, 0, 0]\n\
        def update(dt):\n\
        \x20   for i, name in enumerate(names):\n\
        \x20       if te.key_down(name):\n\
        \x20           held[i] = True\n\
        \x20       if te.key_released(name):\n\
        \x20           ups[i] += 1\n\
        \x20   if min(ups) >= 2 and ups[0] >= 3:\n\
        \x20       te.quit()\n\
        def draw():\n\
        \x20   te.text(1, 1, 'PLAYING')\n\
        \x20   for i, name in enumerate(names):\n\
        \x20       if held[i] and ups[i] >= 1:\n\
        \x20           te.text(1, 2 + i, name + '-once')\n\
        \x20       if ups[i] >= 2:\n\
        \x20           te.text(20, 2 + i, name + '-twice')\n\
        te.run(update, draw)\n";
    let dir = scripts("run-kitty-keys", &[("keys.tern", game)]);
    let mut terminal = Terminal::start(&dir, &["run", "keys.tern"]);
    terminal.expect(b"\x1b[?u\x1b[c");
    terminal.send(b"\x1b[?0u\x1b[?62c");
    // The flags are pushed: from here on the engine expects releases.
    terminal.expect(b"\x1b[>3u");
    terminal.expect(b"PLAYING");
    let keys: [(&[u8], &str); 3] = [(b"\r", "enter"), (b"\t", "tab"), (b"\x7f", "backspace")];
    // Seen as held, then let go, and then the same again.
    for again in ["once", "twice"] {
        for (bytes, name) in keys {
            terminal.send(bytes);
            terminal.expect(format!("{name}-{again}").as_bytes());
        }
    }
    // Shift+Enter and one repeat of it, which says what it is.
    terminal.send(b"\x1b[13;2u\x1b[13;2:2u");
    let status = terminal.wait().expect("the repeated key is let go");
    assert!(status.success(), "{status}");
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
/// outside, asked by `te.fs`, by `open` or by `os`. No statement of the script runs after it.
#[test]
fn ctrl_c_at_the_permission_question_stops_the_program() {
    // Whatever the script puts around the question, none of it sees the Ctrl+C.
    let guarded = |imports: &str, asks: &str| {
        format!(
            "{imports}\n\
             try:\n\
             \x20   try:\n\
             \x20       {asks}\n\
             \x20       print('went', 'on')\n\
             \x20   except PermissionError:\n\
             \x20       print('went', 'on')\n\
             \x20   finally:\n\
             \x20       print('went', 'on')\n\
             except BaseException:\n\
             \x20   print('went', 'on')\n\
             print('went', 'on')\n"
        )
    };
    let cases = [
        (
            "reads.tern",
            guarded("import te", "te.fs.read_text('../secret.txt')"),
        ),
        ("opens.tern", guarded("", "open('../secret.txt')")),
        (
            "looks.tern",
            guarded("import os", "os.path.exists('../secret.txt')"),
        ),
        // With nothing around it, the last statement there is.
        ("bare.tern", "open('../secret.txt')\n".to_string()),
    ];
    let dir = scripts("run-ask", &[("secret.txt", "hidden\n")]);
    std::fs::create_dir_all(dir.join("game")).expect("a folder");
    std::fs::write(dir.join("game/tern.toml"), "").expect("a file");
    for (name, source) in &cases {
        std::fs::write(dir.join("game").join(name), source).expect("a script");
    }
    for (file, typed) in [
        ("reads.tern", true),
        ("reads.tern", false),
        ("opens.tern", true),
        ("opens.tern", false),
        ("looks.tern", true),
        ("bare.tern", true),
    ] {
        let mut terminal = Terminal::start(&dir.join("game"), &["run", file]);
        terminal.asked_to_allow();
        if typed {
            terminal.send(b"\x03");
        } else {
            terminal.signal(libc::SIGINT);
        }
        let status = terminal.wait().expect("Ctrl+C ends the program");
        assert_eq!(status.code(), Some(130), "{file} {typed}: {status}");
        assert!(terminal.wrote(b"KeyboardInterrupt"), "{file} {typed}");
        assert!(!terminal.wrote(b"went on"), "{file} {typed}");
        assert!(!terminal.wrote(b"PermissionError:"), "{file} {typed}");
    }
}

/// The line that waits for an answer.
const PROMPT: &[u8] = b"Allow? [o]nce / [a]lways / [n]o: ";
/// The end of what the engine asks the terminal after writing a question: where its cursor is, at
/// two places.
const READ_IT: &[u8] = b"\x1b[6n\x1b8";

impl Terminal {
    /// Waits for that, and gives what a terminal replies to it.
    fn reply_to_a_question(&mut self) -> Vec<u8> {
        self.expect(READ_IT);
        let said = String::from_utf8_lossy(&self.output).into_owned();
        let (before, _) = said.rsplit_once("\x1b[6n\x1b8").expect("asked");
        let (_, places) = before.rsplit_once("\x1b7").expect("the places");
        let replies: String = places
            .split("\x1b[6n")
            .map(|place| place.strip_suffix('H').expect("a place").to_string() + "R")
            .collect();
        replies.into_bytes()
    }

    /// Waits for a question to be ready for an answer, replying to it as a terminal does.
    fn asked_to_allow(&mut self) {
        let reply = self.reply_to_a_question();
        self.send(&reply);
        self.expect(PROMPT);
    }
}

/// A game that waits for the test to say `go`, does `before`, and then writes outside its folder.
fn writes_outside(name: &str, before: &str) -> PathBuf {
    let dir = scripts(name, &[]);
    std::fs::create_dir(dir.join("game")).expect("a folder");
    let source = format!(
        "import os, time\n\
         print('ready')\n\
         while not os.path.exists('go'):\n\
         \x20   time.sleep(0.01)\n\
         {before}\n\
         try:\n\
         \x20   open('../out.txt', 'w').write('x')\n\
         \x20   print('let', 'in')\n\
         except PermissionError:\n\
         \x20   print('kept', 'out')\n"
    );
    std::fs::write(
        dir.join("game/tern.toml"),
        "[permissions]\nfiles = [\"go\"]\n",
    )
    .expect("a file");
    std::fs::write(dir.join("game/main.tern"), source).expect("a script");
    dir
}

/// Nothing was let in, and nothing was remembered.
fn nothing_allowed(dir: &std::path::Path) {
    assert!(!dir.join("out.txt").exists(), "it was written");
    assert!(!dir.join(".tern/permissions.toml").exists(), "remembered");
}

/// A program that has the user press the keys of the answer just before it asks gets no answer from
/// them.
#[test]
fn keys_typed_before_a_permission_question_do_not_answer_it() {
    let go = |dir: &std::path::Path| std::fs::write(dir.join("game/go"), "").expect("written");
    // A whole answer, and one that is only waiting for Enter.
    for (name, typed) in [("ask-ahead", &b"a\r"[..]), ("ask-half", b"a")] {
        let dir = writes_outside(name, "");
        let mut terminal = Terminal::start(&dir.join("game"), &["run", "main.tern"]);
        terminal.expect(b"ready");
        terminal.forget();
        terminal.send(typed);
        // The terminal echoes it, so it is there, waiting, before the question is.
        terminal.expect(b"a");
        go(&dir);
        terminal.asked_to_allow();
        assert!(!terminal.read(Duration::from_millis(500), Some(b"let in")));
        nothing_allowed(&dir);
        terminal.forget();
        if typed == b"a" {
            // What was half typed is gone: Enter alone is no answer, and it is asked again.
            terminal.send(b"\r");
            terminal.asked_to_allow();
            nothing_allowed(&dir);
        }
        terminal.send(b"n\r");
        terminal.expect(b"kept out");
        assert!(terminal.wait().expect("it ends").success());
        nothing_allowed(&dir);
    }

    // Typed while the question was on its way to a terminal that is far: the reply comes after it.
    let dir = writes_outside("ask-far", "");
    let mut terminal = Terminal::start(&dir.join("game"), &["run", "main.tern"]);
    terminal.expect(b"ready");
    go(&dir);
    let reply = terminal.reply_to_a_question();
    terminal.send(b"a\r");
    terminal.send(&reply);
    terminal.expect(PROMPT);
    assert!(!terminal.read(Duration::from_millis(500), Some(b"let in")));
    nothing_allowed(&dir);
    terminal.send(b"o\r");
    terminal.expect(b"let in");
    assert!(terminal.wait().expect("it ends").success());
    assert!(dir.join("out.txt").is_file());

    // Replies to what the program asked itself come first: they are not the one waited for, so
    // what is typed between them and that one does not count either.
    let dir = writes_outside("ask-own", "print('\\x1b[c\\x1b[6n', end='')");
    let mut terminal = Terminal::start(&dir.join("game"), &["run", "main.tern"]);
    terminal.expect(b"ready");
    go(&dir);
    let reply = terminal.reply_to_a_question();
    terminal.send(b"\x1b[?62c\x1b[1;1R");
    // Longer than the keyboard has to be left alone: nothing may be asked yet.
    assert!(!terminal.read(Duration::from_millis(1500), Some(PROMPT)));
    terminal.send(b"a\r");
    terminal.send(&reply);
    terminal.expect(PROMPT);
    assert!(!terminal.read(Duration::from_millis(500), Some(b"let in")));
    nothing_allowed(&dir);
    terminal.send(b"n\r");
    terminal.expect(b"kept out");
    assert!(terminal.wait().expect("it ends").success());
    nothing_allowed(&dir);

    // A terminal that does not reply is asked after a while, and takes the answer all the same.
    let dir = writes_outside("ask-mute", "");
    let mut terminal = Terminal::start(&dir.join("game"), &["run", "main.tern"]);
    terminal.expect(b"ready");
    go(&dir);
    terminal.expect(PROMPT);
    terminal.send(b"n\r");
    terminal.expect(b"kept out");
    assert!(terminal.wait().expect("it ends").success());
    nothing_allowed(&dir);
}

/// A program that hides what the terminal writes does not hide the question.
#[test]
fn a_permission_question_shows_whatever_the_program_left_on() {
    // Black on black by default and by name, concealed, not shown until later, another character
    // set, under a picture, and a title left open that would take in what follows. No line end, so
    // that it is still in the program when the question is made.
    let before = "e = '\\x1b'\n\
        print(e + ']10;#000000\\x07' + e + ']11;#000000\\x07' + e + '[30;40;8m' + e + '[?2026h'\n\
        \x20   + e + '_Ga=T,f=24,s=1,v=1,c=80,r=24;AAAA' + e + '\\\\' + e + '(0'\n\
        \x20   + e + ']0;LEFT-OPEN', end='')";
    let dir = writes_outside("ask-hidden", before);
    std::fs::write(dir.join("game/go"), "").expect("written");
    let mut terminal = Terminal::start(&dir.join("game"), &["run", "main.tern"]);
    terminal.asked_to_allow();
    let said = String::from_utf8_lossy(&terminal.output).into_owned();
    let left = said.find("]0;LEFT-OPEN").expect("what the program wrote") + 12;
    let question = said.find("wants to read and write").expect("the question");
    assert!(left < question, "{said:?}");
    let between = &said[left..question];
    for put_back in [
        // The title ends here, and is not the question.
        "\x18\x1b\\",
        // Text again in the Tektronix window, and output no longer goes to a printer.
        "\x1b\x0c\x1f",
        "\x1b[4i",
        "\x1b[?2026l",
        "\x1b[!p",
        "\x1b(B\x0f",
        "\x1b]104\x1b\\",
        "\x1b]110\x1b\\",
        "\x1b]111\x1b\\",
        "\x1b_Ga=d,d=A,q=2\x1b\\",
    ] {
        assert!(between.contains(put_back), "{put_back:?} in {between:?}");
    }
    // Nothing of the program's comes after: it is all out before the question is begun.
    assert!(between.starts_with("\x18\x1b\\"), "{between:?}");
    // What was on the screen is scrolled out of it, all 24 rows.
    let (_, scroll) = between.split_once("\x1b[999;1H").expect("to the last row");
    assert!(scroll.matches('\n').count() >= 24, "{scroll:?}");
    // In colors of its own, line and prompt.
    assert!(
        between.contains("\x1b[0;1;37;40;38;2;255;255;255;48;2;1;1;1mThe program in"),
        "{between:?}"
    );
    // And the question is written once more just before it takes an answer.
    let (_, later) = said.split_once("\x1b[6n\x1b8").expect("asked");
    let (again, _) = later.split_once("mAllow? ").expect("the prompt");
    assert!(again.contains("\x1b]111\x1b\\"), "{again:?}");
    assert!(again.contains("wants to read and write"), "{again:?}");
    terminal.send(b"n\r");
    terminal.expect(b"kept out");
    assert!(terminal.wait().expect("it ends").success());
    nothing_allowed(&dir);
}

/// A signal at a question ends the program and leaves the terminal as it was, also once a window
/// has made the engine handle the signals itself.
#[test]
fn a_signal_at_a_permission_question_leaves_the_terminal_as_it_was() {
    let window = "import te\ndef update(dt):\n    te.quit()\nte.run(update)";
    for (name, before) in [("ask-term", ""), ("ask-term-window", window)] {
        let dir = writes_outside(name, before);
        std::fs::write(dir.join("game/go"), "").expect("written");
        let mut terminal = Terminal::start(&dir.join("game"), &["run", "main.tern"]);
        if !before.is_empty() {
            terminal.entered();
        }
        terminal.asked_to_allow();
        terminal.signal(libc::SIGTERM);
        let status = terminal.wait().expect("the signal ends it");
        assert_eq!(status.signal(), Some(libc::SIGTERM), "{name}: {status}");
        assert_eq!(modes(&terminal.slave), terminal.modes_at_start, "{name}");
        nothing_allowed(&dir);
    }
}

// `tern home`: what it opens runs in the same terminal, and Home is shown again when that ends.

/// Sent when a window takes the screen; the question about the keyboard follows.
const KEYBOARD_ASKED: &[u8] = b"\x1b[?u\x1b[c";

impl Terminal {
    /// Forgets what was written, so that the next thing waited for is a new one.
    fn forget(&mut self) {
        self.output.clear();
    }

    /// The characters on the screen, after all that was written: the engine moves the cursor over
    /// cells that do not change, so what is read on the screen is not one run of bytes.
    fn screen(&self) -> String {
        let text = String::from_utf8_lossy(&self.output);
        let mut rows = vec![vec![' '; 90]; 30];
        let (mut row, mut col) = (0usize, 0usize);
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut numbers = String::new();
                        let end = chars.by_ref().find(|&c| {
                            let ends = ('@'..='~').contains(&c);
                            if !ends {
                                numbers.push(c);
                            }
                            ends
                        });
                        let mut parts = numbers.split(';').map(|n| n.parse().unwrap_or(1usize));
                        match end {
                            Some('H') => {
                                row = parts.next().unwrap_or(1).saturating_sub(1);
                                col = parts.next().unwrap_or(1).saturating_sub(1);
                            }
                            Some('J') => rows = vec![vec![' '; 90]; 30],
                            _ => {}
                        }
                    }
                    Some(']') => {
                        chars.by_ref().find(|&c| c == '\x07' || c == '\\');
                    }
                    _ => {}
                },
                '\r' => col = 0,
                '\n' => row += 1,
                c => {
                    if let Some(cell) = rows.get_mut(row).and_then(|r| r.get_mut(col)) {
                        *cell = c;
                    }
                    col += 1;
                }
            }
        }
        rows.iter()
            .map(|r| r.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Waits for `words` to be on the screen.
    fn reads(&mut self, words: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !self.screen().contains(words) {
            assert!(
                Instant::now() < end,
                "{words:?} is not on the screen:\n{}",
                self.screen()
            );
            self.read(Duration::from_millis(20), None);
        }
    }

    /// Waits for `words` to have left the screen.
    fn no_longer_reads(&mut self, words: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.screen().contains(words) {
            assert!(Instant::now() < end, "{words:?} is still on the screen");
            self.read(Duration::from_millis(20), None);
        }
    }

    /// Waits for a window to take the screen, then for `what` to be on it.
    fn shows(&mut self, what: &str) {
        self.expect(KEYBOARD_ASKED);
        self.send(b"\x1b[?62c");
        self.reads(what);
    }

    /// Sends a key and waits for the window that it leads to. The key is sent once the program reads
    /// keys, which a window that has drawn does.
    fn press_for_window(&mut self, key: &[u8], what: &str) {
        self.forget();
        self.send(key);
        self.shows(what);
    }

    /// The process that the program is running for itself.
    fn running(&self) -> libc::pid_t {
        let id = self.child.id();
        let children = std::fs::read_to_string(format!("/proc/{id}/task/{id}/children"))
            .expect("the children are listed");
        children
            .split_whitespace()
            .next()
            .expect("a program is running")
            .parse()
            .expect("a number")
    }

    /// Leaves Home from the sections with `q` and the question that follows.
    fn leave_home(mut self) {
        self.forget();
        self.send(b"q");
        self.reads("Leave Tern Home?");
        self.send(b"\r");
        let status = self.wait().expect("Home ends");
        assert!(status.success(), "{status}");
        assert_eq!(modes(&self.slave), self.modes_at_start);
        assert!(self.wrote(b"\x1b[?1049l"));
    }
}

/// A folder to start Home in: a project that fails, one that loops, one that only prints and one that
/// fails once its window is open.
fn home_folder(name: &str) -> PathBuf {
    let dir = folder(name);
    let _ = std::fs::remove_file(dir.join("pic.png"));
    for (project, source) in [
        ("fails", "print('BEFORE-THE-END')\nboom()\n"),
        ("says", "print('PRINTED-BY-IT')\n"),
        (
            "window",
            "import te\ndef draw():\n    boom()\nte.run(draw=draw)\n",
        ),
        (
            "loops",
            "import te\ndef draw():\n    te.text(1, 1, 'LOOPING')\nte.run(draw=draw)\n",
        ),
    ] {
        let project = dir.join("projects").join(project);
        std::fs::create_dir_all(&project).expect("a folder");
        std::fs::write(project.join("tern.toml"), "").expect("a project file");
        std::fs::write(project.join("main.tern"), source).expect("a script");
    }
    dir
}

/// The first of Home's windows, showing Files at `projects`: `..`, `fails`, `loops`, `says`, `window`,
/// with the first project selected.
fn home_in_files(dir: &std::path::Path) -> Terminal {
    let mut terminal = Terminal::start(dir, &["home", "projects"]);
    terminal.shows("parent folder");
    terminal
}

const DOWN: &[u8] = b"\x1b[B";

#[test]
fn home_opens_a_game_and_is_back_where_it_was() {
    let dir = folder("home-game");
    let mut terminal = Terminal::start(&dir, &["home"]);
    terminal.shows("Slime Hopper");
    // The second game of the list.
    terminal.send(DOWN);
    terminal.reads("Against the computer");
    terminal.press_for_window(b"\r", "one player");
    terminal.press_for_window(b"q", "Against the computer");
    // And again: it is still the selected one.
    terminal.press_for_window(b"\r", "one player");
    terminal.press_for_window(b"q", "Slime Hopper");
    terminal.leave_home();
}

#[test]
fn home_waits_after_a_program_that_failed_or_only_printed() {
    let dir = home_folder("home-fails");
    let mut terminal = home_in_files(&dir);
    terminal.forget();
    terminal.send(b"r");
    terminal.expect(b"Press Enter to go back to Tern Home.");
    assert!(terminal.wrote(b"BEFORE-THE-END"));
    assert!(terminal.wrote(b"NameError: name 'boom' is not defined"));
    assert!(terminal.wrote(b"fails ended with an error (exit code 1)."));
    // It waits: nothing takes the screen until Enter.
    terminal.read(Duration::from_millis(300), None);
    assert!(!terminal.wrote(ENTERED));
    terminal.press_for_window(b"\r", "fails ended with an error");

    terminal.send(DOWN);
    terminal.send(DOWN);
    terminal.forget();
    terminal.send(b"r");
    terminal.expect(b"Press Enter to go back to Tern Home.");
    assert!(terminal.wrote(b"PRINTED-BY-IT"));
    assert!(terminal.wrote(b"The program ended."));
    terminal.press_for_window(b"\r", "parent folder");

    // The error screen of a game, left with Esc: the traceback is read before Home comes back.
    terminal.send(DOWN);
    terminal.send(DOWN);
    terminal.send(DOWN);
    terminal.press_for_window(b"r", "Script error");
    terminal.forget();
    terminal.send(b"\x1b");
    terminal.expect(b"window ended with an error (exit code 1).");
    terminal.expect(b"Press Enter");
    assert!(terminal.wrote(b"NameError: name 'boom' is not defined"));
    terminal.press_for_window(b"\r", "window ended with an error");
    terminal.leave_home();
}

#[test]
fn home_is_back_after_ctrl_c_and_after_a_program_is_killed() {
    let dir = home_folder("home-ctrl-c");
    let mut terminal = home_in_files(&dir);
    terminal.send(DOWN);
    terminal.press_for_window(b"r", "LOOPING");
    // Ctrl+C ends what runs, not Home, and nothing is said about it.
    terminal.press_for_window(b"\x03", "parent folder");

    // A signal to all of them, as Ctrl+C is before a program has the keyboard.
    terminal.press_for_window(b"r", "LOOPING");
    terminal.forget();
    // SAFETY: the group that the program started by this test leads.
    unsafe { libc::kill(-(terminal.child.id() as libc::pid_t), libc::SIGINT) };
    terminal.shows("parent folder");

    // One that cannot give the terminal back: Home does.
    terminal.press_for_window(b"r", "LOOPING");
    let running = terminal.running();
    terminal.forget();
    // SAFETY: the program that Home, started by this test, is running.
    unsafe { libc::kill(running, libc::SIGKILL) };
    terminal.expect(b"loops stopped unexpectedly (signal 9).");
    terminal.expect(b"Press Enter");
    assert!(terminal.wrote(b"\x1b[?1049l"), "the screen was left");
    assert!(
        terminal.wrote(b"\x1b[?2004l"),
        "bracketed paste was left on"
    );
    assert_eq!(modes(&terminal.slave), terminal.modes_at_start);
    terminal.press_for_window(b"\r", "stopped unexpectedly");
    terminal.leave_home();
}

#[test]
fn ctrl_c_in_the_editor_keeps_what_was_written() {
    let dir = home_folder("home-editor");
    std::fs::write(dir.join("projects/a.txt"), "old\n").expect("a file");
    let mut terminal = home_in_files(&dir);
    // Past the four projects, the file.
    for _ in 0..4 {
        terminal.send(DOWN);
    }
    terminal.send(b"e");
    terminal.reads("Close Esc");
    terminal.send(b"NEW");
    terminal.reads("(not saved)");
    // The window closes and opens again, with the text still there.
    terminal.press_for_window(b"\x03", "Ctrl+C does not copy here");
    terminal.reads("NEWold");
    // Ctrl+S.
    terminal.forget();
    terminal.send(b"\x13");
    terminal.reads("Saved.");
    assert_eq!(
        std::fs::read_to_string(dir.join("projects/a.txt")).expect("the file"),
        "NEWold\n"
    );
    // Something else writes the file meanwhile. Leaving asks to save, and saving asks again before it
    // writes over what is there now; the button that has the focus does not.
    std::fs::write(dir.join("projects/a.txt"), "theirs\n").expect("the file");
    terminal.send(b"!");
    terminal.reads("(not saved)");
    terminal.send(b"\x1b");
    terminal.reads("Discard changes");
    terminal.send(b"\r");
    terminal.reads("Changed on disk");
    terminal.send(b"\r");
    terminal.no_longer_reads("Changed on disk");
    terminal.send(b"\x1b");
    terminal.reads("Discard changes");
    assert_eq!(
        std::fs::read_to_string(dir.join("projects/a.txt")).expect("the file"),
        "theirs\n"
    );
    terminal.send(b"\r");
    terminal.reads("Changed on disk");
    // To "Save over it", which closes the file once it is written.
    terminal.send(b"\x1b[C");
    terminal.send(b"\r");
    terminal.no_longer_reads("Close Esc");
    assert_eq!(
        std::fs::read_to_string(dir.join("projects/a.txt")).expect("the file"),
        "NEW!old\n"
    );
    terminal.leave_home();
}

#[test]
fn a_script_run_from_the_editor_leads_back_to_the_editor() {
    let dir = home_folder("home-run");
    let mut terminal = home_in_files(&dir);
    // Into `loops`, which holds `main.tern` and `tern.toml`.
    terminal.send(DOWN);
    terminal.send(b"\r");
    terminal.reads("main.tern");
    terminal.send(b"e");
    terminal.reads("Run F5");
    // F5.
    terminal.press_for_window(b"\x1b[15~", "LOOPING");
    terminal.press_for_window(b"\x03", "Run F5");
    terminal.reads("main.tern");
    terminal.send(b"\x1b");
    terminal.no_longer_reads("Run F5");
    terminal.leave_home();
}

/// Without bracketed paste a paste arrives as keys, its Tabs and line ends among them.
#[test]
fn a_paste_into_the_editor_presses_no_button() {
    let dir = home_folder("home-paste");
    let file = dir.join("projects/a.tern");
    std::fs::write(&file, "old\n").expect("a file");
    let mut terminal = home_in_files(&dir);
    // Past the four projects, the file.
    for _ in 0..4 {
        terminal.send(DOWN);
    }
    terminal.send(b"e");
    terminal.reads("Close Esc");
    terminal.send(b"def f():\r\t\tprint(1)\rEND");
    terminal.reads("ENDold");
    assert!(
        !terminal.screen().contains("Run a script"),
        "{}",
        terminal.screen()
    );
    assert_eq!(std::fs::read_to_string(&file).expect("the file"), "old\n");
    // Ctrl+S.
    terminal.send(b"\x13");
    terminal.reads("Saved.");
    assert_eq!(
        std::fs::read_to_string(&file).expect("the file"),
        "def f():\n        print(1)\nENDold\n"
    );
    terminal.send(b"\x1b");
    terminal.no_longer_reads("Close Esc");
    terminal.leave_home();
}

/// Between the marks of bracketed paste the text is one paste: it goes into the text as it is, and on a
/// button it presses nothing.
#[test]
fn a_marked_paste_goes_into_the_editor_and_presses_no_button() {
    let dir = home_folder("home-marked-paste");
    let file = dir.join("projects/a.tern");
    std::fs::write(&file, "if 1:\n\told()\n").expect("a file");
    let mut terminal = home_in_files(&dir);
    // Past the four projects, the file.
    for _ in 0..4 {
        terminal.send(DOWN);
    }
    terminal.send(b"e");
    terminal.reads("Close Esc");
    assert!(terminal.wrote(b"\x1b[?2004h"), "bracketed paste is on");
    terminal.send(b"\x1b[200~def f():\r\tprint(1)\r\x1b[201~");
    terminal.reads("print(1)");
    assert!(
        !terminal.screen().contains("Run a script"),
        "{}",
        terminal.screen()
    );
    // Ctrl+S.
    terminal.send(b"\x13");
    terminal.reads("Saved.");
    assert_eq!(
        std::fs::read_to_string(&file).expect("the file"),
        "def f():\n\tprint(1)\nif 1:\n\told()\n"
    );
    // With the focus on a button, the last one, which closes: neither Enter nor Space presses it, and
    // Tab stays where it is. Three times Shift+Tab on from there would be elsewhere if it had moved.
    terminal.send(b"\x1b[Z");
    terminal.send(b"\x1b[200~ \r\t \r\x1b[201~");
    // Back to the text.
    terminal.send(b"\x1b[Z\x1b[Z\x1b[Z");
    terminal.send(b"Q");
    terminal.reads("Qif 1:");
    terminal.send(b"\x1b");
    terminal.reads("Discard changes");
    // To "Discard changes".
    terminal.send(b"\x1b[C");
    terminal.send(b"\r");
    terminal.no_longer_reads("Close Esc");
    terminal.leave_home();
}

#[test]
fn home_leaves_no_log_in_the_folder_it_is_started_from() {
    let dir = folder("home-logs");
    let mut terminal = Terminal::start(&dir, &["home"]);
    terminal.shows("Slime Hopper");
    // An example, which runs where Home was started.
    terminal.send(DOWN);
    terminal.reads("Against the computer");
    terminal.press_for_window(b"\r", "one player");
    terminal.press_for_window(b"q", "Against the computer");
    terminal.leave_home();
    assert!(!dir.join("logs").exists());
    // The home folder of the test is `dir`: the log is with the rest of what the user keeps.
    assert!(dir.join(".tern/logs/tern.log").is_file());
}

impl Terminal {
    /// Waits for the question about a plugin, replying to it as a terminal does, and gives the
    /// digits that a yes to it is typed with.
    fn asked_about_a_plugin(&mut self) -> u32 {
        let reply = self.reply_to_a_question();
        self.send(&reply);
        self.expect(b" to refuse: ");
        let said = String::from_utf8_lossy(&self.output).into_owned();
        let (_, after) = said.rsplit_once("Type ").expect("the digits");
        let digits = after.split(' ').next().expect("the digits");
        assert!(
            said.contains(&format!(" a{digits} to allow it always")),
            "{said:?}"
        );
        digits.parse().expect("digits")
    }
}

#[test]
fn a_native_plugin_is_let_in_only_by_the_digits_of_its_question() {
    let dir = folder("plugin-question");
    std::fs::create_dir(dir.join("plugins")).expect("a folder");
    let plugin = dir.join("plugins/x.so");
    // Whether it may be loaded is asked before anything of it is read as a library.
    std::fs::write(&plugin, "not a library").expect("written");
    std::fs::write(
        dir.join("tern.toml"),
        "[permissions]\nnative_plugins = true\nfiles = [\"go\"]\n",
    )
    .expect("written");
    std::fs::write(
        dir.join("main.tern"),
        r#"import os, te_tern, time
print("\x1b[8mready")
while not os.path.exists("go"):
    time.sleep(0.01)
try:
    te_tern.load_plugin("x")
except ImportError:
    print("let", "in")
except PermissionError:
    print("kept", "out")
except KeyboardInterrupt:
    print("caught", "it")
"#,
    )
    .expect("written");

    let mut terminal = Terminal::start(&dir, &["run", "main.tern"]);
    terminal.expect(b"ready");
    terminal.forget();
    // What a program could have the user type just before.
    terminal.send(b"a\r");
    terminal.expect(b"a");
    std::fs::write(dir.join("go"), "").expect("written");
    let digits = terminal.asked_about_a_plugin();
    let said = String::from_utf8_lossy(&terminal.output).into_owned();
    assert!(said.contains("plugins/x.so"), "{said:?}");
    assert!(said.contains("SHA-256"), "{said:?}");
    assert!(said.contains("not of the libraries"), "{said:?}");
    // Colors and effects that the program left are undone before the question.
    assert!(said.contains("\x1b]110\x1b\\"), "{said:?}");
    // Neither the answers about a file nor other digits say yes.
    let wrong = if digits == 9999 { 1000 } else { digits + 1 };
    for typed in ["a", "o", "", &format!("a{wrong}")] {
        terminal.forget();
        terminal.send(format!("{typed}\r").as_bytes());
        assert_eq!(terminal.asked_about_a_plugin(), digits, "{typed:?}");
    }
    assert!(!terminal.wrote(b"let in"));
    terminal.send(b"n\r");
    terminal.expect(b"kept out");
    assert!(terminal.wait().expect("it ends").success());

    let mut terminal = Terminal::start(&dir, &["run", "main.tern"]);
    let digits = terminal.asked_about_a_plugin();
    assert!(!terminal.wrote(b"it has changed"));
    terminal.send(format!("a{digits}\r").as_bytes());
    terminal.expect(b"let in");
    assert!(terminal.wait().expect("it ends").success());

    // Remembered for good.
    let mut terminal = Terminal::start(&dir, &["run", "main.tern"]);
    terminal.expect(b"let in");
    assert!(!terminal.wrote(b" to refuse: "));
    assert!(terminal.wait().expect("it ends").success());

    // And asked about again when the file is another.
    std::fs::write(&plugin, "not a library either").expect("written");
    let mut terminal = Terminal::start(&dir, &["run", "main.tern"]);
    let digits = terminal.asked_about_a_plugin();
    assert!(terminal.wrote(b"it has changed"));
    terminal.send(format!("{digits}\r").as_bytes());
    terminal.expect(b"let in");
    assert!(terminal.wait().expect("it ends").success());

    // Ctrl+C at the question stops the program, and no `except` catches it.
    let mut terminal = Terminal::start(&dir, &["run", "main.tern"]);
    terminal.asked_about_a_plugin();
    terminal.send(b"\x03");
    let status = terminal.wait().expect("Ctrl+C ends it");
    let said = String::from_utf8_lossy(&terminal.output).into_owned();
    assert_eq!(status.code(), Some(130), "{status}: {said:?}");
    assert!(said.contains("KeyboardInterrupt"), "{said:?}");
    assert!(!said.contains("caught it"), "{said:?}");
}

#[test]
fn a_plugin_that_crashes_with_a_window_open_leaves_the_terminal_as_it_was() {
    if !compiler::can_build() {
        return;
    }
    let dir = folder("plugin-crash");
    let probe = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/probe.c");
    compiler::build(&probe, &dir.join("plugins/probe.so"), &[]);
    std::fs::write(
        dir.join("tern.toml"),
        "[permissions]\nnative_plugins = true\n",
    )
    .expect("written");
    std::fs::write(
        dir.join("main.tern"),
        "import te, te_tern\n\
         probe = te_tern.load_plugin('probe')\n\
         def update(dt):\n\
         \x20   probe.crash()\n\
         te.run(update)\n",
    )
    .expect("written");
    let mut terminal = Terminal::start(&dir, &["run", "main.tern"]);
    let digits = terminal.asked_about_a_plugin();
    terminal.send(format!("{digits}\r").as_bytes());
    terminal.entered();
    let status = terminal.wait().expect("the crash ends it");
    assert_eq!(status.signal(), Some(libc::SIGSEGV), "{status}");
    assert!(terminal.wrote(b"\x1b[?1049l"), "the screen was left");
    assert_eq!(modes(&terminal.slave), terminal.modes_at_start);
}
