//! Developer tools for Tern: the checks behind `tern check` and the language server behind `tern lsp`.
//!
//! Everything here works from the public front end of `tern-lang` and never runs a script.

mod analyze;
mod api;
mod complete;
mod imports;
mod names;
mod navigate;
mod project;
mod runtime;
mod scan;
mod server;
mod symbols;
mod text;
mod types;

pub use analyze::{Problem, check, check_in};
pub use api::{Api, Entry, EntryKind, api, doc};
pub use complete::{Completion, CompletionKind, complete, complete_in};
pub use navigate::{Definition, Hover, definition, hover};
pub use server::{format_source, serve, serve_stdio};
pub use text::LineIndex;
