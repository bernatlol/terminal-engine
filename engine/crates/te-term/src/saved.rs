//! The terminal as it was before another program was given it, to be put back afterwards.
//!
//! A program that ends by itself gives the terminal back (see [`crate::terminal`]). One that is killed or
//! crashes outright cannot, and whoever started it has to do it.

use std::io::{self, IsTerminal, Write};

/// What leaves whatever a full-screen program may have switched on: the mouse and focus reports, bracketed
/// paste, the keyboard protocol of kitty, synchronized output, the alternate screen, the hidden cursor and
/// colors.
const LEAVE: &[u8] =
    b"\x1b[?2026l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1015l\x1b[?1006l\x1b[?1004l\x1b[?2004l\
\x1b[<u\x1b[?1049l\x1b[?25h\x1b[0m";

/// The modes of the terminal at one moment.
pub struct Saved {
    #[cfg(unix)]
    modes: Option<libc::termios>,
    #[cfg(windows)]
    input: Option<u32>,
    #[cfg(windows)]
    output: Option<u32>,
    #[cfg(windows)]
    code_pages: (u32, u32),
}

impl Saved {
    /// Remembers the modes of the terminal, if there is one.
    pub fn take() -> Saved {
        #[cfg(unix)]
        {
            // SAFETY: the structure is plain data, filled by the call, which fails without a terminal.
            let mut modes: libc::termios = unsafe { std::mem::zeroed() };
            // SAFETY: a valid place for the modes.
            let got = unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut modes) } == 0;
            Saved {
                modes: got.then_some(modes),
            }
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{
                GetConsoleCP, GetConsoleMode, GetConsoleOutputCP, GetStdHandle, STD_INPUT_HANDLE,
                STD_OUTPUT_HANDLE,
            };
            let mode = |which| {
                let mut mode = 0;
                // SAFETY: `mode` is a valid place for the result; a handle that is no console fails.
                (unsafe { GetConsoleMode(GetStdHandle(which), &mut mode) } != 0).then_some(mode)
            };
            Saved {
                input: mode(STD_INPUT_HANDLE),
                output: mode(STD_OUTPUT_HANDLE),
                // SAFETY: functions without pointers.
                code_pages: unsafe { (GetConsoleCP(), GetConsoleOutputCP()) },
            }
        }
    }

    /// Puts the modes back. After a program that `crashed`, also leaves the screen and the reports that
    /// it may have left on: not otherwise, since leaving a screen that was already left moves the cursor
    /// over what the program said.
    pub fn restore(&self, crashed: bool) {
        if crashed && io::stdout().is_terminal() {
            let mut out = io::stdout().lock();
            let _ = out.write_all(LEAVE);
            let _ = out.flush();
        }
        #[cfg(unix)]
        if let Some(modes) = &self.modes {
            // SAFETY: modes read from this terminal.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSADRAIN, modes) };
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{
                GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP, SetConsoleMode,
                SetConsoleOutputCP,
            };
            for (which, mode) in [
                (STD_INPUT_HANDLE, self.input),
                (STD_OUTPUT_HANDLE, self.output),
            ] {
                if let Some(mode) = mode {
                    // SAFETY: a mode read from this console.
                    unsafe { SetConsoleMode(GetStdHandle(which), mode) };
                }
            }
            let (input, output) = self.code_pages;
            if input != 0 {
                // SAFETY: a function without pointers.
                unsafe { SetConsoleCP(input) };
            }
            if output != 0 {
                // SAFETY: a function without pointers.
                unsafe { SetConsoleOutputCP(output) };
            }
        }
    }
}

/// Throws away what was typed and not read yet.
pub fn flush_input() {
    #[cfg(unix)]
    // SAFETY: no pointers; without a terminal it fails and nothing happens.
    unsafe {
        libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            FlushConsoleInputBuffer, GetStdHandle, STD_INPUT_HANDLE,
        };
        // SAFETY: a handle that is no console input fails and nothing happens.
        unsafe { FlushConsoleInputBuffer(GetStdHandle(STD_INPUT_HANDLE)) };
    }
}

#[cfg(test)]
mod tests {
    use super::LEAVE;

    #[test]
    fn what_a_dead_program_may_have_left_on_is_switched_off() {
        let leave = std::str::from_utf8(LEAVE).expect("text");
        for mode in [
            "2026", "1000", "1002", "1003", "1015", "1006", "1004", "2004", "1049",
        ] {
            assert!(leave.contains(&format!("\x1b[?{mode}l")), "{mode}");
        }
    }
}
