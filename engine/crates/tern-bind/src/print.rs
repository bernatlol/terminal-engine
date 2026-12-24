//! Where the machine writes: `print`, `sys.stdout` and `sys.stderr` go to the engine's console,
//! which writes to the real streams while there is no window and keeps the lines while there is one.

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

use te_api::{Shared, console};

/// Why standard output could not be written. The console ignores it, and the script has to know,
/// or one that prints into a closed pipe would never end.
#[derive(Clone, Default)]
pub(crate) struct Failure(Rc<RefCell<Option<io::Error>>>);

impl Failure {
    fn check(&self) -> io::Result<()> {
        match self.0.borrow_mut().take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn keep<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if let Err(error) = &result {
            *self.0.borrow_mut() = Some(io::Error::new(error.kind(), error.to_string()));
        }
        result
    }
}

/// The real standard output, as given to the engine.
pub(crate) struct Real {
    pub out: Box<dyn Write>,
    pub failure: Failure,
}

impl Write for Real {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.out.write(bytes);
        self.failure.keep(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.out.flush();
        self.failure.keep(flushed)
    }
}

/// A stream of the machine.
pub(crate) struct Stream {
    shared: Shared,
    error: bool,
    failure: Failure,
    /// The start of a character that was cut in two by the writes.
    partial: Vec<u8>,
}

impl Stream {
    pub fn out(shared: Shared, failure: Failure) -> Self {
        Stream {
            shared,
            error: false,
            failure,
            partial: Vec::new(),
        }
    }

    pub fn err(shared: Shared) -> Self {
        Stream {
            shared,
            error: true,
            failure: Failure::default(),
            partial: Vec::new(),
        }
    }

    fn send(&self, text: &str) {
        if self.error {
            console::write_error(&self.shared, text);
        } else {
            console::write(&self.shared, text);
        }
    }

    /// Sends the whole characters of `bytes`, keeps a last one that is not whole yet.
    fn take(&mut self, mut bytes: &[u8]) {
        loop {
            match std::str::from_utf8(bytes) {
                Ok(text) => {
                    self.send(text);
                    return;
                }
                Err(e) => {
                    let (whole, rest) = bytes.split_at(e.valid_up_to());
                    self.send(&String::from_utf8_lossy(whole));
                    let Some(wrong) = e.error_len() else {
                        self.partial = rest.to_vec();
                        return;
                    };
                    self.send("\u{fffd}");
                    bytes = &rest[wrong..];
                }
            }
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.partial.is_empty() {
            self.take(bytes);
        } else {
            let mut joined = std::mem::take(&mut self.partial);
            joined.extend_from_slice(bytes);
            self.take(&joined);
        }
        self.failure.check()?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.error {
            console::flush(&self.shared);
        }
        self.failure.check()
    }
}
