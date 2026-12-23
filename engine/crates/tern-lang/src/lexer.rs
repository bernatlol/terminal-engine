//! Lexer: source text to tokens, with INDENT/DEDENT and f-strings split into their parts
//! (the scheme of PEP 701, so expressions inside f-strings are ordinary tokens).

use unicode_normalization::UnicodeNormalization;

use crate::ast::{BinOp, Comment, Span};
use crate::diagnostic::{Diagnostic, DiagnosticKind};
use crate::token::{Kw, Op, Tok, Token};

/// The same limits as CPython.
const MAX_BRACKETS: usize = 200;
const MAX_INDENTS: usize = 100;
const MAX_FSTRINGS: usize = 150;
const MAX_FIELD_NESTING: usize = 3;

pub(crate) struct Lexed {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
    pub blank_lines: Vec<u32>,
    /// Set when `tokens` ends in `Tok::Error`.
    pub error: Option<Box<Diagnostic>>,
    /// True when the error is a bracket that was never closed.
    pub unclosed: bool,
}

pub(crate) fn lex(source: &str, filename: &str) -> Lexed {
    let mut lexer = Lexer {
        src: source,
        filename,
        pos: 0,
        line: 1,
        line_start: 0,
        indents: vec![(0, 0)],
        brackets: Vec::new(),
        fstrings: Vec::new(),
        out: Lexed {
            tokens: Vec::new(),
            comments: Vec::new(),
            blank_lines: Vec::new(),
            error: None,
            unclosed: false,
        },
        at_line_start: true,
        has_tokens: false,
    };
    if let Err(error) = lexer.run() {
        let span = error.span;
        lexer.out.tokens.push(Token {
            tok: Tok::Error,
            span,
        });
        lexer.out.error = Some(error);
    }
    lexer.out
}

struct Bracket {
    open: u8,
    span: Span,
}

struct FString {
    quote: u8,
    triple: bool,
    raw: bool,
    start: Span,
    /// Replacement fields that are open, outermost first.
    fields: Vec<Field>,
}

struct Field {
    /// Brackets open before the `{` of the field.
    depth: usize,
    in_spec: bool,
}

type LexResult<T> = Result<T, Box<Diagnostic>>;

struct Lexer<'a> {
    src: &'a str,
    filename: &'a str,
    pos: usize,
    line: u32,
    line_start: usize,
    /// (column with tabs to 8, column with tabs as 1) of each open block.
    indents: Vec<(u32, u32)>,
    brackets: Vec<Bracket>,
    fstrings: Vec<FString>,
    out: Lexed,
    at_line_start: bool,
    /// Whether the current logical line has produced any token.
    has_tokens: bool,
}

pub(crate) fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic() || (!c.is_ascii() && unicode_ident::is_xid_start(c))
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric() || (!c.is_ascii() && unicode_ident::is_xid_continue(c))
}

impl<'a> Lexer<'a> {
    fn byte(&self, ahead: usize) -> u8 {
        *self.src.as_bytes().get(self.pos + ahead).unwrap_or(&0)
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }

    /// Length of the line break at `pos + ahead`, or 0.
    fn newline_len(&self, ahead: usize) -> usize {
        match self.byte(ahead) {
            b'\n' => 1,
            b'\r' if self.byte(ahead + 1) == b'\n' => 2,
            b'\r' => 1,
            _ => 0,
        }
    }

    fn consume_newline(&mut self) {
        self.pos += self.newline_len(0);
        self.line += 1;
        self.line_start = self.pos;
    }

    fn here(&self) -> Span {
        Span {
            start: self.pos as u32,
            end: self.pos as u32,
            line: self.line,
        }
    }

    fn since(&self, start: Span) -> Span {
        Span {
            end: self.pos as u32,
            ..start
        }
    }

    /// Span of the character at the cursor.
    fn char_span(&self) -> Span {
        let len = self.peek_char().map_or(0, char::len_utf8);
        Span {
            end: (self.pos + len) as u32,
            ..self.here()
        }
    }

