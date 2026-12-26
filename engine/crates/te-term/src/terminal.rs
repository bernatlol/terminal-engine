//! Real terminal: raw mode, alternate screen, and a thread that writes the frames.
//!
//! The terminal is restored when the backend is dropped, on a panic (before the message is printed, so it
//! is visible on the normal screen), when we exit because of an error, on Windows when the console ends
//! the program (Ctrl+Break, or Ctrl+C sent by another program), and on Unix on signals, `abort()` and
//! `std::process::exit` (see `signals.rs`).

use std::io::{self, StdoutLock, Write};
use std::sync::Once;
#[cfg(unix)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossterm::cursor::Hide;
#[cfg(not(unix))]
use crossterm::cursor::Show;
#[cfg(target_os = "linux")]
use crossterm::event::EnableBracketedPaste;
use crossterm::event::{
    self, EnableFocusChange, EnableMouseCapture, Event as CtEvent, KeyCode, KeyEventKind,
    KeyModifiers, KeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
#[cfg(not(unix))]
use crossterm::event::{DisableFocusChange, DisableMouseCapture, PopKeyboardEnhancementFlags};
use crossterm::execute;
#[cfg(not(unix))]
use crossterm::terminal::LeaveAlternateScreen;
use crossterm::terminal::{
    self, Clear, ClearType, EnterAlternateScreen, disable_raw_mode, enable_raw_mode,
};

use crate::backend::{Backend, Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};
use crate::console::{self, Utf8Console};
#[cfg(windows)]
use crate::console_input::ConsoleInput;
#[cfg(not(unix))]
use crate::diff::SYNC_END;
#[cfg(unix)]
use crate::signals;

/// The terminal is as we found it.
const OFF: u8 = 0;
/// Engine mode: raw mode and alternate screen.
const ACTIVE: u8 = 1;
/// Unix only: given back for a while, because the program is stopped or in the background.
const SUSPENDED: u8 = 2;

static STATE: AtomicU8 = AtomicU8::new(OFF);
static HOOK: Once = Once::new();
/// Input features switched on through the terminal, to switch off again.
static MOUSE_CAPTURED: AtomicBool = AtomicBool::new(false);
static KEYS_ENHANCED: AtomicBool = AtomicBool::new(false);
/// What was asked for, to switch it on again after a suspension.
#[cfg(unix)]
static MOUSE_WANTED: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
static KEYS_WANTED: AtomicBool = AtomicBool::new(false);

/// Unix: restores and suspensions waiting for the screen. The writer gives way to them, or a slow
/// terminal would still be receiving frames when the time they have runs out.
#[cfg(unix)]
static LEAVING: AtomicUsize = AtomicUsize::new(0);
/// Unix: a frame was dropped or cut short for them, so the screen does not show what was sent last.
#[cfg(unix)]
static FRAME_LOST: AtomicBool = AtomicBool::new(false);
/// Unix: a piece of a frame is on its way out.
#[cfg(unix)]
static WRITING: AtomicBool = AtomicBool::new(false);
/// Unix: threads that are leaving the screen, or finding out whether they have to.
#[cfg(unix)]
static SENDING: AtomicUsize = AtomicUsize::new(0);
/// Unix: most bytes of a frame written before looking at [`LEAVING`] again.
#[cfg(unix)]
const PIECE: usize = 1024;

/// Counts one in [`LEAVING`] while it lives.
#[cfg(unix)]
struct Leaving;

#[cfg(unix)]
impl Leaving {
    fn announce() -> Self {
        LEAVING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

#[cfg(unix)]
impl Drop for Leaving {
    fn drop(&mut self) {
        LEAVING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Unix: no more of any frame is to be sent, as the program is about to end. One piece may still be on
/// its way: see [`piece_on_its_way`]. It may be called from a signal handler.
#[cfg(unix)]
pub(crate) fn stop_frames_for_good() {
    LEAVING.fetch_add(1, Ordering::SeqCst);
}

/// Unix: `true` while a thread may be writing what leaves the screen.
#[cfg(unix)]
pub(crate) fn leave_in_progress() -> bool {
    SENDING.load(Ordering::SeqCst) > 0
}

/// Unix: `true` while the writer thread is sending a piece of a frame.
#[cfg(unix)]
pub(crate) fn piece_on_its_way() -> bool {
    WRITING.load(Ordering::SeqCst)
}

/// Counts one in [`SENDING`] while it lives.
#[cfg(unix)]
struct Sending;

#[cfg(unix)]
impl Sending {
    fn announce() -> Self {
        SENDING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

#[cfg(unix)]
impl Drop for Sending {
    fn drop(&mut self) {
        SENDING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What to set up when entering engine mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalOptions {
    /// Receive mouse events. The terminal then stops selecting text with the mouse.
    pub mouse: bool,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self { mouse: true }
    }
}

/// Backend over the real terminal.
pub struct CrosstermBackend {
    size: (u16, u16),
    tx: Option<SyncSender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
    #[cfg(windows)]
    console: Option<ConsoleInput>,
    releases: bool,
    silent: SilentKeys,
    /// The screen was set up again and has to be drawn whole.
    redraw: bool,
    _utf8: Utf8Console,
}

impl CrosstermBackend {
    /// Prepares the terminal: UTF-8, raw mode, alternate screen, hidden cursor, keyboard and mouse.
    pub fn enter() -> io::Result<Self> {
        Self::enter_with(TerminalOptions::default())
    }

    /// Like [`CrosstermBackend::enter`], choosing what to set up.
    pub fn enter_with(options: TerminalOptions) -> io::Result<Self> {
        let utf8 = Utf8Console::enable();
        // Held during the whole setup: a restore asked for by a signal waits until it is complete.
        #[cfg(unix)]
        let _setting_up = {
            signals::install()?;
            signals::widen_signal_stack();
            signals::wait_for_foreground();
            let lock = io::stdout().lock();
            if !signals::engage() {
                // The thread that ends the program may be waiting for the output.
                drop(lock);
                signals::wait_if_terminating();
                return Err(io::Error::other("the program is ending on a signal"));
            }
            signals::save_modes();
            signals::open_output();
            lock
        };
        console::save_input_mode();
        enable_raw_mode()?;
        STATE.store(ACTIVE, Ordering::SeqCst);
        install_panic_hook();
        console::on_console_exit(restore_and_code_page);

        let setup = || -> io::Result<(u16, u16)> {
            enter_screen(&mut io::stdout())?;
            terminal::size()
        };
        let size = match setup() {
            Ok(size) => size,
            Err(e) => {
                restore();
                return Err(e);
            }
        };

        // Capacity-1 channel: frame N+1 is computed while the thread writes frame N.
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
        let writer = match thread::Builder::new()
            .name("tern-writer".into())
            .spawn(move || write_frames(&rx))
        {
            Ok(handle) => handle,
            Err(e) => {
                restore();
                return Err(e);
            }
        };
        tracing::info!("terminal in engine mode: {}x{}", size.0, size.1);
        #[cfg(windows)]
        let console = ConsoleInput::open(options.mouse)
            .inspect_err(|e| tracing::warn!("reading the console input directly failed: {e}"))
            .ok();
        #[cfg(windows)]
        let direct = console.is_some();
        #[cfg(not(windows))]
        let direct = false;
        let releases = direct || cfg!(windows) || enhance_keyboard();
        if !direct {
            enable_reports(options.mouse);
        }
        #[cfg(unix)]
        {
            MOUSE_WANTED.store(options.mouse, Ordering::SeqCst);
            KEYS_WANTED.store(KEYS_ENHANCED.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        Ok(Self {
            size,
            tx: Some(tx),
            writer: Some(writer),
            #[cfg(windows)]
            console,
            releases,
            silent: SilentKeys::default(),
            redraw: false,
            _utf8: utf8,
        })
    }

    /// The next input event, from the Windows console or through crossterm.
    fn read_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        if let Some(typed) = crate::probe::take_typed() {
            self.note_silent_key(&typed);
            return Ok(Some(typed));
        }
        #[cfg(windows)]
        if let Some(console) = self.console.as_mut() {
            return console.poll(timeout);
        }
        // Until the event is out, so that a paste on its way stops nothing.
        #[cfg(target_os = "linux")]
        let _input = signals::UnblockedInput::new();
        let start = Instant::now();
        loop {
            // What is already waiting is read first: a repeat in it keeps its key held.
            let left = timeout.saturating_sub(start.elapsed());
            let wait = self.silent.next_release().map_or(left, |at| {
                left.min(at.saturating_duration_since(Instant::now()))
            });
            if !event::poll(wait)? {
                if let Some(release) = self.silent.release_due(Instant::now()) {
                    return Ok(Some(release));
                }
                if start.elapsed() >= timeout {
                    return Ok(None);
                }
                continue;
            }
            // What the engine has no use for is consumed here, so that it never piles up in front of
            // the next key.
            if let Some(mut ev) = convert(event::read()?) {
                // The answer of a terminal that was too slow to be asked.
                if crate::probe::is_late_reply(&ev) {
                    continue;
                }
                // The size in a resize event of the Windows console is one column and row too big.
                if let Event::Resize { cols, rows } = &mut ev
                    && let Ok(size) = terminal::size()
                {
                    (*cols, *rows) = size;
                }
                self.note_silent_key(&ev);
                return Ok(Some(ev));
            }
        }
    }

    /// Keeps count of the keys whose release the terminal will not report.
    fn note_silent_key(&mut self, event: &Event) {
        if KEYS_ENHANCED.load(Ordering::SeqCst) {
            self.silent.note(event, Instant::now());
        }
    }
}

/// How long one of the [`SilentKeys`] stays held after it was pressed: longer than keyboards wait before
/// they start repeating.
const FIRST_REPEAT: Duration = Duration::from_millis(700);
/// ... and after a repeat: a bit more than the time between repeats.
const NEXT_REPEAT: Duration = Duration::from_millis(120);

/// The kitty keyboard protocol never reports that Enter, Tab or Backspace are let go. Without a release
/// they would count as held for good, so one is given when they stop repeating.
///
/// Their repeats look like presses unless a modifier is held, so another press while the key is held is
/// taken for a repeat.
#[derive(Default)]
struct SilentKeys {
    /// The release owed for each of them that is held, and when to give it.
    owed: Vec<(KeyEvent, Instant)>,
}

impl SilentKeys {
    /// Takes note of an event read at `now`.
    fn note(&mut self, event: &Event, now: Instant) {
        let Event::Key(key) = event else {
            return;
        };
        if !matches!(key.key, Key::Enter | Key::Tab | Key::Backspace) {
            return;
        }
        let held = self.owed.iter().position(|(owed, _)| owed.key == key.key);
        let repeating = held.is_some() || key.kind == KeyKind::Repeat;
        if let Some(at) = held {
            self.owed.swap_remove(at);
        }
        if key.kind != KeyKind::Release {
            let release = KeyEvent {
                kind: KeyKind::Release,
                text: None,
                ..*key
            };
            let wait = if repeating { NEXT_REPEAT } else { FIRST_REPEAT };
            self.owed.push((release, now + wait));
        }
    }

    /// When the next release is to be given.
    fn next_release(&self) -> Option<Instant> {
        self.owed.iter().map(|&(_, at)| at).min()
    }

    /// A release whose time has come by `now`.
    fn release_due(&mut self, now: Instant) -> Option<Event> {
        let due = self.owed.iter().position(|&(_, at)| at <= now)?;
        Some(Event::Key(self.owed.swap_remove(due).0))
    }
}

/// Alternate screen, empty and with no cursor.
fn enter_screen(out: &mut impl Write) -> io::Result<()> {
    execute!(out, EnterAlternateScreen, Hide, Clear(ClearType::All))
}

/// Focus and, if wanted, mouse events sent by the terminal, and pasted text told apart from typing.
fn enable_reports(mouse: bool) {
    let mut out = io::stdout();
    let _ = execute!(out, EnableFocusChange);
    // Not on Windows, where the console input is read record by record. And only if reading the input does
    // not block, or a paste on its way would stop the whole program.
    #[cfg(target_os = "linux")]
    if signals::can_unblock_input() {
        let _ = execute!(out, EnableBracketedPaste);
    }
    if mouse && execute!(out, EnableMouseCapture).is_ok() {
        MOUSE_CAPTURED.store(true, Ordering::SeqCst);
    }
}

/// Asks terminals with the kitty keyboard protocol to report key releases too.
fn enhance_keyboard() -> bool {
    // The question about pictures goes first. This one ends with the same query (DA1): asked before, its
    // answer from a slow terminal would arrive while the pictures are asked about, be taken for the end of
    // theirs, and leave the real answers to come in as typing.
    let _ = crate::graphics::of_terminal();
    // Ctrl+C ended the wait: the program is about to leave.
    if crate::probe::interrupted() {
        return false;
    }
    let supported = terminal::supports_keyboard_enhancement().unwrap_or(false);
    supported && push_keyboard_flags()
}

fn push_keyboard_flags() -> bool {
    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES;
    let pushed = execute!(io::stdout(), PushKeyboardEnhancementFlags(flags)).is_ok();
    if pushed {
        KEYS_ENHANCED.store(true, Ordering::SeqCst);
    }
    pushed
}

#[cfg(unix)]
impl CrosstermBackend {
    /// Acts on what the signals did to the terminal since the last call. `Some` is the answer that
    /// `poll_event` has to give without reading any input.
    fn follow_signals(&mut self, timeout: Duration) -> io::Result<Option<Option<Event>>> {
        /// Shortest wait while in the background, so that nothing spins.
        const AWAY: Duration = Duration::from_millis(10);
        signals::wait_if_terminating();
        if signals::hung_up() {
            signals::await_hang_up_signal();
            return Err(io::Error::other("the terminal has been closed"));
        }
        if signals::take_continued() {
            if signals::in_foreground() {
                resume()?;
                self.redraw = true;
                // The window may have changed size while nobody was telling us.
                if let Ok(size) = terminal::size()
                    && size != self.size
                {
                    let (cols, rows) = size;
                    return Ok(Some(Some(Event::Resize { cols, rows })));
                }
            } else {
                // Reading now would stop the program again. Look again later.
                signals::put_back_continued();
                thread::sleep(timeout.max(AWAY));
                return Ok(Some(None));
            }
        }
        if STATE.load(Ordering::SeqCst) == OFF {
            signals::wait_if_terminating();
            return Err(io::Error::other(
                "the terminal was already restored, after a panic on another thread",
            ));
        }
        Ok(None)
    }
}

impl Drop for CrosstermBackend {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // The writer thread is not in a forked copy, and the channel to it may have been copied
            // locked: neither can be touched.
            if signals::is_forked_copy() {
                std::mem::forget(self.tx.take());
                std::mem::forget(self.writer.take());
                return;
            }
            // The error that got us here may be the closed terminal, ahead of its signal.
            if signals::hung_up() {
                signals::await_hang_up_signal();
            }
            signals::wait_if_terminating();
        }
        // Closing the channel makes the writer flush what is pending and finish.
        self.tx.take();
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
        restore();
    }
}

impl Backend for CrosstermBackend {
    fn graphics(&mut self) -> Option<crate::Graphics> {
        crate::graphics::of_terminal()
    }

    fn size(&self) -> (u16, u16) {
        self.size
    }

    fn poll_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        #[cfg(unix)]
        let event = match self.follow_signals(timeout)? {
            Some(event) => event,
            None => self.read_event(timeout)?,
        };
        #[cfg(not(unix))]
        let event = self.read_event(timeout)?;
        if let Some(Event::Resize { cols, rows }) = event {
            self.size = (cols, rows);
        }
        Ok(event)
    }

    fn reports_key_release(&self) -> bool {
        self.releases
    }

    fn take_redraw_request(&mut self) -> bool {
        #[cfg(unix)]
        if FRAME_LOST.swap(false, Ordering::SeqCst) {
            self.redraw = true;
        }
        std::mem::take(&mut self.redraw)
    }

    fn present(&mut self, frame: Vec<u8>) -> io::Result<()> {
        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| io::Error::other("the backend is already closed"))?;
        tx.send(frame).map_err(|_| {
            // It stops when a signal restores the terminal: then wait for the signal to end us.
            #[cfg(unix)]
            signals::wait_if_terminating();
            io::Error::other("the terminal writer has stopped")
        })
    }
}

/// Gives the terminal back before a program ends from a thread other than the one that draws,
/// which is stuck and will not do it. Without a terminal in engine mode it does nothing.
pub fn give_back() {
    restore();
}

/// Returns the terminal to its normal state. Safe to call more than once.
pub(crate) fn restore() {
    // A copy that panics must not give back its parent's terminal. It must not even wait for the output,
    // which may have been copied while a frame was being written, never to be released.
    #[cfg(unix)]
    if signals::is_forked_copy() {
        return;
    }
    #[cfg(unix)]
    let _leaving = Leaving::announce();
    // The lock waits for a frame that is being written: nothing can be drawn after this.
    let mut out = io::stdout().lock();
    leave(&mut out, OFF);
    #[cfg(unix)]
    {
        signals::give_back_input();
        signals::disengage();
    }
}

/// Unix: gives the terminal back before the program stops, to be set up again by [`resume`]. `false` if
/// the terminal did not take what leaves the screen.
#[cfg(unix)]
pub(crate) fn suspend(ticket: u64) -> bool {
    let _leaving = Leaving::announce();
    let mut out = io::stdout().lock();
    if signals::suspend_ticket_is(ticket) && STATE.load(Ordering::SeqCst) == ACTIVE {
        leave(&mut out, SUSPENDED)
    } else {
        true
    }
}

/// Unix: sets the terminal up again after the program has been stopped. Call it in the foreground.
#[cfg(unix)]
fn resume() -> io::Result<()> {
    let mut out = io::stdout().lock();
    match STATE.load(Ordering::SeqCst) {
        OFF => return Ok(()),
        // Stopped by SIGSTOP, with no warning: we do not know what the shell did meanwhile.
        ACTIVE => {
            leave(&mut out, SUSPENDED);
        }
        _ => {}
    }
    // Forget any raw mode still on record, so that the current modes are the ones saved.
    disable_raw_mode()?;
    signals::save_modes();
    enable_raw_mode()?;
    STATE.store(ACTIVE, Ordering::SeqCst);
    if let Err(e) = enter_screen(&mut out) {
        leave(&mut out, OFF);
        return Err(e);
    }
    if KEYS_WANTED.load(Ordering::SeqCst) {
        push_keyboard_flags();
    }
    enable_reports(MOUSE_WANTED.load(Ordering::SeqCst));
    Ok(())
}

/// Moves to the state `next`, undoing engine mode if it was on. The caller holds the stdout lock.
#[cfg(not(unix))]
fn leave(out: &mut StdoutLock<'_>, next: u8) {
    if STATE.swap(next, Ordering::SeqCst) == ACTIVE {
        // Close a synchronized frame that may have been left open, then reset the colors.
        let _ = out.write_all(SYNC_END);
        let _ = out.write_all(b"\x1b[0m");
        let _ = out.write_all(crate::graphics::take_removal());
        if MOUSE_CAPTURED.swap(false, Ordering::SeqCst) {
            let _ = execute!(out, DisableMouseCapture);
        }
        if KEYS_ENHANCED.swap(false, Ordering::SeqCst) {
            let _ = execute!(out, PopKeyboardEnhancementFlags);
        }
        let _ = execute!(out, DisableFocusChange, Show, LeaveAlternateScreen);
        let _ = disable_raw_mode();
        console::restore_input_mode();
    }
}

/// Moves to the state `next`, undoing engine mode if it was on. The caller holds the stdout lock. `false`
/// if the terminal did not take what leaves the screen, which only happens when there is a limit to the
/// wait: before a stop, or when a signal is ending the program.
#[cfg(unix)]
fn leave(out: &mut StdoutLock<'_>, next: u8) -> bool {
    // Anything the program printed goes first. Before the screen is claimed: if this blocks, the
    // emergency restore can still leave it.
    let _ = out.flush();
    let _abort = signals::AbortElsewhere::hold();
    let _sending = Sending::announce();
    if STATE.swap(next, Ordering::SeqCst) != ACTIVE {
        return true;
    }
    let sent = signals::send_leaving(leaving_sequences(), next == SUSPENDED);
    // In the background of a shell the modes are the shell's.
    if signals::in_foreground() {
        let _ = disable_raw_mode();
    }
    console::restore_input_mode();
    sent
}

/// Unix: what [`leave`] does for when it cannot be used, because of the locks it needs: leaves the
/// screen, unless it is not ours or somebody else is leaving it, and then answers `false`. It takes no
/// locks and no memory, and leaves the terminal modes to the caller.
#[cfg(unix)]
pub(crate) fn leave_in_emergency() -> bool {
    let _abort = signals::AbortElsewhere::hold();
    let _sending = Sending::announce();
    let claimed = STATE.compare_exchange(ACTIVE, OFF, Ordering::SeqCst, Ordering::SeqCst);
    if claimed.is_ok() {
        signals::send_leaving(leaving_sequences(), true);
    }
    claimed.is_ok()
}

/// Unix: the bytes that leave the screen: what crossterm's commands write, and the removal of the pictures.
/// Only for whoever has just taken the state away from [`ACTIVE`]. It takes no locks and no memory.
#[cfg(unix)]
fn leaving_sequences() -> [&'static [u8]; 5] {
    let mouse: &[u8] = if MOUSE_CAPTURED.swap(false, Ordering::SeqCst) {
        b"\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l"
    } else {
        b""
    };
    let keys: &[u8] = if KEYS_ENHANCED.swap(false, Ordering::SeqCst) {
        b"\x1b[<1u"
    } else {
        b""
    };
    // First the end of a string (ST): a picture cut short would otherwise take in what follows. A
    // synchronized frame that may have been left open is closed and the colors reset; then the Kitty
    // pictures, which would stay, are removed; then bracketed paste and focus events off, cursor on,
    // main screen.
    [
        b"\x1b\\\x1b[?2026l\x1b[0m",
        crate::graphics::take_removal(),
        mouse,
        keys,
        b"\x1b[?2004l\x1b[?1004l\x1b[?25h\x1b[?1049l",
    ]
}

/// Has the terminal given back also when the program crashes, on a fault of native code such as a
/// plugin's: nothing else runs then. Without a window open at the time, nothing is done.
pub fn restore_on_crash() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        #[cfg(unix)]
        signals::restore_on_crash();
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Diagnostics::Debug::{
                EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
            };

            /// Answering 0 has Windows go on to end the program as it would have.
            unsafe extern "system" fn on_crash(_crash: *const EXCEPTION_POINTERS) -> i32 {
                restore_and_code_page();
                0
            }

            // SAFETY: the filter has the signature Windows expects and lives as long as the
            // program.
            unsafe { SetUnhandledExceptionFilter(Some(on_crash)) };
        }
    });
}

/// What the console signal handler runs: nothing else will, because the program ends right after it.
fn restore_and_code_page() {
    restore();
    console::restore_output_cp();
}

fn install_panic_hook() {
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // A panic that is going to be caught ends nothing: the screen stays as it is, and the
            // message goes to the log only.
            if te_core::panic::is_contained() {
                tracing::error!("caught a panic: {info}");
                return;
            }
            restore();
            tracing::error!("panic: {info}");
            previous(info);
        }));
    });
}

