//! All the problems of one file: what the parser rejects, what the compiler rejects, the names
//! that nothing defines and the literals that do not fit their annotation.

use std::fmt::Write;
use std::path::Path;

use tern_lang::{Diagnostic, DiagnosticKind, Span};

use crate::imports;
use crate::names;
use crate::text::LineIndex;
use crate::types;

/// One error in a source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The Python exception it corresponds to, such as `SyntaxError` or `NameError`.
    pub kind: String,
    pub message: String,
    pub span: Span,
    pub help: Option<String>,
}

impl Problem {
    /// The same report that `tern run` prints for its errors.
    pub fn render(&self, filename: &str, source: &str) -> String {
        const SHOWN: usize = 160;
        let index = LineIndex::new(source);
        let (line, column) = index.line_and_column(source, self.span.start as usize);
        let text = index.line_text(source, line);
        let printable = |s: &str| -> String {
            s.chars()
                .flat_map(|c| match c {
                    '\t' => vec![' '; 4],
                    c if c.is_control() => vec!['\u{fffd}'],
                    c => vec![c],
                })
                .collect()
        };
        let prefix: String = printable(&text.chars().take(column).collect::<String>());
        let start = index.floor(source, self.span.start as usize);
        let end = index.floor(source, self.span.end as usize).max(start);
        let marked = source[start..end].lines().next().unwrap_or_default();
        let carets = printable(marked).chars().count().clamp(1, SHOWN);
        let number = (line + 1).to_string();
        let pad = " ".repeat(number.len());
        let mut out = format!(
            "{}: {}\n{pad}--> {}:{}:{}\n{pad} |\n",
            self.kind,
            self.message,
            filename,
            number,
            column + 1
        );
        if prefix.chars().count() < SHOWN {
            let shown: String = printable(text).chars().take(SHOWN).collect();
            let _ = writeln!(out, "{number} | {shown}");
            let _ = writeln!(
                out,
                "{pad} | {}{}",
                " ".repeat(prefix.chars().count()),
                "^".repeat(carets)
            );
        }
        if let Some(help) = &self.help {
            let _ = writeln!(out, "{pad} = help: {help}");
        }
        out
    }
}

impl From<&Diagnostic> for Problem {
    fn from(d: &Diagnostic) -> Problem {
        Problem {
            kind: d.kind.to_string(),
            message: d.message.clone(),
            span: d.span,
            help: d.help.clone(),
        }
    }
}

/// Checks a whole file without running it.
///
/// Syntax errors come first: names and annotations are only looked at when the file parses. Constructs that the
/// compiler does not run yet (`NotImplementedError`) are not reported, because the file itself is
/// right.
pub fn check(source: &str, filename: &str) -> Vec<Problem> {
    check_in(source, filename, None)
}

/// The same for a file of this folder: the modules of the project that it imports are then looked
/// for too.
pub fn check_in(source: &str, filename: &str, folder: Option<&Path>) -> Vec<Problem> {
    let module = match tern_lang::parse(source, filename) {
        Ok(module) => module,
        Err(errors) => return errors.iter().map(Problem::from).collect(),
    };
    let mut problems = Vec::new();
    if let Err(error) = tern_lang::compile(&module)
        && error.kind != DiagnosticKind::NotImplementedError
    {
        problems.push(Problem::from(&*error));
    }
    problems.extend(names::undefined_names(&module));
    problems.extend(types::mismatched_types(&module, source));
    problems.extend(imports::wrong_names(&module, source, folder));
    problems.sort_by_key(|p| p.span.start);
    problems
}