    fn error_as(
        &self,
        kind: DiagnosticKind,
        span: Span,
        message: impl Into<String>,
    ) -> Box<Diagnostic> {
        Box::new(Diagnostic::new(
            kind,
            message,
            self.filename,
            self.src,
            span,
        ))
    }

    fn error(&self, span: Span, message: impl Into<String>) -> Box<Diagnostic> {
        self.error_as(DiagnosticKind::SyntaxError, span, message)
    }

    fn help(&self, span: Span, message: impl Into<String>, help: &str) -> Box<Diagnostic> {
        let mut error = self.error(span, message);
        *error = (*error).clone().with_help(help);
        error
    }

    /// Adds a token that started at `start` and ends at the cursor.
    fn push(&mut self, tok: Tok, start: Span) {
        let span = self.since(start);
        self.out.tokens.push(Token { tok, span });
        self.has_tokens = true;
    }

    /// Adds a layout token (NEWLINE, INDENT, DEDENT, END).
    fn push_layout(&mut self, tok: Tok, span: Span) {
        self.out.tokens.push(Token { tok, span });
    }

    fn run(&mut self) -> LexResult<()> {
        if self.src.starts_with('\u{feff}') {
            self.pos = 3;
            self.line_start = 3;
        }
        if let Some(at) = self.src.find('\0') {
            let before = &self.src[..at];
            let span = Span {
                start: at as u32,
                end: at as u32 + 1,
                line: before.matches('\n').count() as u32 + 1,
            };
            return Err(self.error(span, "source code cannot contain null bytes"));
        }
        loop {
            if let Some(f) = self.fstrings.last()
                && f.fields.last().is_none_or(|field| field.in_spec)
            {
                self.fstring_literal()?;
                continue;
            }
            if self.at_line_start && self.brackets.is_empty() {
                self.indentation()?;
            }
            while matches!(self.byte(0), b' ' | b'\t' | 0x0c) {
                self.pos += 1;
            }
            if self.at_end() {
                return self.finish();
            }
            self.token()?;
        }
    }

    fn finish(&mut self) -> LexResult<()> {
        if let Some(bracket) = self.brackets.last() {
            self.out.unclosed = true;
            let message = if self.fstrings.is_empty() {
                format!("'{}' was never closed", bracket.open as char)
            } else {
                "f-string: expecting '}'".to_string()
            };
            return Err(self.error(bracket.span, message));
        }
        let end = self.here();
        if self.has_tokens {
            self.push_layout(Tok::Newline, end);
            self.has_tokens = false;
        }
        while self.indents.len() > 1 {
            self.indents.pop();
            self.push_layout(Tok::Dedent, end);
        }
        self.push_layout(Tok::End, end);
        Ok(())
    }

    /// Reads the indentation of the next non-blank line and emits INDENT or DEDENT tokens.
    fn indentation(&mut self) -> LexResult<()> {
        loop {
            let start = self.here();
            let (mut col, mut altcol) = (0u32, 0u32);
            // In a continued line, the column of the first backslash that is not at column 0 decides
            // the indentation (CPython's rule).
            let mut continued = 0;
            loop {
                match self.byte(0) {
                    b' ' => {
                        col += 1;
                        altcol += 1;
                        self.pos += 1;
                    }
                    b'\t' => {
                        col = (col / 8 + 1) * 8;
                        altcol += 1;
                        self.pos += 1;
                    }
                    0x0c => {
                        col = 0;
                        altcol = 0;
                        self.pos += 1;
                    }
                    b'\\' if self.newline_len(1) > 0 => {
                        if continued == 0 {
                            continued = col;
                        }
                        self.pos += 1;
                        self.consume_newline();
                        if self.at_end() {
                            return Err(self.error(self.here(), "unexpected EOF while parsing"));
                        }
                    }
                    _ => break,
                }
            }
            if self.at_end() {
                self.at_line_start = false;
                return Ok(());
            }
            // Lines with only a comment or nothing do not count.
            if self.byte(0) == b'#' {
                self.comment();
                if self.at_end() {
                    self.at_line_start = false;
                    return Ok(());
                }
                self.consume_newline();
                continue;
            }
            if self.newline_len(0) > 0 {
                self.out.blank_lines.push(self.line);
                self.consume_newline();
                continue;
            }
            if continued != 0 {
                (col, altcol) = (continued, continued);
            }
            self.at_line_start = false;
            return self.change_indent(col, altcol, self.since(start));
        }
    }

