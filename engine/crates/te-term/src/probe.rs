//! Asking the terminal itself what it can draw: the queries, the answers, and reading them with a time
//! limit (see `docs/decisions/011-real-pictures.md`).
//!
//! The last query is the one every terminal answers (DA1, `CSI c`), and terminals answer in order: once
//! its answer is in, all the others are. So there is no waiting for a query that a terminal ignores.
//!
//! A terminal too slow for our patience still answers, after the program has started: what it says then
//! must not be taken for typing (see [`is_late_reply`]).

use std::collections::VecDeque;
use std::io::{self, Write};
#[cfg(unix)]
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::backend::{Event, Key, KeyEvent};

/// How long to wait for a terminal that says nothing.
const PATIENCE: Duration = Duration::from_millis(2000);
/// Once it has started to answer, the silence that ends the wait for the rest,
const QUIET: Duration = Duration::from_millis(2000);
/// and the longest wait in all.
const LONGEST: Duration = Duration::from_millis(10_000);
/// How long after giving up a late answer is still looked for.
const LATE_FOR: Duration = Duration::from_secs(30);
/// Longest pause between two characters of a late answer. It arrives at once, unlike typing.
const LATE_PAUSE: Duration = Duration::from_millis(500);
/// Most characters of a late answer.
const LATE_MOST: u32 = 128;
/// Most bytes of answers that are read.
const MOST: usize = 64 * 1024;

/// Kitty: would this 1 x 1 picture be accepted? Nothing is shown.
const ASK_KITTY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
/// Name and version of the terminal (XTVERSION), size of a cell and of the text area in pixels, Sixel
/// color registers and largest Sixel picture (XTSMGRAPHICS), and last the attributes (DA1).
const ASK_REST: &[u8] = b"\x1b[>q\x1b[16t\x1b[14t\x1b[?1;1;0S\x1b[?2;1;0S\x1b[c";
/// Wipes the line, in case the terminal printed part of a query instead of understanding it.
const WIPE: &[u8] = b"\r\x1b[K";

/// What a terminal said about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The answer to the last query arrived: what is missing here, the terminal does not have.
    pub complete: bool,
    /// It draws Sixel pictures (attribute 4 of DA1).
    pub sixel: bool,
    /// It takes Kitty pictures.
    pub kitty: bool,
    /// Name and version it gives.
    pub version: Option<String>,
    /// Pixels of a cell: (width, height).
    pub cell: Option<(u16, u16)>,
    /// Pixels of the whole text area: (width, height).
    pub area: Option<(u32, u32)>,
    /// Colors a Sixel picture may use.
    pub colors: Option<u32>,
    /// Largest Sixel picture: (width, height).
    pub largest: Option<(u32, u32)>,
}

impl Answer {
    /// The answers are tmux's own. It reports the Sixel of its build, whatever the terminal attached to
    /// it can draw, and where that one has none it shows a box of `+` instead of the picture.
    pub(crate) fn is_tmux(&self) -> bool {
        self.version
            .as_deref()
            .is_some_and(|v| v.starts_with("tmux"))
    }
}

/// The text of the queries. `kitty` adds the Kitty one, which a few old terminals would print.
pub fn queries(kitty: bool) -> Vec<u8> {
    let mut out = vec![b'\r'];
    if kitty {
        out.extend_from_slice(ASK_KITTY);
    }
    out.extend_from_slice(ASK_REST);
    out.extend_from_slice(WIPE);
    out
}

/// Numbers separated by semicolons; `None` if any part is not one.
fn numbers(text: &str) -> Option<Vec<u32>> {
    text.split(';').map(|p| p.parse().ok()).collect()
}

/// Like [`numbers`], where a part left empty is a 0, as control sequences allow: Kitty answers DA1 with
/// `62;`. `None` if every part is empty.
fn attributes(text: &str) -> Option<Vec<u32>> {
    if text.bytes().all(|c| c == b';') {
        return None;
    }
    text.split(';')
        .map(|p| {
            if p.is_empty() {
                Some(0)
            } else {
                p.parse().ok()
            }
        })
        .collect()
}

/// Reads the answers in `bytes`. Anything else, such as keys typed meanwhile, is skipped.
pub fn parse(bytes: &[u8]) -> Answer {
    read(bytes).0
}