/// Writer thread: receives frames in order and writes each one to stdout in one go.
fn write_frames(rx: &Receiver<Vec<u8>>) {
    let mut wide = Vec::new();
    for frame in rx {
        // Not even asking for the lock: it is not handed out in order, and taking it again and again
        // could keep a restore waiting.
        #[cfg(unix)]
        if LEAVING.load(Ordering::SeqCst) > 0 {
            FRAME_LOST.store(true, Ordering::SeqCst);
            continue;
        }
        // Held for the whole frame, so `restore` cannot slip in halfway.
        let mut out = io::stdout().lock();
        match STATE.load(Ordering::SeqCst) {
            OFF => break,
            // Dropped: the whole screen is drawn again when it comes back.
            SUSPENDED => continue,
            _ => {}
        }
        if let Err(e) = write_frame(&mut out, &frame, &mut wide) {
            tracing::error!("could not write to the terminal: {e}");
            break;
        }
    }
}

/// `wide` is a scratch buffer that is reused between frames.
fn write_frame(out: &mut StdoutLock<'_>, frame: &[u8], wide: &mut Vec<u16>) -> io::Result<()> {
    out.flush()?;
    // On a Windows console, Rust's stdout converts the text in pieces of a few KB and the terminal may
    // draw between two of them, so the whole frame is handed to the console directly.
    if console::write_whole(frame, wide)? {
        return Ok(());
    }
    write_stream(out, frame)
}