    fn change_indent(&mut self, col: u32, altcol: u32, span: Span) -> LexResult<()> {
        let tab_error = |lexer: &Self| {
            lexer.error_as(
                DiagnosticKind::TabError,
                span,
                "inconsistent use of tabs and spaces in indentation",
            )
        };
        let (top, alttop) = *self.indents.last().unwrap_or(&(0, 0));
        if col == top {
            if altcol != alttop {
                return Err(tab_error(self));
            }
        } else if col > top {
            if self.indents.len() >= MAX_INDENTS {
                return Err(self.error_as(
                    DiagnosticKind::IndentationError,
                    span,
                    "too many levels of indentation",
                ));
            }
            if altcol <= alttop {
                return Err(tab_error(self));
            }
            self.indents.push((col, altcol));
            self.push_layout(Tok::Indent, span);
        } else {
            while self.indents.len() > 1 && self.indents.last().is_some_and(|&(c, _)| col < c) {
                self.indents.pop();
                self.push_layout(Tok::Dedent, span);
            }
            let (top, alttop) = *self.indents.last().unwrap_or(&(0, 0));
            if col != top {
                return Err(self.error_as(
                    DiagnosticKind::IndentationError,
                    span,
                    "unindent does not match any outer indentation level",
                ));
            }
            if altcol != alttop {
                return Err(tab_error(self));
            }
        }
        Ok(())
    }

    fn comment(&mut self) {
        let start = self.here();
        let column = (self.pos - self.line_start) as u32;
        let own_line = self.src[self.line_start..self.pos]
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t' | 0x0c));
        while !self.at_end() && self.newline_len(0) == 0 {
            self.pos += 1;
        }
        let span = self.since(start);
        self.out.comments.push(Comment {
            span,
            text: self.src[span.range()].trim_end().to_string(),
            own_line,
            column,
        });
    }

    fn token(&mut self) -> LexResult<()> {
        let Some(c) = self.peek_char() else {
            return Ok(());
        };
        match c {
            '#' => {
                self.comment();
                Ok(())
            }
            '\\' => {
                if self.newline_len(1) == 0 {
                    return Err(self.error(
                        self.char_span(),
                        "unexpected character after line continuation character",
                    ));
                }
                self.pos += 1;
                self.consume_newline();
                if self.at_end() {
                    return Err(self.error(self.here(), "unexpected EOF while parsing"));
                }
                Ok(())
            }
            '\n' | '\r' => {
                if self.brackets.is_empty() {
                    let mut span = self.here();
                    span.end += self.newline_len(0) as u32;
                    if self.has_tokens {
                        self.push_layout(Tok::Newline, span);
                        self.has_tokens = false;
                    }
                    self.at_line_start = true;
                }
                self.consume_newline();
                Ok(())
            }
            '0'..='9' => self.number(),
            '.' if self.byte(1).is_ascii_digit() => self.number(),
            '"' | '\'' => self.string(self.here(), false),
            c if is_ident_start(c) => self.word(),
            _ => self.operator(c),
        }
    }

