//! Developer tools for Tern: the checks behind `tern check` and the language server behind `tern lsp`.
//!
//! Everything here works from the public front end of `tern-lang` and never runs a script.

mod analyze;
mod complete;
mod names;
mod server;
mod text;
mod types;

pub use analyze::{Problem, check};
pub use complete::{Completion, CompletionKind, complete};
pub use server::{format_source, serve, serve_stdio};
pub use text::LineIndex;
