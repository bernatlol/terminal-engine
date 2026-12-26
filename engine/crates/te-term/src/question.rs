//! A question of the engine on the terminal that a program has been writing to, as for a permission.
//!
//! The program is not to be trusted with the answer, and it had the terminal just before. So two
//! things must hold whatever it wrote and whatever it had the user type:
//!
//! - **The question shows.** What the program may have left on is ended or put back: a sequence cut
//!   short, output sent to a printer, VT52 or Tektronix graphics, synchronized output,
//!   attributes, character sets, colors of the palette and default colors, margins, another page or
//!   the status line, pictures. The screen is scrolled away, not erased, so that what was on it can
//!   still be read above, the question is written in colors of its own, and it is written again
//!   just before it takes an answer.
//! - **Only what is typed with the question on the screen answers it.** Outside Windows the terminal
//!   is first asked where its cursor is, at two places picked for this question, and nothing counts
//!   until it has replied, which it does after it has read the question. A reply to something the
//!   program asked is not that one. Then the keyboard has to be left alone for a second. What was
//!   typed until then is thrown away. Where that cannot be done the question is not asked.

use std::io::{self, Write};
use std::time::Duration;

/// What came of a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked<T> {
    /// What the user answered.
    Answered(T),
    /// Ctrl+C, typed or sent.
    Interrupted,
    /// The input ended.
    Closed,
}

/// How long the keyboard has to be left alone before an answer is listened to.
const PAUSE: Duration = Duration::from_secs(1);
/// How often Ctrl+C is looked for.
const TURN: Duration = Duration::from_millis(50);

/// Ends what a program may have left half written and puts back what it may have changed that could
/// hide a question or change what is typed. A terminal ignores what it does not know, and what it
/// may print of it is scrolled away afterwards.
const RESET: &str = concat!(
    // A sequence or a string left open would take the question in: CAN aborts it and ST ends it.
    // Then out of the modes in which the rest would not be read or shown: output sent to a
    // printer (xterm and urxvt have it) and VT52. In the Tektronix window of xterm the screen is
    // cleared and text is written again, so that the question shows in that window.
    "\x18\x1b\\\x1b\x0c\x1f\x1b[4i\x1b<",
    // Synchronized output shows nothing until it is ended, in either of its forms.
    "\x1b[?2026l\x1bP=2s\x1b\\",
    // Keys as keys: the keyboard protocol of kitty and that of xterm off, no bracketed paste, no
    // reports of mouse, size or color scheme, the keyboard not locked.
    "\x1b[=0u\x1b[>4;0m\x1b[?2004l\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l",
    "\x1b[?1015l\x1b[?1006l\x1b[?2031l\x1b[?2048l\x1b[2l",
    // Soft reset: attributes, character sets, margins, cursor, insert mode.
    "\x1b[!p",
    // What that leaves in some terminals: the status line or another page as the one written to,
    // side margins, the origin, a scrolling region, no wrapping, insert mode, reverse video, and
    // another character set.
    "\x1b[0$}\x1b[?64h\x1b[1 P\x1b[?69l\x1b[?6l\x1b[r\x1b[?7h\x1b[4l\x1b[?5l\x1b(B\x0f",
    // The user's colors: palette, special colors, text, background, cursor and selection, and the
    // palette of the Linux console.
    "\x1b]104\x1b\\\x1b]105\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\\x1b]117\x1b\\",
    "\x1b]119\x1b\\\x1b]R\x1b\\",
    // The pictures of kitty, which lie over the text.
    "\x1b_Ga=d,d=A,q=2\x1b\\",
    "\x1b[0m\x1b[?25h",
);
/// No win32 input and no reports of focus. Not on Windows: there the console asks the terminal for
/// both itself, and input is read from the console, which they do not change.
const RESET_INPUT: &str = if cfg!(windows) {
    ""
} else {
    "\x1b[?9001l\x1b[?1004l"
};
/// White on black, whatever the default colors are. Said again as direct colors, which no palette
/// changes, for a terminal that does not put its palette back. There is no 0 among their numbers,
/// so a terminal that reads them one by one is not reset by them.
const COLORS: &str = "\x1b[0;1;37;40;38;2;255;255;255;48;2;1;1;1m";
const PLAIN: &str = "\x1b[0m";

