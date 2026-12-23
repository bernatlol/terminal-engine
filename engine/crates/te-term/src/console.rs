//! Windows console: UTF-8 output for as long as the program runs, whole-frame writes, and finding out
//! what kind of console we are attached to. On other systems these functions do nothing.
//!
//! The classic console uses CP437 by default, and would show ▀ █ and braille as garbage.
//! We switch the code page to UTF-8 and restore its previous value when we finish.

use std::io;
#[cfg(windows)]
use std::sync::atomic::AtomicU32;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(windows)]
const UTF8: u32 = 65001;

/// Largest number of UTF-16 units handed to the console in one call.
#[cfg(windows)]
const MAX_UNITS: usize = 1 << 19;

/// Original code page, saved while we change it (0 = not changed).
#[cfg(windows)]
static SAVED_CP: AtomicU32 = AtomicU32::new(0);

/// Puts the console output in UTF-8. Restores it when dropped.
#[derive(Debug)]
pub struct Utf8Console {
    _private: (),
}

impl Utf8Console {
    /// Switches the code page to UTF-8 (Windows only; does nothing on other systems).
    pub fn enable() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{GetConsoleOutputCP, SetConsoleOutputCP};
            // SAFETY: functions without pointers from the Windows console API.
            let prev = unsafe { GetConsoleOutputCP() };
            if prev != 0 && prev != UTF8 {
                SAVED_CP.store(prev, Ordering::SeqCst);
                // SAFETY: same case as the previous call.
                unsafe { SetConsoleOutputCP(UTF8) };
            }
        }
        Self { _private: () }
    }
}

impl Drop for Utf8Console {
    fn drop(&mut self) {
        restore_output_cp();
    }
}

/// Restores the saved code page, if we changed it. Safe to call more than once.
pub fn restore_output_cp() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::SetConsoleOutputCP;
        let prev = SAVED_CP.swap(0, Ordering::SeqCst);
        if prev != 0 {
            // SAFETY: function without pointers from the Windows console API.
            unsafe { SetConsoleOutputCP(prev) };
        }
    }
}

/// Input mode before the engine changed it, plus one (0 = not saved).
static SAVED_INPUT: AtomicU64 = AtomicU64::new(0);

/// Remembers the console input mode, to put it back later. Call it before changing anything.
pub(crate) fn save_input_mode() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE};
        let mut mode = 0;
        // SAFETY: `mode` is a valid place for the result.
        if unsafe { GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut mode) } != 0 {
            SAVED_INPUT.store(u64::from(mode) + 1, Ordering::SeqCst);
        }
    }
}

/// Puts back the console input mode saved by [`save_input_mode`]. Safe to call more than once.
pub(crate) fn restore_input_mode() {
    let saved = SAVED_INPUT.swap(0, Ordering::SeqCst);
    #[cfg(windows)]
    if let Some(mode) = saved.checked_sub(1) {
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
        // SAFETY: the mode was read from this console.
        unsafe { SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), mode as u32) };
    }
    #[cfg(not(windows))]
    let _ = saved;
}

/// Runs `restore` when the console is about to end the program: Ctrl+Break, Ctrl+C sent by another
/// program, or the window closing. Only the first `restore` given is kept. Elsewhere it does nothing:
/// Unix signals are handled in `signals.rs`.
pub(crate) fn on_console_exit(restore: fn()) {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        static RESTORE: OnceLock<fn()> = OnceLock::new();

        /// Windows calls this on a thread of its own. Answering 0 leaves the signal to the default
        /// handler, which ends the program.
        unsafe extern "system" fn handler(_signal: u32) -> i32 {
            if let Some(restore) = RESTORE.get() {
                restore();
            }
            0
        }

        if RESTORE.set(restore).is_ok() {
            // SAFETY: `handler` has the signature Windows expects and lives as long as the program.
            unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
        }
    }
    #[cfg(not(windows))]
    let _ = restore;
}

/// Writes all of `bytes` (UTF-8) to the console with as few calls as possible, using `wide` as scratch
/// space. Returns `false`, having written nothing, if stdout is not a Windows console.
#[cfg(windows)]
pub(crate) fn write_whole(bytes: &[u8], wide: &mut Vec<u16>) -> io::Result<bool> {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE, WriteConsoleW,
    };
    // SAFETY: no pointers involved; an invalid handle is rejected by the next call.
    let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    let mut mode = 0;
    // SAFETY: `mode` is a valid place for the result.
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        return Ok(false);
    }
    wide.clear();
    wide.extend(String::from_utf8_lossy(bytes).encode_utf16());
    let mut rest = wide.as_slice();
    while !rest.is_empty() {
        let mut len = rest.len().min(MAX_UNITS);
        // Do not split a surrogate pair between two calls.
        if len < rest.len() && (0xD800..0xDC00).contains(&rest[len - 1]) {
            len -= 1;
        }
        let mut written = 0;
        // SAFETY: `rest` holds at least `len` units, `written` is valid and the last argument is unused.
        let ok = unsafe {
            WriteConsoleW(
                handle,
                rest.as_ptr(),
                len as u32,
                &mut written,
                std::ptr::null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if written == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        rest = &rest[(written as usize).min(rest.len())..];
    }
    Ok(true)
}

#[cfg(not(windows))]
pub(crate) fn write_whole(_bytes: &[u8], _wide: &mut Vec<u16>) -> io::Result<bool> {
    Ok(false)
}

/// `true` if the program is attached to a pseudo console (ConPTY), which is how Windows Terminal and
/// other modern terminals host console programs.
#[cfg(windows)]
pub fn is_pseudo_console() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    // SAFETY: no arguments.
    let window = unsafe { GetConsoleWindow() };
    if window.is_null() {
        return false;
    }
    let mut name = [0u16; 64];
    // SAFETY: `name` has room for the number of units passed.
    let len = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    let len = usize::try_from(len).unwrap_or(0).min(name.len());
    String::from_utf16_lossy(&name[..len]) == "PseudoConsoleWindow"
}

/// `true` if the program is attached to a pseudo console. Only Windows has them.
#[cfg(not(windows))]
pub fn is_pseudo_console() -> bool {
    false
}
