//! `tern repl` as a program: with its input in a pipe, and on Linux in a pseudo terminal, where
//! lines are edited and Ctrl+C stops what runs.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn folder(name: &str) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("repl-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    folder
}

fn repl(folder: &PathBuf, input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tern"))
        .arg("repl")
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("tern starts");
    child
        .stdin
        .take()
        .expect("its input")
        .write_all(input.as_bytes())
        .expect("it reads");
    child.wait_with_output().expect("it ends")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn entries_are_run_one_after_another_and_their_values_shown() {
    let folder = folder("piped");
    std::fs::write(
        folder.join("helper.tern"),
        "def double(n):\n    return n * 2\n",
    )
    .expect("a module");
    let output = repl(
        &folder,
        "import helper\n\
         x = helper.double(21)\n\
         x\n\
         'text'\n\
         None\n\
         def add(a,\n        b):\n    return a + b\n\
         add(x,\n    x)\n\
         if x > 1:\n    print('big')\nelse:\n    print('small')\n\
         \n\
         for i in range(2):\n    i\n\n\
         1 +\n\
         1 / 0\n\
         nothing\n\
         x",
    );
    assert_eq!(
        text(&output.stdout),
        "42\n'text'\n84\nbig\n0\n1\n42\n",
        "{}",
        text(&output.stderr)
    );
    let errors = text(&output.stderr);
    assert!(errors.contains("SyntaxError"), "{errors}");
    assert!(
        errors.contains(
            "Traceback (most recent call last):\n  File \"<stdin>\", line 1, in <module>\n    \
             1 / 0\nZeroDivisionError: division by zero\n"
        ),
        "{errors}"
    );
    assert!(
        errors.contains("NameError: name 'nothing' is not defined"),
        "{errors}"
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn exit_ends_the_session_with_its_status() {
    let folder = folder("exit");
    for (input, status, said) in [
        ("exit()\nprint('no')\n", 0, ""),
        ("quit(3)\n", 3, ""),
        ("import sys\nsys.exit('bye')\n", 1, "bye\n"),
        ("raise SystemExit(5)\n", 5, ""),
        ("raise KeyboardInterrupt\nprint('on')\n", 0, ""),
    ] {
        let output = repl(&folder, input);
        assert_eq!(output.status.code(), Some(status), "{input}");
        if said.is_empty() {
            assert!(!text(&output.stdout).contains("no"), "{input}");
        } else {
            assert_eq!(text(&output.stderr), said, "{input}");
        }
    }
}

#[cfg(target_os = "linux")]
mod terminal {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::folder;

    /// `tern` with a pseudo terminal as its terminal.
    struct Terminal {
        master: File,
        child: Child,
        output: Vec<u8>,
        /// Where what has not been waited for yet starts.
        seen: usize,
    }

    impl Terminal {
        fn start(dir: &Path, args: &[&str]) -> Self {
            let size = libc::winsize {
                ws_row: 24,
                ws_col: 100,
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
            let (master, slave) =
                unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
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
            let child = command.spawn().expect("tern starts");
            Self {
                master,
                child,
                output: Vec::new(),
                seen: 0,
            }
        }

        fn fill(&mut self) {
            let mut poll = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid entry is passed, as the count says.
            if unsafe { libc::poll(&mut poll, 1, 20) } <= 0 {
                return;
            }
            let mut chunk = [0u8; 4096];
            if let Ok(n) = self.master.read(&mut chunk) {
                self.output.extend_from_slice(&chunk[..n]);
            }
        }

        /// Waits for `what` to be written after what was waited for before.
        fn expect(&mut self, what: &str) {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                let found = self.output[self.seen..]
                    .windows(what.len())
                    .position(|w| w == what.as_bytes());
                if let Some(at) = found {
                    self.seen += at + what.len();
                    return;
                }
                assert!(
                    Instant::now() < end,
                    "{what:?} was not written, only {:?}",
                    String::from_utf8_lossy(&self.output[self.seen..])
                );
                self.fill();
            }
        }

        fn send(&mut self, text: &str) {
            self.master
                .write_all(text.as_bytes())
                .expect("the terminal takes it");
        }

        /// Types a line once the prompt is there.
        fn line(&mut self, prompt: &str, text: &str) {
            self.expect(prompt);
            // The editor reads keys in raw mode a moment after it writes the prompt.
            std::thread::sleep(Duration::from_millis(100));
            self.send(text);
            std::thread::sleep(Duration::from_millis(100));
            self.send("\r");
            // The editor redraws the prompt while a line is typed: what comes after the end of
            // the line is what answers it.
            self.expect("\n");
        }

        fn wait(&mut self) -> Option<i32> {
            let end = Instant::now() + Duration::from_secs(20);
            while Instant::now() < end {
                if let Some(status) = self.child.try_wait().expect("the program is waited for") {
                    return status.code();
                }
                self.fill();
            }
            panic!("the program did not end");
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn ctrl_c_stops_an_endless_loop_and_the_session_goes_on() {
        let dir = folder("loop");
        let mut terminal = Terminal::start(&dir, &["repl"]);
        terminal.line(">>> ", "kept = 40");
        terminal.line(">>> ", "while True:");
        // The body is indented for the next line already.
        terminal.line("... ", "kept = kept");
        terminal.line("... ", "");
        std::thread::sleep(Duration::from_millis(500));
        terminal.send("\x03");
        terminal.expect("KeyboardInterrupt");
        terminal.line(">>> ", "kept + 2");
        terminal.expect("42");
        // A sleep and a wait for input are stopped too.
        terminal.line(">>> ", "import time");
        terminal.line(">>> ", "time.sleep(1000)");
        std::thread::sleep(Duration::from_millis(500));
        terminal.send("\x03");
        terminal.expect("KeyboardInterrupt");
        terminal.line(">>> ", "input('name? ')");
        terminal.expect("name? ");
        std::thread::sleep(Duration::from_millis(500));
        terminal.send("\x03");
        terminal.expect("KeyboardInterrupt");
        // While a line is typed it drops the line. The interrupted input() takes nothing of it.
        terminal.expect(">>> ");
        std::thread::sleep(Duration::from_millis(100));
        terminal.send("half a li");
        terminal.send("\x03");
        terminal.expect("KeyboardInterrupt");
        terminal.line(">>> ", "'still here'");
        terminal.expect("'still here'\r\n");
        terminal.line(">>> ", "input('again? ')");
        terminal.line("again? ", "yes");
        terminal.expect("'yes'\r\n");
        terminal.line(">>> ", "exit(7)");
        assert_eq!(terminal.wait(), Some(7));
    }

    #[test]
    fn lines_are_completed_and_kept_in_the_history() {
        let dir = folder("history");
        let mut terminal = Terminal::start(&dir, &["repl"]);
        terminal.line(">>> ", "import math");
        terminal.line(">>> ", "math.isq\t(17)");
        terminal.expect("4\r\n");
        terminal.expect(">>> ");
        std::thread::sleep(Duration::from_millis(100));
        terminal.send("\x04");
        assert_eq!(terminal.wait(), Some(0));
        let history = std::fs::read_to_string(dir.join(".tern_history")).expect("a history");
        assert!(history.contains("math.isqrt(17)"), "{history}");

        // The next session has it: the up key brings the last line back.
        let mut terminal = Terminal::start(&dir, &["repl"]);
        terminal.line(">>> ", "import math");
        terminal.expect(">>> ");
        std::thread::sleep(Duration::from_millis(100));
        terminal.send("\x1b[A\x1b[A\r");
        terminal.expect("4\r\n");
        terminal.line(">>> ", "exit()");
        assert_eq!(terminal.wait(), Some(0));
    }

    #[test]
    fn ctrl_c_ends_tern_run_with_130_and_a_traceback() {
        let dir = folder("run");
        std::fs::write(
            dir.join("loop.tern"),
            "print('go')\nwhile True:\n    pass\n",
        )
        .expect("a script");
        let mut terminal = Terminal::start(&dir, &["run", "loop.tern"]);
        terminal.expect("go");
        std::thread::sleep(Duration::from_millis(200));
        terminal.send("\x03");
        terminal.expect("KeyboardInterrupt");
        assert_eq!(terminal.wait(), Some(130));
    }
}
