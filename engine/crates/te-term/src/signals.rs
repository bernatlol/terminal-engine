//! Unix: giving the terminal back on the ways out that no destructor and no panic hook sees.
//!
//! - SIGINT, SIGTERM, SIGHUP, SIGQUIT and the other signals that end a program by default ([`ENDING`])
//!   restore the terminal and then end the program the way the signal would have ended it, so the parent
//!   sees the usual status.
//! - SIGTSTP leaves the engine screen before the program stops; after SIGCONT the screen is set up again.
//!   A SIGCONT that comes before the stop cancels it, as by default.
//! - `abort()` (also after a stack overflow) and `std::process::exit` restore it too. For `abort()` it all
//!   happens in the signal handler.
//!
//! A signal handler can do almost nothing safely, so a thread of its own receives the signals and restores
//! the terminal the normal way. If something keeps that from finishing within [`LIMIT`], it falls back to
//! leaving the screen with no locks and no memory, and putting the modes back.
//!
//! Nothing that leaves the screen is ever stuck in a write: frames and leaving sequences go through a
//! descriptor of our own that does not block ([`open_output`]). A blocked write would be woken only when
//! the terminal had taken everything it held, which on a slow connection is many seconds away.
//!
//! A signal that the program ignores (`nohup`) or already handles is left alone, and a forked copy of
//! the program gets the default actions back. See `docs/decisions/008-restore-the-terminal-on-unix.md`.

use std::io;
use std::os::fd::IntoRawFd;
#[cfg(target_os = "linux")]
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use signal_hook::consts::{
    SIGABRT, SIGALRM, SIGCONT, SIGHUP, SIGINT, SIGPROF, SIGQUIT, SIGTERM, SIGTSTP, SIGUSR1,
    SIGUSR2, SIGVTALRM, SIGXCPU, SIGXFSZ,
};
use signal_hook::iterator::Signals;
use signal_hook::low_level;

use crate::terminal;

/// Signals that end a program by default and can be waited for. Those a faulty instruction raises
/// (SIGSEGV and the like) cannot, and SIGABRT is dealt with in the handler.
const ENDING: &[i32] = &[
    SIGINT,
    SIGTERM,
    SIGHUP,
    SIGQUIT,
    SIGUSR1,
    SIGUSR2,
    SIGALRM,
    SIGVTALRM,
    SIGPROF,
    SIGXCPU,
    SIGXFSZ,
    // Elsewhere these do not exist, or are ignored by default.
    #[cfg(target_os = "linux")]
    libc::SIGIO,
    #[cfg(target_os = "linux")]
    libc::SIGPWR,
    #[cfg(target_os = "linux")]
    libc::SIGSTKFLT,
];
/// How long the normal restore is given before the emergency one.
const LIMIT: Duration = Duration::from_secs(1);
/// How long the bytes that leave the screen wait for room when the program cannot wait for ever. A Linux
/// terminal that is full has room again after taking 2 KB: two seconds at 1 kB/s.
const SEND_LIMIT: Duration = Duration::from_secs(3);

/// `true` from the moment the terminal starts to be changed until it has been given back.
static ENGAGED: AtomicBool = AtomicBool::new(false);
/// A signal is ending the program.
static TERMINATING: AtomicBool = AtomicBool::new(false);
/// Held to start changing the terminal, and by [`stop`] while it stops a program that has not started to.
static SWITCH: Mutex<()> = Mutex::new(());
/// This is a forked copy of the program: the terminal is not its to restore.
static FORKED: AtomicBool = AtomicBool::new(false);
/// The program has been continued: the screen has to be set up again.
static CONTINUED: AtomicBool = AtomicBool::new(false);
/// Bit `n` is set if this module listens to signal `n` (the standard signals are below 32).
static HOOKED: AtomicU64 = AtomicU64::new(0);
/// Times the program has been continued.
static CONTINUES: AtomicU64 = AtomicU64::new(0);
/// The signal thread, a `pthread_t`, which holds on to each SIGTSTP until it stops. 0 = not there yet.
static SIGNAL_THREAD: AtomicUsize = AtomicUsize::new(0);
/// Changes to cancel a suspension that took too long.
static SUSPEND_TICKET: AtomicU64 = AtomicU64::new(0);
/// Our own descriptor of the terminal that standard output is on, which does not block. -1 = none.
static OUTPUT: AtomicI32 = AtomicI32::new(-1);
/// The terminal whose modes are changed (standard input, or else `/dev/tty`). -1 = none.
static TTY: AtomicI32 = AtomicI32::new(-1);
/// Our own open file of the terminal that standard input is on, which does not block. It stays open for as
/// long as the program runs, as crossterm goes on watching it. -1 = none yet.
#[cfg(target_os = "linux")]
static OWN_INPUT: AtomicI32 = AtomicI32::new(-1);
/// Standard input as it was, while our own stands in its place. -1 = it does not.
static SHARED_INPUT: AtomicI32 = AtomicI32::new(-1);
/// The modes it had before raw mode, for [`restore_modes`].
static MODES: AtomicPtr<libc::termios> = AtomicPtr::new(std::ptr::null_mut());