    /// A name, a keyword or the prefix of a string.
    fn word(&mut self) -> LexResult<()> {
        let start = self.here();
        while let Some(c) = self.peek_char()
            && is_ident_continue(c)
        {
            self.pos += c.len_utf8();
        }
        let word = &self.src[start.start as usize..self.pos];
        if word.len() <= 2 && matches!(self.byte(0), b'"' | b'\'') {
            let prefix = word.to_ascii_lowercase();
            let span = self.since(start);
            match prefix.as_str() {
                "r" => return self.string(start, true),
                "f" => return self.fstring_start(start, false),
                "rf" | "fr" => return self.fstring_start(start, true),
                "b" | "br" | "rb" => {
                    return Err(self.error(span, "bytes literals are not supported in Tern"));
                }
                "u" => {
                    return Err(self.help(
                        span,
                        "the 'u' string prefix is not supported in Tern",
                        "every string is already Unicode: remove the 'u'",
                    ));
                }
                "t" | "tr" | "rt" => {
                    return Err(self.error(
                        span,
                        "template strings (t-strings) are not supported in Tern",
                    ));
                }
                _ => {}
            }
        }
        let tok = match Kw::from_word(word) {
            Some(kw) => Tok::Kw(kw),
            None if word.is_ascii() => Tok::Name(word.to_string()),
            None => Tok::Name(word.nfkc().collect()),
        };
        self.push(tok, start);
        Ok(())
    }

    /// Consumes `digit (_? digit)*`. Returns false if there is no digit.
    fn digits(&mut self, radix: u32) -> bool {
        if !(self.byte(0) as char).is_digit(radix) {
            return false;
        }
        loop {
            if (self.byte(0) as char).is_digit(radix) {
                self.pos += 1;
            } else if self.byte(0) == b'_' && (self.byte(1) as char).is_digit(radix) {
                self.pos += 2;
            } else {
                return true;
            }
        }
    }

    /// Span of the whole malformed word that starts at `start`, for errors.
    fn rest_of_word(&mut self, start: Span) -> Span {
        while let Some(c) = self.peek_char()
            && is_ident_continue(c)
        {
            self.pos += c.len_utf8();
        }
        self.since(start)
    }

    /// A number cannot run into a name, except for the keywords CPython still accepts there, as in
    /// `1if x else 2`.
    fn number_may_end_here(&self) -> bool {
        if !self.peek_char().is_some_and(is_ident_continue) {
            return true;
        }
        let rest = &self.src[self.pos..];
        ["and", "else", "for", "in", "not", "or", "is", "if"]
            .iter()
            .any(|kw| {
                rest.strip_prefix(kw)
                    .is_some_and(|after| !after.starts_with(is_ident_continue))
            })
    }

    fn number(&mut self) -> LexResult<()> {
        let start = self.here();
        let radix = match (self.byte(0), self.byte(1)) {
            (b'0', b'x' | b'X') => 16,
            (b'0', b'o' | b'O') => 8,
            (b'0', b'b' | b'B') => 2,
            _ => 10,
        };
        let mut is_float = false;
        let what = match radix {
            16 => "hexadecimal",
            8 => "octal",
            2 => "binary",
            _ => "decimal",
        };
        if radix != 10 {
            self.pos += 2;
            if self.byte(0) == b'_' {
                self.pos += 1;
            }
            if !self.digits(radix) || !self.number_may_end_here() {
                let span = self.rest_of_word(start);
                return Err(self.error(span, format!("invalid {what} literal")));
            }
        } else {
            self.digits(10);
            if self.byte(0) == b'.' {
                is_float = true;
                self.pos += 1;
                self.digits(10);
            }
            if matches!(self.byte(0), b'e' | b'E') {
                let sign = usize::from(matches!(self.byte(1), b'+' | b'-'));
                if self.byte(1 + sign).is_ascii_digit() {
                    is_float = true;
                    self.pos += 1 + sign;
                    self.digits(10);
                }
            }
            if matches!(self.byte(0), b'j' | b'J') {
                self.pos += 1;
                return Err(self.error(
                    self.since(start),
                    "complex numbers are not supported in Tern",
                ));
            }
            if !self.number_may_end_here() {
                let span = self.rest_of_word(start);
                return Err(self.error(span, "invalid decimal literal"));
            }
        }

        let span = self.since(start);
        let text: String = self.src[span.range()]
            .chars()
            .filter(|&c| c != '_')
            .collect();
        let tok = if is_float {
            match text.parse::<f64>() {
                Ok(value) => Tok::Float(value),
                Err(_) => return Err(self.error(span, "invalid decimal literal")),
            }
        } else {
            if radix == 10
                && text.len() > 1
                && text.starts_with('0')
                && text.bytes().any(|b| b != b'0')
            {
                return Err(self.error(
                    span,
                    "leading zeros in decimal integer literals are not permitted; use an 0o prefix for octal integers",
                ));
            }
            let digits = if radix == 10 { &text[..] } else { &text[2..] };
            match u64::from_str_radix(digits, radix) {
                Ok(value) if value <= 1 << 63 => Tok::Int(value),
                _ => return Err(self.error(span, TOO_LARGE)),
            }
        };
        self.push(tok, start);
        Ok(())
    }

