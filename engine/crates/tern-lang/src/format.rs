//! Turns a tree back into source code.
//!
//! The output has four-space indentation, PEP 8 spacing and only the parentheses that are needed.
//! What the author wrote is kept where the tree alone would lose it: comments, blank lines, the
//! spelling of literals, and statements that span several lines.

use std::fmt::{self, Write};

use crate::ast::*;
use crate::diagnostic::Diagnostic;
use crate::lexer;
use crate::parser::{parse, parse_syntax};
use crate::token::{Kw, Op, Tok, Token};

/// Formats a parsed module. Parsing the result gives a tree equal to `module`.
pub fn format_module(module: &Module) -> String {
    crate::stack::run(|| write_module(module, Vec::new()))
}

/// Why [`format_source`] leaves a text as it is.
#[derive(Clone, Debug)]
pub enum FormatError {
    /// It does not parse.
    Syntax(Box<Diagnostic>),
    /// The formatted text would not say what the author wrote. The reason completes the sentence
    /// "formatting it would ...".
    Unsafe(&'static str),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::Syntax(error) => write!(f, "{}: {}", error.kind, error.message),
            FormatError::Unsafe(reason) => {
                write!(f, "left as it is: formatting it would {reason}")
            }
        }
    }
}

impl std::error::Error for FormatError {}

/// Formats the text of a file, or refuses. This is what writes over files of users.
///
/// Unlike [`format_module`], it also keeps the layout of headers and decorators that span several
/// lines, and `else:` followed by an `if` stays as written. The result is then verified: the same
/// tree, the same names and literals spelled the same and in the same order, every comment next to
/// the same code, and nothing left to change on a second pass. A byte order mark and Windows line
/// endings are kept.
pub fn format_source(source: &str, filename: &str) -> Result<String, FormatError> {
    let (mark, body) = match source.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", source),
    };
    // Every kind of line break means the same, inside strings too.
    let text = body.replace("\r\n", "\n").replace('\r', "\n");
    let formatted = crate::stack::run(|| format_checked(&text, filename))?;
    let formatted = if body.contains("\r\n") {
        formatted.replace('\n', "\r\n")
    } else {
        formatted
    };
    Ok(format!("{mark}{formatted}"))
}

fn format_checked(text: &str, filename: &str) -> Result<String, FormatError> {
    let syntax = |mut errors: Vec<Diagnostic>| FormatError::Syntax(Box::new(errors.remove(0)));
    let module = parse(text, filename).map_err(syntax)?;
    let formatted = write_module(&module, lexer::lex(text, filename).tokens);
    let again = parse(&formatted, filename)
        .map_err(|_| FormatError::Unsafe("give a file that does not parse"))?;
    if again != module {
        return Err(FormatError::Unsafe("change what the program does"));
    }
    let (words, comments) = contents(&module);
    let (new_words, new_comments) = contents(&again);
    if words != new_words {
        return Err(FormatError::Unsafe("rewrite or reorder names or literals"));
    }
    if comments != new_comments {
        return Err(FormatError::Unsafe("lose or move a comment"));
    }
    if write_module(&again, lexer::lex(&formatted, filename).tokens) != formatted {
        return Err(FormatError::Unsafe(
            "give a file that formats differently the next time",
        ));
    }
    Ok(formatted)
}

/// Where a comment is: after how many words, whether on a line of its own, and what it says.
type Placed<'m> = (usize, bool, &'m str);

/// The names, keywords and literals of a file as they are spelled, and where its comments are
/// among them.
fn contents(module: &Module) -> (Vec<&str>, Vec<Placed<'_>>) {
    let words: Vec<(u32, &str)> = lexer::lex(&module.source, &module.filename)
        .tokens
        .iter()
        .filter(|t| {
            matches!(
                t.tok,
                Tok::Name(_)
                    | Tok::Kw(_)
                    | Tok::Int(_)
                    | Tok::Float(_)
                    | Tok::Str(_)
                    | Tok::FStringStart
                    | Tok::FStringMiddle(_)
                    | Tok::FStringEnd
            )
        })
        .map(|t| {
            let text = module.source.get(t.span.range()).unwrap_or_default();
            (t.span.start, text)
        })
        .collect();
    let comments = module
        .comments
        .iter()
        .map(|c| {
            let before = words.partition_point(|&(start, _)| start < c.span.start);
            (before, c.own_line, c.text.as_str())
        })
        .collect();
    (words.into_iter().map(|(_, text)| text).collect(), comments)
}