/// What else has to be done before a signal ends the program.
static BEFORE_END: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// Whether [`install`] has run: the signals that end a program then end it through this module.
pub(crate) fn installed() -> bool {
    HOOKED.load(Ordering::SeqCst) != 0
}

/// See [`crate::on_ending_signal`].
pub(crate) fn before_end(hook: fn()) -> io::Result<()> {
    install()?;
    let mut hooks = BEFORE_END.lock().unwrap_or_else(|e| e.into_inner());
    if !hooks.iter().any(|&other| std::ptr::fn_addr_eq(other, hook)) {
        hooks.push(hook);
    }
    Ok(())
}

/// Installs everything, the first time it is called. Signal handlers belong to the whole program and
/// stay for as long as it runs; while the terminal is not in engine mode they only do the default action.
pub(crate) fn install() -> io::Result<()> {
    static INSTALLED: Mutex<bool> = Mutex::new(false);
    let mut installed = INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
    if *installed {
        return Ok(());
    }
    open_tty();

    let mut wanted: Vec<i32> = ENDING
        .iter()
        .copied()
        .chain([SIGTSTP])
        .filter(|&signal| has_default_action(signal))
        .collect();
    // Continuing cannot be prevented, so listening to it takes nothing away from anybody.
    wanted.push(SIGCONT);
    let abort = has_default_action(SIGABRT);
    let hooked = wanted.iter().chain(abort.then_some(&SIGABRT));
    HOOKED.store(hooked.fold(0, |bits, &n| bits | 1 << n), Ordering::SeqCst);
    // Before the handlers, so that no copy can be made that has them and not this.
    // SAFETY: `in_forked_copy` only does async-signal-safe things.
    let failed = unsafe { libc::pthread_atfork(None, None, Some(in_forked_copy)) };
    if failed != 0 {
        return Err(io::Error::from_raw_os_error(failed));
    }

    // The signal thread blocks SIGTSTP, and each one is passed on to it, where it waits for the screen to
    // be left. A SIGCONT that comes meanwhile makes the kernel discard it. Registered before the signal
    // thread listens, so that the signal is already waiting when it hears of it.
    let suspends = wanted.contains(&SIGTSTP);
    if suspends {
        // SAFETY: reading an atomic and `pthread_kill` are async-signal-safe.
        unsafe {
            low_level::register(SIGTSTP, || {
                let thread = SIGNAL_THREAD.load(Ordering::SeqCst);
                if thread != 0 {
                    // The signal thread never ends.
                    libc::pthread_kill(thread as libc::pthread_t, SIGTSTP);
                }
            })
        }?;
    }

    let (ready, registered) = mpsc::channel();
    thread::Builder::new()
        .name("tern-signals".into())
        .spawn(move || {
            // Before anything can be passed on to this thread.
            if suspends {
                mask(libc::SIG_BLOCK, SIGTSTP);
                // SAFETY: no arguments.
                let this = unsafe { libc::pthread_self() };
                SIGNAL_THREAD.store(this as usize, Ordering::SeqCst);
            }
            match Signals::new(&wanted) {
                Ok(mut signals) => {
                    // So that writing to a terminal from the background of a shell cannot stop a
                    // program that is trying to end.
                    mask(libc::SIG_BLOCK, libc::SIGTTOU);
                    let _ = ready.send(Ok(()));
                    watch(&mut signals);
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                }
            }
        })?;
    registered
        .recv()
        .map_err(|_| io::Error::other("the signal thread has stopped"))??;
    // SAFETY: adding to an atomic is async-signal-safe.
    unsafe {
        low_level::register(SIGCONT, || {
            CONTINUES.fetch_add(1, Ordering::SeqCst);
        })
    }?;

    if abort {
        // SAFETY: `on_abort` only does async-signal-safe things.
        unsafe { low_level::register(SIGABRT, on_abort) }?;
    }
    // SAFETY: `at_exit` has the signature C expects and lives as long as the program.
    if unsafe { libc::atexit(at_exit) } != 0 {
        tracing::warn!("std::process::exit will not restore the terminal");
    }
    *installed = true;
    Ok(())
}