/// The answers in `bytes`, and what is not part of one: the keys typed meanwhile, as the terminal sends
/// them.
fn read(bytes: &[u8]) -> (Answer, Vec<u8>) {
    let mut answer = Answer::default();
    let mut typed = Vec::new();
    let mut rest = bytes;
    while let Some(at) = rest.iter().position(|&c| c == 0x1b) {
        typed.extend_from_slice(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.first() {
            // A control sequence: parameters, then a final character.
            Some(b'[') => {
                let body = &rest[1..];
                // F1 to F5 on the Linux console: a second bracket, then A to E.
                if let [b'[', key @ b'A'..=b'E', ..] = *body {
                    typed.extend_from_slice(&[0x1b, b'[', b'[', key]);
                    rest = &body[2..];
                    continue;
                }
                let Some(end) = body.iter().position(|c| (0x40..=0x7e).contains(c)) else {
                    rest = &[];
                    break;
                };
                // Without parameters and ending in A to D, it is an arrow key.
                if end == 0 && (b'A'..=b'D').contains(&body[0]) {
                    typed.extend_from_slice(&[0x1b, b'[', body[0]]);
                } else if let Ok(parameters) = std::str::from_utf8(&body[..end]) {
                    control(&mut answer, parameters, body[end]);
                }
                rest = &body[end + 1..];
            }
            // A string (DCS or APC), up to its terminator.
            Some(&kind @ (b'P' | b'_')) => {
                let body = &rest[1..];
                let Some(end) = body.windows(2).position(|w| w == b"\x1b\\") else {
                    // Still arriving, which is not typing, or Alt plus a key typed meanwhile.
                    if matches!(body.first(), None | Some(b'>' | b'G')) {
                        rest = &[];
                        break;
                    }
                    rest = body;
                    continue;
                };
                let text = String::from_utf8_lossy(&body[..end]);
                if kind == b'_' {
                    if text.starts_with("Gi=31") && text.ends_with(";OK") {
                        answer.kitty = true;
                    }
                } else if let Some(version) = text.strip_prefix(">|") {
                    let clean: String = version.chars().filter(|c| !c.is_control()).collect();
                    answer.version = Some(clean.chars().take(64).collect());
                }
                rest = &body[end + 2..];
            }
            // At the very end it may be the start of an answer cut short, if there have been others.
            None if answer != Answer::default() => {}
            // The Esc key, alone or before something else.
            _ => typed.push(0x1b),
        }
    }
    typed.extend_from_slice(rest);
    (answer, typed)
}

/// The keys that `typed` stands for. What is not a key known here is left out.
fn keys(typed: &[u8]) -> Vec<KeyEvent> {
    let mut out = Vec::new();
    let mut rest = typed;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte != 0x1b {
            out.extend(plain_key(byte));
            continue;
        }
        // Only an ESC on its own is the Esc key: with something after it, it is a key that begins so.
        let (key, used) = match *after {
            [b'[', b'[', f @ b'A'..=b'E', ..] => (Some(KeyEvent::press(Key::F(f - b'A' + 1))), 3),
            [b'[', arrow @ b'A'..=b'D', ..] => (cursor_key(arrow), 2),
            // SS3: F1 to F4, and the arrows, Home and End of a terminal left in application mode.
            [b'O', f @ b'P'..=b'S', ..] => (Some(KeyEvent::press(Key::F(f - b'P' + 1))), 2),
            [b'O', last @ (b'A'..=b'D' | b'F' | b'H'), ..] => (cursor_key(last), 2),
            // The others of the keypad.
            [b'O', b'M' | b'X' | b'j'..=b'y', ..] => (None, 2),
            // Alt and a key.
            [next @ (b'\r' | b'\t' | 0x08 | 0x20..=0x7f), ..] => {
                let alt = plain_key(next).map(|key| KeyEvent { alt: true, ..key });
                (alt, 1)
            }
            _ => (Some(KeyEvent::press(Key::Esc)), 0),
        };
        out.extend(key);
        rest = &after[used..];
    }
    out
}

/// The arrow, Home or End that the last character of its sequence stands for.
fn cursor_key(last: u8) -> Option<KeyEvent> {
    let key = match last {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        _ => return None,
    };
    Some(KeyEvent::press(key))
}

