//! Recursive descent parser for statements and a precedence (Pratt) parser for operators, following
//! CPython's grammar. Rules that depend on where a statement is (`return` outside a function, ...) are
//! checked afterwards by `check`.

use std::collections::HashSet;

use crate::ast::*;
use crate::diagnostic::{Diagnostic, DiagnosticKind};
use crate::lexer::{self, TOO_LARGE};
use crate::token::{Kw, Op, Tok, Token};

/// Bound of the parser's own recursion (parentheses, unary operators, ...).
const MAX_RECURSION: u32 = 1000;
const MAX_ERRORS: usize = 20;

// Binding powers, weakest first.
const OR: u8 = 1;
const AND: u8 = 2;
const NOT: u8 = 3;
const COMPARISON: u8 = 4;
const BIT_OR: u8 = 5;
const BIT_XOR: u8 = 6;
const BIT_AND: u8 = 7;
const SHIFT: u8 = 8;
const ARITH: u8 = 9;
const TERM: u8 = 10;
const FACTOR: u8 = 11;
const POWER: u8 = 12;
const AWAIT: u8 = 13;

/// Parses a whole file. All the errors found are returned, one per broken top-level statement.
pub fn parse(source: &str, filename: &str) -> Result<Module, Vec<Diagnostic>> {
    crate::stack::run(|| {
        let module = parse_syntax(source, filename)?;
        let errors = crate::check::check(&module);
        if errors.is_empty() {
            Ok(module)
        } else {
            Err(errors)
        }
    })
}

/// Grammar only: no context checks, and it runs on the current thread.
pub(crate) fn parse_syntax(source: &str, filename: &str) -> Result<Module, Vec<Diagnostic>> {
    if source.len() >= u32::MAX as usize {
        return Err(vec![Diagnostic::new(
            DiagnosticKind::SyntaxError,
            "source file is too large",
            filename,
            "",
            Span::default(),
        )]);
    }
    let lexed = lexer::lex(source, filename);
    let mut parser = Parser {
        source,
        filename,
        tokens: lexed.tokens,
        pos: 0,
        last_end: 0,
        depth: 0,
        indent_level: 0,
        lex_error: lexed.error,
        clause_keywords: Vec::new(),
    };
    let mut body = Vec::new();
    let mut errors: Vec<Diagnostic> = Vec::new();
    loop {
        match parser.tok() {
            Tok::End => break,
            Tok::Newline | Tok::Dedent => {
                parser.bump();
            }
            Tok::Error => {
                errors.extend(parser.lex_error.as_deref().cloned());
                break;
            }
            _ => {
                if let Err(error) = parser.statement(&mut body) {
                    // A bracket left open explains whatever fails inside it.
                    if let Some(lex_error) = &parser.lex_error
                        && (*error == **lex_error
                            || (lexed.unclosed && error.span.start >= lex_error.span.start))
                    {
                        errors.push((**lex_error).clone());
                        break;
                    }
                    errors.push(*error);
                    if errors.len() >= MAX_ERRORS {
                        break;
                    }
                    parser.synchronize();
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Module {
        body,
        filename: filename.to_string(),
        source: source.to_string(),
        comments: lexed.comments,
        blank_lines: lexed.blank_lines,
        clause_keywords: parser.clause_keywords,
    })
}

type PResult<T> = Result<T, Box<Diagnostic>>;

struct Parser<'a> {
    source: &'a str,
    filename: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    /// End of the last consumed token that is not layout.
    last_end: u32,
    depth: u32,
    indent_level: i32,
    lex_error: Option<Box<Diagnostic>>,
    clause_keywords: Vec<Span>,
}

/// An infix operator and how to build its node.
#[derive(Clone, Copy)]
enum Infix {
    Bool(BoolOp),
    Compare,
    Binary(BinOp),
}

/// Where an assignment target appears, which changes the wording of the error.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// Left of `=`; `true` when the invalid expression is the whole target of the statement.
    Assign(bool),
    Delete,
}

/// The name CPython gives to each kind of expression in its error messages.
fn describe(e: &Expr) -> &'static str {
    match &e.kind {
        ExprKind::Constant(Constant::None) => "None",
        ExprKind::Constant(Constant::Bool(true)) => "True",
        ExprKind::Constant(Constant::Bool(false)) => "False",
        ExprKind::Constant(_) => "literal",
        ExprKind::FString(_) => "f-string expression",
        ExprKind::Name(_) => "name",
        ExprKind::Tuple(_) => "tuple",
        ExprKind::List(_) => "list",
        ExprKind::Set(_) => "set display",
        ExprKind::Dict(_) => "dict literal",
        ExprKind::ListComp { .. } => "list comprehension",
        ExprKind::SetComp { .. } => "set comprehension",
        ExprKind::DictComp { .. } => "dict comprehension",
        ExprKind::GeneratorExp { .. } => "generator expression",
        ExprKind::BinOp { .. } | ExprKind::UnaryOp { .. } | ExprKind::BoolOp { .. } => "expression",
        ExprKind::Compare { .. } => "comparison",
        ExprKind::IfExp { .. } => "conditional expression",
        ExprKind::Lambda { .. } => "lambda",
        ExprKind::NamedExpr { .. } => "named expression",
        ExprKind::Attribute { .. } => "attribute",
        ExprKind::Subscript { .. } => "subscript",
        ExprKind::Slice { .. } => "slice",
        ExprKind::Starred(_) => "starred",
        ExprKind::Call { .. } => "function call",
        ExprKind::Await(_) => "await expression",
        ExprKind::Yield(_) | ExprKind::YieldFrom(_) => "yield expression",
    }
}

