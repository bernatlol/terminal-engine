//! Names that are read but that nothing defines.
//!
//! The rules are Python's (local, enclosing functions, module, built-ins), without looking at the
//! order in which things run: a name bound anywhere in a reachable scope counts as defined, so
//! what is reported here fails whenever that line runs.

use std::collections::{HashMap, HashSet};

use tern_lang::{Comprehension, Expr, ExprKind, Module, Node, Params, Span, Stmt, StmtKind};

use crate::analyze::Problem;

const MAX_PROBLEMS: usize = 50;

/// The built-in functions, types and exceptions of `docs/LANGUAGE.md` §3, §6 and §7, and the names
/// every module has. `ascii`, `EOFError`, `MemoryError` and `GeneratorExit` are what the VM has besides.
pub(crate) const BUILTINS: &[&str] = &[
    "abs",
    "all",
    "any",
    "bin",
    "bool",
    "callable",
    "chr",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "hasattr",
    "hash",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "map",
    "max",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "zip",
    "property",
    "staticmethod",
    "classmethod",
    "NotImplemented",
    "BaseException",
    "Exception",
    "ArithmeticError",
    "ZeroDivisionError",
    "OverflowError",
    "LookupError",
    "IndexError",
    "KeyError",
    "ValueError",
    "TypeError",
    "NameError",
    "UnboundLocalError",
    "AttributeError",
    "ImportError",
    "ModuleNotFoundError",
    "RuntimeError",
    "RecursionError",
    "NotImplementedError",
    "StopIteration",
    "StopAsyncIteration",
    "GeneratorExit",
    "AssertionError",
    "OSError",
    "FileNotFoundError",
    "PermissionError",
    "KeyboardInterrupt",
    "SystemExit",
    "TimeoutError",
    "EOFError",
    "MemoryError",
    "SyntaxError",
    "IndentationError",
    "TabError",
    "FileExistsError",
    "IsADirectoryError",
    "NotADirectoryError",
    "ascii",
    "__name__",
    "__file__",
    "__doc__",
    "__package__",
];

#[derive(Clone, Copy, PartialEq)]
enum ScopeKind {
    Module,
    Class,
    Function,
    Comprehension,
}

struct Scope<'a> {
    kind: ScopeKind,
    parent: usize,
    bound: HashSet<&'a str>,
    global: HashSet<&'a str>,
    nonlocal: HashSet<&'a str>,
}

struct Use<'a> {
    scope: usize,
    name: &'a str,
    span: Span,
    /// The target of `+=` and the like: in a function it does not look outside.
    augmented: bool,
}

struct Walker<'a> {
    scopes: Vec<Scope<'a>>,
    uses: Vec<Use<'a>>,
    current: usize,
}

pub(crate) fn undefined_names(module: &Module) -> Vec<Problem> {
    let mut walker = Walker {
        scopes: Vec::new(),
        uses: Vec::new(),
        current: 0,
    };
    walker.open(ScopeKind::Module);
    walker.block(&module.body);
    walker.resolve()
}

impl<'a> Walker<'a> {
    fn open(&mut self, kind: ScopeKind) -> usize {
        let parent = std::mem::replace(&mut self.current, self.scopes.len());
        self.scopes.push(Scope {
            kind,
            parent,
            bound: HashSet::new(),
            global: HashSet::new(),
            nonlocal: HashSet::new(),
        });
        parent
    }

    fn bind_in(&mut self, scope: usize, name: &'a str) {
        let scope = if self.scopes[scope].global.contains(name) {
            0
        } else {
            scope
        };
        self.scopes[scope].bound.insert(name);
    }

    fn bind(&mut self, name: &'a str) {
        self.bind_in(self.current, name);
    }

    fn use_name(&mut self, name: &'a str, span: Span, augmented: bool) {
        self.uses.push(Use {
            scope: self.current,
            name,
            span,
            augmented,
        });
    }

    fn block(&mut self, body: &'a [Stmt]) {
        body.iter().for_each(|s| self.statement(s));
    }