/// `tokens` are those of the source when the text is for a file, which keeps more of the layout,
/// and none otherwise.
fn write_module(module: &Module, tokens: Vec<Token>) -> String {
    let mut formatter = Formatter {
        module,
        tokens,
        lines: Vec::new(),
        used: vec![false; module.comments.len()],
        next_comment: 0,
        columns: Vec::new(),
        last_level: 0,
        block_start: true,
        line_has_comment: false,
        last_line: 0,
    };
    formatter.block(&module.body, 0);
    formatter.flush_comments(u32::MAX, 0);
    let mut out = formatter.lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

// How tightly each form binds. A sub-expression is parenthesized when it binds less than its place
// requires.
const YIELD: u8 = 0;
const TUPLE: u8 = 1;
/// Places where an unparenthesized `name := value` is written.
const NAMED: u8 = 2;
/// Any single expression.
const TEST: u8 = 3;
const OR: u8 = 4;
const AND: u8 = 5;
const NOT: u8 = 6;
const COMPARISON: u8 = 7;
const BIT_OR: u8 = 8;
const BIT_XOR: u8 = 9;
const BIT_AND: u8 = 10;
const SHIFT: u8 = 11;
const ARITH: u8 = 12;
const TERM: u8 = 13;
const FACTOR: u8 = 14;
const POWER: u8 = 15;
const AWAIT: u8 = 16;
const ATOM: u8 = 17;

const INDENT: &str = "    ";

struct Formatter<'m> {
    module: &'m Module,
    /// The tokens of the source, when the text is for a file.
    tokens: Vec<Token>,
    lines: Vec<String>,
    /// Comments already written.
    used: Vec<bool>,
    next_comment: usize,
    /// Source column of the last line written at each level.
    columns: Vec<u32>,
    last_level: usize,
    block_start: bool,
    line_has_comment: bool,
    /// Source line of the last code or comment written.
    last_line: u32,
}

fn binary_level(op: BinOp) -> u8 {
    match op {
        BinOp::BitOr => BIT_OR,
        BinOp::BitXor => BIT_XOR,
        BinOp::BitAnd => BIT_AND,
        BinOp::LShift | BinOp::RShift => SHIFT,
        BinOp::Add | BinOp::Sub => ARITH,
        BinOp::Mul | BinOp::MatMul | BinOp::Div | BinOp::FloorDiv | BinOp::Mod => TERM,
        BinOp::Pow => POWER,
    }
}

fn level_of(e: &Expr) -> u8 {
    match &e.kind {
        ExprKind::Yield(_) | ExprKind::YieldFrom(_) => YIELD,
        ExprKind::Tuple(items) if !items.is_empty() => TUPLE,
        ExprKind::NamedExpr { .. } => NAMED,
        ExprKind::Lambda { .. } | ExprKind::IfExp { .. } => TEST,
        ExprKind::BoolOp { op: BoolOp::Or, .. } => OR,
        ExprKind::BoolOp {
            op: BoolOp::And, ..
        } => AND,
        ExprKind::UnaryOp {
            op: UnaryOp::Not, ..
        } => NOT,
        ExprKind::Compare { .. } => COMPARISON,
        ExprKind::BinOp { op, .. } => binary_level(*op),
        ExprKind::UnaryOp { .. } => FACTOR,
        ExprKind::Constant(Constant::Int(value)) if *value < 0 => FACTOR,
        ExprKind::Await(_) => AWAIT,
        _ => ATOM,
    }
}

