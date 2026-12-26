//! Linux: the terminal is given back on every way out.
//!
//! Each test runs a real program inside a pseudo terminal: this same test binary, started again to run
//! only [`program_in_the_terminal`], which is told what to do by an environment variable. The test then
//! sends it signals and checks the bytes it wrote and the terminal modes it left behind.
#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use te_term::{
    App, Backend, Cell, CellGrid, Color, Control, CrosstermBackend, Event, FrameInfo, Key, KeyKind,
    RunOptions, Style, run,
};

const SCENARIO: &str = "TE_PTY_SCENARIO";
/// Descriptor the pretend shell reads its orders from.
const ORDERS: &str = "TE_PTY_ORDERS";
/// Longest wait for anything to happen.
const PATIENCE: Duration = Duration::from_secs(20);

const KEYBOARD_QUERY: &[u8] = b"\x1b[?u\x1b[c";
const MAIN_SCREEN: &[u8] = b"\x1b[?1049l";
const ENGINE_SCREEN: &[u8] = b"\x1b[?1049h";

// ---------------------------------------------------------------------------------------------------
// The program inside the terminal.

/// Draws "READY", or noise on the whole screen, and can end in the ways a game could.
struct Program {
    scenario: String,
    seed: u32,
}

impl App for Program {
    fn event(&mut self, event: &Event) -> Control {
        match event {
            Event::Key(k) if k.kind == KeyKind::Press && k.key == Key::Char('q') => Control::Quit,
            Event::Paste(text) => {
                println!("PASTED {text:?};");
                Control::Continue
            }
            _ => Control::Continue,
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        if self.scenario == "twice" {
            if info.frame % 5 == 4 {
                println!("TICK;");
            }
            // What the program starts from here gets this standard input: it has to be the one it was
            // given, though a backend is reading it without blocking between frames.
            let mut child = Command::new("sh");
            child.args(["-c", "grep ^flags: /proc/self/fdinfo/0"]);
            if info.frame == 1 {
                let said = child.stdin(Stdio::inherit()).output().unwrap().stdout;
                let said = String::from_utf8_lossy(&said);
                let octal = said.split_whitespace().nth(1).unwrap();
                let flags = i32::from_str_radix(octal, 8).unwrap();
                let blocking = flags & libc::O_NONBLOCK == 0;
                println!(
                    "CHILD-INPUT-{};",
                    if blocking { "BLOCKS" } else { "DOES-NOT-BLOCK" }
                );
            }
        }
        if ["busy", "abort-busy"].contains(&self.scenario.as_str()) {
            for y in 0..grid.rows() {
                for x in 0..grid.cols() {
                    self.seed = self
                        .seed
                        .wrapping_mul(1_664_525)
                        .wrapping_add(1_013_904_223);
                    let [r, g, b, _] = self.seed.to_le_bytes();
                    let style = Style {
                        bg: Color::Rgb(r, g, b),
                        ..Style::default()
                    };
                    grid.set(x, y, Cell { ch: ' ', style });
                }
            }
        }
        grid.put_text(0, 0, "READY", Style::default());
        if info.frame == 3 {
            match self.scenario.as_str() {
                "panic-main" => panic!("boom on the main thread"),
                "panic-thread" => {
                    let _ = thread::spawn(|| panic!("boom in a worker")).join();
                }
                "fork" => fork_copies(grid),
                "exit" => std::process::exit(7),
                "abort" | "abort-busy" => std::process::abort(),
                "overflow" => {
                    std::hint::black_box(recurse(0));
                }
                _ => {}
            }
        }
        Control::Continue
    }
}

/// Forks twice: one copy is killed, the other one exits. Says on the screen what happened.
fn fork_copies(grid: &mut CellGrid) {
    for (row, killed) in [(1, true), (2, false)] {
        // SAFETY: the copy only sends itself a signal or exits.
        let copy = unsafe { libc::fork() };
        if copy == 0 {
            if killed {
                // SAFETY: a signal to itself, then ending without running anything.
                unsafe {
                    libc::raise(libc::SIGTERM);
                    thread::sleep(Duration::from_secs(1));
                    libc::_exit(0);
                }
            }
            std::process::exit(0);
        }
        let mut status = 0;
        // SAFETY: our own child, and a valid place for the status.
        unsafe { libc::waitpid(copy, &mut status, 0) };
        let said = if killed && libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGTERM
        {
            "COPY-ENDED-BY-SIGTERM"
        } else if !killed && libc::WIFEXITED(status) {
            "COPY-EXITED"
        } else {
            "COPY-WRONG"
        };
        grid.put_text(0, row, said, Style::default());
    }
}

#[allow(unconditional_recursion)]
fn recurse(depth: u64) -> u64 {
    let local = std::hint::black_box([depth; 64]);
    recurse(depth + 1) + local[0]
}

/// Forks twice, and each copy panics and unwinds as far as dropping the backend: once with the standard
/// output free, and once while another thread holds it, as the writer does during a frame.
fn fork_copies_that_panic(backend: CrosstermBackend) -> CrosstermBackend {
    for held in [false, true] {
        let (release, released) = mpsc::channel::<()>();
        let (taken, taking) = mpsc::channel();
        let holder = thread::spawn(move || {
            let lock = held.then(|| std::io::stdout().lock());
            taken.send(()).unwrap();
            let _ = released.recv();
            drop(lock);
        });
        taking.recv().unwrap();
        // SAFETY: the copy panics, drops what it has and ends without running anything else.
        let copy = unsafe { libc::fork() };
        if copy == 0 {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _backend = backend;
                panic!("boom in a copy");
            }));
            // SAFETY: no arguments to get wrong.
            unsafe { libc::_exit(0) };
        }
        let start = Instant::now();
        let mut status = 0;
        // SAFETY: our own child, and a valid place for the status.
        while unsafe { libc::waitpid(copy, &mut status, libc::WNOHANG) } == 0 {
            if start.elapsed() > Duration::from_secs(5) {
                // SAFETY: our own child.
                unsafe { libc::kill(copy, libc::SIGKILL) };
            }
            thread::sleep(Duration::from_millis(10));
        }
        drop(release);
        holder.join().unwrap();
        let ended = libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
        println!("{}", if ended { "COPY-ENDED" } else { "COPY-HUNG" });
    }
    backend
}

/// Widens the moment between the installation of the signal handlers and the setup of the terminal:
/// another thread holds the standard output, which the setup waits for, and lets go of it only when the
/// signal thread has decided what to do and is about to end the program.
fn hold_the_setup_until_the_program_is_ending() {
    let (release, released) = mpsc::channel();
    let (held, holding) = mpsc::channel();
    thread::spawn(move || {
        let _output = std::io::stdout().lock();
        held.send(()).unwrap();
        let _ = released.recv();
    });
    holding.recv().unwrap();
    tracing::subscriber::set_global_default(AtTheEnd(Mutex::new(release))).unwrap();
}

/// A log that is slow to write what the signal thread says, and releases the output meanwhile.
struct AtTheEnd(Mutex<mpsc::Sender<()>>);

impl tracing::Subscriber for AtTheEnd {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        if thread::current().name() == Some("tern-signals") {
            let _ = self.0.lock().unwrap().send(());
            thread::sleep(Duration::from_millis(500));
        }
    }
}

/// Leaves the calling thread with as little room for signals as a processor with large registers leaves
/// of the stack that the standard library makes: too little for one signal on top of another.
fn tighten_the_signal_stack() {
    let memory = Box::leak(vec![0u8; 7168].into_boxed_slice());
    let stack = libc::stack_t {
        ss_sp: memory.as_mut_ptr().cast(),
        ss_flags: 0,
        ss_size: memory.len(),
    };
    // SAFETY: the memory lives as long as the program.
    let set = unsafe { libc::sigaltstack(&stack, std::ptr::null_mut()) };
    assert_eq!(set, 0, "{}", std::io::Error::last_os_error());
}