    fn is_closing_quote(&self, quote: u8, triple: bool) -> bool {
        self.byte(0) == quote && (!triple || (self.byte(1) == quote && self.byte(2) == quote))
    }

    fn unterminated(&self, start: Span, triple: bool, what: &str) -> Box<Diagnostic> {
        let triple = if triple { "triple-quoted " } else { "" };
        self.error(
            start,
            format!(
                "unterminated {triple}{what} literal (detected at line {})",
                self.line
            ),
        )
    }

    fn string(&mut self, start: Span, raw: bool) -> LexResult<()> {
        let quote = self.byte(0);
        let triple = self.byte(1) == quote && self.byte(2) == quote;
        self.pos += if triple { 3 } else { 1 };
        let opening = self.since(start);
        let mut value = String::new();
        loop {
            if self.at_end() || (!triple && self.newline_len(0) > 0) {
                // `f"{x"` reads the closing quote of the f-string as the start of a string.
                if self.fstrings.iter().any(|f| f.quote == quote && !f.triple) {
                    return Err(self.error(opening, "f-string: expecting '}'"));
                }
                return Err(self.unterminated(opening, triple, "string"));
            }
            if self.is_closing_quote(quote, triple) {
                self.pos += if triple { 3 } else { 1 };
                break;
            }
            if self.newline_len(0) > 0 {
                value.push('\n');
                self.consume_newline();
            } else if self.byte(0) == b'\\' {
                if raw {
                    self.raw_backslash(&mut value);
                } else {
                    self.escape(&mut value)?;
                }
            } else if let Some(c) = self.peek_char() {
                value.push(c);
                self.pos += c.len_utf8();
            }
        }
        self.push(Tok::Str(value), start);
        Ok(())
    }

    /// In a raw string the backslash stays, and also keeps the next quote from ending the string.
    fn raw_backslash(&mut self, value: &mut String) {
        value.push('\\');
        self.pos += 1;
        if matches!(self.byte(0), b'\\' | b'\'' | b'"') {
            value.push(self.byte(0) as char);
            self.pos += 1;
        } else if self.newline_len(0) > 0 {
            value.push('\n');
            self.consume_newline();
        }
    }

    fn hex_escape(&mut self, start: Span, len: usize, name: &str) -> LexResult<char> {
        let mut code = 0u32;
        for _ in 0..len {
            let Some(digit) = (self.byte(0) as char).to_digit(16) else {
                return Err(self.error(
                    self.since(start),
                    format!("(unicode error) truncated {name} escape"),
                ));
            };
            code = code * 16 + digit;
            self.pos += 1;
        }
        self.code_point(start, code)
    }

    fn code_point(&self, start: Span, code: u32) -> LexResult<char> {
        match char::from_u32(code) {
            Some(c) => Ok(c),
            None if (0xD800..=0xDFFF).contains(&code) => Err(self.error(
                self.since(start),
                "surrogate code points are not supported in Tern strings",
            )),
            None => Err(self.error(
                self.since(start),
                "(unicode error) illegal Unicode character",
            )),
        }
    }