/// What is written before the first wait: the reset, the screen scrolled away and the question.
/// Without escape sequences (an old console of Windows) only the scrolling and the text.
fn opening(question: &str, rows: u16, sequences: bool) -> String {
    let scroll = "\r\n".repeat(usize::from(rows));
    let mut out = String::new();
    if sequences {
        out.push_str(RESET);
        out.push_str(RESET_INPUT);
        // From the last row, each line feed scrolls one row away.
        out.push_str("\x1b[999;1H");
        out.push_str(&scroll);
        out.push_str("\x1b[H\x1b[J");
    } else {
        out.push_str(&scroll);
    }
    lines(&mut out, question, sequences);
    out
}

/// The reset and the question once more, where it already is: what reached the terminal after it
/// was first written, as through a pipe that another program empties, is gone.
fn again(question: &str) -> String {
    // Erased from the second column: from the first one, some terminals keep a copy of the screen.
    let mut out = format!("{RESET}{RESET_INPUT}\x1b[1;2H\x1b[J\r");
    lines(&mut out, question, true);
    out
}

fn lines(out: &mut String, question: &str, sequences: bool) {
    for line in question.split('\n') {
        if sequences {
            out.push_str(&format!("{COLORS}{line}{PLAIN}\r\n"));
        } else {
            out.push_str(&format!("{line}\r\n"));
        }
    }
}

fn write(text: &str) -> io::Result<()> {
    let mut err = io::stderr();
    err.write_all(text.as_bytes())?;
    err.flush()
}

/// Asks `question` on the terminal of standard input and error, and then `prompt` until `parse`
/// takes a line that is typed. `interrupted` says whether Ctrl+C was sent since it was last asked.
///
/// An error is a terminal where this cannot be done safely, such as one that gives the program a
/// pipe: nothing has been asked then.
pub fn ask<T>(
    question: &str,
    prompt: &str,
    parse: impl Fn(&str) -> Option<T>,
    interrupted: &dyn Fn() -> bool,
) -> io::Result<Asked<T>> {
    // What the program printed comes before the question, not over it.
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    let mut terminal = sys::Terminal::open(interrupted)?;
    write(&opening(question, terminal.rows(), terminal.sequences()))?;
    loop {
        match terminal.settle()? {
            Asked::Answered(()) => {}
            Asked::Interrupted => return Ok(Asked::Interrupted),
            Asked::Closed => return Ok(Asked::Closed),
        }
        if terminal.sequences() {
            write(&format!("{}{COLORS}{prompt}", again(question)))?;
        } else {
            write(prompt)?;
        }
        let line = terminal.line()?;
        if terminal.sequences() {
            write(PLAIN)?;
        }
        match line {
            Asked::Answered(line) => {
                if let Some(answer) = parse(&line) {
                    return Ok(Asked::Answered(answer));
                }
            }
            Asked::Interrupted => return Ok(Asked::Interrupted),
            Asked::Closed => return Ok(Asked::Closed),
        }
    }
}

#[cfg(unix)]
mod sys {
    use std::io;
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use std::hash::{BuildHasher, RandomState};

    use super::{Asked, PAUSE, PLAIN, TURN, write};
    use crate::probe::{self, HeldSignals};
    use crate::signals;