impl Formatter<'_> {
    // ----- Lines and comments -----

    fn column_of(&self, offset: u32) -> u32 {
        let before = self
            .module
            .source
            .get(..offset as usize)
            .unwrap_or_default();
        (before.len() - before.rfind(['\n', '\r']).map_or(0, |i| i + 1)) as u32
    }

    fn blank_lines_before(&mut self, line: u32, level: usize) {
        // `a; b` puts two statements on one source line: the blank lines go before the first.
        let same_line = line <= self.last_line;
        self.last_line = line;
        if same_line || self.block_start || self.lines.is_empty() {
            return;
        }
        let limit = if level == 0 { 2 } else { 1 };
        let blank = &self.module.blank_lines;
        let mut count = 0;
        while count < limit && line > count + 1 && blank.binary_search(&(line - count - 1)).is_ok()
        {
            count += 1;
        }
        for _ in 0..count {
            self.lines.push(String::new());
        }
    }

    fn push_line(&mut self, level: usize, text: &str) {
        self.lines.push(format!("{}{text}", INDENT.repeat(level)));
        self.block_start = false;
        self.line_has_comment = false;
    }

    /// Writes the comments that come before `before`. A comment that followed code stays at the end of
    /// a line; the others get their own line, at the level of the block they were written in.
    fn flush_comments(&mut self, before: u32, level: usize) {
        while let Some(comment) = self.module.comments.get(self.next_comment)
            && comment.span.start < before
        {
            let index = self.next_comment;
            self.next_comment += 1;
            if self.used[index] {
                continue;
            }
            let gap = self.gap_before(comment, self.lines.last().map_or(0, |l| l.chars().count()));
            if !comment.own_line
                && !self.line_has_comment
                && let Some(last) = self.lines.last_mut()
            {
                let _ = write!(last, "{:gap$}{}", "", comment.text);
                self.line_has_comment = true;
                continue;
            }
            // The end of a deeper block may hold comments indented like that block.
            let mut own_level = level;
            for deeper in (level + 1..=self.last_level).rev() {
                if self
                    .columns
                    .get(deeper)
                    .is_some_and(|&c| c <= comment.column)
                {
                    own_level = deeper;
                    break;
                }
            }
            self.blank_lines_before(comment.span.line, own_level);
            self.push_line(own_level, &comment.text);
            self.line_has_comment = true;
        }
    }

    /// The blanks between a line of code and the comment at its end: two, or in a file as many as
    /// keep a comment that was set further to the right in its column.
    fn gap_before(&self, comment: &Comment, length: usize) -> usize {
        if self.tokens.is_empty() {
            return 2;
        }
        let before = &self.module.source[..comment.span.start as usize];
        let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
        let code = line.trim_end_matches(' ');
        if line.len() - code.len() <= 2 {
            return 2;
        }
        line.chars().count().saturating_sub(length).max(2)
    }

    /// Writes a line of code that comes from the source position `at`.
    fn line(&mut self, level: usize, at: Span, text: &str) {
        self.flush_comments(at.start, level);
        self.blank_lines_before(at.line, level);
        if self.columns.len() <= level {
            self.columns.resize(level + 1, u32::MAX);
        }
        self.columns[level] = self.column_of(at.start);
        self.last_level = level;
        self.push_line(level, text);
    }

    /// Marks the comments inside `span` as written, because its source is copied as it is.
    fn use_comments(&mut self, span: Span) {
        let comments = &self.module.comments;
        let first = comments.partition_point(|c| c.span.start < span.start);
        for (i, comment) in comments.iter().enumerate().skip(first) {
            if comment.span.start >= span.end {
                break;
            }
            self.used[i] = true;
        }
    }

    /// The position of the `else`, `elif` or `finally` that follows `previous`.
    fn clause_after(&self, previous: u32) -> Span {
        let keywords = &self.module.clause_keywords;
        let next = keywords.partition_point(|k| k.start < previous);
        keywords.get(next).copied().unwrap_or(Span {
            start: previous,
            ..Span::default()
        })
    }

    // ----- Statements -----

    fn block(&mut self, body: &[Stmt], level: usize) {
        for stmt in body {
            self.statement(stmt, level);
        }
    }

    /// A header line and its indented body.
    fn suite(&mut self, level: usize, at: Span, header: &str, body: &[Stmt]) {
        match self.header_as_written(at) {
            Some(end) => self.copy(level, at, end),
            None => self.line(level, at, header),
        }
        self.block_start = true;
        self.block(body, level + 1);
    }

    /// The index of the first token at or after a position of the source.
    fn token_at(&self, start: u32) -> usize {
        let mut at = self.tokens.partition_point(|t| t.span.start < start);
        // At column 0, the end of a block starts where the next line does.
        while matches!(
            self.tokens.get(at).map(|t| &t.tok),
            Some(Tok::Indent | Tok::Dedent)
        ) {
            at += 1;
        }
        at
    }

    /// Where the header that starts at `at` ends, when it has to be copied: it spans several
    /// lines and the text is for a file.
    fn header_as_written(&self, at: Span) -> Option<u32> {
        let mut depth = 0u32;
        let mut lambdas = 0u32;
        for token in &self.tokens[self.token_at(at.start)..] {
            match token.tok {
                Tok::Op(Op::LParen | Op::LBracket | Op::LBrace) => depth += 1,
                Tok::Op(Op::RParen | Op::RBracket | Op::RBrace) => depth = depth.saturating_sub(1),
                Tok::Kw(Kw::Lambda) if depth == 0 => lambdas += 1,
                Tok::Op(Op::Colon) if depth == 0 && lambdas > 0 => lambdas -= 1,
                Tok::Op(Op::Colon) if depth == 0 => {
                    let text = self
                        .module
                        .source
                        .get(at.start as usize..token.span.end as usize);
                    return text?.contains('\n').then_some(token.span.end);
                }
                Tok::Newline | Tok::End | Tok::Error => return None,
                _ => {}
            }
        }
        None
    }

    /// Writes the source from `at` to `end` with its own layout, at another indentation.
    fn copy(&mut self, level: usize, at: Span, end: u32) {
        let span = Span { end, ..at };
        let mut lines = self.reindented(span, level);
        if lines.is_empty() {
            return;
        }
        let first = lines.remove(0);
        self.line(level, at, &first);
        self.lines.append(&mut lines);
        self.use_comments(span);
    }

    fn else_suite(&mut self, level: usize, previous: &[Stmt], keyword: &str, body: &[Stmt]) {
        if body.is_empty() {
            return;
        }
        let at = self.clause_after(previous.last().map_or(0, |s| s.span.end));
        self.suite(level, at, keyword, body);
    }

    fn statement(&mut self, s: &Stmt, level: usize) {
        match &s.kind {
            StmtKind::If { test, body, orelse } => {
                let header = format!("if {}:", self.expr(test, NAMED));
                self.suite(level, s.span, &header, body);
                let (mut body, mut orelse) = (body, orelse);
                // An `else` holding only an `if` is written as `elif`.
                while let [next] = orelse.as_slice()
                    && let StmtKind::If {
                        test,
                        body: next_body,
                        orelse: next_orelse,
                    } = &next.kind
                    && self.may_be_elif(next.span)
                {
                    let header = format!("elif {}:", self.expr(test, NAMED));
                    self.suite(level, next.span, &header, next_body);
                    (body, orelse) = (next_body, next_orelse);
                }
                self.else_suite(level, body, "else:", orelse);
            }
            StmtKind::While { test, body, orelse } => {
                let header = format!("while {}:", self.expr(test, NAMED));
                self.suite(level, s.span, &header, body);
                self.else_suite(level, body, "else:", orelse);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                is_async,
            } => {
                let header = format!(
                    "{}for {} in {}:",
                    if *is_async { "async " } else { "" },
                    self.expr(target, TUPLE),
                    self.expr(iter, TUPLE)
                );
                self.suite(level, s.span, &header, body);
                self.else_suite(level, body, "else:", orelse);
            }
            StmtKind::With {
                items,
                body,
                is_async,
            } => {
                let mut parts = Vec::new();
                for item in items {
                    let mut part = self.expr(&item.context, TEST);
                    if let Some(target) = &item.target {
                        part = format!("{part} as {}", self.expr(target, TEST));
                    }
                    parts.push(part);
                }
                let mut text = parts.join(", ");
                // `with (a, b):` means two items; one item that is a tuple needs another pair.
                if let [item] = items.as_slice()
                    && item.target.is_none()
                    && level_of(&item.context) == TUPLE
                {
                    text = format!("({text})");
                }
                let keyword = if *is_async { "async with" } else { "with" };
                self.suite(level, s.span, &format!("{keyword} {text}:"), body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                self.suite(level, s.span, "try:", body);
                let mut previous = body;
                for handler in handlers {
                    let mut header = "except".to_string();
                    if let Some(typ) = &handler.typ {
                        let _ = write!(header, " {}", self.expr(typ, TEST));
                    }
                    if let Some(name) = &handler.name {
                        let _ = write!(header, " as {name}");
                    }
                    header.push(':');
                    self.suite(level, handler.span, &header, &handler.body);
                    previous = &handler.body;
                }
                self.else_suite(level, previous, "else:", orelse);
                if !orelse.is_empty() {
                    previous = orelse;
                }
                self.else_suite(level, previous, "finally:", finalbody);
            }
            StmtKind::FunctionDef(def) => {
                self.decorators(level, &def.decorators);
                let params = self.params(&def.params);
                let mut header = format!(
                    "{}def {}({params})",
                    if def.is_async { "async " } else { "" },
                    def.name
                );
                if let Some(returns) = &def.returns {
                    let _ = write!(header, " -> {}", self.expr(returns, TEST));
                }
                header.push(':');
                self.suite(level, s.span, &header, &def.body);
            }
            StmtKind::ClassDef(def) => {
                self.decorators(level, &def.decorators);
                let header = match &def.base {
                    Some(base) => format!("class {}({}):", def.name, self.expr(base, TEST)),
                    None => format!("class {}:", def.name),
                };
                self.suite(level, s.span, &header, &def.body);
            }
            _ => self.simple_statement(s, level),
        }
    }

    /// In a file, an `else` with an `if` in it is not turned into an `elif`.
    fn may_be_elif(&self, at: Span) -> bool {
        self.tokens
            .get(self.token_at(at.start))
            .is_none_or(|t| t.tok == Tok::Kw(Kw::Elif))
    }

    fn decorators(&mut self, level: usize, decorators: &[Expr]) {
        for decorator in decorators {
            match self.decorator_as_written(decorator.span) {
                Some((at, end)) => self.copy(level, at, end),
                None => {
                    let text = format!("@{}", self.expr(decorator, NAMED));
                    self.line(level, decorator.span, &text);
                }
            }
        }
    }

    /// From the `@` to the end of the line of a decorator that spans several lines.
    fn decorator_as_written(&self, expression: Span) -> Option<(Span, u32)> {
        let before = self.tokens.get(..self.token_at(expression.start))?;
        let first = before.iter().rposition(|t| t.tok == Tok::Op(Op::At))?;
        let at = self.tokens[first].span;
        let end = self.tokens[first..]
            .iter()
            .take_while(|t| !matches!(t.tok, Tok::Newline | Tok::End))
            .last()?
            .span
            .end;
        let text = self.module.source.get(at.start as usize..end as usize)?;
        text.contains('\n').then_some((at, end))
    }

    fn simple_statement(&mut self, s: &Stmt, level: usize) {
        if let Some(mut lines) = self.as_written(s, level) {
            let first = lines.remove(0);
            self.line(level, s.span, &first);
            self.lines.append(&mut lines);
            self.use_comments(s.span);
            return;
        }
        let text = match &s.kind {
            StmtKind::Expr(e) => self.expr(e, YIELD),
            StmtKind::Assign { targets, value } => {
                let mut text = String::new();
                for target in targets {
                    let _ = write!(text, "{} = ", self.expr(target, TUPLE));
                }
                text + &self.expr(value, YIELD)
            }
            StmtKind::AugAssign { target, op, value } => format!(
                "{} {}= {}",
                self.expr(target, TUPLE),
                op.symbol(),
                self.expr(value, YIELD)
            ),
            StmtKind::AnnAssign {
                target,
                annotation,
                value,
                simple,
            } => {
                let mut text = self.expr(target, TEST);
                if !simple && target.as_name().is_some() {
                    text = format!("({text})");
                }
                let _ = write!(text, ": {}", self.expr(annotation, TEST));
                if let Some(value) = value {
                    let _ = write!(text, " = {}", self.expr(value, YIELD));
                }
                text
            }
            StmtKind::Return(None) => "return".to_string(),
            StmtKind::Return(Some(value)) => format!("return {}", self.expr(value, TUPLE)),
            StmtKind::Delete(targets) => format!("del {}", self.join(targets, TEST)),
            StmtKind::Pass => "pass".to_string(),
            StmtKind::Break => "break".to_string(),
            StmtKind::Continue => "continue".to_string(),
            StmtKind::Raise { exc, cause } => {
                let mut text = "raise".to_string();
                if let Some(exc) = exc {
                    let _ = write!(text, " {}", self.expr(exc, TEST));
                }
                if let Some(cause) = cause {
                    let _ = write!(text, " from {}", self.expr(cause, TEST));
                }
                text
            }
            StmtKind::Assert { test, msg } => {
                let mut text = format!("assert {}", self.expr(test, TEST));
                if let Some(msg) = msg {
                    let _ = write!(text, ", {}", self.expr(msg, TEST));
                }
                text
            }
            StmtKind::Import(names) => format!("import {}", aliases(names)),
            StmtKind::ImportFrom {
                module,
                names,
                level,
            } => {
                let mut names = aliases(names);
                let written = &self.tokens[self.token_at(s.span.start)..];
                let in_parentheses = written
                    .iter()
                    .take_while(|t| t.span.end <= s.span.end)
                    .any(|t| t.tok == Tok::Op(Op::LParen));
                if in_parentheses {
                    names = format!("({names})");
                }
                format!(
                    "from {}{} import {names}",
                    ".".repeat(*level as usize),
                    module.as_deref().unwrap_or_default(),
                )
            }
            StmtKind::Global(names) => format!("global {}", names.join(", ")),
            StmtKind::Nonlocal(names) => format!("nonlocal {}", names.join(", ")),
            // Compound statements are handled by `statement`.
            StmtKind::If { .. }
            | StmtKind::While { .. }
            | StmtKind::For { .. }
            | StmtKind::With { .. }
            | StmtKind::Try { .. }
            | StmtKind::FunctionDef(_)
            | StmtKind::ClassDef(_) => String::new(),
        };
        self.line(level, s.span, &text);
    }

    /// A simple statement that spans several lines keeps its layout, moved to the new indentation.
    /// Returns `None` if the source no longer says the same as the tree.
    fn as_written(&self, s: &Stmt, level: usize) -> Option<Vec<String>> {
        let source = &self.module.source;
        let text = source.get(s.span.range())?;
        if !text.contains(['\n', '\r']) {
            return None;
        }
        let parsed = parse_syntax(text, "").ok()?;
        if parsed.body.len() != 1 || parsed.body[0] != *s {
            return None;
        }
        Some(self.reindented(s.span, level))
    }

    /// The lines of a piece of the source, moved to the indentation of `level`.
    fn reindented(&self, span: Span, level: usize) -> Vec<String> {
        let source = &self.module.source;
        let Some(text) = source.get(span.range()) else {
            return Vec::new();
        };
        // Lines that start inside a string are part of its value and must not move.
        // Only the outermost ones are kept, so they are in order.
        let mut strings = Vec::new();
        let mut open = Vec::new();
        for token in lexer::lex(text, "").tokens {
            match token.tok {
                Tok::Str(_) if open.is_empty() => strings.push(token.span.range()),
                Tok::FStringStart => open.push(token.span.start as usize),
                Tok::FStringEnd => {
                    if let Some(start) = open.pop()
                        && open.is_empty()
                    {
                        strings.push(start..token.span.end as usize);
                    }
                }
                _ => {}
            }
        }

        let before = &source[..span.start as usize];
        let line_start = before.rfind(['\n', '\r']).map_or(0, |i| i + 1);
        let old = blanks(&source[line_start..]);
        let new_indent = level * INDENT.len();

        let mut lines = Vec::new();
        let mut offset = 0;
        for piece in text.split_inclusive('\n') {
            let line = piece.trim_end_matches(['\n', '\r']);
            let before_line = strings.partition_point(|r| r.start < offset);
            let in_string = before_line > 0 && offset < strings[before_line - 1].end;
            if offset == 0 || in_string {
                lines.push(line.to_string());
            } else {
                let indent = blanks(line);
                let code = &line[indent.len()..];
                if code.is_empty() {
                    lines.push(String::new());
                } else {
                    // What goes past the indentation of the statement is kept past the new one.
                    let width = match indent.strip_prefix(old) {
                        Some(past) => new_indent + columns(past),
                        None => (columns(indent) + new_indent).saturating_sub(columns(old)),
                    };
                    lines.push(format!("{}{code}", " ".repeat(width)));
                }
            }
            offset += piece.len();
        }
        lines
    }

    // ----- Expressions -----

    fn join(&mut self, items: &[Expr], level: u8) -> String {
        let parts: Vec<String> = items.iter().map(|e| self.expr(e, level)).collect();
        parts.join(", ")
    }

    /// The elements of a tuple without parentheses; one element keeps its comma.
    fn elements(&mut self, items: &[Expr]) -> String {
        let mut parts = Vec::new();
        for item in items {
            parts.push(match &item.kind {
                ExprKind::Slice { .. } => self.render(item),
                _ => self.expr(item, TEST),
            });
        }
        let mut text = parts.join(", ");
        if items.len() == 1 {
            text.push(',');
        }
        text
    }

    /// The expression, parenthesized if it binds less tightly than `required`.
    fn expr(&mut self, e: &Expr, required: u8) -> String {
        let text = self.render(e);
        let level = level_of(e);
        // `yield` and `:=` are only written bare where the grammar takes exactly them.
        let parenthesize = match level {
            YIELD => required != YIELD,
            NAMED => required != NAMED,
            _ => level < required,
        };
        if parenthesize
            || (self.in_parentheses(e) && !matches!(level, ATOM if text.starts_with('(')))
        {
            format!("({text})")
        } else {
            text
        }
    }

    /// Whether the author of a file put parentheses around this expression.
    fn in_parentheses(&self, e: &Expr) -> bool {
        let tokens = &self.tokens;
        if tokens.is_empty() || e.span.end <= e.span.start {
            return false;
        }
        let first = self.token_at(e.span.start);
        let after = first
            + tokens[first..]
                .iter()
                .take_while(|t| t.span.end <= e.span.end)
                .count();
        if after == first {
            return false;
        }
        let open = |at: usize| tokens.get(at).is_some_and(|t| t.tok == Tok::Op(Op::LParen));
        let close = |at: usize| tokens.get(at).is_some_and(|t| t.tok == Tok::Op(Op::RParen));
        // Parentheses that group, not those of a call.
        let groups = |at: usize| {
            !at.checked_sub(1).is_some_and(|before| {
                matches!(
                    tokens[before].tok,
                    Tok::Name(_)
                        | Tok::Str(_)
                        | Tok::FStringEnd
                        | Tok::Op(Op::RParen | Op::RBracket | Op::RBrace)
                )
            })
        };
        // The span holds the pair itself.
        if open(first) && close(after - 1) {
            let mut depth = 0i32;
            let closes_at = (first..after).find(|&at| {
                depth += i32::from(open(at)) - i32::from(close(at));
                depth == 0
            });
            if closes_at == Some(after - 1) {
                return groups(first);
            }
        }
        first > 0 && open(first - 1) && close(after) && groups(first - 1)
    }

    /// The source of a literal, if it still means the same as the node.
    fn literal_as_written(&mut self, e: &Expr) -> Option<String> {
        let text = self.module.source.get(e.span.range())?;
        let wrapped = format!("({text})");
        let parsed = parse_syntax(&wrapped, "").ok()?;
        let same = matches!(
            parsed.body.as_slice(),
            [Stmt { kind: StmtKind::Expr(value), .. }] if value == e
        );
        if !same {
            return None;
        }
        // Only literals may be in it: no parentheses, no minus sign.
        let tokens = lexer::lex(&wrapped, "").tokens;
        let close = tokens.iter().position(|t| t.tok == Tok::Newline)?;
        let inside = tokens.get(1..close.checked_sub(1)?)?;
        let mut fstring = 0;
        let mut pieces = 0;
        for token in inside {
            match token.tok {
                Tok::FStringStart => fstring += 1,
                Tok::FStringEnd => {
                    fstring -= 1;
                    pieces += usize::from(fstring == 0);
                }
                Tok::Str(_) | Tok::Int(_) | Tok::Float(_) => pieces += usize::from(fstring == 0),
                _ if fstring > 0 => {}
                _ => return None,
            }
        }
        let text = text.to_string();
        self.use_comments(e.span);
        // Adjacent strings on several lines need to stay inside parentheses.
        if pieces > 1 && text.contains(['\n', '\r']) {
            Some(format!("({text})"))
        } else {
            Some(text)
        }
    }

    fn render(&mut self, e: &Expr) -> String {
        if matches!(
            e.kind,
            ExprKind::FString(_)
                | ExprKind::Constant(Constant::Str(_) | Constant::Int(_) | Constant::Float(_))
        ) && let Some(text) = self.literal_as_written(e)
        {
            return text;
        }
        match &e.kind {
            ExprKind::Constant(constant) => match constant {
                Constant::None => "None".to_string(),
                Constant::Bool(true) => "True".to_string(),
                Constant::Bool(false) => "False".to_string(),
                Constant::Int(value) => value.to_string(),
                // Only a literal too large for a float can be infinite.
                Constant::Float(value) if value.is_infinite() => "1e999".to_string(),
                Constant::Float(value) => format!("{value:?}"),
                Constant::Str(value) => quote(value),
            },
            ExprKind::FString(parts) => self.fstring(parts),
            ExprKind::Name(name) => name.clone(),
            ExprKind::Tuple(items) if items.is_empty() => "()".to_string(),
            ExprKind::Tuple(items) => self.elements(items),
            ExprKind::List(items) => format!("[{}]", self.join(items, TEST)),
            ExprKind::Set(items) => format!("{{{}}}", self.join(items, TEST)),
            ExprKind::Dict(entries) => {
                let mut parts = Vec::new();
                for entry in entries {
                    parts.push(match &entry.key {
                        Some(key) => format!(
                            "{}: {}",
                            self.expr(key, TEST),
                            self.expr(&entry.value, TEST)
                        ),
                        None => format!("**{}", self.expr(&entry.value, BIT_OR)),
                    });
                }
                format!("{{{}}}", parts.join(", "))
            }
            ExprKind::ListComp {
                element,
                generators,
            } => format!(
                "[{}{}]",
                self.expr(element, TEST),
                self.generators(generators)
            ),
            ExprKind::SetComp {
                element,
                generators,
            } => format!(
                "{{{}{}}}",
                self.expr(element, TEST),
                self.generators(generators)
            ),
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => format!(
                "{{{}: {}{}}}",
                self.expr(key, TEST),
                self.expr(value, TEST),
                self.generators(generators)
            ),
            ExprKind::GeneratorExp {
                element,
                generators,
            } => format!(
                "({}{})",
                self.expr(element, TEST),
                self.generators(generators)
            ),
            ExprKind::BinOp { left, op, right } => {
                let level = binary_level(*op);
                let (left_level, right_level) = if *op == BinOp::Pow {
                    (AWAIT, FACTOR)
                } else {
                    (level, level + 1)
                };
                format!(
                    "{} {} {}",
                    self.expr(left, left_level),
                    op.symbol(),
                    self.expr(right, right_level)
                )
            }
            ExprKind::UnaryOp { op, operand } => match op {
                UnaryOp::Not => format!("not {}", self.expr(operand, NOT)),
                _ => format!("{}{}", op.symbol(), self.expr(operand, FACTOR)),
            },
            ExprKind::BoolOp { op, values } => {
                let level = level_of(e) + 1;
                let parts: Vec<String> = values.iter().map(|v| self.expr(v, level)).collect();
                parts.join(&format!(" {} ", op.symbol()))
            }
            ExprKind::Compare { left, rest } => {
                let mut text = self.expr(left, BIT_OR);
                for (op, value) in rest {
                    let _ = write!(text, " {} {}", op.symbol(), self.expr(value, BIT_OR));
                }
                text
            }
            ExprKind::IfExp { test, body, orelse } => format!(
                "{} if {} else {}",
                self.expr(body, OR),
                self.expr(test, OR),
                self.expr(orelse, TEST)
            ),
            ExprKind::Lambda { params, body } => {
                let params = self.params(params);
                let space = if params.is_empty() { "" } else { " " };
                format!("lambda{space}{params}: {}", self.expr(body, TEST))
            }
            ExprKind::NamedExpr { target, value } => {
                format!("{} := {}", self.expr(target, ATOM), self.expr(value, TEST))
            }
            ExprKind::Attribute { value, attr } => {
                let mut base = self.expr(value, ATOM);
                // `1.real` would be read as a float.
                if base.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
                    base = format!("({base})");
                }
                format!("{base}.{attr}")
            }
            ExprKind::Subscript { value, index } => {
                let value = self.expr(value, ATOM);
                let index = match &index.kind {
                    ExprKind::Tuple(items) if !items.is_empty() && !self.in_parentheses(index) => {
                        self.elements(items)
                    }
                    ExprKind::Slice { .. } => self.render(index),
                    _ => self.expr(index, TEST),
                };
                format!("{value}[{index}]")
            }
            ExprKind::Slice { lower, upper, step } => {
                let mut text = String::new();
                if let Some(lower) = lower {
                    text = self.expr(lower, TEST);
                }
                text.push(':');
                if let Some(upper) = upper {
                    text += &self.expr(upper, TEST);
                }
                if let Some(step) = step {
                    let _ = write!(text, ":{}", self.expr(step, TEST));
                }
                text
            }
            ExprKind::Starred(value) => format!("*{}", self.expr(value, BIT_OR)),
            ExprKind::Call {
                func,
                args,
                keywords,
            } => {
                let func = self.expr(func, ATOM);
                if let ([argument], []) = (args.as_slice(), keywords.as_slice())
                    && matches!(argument.kind, ExprKind::GeneratorExp { .. })
                {
                    return format!("{func}{}", self.render(argument));
                }
                let mut parts = Vec::new();
                for argument in args {
                    let text = match &argument.kind {
                        ExprKind::Starred(value) => format!("*{}", self.expr(value, TEST)),
                        _ => self.expr(argument, TEST),
                    };
                    parts.push((argument.span.start, text));
                }
                for keyword in keywords {
                    let value = self.expr(&keyword.value, TEST);
                    let text = match &keyword.name {
                        Some(name) => format!("{name}={value}"),
                        None => format!("**{value}"),
                    };
                    parts.push((keyword.span.start, text));
                }
                // In a file, `f(a=1, *rest)` stays as written. Else the positional ones come first.
                if !self.tokens.is_empty() {
                    parts.sort_by_key(|&(start, _)| start);
                }
                let parts: Vec<String> = parts.into_iter().map(|(_, text)| text).collect();
                format!("{func}({})", parts.join(", "))
            }
            ExprKind::Await(value) => format!("await {}", self.expr(value, ATOM)),
            ExprKind::Yield(None) => "yield".to_string(),
            ExprKind::Yield(Some(value)) => format!("yield {}", self.expr(value, TUPLE)),
            ExprKind::YieldFrom(value) => format!("yield from {}", self.expr(value, TEST)),
        }
    }

    fn generators(&mut self, generators: &[Comprehension]) -> String {
        let mut text = String::new();
        for g in generators {
            let _ = write!(
                text,
                " {}for {} in {}",
                if g.is_async { "async " } else { "" },
                self.expr(&g.target, TUPLE),
                self.expr(&g.iter, OR)
            );
            for condition in &g.ifs {
                let _ = write!(text, " if {}", self.expr(condition, OR));
            }
        }
        text
    }

    fn param(&mut self, prefix: &str, p: &Param) -> String {
        let mut text = format!("{prefix}{}", p.name);
        if let Some(annotation) = &p.annotation {
            let _ = write!(text, ": {}", self.expr(annotation, TEST));
        }
        if let Some(default) = &p.default {
            let equals = if p.annotation.is_some() { " = " } else { "=" };
            let _ = write!(text, "{equals}{}", self.expr(default, TEST));
        }
        text
    }

    fn params(&mut self, params: &Params) -> String {
        let mut parts = Vec::new();
        for p in &params.posonly {
            parts.push(self.param("", p));
        }
        if !params.posonly.is_empty() {
            parts.push("/".to_string());
        }
        for p in &params.args {
            parts.push(self.param("", p));
        }
        if let Some(vararg) = &params.vararg {
            parts.push(self.param("*", vararg));
        } else if !params.kwonly.is_empty() {
            parts.push("*".to_string());
        }
        for p in &params.kwonly {
            parts.push(self.param("", p));
        }
        if let Some(kwarg) = &params.kwarg {
            parts.push(self.param("**", kwarg));
        }
        parts.join(", ")
    }

    // ----- F-strings built from the tree -----

    /// Used when the source of an f-string cannot be copied (several pieces, or a built tree).
    fn fstring(&mut self, parts: &[FStringPart]) -> String {
        let mut text = "f\"".to_string();
        self.fstring_parts(parts, false, &mut text);
        text.push('"');
        text
    }

    fn fstring_parts(&mut self, parts: &[FStringPart], in_spec: bool, out: &mut String) {
        for part in parts {
            match part {
                FStringPart::Literal(literal) => {
                    for c in literal.chars() {
                        match c {
                            // Braces cannot be doubled in a format specification.
                            '{' if in_spec => out.push_str("\\x7b"),
                            '}' if in_spec => out.push_str("\\x7d"),
                            '{' => out.push_str("{{"),
                            '}' => out.push_str("}}"),
                            _ => escape(c, '"', out),
                        }
                    }
                }
                FStringPart::Field(field) => {
                    let mut value = self.expr(&field.value, YIELD);
                    // `:` would start the format specification.
                    if matches!(
                        field.value.kind,
                        ExprKind::Lambda { .. } | ExprKind::NamedExpr { .. }
                    ) && !value.starts_with('(')
                    {
                        value = format!("({value})");
                    }
                    out.push('{');
                    if value.starts_with('{') {
                        out.push(' ');
                    }
                    out.push_str(&value);
                    match field.conversion {
                        Some(Conversion::Str) => out.push_str("!s"),
                        Some(Conversion::Repr) => out.push_str("!r"),
                        None => {}
                    }
                    if let Some(spec) = &field.format_spec {
                        out.push(':');
                        self.fstring_parts(spec, true, out);
                    }
                    out.push('}');
                }
            }
        }
    }
}