fn starts_expression(tok: &Tok) -> bool {
    match tok {
        Tok::Name(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::FStringStart => true,
        Tok::Kw(kw) => matches!(
            kw,
            Kw::Not | Kw::Lambda | Kw::Await | Kw::None | Kw::True | Kw::False | Kw::Yield
        ),
        Tok::Op(op) => matches!(
            op,
            Op::LParen
                | Op::LBracket
                | Op::LBrace
                | Op::Minus
                | Op::Plus
                | Op::Tilde
                | Op::Star
                | Op::Ellipsis
        ),
        _ => false,
    }
}

impl Parser<'_> {
    // ----- Tokens -----

    fn tok(&self) -> &Tok {
        self.tok_at(0)
    }

    fn tok_at(&self, ahead: usize) -> &Tok {
        let last = self.tokens.len() - 1;
        &self.tokens[(self.pos + ahead).min(last)].tok
    }

    fn span(&self) -> Span {
        self.tokens[self.pos.min(self.tokens.len() - 1)].span
    }

    /// Consumes the current token and returns its span. The last token is never consumed.
    fn bump(&mut self) -> Span {
        let span = self.span();
        match self.tok() {
            Tok::Indent => self.indent_level += 1,
            Tok::Dedent => self.indent_level -= 1,
            Tok::Newline | Tok::End | Tok::Error => {}
            _ => self.last_end = span.end,
        }
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        span
    }

    fn at_op(&self, op: Op) -> bool {
        matches!(self.tok(), Tok::Op(o) if *o == op)
    }

    fn at_kw(&self, kw: Kw) -> bool {
        matches!(self.tok(), Tok::Kw(k) if *k == kw)
    }

    fn eat_op(&mut self, op: Op) -> bool {
        let found = self.at_op(op);
        if found {
            self.bump();
        }
        found
    }

    fn eat_kw(&mut self, kw: Kw) -> bool {
        let found = self.at_kw(kw);
        if found {
            self.bump();
        }
        found
    }

    /// From `start` to the end of the last consumed token.
    fn since(&self, start: Span) -> Span {
        Span {
            end: self.last_end.max(start.start),
            ..start
        }
    }

    // ----- Errors -----

    fn error_as(
        &self,
        kind: DiagnosticKind,
        span: Span,
        message: impl Into<String>,
    ) -> Box<Diagnostic> {
        // When the lexer stopped here, its error is the real one.
        if *self.tok() == Tok::Error
            && let Some(error) = &self.lex_error
        {
            return error.clone();
        }
        Box::new(Diagnostic::new(
            kind,
            message,
            self.filename,
            self.source,
            span,
        ))
    }

    fn error_at(&self, span: Span, message: impl Into<String>) -> Box<Diagnostic> {
        self.error_as(DiagnosticKind::SyntaxError, span, message)
    }

    fn error(&self, message: impl Into<String>) -> Box<Diagnostic> {
        self.error_at(self.span(), message)
    }

    fn help(&self, span: Span, message: impl Into<String>, help: &str) -> Box<Diagnostic> {
        let mut error = self.error_at(span, message);
        if *self.tok() != Tok::Error {
            *error = (*error).clone().with_help(help);
        }
        error
    }

    /// "invalid syntax" at the current token, with the most likely explanation.
    fn invalid_syntax(&self) -> Box<Diagnostic> {
        let span = self.span();
        match self.tok() {
            Tok::Op(Op::Bang) => self.help(span, "invalid syntax", "use 'not' instead of '!'"),
            Tok::Kw(kw) => {
                let help = format!("'{}' is a keyword and cannot be used here", kw.text());
                self.help(span, "invalid syntax", &help)
            }
            _ => self.error("invalid syntax"),
        }
    }

    fn expect_op(&mut self, op: Op, message: &str) -> PResult<Span> {
        if self.at_op(op) {
            Ok(self.bump())
        } else {
            Err(self.error(message))
        }
    }

    /// The closing bracket of a display or a call.
    fn expect_close(&mut self, op: Op) -> PResult<Span> {
        if self.at_op(op) {
            return Ok(self.bump());
        }
        if self.at_op(Op::Assign) {
            return Err(self.error("invalid syntax. Maybe you meant '==' or ':=' instead of '='?"));
        }
        if starts_expression(self.tok()) {
            return Err(self.error("invalid syntax. Perhaps you forgot a comma?"));
        }
        Err(self.invalid_syntax())
    }

    /// The `:` that ends the header of a compound statement.
    fn expect_colon(&mut self) -> PResult<()> {
        if self.eat_op(Op::Colon) {
            return Ok(());
        }
        if self.at_op(Op::Assign) {
            return Err(self.error("invalid syntax. Maybe you meant '==' or ':=' instead of '='?"));
        }
        if self.at_kw(Kw::If) {
            return Err(self.help(
                self.span(),
                "expected ':'",
                "use 'elif' instead of 'else if'",
            ));
        }
        Err(self.error("expected ':'"))
    }

    fn name(&mut self) -> PResult<(String, Span)> {
        match self.tok() {
            Tok::Name(name) => {
                let name = name.clone();
                Ok((name, self.bump()))
            }
            Tok::Kw(kw) => {
                let help = format!("'{}' is a keyword and cannot be used as a name", kw.text());
                Err(self.help(self.span(), "invalid syntax", &help))
            }
            _ => Err(self.invalid_syntax()),
        }
    }

    // ----- Nodes -----

    fn enter(&mut self) -> PResult<()> {
        self.depth += 1;
        if self.depth > MAX_RECURSION {
            return Err(self.error("too many nested expressions or blocks"));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn node(&self, kind: ExprKind, span: Span) -> PResult<Expr> {
        let expr = Expr::new(kind, span);
        if expr.height() > MAX_NESTING {
            return Err(self.error_at(span, "expression is nested too deeply"));
        }
        Ok(expr)
    }

    fn statement_node(&self, kind: StmtKind, span: Span) -> PResult<Stmt> {
        let stmt = Stmt::new(kind, span);
        if stmt.height() > MAX_NESTING {
            return Err(self.error_at(span, "statement is nested too deeply"));
        }
        Ok(stmt)
    }

    // ----- Statements -----

    /// Skips to the next statement of the module after an error.
    fn synchronize(&mut self) {
        self.depth = 0;
        loop {
            if *self.tok() == Tok::End || *self.tok() == Tok::Error {
                return;
            }
            let was_boundary = matches!(self.tok(), Tok::Newline | Tok::Dedent);
            self.bump();
            if was_boundary
                && self.indent_level <= 0
                && !matches!(
                    self.tok(),
                    Tok::Indent
                        | Tok::Dedent
                        | Tok::Kw(Kw::Else | Kw::Elif | Kw::Except | Kw::Finally)
                )
            {
                return;
            }
        }
    }

    /// Parses one statement, or one line of statements separated by `;`.
    fn statement(&mut self, body: &mut Vec<Stmt>) -> PResult<()> {
        self.enter()?;
        let stmt = match self.tok() {
            Tok::Kw(Kw::If) => self.if_statement()?,
            Tok::Kw(Kw::While) => self.while_statement()?,
            Tok::Kw(Kw::For) => self.for_statement(self.span(), false)?,
            Tok::Kw(Kw::Try) => self.try_statement()?,
            Tok::Kw(Kw::With) => self.with_statement(self.span(), false)?,
            Tok::Kw(Kw::Def) => self.function(self.span(), Vec::new(), false)?,
            Tok::Kw(Kw::Class) => self.class(Vec::new())?,
            Tok::Kw(Kw::Async) => self.async_statement(Vec::new())?,
            Tok::Op(Op::At) => self.decorated()?,
            Tok::Indent => {
                return Err(self.error_as(
                    DiagnosticKind::IndentationError,
                    self.span(),
                    "unexpected indent",
                ));
            }
            Tok::Kw(kw @ (Kw::Else | Kw::Elif | Kw::Except | Kw::Finally)) => {
                let help = format!(
                    "'{}' has no matching statement at this indentation",
                    kw.text()
                );
                return Err(self.help(self.span(), "invalid syntax", &help));
            }
            Tok::Name(name) if name == "match" && self.looks_like_match() => {
                return Err(self.help(
                    self.span(),
                    "match statements are not supported in Tern",
                    "use if/elif/else",
                ));
            }
            Tok::Name(name) if name == "type" && matches!(self.tok_at(1), Tok::Name(_)) => {
                return Err(self.error("the 'type' statement is not supported in Tern"));
            }
            _ => {
                self.simple_statements(body)?;
                self.leave();
                return Ok(());
            }
        };
        self.leave();
        body.push(stmt);
        Ok(())
    }

    /// `match subject:` followed by an indented `case`.
    fn looks_like_match(&self) -> bool {
        let rest = &self.tokens[self.pos..];
        let Some(end) = rest
            .iter()
            .position(|t| matches!(t.tok, Tok::Newline | Tok::End | Tok::Error))
        else {
            return false;
        };
        end > 2
            && rest[end - 1].tok == Tok::Op(Op::Colon)
            && rest.get(end + 1).is_some_and(|t| t.tok == Tok::Indent)
            && rest
                .get(end + 2)
                .is_some_and(|t| matches!(&t.tok, Tok::Name(n) if n == "case"))
    }

    /// An indented block, or simple statements on the same line. `what` and `line` describe the header
    /// for the error message.
    fn block(&mut self, what: &str, line: u32) -> PResult<Vec<Stmt>> {
        self.expect_colon()?;
        let mut body = Vec::new();
        if *self.tok() != Tok::Newline {
            self.simple_statements(&mut body)?;
            return Ok(body);
        }
        self.bump();
        if *self.tok() != Tok::Indent {
            return Err(self.error_as(
                DiagnosticKind::IndentationError,
                self.span(),
                format!("expected an indented block after {what} on line {line}"),
            ));
        }
        self.bump();
        loop {
            match self.tok() {
                Tok::Dedent => {
                    self.bump();
                    break;
                }
                Tok::End => break,
                Tok::Error => return Err(self.error("invalid syntax")),
                Tok::Newline => {
                    self.bump();
                }
                _ => self.statement(&mut body)?,
            }
        }
        Ok(body)
    }

    fn simple_statements(&mut self, body: &mut Vec<Stmt>) -> PResult<()> {
        loop {
            let stmt = self.simple_statement()?;
            let was_print = matches!(&stmt.kind, StmtKind::Expr(e) if e.as_name() == Some("print"));
            body.push(stmt);
            if self.eat_op(Op::Semi) {
                if *self.tok() == Tok::Newline {
                    self.bump();
                    return Ok(());
                }
                if *self.tok() == Tok::End {
                    return Ok(());
                }
                continue;
            }
            return match self.tok() {
                Tok::Newline => {
                    self.bump();
                    Ok(())
                }
                Tok::End => Ok(()),
                tok if was_print && starts_expression(tok) => {
                    Err(self
                        .error("Missing parentheses in call to 'print'. Did you mean print(...)?"))
                }
                _ => Err(self.invalid_syntax()),
            };
        }
    }

    fn simple_statement(&mut self) -> PResult<Stmt> {
        let start = self.span();
        let kind = match self.tok() {
            Tok::Kw(Kw::Pass) => {
                self.bump();
                StmtKind::Pass
            }
            Tok::Kw(Kw::Break) => {
                self.bump();
                StmtKind::Break
            }
            Tok::Kw(Kw::Continue) => {
                self.bump();
                StmtKind::Continue
            }
            Tok::Kw(Kw::Return) => {
                self.bump();
                let value = if starts_expression(self.tok()) {
                    let value = self.star_expressions()?;
                    self.reject_starred(&value)?;
                    Some(value)
                } else {
                    None
                };
                StmtKind::Return(value)
            }
            Tok::Kw(Kw::Raise) => {
                self.bump();
                let mut exc = None;
                let mut cause = None;
                if starts_expression(self.tok()) {
                    exc = Some(self.expression()?);
                    if self.eat_kw(Kw::From) {
                        cause = Some(self.expression()?);
                    }
                }
                StmtKind::Raise { exc, cause }
            }
            Tok::Kw(Kw::Assert) => {
                self.bump();
                let test = self.expression()?;
                let msg = if self.eat_op(Op::Comma) {
                    Some(self.expression()?)
                } else {
                    None
                };
                StmtKind::Assert { test, msg }
            }
            Tok::Kw(Kw::Del) => self.del_statement()?,
            Tok::Kw(Kw::Import) => self.import_statement()?,
            Tok::Kw(Kw::From) => self.import_from_statement()?,
            Tok::Kw(kw @ (Kw::Global | Kw::Nonlocal)) => {
                let global = *kw == Kw::Global;
                self.bump();
                let mut names = vec![self.name()?.0];
                while self.eat_op(Op::Comma) {
                    names.push(self.name()?.0);
                }
                if global {
                    StmtKind::Global(names)
                } else {
                    StmtKind::Nonlocal(names)
                }
            }
            _ => return self.expression_statement(),
        };
        self.statement_node(kind, self.since(start))
    }

    fn reject_starred(&self, value: &Expr) -> PResult<()> {
        if matches!(value.kind, ExprKind::Starred(_)) {
            return Err(self.error_at(value.span, "can't use starred expression here"));
        }
        Ok(())
    }

    /// The right side of an assignment.
    fn assigned_value(&mut self) -> PResult<Expr> {
        if self.at_kw(Kw::Yield) {
            self.yield_expression()
        } else {
            self.star_expressions()
        }
    }

    /// Expression statement, or any of the three kinds of assignment.
    fn expression_statement(&mut self) -> PResult<Stmt> {
        let start = self.span();
        let parenthesized = self.at_op(Op::LParen);
        let first = self.assigned_value()?;

        let kind = match self.tok() {
            Tok::Op(Op::Colon) => {
                match &first.kind {
                    ExprKind::Name(_) | ExprKind::Attribute { .. } | ExprKind::Subscript { .. } => {
                    }
                    ExprKind::Tuple(_) | ExprKind::List(_) => {
                        return Err(self.error_at(
                            first.span,
                            format!(
                                "only single target (not {}) can be annotated",
                                describe(&first)
                            ),
                        ));
                    }
                    _ => return Err(self.error_at(first.span, "illegal target for annotation")),
                }
                self.bump();
                let simple = first.as_name().is_some() && !parenthesized;
                let annotation = self.expression()?;
                let value = if self.eat_op(Op::Assign) {
                    let value = self.assigned_value()?;
                    self.reject_starred(&value)?;
                    Some(value)
                } else {
                    None
                };
                StmtKind::AnnAssign {
                    target: first,
                    annotation,
                    value,
                    simple,
                }
            }
            Tok::Aug(op) => {
                let op = *op;
                if !matches!(
                    first.kind,
                    ExprKind::Name(_) | ExprKind::Attribute { .. } | ExprKind::Subscript { .. }
                ) {
                    return Err(self.error_at(
                        first.span,
                        format!(
                            "'{}' is an illegal expression for augmented assignment",
                            describe(&first)
                        ),
                    ));
                }
                self.bump();
                let value = self.assigned_value()?;
                self.reject_starred(&value)?;
                StmtKind::AugAssign {
                    target: first,
                    op,
                    value,
                }
            }
            Tok::Op(Op::Assign) => {
                let mut targets = vec![first];
                let value = loop {
                    self.bump();
                    let next = self.assigned_value()?;
                    if !self.at_op(Op::Assign) {
                        break next;
                    }
                    targets.push(next);
                };
                for target in &targets {
                    if matches!(target.kind, ExprKind::Yield(_) | ExprKind::YieldFrom(_)) {
                        return Err(self
                            .error_at(target.span, "assignment to yield expression not possible"));
                    }
                    self.check_target(target, Target::Assign(true))?;
                }
                self.reject_starred(&value)?;
                StmtKind::Assign { targets, value }
            }
            _ => {
                self.reject_starred(&first)?;
                StmtKind::Expr(first)
            }
        };
        self.statement_node(kind, self.since(start))
    }

    /// Checks that an expression may be assigned to or deleted.
    fn check_target(&self, e: &Expr, context: Target) -> PResult<()> {
        match &e.kind {
            ExprKind::Name(_) | ExprKind::Attribute { .. } | ExprKind::Subscript { .. } => Ok(()),
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                let nested = match context {
                    Target::Assign(_) => Target::Assign(false),
                    Target::Delete => Target::Delete,
                };
                let mut starred = false;
                for item in items {
                    match &item.kind {
                        ExprKind::Starred(inner) if context != Target::Delete => {
                            if starred {
                                return Err(self.error_at(
                                    item.span,
                                    "multiple starred expressions in assignment",
                                ));
                            }
                            starred = true;
                            self.check_target(inner, nested)?;
                        }
                        _ => self.check_target(item, nested)?,
                    }
                }
                Ok(())
            }
            ExprKind::Starred(_) if context != Target::Delete => Err(self.error_at(
                e.span,
                "starred assignment target must be in a list or tuple",
            )),
            _ => {
                let what = describe(e);
                let message = match context {
                    Target::Delete => format!("cannot delete {what}"),
                    Target::Assign(top)
                        if top
                            && !matches!(
                                e.kind,
                                ExprKind::Constant(Constant::None | Constant::Bool(_))
                            ) =>
                    {
                        format!(
                            "cannot assign to {what} here. Maybe you meant '==' instead of '='?"
                        )
                    }
                    Target::Assign(_) => format!("cannot assign to {what}"),
                };
                Err(self.error_at(e.span, message))
            }
        }
    }

    fn del_statement(&mut self) -> PResult<StmtKind> {
        self.bump();
        let mut targets = Vec::new();
        loop {
            let target = self.star_expression()?;
            self.check_target(&target, Target::Delete)?;
            targets.push(target);
            if !self.eat_op(Op::Comma) || !starts_expression(self.tok()) {
                break;
            }
        }
        Ok(StmtKind::Delete(targets))
    }

    /// `a.b.c`
    fn dotted_name(&mut self) -> PResult<String> {
        let mut name = self.name()?.0;
        while self.eat_op(Op::Dot) {
            name.push('.');
            name.push_str(&self.name()?.0);
        }
        Ok(name)
    }

    fn alias(&mut self, dotted: bool) -> PResult<Alias> {
        let start = self.span();
        let name = if dotted {
            self.dotted_name()?
        } else {
            self.name()?.0
        };
        let asname = if self.eat_kw(Kw::As) {
            Some(self.name()?.0)
        } else {
            None
        };
        Ok(Alias {
            name,
            asname,
            span: self.since(start),
        })
    }

    fn import_statement(&mut self) -> PResult<StmtKind> {
        self.bump();
        let mut names = vec![self.alias(true)?];
        while self.eat_op(Op::Comma) {
            names.push(self.alias(true)?);
        }
        Ok(StmtKind::Import(names))
    }

    fn import_from_statement(&mut self) -> PResult<StmtKind> {
        self.bump();
        let mut level = 0;
        loop {
            if self.eat_op(Op::Dot) {
                level += 1;
            } else if self.eat_op(Op::Ellipsis) {
                level += 3;
            } else {
                break;
            }
        }
        let module = if level == 0 || !self.at_kw(Kw::Import) {
            Some(self.dotted_name()?)
        } else {
            None
        };
        if !self.eat_kw(Kw::Import) {
            return Err(self.invalid_syntax());
        }
        if self.at_op(Op::Star) {
            return Err(self.help(
                self.span(),
                "'from ... import *' is not supported in Tern",
                "import the names you need",
            ));
        }
        let parenthesized = self.eat_op(Op::LParen);
        let mut names = vec![self.alias(false)?];
        while self.eat_op(Op::Comma) {
            if parenthesized && self.at_op(Op::RParen) {
                break;
            }
            if !parenthesized && matches!(self.tok(), Tok::Newline | Tok::End | Tok::Op(Op::Semi)) {
                return Err(
                    self.error("trailing comma not allowed without surrounding parentheses")
                );
            }
            names.push(self.alias(false)?);
        }
        if parenthesized {
            self.expect_close(Op::RParen)?;
        }
        Ok(StmtKind::ImportFrom {
            module,
            names,
            level,
        })
    }

    /// Records a clause keyword, for the formatter, and consumes it.
    fn clause(&mut self) -> Span {
        self.clause_keywords.push(self.span());
        self.bump()
    }

    fn else_block(&mut self) -> PResult<Vec<Stmt>> {
        if !self.at_kw(Kw::Else) {
            return Ok(Vec::new());
        }
        let keyword = self.clause();
        self.block("'else' statement", keyword.line)
    }

    fn if_statement(&mut self) -> PResult<Stmt> {
        let start = self.bump();
        let test = self.named_expression()?;
        let body = self.block("'if' statement", start.line)?;
        let mut branches = vec![(start, test, body)];
        while self.at_kw(Kw::Elif) {
            if branches.len() >= MAX_NESTING as usize {
                return Err(self.error("too many 'elif' clauses"));
            }
            let keyword = self.clause();
            let test = self.named_expression()?;
            let body = self.block("'elif' statement", keyword.line)?;
            branches.push((keyword, test, body));
        }
        let mut orelse = self.else_block()?;
        while let Some((start, test, body)) = branches.pop() {
            let span = self.since(start);
            let stmt = self.statement_node(StmtKind::If { test, body, orelse }, span)?;
            orelse = vec![stmt];
        }
        orelse.pop().ok_or_else(|| self.invalid_syntax())
    }

    fn while_statement(&mut self) -> PResult<Stmt> {
        let start = self.bump();
        let test = self.named_expression()?;
        let body = self.block("'while' statement", start.line)?;
        let orelse = self.else_block()?;
        self.statement_node(StmtKind::While { test, body, orelse }, self.since(start))
    }

    /// The target of a `for`: stops before `in`.
    fn target_list(&mut self) -> PResult<Expr> {
        let start = self.span();
        let mut items = Vec::new();
        let mut comma = false;
        loop {
            let item = if self.at_op(Op::Star) {
                self.starred()?
            } else {
                self.operators(BIT_OR)?
            };
            items.push(item);
            if !self.eat_op(Op::Comma) {
                break;
            }
            comma = true;
            if !starts_expression(self.tok()) {
                break;
            }
        }
        let target = if items.len() == 1 && !comma {
            items.remove(0)
        } else {
            self.node(ExprKind::Tuple(items), self.since(start))?
        };
        self.check_target(&target, Target::Assign(false))?;
        Ok(target)
    }

    fn expect_in(&mut self) -> PResult<()> {
        if !self.eat_kw(Kw::In) {
            return Err(self.error("'in' expected after for-loop variables"));
        }
        Ok(())
    }

    fn for_statement(&mut self, start: Span, is_async: bool) -> PResult<Stmt> {
        self.bump();
        let target = self.target_list()?;
        self.expect_in()?;
        let iter = self.star_expressions()?;
        self.reject_starred(&iter)?;
        let body = self.block("'for' statement", start.line)?;
        let orelse = self.else_block()?;
        let kind = StmtKind::For {
            target,
            iter,
            body,
            orelse,
            is_async,
        };
        self.statement_node(kind, self.since(start))
    }

    fn try_statement(&mut self) -> PResult<Stmt> {
        let start = self.bump();
        let body = self.block("'try' statement", start.line)?;
        let mut handlers: Vec<ExceptHandler> = Vec::new();
        while self.at_kw(Kw::Except) {
            let keyword = self.bump();
            if self.at_op(Op::Star) {
                return Err(self.error("exception groups ('except*') are not supported in Tern"));
            }
            if let Some(previous) = handlers.last()
                && previous.typ.is_none()
            {
                return Err(self.error_at(previous.span, "default 'except:' must be last"));
            }
            let mut typ = None;
            let mut name = None;
            if !self.at_op(Op::Colon) {
                let first = self.expression()?;
                if self.at_op(Op::Comma) {
                    return Err(self.help(
                        first.span,
                        "multiple exception types must be parenthesized",
                        "write 'except (A, B):'",
                    ));
                }
                typ = Some(first);
                if self.eat_kw(Kw::As) {
                    name = Some(self.name()?.0);
                }
            }
            let handler_body = self.block("'except' statement", keyword.line)?;
            handlers.push(ExceptHandler {
                typ,
                name,
                body: handler_body,
                span: self.since(keyword),
            });
        }
        let orelse = if handlers.is_empty() {
            Vec::new()
        } else {
            self.else_block()?
        };
        let finalbody = if self.at_kw(Kw::Finally) {
            let keyword = self.clause();
            self.block("'finally' statement", keyword.line)?
        } else {
            Vec::new()
        };
        if handlers.is_empty() && finalbody.is_empty() {
            return Err(self.error("expected 'except' or 'finally' block"));
        }
        let kind = StmtKind::Try {
            body,
            handlers,
            orelse,
            finalbody,
        };
        self.statement_node(kind, self.since(start))
    }

    fn with_item(&mut self) -> PResult<WithItem> {
        let context = self.expression()?;
        let target = if self.eat_kw(Kw::As) {
            let target = if self.at_op(Op::Star) {
                self.starred()?
            } else {
                self.operators(BIT_OR)?
            };
            self.check_target(&target, Target::Assign(false))?;
            Some(target)
        } else {
            None
        };
        Ok(WithItem { context, target })
    }

    /// The form `with (a as b, c as d):`. Returns `None`, without consuming anything, when the
    /// parenthesis belongs to an expression instead.
    fn parenthesized_with_items(&mut self) -> Option<Vec<WithItem>> {
        let (pos, last_end, depth) = (self.pos, self.last_end, self.depth);
        let mut attempt = || -> PResult<Vec<WithItem>> {
            self.expect_op(Op::LParen, "expected '('")?;
            let mut items = vec![self.with_item()?];
            while self.eat_op(Op::Comma) {
                if self.at_op(Op::RParen) {
                    break;
                }
                items.push(self.with_item()?);
            }
            self.expect_op(Op::RParen, "expected ')'")?;
            if !self.at_op(Op::Colon) {
                return Err(self.error("expected ':'"));
            }
            Ok(items)
        };
        match attempt() {
            Ok(items) => Some(items),
            Err(_) => {
                (self.pos, self.last_end, self.depth) = (pos, last_end, depth);
                None
            }
        }
    }

    fn with_statement(&mut self, start: Span, is_async: bool) -> PResult<Stmt> {
        self.bump();
        let parenthesized = if self.at_op(Op::LParen) {
            self.parenthesized_with_items()
        } else {
            None
        };
        let items = match parenthesized {
            Some(items) => items,
            None => {
                let mut items = vec![self.with_item()?];
                while self.eat_op(Op::Comma) {
                    items.push(self.with_item()?);
                }
                items
            }
        };
        let body = self.block("'with' statement", start.line)?;
        let kind = StmtKind::With {
            items,
            body,
            is_async,
        };
        self.statement_node(kind, self.since(start))
    }

    fn async_statement(&mut self, decorators: Vec<Expr>) -> PResult<Stmt> {
        let start = self.bump();
        if self.at_kw(Kw::Def) {
            return self.function(start, decorators, true);
        }
        if decorators.is_empty() {
            if self.at_kw(Kw::For) {
                return self.for_statement(start, true);
            }
            if self.at_kw(Kw::With) {
                return self.with_statement(start, true);
            }
        }
        Err(self.invalid_syntax())
    }

    fn decorated(&mut self) -> PResult<Stmt> {
        let mut decorators = Vec::new();
        while self.eat_op(Op::At) {
            decorators.push(self.named_expression()?);
            if *self.tok() != Tok::Newline {
                return Err(self.invalid_syntax());
            }
            self.bump();
        }
        match self.tok() {
            Tok::Kw(Kw::Def) => self.function(self.span(), decorators, false),
            Tok::Kw(Kw::Class) => self.class(decorators),
            Tok::Kw(Kw::Async) => self.async_statement(decorators),
            _ => Err(self.invalid_syntax()),
        }
    }

    fn no_type_parameters(&self) -> PResult<()> {
        if self.at_op(Op::LBracket) {
            return Err(self.error("type parameters are not supported in Tern"));
        }
        Ok(())
    }

    fn function(&mut self, start: Span, decorators: Vec<Expr>, is_async: bool) -> PResult<Stmt> {
        let line = self.bump().line;
        let name = self.name()?.0;
        self.no_type_parameters()?;
        self.expect_op(Op::LParen, "expected '('")?;
        let params = self.parameters(false)?;
        self.expect_close(Op::RParen)?;
        let returns = if self.eat_op(Op::Arrow) {
            Some(self.expression()?)
        } else {
            None
        };
        let body = self.block("function definition", line)?;
        let def = FunctionDef {
            name,
            params,
            body,
            decorators,
            returns,
            is_async,
        };
        self.statement_node(StmtKind::FunctionDef(Box::new(def)), self.since(start))
    }

    fn class(&mut self, decorators: Vec<Expr>) -> PResult<Stmt> {
        let start = self.bump();
        let name = self.name()?.0;
        self.no_type_parameters()?;
        let mut base = None;
        if self.eat_op(Op::LParen) {
            let (mut args, keywords) = self.arguments()?;
            self.expect_close(Op::RParen)?;
            if let Some(keyword) = keywords.first() {
                let message = if keyword.name.as_deref() == Some("metaclass") {
                    "metaclasses are not supported in Tern"
                } else {
                    "class keyword arguments are not supported in Tern"
                };
                return Err(self.error_at(keyword.span, message));
            }
            if args.len() > 1 {
                return Err(self.error_at(
                    args[1].span,
                    "multiple inheritance is not supported in Tern (a class has at most one base class)",
                ));
            }
            if let Some(first) = args.first()
                && matches!(first.kind, ExprKind::Starred(_))
            {
                return Err(self.error_at(
                    first.span,
                    "a starred base class is not supported in Tern (name the single base class)",
                ));
            }
            base = args.pop();
        }
        let body = self.block("class definition", start.line)?;
        let def = ClassDef {
            name,
            base,
            body,
            decorators,
        };
        self.statement_node(StmtKind::ClassDef(Box::new(def)), self.since(start))
    }

    /// The parameters of a `def` (ending before `)`) or of a `lambda` (ending before `:`).
    fn parameters(&mut self, lambda: bool) -> PResult<Params> {
        let close = if lambda { Op::Colon } else { Op::RParen };
        let mut params = Params::default();
        // `*` or `*args` was seen, so what follows is keyword-only.
        let mut star: Option<Span> = None;
        let mut slash = false;
        let mut defaults = false;
        let mut names = HashSet::new();

        while !self.at_op(close) {
            if params.kwarg.is_some() {
                return Err(self.error("arguments cannot follow var-keyword argument"));
            }
            if self.at_op(Op::Slash) {
                let message = if slash {
                    Some("/ may appear only once")
                } else if star.is_some() {
                    Some("/ must be ahead of *")
                } else if params.args.is_empty() {
                    Some("at least one argument must precede /")
                } else {
                    None
                };
                if let Some(message) = message {
                    return Err(self.error(message));
                }
                self.bump();
                slash = true;
                params.posonly = std::mem::take(&mut params.args);
            } else if self.at_op(Op::Star) {
                if star.is_some() {
                    return Err(self.error("* argument may appear only once"));
                }
                let span = self.bump();
                star = Some(span);
                if !self.at_op(close) && !self.at_op(Op::Comma) {
                    let param = self.parameter(lambda, &mut names)?;
                    if self.at_op(Op::Assign) {
                        return Err(self.error("var-positional argument cannot have default value"));
                    }
                    params.vararg = Some(Box::new(param));
                }
            } else if self.eat_op(Op::DoubleStar) {
                let param = self.parameter(lambda, &mut names)?;
                if self.at_op(Op::Assign) {
                    return Err(self.error("var-keyword argument cannot have default value"));
                }
                params.kwarg = Some(Box::new(param));
            } else {
                let mut param = self.parameter(lambda, &mut names)?;
                if self.eat_op(Op::Assign) {
                    if !starts_expression(self.tok()) {
                        return Err(self.error("expected default value expression"));
                    }
                    param.default = Some(self.expression()?);
                }
                if star.is_some() {
                    params.kwonly.push(param);
                } else {
                    if param.default.is_some() {
                        defaults = true;
                    } else if defaults {
                        return Err(self.error_at(
                            param.span,
                            "parameter without a default follows parameter with a default",
                        ));
                    }
                    params.args.push(param);
                }
            }
            if !self.eat_op(Op::Comma) {
                break;
            }
        }
        if let Some(span) = star
            && params.vararg.is_none()
            && params.kwonly.is_empty()
        {
            return Err(self.error_at(span, "named arguments must follow bare *"));
        }
        Ok(params)
    }

    /// `name` or `name: annotation`.
    fn parameter(&mut self, lambda: bool, names: &mut HashSet<String>) -> PResult<Param> {
        let (name, start) = self.name()?;
        if !names.insert(name.clone()) {
            return Err(self.error_at(
                start,
                format!("duplicate argument '{name}' in function definition"),
            ));
        }
        let annotation = if !lambda && self.eat_op(Op::Colon) {
            Some(self.expression()?)
        } else {
            None
        };
        Ok(Param {
            name,
            annotation,
            default: None,
            span: self.since(start),
        })
    }

    // ----- Expressions -----

    /// `a, b, *c`: a tuple if there is a comma.
    fn star_expressions(&mut self) -> PResult<Expr> {
        let start = self.span();
        let first = self.star_expression()?;
        if !self.at_op(Op::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat_op(Op::Comma) {
            if !starts_expression(self.tok()) {
                break;
            }
            items.push(self.star_expression()?);
        }
        self.node(ExprKind::Tuple(items), self.since(start))
    }

    fn star_expression(&mut self) -> PResult<Expr> {
        if self.at_op(Op::Star) {
            self.starred()
        } else {
            self.expression()
        }
    }

    /// `*value`
    fn starred(&mut self) -> PResult<Expr> {
        let start = self.bump();
        let value = self.operators(BIT_OR)?;
        self.node(ExprKind::Starred(Box::new(value)), self.since(start))
    }

    /// An element of a display: may be starred or an unparenthesized `name := value`.
    fn star_named_expression(&mut self) -> PResult<Expr> {
        if self.at_op(Op::Star) {
            self.starred()
        } else {
            self.named_expression()
        }
    }

    fn named_expression(&mut self) -> PResult<Expr> {
        if let Tok::Name(name) = self.tok()
            && *self.tok_at(1) == Tok::Op(Op::Walrus)
        {
            let name = name.clone();
            let start = self.bump();
            let target = self.node(ExprKind::Name(name), start)?;
            self.bump();
            let value = self.expression()?;
            let kind = ExprKind::NamedExpr {
                target: Box::new(target),
                value: Box::new(value),
            };
            return self.node(kind, self.since(start));
        }
        let expr = self.expression()?;
        if self.at_op(Op::Walrus) {
            return Err(self.error_at(
                expr.span,
                format!("cannot use assignment expressions with {}", describe(&expr)),
            ));
        }
        Ok(expr)
    }

    /// A full expression: `lambda`, `a if b else c` or anything tighter.
    fn expression(&mut self) -> PResult<Expr> {
        self.enter()?;
        let expr = self.conditional()?;
        self.leave();
        Ok(expr)
    }

    fn conditional(&mut self) -> PResult<Expr> {
        if self.at_kw(Kw::Lambda) {
            return self.lambda();
        }
        let start = self.span();
        let body = self.operators(OR)?;
        if !self.eat_kw(Kw::If) {
            return Ok(body);
        }
        let test = self.operators(OR)?;
        if !self.eat_kw(Kw::Else) {
            return Err(self.error("expected 'else' after 'if' expression"));
        }
        let orelse = self.expression()?;
        let kind = ExprKind::IfExp {
            test: Box::new(test),
            body: Box::new(body),
            orelse: Box::new(orelse),
        };
        self.node(kind, self.since(start))
    }

    fn lambda(&mut self) -> PResult<Expr> {
        let start = self.bump();
        let params = self.parameters(true)?;
        self.expect_op(Op::Colon, "expected ':'")?;
        let body = self.expression()?;
        let kind = ExprKind::Lambda {
            params: Box::new(params),
            body: Box::new(body),
        };
        self.node(kind, self.since(start))
    }

    fn yield_expression(&mut self) -> PResult<Expr> {
        let start = self.bump();
        let kind = if self.eat_kw(Kw::From) {
            ExprKind::YieldFrom(Box::new(self.expression()?))
        } else if starts_expression(self.tok()) {
            let value = self.star_expressions()?;
            self.reject_starred(&value)?;
            ExprKind::Yield(Some(Box::new(value)))
        } else {
            ExprKind::Yield(None)
        };
        self.node(kind, self.since(start))
    }

    fn infix(&self) -> Option<(u8, Infix)> {
        use Infix::{Binary, Compare};
        Some(match self.tok() {
            Tok::Kw(Kw::Or) => (OR, Infix::Bool(BoolOp::Or)),
            Tok::Kw(Kw::And) => (AND, Infix::Bool(BoolOp::And)),
            Tok::Kw(Kw::In | Kw::Is) => (COMPARISON, Compare),
            Tok::Kw(Kw::Not) if *self.tok_at(1) == Tok::Kw(Kw::In) => (COMPARISON, Compare),
            Tok::Op(op) => match op {
                Op::Eq | Op::NotEq | Op::Lt | Op::LtE | Op::Gt | Op::GtE => (COMPARISON, Compare),
                Op::Pipe => (BIT_OR, Binary(BinOp::BitOr)),
                Op::Caret => (BIT_XOR, Binary(BinOp::BitXor)),
                Op::Amp => (BIT_AND, Binary(BinOp::BitAnd)),
                Op::LShift => (SHIFT, Binary(BinOp::LShift)),
                Op::RShift => (SHIFT, Binary(BinOp::RShift)),
                Op::Plus => (ARITH, Binary(BinOp::Add)),
                Op::Minus => (ARITH, Binary(BinOp::Sub)),
                Op::Star => (TERM, Binary(BinOp::Mul)),
                Op::At => (TERM, Binary(BinOp::MatMul)),
                Op::Slash => (TERM, Binary(BinOp::Div)),
                Op::DoubleSlash => (TERM, Binary(BinOp::FloorDiv)),
                Op::Percent => (TERM, Binary(BinOp::Mod)),
                Op::DoubleStar => (POWER, Binary(BinOp::Pow)),
                _ => return None,
            },
            _ => return None,
        })
    }

    fn comparison_operator(&mut self) -> Option<CmpOp> {
        let op = match self.tok() {
            Tok::Op(Op::Eq) => CmpOp::Eq,
            Tok::Op(Op::NotEq) => CmpOp::NotEq,
            Tok::Op(Op::Lt) => CmpOp::Lt,
            Tok::Op(Op::LtE) => CmpOp::LtE,
            Tok::Op(Op::Gt) => CmpOp::Gt,
            Tok::Op(Op::GtE) => CmpOp::GtE,
            Tok::Kw(Kw::In) => CmpOp::In,
            Tok::Kw(Kw::Not) if *self.tok_at(1) == Tok::Kw(Kw::In) => {
                self.bump();
                CmpOp::NotIn
            }
            Tok::Kw(Kw::Is) if *self.tok_at(1) == Tok::Kw(Kw::Not) => {
                self.bump();
                CmpOp::IsNot
            }
            Tok::Kw(Kw::Is) => CmpOp::Is,
            _ => return None,
        };
        self.bump();
        Some(op)
    }

    /// Operators that bind at least as tightly as `min`.
    fn operators(&mut self, min: u8) -> PResult<Expr> {
        self.enter()?;
        let start = self.span();
        let mut left = match self.tok() {
            Tok::Kw(Kw::Not) if min <= NOT => {
                self.bump();
                let operand = self.operators(NOT)?;
                self.unary(UnaryOp::Not, operand, start)?
            }
            Tok::Op(op @ (Op::Minus | Op::Plus | Op::Tilde)) if min <= FACTOR => {
                let op = match op {
                    Op::Minus => UnaryOp::Neg,
                    Op::Plus => UnaryOp::Pos,
                    _ => UnaryOp::Invert,
                };
                if op == UnaryOp::Neg && self.smallest_int() {
                    self.bump();
                    self.bump();
                    self.node(
                        ExprKind::Constant(Constant::Int(i64::MIN)),
                        self.since(start),
                    )?
                } else {
                    self.bump();
                    let operand = self.operators(FACTOR)?;
                    self.unary(op, operand, start)?
                }
            }
            Tok::Kw(Kw::Await) if min <= AWAIT => {
                self.bump();
                let value = self.primary()?;
                self.node(ExprKind::Await(Box::new(value)), self.since(start))?
            }
            _ => self.primary()?,
        };

        while let Some((power, infix)) = self.infix() {
            if power < min {
                break;
            }
            let kind = match infix {
                Infix::Bool(op) => {
                    let mut values = vec![left];
                    while matches!(self.infix(), Some((_, Infix::Bool(next))) if next == op) {
                        self.bump();
                        values.push(self.operators(power + 1)?);
                    }
                    ExprKind::BoolOp { op, values }
                }
                Infix::Compare => {
                    let mut rest = Vec::new();
                    while let Some(op) = self.comparison_operator() {
                        rest.push((op, self.operators(BIT_OR)?));
                    }
                    ExprKind::Compare {
                        left: Box::new(left),
                        rest,
                    }
                }
                Infix::Binary(op) => {
                    self.bump();
                    // `**` groups to the right and takes a unary operand: `2 ** -1`.
                    let next = if op == BinOp::Pow { FACTOR } else { power + 1 };
                    let right = self.operators(next)?;
                    ExprKind::BinOp {
                        left: Box::new(left),
                        op,
                        right: Box::new(right),
                    }
                }
            };
            left = self.node(kind, self.since(start))?;
        }
        self.leave();
        Ok(left)
    }

    fn unary(&self, op: UnaryOp, operand: Expr, start: Span) -> PResult<Expr> {
        let kind = ExprKind::UnaryOp {
            op,
            operand: Box::new(operand),
        };
        self.node(kind, self.since(start))
    }

    /// `-9223372036854775808` is the one literal that only fits once negated.
    fn smallest_int(&self) -> bool {
        *self.tok_at(1) == Tok::Int(1 << 63)
            && !matches!(
                self.tok_at(2),
                Tok::Op(Op::DoubleStar | Op::Dot | Op::LParen | Op::LBracket)
            )
    }

    /// An atom followed by attribute accesses, calls and subscripts.
    fn primary(&mut self) -> PResult<Expr> {
        let start = self.span();
        let mut expr = self.atom()?;
        loop {
            let kind = match self.tok() {
                Tok::Op(Op::Dot) => {
                    self.bump();
                    let attr = self.name()?.0;
                    ExprKind::Attribute {
                        value: Box::new(expr),
                        attr,
                    }
                }
                Tok::Op(Op::LParen) => {
                    self.bump();
                    let (args, keywords) = self.arguments()?;
                    self.expect_close(Op::RParen)?;
                    ExprKind::Call {
                        func: Box::new(expr),
                        args,
                        keywords,
                    }
                }
                Tok::Op(Op::LBracket) => {
                    self.bump();
                    let index = self.subscript()?;
                    self.expect_close(Op::RBracket)?;
                    ExprKind::Subscript {
                        value: Box::new(expr),
                        index: Box::new(index),
                    }
                }
                _ => return Ok(expr),
            };
            expr = self.node(kind, self.since(start))?;
        }
    }

    /// The arguments of a call, after `(` and up to `)`.
    fn arguments(&mut self) -> PResult<(Vec<Expr>, Vec<Keyword>)> {
        let open = self.tokens[self.pos - 1].span;
        let mut args: Vec<Expr> = Vec::new();
        let mut keywords: Vec<Keyword> = Vec::new();
        let mut unpacked_mapping = false;
        let mut named = HashSet::new();
        while !self.at_op(Op::RParen) {
            let start = self.span();
            if self.eat_op(Op::DoubleStar) {
                let value = self.expression()?;
                unpacked_mapping = true;
                keywords.push(Keyword {
                    name: None,
                    value,
                    span: self.since(start),
                });
            } else if self.at_op(Op::Star) {
                self.bump();
                let value = self.expression()?;
                let span = self.since(start);
                if unpacked_mapping {
                    return Err(self.error_at(
                        span,
                        "iterable argument unpacking follows keyword argument unpacking",
                    ));
                }
                args.push(self.node(ExprKind::Starred(Box::new(value)), span)?);
            } else if let Tok::Name(name) = self.tok()
                && *self.tok_at(1) == Tok::Op(Op::Assign)
            {
                let name = name.clone();
                self.bump();
                self.bump();
                let value = self.expression()?;
                if !named.insert(name.clone()) {
                    return Err(self.error_at(start, format!("keyword argument repeated: {name}")));
                }
                keywords.push(Keyword {
                    name: Some(name),
                    value,
                    span: self.since(start),
                });
            } else {
                let mut value = self.named_expression()?;
                if self.at_kw(Kw::For) || self.at_kw(Kw::Async) {
                    let first = args.is_empty() && keywords.is_empty();
                    let generators = self.comprehensions()?;
                    if !first || !self.at_op(Op::RParen) {
                        return Err(self.error_at(
                            self.since(start),
                            "Generator expression must be parenthesized",
                        ));
                    }
                    // The parentheses of the call are those of the generator.
                    let span = Span {
                        end: self.span().end,
                        ..open
                    };
                    value = self.node(
                        ExprKind::GeneratorExp {
                            element: Box::new(value),
                            generators,
                        },
                        span,
                    )?;
                }
                if self.at_op(Op::Assign) {
                    return Err(self.error_at(
                        value.span,
                        "expression cannot contain assignment, perhaps you meant \"==\"?",
                    ));
                }
                if unpacked_mapping {
                    return Err(self.error_at(
                        value.span,
                        "positional argument follows keyword argument unpacking",
                    ));
                }
                if !keywords.is_empty() {
                    return Err(
                        self.error_at(value.span, "positional argument follows keyword argument")
                    );
                }
                args.push(value);
            }
            if !self.eat_op(Op::Comma) {
                break;
            }
        }
        Ok((args, keywords))
    }

    /// What goes between the brackets of a subscript.
    fn subscript(&mut self) -> PResult<Expr> {
        let start = self.span();
        let mut items = Vec::new();
        let mut comma = false;
        loop {
            items.push(if self.at_op(Op::Star) {
                self.starred()?
            } else {
                self.slice()?
            });
            if !self.eat_op(Op::Comma) {
                break;
            }
            comma = true;
            if self.at_op(Op::RBracket) {
                break;
            }
        }
        let single = items.len() == 1 && !comma;
        if single && !matches!(items[0].kind, ExprKind::Starred(_)) {
            return Ok(items.remove(0));
        }
        self.node(ExprKind::Tuple(items), self.since(start))
    }

    fn slice_bound(&mut self) -> PResult<Option<Box<Expr>>> {
        if matches!(self.tok(), Tok::Op(Op::Colon | Op::Comma | Op::RBracket)) {
            return Ok(None);
        }
        Ok(Some(Box::new(self.expression()?)))
    }

    fn slice(&mut self) -> PResult<Expr> {
        let start = self.span();
        let lower = if self.at_op(Op::Colon) {
            None
        } else {
            let walrus = *self.tok_at(1) == Tok::Op(Op::Walrus);
            let first = self.named_expression()?;
            if !self.at_op(Op::Colon) {
                return Ok(first);
            }
            if walrus && matches!(first.kind, ExprKind::NamedExpr { .. }) {
                return Err(self.invalid_syntax());
            }
            Some(Box::new(first))
        };
        self.expect_op(Op::Colon, "invalid syntax")?;
        let upper = self.slice_bound()?;
        let step = if self.eat_op(Op::Colon) {
            self.slice_bound()?
        } else {
            None
        };
        self.node(ExprKind::Slice { lower, upper, step }, self.since(start))
    }

    fn atom(&mut self) -> PResult<Expr> {
        let span = self.span();
        let kind = match self.tok() {
            Tok::Name(name) => ExprKind::Name(name.clone()),
            Tok::Int(value) => match i64::try_from(*value) {
                Ok(value) => ExprKind::Constant(Constant::Int(value)),
                Err(_) => return Err(self.error(TOO_LARGE)),
            },
            Tok::Float(value) => ExprKind::Constant(Constant::Float(*value)),
            Tok::Kw(Kw::None) => ExprKind::Constant(Constant::None),
            Tok::Kw(Kw::True) => ExprKind::Constant(Constant::Bool(true)),
            Tok::Kw(Kw::False) => ExprKind::Constant(Constant::Bool(false)),
            Tok::Str(_) | Tok::FStringStart => return self.strings(),
            Tok::Op(Op::LParen) => return self.parenthesized(),
            Tok::Op(Op::LBracket) => return self.list(),
            Tok::Op(Op::LBrace) => return self.dict_or_set(),
            Tok::Op(Op::Ellipsis) => {
                return Err(self.help(
                    span,
                    "'...' (Ellipsis) is not supported in Tern",
                    "use 'pass' for an empty block",
                ));
            }
            _ => return Err(self.invalid_syntax()),
        };
        self.bump();
        self.node(kind, span)
    }

    /// `( ... )`: a group, a tuple or a generator expression.
    fn parenthesized(&mut self) -> PResult<Expr> {
        let start = self.bump();
        if self.eat_op(Op::RParen) {
            return self.node(ExprKind::Tuple(Vec::new()), self.since(start));
        }
        if self.at_kw(Kw::Yield) {
            let value = self.yield_expression()?;
            self.expect_close(Op::RParen)?;
            return Ok(value);
        }
        let first = self.star_named_expression()?;
        if self.at_kw(Kw::For) || self.at_kw(Kw::Async) {
            self.no_unpacking(&first)?;
            let generators = self.comprehensions()?;
            self.expect_close(Op::RParen)?;
            let kind = ExprKind::GeneratorExp {
                element: Box::new(first),
                generators,
            };
            return self.node(kind, self.since(start));
        }
        if self.at_op(Op::Comma) {
            let items = self.rest_of_display(first, Op::RParen)?;
            return self.node(ExprKind::Tuple(items), self.since(start));
        }
        self.expect_close(Op::RParen)?;
        self.reject_starred(&first)?;
        Ok(first)
    }

    fn no_unpacking(&self, element: &Expr) -> PResult<()> {
        if matches!(element.kind, ExprKind::Starred(_)) {
            return Err(self.error_at(
                element.span,
                "iterable unpacking cannot be used in comprehension",
            ));
        }
        Ok(())
    }

    /// The elements after the first one, and the closing bracket.
    fn rest_of_display(&mut self, first: Expr, close: Op) -> PResult<Vec<Expr>> {
        let mut items = vec![first];
        while self.eat_op(Op::Comma) {
            if self.at_op(close) {
                break;
            }
            items.push(self.star_named_expression()?);
        }
        if self.at_kw(Kw::For) {
            return Err(self.error_at(
                items[0].span,
                "did you forget parentheses around the comprehension target?",
            ));
        }
        self.expect_close(close)?;
        Ok(items)
    }

    fn list(&mut self) -> PResult<Expr> {
        let start = self.bump();
        if self.eat_op(Op::RBracket) {
            return self.node(ExprKind::List(Vec::new()), self.since(start));
        }
        let first = self.star_named_expression()?;
        if self.at_kw(Kw::For) || self.at_kw(Kw::Async) {
            self.no_unpacking(&first)?;
            let generators = self.comprehensions()?;
            self.expect_close(Op::RBracket)?;
            let kind = ExprKind::ListComp {
                element: Box::new(first),
                generators,
            };
            return self.node(kind, self.since(start));
        }
        let items = self.rest_of_display(first, Op::RBracket)?;
        self.node(ExprKind::List(items), self.since(start))
    }

    fn dict_or_set(&mut self) -> PResult<Expr> {
        let start = self.bump();
        if self.eat_op(Op::RBrace) {
            return self.node(ExprKind::Dict(Vec::new()), self.since(start));
        }
        if self.at_op(Op::DoubleStar) {
            return self.dict(start, Vec::new());
        }
        // `{x := 1: 2}` is not allowed, but `{x := 1}` and `{(x := 1): 2}` are.
        let bare_walrus = *self.tok_at(1) == Tok::Op(Op::Walrus);
        let first = self.star_named_expression()?;
        if self.at_op(Op::Colon) {
            let bare = bare_walrus && matches!(first.kind, ExprKind::NamedExpr { .. });
            if bare || matches!(first.kind, ExprKind::Starred(_)) {
                return Err(self.invalid_syntax());
            }
            self.bump();
            let value = self.expression()?;
            if self.at_kw(Kw::For) || self.at_kw(Kw::Async) {
                let generators = self.comprehensions()?;
                self.expect_close(Op::RBrace)?;
                let kind = ExprKind::DictComp {
                    key: Box::new(first),
                    value: Box::new(value),
                    generators,
                };
                return self.node(kind, self.since(start));
            }
            let entry = DictEntry {
                key: Some(first),
                value,
            };
            let entries = vec![entry];
            if !self.eat_op(Op::Comma) {
                self.expect_close(Op::RBrace)?;
                return self.node(ExprKind::Dict(entries), self.since(start));
            }
            return self.dict(start, entries);
        }
        if self.at_kw(Kw::For) || self.at_kw(Kw::Async) {
            self.no_unpacking(&first)?;
            let generators = self.comprehensions()?;
            self.expect_close(Op::RBrace)?;
            let kind = ExprKind::SetComp {
                element: Box::new(first),
                generators,
            };
            return self.node(kind, self.since(start));
        }
        let items = self.rest_of_display(first, Op::RBrace)?;
        self.node(ExprKind::Set(items), self.since(start))
    }

    /// The remaining entries of a dict display, and the closing brace.
    fn dict(&mut self, start: Span, mut entries: Vec<DictEntry>) -> PResult<Expr> {
        while !self.at_op(Op::RBrace) {
            if self.eat_op(Op::DoubleStar) {
                let value = self.operators(BIT_OR)?;
                if self.at_kw(Kw::For) && entries.is_empty() {
                    return Err(self.error_at(
                        value.span,
                        "dict unpacking cannot be used in dict comprehension",
                    ));
                }
                entries.push(DictEntry { key: None, value });
            } else {
                let key = self.expression()?;
                self.expect_op(Op::Colon, "':' expected after dictionary key")?;
                let value = self.expression()?;
                entries.push(DictEntry {
                    key: Some(key),
                    value,
                });
            }
            if !self.eat_op(Op::Comma) {
                break;
            }
        }
        self.expect_close(Op::RBrace)?;
        self.node(ExprKind::Dict(entries), self.since(start))
    }

    /// One or more `for ... in ... if ...` clauses.
    fn comprehensions(&mut self) -> PResult<Vec<Comprehension>> {
        let mut generators = Vec::new();
        loop {
            let is_async = self.at_kw(Kw::Async) && *self.tok_at(1) == Tok::Kw(Kw::For);
            if is_async {
                self.bump();
            } else if !self.at_kw(Kw::For) {
                break;
            }
            self.bump();
            let target = self.target_list()?;
            self.expect_in()?;
            let iter = self.operators(OR)?;
            let mut ifs = Vec::new();
            while self.eat_kw(Kw::If) {
                ifs.push(self.operators(OR)?);
            }
            generators.push(Comprehension {
                target,
                iter,
                ifs,
                is_async,
            });
        }
        if generators.is_empty() {
            return Err(self.invalid_syntax());
        }
        Ok(generators)
    }

    // ----- Strings -----

    /// Adjacent string literals and f-strings make a single node.
    fn strings(&mut self) -> PResult<Expr> {
        let start = self.span();
        let mut parts = Vec::new();
        let mut formatted = false;
        loop {
            match self.tok() {
                Tok::Str(text) => {
                    push_literal(&mut parts, text);
                    self.bump();
                }
                Tok::FStringStart => {
                    formatted = true;
                    self.fstring(&mut parts)?;
                }
                _ => break,
            }
        }
        let kind = if formatted {
            ExprKind::FString(parts)
        } else {
            let text = match parts.pop() {
                Some(FStringPart::Literal(text)) => text,
                _ => String::new(),
            };
            ExprKind::Constant(Constant::Str(text))
        };
        self.node(kind, self.since(start))
    }

    fn fstring(&mut self, parts: &mut Vec<FStringPart>) -> PResult<()> {
        self.bump();
        loop {
            match self.tok() {
                Tok::FStringMiddle(text) => {
                    push_literal(parts, text);
                    self.bump();
                }
                Tok::Op(Op::LBrace) => self.field(parts)?,
                Tok::FStringEnd => {
                    self.bump();
                    return Ok(());
                }
                _ => return Err(self.error("f-string: expecting '}'")),
            }
        }
    }

    /// `{value=!r:spec}`
    fn field(&mut self, parts: &mut Vec<FStringPart>) -> PResult<()> {
        self.enter()?;
        let open = self.bump();
        match self.tok() {
            Tok::Op(op @ (Op::Assign | Op::Bang | Op::Colon | Op::RBrace)) => {
                let symbol = match op {
                    Op::Assign => "=",
                    Op::Bang => "!",
                    Op::Colon => ":",
                    _ => "}",
                };
                return Err(self.error(format!(
                    "f-string: valid expression required before '{symbol}'"
                )));
            }
            Tok::Kw(Kw::Lambda) => {
                return Err(
                    self.error("f-string: lambda expressions are not allowed without parentheses")
                );
            }
            _ => {}
        }
        let value = self.assigned_value()?;
        self.reject_starred(&value)?;

        // `{x=}` shows the source of the expression, spaces included, and then its repr.
        let mut shown = None;
        if self.eat_op(Op::Assign) {
            // Empty when the lexer stopped here: its token does not come after the `=`.
            let range = open.end as usize..self.span().start as usize;
            shown = Some(without_comments(self.source.get(range).unwrap_or_default()));
        }

        let mut conversion = None;
        if self.at_op(Op::Bang) {
            let bang = self.bump();
            let letter = match self.tok() {
                Tok::Name(letter) => letter.clone(),
                _ => return Err(self.error("f-string: missing conversion character")),
            };
            if self.span().start != bang.end {
                return Err(self.error(
                    "f-string: conversion type must come right after the exclamation mark",
                ));
            }
            conversion = Some(match letter.as_str() {
                "r" => Conversion::Repr,
                "s" => Conversion::Str,
                "a" => {
                    return Err(self
                        .error("the '!a' conversion is not supported in Tern; use '!r' or '!s'"));
                }
                _ => {
                    return Err(self.error(format!(
                        "f-string: invalid conversion character '{letter}': expected 's' or 'r'"
                    )));
                }
            });
            self.bump();
        }

        let mut format_spec = None;
        if self.eat_op(Op::Colon) {
            let mut spec = Vec::new();
            loop {
                match self.tok() {
                    Tok::FStringMiddle(text) => {
                        push_literal(&mut spec, text);
                        self.bump();
                    }
                    Tok::Op(Op::LBrace) => self.field(&mut spec)?,
                    _ => break,
                }
            }
            format_spec = Some(spec);
        }
        if !self.eat_op(Op::RBrace) {
            return Err(self.error("f-string: expecting '=', or '!', or ':', or '}'"));
        }

        if let Some(text) = shown {
            push_literal(parts, &text);
            if conversion.is_none() && format_spec.is_none() {
                conversion = Some(Conversion::Repr);
            }
        }
        parts.push(FStringPart::Field(Box::new(FStringField {
            value,
            conversion,
            format_spec,
        })));
        self.leave();
        Ok(())
    }
}

/// Appends literal text, keeping literal parts merged and non-empty.
fn push_literal(parts: &mut Vec<FStringPart>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(FStringPart::Literal(last)) = parts.last_mut() {
        last.push_str(text);
    } else {
        parts.push(FStringPart::Literal(text.to_string()));
    }
}

/// The text of a `{x=}` field as Python shows it: comments removed, newlines normalised.
fn without_comments(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if !text.contains('#') {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut quote = None;
    let mut escaped = false;
    let mut comment = false;
    for c in text.chars() {
        if comment {
            if c != '\n' {
                continue;
            }
            comment = false;
        }
        match quote {
            Some(q) => {
                if !escaped && c == q {
                    quote = None;
                }
                escaped = !escaped && c == '\\';
            }
            None if c == '#' => {
                comment = true;
                continue;
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            None => {}
        }
        out.push(c);
    }
    out
}