    /// Longest wait for the terminal to say that it has read the question. Long, for a slow line:
    /// only a terminal that never replies waits this out.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// What asks the terminal where its cursor is (DSR 6) at two places of the lower half of the
    /// screen, and what it replies. The program cannot guess the places, so no reply to anything
    /// that it asked itself is taken for this one.
    pub(super) fn where_is_the_cursor(rows: u16, columns: u16) -> (String, String) {
        let mut random = RandomState::new().hash_one(0u8);
        let mut pick = |from: u16, to: u16| {
            let count = u64::from(to.saturating_sub(from)) + 1;
            let picked = from + u16::try_from(random % count).unwrap_or(0);
            random /= count;
            picked
        };
        // Never the first row: a reply for it reads like F3 with a modifier.
        let top = rows / 2 + 1;
        let (mut ask, mut reply) = (String::from("\x1b7"), String::new());
        for _ in 0..2 {
            let (row, column) = (pick(top.max(2), rows.max(2)), pick(2, columns.max(2)));
            ask.push_str(&format!("\x1b[{row};{column}H\x1b[6n"));
            reply.push_str(&format!("\x1b[{row};{column}R"));
        }
        ask.push_str("\x1b8");
        (ask, reply)
    }

    /// The modes to put back if a signal ends the program while a question is up.
    static BEFORE: Mutex<Option<libc::termios>> = Mutex::new(None);

    fn set(modes: &libc::termios, when: libc::c_int) -> io::Result<()> {
        // SAFETY: modes read from this terminal, changed only in their flags.
        while unsafe { libc::tcsetattr(libc::STDIN_FILENO, when, modes) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(())
    }

    fn put_back() {
        if let Some(modes) = BEFORE.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = set(&modes, libc::TCSANOW);
        }
    }