    fn target(&mut self, e: &'a Expr) {
        match &e.kind {
            ExprKind::Name(name) => self.bind(name),
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                items.iter().for_each(|item| self.target(item));
            }
            ExprKind::Starred(inner) => self.target(inner),
            _ => self.expression(e),
        }
    }

    /// Decorators and defaults belong to the enclosing scope. Annotations are not evaluated.
    fn defaults(&mut self, params: &'a Params) {
        for param in params.iter() {
            if let Some(default) = &param.default {
                self.expression(default);
            }
        }
    }

    fn statement(&mut self, stmt: &'a Stmt) {
        match &stmt.kind {
            StmtKind::Assign { targets, value } => {
                self.expression(value);
                targets.iter().for_each(|t| self.target(t));
            }
            StmtKind::AugAssign { target, value, .. } => {
                self.expression(value);
                match &target.kind {
                    ExprKind::Name(name) => self.use_name(name, target.span, true),
                    _ => self.expression(target),
                }
            }
            StmtKind::AnnAssign { target, value, .. } => {
                if let Some(value) = value {
                    self.expression(value);
                }
                self.target(target);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                ..
            } => {
                self.expression(iter);
                self.target(target);
                self.block(body);
                self.block(orelse);
            }
            StmtKind::With { items, body, .. } => {
                for item in items {
                    self.expression(&item.context);
                    if let Some(target) = &item.target {
                        self.target(target);
                    }
                }
                self.block(body);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                self.block(body);
                for handler in handlers {
                    if let Some(typ) = &handler.typ {
                        self.expression(typ);
                    }
                    if let Some(name) = &handler.name {
                        self.bind(name);
                    }
                    self.block(&handler.body);
                }
                self.block(orelse);
                self.block(finalbody);
            }
            StmtKind::Import(aliases) => {
                for alias in aliases {
                    let first = alias.name.split('.').next().unwrap_or_default();
                    self.bind(alias.asname.as_deref().unwrap_or(first));
                }
            }
            StmtKind::ImportFrom { names, .. } => {
                for alias in names {
                    self.bind(alias.asname.as_deref().unwrap_or(&alias.name));
                }
            }
            StmtKind::Global(names) => {
                for name in names {
                    self.scopes[self.current].global.insert(name);
                }
            }
            StmtKind::Nonlocal(names) => {
                for name in names {
                    self.scopes[self.current].nonlocal.insert(name);
                }
            }
            StmtKind::FunctionDef(def) => {
                def.decorators.iter().for_each(|d| self.expression(d));
                self.defaults(&def.params);
                self.bind(&def.name);
                let method = self.scopes[self.current].kind == ScopeKind::Class;
                let parent = self.open(ScopeKind::Function);
                // The class of a method, which it and what it holds can read.
                if method {
                    self.bind("__class__");
                }
                for param in def.params.iter() {
                    self.bind(&param.name);
                }
                self.block(&def.body);
                self.current = parent;
            }
            StmtKind::ClassDef(def) => {
                def.decorators.iter().for_each(|d| self.expression(d));
                if let Some(base) = &def.base {
                    self.expression(base);
                }
                self.bind(&def.name);
                let parent = self.open(ScopeKind::Class);
                for name in ["__module__", "__qualname__"] {
                    self.bind(name);
                }
                self.block(&def.body);
                self.current = parent;
            }
            kind => kind.for_each_child(&mut |child| match child {
                Node::Stmt(s) => self.statement(s),
                Node::Expr(e) => self.expression(e),
            }),
        }
    }

    fn comprehension(&mut self, elements: &[&'a Expr], generators: &'a [Comprehension]) {
        if let Some(first) = generators.first() {
            self.expression(&first.iter);
        }
        let parent = self.open(ScopeKind::Comprehension);
        for (i, generator) in generators.iter().enumerate() {
            if i > 0 {
                self.expression(&generator.iter);
            }
            self.target(&generator.target);
            generator.ifs.iter().for_each(|e| self.expression(e));
        }
        elements.iter().for_each(|e| self.expression(e));
        self.current = parent;
    }

    fn expression(&mut self, e: &'a Expr) {
        match &e.kind {
            ExprKind::Name(name) => self.use_name(name, e.span, false),
            ExprKind::NamedExpr { target, value } => {
                self.expression(value);
                if let Some(name) = target.as_name() {
                    // It binds outside the comprehensions around it.
                    let mut scope = self.current;
                    while self.scopes[scope].kind == ScopeKind::Comprehension {
                        scope = self.scopes[scope].parent;
                    }
                    self.bind_in(scope, name);
                }
            }
            ExprKind::Lambda { params, body } => {
                self.defaults(params);
                let parent = self.open(ScopeKind::Function);
                for param in params.iter() {
                    self.bind(&param.name);
                }
                self.expression(body);
                self.current = parent;
            }
            ExprKind::ListComp {
                element,
                generators,
            }
            | ExprKind::SetComp {
                element,
                generators,
            }
            | ExprKind::GeneratorExp {
                element,
                generators,
            } => self.comprehension(&[element], generators),
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => self.comprehension(&[key, value], generators),
            kind => kind.for_each_child(&mut |child| self.expression(child)),
        }
    }

    fn visible(&self, from: usize, name: &str) -> bool {
        let mut at = from;
        if !self.scopes[from].global.contains(name) {
            while at != 0 {
                let scope = &self.scopes[at];
                // A class body is not visible from the functions inside it.
                if (at == from || scope.kind != ScopeKind::Class) && scope.bound.contains(name) {
                    return true;
                }
                at = scope.parent;
            }
        }
        self.scopes[0].bound.contains(name) || BUILTINS.contains(&name)
    }

    fn resolve(&self) -> Vec<Problem> {
        // Each scope and name is reported once, at its first use.
        let mut seen: HashMap<(usize, &str), ()> = HashMap::new();
        let mut problems = Vec::new();
        for used in &self.uses {
            let scope = &self.scopes[used.scope];
            let name = used.name;
            let local_only = used.augmented
                && scope.kind == ScopeKind::Function
                && !scope.global.contains(name)
                && !scope.nonlocal.contains(name);
            let found = if local_only {
                scope.bound.contains(name)
            } else if used.augmented && used.scope == 0 {
                self.scopes[0].bound.contains(name)
            } else {
                self.visible(used.scope, name)
            };
            if found || seen.insert((used.scope, name), ()).is_some() {
                continue;
            }
            let problem = if local_only && self.visible(used.scope, name) {
                Problem {
                    kind: "UnboundLocalError".into(),
                    message: format!(
                        "cannot access local variable '{name}' where it is not associated with a value"
                    ),
                    span: used.span,
                    help: Some(format!(
                        "add 'global {name}' or 'nonlocal {name}' to the function"
                    )),
                }
            } else {
                Problem {
                    kind: "NameError".into(),
                    message: format!("name '{name}' is not defined"),
                    span: used.span,
                    help: self
                        .similar(used.scope, name)
                        .map(|other| format!("did you mean '{other}'?")),
                }
            };
            problems.push(problem);
            if problems.len() >= MAX_PROBLEMS {
                break;
            }
        }
        problems
    }

    /// A visible name one typing mistake away.
    fn similar(&self, from: usize, name: &str) -> Option<&str> {
        if name.chars().count() < 3 {
            return None;
        }
        let mut at = from;
        let mut candidates: Vec<&str> = BUILTINS.to_vec();
        loop {
            candidates.extend(self.scopes[at].bound.iter().copied());
            if at == 0 {
                break;
            }
            at = self.scopes[at].parent;
        }
        candidates.retain(|c| one_edit(c, name));
        candidates.into_iter().min()
    }
}

/// Whether one insertion, removal, replacement or swap of neighbours turns `a` into `b`.
fn one_edit(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    let end = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[..a.len() - end], &b[..b.len() - end]);
    match (a.len(), b.len()) {
        (0, 1) | (1, 0) | (1, 1) => true,
        (2, 2) => a[0] == b[1] && a[1] == b[0],
        _ => false,
    }
}
