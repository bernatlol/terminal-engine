//! Rules about where a construct may appear, which the grammar alone does not express. CPython reports
//! these as `SyntaxError` when it compiles. Name resolution rules (`global`, `nonlocal`) belong to the
//! compiler.

use crate::ast::*;
use crate::diagnostic::{Diagnostic, DiagnosticKind};

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Module,
    Class,
    Function { is_async: bool },
    Lambda,
}

/// What is known about the function (or class, or module) being checked.
struct Frame {
    scope: Scope,
    loops: u32,
    has_yield: bool,
    /// The first `return value`.
    returned: Option<Span>,
}

impl Frame {
    fn new(scope: Scope) -> Frame {
        Frame {
            scope,
            loops: 0,
            has_yield: false,
            returned: None,
        }
    }
}

struct Checker<'a> {
    module: &'a Module,
    errors: Vec<Diagnostic>,
    frame: Frame,
    /// The kind of the innermost comprehension being walked.
    comprehension: Option<&'static str>,
    /// Where the outermost of the comprehensions being walked is.
    comprehension_span: Span,
    /// Iteration variables of the enclosing comprehensions.
    loop_variables: Vec<&'a str>,
    generator_depth: u32,
    iterable_depth: u32,
}

pub(crate) fn check(module: &Module) -> Vec<Diagnostic> {
    let mut checker = Checker {
        module,
        errors: Vec::new(),
        frame: Frame::new(Scope::Module),
        comprehension: None,
        comprehension_span: Span::default(),
        loop_variables: Vec::new(),
        generator_depth: 0,
        iterable_depth: 0,
    };
    checker.statements(&module.body);
    checker.errors
}

fn target_names<'a>(target: &'a Expr, names: &mut Vec<&'a str>) {
    match &target.kind {
        ExprKind::Name(name) => names.push(name),
        ExprKind::Tuple(items) | ExprKind::List(items) => {
            items.iter().for_each(|item| target_names(item, names));
        }
        ExprKind::Starred(inner) => target_names(inner, names),
        _ => {}
    }
}

impl<'a> Checker<'a> {
    fn error(&mut self, span: Span, message: impl Into<String>) {
        if self.errors.len() < 20 {
            self.errors.push(Diagnostic::new(
                DiagnosticKind::SyntaxError,
                message,
                &self.module.filename,
                &self.module.source,
                span,
            ));
        }
    }

    fn statements(&mut self, body: &'a [Stmt]) {
        body.iter().for_each(|s| self.statement(s));
    }

    fn loop_body(&mut self, body: &'a [Stmt]) {
        self.frame.loops += 1;
        self.statements(body);
        self.frame.loops -= 1;
    }

    fn require_async(&mut self, span: Span, message: &str) {
        if self.frame.scope != (Scope::Function { is_async: true }) {
            self.error(span, message);
        }
    }

    /// Walks a new function or class body with its own frame, and returns that frame.
    fn inside(&mut self, scope: Scope, walk: impl FnOnce(&mut Self)) -> Frame {
        let frame = std::mem::replace(&mut self.frame, Frame::new(scope));
        let comprehension = self.comprehension.take();
        let generator_depth = std::mem::take(&mut self.generator_depth);
        walk(self);
        self.comprehension = comprehension;
        self.generator_depth = generator_depth;
        std::mem::replace(&mut self.frame, frame)
    }

    fn statement(&mut self, stmt: &'a Stmt) {
        if self.frame.scope == Scope::Class {
            self.class_member(stmt);
        }
        match &stmt.kind {
            StmtKind::Return(value) => {
                if !matches!(self.frame.scope, Scope::Function { .. }) {
                    self.error(stmt.span, "'return' outside function");
                }
                if value.is_some() {
                    self.frame.returned.get_or_insert(stmt.span);
                }
            }
            StmtKind::Break if self.frame.loops == 0 => {
                self.error(stmt.span, "'break' outside loop");
            }
            StmtKind::Continue if self.frame.loops == 0 => {
                self.error(stmt.span, "'continue' not properly in loop");
            }
            StmtKind::Nonlocal(_) if self.frame.scope == Scope::Module => {
                self.error(
                    stmt.span,
                    "nonlocal declaration not allowed at module level",
                );
            }
            StmtKind::While { test, body, orelse } => {
                self.expression(test);
                self.loop_body(body);
                self.statements(orelse);
                return;
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                is_async,
            } => {
                if *is_async {
                    self.require_async(stmt.span, "'async for' outside async function");
                }
                self.expression(target);
                self.expression(iter);
                self.loop_body(body);
                self.statements(orelse);
                return;
            }
            StmtKind::With { is_async: true, .. } => {
                self.require_async(stmt.span, "'async with' outside async function");
            }
            StmtKind::FunctionDef(def) => {
                def.decorators.iter().for_each(|d| self.expression(d));
                for param in def.params.iter() {
                    param.annotation.iter().for_each(|e| self.expression(e));
                    param.default.iter().for_each(|e| self.expression(e));
                }
                def.returns.iter().for_each(|r| self.expression(r));
                let scope = Scope::Function {
                    is_async: def.is_async,
                };
                let frame = self.inside(scope, |c| c.statements(&def.body));
                if def.is_async
                    && frame.has_yield
                    && let Some(span) = frame.returned
                {
                    self.error(span, "'return' with value in async generator");
                }
                return;
            }
            StmtKind::ClassDef(def) => {
                def.decorators.iter().for_each(|d| self.expression(d));
                def.base.iter().for_each(|b| self.expression(b));
                self.inside(Scope::Class, |c| c.statements(&def.body));
                return;
            }
            _ => {}
        }
        stmt.kind.for_each_child(&mut |child| match child {
            Node::Stmt(s) => self.statement(s),
            Node::Expr(e) => self.expression(e),
        });
    }