    pub(super) struct Terminal<'a> {
        before: libc::termios,
        interrupted: &'a dyn Fn() -> bool,
        /// Dropped after the modes are put back: a signal that was held back then ends the program.
        _held: Option<HeldSignals>,
    }

    impl<'a> Terminal<'a> {
        pub fn open(interrupted: &'a dyn Fn() -> bool) -> io::Result<Self> {
            // SAFETY: the structure is plain data, filled by the call.
            let mut before: libc::termios = unsafe { std::mem::zeroed() };
            // SAFETY: a valid place for the modes; without a terminal it fails.
            if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut before) } != 0 {
                return Err(io::Error::last_os_error());
            }
            *BEFORE.lock().unwrap_or_else(PoisonError::into_inner) = Some(before);
            // A signal must not leave the terminal without echo. Where the engine handles the
            // signals already, it puts the modes back; elsewhere they are held back.
            let held = if signals::installed() {
                signals::before_end(put_back)?;
                None
            } else {
                Some(HeldSignals::hold())
            };
            let terminal = Self {
                before,
                interrupted,
                _held: held,
            };
            terminal.quiet()?;
            Ok(terminal)
        }

        /// No echo and no line editing: what arrives is read and thrown away. What was waiting is
        /// thrown away at once.
        fn quiet(&self) -> io::Result<()> {
            let mut modes = self.before;
            modes.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ECHONL | libc::IEXTEN);
            modes.c_lflag |= libc::ISIG;
            modes.c_cc[libc::VMIN] = 1;
            modes.c_cc[libc::VTIME] = 0;
            set(&modes, libc::TCSAFLUSH)
        }

        /// A line at a time, with echo and what edits a line. What was waiting is thrown away.
        fn lines(&self) -> io::Result<()> {
            let mut modes = self.before;
            modes.c_lflag |=
                libc::ICANON | libc::ECHO | libc::ECHOE | libc::ECHOK | libc::ISIG | libc::IEXTEN;
            modes.c_iflag |= libc::ICRNL;
            modes.c_iflag &= !(libc::IGNCR | libc::INLCR);
            modes.c_oflag |= libc::OPOST | libc::ONLCR;
            set(&modes, libc::TCSAFLUSH)
        }

        /// Rows and columns, zero where they are not known.
        fn size() -> (u16, u16) {
            // SAFETY: the structure is plain data, filled by the call.
            let mut size: libc::winsize = unsafe { std::mem::zeroed() };
            // SAFETY: a valid place for the size.
            let got = unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut size) };
            if got == 0 {
                (size.ws_row, size.ws_col)
            } else {
                (0, 0)
            }
        }

        pub fn rows(&self) -> u16 {
            match Self::size().0 {
                rows @ 1..=500 => rows,
                _ => 50,
            }
        }

        pub fn sequences(&self) -> bool {
            true
        }

        fn stopped(&self) -> bool {
            (self.interrupted)() || probe::caught_signal()
        }

        /// What arrives within a turn, which may be nothing. Read from the descriptor itself: what
        /// the program's own reading has buffered answers nothing.
        fn turn(&self, longest: Duration) -> io::Result<Asked<Vec<u8>>> {
            if self.stopped() {
                return Ok(Asked::Interrupted);
            }
            let mut poll = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            let wait = i32::try_from(longest.min(TURN).as_millis().max(1)).unwrap_or(1);
            // SAFETY: one valid entry is passed, as the count says.
            let ready = unsafe { libc::poll(&mut poll, 1, wait) };
            let mut chunk = [0u8; 4096];
            let read = match ready {
                0 => return Ok(Asked::Answered(Vec::new())),
                1.. => {
                    // SAFETY: the buffer has room for the length passed.
                    unsafe {
                        libc::read(libc::STDIN_FILENO, chunk.as_mut_ptr().cast(), chunk.len())
                    }
                }
                _ => -1,
            };
            // Kept at once: looking for Ctrl+C can change what the system says of the failure.
            let failed = (read < 0).then(io::Error::last_os_error);
            // Looked at again: Ctrl+C can end a read with nothing.
            if self.stopped() {
                return Ok(Asked::Interrupted);
            }
            match usize::try_from(read) {
                Ok(0) => Ok(Asked::Closed),
                Ok(count) => Ok(Asked::Answered(chunk[..count].to_vec())),
                Err(_) => {
                    let error = failed.unwrap_or_else(|| io::ErrorKind::Other.into());
                    match error.kind() {
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => {
                            Ok(Asked::Answered(Vec::new()))
                        }
                        _ => Err(error),
                    }
                }
            }
        }

        /// Waits for the terminal to have read all that was written and then for the keyboard to
        /// be left alone, throwing away what arrives, and goes over to reading a line.
        pub fn settle(&mut self) -> io::Result<Asked<()>> {
            self.quiet()?;
            // The reply comes after what was typed before the terminal read this, the question
            // included, and after its replies to what the program asked.
            let (rows, columns) = Self::size();
            let rows = if rows == 0 { 24 } else { rows.min(500) };
            let columns = if columns == 0 { 80 } else { columns };
            let (ask, reply) = where_is_the_cursor(rows, columns);
            write(&format!("{PLAIN}{ask}"))?;
            let end = Instant::now() + PATIENCE;
            let replied = |seen: &[u8]| seen.windows(reply.len()).any(|w| w == reply.as_bytes());
            let mut seen = Vec::new();
            while !replied(&seen) && Instant::now() < end && seen.len() < 1 << 16 {
                match self.turn(end.saturating_duration_since(Instant::now()))? {
                    Asked::Answered(bytes) => seen.extend(bytes),
                    Asked::Interrupted => return Ok(Asked::Interrupted),
                    Asked::Closed => return Ok(Asked::Closed),
                }
            }
            let mut last = Instant::now();
            while last.elapsed() < PAUSE {
                match self.turn(PAUSE.saturating_sub(last.elapsed()))? {
                    Asked::Answered(bytes) if !bytes.is_empty() => last = Instant::now(),
                    Asked::Answered(_) => {}
                    Asked::Interrupted => return Ok(Asked::Interrupted),
                    Asked::Closed => return Ok(Asked::Closed),
                }
            }
            self.lines()?;
            Ok(Asked::Answered(()))
        }

        pub fn line(&mut self) -> io::Result<Asked<String>> {
            let mut line = Vec::new();
            while !line.ends_with(b"\n") && line.len() < 4096 {
                match self.turn(TURN)? {
                    Asked::Answered(bytes) => line.extend(bytes),
                    Asked::Interrupted => return Ok(Asked::Interrupted),
                    Asked::Closed => return Ok(Asked::Closed),
                }
            }
            Ok(Asked::Answered(String::from_utf8_lossy(&line).into_owned()))
        }
    }

    impl Drop for Terminal<'_> {
        fn drop(&mut self) {
            let _ = set(&self.before, libc::TCSANOW);
            BEFORE.lock().unwrap_or_else(PoisonError::into_inner).take();
        }
    }
}