/// Room for two signals, one on top of the other, and their handlers.
const SIGNAL_STACK: usize = 128 * 1024;

/// Gives the calling thread a larger alternate signal stack, if it has a smaller one. A stack overflow is
/// handled on that stack, and the `abort()` that follows runs `on_abort` on top of it: the one the
/// standard library makes has no room for both where saving the processor's registers takes a few
/// kilobytes each time, and the program would crash with the terminal still set up.
pub(crate) fn widen_signal_stack() {
    // SAFETY: all zeros is a valid `stack_t`, and with no new stack this only reads the present one.
    let present = unsafe {
        let mut present: libc::stack_t = std::mem::zeroed();
        if libc::sigaltstack(std::ptr::null(), &mut present) != 0 {
            return;
        }
        present
    };
    // A thread without one is left as it is: somebody may want it that way.
    if present.ss_flags & libc::SS_DISABLE != 0 || present.ss_size >= SIGNAL_STACK {
        return;
    }
    // SAFETY: a fresh private mapping with a guard page under the part handed to the kernel. It is never
    // freed, since a signal may use it for as long as the thread lives: once for each thread that opens a
    // terminal.
    unsafe {
        let Ok(page) = usize::try_from(libc::sysconf(libc::_SC_PAGESIZE)) else {
            return;
        };
        let whole = libc::mmap(
            std::ptr::null_mut(),
            SIGNAL_STACK + page,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        );
        if whole == libc::MAP_FAILED {
            return;
        }
        let stack = libc::stack_t {
            ss_sp: whole.cast::<u8>().add(page).cast(),
            ss_flags: 0,
            ss_size: SIGNAL_STACK,
        };
        if libc::mprotect(whole, page, libc::PROT_NONE) != 0
            || libc::sigaltstack(&stack, std::ptr::null_mut()) != 0
        {
            libc::munmap(whole, SIGNAL_STACK + page);
        }
    }
}

/// Call before changing anything in the terminal. In the background of a shell it stops the program here,
/// as happens to any program that sets a terminal up, until it is brought to the foreground.
///
/// It has to happen before the setup and with the default actions in place: stopped in the middle of the
/// setup with our handlers, `kill` would only interrupt the call that changes the terminal, which would be
/// tried again and stop the program again.
pub(crate) fn wait_for_foreground() {
    // `signal-hook` uses one handler for every signal. One that the program has replaced since is left.
    let Some(ours) = action(libc::SIGCONT).map(|a| a.sa_sigaction) else {
        return;
    };
    // SAFETY: `sigaction` is plain data, and all zeros is the default action with no flags.
    let default: libc::sigaction = unsafe { std::mem::zeroed() };
    let hooked = HOOKED.load(Ordering::SeqCst);
    let taken: Vec<(i32, libc::sigaction)> = (1..32)
        .filter(|&n| hooked & (1 << n) != 0 && n != SIGCONT && n != SIGABRT)
        .filter_map(|n| {
            let current = action(n).filter(|a| a.sa_sigaction == ours)?;
            // SAFETY: a valid action, and the default is what the signal had before us.
            unsafe { libc::sigaction(n, &default, std::ptr::null_mut()) };
            Some((n, current))
        })
        .collect();
    let tty = TTY.load(Ordering::SeqCst);
    // Asks for output that was never suspended to go on: it changes nothing, but in the background the
    // kernel answers it with SIGTTOU, as it does a change of modes.
    // SAFETY: no pointers; a descriptor that is not a terminal gives an error.
    while unsafe { libc::tcflow(tty, libc::TCOON) } != 0
        && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
    {}
    for (signal, previous) in taken {
        // SAFETY: the action read above.
        unsafe { libc::sigaction(signal, &previous, std::ptr::null_mut()) };
    }
}

/// Call before changing anything in the terminal, holding the standard output. `false` if a signal is
/// already ending the program: then the terminal must not be touched, as nobody would restore it.
#[must_use]
pub(crate) fn engage() -> bool {
    let _switch = SWITCH.lock().unwrap_or_else(|e| e.into_inner());
    // A copy that sets up a terminal of its own has one to give back, on a panic and on exit (ADR 008).
    FORKED.store(false, Ordering::SeqCst);
    CONTINUED.store(false, Ordering::SeqCst);
    ENGAGED.store(true, Ordering::SeqCst);
    // Written here and read in `end` in the opposite order, so that one of the two sees the other.
    !TERMINATING.load(Ordering::SeqCst)
}

/// Call once the terminal has been given back for good.
pub(crate) fn disengage() {
    ENGAGED.store(false, Ordering::SeqCst);
}