/// The spaces and tabs that a line starts with.
fn blanks(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// How many spaces stand for this indentation: a tab is one level of it.
fn columns(blanks: &str) -> usize {
    blanks
        .chars()
        .map(|c| if c == '\t' { INDENT.len() } else { 1 })
        .sum()
}

fn aliases(names: &[Alias]) -> String {
    let parts: Vec<String> = names
        .iter()
        .map(|a| match &a.asname {
            Some(asname) => format!("{} as {asname}", a.name),
            None => a.name.clone(),
        })
        .collect();
    parts.join(", ")
}

fn escape(c: char, quote: char, out: &mut String) {
    match c {
        '\\' => out.push_str("\\\\"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if c == quote => {
            out.push('\\');
            out.push(c);
        }
        // Control and invisible characters.
        c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}') => {
            let code = c as u32;
            let _ = if code <= 0xff {
                write!(out, "\\x{code:02x}")
            } else {
                write!(out, "\\u{code:04x}")
            };
        }
        c => out.push(c),
    }
}

/// A string literal: double quotes, unless single quotes need less escaping.
fn quote(value: &str) -> String {
    let quote = if value.contains('"') && !value.contains('\'') {
        '\''
    } else {
        '"'
    };
    let mut out = String::from(quote);
    for c in value.chars() {
        escape(c, quote, &mut out);
    }
    out.push(quote);
    out
}