/// The key of a byte that is one on its own.
fn plain_key(byte: u8) -> Option<KeyEvent> {
    let key = match byte {
        0x03 => {
            return Some(KeyEvent {
                ctrl: true,
                text: None,
                ..KeyEvent::press(Key::Char('c'))
            });
        }
        b'\r' => Key::Enter,
        b'\t' => Key::Tab,
        0x08 | 0x7f => Key::Backspace,
        0x20..=0x7e => {
            let typed = char::from(byte);
            return Some(KeyEvent {
                shift: typed.is_ascii_uppercase(),
                text: Some(typed),
                ..KeyEvent::press(Key::Char(typed.to_ascii_lowercase()))
            });
        }
        _ => return None,
    };
    Some(KeyEvent::press(key))
}

/// Keys typed while the terminal was being asked, not yet given to the program.
fn pending() -> std::sync::MutexGuard<'static, VecDeque<KeyEvent>> {
    static PENDING: Mutex<VecDeque<KeyEvent>> = Mutex::new(VecDeque::new());
    PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The next key typed while the terminal was being asked: those keys were read with the answers.
pub(crate) fn take_typed() -> Option<Event> {
    pending().pop_front().map(Event::Key)
}

/// `true` if Ctrl+C was pressed while the terminal was being asked, which ends the wait: a program that
/// has not started yet need not.
pub fn interrupted() -> bool {
    pending().iter().any(KeyEvent::is_ctrl_c)
}

fn control(answer: &mut Answer, parameters: &str, last: u8) {
    let private = parameters.strip_prefix('?');
    let side = |v: u32| u16::try_from(v).ok();
    match (last, private) {
        // DA1: the class of terminal first, then what it has.
        (b'c', Some(list)) => {
            if let Some(list) = attributes(list) {
                answer.complete = true;
                answer.sixel = list.iter().skip(1).any(|&a| a == 4);
            }
        }
        (b't', None) => match numbers(parameters).as_deref() {
            Some(&[6, height, width]) => {
                answer.cell = side(width).zip(side(height));
            }
            Some(&[4, height, width]) => answer.area = Some((width, height)),
            _ => {}
        },
        (b'S', Some(list)) => match numbers(list).as_deref() {
            Some(&[1, 0, colors]) => answer.colors = Some(colors),
            Some(&[2, 0, width, height]) => answer.largest = Some((width, height)),
            _ => {}
        },
        _ => {}
    }
}

/// Asks the terminal, once in the life of the program: later calls give the first result. `None` if
/// there is no terminal to ask (input or output redirected, or the program in the background).
///
/// `kitty` is whether to ask about Kitty pictures too.
pub fn ask_once(kitty: bool) -> Option<&'static Answer> {
    static ANSWER: OnceLock<Option<Answer>> = OnceLock::new();
    ANSWER
        .get_or_init(|| match ask(&queries(kitty)) {
            Ok(Some(bytes)) => {
                let (answer, typed) = read(&bytes);
                pending().extend(keys(&typed));
                tracing::info!("the terminal answered: {answer:?}");
                if !answer.complete {
                    late().arm(Instant::now());
                }
                Some(answer)
            }
            Ok(None) => None,
            Err(e) => {
                tracing::warn!("could not ask the terminal what it can draw: {e}");
                None
            }
        })
        .as_ref()
}

/// Writes the queries to standard output.
#[cfg(any(unix, windows))]
fn send(queries: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(queries)?;
    out.flush()
}

/// What has been read while waiting for the answers, and until when to go on.
struct Waiting {
    start: Instant,
    /// When the last bytes arrived.
    latest: Instant,
    received: Vec<u8>,
}

impl Waiting {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            latest: now,
            received: Vec::new(),
        }
    }

    fn add(&mut self, bytes: &[u8], now: Instant) {
        self.received.extend_from_slice(bytes);
        self.latest = now;
    }

    /// How long to wait for more; `None` once there is nothing left to wait for.
    fn left(&self, now: Instant) -> Option<Duration> {
        // Ctrl+C ends everything. No answer has that byte.
        let stopped = self.received.contains(&0x03);
        if stopped || parse(&self.received).complete || self.received.len() >= MOST {
            return None;
        }
        // A terminal that has begun to answer is waited for as long as it keeps talking.
        let until = if self.received.contains(&0x1b) {
            (self.latest + QUIET).min(self.start + LONGEST)
        } else {
            self.start + PATIENCE
        };
        Some(until.saturating_duration_since(now)).filter(|left| !left.is_zero())
    }
}