#[cfg(windows)]
mod sys {
    use std::io;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, DISABLE_NEWLINE_AUTO_RETURN, ENABLE_PROCESSED_INPUT,
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WRAP_AT_EOL_OUTPUT,
        FOREGROUND_BLUE, FOREGROUND_GREEN, FOREGROUND_INTENSITY, FOREGROUND_RED,
        FlushConsoleInputBuffer, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle,
        INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        SetConsoleCtrlHandler, SetConsoleMode, SetConsoleTextAttribute,
    };
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    use super::{Asked, PAUSE, TURN, write};

    /// The input and output modes to put back, each plus one (0 = no question is up).
    static BEFORE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

    fn put_back() {
        for (which, saved) in [STD_INPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            .zip(&BEFORE)
        {
            if let Some(mode) = saved.swap(0, Ordering::SeqCst).checked_sub(1) {
                // SAFETY: a mode read from this console.
                unsafe { SetConsoleMode(GetStdHandle(which), mode as u32) };
            }
        }
    }

    /// For a Ctrl+Break, or a window that closes, with a question up.
    unsafe extern "system" fn on_console_end(_signal: u32) -> i32 {
        put_back();
        0
    }

    fn screen(output: HANDLE) -> Option<CONSOLE_SCREEN_BUFFER_INFO> {
        // SAFETY: the structure is plain data, filled by the call.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: a valid place for the result.
        (unsafe { GetConsoleScreenBufferInfo(output, &mut info) } != 0).then_some(info)
    }

    pub(super) struct Terminal<'a> {
        input: HANDLE,
        output: HANDLE,
        interrupted: &'a dyn Fn() -> bool,
        sequences: bool,
        /// The colors of an old console, which are set without sequences.
        attributes: Option<u16>,
    }

    impl<'a> Terminal<'a> {
        pub fn open(interrupted: &'a dyn Fn() -> bool) -> io::Result<Self> {
            // SAFETY: no pointers; an invalid handle is rejected by the next calls.
            let (input, output) = unsafe {
                (
                    GetStdHandle(STD_INPUT_HANDLE),
                    GetStdHandle(STD_ERROR_HANDLE),
                )
            };
            let (mut input_mode, mut output_mode) = (0, 0);
            // SAFETY: both modes are valid places for the results.
            let consoles = unsafe {
                GetConsoleMode(input, &mut input_mode) != 0
                    && GetConsoleMode(output, &mut output_mode) != 0
            };
            if !consoles {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "this terminal gives programs a pipe, as mintty does, and what was typed \
                     before a question cannot be thrown away through it: use Windows Terminal or \
                     the console",
                ));
            }
            // SAFETY: the handler has the signature Windows expects and lives as long as the
            // program. Added again for each question, so that it runs before those added since.
            unsafe {
                SetConsoleCtrlHandler(Some(on_console_end), 0);
                SetConsoleCtrlHandler(Some(on_console_end), 1);
            }
            BEFORE[0].store(u64::from(input_mode) + 1, Ordering::SeqCst);
            BEFORE[1].store(u64::from(output_mode) + 1, Ordering::SeqCst);
            let mut terminal = Self {
                input,
                output,
                interrupted,
                sequences: false,
                attributes: None,
            };
            // No line input and no echo. Ctrl+C stays a signal, which the program handles.
            // SAFETY: a valid console handle.
            if unsafe { SetConsoleMode(input, ENABLE_PROCESSED_INPUT) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let wanted = (output_mode | ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT)
                & !DISABLE_NEWLINE_AUTO_RETURN;
            // SAFETY: a valid console handle. A console too old for the sequences refuses them,
            // and then no program can have used them either.
            terminal.sequences =
                unsafe { SetConsoleMode(output, wanted | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0 };
            if !terminal.sequences {
                // SAFETY: a valid console handle.
                unsafe { SetConsoleMode(output, wanted) };
                terminal.attributes = screen(output).map(|info| info.wAttributes);
                let white =
                    FOREGROUND_RED | FOREGROUND_GREEN | FOREGROUND_BLUE | FOREGROUND_INTENSITY;
                // SAFETY: a valid console handle.
                unsafe { SetConsoleTextAttribute(output, white) };
            }
            Ok(terminal)
        }

        pub fn rows(&self) -> u16 {
            screen(self.output)
                .map(|info| i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1)
                .and_then(|rows| u16::try_from(rows).ok())
                .filter(|rows| (1..=500).contains(rows))
                .unwrap_or(50)
        }

        pub fn sequences(&self) -> bool {
            self.sequences
        }

        /// The characters of the keys pressed within a turn, which may be none.
        fn turn(&self, longest: Duration) -> io::Result<Asked<Vec<u16>>> {
            if (self.interrupted)() {
                return Ok(Asked::Interrupted);
            }
            let wait = u32::try_from(longest.min(TURN).as_millis().max(1)).unwrap_or(1);
            // SAFETY: waiting on a valid handle.
            match unsafe { WaitForSingleObject(self.input, wait) } {
                WAIT_OBJECT_0 => {}
                WAIT_FAILED => return Err(io::Error::last_os_error()),
                _ => return Ok(Asked::Answered(Vec::new())),
            }
            // SAFETY: the record is plain data.
            let mut records: [INPUT_RECORD; 32] = unsafe { std::mem::zeroed() };
            let mut read = 0;
            // SAFETY: the buffer holds as many records as the length passed, and `read` is valid.
            // The handle is signaled, so there is a record and the call does not block.
            let ok = unsafe {
                ReadConsoleInputW(
                    self.input,
                    records.as_mut_ptr(),
                    records.len() as u32,
                    &mut read,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut typed = Vec::new();
            for record in records.iter().take(read as usize) {
                if u32::from(record.EventType) != KEY_EVENT {
                    continue;
                }
                // SAFETY: the event type says which member of the union was written.
                let key = unsafe { record.Event.KeyEvent };
                // SAFETY: both members of the character union are plain integers.
                let unit = unsafe { key.uChar.UnicodeChar };
                if key.bKeyDown != 0 && unit != 0 {
                    let times = usize::from(key.wRepeatCount.clamp(1, 64));
                    typed.extend(std::iter::repeat_n(unit, times));
                }
            }
            Ok(Asked::Answered(typed))
        }

        /// Waits for the keyboard to be left alone and throws away what was typed.
        pub fn settle(&mut self) -> io::Result<Asked<()>> {
            let mut last = Instant::now();
            while last.elapsed() < PAUSE {
                match self.turn(PAUSE.saturating_sub(last.elapsed()))? {
                    Asked::Answered(typed) if typed.contains(&3) => return Ok(Asked::Interrupted),
                    Asked::Answered(typed) if !typed.is_empty() => last = Instant::now(),
                    Asked::Answered(_) => {}
                    Asked::Interrupted => return Ok(Asked::Interrupted),
                    Asked::Closed => return Ok(Asked::Closed),
                }
            }
            // SAFETY: a valid console handle.
            if unsafe { FlushConsoleInputBuffer(self.input) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Asked::Answered(()))
        }

        pub fn line(&mut self) -> io::Result<Asked<String>> {
            let mut line = String::new();
            loop {
                let typed = match self.turn(TURN)? {
                    Asked::Answered(typed) => typed,
                    Asked::Interrupted => return Ok(Asked::Interrupted),
                    Asked::Closed => return Ok(Asked::Closed),
                };
                for unit in typed {
                    match unit {
                        // Ctrl+C and Ctrl+Z.
                        3 => return Ok(Asked::Interrupted),
                        26 => return Ok(Asked::Closed),
                        10 | 13 => {
                            write("\r\n")?;
                            return Ok(Asked::Answered(line));
                        }
                        8 => {
                            if line.pop().is_some() {
                                write("\x08 \x08")?;
                            }
                        }
                        _ => {
                            if let Some(c) = char::from_u32(u32::from(unit))
                                && !c.is_control()
                                && line.len() < 4096
                            {
                                line.push(c);
                                write(c.encode_utf8(&mut [0; 4]))?;
                            }
                        }
                    }
                }
            }
        }
    }

    impl Drop for Terminal<'_> {
        fn drop(&mut self) {
            if let Some(attributes) = self.attributes {
                // SAFETY: a valid console handle and the attributes it had.
                unsafe { SetConsoleTextAttribute(self.output, attributes) };
            }
            put_back();
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    use std::io;

    use super::Asked;

    pub(super) struct Terminal<'a>(&'a dyn Fn() -> bool);

    impl<'a> Terminal<'a> {
        pub fn open(_interrupted: &'a dyn Fn() -> bool) -> io::Result<Self> {
            Err(io::Error::from(io::ErrorKind::Unsupported))
        }

        pub fn rows(&self) -> u16 {
            0
        }

        pub fn sequences(&self) -> bool {
            false
        }

        pub fn settle(&mut self) -> io::Result<Asked<()>> {
            Ok(Asked::Closed)
        }

        pub fn line(&mut self) -> io::Result<Asked<String>> {
            Ok(Asked::Closed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_is_put_back_before_the_screen_is_scrolled_and_the_question_written() {
        let text = opening("Who goes\nthere?", 3, true);
        let question = text.find("Who goes").expect("the question");
        let scrolled = text.find("\x1b[999;1H\r\n\r\n\r\n").expect("scrolled away");
        for put_back in [
            "\x18\x1b\\",
            "\x1b\x0c\x1f",
            "\x1b[4i",
            "\x1b[?2026l",
            "\x1b[!p",
            "\x1b(B\x0f",
            "\x1b]104\x1b\\",
            "\x1b]110\x1b\\",
            "\x1b]111\x1b\\",
            "\x1b]112\x1b\\",
            "\x1b_Ga=d,d=A,q=2\x1b\\",
            "\x1b[0m",
        ] {
            let at = text.find(put_back).unwrap_or(usize::MAX);
            assert!(at < scrolled, "{put_back:?}");
        }
        assert!(scrolled < question);
        for line in ["Who goes", "there?"] {
            assert!(text.contains(&format!("{COLORS}{line}{PLAIN}\r\n")));
        }
        // The console of Windows asks the terminal for these itself.
        assert_eq!(text.contains("\x1b[?9001l"), !cfg!(windows));
        // Written again, it is where it was, and nothing is scrolled.
        let again = again("Who goes\nthere?");
        assert!(again.contains("\x1b]111\x1b\\") && !again.contains("\x1b[999;1H"));
        assert!(again.ends_with(&text[text.find("\x1b[H\x1b[J").expect("home") + 6..]));
        // No full reset and nothing erased before it has been scrolled away.
        assert!(!text.contains("\x1bc") && !text.contains("\x1b[2J") && !text.contains("\x1b[3J"));
        assert_eq!(
            opening("Who goes\nthere?", 2, false),
            "\r\n\r\nWho goes\r\nthere?\r\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_places_asked_about_are_in_the_lower_half_and_are_not_always_the_same() {
        let mut asked = std::collections::HashSet::new();
        for _ in 0..50 {
            let (ask, reply) = sys::where_is_the_cursor(24, 80);
            assert!(
                ask.starts_with("\x1b7") && ask.ends_with("\x1b[6n\x1b8"),
                "{ask:?}"
            );
            let places: Vec<_> = reply.split_terminator('R').collect();
            assert_eq!(places.len(), 2, "{reply:?}");
            for place in places {
                let (row, column) = place[2..].split_once(';').expect("a place");
                let row: u16 = row.parse().expect("a row");
                let column: u16 = column.parse().expect("a column");
                assert!((13..=24).contains(&row), "{reply:?}");
                assert!((2..=80).contains(&column), "{reply:?}");
            }
            asked.insert(reply);
        }
        assert!(asked.len() > 40, "{}", asked.len());
    }
}