/// `true` in a forked copy of the program that has not set up a terminal of its own.
pub(crate) fn is_forked_copy() -> bool {
    FORKED.load(Ordering::SeqCst)
}

/// `true` while a suspension with this number is still wanted.
pub(crate) fn suspend_ticket_is(ticket: u64) -> bool {
    SUSPEND_TICKET.load(Ordering::SeqCst) == ticket
}

/// `true` once after the program has been continued.
pub(crate) fn take_continued() -> bool {
    CONTINUED.swap(false, Ordering::SeqCst)
}

/// Asks for [`take_continued`] to answer `true` again, when it cannot be followed yet.
pub(crate) fn put_back_continued() {
    CONTINUED.store(true, Ordering::SeqCst);
}

/// If a signal is ending the program, waits for it. Otherwise the main thread could notice that the
/// terminal is gone and leave with an exit status of its own before the signal is raised again.
pub(crate) fn wait_if_terminating() {
    while TERMINATING.load(Ordering::SeqCst) {
        thread::park();
    }
}

/// `true` if the terminal has been closed. Nothing can be read from it or written to it again, and
/// crossterm would go on reading it for ever.
pub(crate) fn hung_up() -> bool {
    let mut tty = libc::pollfd {
        fd: TTY.load(Ordering::SeqCst),
        events: 0,
        revents: 0,
    };
    // SAFETY: one valid `pollfd`. A negative descriptor is ignored.
    let answered = unsafe { libc::poll(&mut tty, 1, 0) } == 1;
    answered && tty.revents & libc::POLLHUP != 0
}

/// Call when the terminal is found closed. That comes with a SIGHUP, which the signal thread may not
/// have seen yet: waits for it, so that the program ends by it and not with an error of its own. Returns
/// at once if SIGHUP is ignored, and after [`LIMIT`] if none arrives.
pub(crate) fn await_hang_up_signal() {
    if HOOKED.load(Ordering::SeqCst) & (1 << SIGHUP) == 0 {
        return;
    }
    let start = Instant::now();
    while start.elapsed() < LIMIT {
        wait_if_terminating();
        thread::sleep(Duration::from_millis(5));
    }
}

/// `true` if this program is the one the terminal is listening to. `false` means it runs in the
/// background of a shell, which then owns the terminal modes.
pub(crate) fn in_foreground() -> bool {
    // SAFETY: no pointers; a descriptor that is not a terminal gives an error.
    let group = unsafe { libc::tcgetpgrp(TTY.load(Ordering::SeqCst)) };
    // SAFETY: no arguments.
    group == -1 || group == unsafe { libc::getpgrp() }
}

/// Remembers the terminal modes. Call it while the terminal is not in raw mode.
pub(crate) fn save_modes() {
    // SAFETY: `termios` is plain data, filled by the call.
    let mut modes: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `modes` is a valid place for the result.
    if unsafe { libc::tcgetattr(TTY.load(Ordering::SeqCst), &mut modes) } == 0 {
        // Never freed: a signal handler may be reading the previous one. It is a few bytes each time.
        MODES.store(Box::into_raw(Box::new(modes)), Ordering::SeqCst);
    }
}

/// Opens the same terminal that crossterm changes the modes of.
fn open_tty() {
    // SAFETY: no pointers.
    let fd = if unsafe { libc::isatty(libc::STDIN_FILENO) } == 1 {
        libc::STDIN_FILENO
    } else {
        let tty = std::fs::File::options()
            .read(true)
            .write(true)
            .open("/dev/tty");
        tty.map_or(-1, IntoRawFd::into_raw_fd)
    };
    TTY.store(fd, Ordering::SeqCst);
}

/// Opens the terminal that standard output is on once more, to write to it without blocking. Setting the
/// standard output itself to do that would change it for the shell and, being usually the same open
/// file, for reading too. Call it before the terminal is set up.
///
/// There is none if standard output is not a terminal, or one that cannot be opened again (after `su`):
/// frames are then written the usual way, and a slow terminal may not be left properly.
pub(crate) fn open_output() {
    #[cfg(target_os = "linux")]
    let own = {
        // SAFETY: no pointers.
        let terminal = unsafe { libc::isatty(libc::STDOUT_FILENO) } == 1;
        let options = || {
            std::fs::File::options()
                .write(true)
                .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
                .open("/proc/self/fd/1")
        };
        terminal.then(options).and_then(Result::ok)
    };
    #[cfg(not(target_os = "linux"))]
    let own: Option<std::fs::File> = None;
    let previous = OUTPUT.swap(own.map_or(-1, IntoRawFd::into_raw_fd), Ordering::SeqCst);
    if previous >= 0 {
        // SAFETY: ours, from an earlier call, and nobody writes to it while the terminal is not set up.
        unsafe { libc::close(previous) };
    }
}