#[cfg(not(unix))]
fn write_stream(out: &mut StdoutLock<'_>, frame: &[u8]) -> io::Result<()> {
    out.write_all(frame)?;
    out.flush()
}

/// In pieces, to be able to stop halfway. What is left on the screen then does not matter: it is about to
/// be cleared or left, and an escape sequence cut short ends at the next one. A slow terminal is waited
/// for between two writes, not inside one (see `signals.rs`), so that the stop is seen at once.
#[cfg(unix)]
fn write_stream(out: &mut StdoutLock<'_>, frame: &[u8]) -> io::Result<()> {
    let own = signals::output();
    let mut waited = false;
    for mut piece in frame.chunks(PIECE) {
        while !piece.is_empty() {
            // Said before looking, so that whoever stops the frames is either seen here or sees the piece.
            WRITING.store(true, Ordering::SeqCst);
            if LEAVING.load(Ordering::SeqCst) > 0 {
                WRITING.store(false, Ordering::SeqCst);
                FRAME_LOST.store(true, Ordering::SeqCst);
                return Ok(());
            }
            let sent = match own {
                Some(fd) => signals::write_some(fd, piece),
                None => out
                    .write_all(piece)
                    .and_then(|()| out.flush())
                    .map(|()| piece.len()),
            };
            WRITING.store(false, Ordering::SeqCst);
            let sent = sent?;
            piece = &piece[sent..];
            if let (0, Some(fd)) = (sent, own) {
                signals::wait_for_room(fd, waited);
                waited = true;
            } else {
                waited = false;
            }
        }
    }
    Ok(())
}