/// The strings of an answer that comes after we stopped waiting, recognized among the events of the
/// input. The version (`ESC P ... ESC \`) and the Kitty answer (`ESC _ ... ESC \`) arrive as Alt+P or
/// Alt+_, their characters, and Alt+\; the input reader knows the other answers and drops them.
#[derive(Debug, Default)]
struct LateReplies {
    /// Until when to look.
    until: Option<Instant>,
    /// Inside a string: when its last character came, and how many have.
    inside: Option<(Instant, u32)>,
}

impl LateReplies {
    fn arm(&mut self, now: Instant) {
        self.until = Some(now + LATE_FOR);
    }

    /// `true` if this key is part of an answer and not typing.
    fn swallows(&mut self, key: &KeyEvent, now: Instant) -> bool {
        if self.until.is_none_or(|until| now > until) || key.ctrl {
            self.inside = None;
            return false;
        }
        let dcs = key.shift && key.key == Key::Char('p');
        if key.alt && (dcs || key.key == Key::Char('_')) {
            self.inside = Some((now, 0));
            return true;
        }
        match self.inside {
            Some((last, count)) if now - last <= LATE_PAUSE && count < LATE_MOST => {
                // Neither string has a backslash of its own.
                self.inside = (key.key != Key::Char('\\')).then_some((now, count + 1));
                true
            }
            _ => {
                self.inside = None;
                false
            }
        }
    }
}

fn late() -> std::sync::MutexGuard<'static, LateReplies> {
    static LATE: Mutex<LateReplies> = Mutex::new(LateReplies {
        until: None,
        inside: None,
    });
    LATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `true` if the event is part of an answer that arrived too late to be read as one. Only after a
/// question that was not answered in time.
pub(crate) fn is_late_reply(event: &Event) -> bool {
    matches!(event, Event::Key(key) if late().swallows(key, Instant::now()))
}

/// The signal that arrived while the terminal was being asked, or 0.
#[cfg(unix)]
static CAUGHT: AtomicI32 = AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn note_signal(signal: libc::c_int) {
    CAUGHT.store(signal, Ordering::SeqCst);
}

/// Holds back the signals that would end the program and leave the terminal without echo. When dropped,
/// it lets them be as before and raises the one that came. A signal that the program ignores or handles
/// is not touched.
#[cfg(unix)]
pub(crate) struct HeldSignals(Vec<(libc::c_int, libc::sigaction)>);

#[cfg(unix)]
impl HeldSignals {
    pub(crate) fn hold() -> Self {
        let mut held = Vec::new();
        for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM] {
            // SAFETY: the structures are plain data and valid where pointed to; the handler only stores
            // into an atomic, which may be done at any point.
            unsafe {
                let mut before: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(signal, std::ptr::null(), &mut before) != 0
                    || before.sa_sigaction != libc::SIG_DFL
                {
                    continue;
                }
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = note_signal as extern "C" fn(libc::c_int) as usize;
                libc::sigemptyset(&mut action.sa_mask);
                if libc::sigaction(signal, &action, std::ptr::null_mut()) == 0 {
                    held.push((signal, before));
                }
            }
        }
        Self(held)
    }
}

#[cfg(unix)]
impl Drop for HeldSignals {
    fn drop(&mut self) {
        for (signal, before) in &self.0 {
            // SAFETY: the action is the one that was in place.
            unsafe { libc::sigaction(*signal, before, std::ptr::null_mut()) };
        }
        let caught = CAUGHT.swap(0, Ordering::SeqCst);
        if caught != 0 {
            // SAFETY: no pointers involved.
            unsafe { libc::raise(caught) };
        }
    }
}

/// Whether one of the signals that [`HeldSignals`] holds back has come.
#[cfg(unix)]
pub(crate) fn caught_signal() -> bool {
    CAUGHT.load(Ordering::SeqCst) != 0
}

/// Raw mode for as long as it lives, unless it was already on.
#[cfg(unix)]
struct RawMode;

