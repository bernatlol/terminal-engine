//! Basic checking of type annotations: a literal written where an annotation says another type.
//!
//! Only what is certain from the text is reported, so there are no false alarms at the price of
//! missing things: the value must be a literal (or a display, a comprehension, an f-string or a
//! `not`) and the annotation a built-in type that the file does not redefine. `None` is never
//! reported as a value, because `x: str = None` and `return None` are common in real scripts.

use std::collections::HashMap;

use tern_lang::{
    BinOp, Constant, Expr, ExprKind, FunctionDef, Keyword, Module, Node, Param, Stmt, StmtKind,
    UnaryOp,
};

use crate::analyze::Problem;

const MAX_PROBLEMS: usize = 50;

/// The type of a value that can be read from the text.
fn literal_type(e: &Expr) -> Option<&'static str> {
    Some(match &e.kind {
        ExprKind::Constant(Constant::Bool(_))
        | ExprKind::UnaryOp {
            op: UnaryOp::Not, ..
        } => "bool",
        ExprKind::Constant(Constant::Int(_)) => "int",
        ExprKind::Constant(Constant::Float(_)) => "float",
        ExprKind::Constant(Constant::Str(_)) | ExprKind::FString(_) => "str",
        ExprKind::UnaryOp {
            op: UnaryOp::Neg | UnaryOp::Pos,
            operand,
        } => match operand.kind {
            ExprKind::Constant(Constant::Int(_)) => "int",
            ExprKind::Constant(Constant::Float(_)) => "float",
            _ => return None,
        },
        ExprKind::List(_) | ExprKind::ListComp { .. } => "list",
        ExprKind::Dict(_) | ExprKind::DictComp { .. } => "dict",
        ExprKind::Set(_) | ExprKind::SetComp { .. } => "set",
        ExprKind::Tuple(_) => "tuple",
        _ => return None,
    })
}

/// Calls `f` with every name that assigning to `target` binds.
fn target_names<'a>(target: &'a Expr, f: &mut dyn FnMut(&'a str)) {
    match &target.kind {
        ExprKind::Name(name) => f(name),
        ExprKind::Tuple(items) | ExprKind::List(items) => {
            items.iter().for_each(|item| target_names(item, f));
        }
        ExprKind::Starred(inner) => target_names(inner, f),
        _ => {}
    }
}

/// Calls `f` with every name that this node itself binds, in any scope.
pub(crate) fn bound_names<'a>(node: Node<'a>, f: &mut dyn FnMut(&'a str)) {
    match node {
        Node::Stmt(stmt) => match &stmt.kind {
            StmtKind::Assign { targets, .. } | StmtKind::Delete(targets) => {
                targets.iter().for_each(|t| target_names(t, f));
            }
            StmtKind::AugAssign { target, .. }
            | StmtKind::AnnAssign { target, .. }
            | StmtKind::For { target, .. } => target_names(target, f),
            StmtKind::With { items, .. } => {
                for target in items.iter().filter_map(|i| i.target.as_ref()) {
                    target_names(target, f);
                }
            }
            StmtKind::Try { handlers, .. } => {
                handlers
                    .iter()
                    .filter_map(|h| h.name.as_deref())
                    .for_each(f);
            }
            StmtKind::Import(aliases) => {
                for alias in aliases {
                    let first = alias.name.split('.').next().unwrap_or_default();
                    f(alias.asname.as_deref().unwrap_or(first));
                }
            }
            StmtKind::ImportFrom { names, .. } => {
                for alias in names {
                    f(alias.asname.as_deref().unwrap_or(&alias.name));
                }
            }
            StmtKind::FunctionDef(def) => {
                f(&def.name);
                def.params.iter().for_each(|p| f(&p.name));
            }
            StmtKind::ClassDef(def) => f(&def.name),
            _ => {}
        },
        Node::Expr(e) => match &e.kind {
            ExprKind::NamedExpr { target, .. } => target_names(target, f),
            ExprKind::Lambda { params, .. } => params.iter().for_each(|p| f(&p.name)),
            ExprKind::ListComp { generators, .. }
            | ExprKind::SetComp { generators, .. }
            | ExprKind::DictComp { generators, .. }
            | ExprKind::GeneratorExp { generators, .. } => {
                generators.iter().for_each(|g| target_names(&g.target, f));
            }
            _ => {}
        },
    }
}

/// Calls `f` for a node and everything inside it.
pub(crate) fn walk<'a>(node: Node<'a>, f: &mut dyn FnMut(Node<'a>)) {
    f(node);
    match node {
        Node::Stmt(s) => s.kind.for_each_child(&mut |child| walk(child, f)),
        Node::Expr(e) => e
            .kind
            .for_each_child(&mut |child| walk(Node::Expr(child), f)),
    }
}

/// The `return` statements and whether there is a `yield`, without entering other functions.
fn exits<'a>(node: Node<'a>, returns: &mut Vec<&'a Expr>, yields: &mut bool) {
    match node {
        Node::Stmt(s) => match &s.kind {
            StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) => {}
            kind => {
                if let StmtKind::Return(Some(value)) = kind {
                    returns.push(value);
                }
                kind.for_each_child(&mut |child| exits(child, returns, yields));
            }
        },
        Node::Expr(e) => match &e.kind {
            ExprKind::Lambda { .. } => {}
            kind => {
                *yields |= matches!(kind, ExprKind::Yield(_) | ExprKind::YieldFrom(_));
                kind.for_each_child(&mut |child| exits(Node::Expr(child), returns, yields));
            }
        },
    }
}