fn convert(ev: CtEvent) -> Option<Event> {
    match ev {
        CtEvent::Key(k) => {
            let mut shift = k.modifiers.contains(KeyModifiers::SHIFT);
            let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
            let mut typed = None;
            let key = match k.code {
                KeyCode::Char(c) => {
                    typed = (!ctrl).then_some(c);
                    Key::Char(te_core::input::lower(c))
                }
                KeyCode::Enter => Key::Enter,
                KeyCode::Esc => Key::Esc,
                KeyCode::Tab => Key::Tab,
                KeyCode::BackTab => {
                    shift = true;
                    Key::Tab
                }
                KeyCode::Backspace => Key::Backspace,
                KeyCode::Up => Key::Up,
                KeyCode::Down => Key::Down,
                KeyCode::Left => Key::Left,
                KeyCode::Right => Key::Right,
                KeyCode::Home => Key::Home,
                KeyCode::End => Key::End,
                KeyCode::PageUp => Key::PageUp,
                KeyCode::PageDown => Key::PageDown,
                KeyCode::Insert => Key::Insert,
                KeyCode::Delete => Key::Delete,
                KeyCode::F(n) => Key::F(n),
                KeyCode::Modifier(m) => modifier(m),
                _ => Key::Other,
            };
            let kind = match k.kind {
                KeyEventKind::Press => KeyKind::Press,
                KeyEventKind::Repeat => KeyKind::Repeat,
                KeyEventKind::Release => KeyKind::Release,
            };
            Some(Event::Key(KeyEvent {
                key,
                ctrl,
                alt: k.modifiers.contains(KeyModifiers::ALT),
                shift,
                kind,
                text: typed.filter(|_| kind != KeyKind::Release),
            }))
        }
        CtEvent::Mouse(m) => {
            use crossterm::event::{MouseButton as Ct, MouseEventKind as Kind};
            let button = |b| match b {
                Ct::Left => MouseButton::Left,
                Ct::Right => MouseButton::Right,
                Ct::Middle => MouseButton::Middle,
            };
            let kind = match m.kind {
                Kind::Down(b) => MouseKind::Down(button(b)),
                Kind::Up(b) => MouseKind::Up(button(b)),
                Kind::Drag(_) | Kind::Moved => MouseKind::Moved,
                Kind::ScrollUp => MouseKind::WheelUp,
                Kind::ScrollDown => MouseKind::WheelDown,
                Kind::ScrollLeft => MouseKind::WheelLeft,
                Kind::ScrollRight => MouseKind::WheelRight,
            };
            Some(Event::Mouse(MouseEvent {
                col: m.column,
                row: m.row,
                kind,
            }))
        }
        CtEvent::Resize(cols, rows) => Some(Event::Resize { cols, rows }),
        CtEvent::FocusGained => Some(Event::FocusGained),
        CtEvent::FocusLost => Some(Event::FocusLost),
        // Terminals send the line breaks of what is pasted as carriage returns.
        CtEvent::Paste(text) => Some(Event::Paste(
            text.replace("\r\n", "\n").replace('\r', "\n").into(),
        )),
    }
}

