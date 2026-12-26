//! Terminal layer of Terminal Engine: backends, capabilities, cell grid,
//! frame-to-frame diff, run loop and diagnostics.
//!
//! Rule: standard output (stdout) is the screen. Messages go to the log (`logs/tern.log`).

pub mod backend;
pub mod caps;
pub mod console;
#[cfg(windows)]
mod console_input;
pub mod diff;
pub mod doctor;
pub mod graphics;
pub mod headless;
pub mod layer;
pub mod probe;
pub mod question;
pub mod runner;
pub mod saved;
#[cfg(unix)]
mod signals;
pub mod terminal;
pub mod vt;

pub use backend::{Backend, Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};
pub use caps::{Caps, GlyphSet, Glyphs};
pub use cell::{Attrs, Cell, CellGrid, Color, Style};
pub use console::Utf8Console;
pub use graphics::{Graphics, PictureSize, Protocol};
pub use headless::HeadlessBackend;
pub use layer::Picture;
pub use runner::{App, Control, FrameInfo, RunOptions, RunStats, run};
pub use te_core::cell;
pub use terminal::{CrosstermBackend, restore_on_crash};

/// Runs `hook` when a signal is about to end the program, after the terminal has been given back: for
/// what no destructor would clean up then, such as other processes and temporary files. It runs on a
/// thread of its own, not in a signal handler. On Windows it does nothing: see the console events.
pub fn on_ending_signal(hook: fn()) -> std::io::Result<()> {
    #[cfg(unix)]
    return signals::before_end(hook);
    #[cfg(not(unix))]
    {
        let _ = hook;
        Ok(())
    }
}

/// If a signal is ending the program, waits here for it to do so, so that the program does not leave
/// with a status of its own first.
pub fn wait_if_ending() {
    #[cfg(unix)]
    signals::wait_if_terminating();
}