#[cfg(unix)]
impl Drop for RawMode {
    fn drop(&mut self) {
        if let Err(e) = crossterm::terminal::disable_raw_mode() {
            tracing::warn!("could not give the terminal its modes back: {e}");
        }
    }
}

#[cfg(unix)]
fn ask(queries: &[u8]) -> io::Result<Option<Vec<u8>>> {
    use crossterm::terminal::{enable_raw_mode, is_raw_mode_enabled};

    // SAFETY: functions without pointers; a descriptor that is not a terminal gives an answer too.
    let at_a_terminal = unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 };
    // In the background, reading the terminal or changing its mode would stop the program.
    // SAFETY: as above.
    if !at_a_terminal || unsafe { libc::tcgetpgrp(0) != libc::getpgrp() } {
        return Ok(None);
    }
    // Without echo and line editing, or the answers would show on screen and wait for Enter. Whoever
    // turned raw mode on before looks after the terminal; otherwise it is done here. The order matters:
    // the modes are given back before a held signal is let through.
    let _held;
    let _raw;
    if !is_raw_mode_enabled()? {
        _held = HeldSignals::hold();
        enable_raw_mode()?;
        _raw = RawMode;
    }
    send(queries).and_then(|()| read_answers()).map(Some)
}

/// Reads until the last answer is in or time runs out.
#[cfg(unix)]
fn read_answers() -> io::Result<Vec<u8>> {
    let mut waiting = Waiting::new(Instant::now());
    while let Some(left) = waiting.left(Instant::now()) {
        if CAUGHT.load(Ordering::SeqCst) != 0 {
            break;
        }
        // In short turns: a signal that another thread takes does not wake this one.
        let left = left.min(Duration::from_millis(50));
        let mut poll = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let wait = i32::try_from(left.as_millis().max(1)).unwrap_or(i32::MAX);
        // SAFETY: one valid entry is passed, as the count says.
        let ready = unsafe { libc::poll(&mut poll, 1, wait) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if ready == 0 {
            continue;
        }
        let mut chunk = [0u8; 1024];
        // SAFETY: the buffer has room for the length passed.
        let read = unsafe { libc::read(0, chunk.as_mut_ptr().cast(), chunk.len()) };
        match usize::try_from(read) {
            Ok(0) => break,
            Ok(n) => waiting.add(&chunk[..n], Instant::now()),
            Err(_) => {
                let error = io::Error::last_os_error();
                if !matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) {
                    return Err(error);
                }
            }
        }
    }
    if !parse(&waiting.received).complete {
        // Whatever is half way in must not be taken for typing later.
        // SAFETY: no pointers involved.
        unsafe { libc::tcflush(0, libc::TCIFLUSH) };
    }
    Ok(waiting.received)
}

/// The console is put in its virtual terminal mode for the time of the question, so that the answers
/// arrive as the characters the terminal sends.
#[cfg(windows)]
fn ask(queries: &[u8]) -> io::Result<Option<Vec<u8>>> {
    use windows_sys::Win32::System::Console::{
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        FlushConsoleInputBuffer, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        SetConsoleMode,
    };

    // SAFETY: no pointers involved; an invalid handle is rejected by the next calls.
    let (input, output) = unsafe {
        (
            GetStdHandle(STD_INPUT_HANDLE),
            GetStdHandle(STD_OUTPUT_HANDLE),
        )
    };
    let (mut input_mode, mut output_mode) = (0, 0);
    // SAFETY: both modes are valid places for the results.
    let consoles = unsafe {
        GetConsoleMode(input, &mut input_mode) != 0 && GetConsoleMode(output, &mut output_mode) != 0
    };
    if !consoles {
        return Ok(None);
    }
    let wanted = output_mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
    // Without the extended flags, so that quick edit stays as the user has it.
    // SAFETY: valid console handles; the modes are restored below.
    let set = unsafe {
        SetConsoleMode(output, wanted) != 0
            && SetConsoleMode(input, ENABLE_VIRTUAL_TERMINAL_INPUT) != 0
    };
    // A console too old for virtual terminal sequences has no pictures either.
    let result = if set {
        send(queries).and_then(|()| read_answers(input)).map(Some)
    } else {
        Ok(None)
    };
    if !matches!(&result, Ok(Some(bytes)) if parse(bytes).complete) {
        // SAFETY: valid console handle.
        unsafe { FlushConsoleInputBuffer(input) };
    }
    // SAFETY: the modes were read from these consoles.
    unsafe {
        SetConsoleMode(input, input_mode);
        SetConsoleMode(output, output_mode);
    }
    result
}

