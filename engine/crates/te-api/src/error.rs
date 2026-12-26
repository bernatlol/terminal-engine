//! Errors of the API. The messages are written here, so that every language shows the same text.

use std::fmt;

use crate::host::{ErrorClass, ScriptError};

/// Which exception an error is in a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// `TypeError`.
    Type,
    /// `ValueError`.
    Value,
    /// `IndexError`.
    Index,
    /// `ZeroDivisionError`.
    ZeroDivision,
    /// `RuntimeError`.
    Runtime,
    /// `PermissionError`.
    Permission,
    /// `FileNotFoundError`.
    FileNotFound,
    /// `OSError`.
    Os,
    /// `NotImplementedError`.
    NotImplemented,
    /// `KeyboardInterrupt`: Ctrl+C closed the window, or ended a question about a permission.
    KeyboardInterrupt,
}

impl ErrorKind {
    /// The name of the exception class.
    pub fn exception_name(self) -> &'static str {
        match self {
            ErrorKind::Type => "TypeError",
            ErrorKind::Value => "ValueError",
            ErrorKind::Index => "IndexError",
            ErrorKind::ZeroDivision => "ZeroDivisionError",
            ErrorKind::Runtime => "RuntimeError",
            ErrorKind::Permission => "PermissionError",
            ErrorKind::FileNotFound => "FileNotFoundError",
            ErrorKind::Os => "OSError",
            ErrorKind::NotImplemented => "NotImplementedError",
            ErrorKind::KeyboardInterrupt => "KeyboardInterrupt",
        }
    }
}

/// An error of an API call, which a binding raises as the exception of its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// The exception class.
    pub kind: ErrorKind,
    /// The text of the exception, with the name of the function where that helps.
    pub message: String,
    /// Ctrl+C at a question about a permission, which stops the program: a binding that can raise
    /// what the script cannot catch does so.
    pub stops_program: bool,
}

impl ApiError {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            stops_program: false,
        }
    }

    /// What `te.run` raises when Ctrl+C closed its window.
    pub fn keyboard_interrupt() -> Self {
        Self::new(ErrorKind::KeyboardInterrupt, "")
    }

    /// Ctrl+C at a question about a permission.
    pub fn stopped_at_question() -> Self {
        Self {
            stops_program: true,
            ..Self::keyboard_interrupt()
        }
    }

    /// A `TypeError`.
    pub fn type_error(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Type, message)
    }

    /// A `ValueError`.
    pub fn value(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Value, message)
    }

    /// An `IndexError`.
    pub fn index(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Index, message)
    }

    /// A `ZeroDivisionError`.
    pub fn zero_division(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::ZeroDivision, message)
    }

    /// A `RuntimeError`.
    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Runtime, message)
    }

    /// A `PermissionError`.
    pub fn permission(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Permission, message)
    }

    /// A `FileNotFoundError`.
    pub fn file_not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::FileNotFound, message)
    }

    /// An `OSError`.
    pub fn os(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Os, message)
    }

    /// The `NotImplementedError` of a part of the API that does not work yet. `what` is its name, such
    /// as `te.beep`.
    pub fn not_implemented(what: &str) -> Self {
        Self::new(
            ErrorKind::NotImplemented,
            format!("{what} is not implemented yet"),
        )
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.exception_name(), self.message)
    }
}

impl std::error::Error for ApiError {}

/// What a call of the API that may run script code fails with: an error of the API itself, or one
/// that came out of a script (a `ready` that raised during `add`, say), to be raised again as it was.
#[derive(Debug, Clone)]
pub enum Error {
    /// The API refused the call.
    Api(ApiError),
    /// A script that the call ran failed.
    Script(Box<ScriptError>),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Api(e) => e.fmt(f),
            Error::Script(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<ApiError> for Error {
    fn from(error: ApiError) -> Self {
        Error::Api(error)
    }
}

impl From<ScriptError> for Error {
    fn from(error: ScriptError) -> Self {
        Error::Script(Box::new(error))
    }
}

impl From<ApiError> for ScriptError {
    /// An error that the engine raises by itself in the middle of a frame, such as a tween of an
    /// attribute that cannot be animated.
    fn from(error: ApiError) -> Self {
        ScriptError {
            message: error.message.clone(),
            traceback: error.to_string(),
            frames: Vec::new(),
            class: ErrorClass::Error,
            raised: None,
            kind: Some(error.kind),
        }
    }
}

impl From<Error> for ScriptError {
    fn from(error: Error) -> Self {
        match error {
            Error::Api(e) => e.into(),
            Error::Script(e) => *e,
        }
    }
}

/// The result of a call that runs no script code.
pub type ApiResult<T> = std::result::Result<T, ApiError>;

/// The result of a call that may run script code.
pub type Result<T> = std::result::Result<T, Error>;
