//! Loaded code: the compiler output with its constants turned into values.

use std::rc::Rc;

use crate::ast::Span;
use crate::bytecode::{CodeKind, Handler, Instr, Signature, Suspends};

use super::cache::Site;
use super::value::Value;

/// The text a code object was compiled from, for tracebacks.
#[derive(Debug)]
pub struct SourceFile {
    name: String,
    text: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(name: &str, text: &str) -> SourceFile {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        SourceFile {
            name: name.to_string(),
            text,
            line_starts,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The 1-based line, without its end. Empty when out of range.
    pub fn line(&self, number: u32) -> &str {
        let Some(index) = (number as usize).checked_sub(1) else {
            return "";
        };
        let Some(&start) = self.line_starts.get(index) else {
            return "";
        };
        let end = self
            .line_starts
            .get(index + 1)
            .map_or(self.text.len(), |&next| next - 1);
        &self.text[start..end]
    }
}

#[derive(Debug)]
pub struct Code {
    pub name: Rc<str>,
    pub qualname: Rc<str>,
    /// The docstring as a string, or `None`.
    pub doc: Value,
    pub kind: CodeKind,
    pub suspends: Suspends,
    pub instrs: Box<[Instr]>,
    pub spans: Box<[Span]>,
    pub consts: Box<[Value]>,
    pub names: Box<[Rc<str>]>,
    /// The inline cache of each name, for the instructions that read and write attributes.
    pub sites: Box<[Site]>,
    pub kwnames: Box<[Box<[Rc<str>]>]>,
    pub children: Box<[Rc<Code>]>,
    pub signature: Signature,
    pub slot_names: Box<[Rc<str>]>,
    pub free: u32,
    pub outer_locals: Box<[u32]>,
    pub cells: Box<[u32]>,
    pub handlers: Box<[Handler]>,
    pub source: Rc<SourceFile>,
    /// Code of the standard library: it does not show in tracebacks.
    pub hidden: bool,
}

impl Code {
    /// The innermost handler that covers the instruction.
    pub fn handler(&self, at: usize) -> Option<Handler> {
        self.handlers
            .iter()
            .find(|h| (h.start as usize..h.end as usize).contains(&at))
            .copied()
    }
}
