//! Where scripts write and read: `print`, `input` and the streams of `sys`.

use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::Vm;
use super::error::{ExcKind, VmResult, error};
use super::stdlib::Stream;
use super::value::Value;

/// Reads one line for `input()`: it gets the prompt, which it has to show, and gives the line
/// without its newline, or `None` at the end of the input. An error of kind `Interrupted` stops the
/// script as an interruption does.
pub type InputReader = Box<dyn FnMut(&str) -> std::io::Result<Option<String>>>;

/// The lines that another thread reads for a script that can be interrupted while it waits: the
/// thread reads one line each time it is asked.
struct Reader {
    ask: Sender<()>,
    lines: Receiver<std::io::Result<String>>,
    /// A line was asked for and has not been taken: an interrupted `input()` leaves one behind.
    waiting: bool,
}

fn read_line() -> std::io::Result<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line)
}

/// There is one standard input for the whole process.
fn reader() -> &'static Mutex<Reader> {
    static READER: OnceLock<Mutex<Reader>> = OnceLock::new();
    READER.get_or_init(|| {
        let (ask, asked) = channel::<()>();
        let (answer, lines) = channel();
        std::thread::spawn(move || {
            while asked.recv().is_ok() {
                if answer.send(read_line()).is_err() {
                    break;
                }
            }
        });
        Mutex::new(Reader {
            ask,
            lines,
            waiting: false,
        })
    })
}

impl Vm {
    /// Makes `print` and `sys.stdout` write to `out`.
    pub fn set_stdout(&mut self, out: Box<dyn Write>) {
        let _ = self.out.flush();
        self.out = out;
    }

    /// Makes `sys.stderr` write to `err`.
    pub fn set_stderr(&mut self, err: Box<dyn Write>) {
        let _ = self.err.flush();
        self.err = err;
    }

    /// Has `input()` and `sys.stdin` read their lines from `reader` in place of the standard
    /// input: a host that edits lines itself sets one.
    pub fn set_input_reader(&mut self, reader: InputReader) {
        self.input_reader = Some(reader);
    }

    /// A line from the reader of the host, with its newline; `None` when it has none.
    pub(super) fn host_line(&mut self, prompt: &str) -> Option<VmResult<String>> {
        if self.input_refusal.is_some() {
            return None;
        }
        let reader = self.input_reader.as_mut()?;
        Some(match reader(prompt) {
            Ok(Some(mut line)) => {
                line.push('\n');
                Ok(line)
            }
            Ok(None) => Ok(String::new()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                Err(super::error::PyError::interrupt(130))
            }
            Err(e) => Err(error(ExcKind::OSError, e.to_string())),
        })
    }

    /// What `sys.argv` holds. To be set before the script imports `sys`; without it, `sys.argv`
    /// holds the name of the file that [`Vm::run`] was given.
    pub fn set_argv(&mut self, argv: Vec<String>) {
        self.argv = Some(argv);
    }

    pub(super) fn write_err(&mut self, text: &str) -> VmResult<()> {
        self.charge(text.len() / 64);
        // What was printed before comes first.
        let _ = self.out.flush();
        self.err
            .write_all(text.as_bytes())
            .and_then(|()| self.err.flush())
            .map_err(|e| Self::output_error(&e))
    }

    pub(super) fn flush_err(&mut self) -> VmResult<()> {
        self.err.flush().map_err(|e| Self::output_error(&e))
    }

    /// The object that the script put in the place of a stream of `sys`, `None` among them.
    pub(super) fn replaced_stream(&mut self, stream: Stream) -> Option<Value> {
        let (name, at) = match stream {
            Stream::In => ("stdin", 0),
            Stream::Out => ("stdout", 1),
            Stream::Err => ("stderr", 2),
        };
        let original = self.standard_streams[at];
        // Without `import sys` nothing can have replaced it.
        if matches!(original, Value::None) {
            return None;
        }
        let sys = self.loaded_module("sys")?;
        let current = self.get_attribute(sys, name).ok()?;
        (!current.identical(original)).then_some(current)
    }

    /// Writes text where `print` does.
    pub(super) fn print_text(&mut self, text: &str) -> VmResult<()> {
        match self.replaced_stream(Stream::Out) {
            None => self.write_out(text),
            Some(Value::None) => Ok(()),
            Some(file) => {
                let roots = self.root_all(&[file]);
                let result = self.write_to(file, text);
                self.roots.truncate(roots);
                result
            }
        }
    }

    /// `file.write(text)`.
    pub(super) fn write_to(&mut self, file: Value, text: &str) -> VmResult<()> {
        let write = self.get_attribute(file, "write")?;
        let roots = self.root_all(&[write]);
        let text = self.string(text);
        self.roots.push(text);
        let result = self.call_value(write, &[text]);
        self.roots.truncate(roots);
        result.map(|_| ())
    }

    pub(super) fn flush_file(&mut self, file: Value) -> VmResult<()> {
        let flush = self.get_attribute(file, "flush")?;
        let roots = self.root_all(&[flush]);
        let result = self.call_value(flush, &[]);
        self.roots.truncate(roots);
        result.map(|_| ())
    }

    /// A line of the standard input with its newline; empty at the end.
    pub(super) fn read_input(&mut self) -> VmResult<String> {
        if let Some(reason) = &self.input_refusal {
            return Err(error(ExcKind::RuntimeError, reason.to_string()));
        }
        if let Some(line) = self.host_line("") {
            return line;
        }
        let failed = |e: std::io::Error| error(ExcKind::OSError, e.to_string());
        if !self.heap.meter.has_hook() {
            return read_line().map_err(failed);
        }
        let gone = || error(ExcKind::OSError, "the input cannot be read");
        let mut reader = reader().lock().map_err(|_| gone())?;
        if !reader.waiting {
            reader.ask.send(()).map_err(|_| gone())?;
            reader.waiting = true;
        }
        loop {
            self.check_interrupt()?;
            match reader.lines.recv_timeout(Duration::from_millis(10)) {
                Ok(line) => {
                    reader.waiting = false;
                    // Ctrl+C can end the read with nothing: it is not the end of the input.
                    if line.as_ref().is_ok_and(|l| l.is_empty()) {
                        std::thread::sleep(Duration::from_millis(20));
                        self.check_interrupt()?;
                    }
                    return line.map_err(failed);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(gone()),
            }
        }
    }

    /// Shows the value of an expression typed at the prompt, and keeps it in `_`.
    pub(super) fn print_expression(&mut self, value: Value) -> VmResult<()> {
        if matches!(value, Value::None) {
            return Ok(());
        }
        let mut text = self.repr_of(value)?;
        text.push('\n');
        self.set_builtin("_", value);
        self.print_text(&text)?;
        self.flush()
    }
}