    fn class_member(&mut self, stmt: &'a Stmt) {
        let targets: &[Expr] = match &stmt.kind {
            StmtKind::Assign { targets, .. } => targets,
            StmtKind::AnnAssign { target, .. } => std::slice::from_ref(target),
            StmtKind::FunctionDef(def) if def.name == "__getattribute__" => {
                self.error(
                    stmt.span,
                    "'__getattribute__' is not supported in Tern; use '__getattr__'",
                );
                return;
            }
            _ => return,
        };
        if targets.iter().any(|t| t.as_name() == Some("__slots__")) {
            self.error(stmt.span, "'__slots__' is not supported in Tern");
        }
    }

    fn yields(&mut self, e: &Expr) {
        if let Some(kind) = self.comprehension {
            self.error(e.span, format!("'yield' inside {kind}"));
            return;
        }
        match self.frame.scope {
            Scope::Module | Scope::Class => self.error(e.span, "'yield' outside function"),
            Scope::Function { is_async: true } if matches!(e.kind, ExprKind::YieldFrom(_)) => {
                self.error(e.span, "'yield from' inside async function");
            }
            _ => self.frame.has_yield = true,
        }
    }

    fn comprehension(
        &mut self,
        kind: &'static str,
        elements: [Option<&'a Expr>; 2],
        generators: &'a [Comprehension],
        span: Span,
    ) {
        let is_generator = kind == "generator expression";
        let outer = self.comprehension;
        let outer_span = self.comprehension_span;
        if outer.is_none() {
            self.comprehension_span = span;
        }
        let variables = self.loop_variables.len();
        // The first iterable belongs to the enclosing scope.
        if let Some(first) = generators.first() {
            self.iterable_depth += 1;
            self.expression(&first.iter);
            self.iterable_depth -= 1;
        }
        for generator in generators {
            target_names(&generator.target, &mut self.loop_variables);
        }
        self.comprehension = Some(kind);
        self.generator_depth += u32::from(is_generator);
        for (i, generator) in generators.iter().enumerate() {
            if generator.is_async && self.generator_depth == 0 {
                self.require_async(
                    span,
                    "asynchronous comprehension outside of an asynchronous function",
                );
            }
            self.expression(&generator.target);
            if i > 0 {
                self.iterable_depth += 1;
                self.expression(&generator.iter);
                self.iterable_depth -= 1;
            }
            generator.ifs.iter().for_each(|e| self.expression(e));
        }
        for element in elements.into_iter().flatten() {
            self.expression(element);
        }
        self.generator_depth -= u32::from(is_generator);
        self.comprehension = outer;
        self.comprehension_span = outer_span;
        self.loop_variables.truncate(variables);
    }

    fn expression(&mut self, e: &'a Expr) {
        match &e.kind {
            ExprKind::Yield(_) | ExprKind::YieldFrom(_) => self.yields(e),
            ExprKind::Await(_) if self.generator_depth == 0 => match self.frame.scope {
                Scope::Function { is_async: true } => {}
                // An `await` makes a comprehension asynchronous, and CPython names that.
                _ if self.comprehension.is_some() => self.error(
                    self.comprehension_span,
                    "asynchronous comprehension outside of an asynchronous function",
                ),
                Scope::Function { .. } | Scope::Lambda => {
                    self.error(e.span, "'await' outside async function");
                }
                Scope::Module | Scope::Class => self.error(e.span, "'await' outside function"),
            },
            ExprKind::NamedExpr { target, .. } => {
                if self.iterable_depth > 0 {
                    self.error(
                        e.span,
                        "assignment expression cannot be used in a comprehension iterable expression",
                    );
                } else if self.comprehension.is_some() {
                    let name = target.as_name().unwrap_or_default();
                    if self.loop_variables.contains(&name) {
                        self.error(
                            e.span,
                            format!(
                                "assignment expression cannot rebind comprehension iteration variable '{name}'"
                            ),
                        );
                    } else if self.frame.scope == Scope::Class {
                        self.error(
                            e.span,
                            "assignment expression within a comprehension cannot be used in a class body",
                        );
                    }
                }
            }
            ExprKind::Call {
                func,
                args,
                keywords,
            } if func.as_name() == Some("super") && !(args.is_empty() && keywords.is_empty()) => {
                self.error(e.span, "super() with arguments is not supported in Tern");
            }
            ExprKind::Lambda { params, body } => {
                for param in params.iter() {
                    param.default.iter().for_each(|d| self.expression(d));
                }
                // The body is a scope of its own: the comprehensions around it do not own its names.
                let loop_variables = std::mem::take(&mut self.loop_variables);
                self.inside(Scope::Lambda, |c| c.expression(body));
                self.loop_variables = loop_variables;
                return;
            }
            ExprKind::ListComp {
                element,
                generators,
            } => {
                self.comprehension(
                    "list comprehension",
                    [Some(element), None],
                    generators,
                    e.span,
                );
                return;
            }
            ExprKind::SetComp {
                element,
                generators,
            } => {
                self.comprehension(
                    "set comprehension",
                    [Some(element), None],
                    generators,
                    e.span,
                );
                return;
            }
            ExprKind::GeneratorExp {
                element,
                generators,
            } => {
                self.comprehension(
                    "generator expression",
                    [Some(element), None],
                    generators,
                    e.span,
                );
                return;
            }
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => {
                self.comprehension(
                    "dict comprehension",
                    [Some(key), Some(value)],
                    generators,
                    e.span,
                );
                return;
            }
            _ => {}
        }
        e.kind.for_each_child(&mut |child| self.expression(child));
    }
}