/// Not a test of its own: does nothing unless another test starts it inside a terminal.
#[test]
fn program_in_the_terminal() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    if let Some(job) = scenario.strip_prefix("job-") {
        mind_a_job(job);
    }
    if scenario.starts_with("shell") {
        pretend_shell(&scenario);
        return;
    }
    if scenario == "overflow" {
        tighten_the_signal_stack();
    }
    let options = RunOptions {
        fps: 60,
        max_frames: None,
        max_duration: Some(PATIENCE * 2),
    };
    if scenario == "signal-before-setup" {
        hold_the_setup_until_the_program_is_ending();
    }
    let mut program = Program { scenario, seed: 1 };
    let played = (|| -> std::io::Result<_> {
        if ["after-drop", "twice", "second-away"].contains(&program.scenario.as_str()) {
            let mut first = CrosstermBackend::enter()?;
            run(
                &mut first,
                &mut program,
                RunOptions {
                    max_frames: Some(3),
                    ..options
                },
            )?;
        }
        if program.scenario == "after-drop" {
            println!("DROPPED");
            thread::sleep(PATIENCE * 2);
        }
        if program.scenario == "second-away" {
            println!("DROPPED");
            // Until the shell takes the terminal away: the second backend is set up in the background.
            // SAFETY: no pointers.
            while unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) == libc::getpgrp() } {
                thread::sleep(Duration::from_millis(5));
            }
        }
        let mut backend = CrosstermBackend::enter()?;
        if program.scenario == "fork-panic" {
            backend = fork_copies_that_panic(backend);
        }
        if program.scenario == "reading" {
            println!("READY");
            // Waiting inside crossterm, which is where a closed terminal can trap a program.
            loop {
                backend.poll_event(PATIENCE * 2)?;
            }
        }
        run(&mut backend, &mut program, options)
    })();
    // The program gets its standard input back as it was.
    // SAFETY: no pointers.
    if unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_GETFL) } & libc::O_NONBLOCK != 0 {
        println!("INPUT-LEFT-NOT-BLOCKING");
    }
    match played {
        Ok(_) => println!("DONE"),
        Err(e) => {
            println!("ERROR: {e}");
            eprintln!("ERROR: {e}");
            std::process::exit(3);
        }
    }
}

/// The least a shell does for a job: it is there, so that the program can be stopped (the kernel does not
/// stop, with SIGTSTP, a program that nothing could continue). When the program stops this stops too, for
/// the test to see it; then it ends as the program did.
fn mind_a_job(scenario: &str) -> ! {
    // SAFETY: ignoring a signal.
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let program = spawn_job(scenario, false);
    println!("JOB {program};");
    loop {
        let mut status = 0;
        // SAFETY: our own child, and a valid place for the status.
        let found = unsafe { libc::waitpid(program, &mut status, libc::WUNTRACED) };
        assert_eq!(found, program);
        if libc::WIFSTOPPED(status) {
            println!("STOPPED-BY {}", libc::WSTOPSIG(status));
            // SAFETY: the test continues us.
            unsafe { libc::raise(libc::SIGSTOP) };
        } else if libc::WIFSIGNALED(status) {
            // SAFETY: the same end for us.
            unsafe {
                libc::signal(libc::WTERMSIG(status), libc::SIG_DFL);
                libc::raise(libc::WTERMSIG(status));
            }
        } else {
            std::process::exit(libc::WEXITSTATUS(status));
        }
    }
}

/// Starts the program in a process group of its own, as a shell with job control does, and unless it is
/// for the background gives it the terminal. The caller has SIGTTOU ignored.
fn spawn_job(scenario: &str, background: bool) -> i32 {
    let mut command = child_command(scenario);
    command.process_group(0);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            // While SIGTTOU is still ignored, or this would stop us before we even start.
            if !background {
                libc::tcsetpgrp(libc::STDIN_FILENO, libc::getpgrp());
            }
            libc::signal(libc::SIGTTOU, libc::SIG_DFL);
            Ok(())
        });
    }
    let program = i32::try_from(command.spawn().unwrap().id()).unwrap();
    if !background {
        // SAFETY: plain system call on our own terminal.
        unsafe { libc::tcsetpgrp(libc::STDIN_FILENO, program) };
    }
    program
}

/// What a shell with job control does: runs the program in a process group of its own, and moves it
/// between the foreground and the background when the test says so. In the scenario "shell-background"
/// the program is started there (`program &`).
fn pretend_shell(scenario: &str) {
    let fd: i32 = std::env::var(ORDERS).unwrap().parse().unwrap();
    // SAFETY: the test passed this descriptor on for us to own.
    let mut orders = unsafe { File::from_raw_fd(fd) };
    let modes = modes_of(libc::STDIN_FILENO);
    // SAFETY: ignoring a signal. The shell changes the terminal while in the background.
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let background = scenario == "shell-background";
    if background {
        // What the terminal looks like while a shell edits a command line.
        let mut editing = modes;
        editing.c_lflag &= !(libc::ICANON | libc::ECHO);
        // SAFETY: a valid descriptor and modes read from it.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &editing) };
    }
    let job = if scenario == "shell-second" {
        "second-away"
    } else {
        "wait"
    };
    let program = spawn_job(job, background);
    // SAFETY: plain system calls on our own child and terminal, here and below.
    let give_terminal_to = |group| unsafe { libc::tcsetpgrp(libc::STDIN_FILENO, group) };
    let wait_for = |flags| {
        let mut status = 0;
        let found = unsafe { libc::waitpid(program, &mut status, flags) };
        (found, status)
    };
    loop {
        let mut order = [0u8];
        if orders.read(&mut order).unwrap() == 0 {
            unsafe { libc::kill(program, libc::SIGKILL) };
            return;
        }
        match order[0] {
            // Stop it, take the terminal back, and let it go on in the background (`bg`).
            b'b' => {
                unsafe { libc::kill(program, libc::SIGSTOP) };
                wait_for(libc::WUNTRACED);
                give_terminal_to(unsafe { libc::getpgrp() });
                unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &modes) };
                unsafe { libc::kill(program, libc::SIGCONT) };
                println!("IN-BACKGROUND");
            }
            b'?' => {
                let (found, status) = wait_for(libc::WNOHANG | libc::WUNTRACED);
                if found == 0 {
                    println!("STILL-RUNNING");
                } else {
                    println!("NOT-RUNNING {status}");
                }
            }
            // `fg` of a running job: the terminal changes hands and no signal is sent.
            b'f' => {
                give_terminal_to(program);
            }
            // Only take the terminal back, from a program that is not using it.
            b'a' => {
                give_terminal_to(unsafe { libc::getpgrp() });
            }
            // Wait until the job stops.
            b'w' => {
                let (_, status) = wait_for(libc::WUNTRACED);
                if libc::WIFSTOPPED(status) {
                    println!("STOPPED-BY {}", libc::WSTOPSIG(status));
                } else {
                    println!("ENDED-OTHERWISE {status}");
                }
            }
            // `fg` of a stopped job.
            b'F' => {
                unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &modes) };
                give_terminal_to(program);
                unsafe { libc::kill(program, libc::SIGCONT) };
            }
            // Wait until the job ends.
            b'e' => {
                let (_, status) = wait_for(0);
                println!("EXITED {status}");
                return;
            }
            // `t` ends a running job. `k` is `kill %1` of a stopped one: bash sends SIGCONT too, so that
            // it can act on the signal.
            order @ (b't' | b'k') => {
                unsafe { libc::kill(program, libc::SIGTERM) };
                if order == b'k' {
                    unsafe { libc::kill(program, libc::SIGCONT) };
                }
                let (_, status) = wait_for(libc::WUNTRACED);
                if libc::WIFSIGNALED(status) {
                    println!("ENDED-BY-SIGNAL {}", libc::WTERMSIG(status));
                } else {
                    println!("ENDED-OTHERWISE {status}");
                }
                return;
            }
            _ => unreachable!(),
        }
    }
}