/// The key of a modifier reported on its own (only with the kitty keyboard protocol).
fn modifier(code: crossterm::event::ModifierKeyCode) -> Key {
    use crossterm::event::ModifierKeyCode as M;
    match code {
        M::LeftShift | M::RightShift => Key::Shift,
        M::LeftControl | M::RightControl => Key::Ctrl,
        M::LeftAlt | M::RightAlt => Key::Alt,
        _ => Key::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, kind: KeyKind) -> Event {
        Event::Key(KeyEvent {
            kind,
            ..KeyEvent::press(key)
        })
    }

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_silent_key_is_released_once_it_stops_repeating() {
        let start = Instant::now();
        for silent in [Key::Enter, Key::Tab, Key::Backspace] {
            let release = Some(key(silent, KeyKind::Release));
            let mut keys = SilentKeys::default();
            keys.note(&key(silent, KeyKind::Press), start);
            assert_eq!(keys.release_due(after(start, 699)), None);
            assert_eq!(keys.release_due(after(start, 700)), release);
            assert_eq!(keys.release_due(after(start, 5000)), None);

            // Without a modifier a repeat looks like a press; with one it says it is a repeat.
            for repeat in [KeyKind::Press, KeyKind::Repeat] {
                keys.note(&key(silent, KeyKind::Press), start);
                keys.note(&key(silent, repeat), after(start, 660));
                assert_eq!(keys.release_due(after(start, 779)), None);
                assert_eq!(keys.next_release(), Some(after(start, 780)));
                assert_eq!(keys.release_due(after(start, 780)), release);
                assert_eq!(keys.next_release(), None);
            }

            // A repeat that comes after its key was let go owes a release as well.
            keys.note(&key(silent, KeyKind::Repeat), start);
            assert_eq!(keys.release_due(after(start, 120)), release);
        }
    }

    #[test]
    fn no_release_is_owed_for_a_key_the_terminal_reports() {
        let now = Instant::now();
        let mut keys = SilentKeys::default();
        keys.note(&key(Key::Char('a'), KeyKind::Press), now);
        assert_eq!(keys.next_release(), None);
        // Nor for one of the silent keys once the terminal does say it was let go.
        keys.note(&key(Key::Enter, KeyKind::Press), now);
        keys.note(&key(Key::Enter, KeyKind::Release), now);
        assert_eq!(keys.next_release(), None);
    }
}