/// While it lives, standard input is an open file of our own of the same terminal, which does not block.
/// crossterm reads until it has a whole event, and a paste is one: from an input that blocks, the whole
/// program would wait for the end of a paste that is still on its way. Making the standard input itself
/// not block would change it for the shell and, being usually the same open file, for writing too.
///
/// Only for the time of a read: what the program does between two, and the programs it starts, get the
/// standard input it was given. It does nothing where [`can_unblock_input`] answers `false`.
#[cfg(target_os = "linux")]
pub(crate) struct UnblockedInput;

#[cfg(target_os = "linux")]
impl UnblockedInput {
    pub(crate) fn new() -> Self {
        unblock_input();
        Self
    }
}

#[cfg(target_os = "linux")]
impl Drop for UnblockedInput {
    fn drop(&mut self) {
        give_back_input();
    }
}

/// `false` if standard input is not a terminal, or one that cannot be opened again (after `su`): reading
/// it may then block, so pastes must not be asked for.
#[cfg(target_os = "linux")]
pub(crate) fn can_unblock_input() -> bool {
    own_input().is_some()
}

#[cfg(target_os = "linux")]
fn unblock_input() {
    // In place already: keeping it as "the one it was" would lose the real one.
    if SHARED_INPUT.load(Ordering::SeqCst) >= 0 {
        return;
    }
    let Some(own) = own_input() else {
        return;
    };
    // SAFETY: no pointers, here and below. Above the standard descriptors, and not passed on to programs
    // that are started.
    let shared = unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_DUPFD_CLOEXEC, 3) };
    if shared < 0 {
        return;
    }
    if unsafe { libc::dup2(own, libc::STDIN_FILENO) } < 0 {
        unsafe { libc::close(shared) };
        return;
    }
    SHARED_INPUT.store(shared, Ordering::SeqCst);
}

/// The descriptor of [`OWN_INPUT`], opened now if there is none for the terminal of standard input.
#[cfg(target_os = "linux")]
fn own_input() -> Option<i32> {
    // SAFETY: no pointers.
    if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1 {
        return None;
    }
    let device = |fd| {
        // SAFETY: `stat` is plain data, filled by the call.
        let mut found: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid place for the result.
        (unsafe { libc::fstat(fd, &mut found) } == 0).then_some(found.st_rdev)
    };
    let kept = OWN_INPUT.load(Ordering::SeqCst);
    if kept >= 0 && device(kept) == device(libc::STDIN_FILENO) {
        return Some(kept);
    }
    let open = |write| {
        std::fs::File::options()
            .read(true)
            .write(write)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open("/proc/self/fd/0")
    };
    let own = open(true).or_else(|_| open(false)).ok()?.into_raw_fd();
    OWN_INPUT.store(own, Ordering::SeqCst);
    Some(own)
}

/// Undoes [`unblock_input`]. It takes no locks and no memory.
pub(crate) fn give_back_input() {
    let shared = SHARED_INPUT.swap(-1, Ordering::SeqCst);
    if shared >= 0 {
        // SAFETY: no pointers. The descriptor is the one kept by `unblock_input`, and ours to close.
        unsafe {
            libc::dup2(shared, libc::STDIN_FILENO);
            libc::close(shared);
        }
    }
}

/// The descriptor from [`open_output`].
pub(crate) fn output() -> Option<i32> {
    let fd = OUTPUT.load(Ordering::SeqCst);
    (fd >= 0).then_some(fd)
}

/// Writes what there is room for of `bytes`, which may be nothing. `fd` must not block. It may be called
/// from a signal handler.
pub(crate) fn write_some(fd: i32, bytes: &[u8]) -> io::Result<usize> {
    // SAFETY: the pointer and length of a slice.
    let sent = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    usize::try_from(sent).or_else(|_| {
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(0),
            _ => Err(error),
        }
    })
}

/// Waits a moment, 11 ms at most, for `fd` to have room. `again` says that the last wait was followed by
/// no room all the same. It may be called from a signal handler.
pub(crate) fn wait_for_room(fd: i32, again: bool) {
    if again {
        // `poll` answered that there was room and there was none: do not spin.
        nap();
    }
    let mut output = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: one valid `pollfd`.
    unsafe { libc::poll(&mut output, 1, 10) };
}