// ---------------------------------------------------------------------------------------------------
// The other side of the terminal.

fn child_command(scenario: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["program_in_the_terminal", "--exact", "--nocapture", "-q"])
        .env(SCENARIO, scenario);
    command
}

/// The terminal modes that matter, in a form that can be compared.
type Modes = (u32, u32, u32, u32, [u8; 32]);

fn modes_of(fd: i32) -> libc::termios {
    // SAFETY: plain data, filled by the call.
    let mut modes: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `modes` is a valid place for the result.
    assert_eq!(unsafe { libc::tcgetattr(fd, &mut modes) }, 0, "tcgetattr");
    modes
}

fn comparable(m: libc::termios) -> Modes {
    (m.c_iflag, m.c_oflag, m.c_cflag, m.c_lflag, m.c_cc)
}

fn is_raw(m: Modes) -> bool {
    m.3 & (libc::ICANON | libc::ECHO | libc::ISIG) == 0
}

struct Pty {
    master: Option<Arc<File>>,
    /// Kept open so that the terminal and its modes outlive the program.
    slave: File,
    output: Arc<Mutex<Vec<u8>>>,
    /// While set, nobody reads what the program writes, as when a terminal hangs.
    deaf: Arc<AtomicBool>,
    /// Bytes per second the terminal takes, as over a slow connection. 0 = as fast as they come.
    rate: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    /// Process id of the program, until it has been waited for.
    pid: Option<i32>,
    /// The program is this one, and `pid` is the process that minds it.
    job: Option<i32>,
    /// The terminal modes before the program started.
    initial: Modes,
}

struct Setup {
    scenario: &'static str,
    /// Answer the question about the keyboard protocol like a terminal that has it.
    answers: bool,
    /// Signal the program starts with ignored, as under `nohup`.
    ignore: Option<i32>,
    /// Standard output is this instead of the terminal.
    stdout: Option<Stdio>,
    orders: Option<OwnedFd>,
    /// Columns and rows of the terminal.
    size: (u16, u16),
}

impl Setup {
    fn new(scenario: &'static str) -> Self {
        Self {
            scenario,
            answers: true,
            ignore: None,
            stdout: None,
            orders: None,
            size: (80, 24),
        }
    }

    fn start(self) -> Pty {
        // The standard library opens files with close-on-exec, so tests running at the same time do not
        // inherit each other's terminals.
        let master = File::options()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open("/dev/ptmx")
            .unwrap();
        let fd = master.as_raw_fd();
        let mut name = [0 as libc::c_char; 64];
        // SAFETY: a valid master descriptor, and a buffer of the size given.
        unsafe {
            assert_eq!(libc::grantpt(fd), 0);
            assert_eq!(libc::unlockpt(fd), 0);
            assert_eq!(libc::ptsname_r(fd, name.as_mut_ptr(), name.len()), 0);
        }
        // SAFETY: `ptsname_r` wrote a terminated string.
        let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
        let slave = File::options()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(name.to_str().unwrap())
            .unwrap();
        let size = libc::winsize {
            ws_row: self.size.1,
            ws_col: self.size.0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: a valid descriptor and a valid size.
        assert_eq!(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) }, 0);
        let initial = comparable(modes_of(slave.as_raw_fd()));
        assert!(!is_raw(initial));

        let stdio = || Stdio::from(slave.try_clone().unwrap());
        let mut command = child_command(self.scenario);
        command
            .stdin(stdio())
            .stdout(self.stdout.unwrap_or_else(stdio))
            .stderr(stdio());
        let orders = self.orders.as_ref().map(AsRawFd::as_raw_fd);
        if let Some(fd) = orders {
            command.env(ORDERS, fd.to_string());
        }
        let ignore = self.ignore;
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                // A session of its own, with the pseudo terminal as its terminal.
                if libc::setsid() == -1 || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                // No core files from SIGQUIT and SIGABRT.
                let none = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                for signal in [libc::SIGINT, libc::SIGQUIT, libc::SIGHUP, libc::SIGTSTP] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                if let Some(signal) = ignore {
                    libc::signal(signal, libc::SIG_IGN);
                }
                if let Some(fd) = orders {
                    libc::fcntl(fd, libc::F_SETFD, 0);
                }
                Ok(())
            });
        }
        let pid = i32::try_from(command.spawn().unwrap().id()).unwrap();

        let master = Arc::new(master);
        let output = Arc::new(Mutex::new(Vec::new()));
        let deaf = Arc::new(AtomicBool::new(false));
        let rate = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let reader = {
            let (master, output) = (Arc::clone(&master), Arc::clone(&output));
            let (deaf, stop) = (Arc::clone(&deaf), Arc::clone(&stop));
            let rate = Arc::clone(&rate);
            let answers = self.answers;
            thread::spawn(move || read_terminal(&master, &output, &deaf, &rate, &stop, answers))
        };
        Pty {
            master: Some(master),
            slave,
            output,
            deaf,
            rate,
            stop,
            reader: Some(reader),
            pid: Some(pid),
            job: None,
            initial,
        }
    }
}

