//! Scope resolution, following CPython's `symtable`: decides for every name of every scope whether it is
//! a local, a cell (a local that an inner function uses), a free variable (a cell of an enclosing
//! function) or a global, and reports the `global` and `nonlocal` errors.
//!
//! Scopes are found again by the address of their AST node, so the code generator may visit the tree
//! in any order, or twice.

use std::collections::{HashMap, HashSet};

use super::mangle;
use crate::ast::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScopeKind {
    Module,
    Function,
    Lambda,
    Comprehension,
    Class,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Binding {
    Local,
    /// A local that inner scopes use: it lives in a cell.
    Cell,
    /// A cell that belongs to an enclosing function.
    Free,
    Global,
    /// A name of a class body: it lives in the namespace of the class.
    Name,
    /// A name that a class body only reads and an enclosing function has: the namespace of the
    /// class first, then the cell of that function.
    ClassFree,
}

const GLOBAL: u8 = 1;
const NONLOCAL: u8 = 2;
const PARAM: u8 = 4;
const ASSIGNED: u8 = 8;
const USED: u8 = 16;
const ANNOTATED: u8 = 32;

pub(super) struct Scope {
    pub kind: ScopeKind,
    /// Every name of the scope, in order of first appearance.
    pub names: Vec<String>,
    flags: HashMap<String, u8>,
    pub bindings: HashMap<String, Binding>,
    /// Free variables of this scope, including those it only passes to inner scopes.
    pub frees: Vec<String>,
    children: Vec<usize>,
    /// Where a `nonlocal` of each name was written, for the error message.
    nonlocal_spans: HashMap<String, Span>,
    /// The first parameter of the function, which `super()` needs. A comprehension has that of the
    /// function around it, since CPython compiles it as part of that function.
    pub first_param: Option<String>,
    /// It has a `yield`, or is a generator expression.
    pub is_generator: bool,
    /// It is an `async def`, or a comprehension that awaits.
    pub is_async: bool,
}

impl Scope {
    fn new(kind: ScopeKind) -> Scope {
        Scope {
            kind,
            names: Vec::new(),
            flags: HashMap::new(),
            bindings: HashMap::new(),
            frees: Vec::new(),
            children: Vec::new(),
            nonlocal_spans: HashMap::new(),
            first_param: None,
            is_generator: false,
            is_async: false,
        }
    }

    fn flag(&self, name: &str) -> u8 {
        self.flags.get(name).copied().unwrap_or(0)
    }

    fn add(&mut self, name: &str, flag: u8) {
        match self.flags.get_mut(name) {
            Some(flags) => *flags |= flag,
            None => {
                self.names.push(name.to_string());
                self.flags.insert(name.to_string(), flag);
            }
        }
    }
}

pub(super) struct ScopeError {
    pub message: String,
    pub span: Span,
}

pub(super) struct SymbolTable {
    scopes: Vec<Scope>,
    by_node: HashMap<usize, usize>,
}

/// The key under which the scope of a `def`, `lambda` or comprehension is stored.
pub(super) fn node_key<T>(node: &T) -> usize {
    std::ptr::from_ref(node) as usize
}

impl SymbolTable {
    pub fn module(&self) -> &Scope {
        &self.scopes[0]
    }

    pub fn scope(&self, key: usize) -> &Scope {
        &self.scopes[self.by_node[&key]]
    }

    pub fn build(module: &Module) -> Result<SymbolTable, ScopeError> {
        let mut builder = Builder {
            table: SymbolTable {
                scopes: vec![Scope::new(ScopeKind::Module)],
                by_node: HashMap::new(),
            },
            stack: vec![0],
            private: None,
        };
        builder.statements(&module.body)?;
        let mut table = builder.table;
        analyze(&mut table.scopes, 0, &HashSet::new())?;
        Ok(table)
    }
}

/// Resolves the names of a scope and of its children. `bound` holds the variables of the enclosing
/// functions. Returns the names this scope needs from them.
fn analyze(
    scopes: &mut Vec<Scope>,
    index: usize,
    bound: &HashSet<String>,
) -> Result<Vec<String>, ScopeError> {
    let kind = scopes[index].kind;
    let mut bindings = HashMap::new();
    let mut frees = Vec::new();
    for name in &scopes[index].names {
        let flags = scopes[index].flag(name);
        let binding = if kind == ScopeKind::Module || flags & GLOBAL != 0 {
            Binding::Global
        } else if flags & NONLOCAL != 0 {
            if !bound.contains(name) {
                return Err(ScopeError {
                    message: format!("no binding for nonlocal '{name}' found"),
                    span: scopes[index]
                        .nonlocal_spans
                        .get(name)
                        .copied()
                        .unwrap_or_default(),
                });
            }
            frees.push(name.clone());
            Binding::Free
        } else if flags & (PARAM | ASSIGNED | ANNOTATED) != 0 {
            if kind == ScopeKind::Class {
                Binding::Name
            } else {
                Binding::Local
            }
        } else if bound.contains(name) {
            frees.push(name.clone());
            if kind == ScopeKind::Class {
                Binding::ClassFree
            } else {
                Binding::Free
            }
        } else if kind == ScopeKind::Class {
            Binding::Name
        } else {
            Binding::Global
        };
        bindings.insert(name.clone(), binding);
    }

    let mut inner = bound.clone();
    if kind == ScopeKind::Class {
        // The names of a class body are not visible to the functions inside it; the class itself
        // is, as `__class__`.
        inner.insert("__class__".to_string());
    } else if kind != ScopeKind::Module {
        for (name, binding) in &bindings {
            match binding {
                Binding::Local => {
                    inner.insert(name.clone());
                }
                Binding::Global => {
                    // A `global` statement also hides the enclosing variables from inner scopes.
                    if scopes[index].flag(name) & GLOBAL != 0 {
                        inner.remove(name);
                    }
                }
                Binding::Free | Binding::Cell | Binding::Name | Binding::ClassFree => {}
            }
        }
    }

    let mut class_cell = false;
    for child in scopes[index].children.clone() {
        for name in analyze(scopes, child, &inner)? {
            if kind == ScopeKind::Class {
                // What a method needs from further out passes through the class body, whatever
                // the body itself does with the name.
                if name == "__class__" {
                    class_cell = true;
                } else {
                    if !frees.contains(&name) {
                        frees.push(name.clone());
                    }
                    bindings.entry(name).or_insert(Binding::Free);
                }
                continue;
            }
            match bindings.get(&name) {
                Some(Binding::Local) => {
                    bindings.insert(name, Binding::Cell);
                }
                Some(Binding::Cell | Binding::Free | Binding::Name | Binding::ClassFree) => {}
                // A global here does not stop an inner scope from using an outer variable only when
                // the name is not declared global; `inner` already took care of that case.
                Some(Binding::Global) | None => {
                    if !frees.contains(&name) {
                        frees.push(name.clone());
                    }
                    bindings.entry(name).or_insert(Binding::Free);
                }
            }
        }
    }

    let scope = &mut scopes[index];
    if class_cell {
        scope.add("__class__", ASSIGNED);
        bindings.insert("__class__".to_string(), Binding::Cell);
    }
    scope.bindings = bindings;
    scope.frees = frees.clone();
    Ok(frees)
}

struct Builder {
    table: SymbolTable,
    /// Indexes of the scopes being walked, the module first.
    stack: Vec<usize>,
    /// The innermost class being walked, for its private names.
    private: Option<String>,
}

impl Builder {
    fn scope(&mut self) -> &mut Scope {
        let index = *self.stack.last().expect("the module scope");
        &mut self.table.scopes[index]
    }

    fn add(&mut self, name: &str, flag: u8) {
        let name = mangle(name, self.private.as_deref());
        let index = *self.stack.last().expect("the module scope");
        self.table.scopes[index].add(&name, flag);
    }

    fn open(&mut self, kind: ScopeKind, key: usize) {
        let index = self.table.scopes.len();
        let mut scope = Scope::new(kind);
        if kind == ScopeKind::Comprehension {
            scope.first_param = self.scope().first_param.clone();
        }
        self.table.scopes.push(scope);
        self.table.by_node.insert(key, index);
        self.scope().children.push(index);
        self.stack.push(index);
    }

    fn close(&mut self) {
        self.stack.pop();
    }

    fn statements(&mut self, body: &[Stmt]) -> Result<(), ScopeError> {
        body.iter().try_for_each(|stmt| self.statement(stmt))
    }

    fn statement(&mut self, stmt: &Stmt) -> Result<(), ScopeError> {
        match &stmt.kind {
            StmtKind::Import(names) => {
                for alias in names {
                    let bound = match &alias.asname {
                        Some(asname) => asname,
                        None => alias.name.split('.').next().unwrap_or(&alias.name),
                    };
                    self.add(bound, ASSIGNED);
                }
            }
            StmtKind::ImportFrom { names, .. } => {
                for alias in names {
                    self.add(alias.asname.as_ref().unwrap_or(&alias.name), ASSIGNED);
                }
            }
            StmtKind::Global(names) => {
                for name in names {
                    self.declare(name, GLOBAL, stmt.span)?;
                }
            }
            StmtKind::Nonlocal(names) => {
                for name in names {
                    self.declare(name, NONLOCAL, stmt.span)?;
                    let name = mangle(name, self.private.as_deref()).into_owned();
                    self.scope().nonlocal_spans.insert(name, stmt.span);
                }
            }
            StmtKind::FunctionDef(def) => {
                for decorator in &def.decorators {
                    self.expression(decorator)?;
                }
                // Annotations are not evaluated, as in CPython 3.14.
                for param in def.params.iter() {
                    if let Some(default) = &param.default {
                        self.expression(default)?;
                    }
                }
                self.add(&def.name, ASSIGNED);
                self.open(ScopeKind::Function, node_key(stmt));
                self.scope().is_async = def.is_async;
                self.parameters(&def.params);
                self.statements(&def.body)?;
                self.close();
            }
            StmtKind::ClassDef(def) => {
                for decorator in &def.decorators {
                    self.expression(decorator)?;
                }
                if let Some(base) = &def.base {
                    self.expression(base)?;
                }
                self.add(&def.name, ASSIGNED);
                let outer = self.private.replace(def.name.clone());
                self.open(ScopeKind::Class, node_key(stmt));
                self.add(".namespace", PARAM);
                self.statements(&def.body)?;
                self.close();
                self.private = outer;
            }
            StmtKind::AnnAssign {
                target,
                value,
                simple,
                ..
            } => {
                if let Some(value) = value {
                    self.expression(value)?;
                }
                match &target.kind {
                    ExprKind::Name(name) => {
                        let flags = self.flag(name);
                        if *simple && flags & (GLOBAL | NONLOCAL) != 0 && self.stack.len() > 1 {
                            let what = if flags & GLOBAL != 0 {
                                "global"
                            } else {
                                "nonlocal"
                            };
                            return Err(ScopeError {
                                message: format!("annotated name '{name}' can't be {what}"),
                                span: stmt.span,
                            });
                        }
                        if *simple {
                            self.add(name, ANNOTATED);
                        } else if value.is_some() {
                            self.add(name, ASSIGNED);
                        }
                    }
                    _ => self.expression(target)?,
                }
            }
            StmtKind::Assign { targets, value } => {
                self.expression(value)?;
                for target in targets {
                    self.target(target)?;
                }
            }
            StmtKind::AugAssign { target, value, .. } => {
                self.target(target)?;
                self.expression(value)?;
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                ..
            } => {
                self.expression(iter)?;
                self.target(target)?;
                self.statements(body)?;
                self.statements(orelse)?;
            }
            StmtKind::Delete(targets) => {
                for target in targets {
                    self.target(target)?;
                }
            }
            StmtKind::With { items, body, .. } => {
                for item in items {
                    self.expression(&item.context)?;
                    if let Some(target) = &item.target {
                        self.target(target)?;
                    }
                }
                self.statements(body)?;
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                self.statements(body)?;
                for handler in handlers {
                    if let Some(typ) = &handler.typ {
                        self.expression(typ)?;
                    }
                    if let Some(name) = &handler.name {
                        self.add(name, ASSIGNED);
                    }
                    self.statements(&handler.body)?;
                }
                self.statements(orelse)?;
                self.statements(finalbody)?;
            }
            _ => {
                // The remaining statements either bind nothing or are rejected by the code generator.
                let mut result = Ok(());
                stmt.kind.for_each_child(&mut |child| {
                    if result.is_ok() {
                        result = match child {
                            Node::Stmt(s) => self.statement(s),
                            Node::Expr(e) => self.expression(e),
                        };
                    }
                });
                result?;
            }
        }
        Ok(())
    }

    fn flag(&mut self, name: &str) -> u8 {
        let name = mangle(name, self.private.as_deref());
        self.scope().flag(&name)
    }

    fn parameters(&mut self, params: &Params) {
        for param in params.iter() {
            self.add(&param.name, PARAM);
        }
        let first = params.posonly.first().or_else(|| params.args.first());
        let first = first.map(|p| mangle(&p.name, self.private.as_deref()).into_owned());
        self.scope().first_param = first;
    }

    fn declare(&mut self, name: &str, flag: u8, span: Span) -> Result<(), ScopeError> {
        let flags = self.flag(name);
        let what = if flag == GLOBAL { "global" } else { "nonlocal" };
        let message = if flags & PARAM != 0 {
            Some(format!("name '{name}' is parameter and {what}"))
        } else if flags & (GLOBAL | NONLOCAL) & !flag != 0 {
            Some(format!("name '{name}' is nonlocal and global"))
        } else if flags & USED != 0 {
            Some(format!("name '{name}' is used prior to {what} declaration"))
        } else if flags & ANNOTATED != 0 {
            Some(format!("annotated name '{name}' can't be {what}"))
        } else if flags & ASSIGNED != 0 {
            Some(format!(
                "name '{name}' is assigned to before {what} declaration"
            ))
        } else {
            None
        };
        if let Some(message) = message {
            return Err(ScopeError { message, span });
        }
        self.add(name, flag);
        Ok(())
    }

    /// The target of an assignment, a `for` or a `del`.
    fn target(&mut self, target: &Expr) -> Result<(), ScopeError> {
        match &target.kind {
            ExprKind::Name(name) => self.add(name, ASSIGNED),
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                for item in items {
                    self.target(item)?;
                }
            }
            ExprKind::Starred(inner) => self.target(inner)?,
            _ => self.expression(target)?,
        }
        Ok(())
    }

    fn expression(&mut self, e: &Expr) -> Result<(), ScopeError> {
        match &e.kind {
            ExprKind::Name(name) => {
                self.add(name, USED);
                if name == "super" {
                    self.uses_super();
                }
            }
            ExprKind::Lambda { params, body } => {
                for param in params.iter() {
                    if let Some(default) = &param.default {
                        self.expression(default)?;
                    }
                }
                self.open(ScopeKind::Lambda, node_key(e));
                self.parameters(params);
                self.expression(body)?;
                self.close();
            }
            ExprKind::ListComp {
                element,
                generators,
            }
            | ExprKind::SetComp {
                element,
                generators,
            } => self.comprehension(e, &[element], generators)?,
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => self.comprehension(e, &[key, value], generators)?,
            ExprKind::Yield(value) => {
                self.scope().is_generator = true;
                if let Some(value) = value {
                    self.expression(value)?;
                }
            }
            ExprKind::Await(value) => {
                self.scope().is_async = true;
                self.expression(value)?;
            }
            ExprKind::YieldFrom(value) => {
                self.scope().is_generator = true;
                self.expression(value)?;
            }
            ExprKind::GeneratorExp {
                element,
                generators,
            } => {
                self.comprehension(e, &[element], generators)?;
                // It is a function of its own, not part of the one around it.
                let scope = self.table.by_node[&node_key(e)];
                self.table.scopes[scope].is_generator = true;
                self.table.scopes[scope].first_param = None;
            }
            ExprKind::NamedExpr { target, value } => {
                self.expression(value)?;
                let name = target.as_name().expect("the parser only allows a name");
                self.named_target(name);
            }
            _ => {
                let mut result = Ok(());
                e.kind.for_each_child(&mut |child| {
                    if result.is_ok() {
                        result = self.expression(child);
                    }
                });
                result?;
            }
        }
        Ok(())
    }

    /// `super()` needs the class of the method and the object it was called with, though neither
    /// is named.
    fn uses_super(&mut self) {
        let scope = self.scope();
        if !matches!(
            scope.kind,
            ScopeKind::Function | ScopeKind::Lambda | ScopeKind::Comprehension
        ) {
            return;
        }
        let first = match scope.kind {
            ScopeKind::Comprehension => scope.first_param.clone(),
            _ => None,
        };
        scope.add("__class__", USED);
        if let Some(first) = first {
            scope.add(&first, USED);
        }
    }

    /// `name := value`. Inside a comprehension the name belongs to the enclosing function or module.
    fn named_target(&mut self, name: &str) {
        let name = &*mangle(name, self.private.as_deref());
        let mut level = self.stack.len() - 1;
        if self.table.scopes[self.stack[level]].kind != ScopeKind::Comprehension {
            self.add(name, ASSIGNED);
            return;
        }
        while self.table.scopes[self.stack[level]].kind == ScopeKind::Comprehension {
            level -= 1;
        }
        let owner = self.stack[level];
        let global = self.table.scopes[owner].kind == ScopeKind::Module
            || self.table.scopes[owner].flag(name) & GLOBAL != 0;
        if !global {
            self.table.scopes[owner].add(name, ASSIGNED);
        }
        for inner in level + 1..self.stack.len() {
            let index = self.stack[inner];
            self.table.scopes[index].add(name, if global { GLOBAL } else { NONLOCAL });
        }
    }

    fn comprehension(
        &mut self,
        node: &Expr,
        elements: &[&Expr],
        generators: &[Comprehension],
    ) -> Result<(), ScopeError> {
        // The first iterable belongs to the enclosing scope.
        if let Some(first) = generators.first() {
            self.expression(&first.iter)?;
        }
        self.open(ScopeKind::Comprehension, node_key(node));
        self.add(".0", PARAM);
        for (i, generator) in generators.iter().enumerate() {
            if i > 0 {
                self.expression(&generator.iter)?;
            }
            self.target(&generator.target)?;
            for condition in &generator.ifs {
                self.expression(condition)?;
            }
        }
        for element in elements {
            self.expression(element)?;
        }
        if generators.iter().any(|g| g.is_async) {
            self.scope().is_async = true;
        }
        let asynchronous = self.scope().is_async;
        self.close();
        // A comprehension that awaits is awaited by the one around it, which then does too. A
        // generator expression only makes an object.
        let generator = matches!(node.kind, ExprKind::GeneratorExp { .. });
        if asynchronous && !generator && self.scope().kind == ScopeKind::Comprehension {
            self.scope().is_async = true;
        }
        Ok(())
    }
}