    /// Decodes the escape sequence at the cursor, which is on its backslash.
    fn escape(&mut self, value: &mut String) -> LexResult<()> {
        let start = self.here();
        self.pos += 1;
        if self.newline_len(0) > 0 {
            self.consume_newline();
            return Ok(());
        }
        let c = self.byte(0);
        let simple = match c {
            b'\\' => Some('\\'),
            b'\'' => Some('\''),
            b'"' => Some('"'),
            b'a' => Some('\x07'),
            b'b' => Some('\x08'),
            b'f' => Some('\x0c'),
            b'n' => Some('\n'),
            b'r' => Some('\r'),
            b't' => Some('\t'),
            b'v' => Some('\x0b'),
            _ => None,
        };
        if let Some(decoded) = simple {
            value.push(decoded);
            self.pos += 1;
            return Ok(());
        }
        match c {
            b'0'..=b'7' => {
                let mut code = 0;
                for _ in 0..3 {
                    let Some(digit) = (self.byte(0) as char).to_digit(8) else {
                        break;
                    };
                    code = code * 8 + digit;
                    self.pos += 1;
                }
                value.push(self.code_point(start, code)?);
            }
            b'x' | b'u' | b'U' => {
                self.pos += 1;
                let (len, name) = match c {
                    b'x' => (2, "\\xXX"),
                    b'u' => (4, "\\uXXXX"),
                    _ => (8, "\\UXXXXXXXX"),
                };
                value.push(self.hex_escape(start, len, name)?);
            }
            b'N' => {
                self.pos += 1;
                return Err(self.help(
                    self.since(start),
                    "\\N{...} escapes are not supported yet",
                    "write the character itself, or use \\u or \\U",
                ));
            }
            // Python keeps the backslash of an unknown escape.
            _ => value.push('\\'),
        }
        Ok(())
    }

    fn fstring_start(&mut self, start: Span, raw: bool) -> LexResult<()> {
        let quote = self.byte(0);
        let triple = self.byte(1) == quote && self.byte(2) == quote;
        self.pos += if triple { 3 } else { 1 };
        if self.fstrings.len() >= MAX_FSTRINGS {
            return Err(self.error(self.since(start), "too many nested f-strings"));
        }
        self.push(Tok::FStringStart, start);
        self.fstrings.push(FString {
            quote,
            triple,
            raw,
            start: self.since(start),
            fields: Vec::new(),
        });
        Ok(())
    }

    /// Reads the literal text of an f-string (or of a format specification) up to the next field
    /// boundary or the closing quote.
    fn fstring_literal(&mut self) -> LexResult<()> {
        let Some(f) = self.fstrings.last() else {
            return Ok(());
        };
        let (quote, triple, raw, opening) = (f.quote, f.triple, f.raw, f.start);
        let in_spec = !f.fields.is_empty();
        let start = self.here();
        let mut text = String::new();
        loop {
            if self.at_end() {
                return Err(self.unterminated(opening, triple, "f-string"));
            }
            if self.is_closing_quote(quote, triple) {
                if in_spec {
                    return Err(self.error(self.char_span(), "f-string: expecting '}'"));
                }
                self.flush_literal(text, start);
                let end = self.here();
                self.pos += if triple { 3 } else { 1 };
                self.fstrings.pop();
                self.push(Tok::FStringEnd, end);
                return Ok(());
            }
            match self.byte(0) {
                b'{' if !in_spec && self.byte(1) == b'{' => {
                    text.push('{');
                    self.pos += 2;
                }
                b'{' => {
                    self.flush_literal(text, start);
                    let brace = self.here();
                    self.open_bracket()?;
                    self.push(Tok::Op(Op::LBrace), brace);
                    let depth = self.brackets.len() - 1;
                    let too_deep = self
                        .fstrings
                        .last()
                        .is_some_and(|f| f.fields.len() >= MAX_FIELD_NESTING);
                    if too_deep {
                        return Err(self.error(brace, "f-string: expressions nested too deeply"));
                    }
                    if let Some(f) = self.fstrings.last_mut() {
                        f.fields.push(Field {
                            depth,
                            in_spec: false,
                        });
                    }
                    return Ok(());
                }
                b'}' if in_spec => {
                    self.flush_literal(text, start);
                    let brace = self.here();
                    self.pos += 1;
                    self.close_field();
                    self.push(Tok::Op(Op::RBrace), brace);
                    return Ok(());
                }
                b'}' if self.byte(1) == b'}' => {
                    text.push('}');
                    self.pos += 2;
                }
                b'}' => {
                    return Err(self.error(self.char_span(), "f-string: single '}' is not allowed"));
                }
                b'\n' | b'\r' => {
                    if !triple {
                        if in_spec {
                            return Err(self.error(
                                self.char_span(),
                                "f-string: newlines are not allowed in format specifiers for single quoted f-strings",
                            ));
                        }
                        return Err(self.unterminated(opening, triple, "f-string"));
                    }
                    text.push('\n');
                    self.consume_newline();
                }
                // `\{` is a backslash followed by an ordinary brace.
                b'\\' if matches!(self.byte(1), b'{' | b'}') => {
                    text.push('\\');
                    self.pos += 1;
                }
                b'\\' if raw => self.raw_backslash(&mut text),
                b'\\' => self.escape(&mut text)?,
                _ => {
                    if let Some(c) = self.peek_char() {
                        text.push(c);
                        self.pos += c.len_utf8();
                    }
                }
            }
        }
    }