struct Checker<'a> {
    source: &'a str,
    /// How many times each name is bound in the whole file.
    bindings: HashMap<&'a str, usize>,
    /// Module functions whose name always means them: undecorated and bound once in the file.
    functions: HashMap<&'a str, &'a FunctionDef>,
    problems: Vec<Problem>,
}

impl<'a> Checker<'a> {
    /// Whether the annotation accepts a value of the type, or `None` if it is not one that is
    /// understood.
    fn accepts(&self, annotation: &Expr, value: &str) -> Option<bool> {
        match &annotation.kind {
            ExprKind::Constant(Constant::None) => Some(false),
            ExprKind::Name(name) if !self.bindings.contains_key(name.as_str()) => {
                match name.as_str() {
                    // The numeric tower of Python's typing: `bool` is an `int`, `int` a `float`.
                    "int" => Some(matches!(value, "int" | "bool")),
                    "float" => Some(matches!(value, "float" | "int" | "bool")),
                    "object" => Some(true),
                    name @ ("str" | "bool" | "list" | "dict" | "set" | "tuple") => {
                        Some(value == name)
                    }
                    _ => None,
                }
            }
            // `list[int]`: only the container is checked.
            ExprKind::Subscript { value: base, .. } => match &base.kind {
                ExprKind::Name(name) if matches!(&**name, "list" | "dict" | "set" | "tuple") => {
                    self.accepts(base, value)
                }
                _ => None,
            },
            ExprKind::BinOp {
                left,
                op: BinOp::BitOr,
                right,
            } => {
                let left = self.accepts(left, value)?;
                let right = self.accepts(right, value)?;
                Some(left || right)
            }
            _ => None,
        }
    }

    fn expect(&mut self, annotation: &Expr, value: &Expr, message: impl Fn(&str, &str) -> String) {
        let Some(found) = literal_type(value) else {
            return;
        };
        if self.accepts(annotation, found) != Some(false) || self.problems.len() >= MAX_PROBLEMS {
            return;
        }
        let range = annotation.span.start as usize..annotation.span.end as usize;
        let written = self.source.get(range).unwrap_or("another type");
        self.problems.push(Problem {
            kind: "TypeError".into(),
            message: message(written, found),
            span: value.span,
            help: None,
        });
    }

    fn argument(&mut self, function: &str, param: Option<&Param>, value: &Expr) {
        let Some(param) = param else {
            return;
        };
        if let Some(annotation) = &param.annotation {
            let name = &param.name;
            self.expect(annotation, value, |want, got| {
                format!(
                    "parameter '{name}' of '{function}' is annotated as {want}, but the argument is {got}"
                )
            });
        }
    }

    fn call(&mut self, function: &str, args: &[Expr], keywords: &[Keyword]) {
        let Some(&def) = self.functions.get(function) else {
            return;
        };
        let params = &def.params;
        let mut positional = params.posonly.iter().chain(&params.args);
        for value in args {
            // After `*x` it is not known which parameter comes next.
            if matches!(value.kind, ExprKind::Starred(_)) {
                break;
            }
            let param = positional.next().or(params.vararg.as_deref());
            self.argument(function, param, value);
        }
        for keyword in keywords {
            let Some(name) = &keyword.name else {
                continue;
            };
            let param = params
                .args
                .iter()
                .chain(&params.kwonly)
                .find(|p| p.name == *name)
                .or(params.kwarg.as_deref());
            self.argument(function, param, &keyword.value);
        }
    }

    fn statement(&mut self, stmt: &'a Stmt) {
        match &stmt.kind {
            StmtKind::AnnAssign {
                target,
                annotation,
                value: Some(value),
                ..
            } => {
                let name = target.as_name().unwrap_or("the target");
                self.expect(annotation, value, |want, got| {
                    format!("'{name}' is annotated as {want}, but the value is {got}")
                });
            }
            StmtKind::FunctionDef(def) => {
                for param in def.params.iter() {
                    // The annotation of `*args` and `**kwargs` is about each item.
                    if let (Some(annotation), Some(default)) = (&param.annotation, &param.default) {
                        let name = &param.name;
                        self.expect(annotation, default, |want, got| {
                            format!(
                                "parameter '{name}' is annotated as {want}, but its default is {got}"
                            )
                        });
                    }
                }
                let Some(annotation) = &def.returns else {
                    return;
                };
                let (mut returns, mut yields) = (Vec::new(), false);
                for s in &def.body {
                    exits(Node::Stmt(s), &mut returns, &mut yields);
                }
                if yields {
                    return;
                }
                let name = &def.name;
                for value in returns {
                    self.expect(annotation, value, |want, got| {
                        format!("'{name}' is annotated to return {want}, but this returns {got}")
                    });
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn mismatched_types(module: &Module, source: &str) -> Vec<Problem> {
    let mut checker = Checker {
        source,
        bindings: HashMap::new(),
        functions: HashMap::new(),
        problems: Vec::new(),
    };
    for stmt in &module.body {
        walk(Node::Stmt(stmt), &mut |node| {
            bound_names(node, &mut |name| {
                *checker.bindings.entry(name).or_insert(0) += 1;
            });
        });
    }
    for stmt in &module.body {
        if let StmtKind::FunctionDef(def) = &stmt.kind
            && def.decorators.is_empty()
            && checker.bindings.get(def.name.as_str()) == Some(&1)
        {
            checker.functions.insert(&def.name, def);
        }
    }
    for stmt in &module.body {
        walk(Node::Stmt(stmt), &mut |node| match node {
            Node::Stmt(s) => checker.statement(s),
            Node::Expr(e) => {
                if let ExprKind::Call {
                    func,
                    args,
                    keywords,
                } = &e.kind
                    && let Some(name) = func.as_name()
                {
                    checker.call(name, args, keywords);
                }
            }
        });
    }
    checker.problems
}