/// One millisecond. It may be called from a signal handler.
fn nap() {
    let millisecond = libc::timespec {
        tv_sec: 0,
        tv_nsec: 1_000_000,
    };
    // SAFETY: a valid duration, and the time that remains is not wanted.
    unsafe { libc::nanosleep(&millisecond, std::ptr::null_mut()) };
}

/// Waits while `busy`, up to `limit`. It may be called from a signal handler.
fn nap_while(busy: fn() -> bool, limit: Duration) {
    let start = Instant::now();
    while busy() && start.elapsed() < limit {
        nap();
    }
}

/// Sends the bytes that leave the screen, waiting for a slow terminal to have room for them. It waits for
/// ever, as any program writing to a terminal does, unless `limited` or a signal is ending the program:
/// then for [`SEND_LIMIT`]. `false` if not all of it was written. It takes no locks and no memory.
pub(crate) fn send_leaving(sequences: [&[u8]; 5], limited: bool) -> bool {
    let own = output();
    let fd = own.unwrap_or(libc::STDOUT_FILENO);
    // Without a descriptor of our own the standard one is made unable to block, only for this.
    let mut flags = None;
    if own.is_none() {
        // SAFETY: no pointers, here and below.
        let now = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if now == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, now | libc::O_NONBLOCK) } == -1 {
            return false;
        }
        flags = Some(now);
    }
    let mut full_since = None;
    let mut waited = false;
    let mut whole = true;
    'sequences: for mut bytes in sequences {
        while !bytes.is_empty() {
            match write_some(fd, bytes) {
                Ok(0) => {
                    let limited = limited || TERMINATING.load(Ordering::SeqCst);
                    if limited && full_since.get_or_insert_with(Instant::now).elapsed() > SEND_LIMIT
                    {
                        whole = false;
                        break 'sequences;
                    }
                    wait_for_room(fd, waited);
                    waited = true;
                }
                Ok(sent) => {
                    bytes = &bytes[sent..];
                    waited = false;
                }
                Err(_) => {
                    whole = false;
                    break 'sequences;
                }
            }
        }
    }
    if let Some(flags) = flags {
        // SAFETY: the flags read above. The shell goes on using the same open file.
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags) };
    }
    whole
}

/// Keeps SIGABRT away from this thread while it lives. The handler waits for the screen to be left, so it
/// must not interrupt the thread that is doing that.
pub(crate) struct AbortElsewhere(libc::sigset_t);

impl AbortElsewhere {
    pub(crate) fn hold() -> Self {
        // SAFETY: both sets are initialised before they are read.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            let mut previous: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigemptyset(&mut previous);
            libc::sigaddset(&mut set, SIGABRT);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut previous);
            Self(previous)
        }
    }
}

impl Drop for AbortElsewhere {
    fn drop(&mut self) {
        // SAFETY: the mask read in `hold`.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &self.0, std::ptr::null_mut()) };
    }
}

/// What the program does now when `signal` arrives.
fn action(signal: i32) -> Option<libc::sigaction> {
    // SAFETY: `sigaction` is plain data.
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: only reads: there is no new action, and `current` is a valid place for the old one.
    let ok = unsafe { libc::sigaction(signal, std::ptr::null(), &mut current) } == 0;
    ok.then_some(current)
}

fn has_default_action(signal: i32) -> bool {
    action(signal).is_some_and(|a| a.sa_sigaction == libc::SIG_DFL)
}

/// Blocks or unblocks, as `how` says, one signal in the calling thread.
fn mask(how: i32, signal: i32) {
    // SAFETY: `set` is initialised by `sigemptyset` before it is used.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, signal);
        libc::pthread_sigmask(how, &set, std::ptr::null_mut());
    }
}

/// Body of the signal thread.
fn watch(signals: &mut Signals) {
    loop {
        let pending: Vec<i32> = signals.wait().collect();
        // Ending comes first: `kill` on a stopped job sends the signal together with SIGCONT.
        if let Some(&signal) = pending.iter().find(|&&s| s != SIGCONT && s != SIGTSTP) {
            end(signal);
        }
        for signal in pending {
            match signal {
                SIGTSTP => stop(),
                SIGCONT => continued(),
                _ => {}
            }
        }
    }
}

/// Gives the terminal back and ends the program as `signal` would have.
fn end(signal: i32) {
    TERMINATING.store(true, Ordering::SeqCst);
    if ENGAGED.load(Ordering::SeqCst) {
        restore_in_time();
    }
    tracing::info!("ending on signal {signal}");
    for hook in BEFORE_END.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        hook();
    }
    by_default(signal, || {
        mask(libc::SIG_UNBLOCK, signal);
        // SAFETY: no pointers.
        unsafe { libc::raise(signal) };
    });
    // Not reached: the default action of these signals ends the program.
    std::process::abort();
}