#[cfg(windows)]
fn read_answers(input: windows_sys::Win32::Foundation::HANDLE) -> io::Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Console::{INPUT_RECORD, KEY_EVENT, ReadConsoleInputW};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    let mut waiting = Waiting::new(Instant::now());
    while let Some(left) = waiting.left(Instant::now()) {
        let wait = u32::try_from(left.as_millis().max(1)).unwrap_or(u32::MAX - 1);
        // SAFETY: waiting on a valid handle.
        match unsafe { WaitForSingleObject(input, wait) } {
            WAIT_OBJECT_0 => {}
            WAIT_FAILED => return Err(io::Error::last_os_error()),
            _ => continue,
        }
        // SAFETY: the record is plain data.
        let mut records: [INPUT_RECORD; 64] = unsafe { std::mem::zeroed() };
        let mut read = 0;
        // SAFETY: the buffer holds as many records as the length passed, and `read` is valid. The handle
        // is signaled, so there is a record and the call does not block.
        let ok = unsafe {
            ReadConsoleInputW(input, records.as_mut_ptr(), records.len() as u32, &mut read)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut chunk = Vec::new();
        for record in records.iter().take(read as usize) {
            if u32::from(record.EventType) != KEY_EVENT {
                continue;
            }
            // SAFETY: the event type says which member of the union was written.
            let key = unsafe { record.Event.KeyEvent };
            // SAFETY: both members of the character union are plain integers.
            let unit = unsafe { key.uChar.UnicodeChar };
            // The answers are plain ASCII.
            if key.bKeyDown != 0 && (1..128).contains(&unit) {
                chunk.push(unit as u8);
            }
        }
        // Releases of keys and other events say nothing: they do not count as the terminal talking.
        if !chunk.is_empty() {
            waiting.add(&chunk, Instant::now());
        }
    }
    Ok(waiting.received)
}

