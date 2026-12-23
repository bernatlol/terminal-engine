//! Backend contract: where events come from and where frames go.

use std::io;
use std::time::Duration;

pub use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};

/// What the run loop needs from a backend.
pub trait Backend {
    /// Screen size in cells: (columns, rows).
    fn size(&self) -> (u16, u16);

    /// Real pictures on this terminal, or `None` if it only draws characters. A real terminal is asked
    /// the first time.
    fn graphics(&mut self) -> Option<crate::Graphics> {
        None
    }

    /// Waits up to `timeout` for an event. Returns `None` if none arrives.
    fn poll_event(&mut self, timeout: Duration) -> io::Result<Option<Event>>;

    /// `true` if the backend reports when keys are released. When it cannot, held keys have to be
    /// guessed from their automatic repeat.
    fn reports_key_release(&self) -> bool {
        true
    }

    /// `true` once after the screen had to be set up again (on Unix, after the program was stopped and
    /// continued): what it showed is lost, so the next frame has to be sent whole.
    fn take_redraw_request(&mut self) -> bool {
        false
    }

    /// Sends the bytes of an already encoded frame.
    fn present(&mut self, frame: Vec<u8>) -> io::Result<()>;
}