/// Runs `job` while `signal` does to the program what it does by default: end it, or stop it until it is
/// continued. Whatever handled it before is put back afterwards.
///
/// `signal-hook` has a function for this, but it does not know all the signals, takes SIGIO for one that
/// is ignored, and stops with SIGSTOP.
fn by_default(signal: i32, job: impl FnOnce()) {
    // SAFETY: `sigaction` is plain data, and all zeros is the default action with no flags.
    let default: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: the same.
    let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: a valid action, and a valid place for the old one.
    if unsafe { libc::sigaction(signal, &default, &mut previous) } != 0 {
        return;
    }
    job();
    // SAFETY: the action read above.
    unsafe { libc::sigaction(signal, &previous, std::ptr::null_mut()) };
}

/// Leaves the engine screen, then stops the program.
fn stop() {
    let switch = SWITCH.lock().unwrap_or_else(|e| e.into_inner());
    let engaged = ENGAGED.load(Ordering::SeqCst);
    // Kept while stopping a program that has not touched the terminal: it could otherwise start to
    // between this look and the stop, and be stopped in raw mode.
    let _switch = (!engaged).then_some(switch);
    if engaged && !suspend_in_time() {
        tracing::warn!("the terminal does not take output: not stopping");
        return;
    }
    let continues = CONTINUES.load(Ordering::SeqCst);
    // Lets in the SIGTSTP that waits in this thread. Returns when the program is continued, or at once if
    // there is none left because a SIGCONT came first, or if the kernel throws it away, as it does when
    // there is no shell that could continue the program.
    by_default(SIGTSTP, || {
        mask(libc::SIG_UNBLOCK, SIGTSTP);
        mask(libc::SIG_BLOCK, SIGTSTP);
    });
    // After a real stop the SIGCONT does the rest, though its handler may still be on its way.
    thread::sleep(Duration::from_millis(20));
    if CONTINUES.load(Ordering::SeqCst) == continues {
        continued();
    }
}

/// The program runs again after having been stopped, perhaps by SIGSTOP, which gives no warning.
fn continued() {
    if !ENGAGED.load(Ordering::SeqCst) {
        return;
    }
    // A closed terminal also sends SIGCONT. The program normally notices and ends by itself, unless it
    // ignores SIGHUP and was already reading: then crossterm never returns, and only this ends it.
    if hung_up() {
        thread::sleep(LIMIT);
        if ENGAGED.load(Ordering::SeqCst) {
            end(SIGHUP);
        }
        return;
    }
    // In the background the screen belongs to the shell, and may still show ours after a SIGSTOP.
    if !in_foreground() {
        suspend_in_time();
    }
    // The main thread sets the screen up again, so this thread never waits for a frame to be written.
    CONTINUED.store(true, Ordering::SeqCst);
}

/// Runs `job` on another thread. The channel receives its result when it has finished.
fn on_a_thread<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (done, finished) = mpsc::channel();
    // If it cannot be started, the channel is closed at once and nobody waits.
    let _ = thread::Builder::new()
        .name("tern-restore".into())
        .spawn(move || {
            let _ = done.send(job());
        });
    finished
}

fn restore_in_time() {
    let restored = on_a_thread(terminal::restore);
    if restored.recv_timeout(LIMIT).is_ok() {
        return;
    }
    // If the screen is not left here, the normal restore is doing it, on a slow terminal: wait for it.
    // Not waited for otherwise: a setup that is still going on would switch things on again.
    if !terminal::leave_in_emergency() {
        let _ = restored.recv_timeout(SEND_LIMIT);
    }
    restore_modes();
}

fn suspend_in_time() -> bool {
    let ticket = SUSPEND_TICKET.load(Ordering::SeqCst);
    let left = on_a_thread(move || terminal::suspend(ticket)).recv_timeout(LIMIT + SEND_LIMIT);
    let done = left == Ok(true);
    if !done {
        SUSPEND_TICKET.fetch_add(1, Ordering::SeqCst);
        // In case it was already past the point of being cancelled.
        CONTINUED.store(true, Ordering::SeqCst);
    }
    done
}

/// Puts the terminal modes back with no locks and no memory. Only once the screen has been left, or given
/// up on: with output processing on again, a Linux terminal that is nearly full takes no more bytes until
/// a whole block of it has been read, while a raw one still has room for the few that are needed.
fn restore_modes() {
    let modes = MODES.load(Ordering::SeqCst);
    if !modes.is_null() && in_foreground() {
        // SAFETY: the pointer comes from `save_modes`, which never frees what it stores.
        unsafe { libc::tcsetattr(TTY.load(Ordering::SeqCst), libc::TCSANOW, modes) };
    }
}