fn read_terminal(
    master: &File,
    output: &Mutex<Vec<u8>>,
    deaf: &AtomicBool,
    rate: &AtomicUsize,
    stop: &AtomicBool,
    answers: bool,
) {
    let mut buffer = [0u8; 65536];
    // When a slow terminal is done with what it has read: by the clock, so that the rate is the one asked
    // for however long the test takes over each piece.
    let mut due = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let mut ready = libc::pollfd {
            fd: master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid `pollfd`.
        if deaf.load(Ordering::SeqCst) || unsafe { libc::poll(&mut ready, 1, 10) } < 1 {
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        let mut reading = master;
        let rate = rate.load(Ordering::SeqCst);
        // Small pieces when slow, so that there is never a long silence between two of them.
        let room = if rate == 0 {
            buffer.len()
        } else {
            (rate / 50).clamp(16, 1024)
        };
        let Ok(read @ 1..) = reading.read(&mut buffer[..room]) else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        if rate != 0 {
            // Time spent with nothing to read is not made up for.
            let idle = Instant::now().checked_sub(Duration::from_millis(100));
            due = due.max(idle.unwrap_or(due)) + Duration::from_secs_f64(read as f64 / rate as f64);
            thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        let mut output = output.lock().unwrap();
        // Only what is new, and what could be the start of a question: looking at the whole output every
        // time would be slow with a noisy program.
        let new = output.len().saturating_sub(KEYBOARD_QUERY.len() - 1);
        output.extend_from_slice(&buffer[..read]);
        if answers && count(&output[new..], KEYBOARD_QUERY) > 0 {
            let mut writing = master;
            writing.write_all(b"\x1b[?0u\x1b[?62c").unwrap();
        }
    }
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

fn last(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

impl Pty {
    fn output(&self) -> Vec<u8> {
        self.output.lock().unwrap().clone()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output()).into_owned()
    }

    fn modes(&self) -> Modes {
        comparable(modes_of(self.slave.as_raw_fd()))
    }

    /// Flags of the open file that the program writes to. The shell goes on using it afterwards.
    fn flags(&self) -> i32 {
        // SAFETY: a valid descriptor.
        unsafe { libc::fcntl(self.slave.as_raw_fd(), libc::F_GETFL) }
    }

    /// Waits until `needle` has been written `times` times.
    fn wait_for_times(&self, needle: &str, times: usize) {
        let start = Instant::now();
        while count(&self.output(), needle.as_bytes()) < times {
            assert!(
                start.elapsed() < PATIENCE,
                "{needle:?} did not appear {times} times in {:?}",
                self.text()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Lets the terminal take everything at full speed again, and waits until nothing more arrives.
    fn read_the_rest(&self) {
        self.rate.store(0, Ordering::SeqCst);
        let start = Instant::now();
        let mut length = 0;
        while length != self.output().len() {
            assert!(start.elapsed() < PATIENCE, "the output never stops");
            length = self.output().len();
            thread::sleep(Duration::from_millis(200));
        }
    }

    fn wait_for(&self, needle: &str) {
        self.wait_for_times(needle, 1);
    }

    /// Waits for the program to be drawing, and checks that the terminal is really in engine mode, so
    /// that a later "it was restored" means something.
    fn wait_until_playing(&self) {
        self.wait_for("READY");
        assert!(is_raw(self.modes()), "not in raw mode");
        assert!(last(&self.output(), ENGINE_SCREEN).is_some());
    }

    fn signal(&self, signal: i32) {
        let pid = self.pid.unwrap();
        // SAFETY: our own child, not yet waited for.
        assert_eq!(unsafe { libc::kill(self.job.unwrap_or(pid), signal) }, 0);
        if self.job.is_some() && signal == libc::SIGCONT {
            // SAFETY: the same.
            assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        }
    }

    /// Waits until the program has taken all that was typed.
    fn wait_until_read(&self) {
        let start = Instant::now();
        loop {
            let mut waiting: libc::c_int = 0;
            // SAFETY: a valid descriptor and place for the answer.
            let asked =
                unsafe { libc::ioctl(self.slave.as_raw_fd(), libc::FIONREAD, &mut waiting) };
            assert_eq!(asked, 0, "{}", std::io::Error::last_os_error());
            if waiting == 0 {
                return;
            }
            assert!(start.elapsed() < PATIENCE, "the input is not read");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn type_bytes(&self, bytes: &[u8]) {
        let mut master: &File = self.master.as_ref().unwrap();
        master.write_all(bytes).unwrap();
    }

    /// Waits for the program to end or to stop, and returns its status.
    fn wait(&mut self) -> i32 {
        let pid = self.pid.unwrap();
        let start = Instant::now();
        loop {
            let mut status = 0;
            // SAFETY: our own child, and a valid place for the status.
            let found = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG | libc::WUNTRACED) };
            assert!(found >= 0, "waitpid");
            if found == pid {
                if !libc::WIFSTOPPED(status) {
                    self.pid = None;
                    // Let the reader take what is left in the terminal.
                    thread::sleep(Duration::from_millis(150));
                }
                return status;
            }
            assert!(
                start.elapsed() < PATIENCE,
                "the program did not end; it wrote {:?}",
                self.text()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_killed_by(&mut self, signal: i32) {
        let status = self.wait();
        assert!(
            libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == signal,
            "expected to end by signal {signal}, got status {status:#x}; output {:?}",
            self.text()
        );
    }

    fn wait_exit_code(&mut self, code: i32) {
        let status = self.wait();
        assert!(
            libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == code,
            "expected exit code {code}, got status {status:#x}; output {:?}",
            self.text()
        );
    }

    /// Everything the engine switched on is off again, the main screen is shown and nothing was drawn on
    /// it afterwards.
    fn assert_screen_restored(&self) {
        let out = self.output();
        let pairs: [(&str, &str); 8] = [
            ("\x1b[?1049h", "\x1b[?1049l"),
            ("\x1b[?25l", "\x1b[?25h"),
            ("\x1b[?1000h", "\x1b[?1000l"),
            ("\x1b[?1002h", "\x1b[?1002l"),
            ("\x1b[?1003h", "\x1b[?1003l"),
            ("\x1b[?1006h", "\x1b[?1006l"),
            ("\x1b[?1004h", "\x1b[?1004l"),
            ("\x1b[?2004h", "\x1b[?2004l"),
        ];
        for (on, off) in pairs {
            let switched_on = last(&out, on.as_bytes());
            assert!(
                switched_on.is_none() || last(&out, off.as_bytes()) > switched_on,
                "{on:?} was not undone by {off:?}: {:?}",
                self.text()
            );
        }
        assert_eq!(
            count(&out, b"\x1b[>3u"),
            count(&out, b"\x1b[<1u"),
            "keyboard flags not popped: {:?}",
            self.text()
        );
        let left = last(&out, MAIN_SCREEN).expect("never went back to the main screen");
        assert!(
            last(&out, b"\x1b[?2026h").is_none_or(|drawn| drawn < left),
            "drew on the main screen"
        );
    }

    /// Not a byte after the one that goes back to the main screen: it would be painted over the shell.
    fn assert_nothing_after_leaving(&self) {
        let out = self.output();
        let left = last(&out, MAIN_SCREEN).expect("never went back to the main screen");
        let after = &out[left + MAIN_SCREEN.len()..];
        assert!(
            after.is_empty(),
            "{} bytes written after leaving: {:?}",
            after.len(),
            String::from_utf8_lossy(&after[..after.len().min(200)])
        );
    }

    /// While `deaf`: fills the terminal to the last byte, so that not even the few that leave the screen
    /// get in before it is read again.
    fn fill(&self) {
        let mut filler = File::options()
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(format!("/proc/self/fd/{}", self.slave.as_raw_fd()))
            .unwrap();
        let mut quiet = 0;
        while quiet < 20 {
            quiet += 1;
            while filler.write(b".").is_ok() {
                quiet = 0;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// While `deaf`, with the program writing nothing: fills the terminal and then makes room for
    /// exactly `room` bytes.
    fn leave_room_for(&self, room: usize) {
        let mut filler = File::options()
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(format!("/proc/self/fd/{}", self.slave.as_raw_fd()))
            .unwrap();
        let writable = || {
            let mut slave = libc::pollfd {
                fd: self.slave.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: one valid `pollfd`.
            let answered = unsafe { libc::poll(&mut slave, 1, 0) } == 1;
            answered && slave.revents & libc::POLLOUT != 0
        };
        for step in [4096, 256, 16, 1] {
            while filler.write(&vec![b'.'; step]).is_ok() {
                thread::sleep(Duration::from_millis(1));
            }
        }
        // Reads until some room appears: how much is the same every time, after the first few.
        let mut master: &File = self.master.as_ref().unwrap();
        let mut make_room = || {
            let start = Instant::now();
            while !writable() {
                assert!(start.elapsed() < PATIENCE, "the terminal never has room");
                let mut buffer = [0u8; 64];
                assert!(master.read(&mut buffer).unwrap() > 0);
                thread::sleep(Duration::from_millis(1));
            }
        };
        let mut before = 0;
        loop {
            make_room();
            let mut taken = 0;
            while writable() && filler.write(b".").is_ok() {
                taken += 1;
            }
            if taken == before {
                break;
            }
            before = taken;
        }
        make_room();
        // One byte at a time, as when it was counted: the terminal keeps them in blocks.
        for _ in room..before {
            filler.write_all(b".").unwrap();
        }
        assert!(writable(), "no room left");
    }

    fn assert_restored(&self) {
        self.assert_screen_restored();
        assert_eq!(self.modes(), self.initial, "terminal modes not restored");
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            // SAFETY: our own child and the one it minds, not yet waited for.
            unsafe {
                if let Some(job) = self.job {
                    libc::kill(job, libc::SIGKILL);
                }
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, std::ptr::null_mut(), 0);
            }
        }
        self.stop.store(true, Ordering::SeqCst);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn start(scenario: &'static str) -> Pty {
    Setup::new(scenario).start()
}

/// Starts the program under [`mind_a_job`]; `scenario` begins with "job-".
fn start_job(scenario: &'static str) -> Pty {
    let mut pty = start(scenario);
    pty.wait_for("JOB ");
    pty.wait_for(";");
    let text = pty.text();
    let number = text
        .split("JOB ")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    pty.job = Some(number.parse().unwrap());
    pty
}

// ---------------------------------------------------------------------------------------------------
// Tests.

#[test]
fn quitting_restores_and_everything_was_switched_on_before() {
    let mut pty = start("wait");
    pty.wait_until_playing();
    pty.type_bytes(b"q");
    pty.wait_exit_code(0);
    pty.assert_restored();
    // The other tests would check nothing if these had not been switched on.
    let text = pty.text();
    for on in [
        "\x1b[?1000h",
        "\x1b[?1004h",
        "\x1b[?2004h",
        "\x1b[>3u",
        "\x1b[?25l",
    ] {
        assert!(text.contains(on), "{on:?} missing in {text:?}");
    }
}

/// What is pasted arrives in one piece, with its lines: the `q` in it does not quit the program.
#[test]
fn a_paste_is_not_typing() {
    let mut pty = start("wait");
    pty.wait_until_playing();
    // The line breaks of a paste come from a terminal as carriage returns.
    pty.type_bytes(b"\x1b[200~a\tq\rb\x1b[201~");
    pty.wait_for("PASTED \"a\\tq\\nb\";");
    pty.type_bytes(b"q");
    pty.wait_exit_code(0);
    pty.assert_restored();
}

/// A paste whose end has not arrived holds nothing up: the program goes on drawing, and gets it whole when
/// the end comes. The second backend of the program, to see that it can be done again.
#[test]
fn a_paste_on_its_way_stops_nothing() {
    let mut pty = start("twice");
    pty.wait_until_playing();
    pty.wait_for("TICK;");
    let shared = pty.flags();
    assert_eq!(
        shared & libc::O_NONBLOCK,
        0,
        "the shell's input was changed"
    );
    // With a Ctrl+C in it, which is part of what is pasted.
    pty.type_bytes(b"\x1b[200~abc\x03");
    pty.wait_until_read();
    let ticks = count(&pty.output(), b"TICK;");
    pty.wait_for_times("TICK;", ticks + 3);
    assert!(!pty.text().contains("PASTED"), "{:?}", pty.text());
    pty.type_bytes(b"def\x1b[201~");
    pty.wait_for("PASTED \"abc\\u{3}def\";");
    pty.type_bytes(b"q");
    pty.wait_exit_code(0);
    pty.assert_restored();
    assert_eq!(pty.flags(), shared);
    let text = pty.text();
    assert!(!text.contains("INPUT-LEFT-NOT-BLOCKING"), "{text:?}");
    assert!(text.contains("CHILD-INPUT-BLOCKS;"), "{text:?}");
    assert!(!text.contains("CHILD-INPUT-DOES-NOT-BLOCK;"), "{text:?}");
}

/// Without the end of a paste the keys are lost, but the program can still be ended.
#[test]
fn a_signal_ends_a_program_in_the_middle_of_a_paste() {
    let mut pty = start("wait");
    pty.wait_until_playing();
    pty.type_bytes(b"\x1b[200~abc");
    pty.wait_until_read();
    pty.signal(libc::SIGINT);
    pty.wait_killed_by(libc::SIGINT);
    pty.assert_restored();
}

fn a_signal_restores_and_ends_the_program(signal: i32) {
    let mut pty = start("wait");
    pty.wait_until_playing();
    pty.signal(signal);
    pty.wait_killed_by(signal);
    pty.assert_restored();
}

#[test]
fn sigterm() {
    a_signal_restores_and_ends_the_program(libc::SIGTERM);
}

#[test]
fn sighup() {
    a_signal_restores_and_ends_the_program(libc::SIGHUP);
}

#[test]
fn sigquit() {
    a_signal_restores_and_ends_the_program(libc::SIGQUIT);
}

#[test]
fn sigint_sent_by_another_program() {
    a_signal_restores_and_ends_the_program(libc::SIGINT);
}

#[test]
fn sigabrt_sent_by_another_program() {
    a_signal_restores_and_ends_the_program(libc::SIGABRT);
}

/// Timers, limits and the signals left for programs to use end a program by default too.
#[test]
fn the_other_signals_that_end_a_program() {
    for signal in [
        libc::SIGUSR1,
        libc::SIGUSR2,
        libc::SIGALRM,
        libc::SIGVTALRM,
        libc::SIGPROF,
        libc::SIGXCPU,
        libc::SIGXFSZ,
        libc::SIGIO,
        libc::SIGPWR,
        libc::SIGSTKFLT,
    ] {
        a_signal_restores_and_ends_the_program(signal);
    }
}

#[test]
fn signal_while_frames_are_being_written() {
    for _ in 0..5 {
        let mut pty = start("busy");
        pty.wait_until_playing();
        thread::sleep(Duration::from_millis(100));
        pty.signal(libc::SIGTERM);
        pty.wait_killed_by(libc::SIGTERM);
        pty.assert_restored();
    }
}

#[test]
fn two_signals_at_once() {
    let mut pty = start("wait");
    pty.wait_until_playing();
    pty.signal(libc::SIGHUP);
    pty.signal(libc::SIGTERM);
    let status = pty.wait();
    assert!(libc::WIFSIGNALED(status), "{status:#x}");
    assert!([libc::SIGHUP, libc::SIGTERM].contains(&libc::WTERMSIG(status)));
    pty.assert_restored();
}

#[test]
fn a_terminal_that_takes_no_output_cannot_keep_the_program_alive() {
    let mut pty = start("busy");
    pty.wait_until_playing();
    pty.deaf.store(true, Ordering::SeqCst);
    // Long enough to fill the terminal's buffer and leave the writer blocked.
    thread::sleep(Duration::from_millis(500));
    pty.fill();
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    assert_eq!(pty.modes(), pty.initial, "terminal modes not restored");
}

/// `abort()` ends the program from inside a signal handler, while the writer thread is still sending a
/// frame: nothing of it may arrive after the screen has been left.
#[test]
fn abort_while_frames_are_being_written() {
    for size in [(80, 24), (200, 60)] {
        for _ in 0..5 {
            let mut pty = Setup {
                size,
                ..Setup::new("abort-busy")
            }
            .start();
            pty.wait_killed_by(libc::SIGABRT);
            pty.read_the_rest();
            pty.assert_restored();
            pty.assert_nothing_after_leaving();

            let mut pty = Setup {
                size,
                ..Setup::new("busy")
            }
            .start();
            pty.wait_until_playing();
            thread::sleep(Duration::from_millis(100));
            pty.signal(libc::SIGABRT);
            pty.wait_killed_by(libc::SIGABRT);
            pty.read_the_rest();
            pty.assert_restored();
            pty.assert_nothing_after_leaving();
        }
    }
}

/// Room for a few bytes is enough for `poll` to say that the terminal can be written to, and not enough
/// for a write to return: in a signal handler that would be for ever.
#[test]
fn abort_cannot_hang_on_a_terminal_with_a_little_room() {
    let mut pty = start("reading");
    let flags = pty.flags();
    pty.wait_until_playing();
    pty.deaf.store(true, Ordering::SeqCst);
    // Long enough for the reader to stop, and for the program to have written all it will.
    thread::sleep(Duration::from_millis(200));
    pty.leave_room_for(5);
    pty.signal(libc::SIGABRT);
    pty.wait_killed_by(libc::SIGABRT);
    assert_eq!(pty.modes(), pty.initial, "terminal modes not restored");
    assert_eq!(pty.flags(), flags, "output left unable to block");
}

#[test]
fn abort_on_a_terminal_that_pauses_and_goes_on() {
    let mut pty = start("busy");
    pty.wait_until_playing();
    pty.deaf.store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(500));
    pty.fill();
    pty.signal(libc::SIGABRT);
    thread::sleep(Duration::from_millis(300));
    pty.deaf.store(false, Ordering::SeqCst);
    pty.wait_killed_by(libc::SIGABRT);
    pty.read_the_rest();
    pty.assert_restored();
    pty.assert_nothing_after_leaving();
}

/// The terminal takes output all the time, only slowly: the screen has to be left like on a fast one.
/// A frame of noise is some 35 KB, so at these rates it is on its way for one to four seconds.
#[test]
fn a_slow_terminal_is_left_properly() {
    for (rate, signal) in [
        (55_000, libc::SIGTERM),
        (40_000, libc::SIGINT),
        (10_000, libc::SIGTERM),
    ] {
        let mut pty = start("busy");
        pty.wait_until_playing();
        pty.rate.store(rate, Ordering::SeqCst);
        // Long enough for the writer to be busy with a frame and have the next one waiting.
        thread::sleep(Duration::from_millis(1500));
        pty.signal(signal);
        pty.wait_killed_by(signal);
        pty.read_the_rest();
        pty.assert_restored();
    }
}

/// A Linux terminal wakes a blocked write only after all it holds has gone, some 20 KB: seconds at
/// these rates. The screen has to be left all the same, and only once: popping the keyboard flags again
/// on the main screen would take away the shell's.
fn a_very_slow_terminal_is_left_properly(rate: usize, signal: i32) {
    let mut pty = start("busy");
    pty.wait_until_playing();
    pty.rate.store(rate, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(1500));
    pty.signal(signal);
    pty.wait_killed_by(signal);
    pty.read_the_rest();
    pty.assert_restored();
    pty.assert_nothing_after_leaving();
    assert_eq!(count(&pty.output(), MAIN_SCREEN), 1, "left twice");
}

#[test]
fn sigterm_on_a_1_kb_terminal() {
    a_very_slow_terminal_is_left_properly(1_000, libc::SIGTERM);
}

#[test]
fn sigint_on_a_2_kb_terminal() {
    a_very_slow_terminal_is_left_properly(2_000, libc::SIGINT);
}

#[test]
fn sigterm_on_a_3_kb_terminal() {
    a_very_slow_terminal_is_left_properly(3_000, libc::SIGTERM);
}

#[test]
fn sigabrt_on_a_1_kb_terminal() {
    a_very_slow_terminal_is_left_properly(1_000, libc::SIGABRT);
}

/// The second signal arrives while the screen is being left for the first one, and ends the program from
/// inside its handler: it has to let the leaving finish.
#[test]
fn sigabrt_right_after_sigterm_on_a_slow_terminal() {
    for delay in [50, 500] {
        let mut pty = start("busy");
        pty.wait_until_playing();
        pty.rate.store(1_000, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(1500));
        pty.signal(libc::SIGTERM);
        thread::sleep(Duration::from_millis(delay));
        pty.signal(libc::SIGABRT);
        let status = pty.wait();
        assert!(libc::WIFSIGNALED(status), "{status:#x}");
        pty.read_the_rest();
        pty.assert_restored();
        pty.assert_nothing_after_leaving();
    }
}

/// Not a byte of room when the signal arrives: the few that leave the screen have to wait for the
/// terminal to have taken a whole block.
#[test]
fn a_full_slow_terminal_is_left_properly() {
    for signal in [libc::SIGTERM, libc::SIGABRT] {
        let mut pty = start("busy");
        pty.wait_until_playing();
        pty.deaf.store(true, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(500));
        pty.fill();
        pty.rate.store(1_500, Ordering::SeqCst);
        pty.deaf.store(false, Ordering::SeqCst);
        pty.signal(signal);
        pty.wait_killed_by(signal);
        pty.read_the_rest();
        pty.assert_restored();
        assert_eq!(count(&pty.output(), MAIN_SCREEN), 1, "left twice");
    }
}

#[test]
fn a_very_slow_terminal_does_not_prevent_suspending() {
    let mut pty = start_job("job-busy");
    pty.wait_until_playing();
    pty.rate.store(1_000, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(1500));
    pty.signal(libc::SIGTSTP);
    // Looked at here and not through the job's minder, which cannot say anything on a full terminal.
    let stat = format!("/proc/{}/stat", pty.job.unwrap());
    let start = Instant::now();
    while !std::fs::read_to_string(&stat).unwrap().contains(") T ") {
        assert!(start.elapsed() < PATIENCE, "never stopped");
        thread::sleep(Duration::from_millis(10));
    }
    pty.read_the_rest();
    let status = pty.wait();
    assert!(libc::WIFSTOPPED(status), "{status:#x}");
    pty.assert_restored();
    assert_eq!(count(&pty.output(), MAIN_SCREEN), 1, "left twice");
    pty.signal(libc::SIGCONT);
    let frames = count(&pty.output(), b"\x1b[?2026h");
    pty.wait_for_times("\x1b[?2026h", frames + 3);
    assert!(is_raw(pty.modes()));
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
}

#[test]
fn a_slow_terminal_does_not_prevent_suspending() {
    let mut pty = start_job("job-busy");
    pty.wait_until_playing();
    pty.rate.store(10_000, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(1500));
    pty.signal(libc::SIGTSTP);
    let status = pty.wait();
    assert!(libc::WIFSTOPPED(status), "{status:#x}");
    pty.read_the_rest();
    pty.assert_restored();
    pty.signal(libc::SIGCONT);
    let frames = count(&pty.output(), b"\x1b[?2026h");
    pty.wait_for_times("\x1b[?2026h", frames + 3);
    assert!(is_raw(pty.modes()));
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
}

/// SIGCONT comes while the screen is still being left for a SIGTSTP, as when both come from a script: the
/// program has to go on, as it would with the default actions.
#[test]
fn continued_before_it_could_stop() {
    let mut pty = start_job("job-busy");
    pty.wait_until_playing();
    // The screen cannot be left for now, so the program cannot stop yet.
    pty.deaf.store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(500));
    pty.fill();
    pty.signal(libc::SIGTSTP);
    thread::sleep(Duration::from_millis(200));
    pty.signal(libc::SIGCONT);
    pty.deaf.store(false, Ordering::SeqCst);
    pty.wait_for("\x1b[?1049l");
    thread::sleep(Duration::from_millis(300));
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pty.job.unwrap())).unwrap();
    assert!(!stat.contains(") T "), "left stopped: {stat}");
    let frames = count(&pty.output(), b"\x1b[?2026h");
    pty.wait_for_times("\x1b[?2026h", frames + 3);
    assert!(is_raw(pty.modes()));
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.read_the_rest();
    pty.assert_restored();
}

/// A pause longer than the time a restore is normally given, as on a network that stalls.
#[test]
fn a_terminal_that_pauses_and_goes_on_is_left_properly() {
    let mut pty = start("busy");
    pty.wait_until_playing();
    pty.deaf.store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(500));
    pty.fill();
    pty.signal(libc::SIGTERM);
    thread::sleep(Duration::from_millis(1400));
    pty.deaf.store(false, Ordering::SeqCst);
    pty.wait_killed_by(libc::SIGTERM);
    pty.read_the_rest();
    pty.assert_restored();
}

#[test]
fn signal_while_the_terminal_is_still_being_set_up() {
    // Nobody answers the keyboard question, so the setup waits for it for two seconds.
    let mut pty = Setup {
        answers: false,
        ..Setup::new("wait")
    }
    .start();
    pty.wait_for("\x1b[?u");
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
}

/// The signal arrives when the handlers are there and the terminal is still untouched: it must stay so.
#[test]
fn signal_just_before_the_terminal_is_set_up() {
    let mut pty = start("signal-before-setup");
    let status = format!("/proc/{}/status", pty.pid.unwrap());
    let caught = || -> u64 {
        let status = std::fs::read_to_string(&status).unwrap();
        let line = status.lines().find_map(|l| l.strip_prefix("SigCgt:"));
        u64::from_str_radix(line.unwrap().trim(), 16).unwrap()
    };
    let start = Instant::now();
    while caught() & (1 << (libc::SIGTERM - 1)) == 0 {
        assert!(start.elapsed() < PATIENCE, "no handler for SIGTERM");
        thread::sleep(Duration::from_millis(5));
    }
    // And now it is waiting for the output.
    thread::sleep(Duration::from_millis(100));
    assert!(last(&pty.output(), ENGINE_SCREEN).is_none());
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    assert!(
        last(&pty.output(), ENGINE_SCREEN).is_none(),
        "{:?}",
        pty.text()
    );
    assert_eq!(pty.modes(), pty.initial, "terminal modes not restored");
}

#[test]
fn a_terminal_without_the_keyboard_protocol() {
    let mut pty = Setup {
        answers: false,
        ..Setup::new("wait")
    }
    .start();
    pty.wait_until_playing();
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
    assert!(!pty.text().contains("\x1b[>3u"));
}

#[test]
fn an_ignored_signal_stays_ignored() {
    let mut pty = Setup {
        ignore: Some(libc::SIGHUP),
        ..Setup::new("wait")
    }
    .start();
    pty.wait_until_playing();
    pty.signal(libc::SIGHUP);
    thread::sleep(Duration::from_millis(400));
    assert!(is_raw(pty.modes()));
    assert!(last(&pty.output(), MAIN_SCREEN).is_none());
    pty.type_bytes(b"q");
    pty.wait_exit_code(0);
    pty.assert_restored();
}

#[test]
fn closing_the_terminal_ends_the_program() {
    let mut pty = start("wait");
    pty.wait_until_playing();
    // Close the other side, as a closed window does: the kernel sends SIGHUP.
    pty.stop.store(true, Ordering::SeqCst);
    pty.reader.take().unwrap().join().unwrap();
    pty.master = None;
    pty.wait_killed_by(libc::SIGHUP);
}

fn closing_the_terminal_with_sighup_ignored(scenario: &'static str) -> i32 {
    let mut pty = Setup {
        ignore: Some(libc::SIGHUP),
        ..Setup::new(scenario)
    }
    .start();
    pty.wait_until_playing();
    pty.stop.store(true, Ordering::SeqCst);
    pty.reader.take().unwrap().join().unwrap();
    pty.master = None;
    pty.wait()
}

/// It ends, one way or another, instead of reading the closed terminal for ever.
#[test]
fn closing_the_terminal_ends_the_program_even_without_sighup() {
    let status = closing_the_terminal_with_sighup_ignored("wait");
    assert!(
        libc::WIFEXITED(status) || libc::WTERMSIG(status) == libc::SIGHUP,
        "{status:#x}"
    );
}

#[test]
fn closing_the_terminal_ends_a_program_that_was_waiting_for_input() {
    let status = closing_the_terminal_with_sighup_ignored("reading");
    assert!(
        libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGHUP,
        "{status:#x}"
    );
}

/// A forked copy of the program is another program: signals sent to it are not for us, and its exit
/// must not touch our terminal.
#[test]
fn a_forked_copy_leaves_the_terminal_alone() {
    let mut pty = start("fork");
    pty.wait_for("COPY-ENDED-BY-SIGTERM");
    pty.wait_for("COPY-EXITED");
    assert!(is_raw(pty.modes()));
    assert!(last(&pty.output(), MAIN_SCREEN).is_none());
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
}

#[test]
fn a_panic_in_a_forked_copy_leaves_the_terminal_alone() {
    let mut pty = start("fork-panic");
    pty.wait_for_times("COPY-", 2);
    assert!(!pty.text().contains("COPY-HUNG"), "{:?}", pty.text());
    pty.wait_for("READY");
    assert!(is_raw(pty.modes()));
    assert!(
        last(&pty.output(), MAIN_SCREEN).is_none(),
        "{:?}",
        pty.text()
    );
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
}

#[test]
fn sigtstp_gives_the_terminal_back_and_sigcont_takes_it_again() {
    let mut pty = start_job("job-wait");
    pty.wait_until_playing();
    for round in 1..=2 {
        pty.signal(libc::SIGTSTP);
        let status = pty.wait();
        assert!(libc::WIFSTOPPED(status), "{status:#x}");
        // By the signal that was sent, as the shell reports it.
        pty.wait_for_times(&format!("STOPPED-BY {}\r", libc::SIGTSTP), round);
        thread::sleep(Duration::from_millis(100));
        pty.assert_restored();
        pty.signal(libc::SIGCONT);
        // The whole screen is drawn again, although nothing in it changed.
        pty.wait_for_times("READY", round + 1);
        assert!(is_raw(pty.modes()));
        let out = pty.output();
        for on in ["\x1b[?1049h", "\x1b[?1000h", "\x1b[?1004h", "\x1b[>3u"] {
            assert!(
                last(&out, on.as_bytes()) > last(&out, MAIN_SCREEN),
                "{on:?} not switched on again: {:?}",
                pty.text()
            );
        }
    }
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
}

/// As under `xterm -e` or a desktop launcher: nothing could continue the program, and the kernel throws
/// the signal away. The program has to go on, with its screen.
#[test]
fn sigtstp_with_no_shell_does_not_freeze_the_program() {
    let mut pty = start("wait");
    pty.wait_until_playing();
    pty.signal(libc::SIGTSTP);
    pty.wait_for_times("READY", 2);
    assert!(is_raw(pty.modes()));
    pty.type_bytes(b"q");
    pty.wait_exit_code(0);
    pty.assert_restored();
}

#[test]
fn modes_changed_while_stopped_are_the_ones_restored_later() {
    let mut pty = start_job("job-wait");
    pty.wait_until_playing();
    pty.signal(libc::SIGTSTP);
    assert!(libc::WIFSTOPPED(pty.wait()));
    let mut changed = modes_of(pty.slave.as_raw_fd());
    changed.c_lflag &= !libc::ECHOK;
    // SAFETY: a valid descriptor and modes read from it.
    unsafe { libc::tcsetattr(pty.slave.as_raw_fd(), libc::TCSANOW, &changed) };
    pty.signal(libc::SIGCONT);
    pty.wait_for_times("READY", 2);
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_screen_restored();
    assert_eq!(pty.modes(), comparable(changed));
}

#[test]
fn sigstop_then_sigcont_sets_the_terminal_up_again() {
    let mut pty = start("wait");
    pty.wait_until_playing();
    let raw = pty.modes();
    pty.signal(libc::SIGSTOP);
    assert!(libc::WIFSTOPPED(pty.wait()));
    // What a shell does when a job stops: it puts its own modes back.
    let mut cooked = modes_of(pty.slave.as_raw_fd());
    cooked.c_lflag |= libc::ICANON | libc::ECHO | libc::ISIG;
    cooked.c_iflag |= libc::ICRNL;
    cooked.c_oflag |= libc::OPOST;
    // SAFETY: a valid descriptor and modes read from it.
    unsafe { libc::tcsetattr(pty.slave.as_raw_fd(), libc::TCSANOW, &cooked) };
    pty.signal(libc::SIGCONT);
    pty.wait_for_times("READY", 2);
    assert_eq!(pty.modes(), raw);
    pty.type_bytes(b"q");
    pty.wait_exit_code(0);
    // What was there before the program started, not the shell's modes from the time it was stopped.
    pty.assert_restored();
}

/// Starts the pretend shell and returns the pipe that gives it orders.
fn start_shell(scenario: &'static str) -> (Pty, File) {
    let mut ends = [0; 2];
    // SAFETY: room for the two descriptors.
    assert_eq!(
        unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) },
        0
    );
    // SAFETY: new descriptors, owned from here on.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), File::from_raw_fd(ends[1])) };
    let pty = Setup {
        orders: Some(read),
        ..Setup::new(scenario)
    }
    .start();
    (pty, write)
}

#[test]
fn continued_in_the_background_it_leaves_the_terminal_to_the_shell() {
    let (mut pty, mut orders) = start_shell("shell");
    pty.wait_until_playing();
    orders.write_all(b"b").unwrap();
    pty.wait_for("IN-BACKGROUND");
    pty.wait_for("\x1b[?1049l");
    thread::sleep(Duration::from_millis(300));
    // It keeps running, without taking the terminal or being stopped for trying.
    assert_eq!(pty.modes(), pty.initial);
    assert_eq!(count(&pty.output(), ENGINE_SCREEN), 1);
    orders.write_all(b"?").unwrap();
    pty.wait_for("STILL-RUNNING");

    orders.write_all(b"f").unwrap();
    pty.wait_for_times("\x1b[?1049h", 2);
    pty.wait_for_times("READY", 2);
    assert!(is_raw(pty.modes()));

    orders.write_all(b"t").unwrap();
    pty.wait_for("ENDED-BY-SIGNAL 15");
    pty.wait_exit_code(0);
    pty.assert_restored();
}

#[test]
fn ending_in_the_background_does_not_stop_on_the_way() {
    let (mut pty, mut orders) = start_shell("shell");
    pty.wait_until_playing();
    orders.write_all(b"b").unwrap();
    pty.wait_for("IN-BACKGROUND");
    pty.wait_for("\x1b[?1049l");
    orders.write_all(b"t").unwrap();
    pty.wait_for("ENDED-BY-SIGNAL 15");
    pty.wait_exit_code(0);
    pty.assert_restored();
}

/// `program &`: it stops as any program that needs the terminal does, without having touched it.
#[test]
fn started_in_the_background_it_can_still_be_killed() {
    let (mut pty, mut orders) = start_shell("shell-background");
    orders.write_all(b"w").unwrap();
    pty.wait_for(&format!("STOPPED-BY {}", libc::SIGTTOU));
    assert!(last(&pty.output(), ENGINE_SCREEN).is_none());
    orders.write_all(b"k").unwrap();
    pty.wait_for("ENDED-BY-SIGNAL 15");
    pty.wait_exit_code(0);
}

/// The modes to restore are the ones of the moment it gets the terminal, not those the shell had while
/// it was waiting.
#[test]
fn started_in_the_background_and_then_brought_forward() {
    let (mut pty, mut orders) = start_shell("shell-background");
    orders.write_all(b"w").unwrap();
    pty.wait_for("STOPPED-BY");
    orders.write_all(b"F").unwrap();
    pty.wait_until_playing();
    pty.type_bytes(b"q");
    orders.write_all(b"e").unwrap();
    pty.wait_for("EXITED 0");
    pty.wait_exit_code(0);
    pty.assert_restored();
}

/// The same with the handlers already installed by a first backend.
#[test]
fn a_second_backend_set_up_in_the_background_can_still_be_killed() {
    let (mut pty, mut orders) = start_shell("shell-second");
    pty.wait_for("DROPPED");
    orders.write_all(b"aw").unwrap();
    pty.wait_for(&format!("STOPPED-BY {}", libc::SIGTTOU));
    orders.write_all(b"k").unwrap();
    pty.wait_for("ENDED-BY-SIGNAL 15");
    pty.wait_exit_code(0);
    pty.assert_restored();
}

/// The message has to be readable: written after going back to the main screen.
fn assert_message_on_the_main_screen(pty: &Pty, message: &str) {
    let out = pty.output();
    let left = last(&out, MAIN_SCREEN).expect("never went back to the main screen");
    assert!(
        last(&out, message.as_bytes()).is_some_and(|at| at > left),
        "{message:?} not on the main screen: {:?}",
        pty.text()
    );
}

#[test]
fn panic_on_the_main_thread() {
    let mut pty = start("panic-main");
    pty.wait_exit_code(101);
    pty.assert_restored();
    assert_message_on_the_main_screen(&pty, "boom on the main thread");
}

#[test]
fn panic_on_another_thread_restores_and_stops_the_loop() {
    let mut pty = start("panic-thread");
    pty.wait_exit_code(3);
    pty.assert_restored();
    assert_message_on_the_main_screen(&pty, "boom in a worker");
    assert_message_on_the_main_screen(&pty, "ERROR: ");
}

#[test]
fn process_exit() {
    let mut pty = start("exit");
    pty.wait_exit_code(7);
    pty.assert_restored();
}

#[test]
fn abort() {
    let mut pty = start("abort");
    pty.wait_killed_by(libc::SIGABRT);
    pty.assert_restored();
}

#[test]
fn stack_overflow() {
    let mut pty = start("overflow");
    pty.wait_killed_by(libc::SIGABRT);
    pty.assert_restored();
}

#[test]
fn two_backends_one_after_another() {
    let mut pty = start("twice");
    pty.wait_for_times("READY", 2);
    assert!(is_raw(pty.modes()));
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
}

#[test]
fn a_signal_after_the_backend_is_gone_only_ends_the_program() {
    let mut pty = start("after-drop");
    pty.wait_for("DROPPED");
    assert_eq!(pty.modes(), pty.initial);
    let written = pty.output().len();
    pty.signal(libc::SIGTERM);
    pty.wait_killed_by(libc::SIGTERM);
    pty.assert_restored();
    assert_eq!(pty.output().len(), written, "{:?}", pty.text());
}

/// A pipe for the program's standard output: (our end, its end).
fn pipe() -> (File, OwnedFd) {
    let mut ends = [0; 2];
    // SAFETY: room for the two descriptors.
    assert_eq!(
        unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) },
        0
    );
    // SAFETY: new descriptors, owned from here on.
    unsafe { (File::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) }
}

#[test]
fn standard_output_closed_from_the_start() {
    let (ours, theirs) = pipe();
    drop(ours);
    let mut pty = Setup {
        stdout: Some(Stdio::from(theirs)),
        ..Setup::new("wait")
    }
    .start();
    let status = pty.wait();
    // The test harness in the program cannot print either, so only "it failed by itself" is known.
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) != 0,
        "{status:#x}: {:?}",
        pty.text()
    );
    assert_eq!(pty.modes(), pty.initial);
}

#[test]
fn standard_output_closed_while_drawing() {
    let (mut ours, theirs) = pipe();
    let mut pty = Setup {
        stdout: Some(Stdio::from(theirs)),
        ..Setup::new("busy")
    }
    .start();
    let mut seen = Vec::new();
    let mut buffer = [0u8; 4096];
    while last(&seen, b"READY").is_none() {
        let read = ours.read(&mut buffer).unwrap();
        assert!(read > 0, "{:?}", String::from_utf8_lossy(&seen));
        seen.extend_from_slice(&buffer[..read]);
    }
    assert!(is_raw(pty.modes()));
    drop(ours);
    let status = pty.wait();
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) != 0,
        "{status:#x}: {:?}",
        pty.text()
    );
    assert_eq!(pty.modes(), pty.initial);
}