    fn flush_literal(&mut self, text: String, start: Span) {
        if !text.is_empty() {
            self.push(Tok::FStringMiddle(text), start);
        }
    }

    fn open_bracket(&mut self) -> LexResult<()> {
        let span = self.char_span();
        if self.brackets.len() >= MAX_BRACKETS {
            return Err(self.error(span, "too many nested parentheses"));
        }
        self.brackets.push(Bracket {
            open: self.byte(0),
            span,
        });
        self.pos += 1;
        Ok(())
    }

    fn close_field(&mut self) {
        self.brackets.pop();
        if let Some(f) = self.fstrings.last_mut() {
            f.fields.pop();
        }
    }

    /// The field being lexed, when the cursor is inside an expression of an f-string and not inside
    /// any bracket of that expression.
    fn top_level_of_field(&self) -> bool {
        self.fstrings
            .last()
            .and_then(|f| f.fields.last())
            .is_some_and(|field| !field.in_spec && self.brackets.len() == field.depth + 1)
    }

    fn operator(&mut self, c: char) -> LexResult<()> {
        let start = self.here();
        if self.top_level_of_field() {
            // Here `:` starts the format specification, even in `{x:=^10}`.
            let tok = match c {
                ':' => {
                    if let Some(field) = self.fstrings.last_mut().and_then(|f| f.fields.last_mut())
                    {
                        field.in_spec = true;
                    }
                    Some(Op::Colon)
                }
                '!' if self.byte(1) != b'=' => Some(Op::Bang),
                '}' => {
                    self.close_field();
                    Some(Op::RBrace)
                }
                _ => None,
            };
            if let Some(op) = tok {
                self.pos += 1;
                self.push(Tok::Op(op), start);
                return Ok(());
            }
        }

        match c {
            '(' | '[' | '{' => {
                self.open_bracket()?;
                let op = match c {
                    '(' => Op::LParen,
                    '[' => Op::LBracket,
                    _ => Op::LBrace,
                };
                self.push(Tok::Op(op), start);
                return Ok(());
            }
            ')' | ']' | '}' => {
                let span = self.char_span();
                let Some(bracket) = self.brackets.last() else {
                    return Err(self.error(span, format!("unmatched '{c}'")));
                };
                let (expected, op) = match bracket.open {
                    b'(' => (')', Op::RParen),
                    b'[' => (']', Op::RBracket),
                    _ => ('}', Op::RBrace),
                };
                if c != expected {
                    let line = if bracket.span.line != self.line {
                        format!(" on line {}", bracket.span.line)
                    } else {
                        String::new()
                    };
                    return Err(self.error(
                        span,
                        format!(
                            "closing parenthesis '{c}' does not match opening parenthesis '{}'{line}",
                            bracket.open as char
                        ),
                    ));
                }
                self.brackets.pop();
                self.pos += 1;
                self.push(Tok::Op(op), start);
                return Ok(());
            }
            _ => {}
        }

        let rest = &self.src[self.pos..];
        if rest.starts_with("<>") {
            self.pos += 2;
            return Err(self.help(
                self.since(start),
                "invalid syntax",
                "use '!=' instead of '<>'",
            ));
        }
        let three = |text: &str| rest.starts_with(text);
        let (tok, len) = if three("**=") {
            (Tok::Aug(BinOp::Pow), 3)
        } else if three("//=") {
            (Tok::Aug(BinOp::FloorDiv), 3)
        } else if three("<<=") {
            (Tok::Aug(BinOp::LShift), 3)
        } else if three(">>=") {
            (Tok::Aug(BinOp::RShift), 3)
        } else if three("...") {
            (Tok::Op(Op::Ellipsis), 3)
        } else {
            let two = match rest.as_bytes().get(..2) {
                Some(b"**") => Some(Tok::Op(Op::DoubleStar)),
                Some(b"//") => Some(Tok::Op(Op::DoubleSlash)),
                Some(b"<<") => Some(Tok::Op(Op::LShift)),
                Some(b">>") => Some(Tok::Op(Op::RShift)),
                Some(b"==") => Some(Tok::Op(Op::Eq)),
                Some(b"!=") => Some(Tok::Op(Op::NotEq)),
                Some(b"<=") => Some(Tok::Op(Op::LtE)),
                Some(b">=") => Some(Tok::Op(Op::GtE)),
                Some(b"->") => Some(Tok::Op(Op::Arrow)),
                Some(b":=") => Some(Tok::Op(Op::Walrus)),
                Some(b"+=") => Some(Tok::Aug(BinOp::Add)),
                Some(b"-=") => Some(Tok::Aug(BinOp::Sub)),
                Some(b"*=") => Some(Tok::Aug(BinOp::Mul)),
                Some(b"/=") => Some(Tok::Aug(BinOp::Div)),
                Some(b"%=") => Some(Tok::Aug(BinOp::Mod)),
                Some(b"@=") => Some(Tok::Aug(BinOp::MatMul)),
                Some(b"&=") => Some(Tok::Aug(BinOp::BitAnd)),
                Some(b"|=") => Some(Tok::Aug(BinOp::BitOr)),
                Some(b"^=") => Some(Tok::Aug(BinOp::BitXor)),
                _ => None,
            };
            if let Some(tok) = two {
                (tok, 2)
            } else {
                let op = match c {
                    ':' => Op::Colon,
                    ',' => Op::Comma,
                    ';' => Op::Semi,
                    '.' => Op::Dot,
                    '=' => Op::Assign,
                    '<' => Op::Lt,
                    '>' => Op::Gt,
                    '+' => Op::Plus,
                    '-' => Op::Minus,
                    '*' => Op::Star,
                    '/' => Op::Slash,
                    '%' => Op::Percent,
                    '@' => Op::At,
                    '&' => Op::Amp,
                    '|' => Op::Pipe,
                    '^' => Op::Caret,
                    '~' => Op::Tilde,
                    '!' => Op::Bang,
                    _ => return Err(self.bad_character(c)),
                };
                (Tok::Op(op), 1)
            }
        };
        self.pos += len;
        self.push(tok, start);
        Ok(())
    }

    fn bad_character(&self, c: char) -> Box<Diagnostic> {
        let span = self.char_span();
        let code = c as u32;
        if c.is_control() || c.is_whitespace() {
            return self.error(
                span,
                format!("invalid non-printable character U+{code:04X}"),
            );
        }
        let message = format!("invalid character '{c}' (U+{code:04X})");
        match c {
            '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}' => {
                self.help(span, message, "use straight quotes: ' or \"")
            }
            _ => self.error(span, message),
        }
    }
}

pub(crate) const TOO_LARGE: &str = "integer literal is too large: Tern integers are 64-bit";
