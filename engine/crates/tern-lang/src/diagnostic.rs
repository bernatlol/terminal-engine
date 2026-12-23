//! Error messages with their position and an underline of the offending text.

use std::fmt;

use crate::ast::Span;

/// The Python exception a diagnostic corresponds to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    SyntaxError,
    IndentationError,
    TabError,
    /// A construct that is valid Python but this version of Tern does not run yet.
    NotImplementedError,
}

impl fmt::Display for DiagnosticKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DiagnosticKind::SyntaxError => "SyntaxError",
            DiagnosticKind::IndentationError => "IndentationError",
            DiagnosticKind::TabError => "TabError",
            DiagnosticKind::NotImplementedError => "NotImplementedError",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub kind: DiagnosticKind,
    pub message: String,
    pub filename: String,
    pub span: Span,
    /// 1-based line.
    pub line: u32,
    /// 1-based column, counted in characters.
    pub column: u32,
    pub help: Option<String>,
}

impl Diagnostic {
    pub(crate) fn new(
        kind: DiagnosticKind,
        message: impl Into<String>,
        filename: &str,
        source: &str,
        span: Span,
    ) -> Diagnostic {
        let start = floor_boundary(source, span.start as usize);
        let line_start = line_start(source, start);
        Diagnostic {
            kind,
            message: message.into(),
            filename: filename.to_string(),
            span,
            line: span.line,
            column: source[line_start..start].chars().count() as u32 + 1,
            help: None,
        }
    }

    pub(crate) fn with_help(mut self, help: impl Into<String>) -> Diagnostic {
        self.help = Some(help.into());
        self
    }

    /// A multi-line report that quotes the offending line. `source` must be the text that was parsed.
    pub fn render(&self, source: &str) -> String {
        const BEFORE: usize = 80;
        const SHOWN: usize = 120;

        let start = floor_boundary(source, self.span.start as usize);
        let end = floor_boundary(source, self.span.end as usize).max(start);
        let line_start = line_start(source, start);
        let line_end = source[start..]
            .find(['\n', '\r'])
            .map_or(source.len(), |i| start + i);

        let mut prefix = printable(&source[line_start..start]);
        let underlined = printable(&source[start..end.min(line_end)]);
        let rest = printable(&source[end.min(line_end)..line_end]);
        let carets = width(&underlined).max(1);

        // Very long lines are cut around the error.
        if prefix.chars().count() > BEFORE {
            let skip = prefix.chars().count() - BEFORE;
            prefix = format!("...{}", prefix.chars().skip(skip).collect::<String>());
        }
        let shown: String = format!("{prefix}{underlined}{rest}")
            .chars()
            .take(SHOWN + prefix.chars().count())
            .collect();

        let number = self.line.to_string();
        let pad = " ".repeat(number.len());
        let mut out = format!(
            "{}: {}\n{pad}--> {}:{}:{}\n{pad} |\n{number} | {shown}\n{pad} | {}{}\n",
            self.kind,
            self.message,
            self.filename,
            self.line,
            self.column,
            " ".repeat(width(&prefix)),
            "^".repeat(carets.min(SHOWN)),
        );
        if let Some(help) = &self.help {
            out.push_str(&format!("{pad} = help: {help}\n"));
        }
        out
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}: {}",
            self.filename, self.line, self.column, self.kind, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}

fn floor_boundary(source: &str, mut at: usize) -> usize {
    at = at.min(source.len());
    while !source.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn line_start(source: &str, at: usize) -> usize {
    let start = source[..at].rfind(['\n', '\r']).map_or(0, |i| i + 1);
    // A byte order mark is not part of the first line.
    if start == 0 && at >= 3 && source.starts_with('\u{feff}') {
        3
    } else {
        start
    }
}

/// Tabs become spaces, and control characters can never reach the terminal.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

/// Terminal columns taken by the text: East Asian wide characters and emoji take two.
fn width(text: &str) -> usize {
    text.chars()
        .map(|c| match c as u32 {
            0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x3FFFD => 2,
            _ => 1,
        })
        .sum()
}