/// Runs in the new process after a `fork`. It has the handlers but not the signal thread, and the
/// handlers would write into a pipe shared with this program. The terminal is not its to restore.
unsafe extern "C" fn in_forked_copy() {
    FORKED.store(true, Ordering::SeqCst);
    ENGAGED.store(false, Ordering::SeqCst);
    // Async-signal-safe: the copy gets the standard input it would have had without us.
    give_back_input();
    let hooked = HOOKED.load(Ordering::SeqCst);
    for signal in 1..32 {
        if hooked & (1 << signal) != 0 {
            // SAFETY: async-signal-safe, and the default is what these signals had.
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
}

/// SIGABRT: `abort()` ends the program as soon as this returns, so it cannot be left to a thread.
fn on_abort() {
    give_back_in_handler();
    // A SIGABRT sent by another program has to end this one too.
    // SAFETY: both are async-signal-safe. The signal is delivered when the handler returns.
    unsafe {
        libc::signal(SIGABRT, libc::SIG_DFL);
        libc::raise(SIGABRT);
    }
}

/// Gives the terminal back from a signal handler, if it is changed: only what is async-signal-safe.
fn give_back_in_handler() {
    if ENGAGED.load(Ordering::SeqCst) {
        // Other threads go on while this runs: nothing more of a frame may be sent, and one that finds
        // the writer gone has to wait for the end instead of leaving with a status of its own.
        TERMINATING.store(true, Ordering::SeqCst);
        terminal::stop_frames_for_good();
        // A piece of a frame on its way goes first: nothing may arrive after the screen has been left.
        nap_while(terminal::piece_on_its_way, LIMIT);
        if !terminal::leave_in_emergency() {
            // Another thread is leaving it, for a signal that came just before: let it finish.
            nap_while(terminal::leave_in_progress, LIMIT + SEND_LIMIT);
        }
        restore_modes();
    }
}

/// The signals of a fault of the processor, which end the program where it is.
const CRASHES: [i32; 4] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE];
/// What was done about each of them before, to be done still: the standard library tells of a stack
/// overflow. Written once, before the handler that reads it is in place.
static BEFORE_CRASH: [AtomicPtr<libc::sigaction>; 4] =
    [const { AtomicPtr::new(std::ptr::null_mut()) }; 4];

extern "C" fn on_crash(
    signal: libc::c_int,
    info: *mut libc::siginfo_t,
    _context: *mut libc::c_void,
) {
    for (at, &crash) in CRASHES.iter().enumerate() {
        if crash == signal {
            let before = BEFORE_CRASH[at].load(Ordering::SeqCst);
            // Put back first, so that a fault in here ends the program.
            // SAFETY: async-signal-safe, with an action that was read from this signal and is
            // never freed.
            unsafe {
                if before.is_null() {
                    libc::signal(signal, libc::SIG_DFL);
                } else {
                    libc::sigaction(signal, before, std::ptr::null_mut());
                }
            }
        }
    }
    give_back_in_handler();
    // A fault happens again as soon as this returns, and meets what was there before. One that
    // was sent does not.
    // SAFETY: the system gives a valid description of the signal; `raise` is async-signal-safe.
    unsafe {
        if info.is_null() || (*info).si_code <= 0 {
            libc::raise(signal);
        }
    }
}

/// See [`crate::restore_on_crash`]. To be called once.
pub(crate) fn restore_on_crash() {
    for (at, &signal) in CRASHES.iter().enumerate() {
        let Some(before) = action(signal) else {
            continue;
        };
        // One that the program ignores is left alone.
        if before.sa_sigaction == libc::SIG_IGN {
            continue;
        }
        BEFORE_CRASH[at].store(Box::into_raw(Box::new(before)), Ordering::SeqCst);
        // SAFETY: all zeros is a valid `sigaction`, and the handler only does what is
        // async-signal-safe.
        unsafe {
            let mut ours: libc::sigaction = std::mem::zeroed();
            ours.sa_sigaction = on_crash
                as extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void)
                as usize;
            // On the other stack: a stack overflow is one of these.
            ours.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigemptyset(&mut ours.sa_mask);
            libc::sigaction(signal, &ours, std::ptr::null_mut());
        }
    }
}

/// `std::process::exit` runs no destructors.
extern "C" fn at_exit() {
    if ENGAGED.load(Ordering::SeqCst) {
        restore_in_time();
    }
}
