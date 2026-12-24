//! Run-time errors: the built-in exception kinds and the error that travels through the interpreter.

use std::fmt;
use std::rc::Rc;

use super::code::SourceFile;
use super::exceptions::FrameNames;
use super::value::Value;

macro_rules! exceptions {
    ($($kind:ident : $parent:expr),* $(,)?) => {
        /// The built-in exception classes.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ExcKind { $($kind),* }

        impl ExcKind {
            /// Every kind, each after the one it derives from.
            pub const ALL: &[ExcKind] = &[$(ExcKind::$kind),*];

            pub fn name(self) -> &'static str {
                match self { $(ExcKind::$kind => stringify!($kind)),* }
            }

            /// The base class; `None` for `BaseException`.
            pub fn parent(self) -> Option<ExcKind> {
                use ExcKind::*;
                match self { $(ExcKind::$kind => $parent),* }
            }
        }
    };
}

exceptions! {
    BaseException: None,
    GeneratorExit: Some(BaseException),
    Exception: Some(BaseException),
    ArithmeticError: Some(Exception),
    ZeroDivisionError: Some(ArithmeticError),
    OverflowError: Some(ArithmeticError),
    LookupError: Some(Exception),
    IndexError: Some(LookupError),
    KeyError: Some(LookupError),
    ValueError: Some(Exception),
    TypeError: Some(Exception),
    NameError: Some(Exception),
    UnboundLocalError: Some(NameError),
    AttributeError: Some(Exception),
    ImportError: Some(Exception),
    ModuleNotFoundError: Some(ImportError),
    RuntimeError: Some(Exception),
    RecursionError: Some(RuntimeError),
    NotImplementedError: Some(RuntimeError),
    StopIteration: Some(Exception),
    StopAsyncIteration: Some(Exception),
    AssertionError: Some(Exception),
    OSError: Some(Exception),
    FileNotFoundError: Some(OSError),
    PermissionError: Some(OSError),
    KeyboardInterrupt: Some(BaseException),
    SystemExit: Some(BaseException),
    TimeoutError: Some(OSError),
    EOFError: Some(Exception),
    MemoryError: Some(Exception),
    SyntaxError: Some(Exception),
    IndentationError: Some(SyntaxError),
    TabError: Some(IndentationError),
    FileExistsError: Some(OSError),
    IsADirectoryError: Some(OSError),
    NotADirectoryError: Some(OSError),
}

/// One line of a traceback.
#[derive(Clone, Debug)]
pub struct TraceEntry {
    pub source: Rc<SourceFile>,
    pub line: u32,
    /// The function, or `<module>`.
    pub name: Rc<str>,
}

impl ExcKind {
    /// Whether this exception is `base` or derives from it.
    pub fn is_a(self, base: ExcKind) -> bool {
        let mut kind = Some(self);
        while let Some(current) = kind {
            if current == base {
                return true;
            }
            kind = current.parent();
        }
        false
    }
}

/// The name that a `NameError` or an `AttributeError` of the machine did not find.
#[derive(Clone, Debug)]
pub struct Missing {
    pub name: Rc<str>,
    /// The object of an `AttributeError`.
    pub object: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct PyError {
    /// The built-in exception it is, or the one its class derives from.
    pub kind: ExcKind,
    /// The message of an error raised by the machine; empty once it is a user's exception object.
    pub message: String,
    /// The innermost frame first: frames are added as the error reaches them. While the error has an
    /// exception object, the object holds them; [`super::Vm::run`] puts them back before it returns
    /// the error.
    pub traceback: Vec<TraceEntry>,
    /// The exception object, or `Undefined` while nothing needed one.
    pub(super) value: Value,
    /// The argument of that object when it is not the message: the key of a `KeyError`.
    pub(super) payload: Value,
    pub(super) missing: Option<Box<Missing>>,
    pub(super) frame: Option<Box<FrameNames>>,
    /// Raised again: the frame it is in already is in the traceback.
    pub(super) reraise: bool,
    /// The line, in a comprehension it went through, that the frame around it is to show.
    pub(super) inlined_line: Option<u32>,
    /// Its `__context__` has been decided.
    pub(super) in_context: bool,
    /// What an uncaught error prints, written while the machine could still run `__str__`.
    pub(super) report: Option<String>,
    /// The exit status of an uncaught `SystemExit` or `KeyboardInterrupt`.
    pub(super) status: Option<i32>,
    /// The code of an interruption by the host: no handler sees it.
    pub(super) interrupted: Option<u32>,
    /// A `MemoryError` that no `except` or `finally` sees: what the script keeps is far over its
    /// limit, so it cannot go on.
    pub(super) fatal: bool,
}

impl PyError {
    /// An exception of a built-in class, for a native function to raise.
    pub fn new(kind: ExcKind, message: impl Into<String>) -> Box<PyError> {
        error(kind, message)
    }

    /// `StopIteration` with a value: what the `__next__` of a native iterator, or the `send` of a
    /// native awaitable, raises to end. The value is not rooted: return the error at once.
    pub fn stop_iteration(value: Value) -> Box<PyError> {
        super::generator::stop_iteration(value)
    }

    /// The error that stops a script: no `except`, `finally` or `with` sees it, and the host gets
    /// back the code. The interrupt hook raises it, and a native function may too.
    pub fn interrupt(code: u32) -> Box<PyError> {
        let mut e = error(ExcKind::KeyboardInterrupt, "");
        e.interrupted = Some(code);
        e
    }

    pub(super) fn out_of_memory_for_good() -> Box<PyError> {
        let mut e = error(
            ExcKind::MemoryError,
            "what the script keeps is far over its limit of memory",
        );
        e.fatal = true;
        e
    }

    /// Whether no `except`, `finally` or `with` of the script sees the error.
    pub(super) fn passes_handlers(&self) -> bool {
        self.fatal || self.interrupted.is_some()
    }

    /// The status that the process should exit with when this is an uncaught `SystemExit` or
    /// `KeyboardInterrupt`. What it displays is then all there is to write: the message of a
    /// `SystemExit`, which may be empty, or the traceback of a `KeyboardInterrupt`.
    pub fn exit_status(&self) -> Option<i32> {
        self.status
    }

    /// The code given to [`PyError::interrupt`], when this is such an interruption.
    pub fn interrupt_code(&self) -> Option<u32> {
        self.interrupted
    }
}

/// Errors are boxed to keep the results of the interpreter small.
pub type VmResult<T> = Result<T, Box<PyError>>;

#[cold]
pub fn error(kind: ExcKind, message: impl Into<String>) -> Box<PyError> {
    Box::new(PyError {
        kind,
        message: message.into(),
        traceback: Vec::new(),
        value: Value::Undefined,
        payload: Value::Undefined,
        missing: None,
        frame: None,
        reraise: false,
        inlined_line: None,
        in_context: false,
        report: None,
        status: None,
        interrupted: None,
        fatal: false,
    })
}

pub fn type_error(message: impl Into<String>) -> Box<PyError> {
    error(ExcKind::TypeError, message)
}

pub fn value_error(message: impl Into<String>) -> Box<PyError> {
    error(ExcKind::ValueError, message)
}

pub fn overflow() -> Box<PyError> {
    error(
        ExcKind::OverflowError,
        "integer overflow: Tern integers are 64-bit",
    )
}

/// The whole report of an uncaught error, as CPython writes it to standard error.
impl fmt::Display for PyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(report) = &self.report {
            return f.write_str(report);
        }
        f.write_str(self.kind.name())?;
        if !self.message.is_empty() {
            write!(f, ": {}", self.message)?;
        }
        Ok(())
    }
}

impl std::error::Error for PyError {}