#[cfg(not(any(unix, windows)))]
fn ask(_queries: &[u8]) -> io::Result<Option<Vec<u8>>> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_terminal_answers() {
        let answer = parse(b"\x1b[6;20;10t\x1b[4;600;1200t\x1b[?61;4;6;7;14;21;22;23;24;28;32;42c");
        assert!(answer.complete && answer.sixel && !answer.kitty);
        assert_eq!(answer.cell, Some((10, 20)));
        assert_eq!(answer.area, Some((1200, 600)));
    }

    #[test]
    fn kitty_answers() {
        let answer = parse(
            b"\x1b_Gi=31;OK\x1b\\\x1bP>|kitty(0.32.2)\x1b\\\x1b[6;18;9t\x1b[?62;c\x1b[?62;52;c",
        );
        assert!(answer.complete && answer.kitty && !answer.sixel);
        assert_eq!(answer.version.as_deref(), Some("kitty(0.32.2)"));
        assert_eq!(answer.cell, Some((9, 18)));
    }

    #[test]
    fn the_attributes_of_a_real_kitty_end_with_an_empty_one() {
        // Captured from kitty 0.32.2.
        let answer = parse(
            b"\x1b_Gi=31;OK\x1b\\\x1bP>|kitty(0.32.2)\x1b\\\x1b[6;18;9t\x1b[4;396;639t\x1b[?62;c",
        );
        assert!(answer.complete && answer.kitty && !answer.sixel);
        assert_eq!(answer.area, Some((639, 396)));
        assert!(!parse(b"\x1b[?;c").complete);
    }

    #[test]
    fn xterm_answers() {
        let answer = parse(
            b"\x1bP>|XTerm(390)\x1b\\\x1b[?1;0;256S\x1b[?2;0;1000;1000S\x1b[?63;1;2;4;6;9;15;16;22c",
        );
        assert!(answer.complete && answer.sixel);
        assert_eq!(answer.colors, Some(256));
        assert_eq!(answer.largest, Some((1000, 1000)));
    }

    #[test]
    fn a_vt100_has_nothing_and_its_class_is_not_an_attribute() {
        for reply in [&b"\x1b[?1;0c"[..], b"\x1b[?1;2c", b"\x1b[?4c", b"\x1b[?6c"] {
            let answer = parse(reply);
            assert!(answer.complete, "{reply:?}");
            assert!(!answer.sixel && !answer.kitty);
        }
    }

    #[test]
    fn errors_typing_and_half_answers_are_not_taken_for_yes() {
        assert_eq!(parse(b""), Answer::default());
        assert_eq!(parse(b"hello\x03\r\n"), Answer::default());
        // A terminal that refuses the Kitty question.
        assert!(!parse(b"\x1b_Gi=31;ENOTSUP:no\x1b\\\x1b[?62c").kitty);
        // Arrow keys, a failed XTSMGRAPHICS, rubbish.
        let answer = parse(b"\x1b[A\x1b[?1;3;0S\x1b[?2;1S\x1b[6;0t\x1b[6;x;yt\x1b[?c\x1bq\x1b");
        assert_eq!(answer, Answer::default());
        // Cut at every point, a whole answer never says more than the whole of it.
        let full = b"\x1b_Gi=31;OK\x1b\\\x1bP>|x\x1b\\\x1b[6;20;10t\x1b[?62;4c";
        for cut in 0..full.len() {
            let part = parse(&full[..cut]);
            assert!(!part.complete, "{cut}");
        }
        assert!(parse(full).complete);
        // Alt plus P or _ typed before the answers does not hide them.
        let answer = parse(b"\x1b_\x1bPxy\x1b[?62;4c");
        assert!(answer.complete && answer.sixel);
    }

    #[test]
    fn keys_typed_while_asking_are_kept() {
        let pressed = |bytes: &[u8]| -> Vec<(Key, bool)> {
            keys(&read(bytes).1)
                .into_iter()
                .map(|k| (k.key, k.ctrl))
                .collect()
        };
        let plain = |key| (key, false);
        assert_eq!(
            pressed(b"q\x1b[6;20;10tQ\x1b[A\r\x1b[?62;4c\x03"),
            [
                plain(Key::Char('q')),
                plain(Key::Char('q')),
                plain(Key::Up),
                plain(Key::Enter),
                (Key::Char('c'), true)
            ]
        );
        assert_eq!(pressed(b"\x1b"), [plain(Key::Esc)]);
        assert_eq!(pressed(b"\x1b\x1b[?62c"), [plain(Key::Esc)]);
        // An answer and nothing else, whole or cut anywhere, types nothing.
        let full = b"\x1b_Gi=31;OK\x1b\\\x1bP>|x\x1b\\\x1b[6;20;10t\x1b[?1;0;256S\x1b[?62;4c";
        for cut in 0..=full.len() {
            let typed = keys(&read(&full[..cut]).1);
            // But for a lone ESC with no answer before it, which is the Esc key as far as anyone can tell.
            assert!(cut == 1 || typed.is_empty(), "{cut}: {typed:?}");
        }
        // Ctrl+C ends the wait at once.
        let start = Instant::now();
        let mut waiting = Waiting::new(start);
        waiting.add(b"\x03", start);
        assert_eq!(waiting.left(start), None);
    }

    #[test]
    fn keys_that_begin_with_esc_are_not_the_esc_key() {
        let pressed = |bytes: &[u8]| -> Vec<(Key, bool)> {
            keys(&read(bytes).1)
                .into_iter()
                .map(|k| (k.key, k.alt))
                .collect()
        };
        let plain = |key| (key, false);
        for (bytes, key) in [
            (&b"\x1bOP"[..], Key::F(1)),
            (b"\x1bOQ", Key::F(2)),
            (b"\x1bOR", Key::F(3)),
            (b"\x1bOS", Key::F(4)),
            (b"\x1bOA", Key::Up),
            (b"\x1bOD", Key::Left),
            (b"\x1bOH", Key::Home),
            (b"\x1bOF", Key::End),
            // The Linux console.
            (b"\x1b[[A", Key::F(1)),
            (b"\x1b[[E", Key::F(5)),
        ] {
            // Before the answers and in the middle of them.
            let mut all = bytes.to_vec();
            all.extend_from_slice(b"\x1b[6;20;10t");
            all.extend_from_slice(bytes);
            all.extend_from_slice(b"\x1b[?62;4c");
            assert_eq!(pressed(&all), [plain(key), plain(key)], "{bytes:?}");
        }
        // Keys that are not known here are dropped, whole.
        assert_eq!(pressed(b"\x1bOM\x1bOp\x1b[15~\x1b[1;5A\x1b[?62c"), []);
        assert_eq!(pressed(b"\x1bx\x1b[?62c"), [(Key::Char('x'), true)]);
        assert_eq!(pressed(b"\x1bO\x1b[?62c"), [(Key::Char('o'), true)]);
        assert_eq!(pressed(b"\x1b\r\x1b[?62c"), [(Key::Enter, true)]);
        assert_eq!(
            pressed(b"\x1b\x1b\x1b[?62c"),
            [plain(Key::Esc), plain(Key::Esc)]
        );
    }

    #[test]
    fn a_terminal_that_keeps_talking_is_waited_for() {
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        let silent = Waiting::new(start);
        assert_eq!(
            silent.left(ms(500)),
            Some(PATIENCE - Duration::from_millis(500))
        );
        assert_eq!(silent.left(ms(2000)), None);
        // A character every 50 ms, longer than the patience: waited for to the last one.
        let reply =
            b"\x1bP>|XTerm(390)\x1b\\\x1b[6;20;10t\x1b[4;600;1200t\x1b[?63;1;2;4;6;9;15;16;22c";
        let mut slow = Waiting::new(start);
        let mut now = 1900;
        for byte in reply {
            assert!(slow.left(ms(now)).is_some(), "gave up at {now} ms");
            slow.add(&[*byte], ms(now));
            now += 50;
        }
        assert!(now > 5000 && slow.left(ms(now)).is_none());
        assert!(parse(&slow.received).complete);
        // In two halves, far apart.
        let mut split = Waiting::new(start);
        split.add(&reply[..20], ms(900));
        assert!(split.left(ms(2700)).is_some());
        assert!(split.left(ms(2900)).is_none());
        // Never endless.
        let mut endless = Waiting::new(start);
        for n in 0..20 {
            endless.add(b"\x1b[A", ms(n * 1000));
        }
        assert_eq!(endless.left(start + LONGEST), None);
    }

    /// The events crossterm makes of `ESC` and a character, and of a character.
    fn key(c: char, alt: bool) -> KeyEvent {
        KeyEvent {
            alt,
            shift: c.is_uppercase(),
            ..KeyEvent::press(Key::Char(c.to_ascii_lowercase()))
        }
    }

    #[test]
    fn late_answers_are_not_typing() {
        let start = Instant::now();
        let mut late = LateReplies::default();
        // Nothing was asked, or it was answered: every key counts.
        assert!(!late.swallows(&key('P', true), start));
        assert!(!late.swallows(&key('4', false), start));
        late.arm(start);
        for (first, text) in [('P', ">|XTerm(390)"), ('_', "Gi=31;OK")] {
            assert!(late.swallows(&key(first, true), start));
            for c in text.chars() {
                assert!(late.swallows(&key(c, false), start), "{c}");
            }
            assert!(late.swallows(&key('\\', true), start));
            assert!(!late.swallows(&key('4', false), start), "after {first}");
        }
        // Ordinary typing, a string cut short, Ctrl+C, and long after.
        assert!(!late.swallows(&key('q', false), start));
        assert!(!late.swallows(&key('p', true), start));
        assert!(late.swallows(&key('_', true), start));
        assert!(!late.swallows(&key('q', false), start + Duration::from_secs(2)));
        assert!(late.swallows(&key('_', true), start));
        let ctrl_c = KeyEvent {
            ctrl: true,
            ..key('c', false)
        };
        assert!(!late.swallows(&ctrl_c, start));
        assert!(!late.swallows(&key('P', true), start + LATE_FOR * 2));
    }

    #[test]
    fn the_queries_end_with_the_one_everyone_answers() {
        let with = queries(true);
        let without = queries(false);
        assert!(with.len() > without.len());
        for q in [with, without] {
            assert!(q.ends_with(b"\x1b[c\r\x1b[K"));
        }
    }
}
