//! AST to bytecode.

use std::borrow::Cow;
use std::collections::HashMap;

use super::mangle;
use super::symbols::{Binding, ScopeKind, SymbolTable, node_key};
use crate::ast::*;
use crate::bytecode::{
    Awaited, CodeKind, CodeObject, Const, Handler, Instr, NO_SLOT, Signature, Suspends,
};
use crate::diagnostic::DiagnosticKind;

pub(super) struct CompileError {
    pub kind: DiagnosticKind,
    pub message: String,
    pub span: Span,
}

type CResult<T = ()> = Result<T, CompileError>;

#[derive(Default)]
pub(super) struct Globals {
    pub names: Vec<String>,
    index: HashMap<String, u32>,
}

impl Globals {
    pub fn new(names: Vec<String>) -> Globals {
        let index = names
            .iter()
            .enumerate()
            .map(|(i, name)| (name.clone(), i as u32))
            .collect();
        Globals { names, index }
    }

    fn slot(&mut self, name: &str) -> u32 {
        if let Some(&slot) = self.index.get(name) {
            return slot;
        }
        let slot = self.names.len() as u32;
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), slot);
        slot
    }
}

#[derive(PartialEq, Eq, Hash)]
enum ConstKey {
    Int(i64),
    Float(u64),
    Str(String),
}

/// A stretch of code that a handler covers. It has holes where the code that leaves it was inlined:
/// that code is covered by the handlers further out only.
#[derive(Default)]
struct Region {
    /// Where the stretch that is open now began.
    start: u32,
    closed: Vec<(u32, u32)>,
}

impl Region {
    fn close(&mut self, at: u32) {
        if self.start < at {
            self.closed.push((self.start, at));
        }
        self.start = at;
    }
}

enum BlockKind<'a> {
    While {
        /// Where `continue` goes.
        start: u32,
        /// Jumps of the `break` statements, to patch.
        breaks: Vec<usize>,
    },
    /// A `for` loop keeps its iterator on the stack.
    For { start: u32, breaks: Vec<usize> },
    /// The body of a `try` that has `except` clauses.
    TryBody,
    /// The `except` clauses: the previous current exception is on the stack.
    Except,
    /// The body of `except ... as name`, which unbinds the name when it is left.
    ExceptName(&'a str),
    /// What a `try` with `finally` protects. Leaving it runs that clause.
    Protected(&'a [Stmt]),
    /// A `finally` clause run because of an exception, which is on the stack above the previous
    /// current one.
    Unwinding,
    /// A value being returned, held on the stack while a `finally` clause runs.
    Value,
    /// The body of a `with`, whose `__exit__` is on the stack. Leaving it calls that; the span is
    /// that of the context manager.
    With { is_async: bool, at: Span },
}

/// A statement that encloses the code being compiled.
struct Block<'a> {
    kind: BlockKind<'a>,
    /// The code of the block that a handler may cover.
    region: Region,
}

impl Block<'_> {
    /// How many values it keeps on the stack.
    fn items(&self) -> u32 {
        match self.kind {
            BlockKind::For { .. }
            | BlockKind::Except
            | BlockKind::Value
            | BlockKind::With { .. } => 1,
            BlockKind::Unwinding => 2,
            BlockKind::While { .. }
            | BlockKind::TryBody
            | BlockKind::ExceptName(_)
            | BlockKind::Protected(_) => 0,
        }
    }
}

/// The function (or module) being compiled.
struct Unit<'a> {
    /// `None` for the module.
    scope: Option<usize>,
    code: CodeObject,
    consts: HashMap<ConstKey, u32>,
    names: HashMap<String, u32>,
    slots: HashMap<String, u32>,
    /// The statements around the code being compiled, the innermost last.
    blocks: Vec<Block<'a>>,
    /// The innermost class around the code, for its private names.
    private: Option<String>,
}

impl<'a> Unit<'a> {
    fn new(scope: Option<usize>, name: &str, qualname: String, kind: CodeKind) -> Unit<'a> {
        Unit {
            scope,
            code: CodeObject {
                name: name.to_string(),
                qualname,
                doc: None,
                kind,
                suspends: Suspends::Never,
                instrs: Vec::new(),
                spans: Vec::new(),
                consts: Vec::new(),
                names: Vec::new(),
                kwnames: Vec::new(),
                children: Vec::new(),
                signature: Signature::default(),
                slot_names: Vec::new(),
                free: 0,
                outer_locals: Vec::new(),
                cells: Vec::new(),
                handlers: Vec::new(),
            },
            consts: HashMap::new(),
            names: HashMap::new(),
            slots: HashMap::new(),
            blocks: Vec::new(),
            private: None,
        }
    }
}

/// The docstring of a body: a plain string as its first statement. CPython removes the indentation
/// that the lines after the first have in common, and that of the first line.
fn docstring(body: &[Stmt]) -> Option<String> {
    let StmtKind::Expr(first) = &body.first()?.kind else {
        return None;
    };
    let ExprKind::Constant(Constant::Str(text)) = &first.kind else {
        return None;
    };
    // Tabs count as spaces up to the next multiple of 8, as `str.expandtabs` does.
    let mut expanded = String::with_capacity(text.len());
    let mut column = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let fill = 8 - column % 8;
                expanded.extend(std::iter::repeat_n(' ', fill));
                column += fill;
            }
            '\n' | '\r' => {
                expanded.push(c);
                column = 0;
            }
            c => {
                expanded.push(c);
                column += 1;
            }
        }
    }
    let indentation = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let margin = expanded
        .split('\n')
        .skip(1)
        .filter(|line| indentation(line) < line.len())
        .map(indentation)
        .min()
        .unwrap_or(0);
    let mut lines = expanded.split('\n');
    let mut clean = lines
        .next()
        .unwrap_or_default()
        .trim_start_matches(' ')
        .to_string();
    for line in lines {
        clean.push('\n');
        clean.push_str(&line[indentation(line).min(margin)..]);
    }
    Some(clean)
}

/// What a new function is made of.
struct Function<'a> {
    key: usize,
    name: &'a str,
    kind: CodeKind,
    params: &'a Params,
    span: Span,
}

pub(super) struct Compiler<'a> {
    table: &'a SymbolTable,
    pub globals: Globals,
    unit: Unit<'a>,
    /// The enclosing units of `unit`.
    outer: Vec<Unit<'a>>,
    /// Byte offsets of the newlines of the source, to find the line of a position.
    newlines: Vec<u32>,
    /// Instructions emitted so far, in all the units.
    emitted: usize,
    /// `finally` clauses being copied for a `return`, `break` or `continue`, one inside another.
    inlined: usize,
    /// The expression statements of the module show their value.
    pub interactive: bool,
    source: String,
}

fn error<T>(span: Span, message: impl Into<String>) -> CResult<T> {
    Err(CompileError {
        kind: DiagnosticKind::SyntaxError,
        message: message.into(),
        span,
    })
}

fn not_yet<T>(span: Span, what: &str) -> CResult<T> {
    Err(CompileError {
        kind: DiagnosticKind::NotImplementedError,
        message: format!("{what} not supported by this version of Tern yet"),
        span,
    })
}

/// Loops and `try` statements that may be nested, as in CPython.
const MAX_BLOCKS: usize = 21;
/// Instructions that a module may compile to. A `finally` clause is compiled once for each way out
/// of its `try`, so clauses nested in clauses double the code at every level.
const MAX_INSTRUCTIONS: usize = 1 << 22;
/// `finally` clauses that may be copied inside one another. A `return` in a clause copies the
/// clauses around it, which may hold more of them, and the compiler recurses once for each copy.
const MAX_INLINED_FINALLY: usize = 500;

/// CPython's `STACK_USE_GUIDELINE`: longer displays add their members one by one.
const STACK_GUIDELINE: usize = 30;

/// Whether CPython's compiler folds the expression into a constant.
fn is_constant(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Constant(_) => true,
        ExprKind::UnaryOp { operand, .. } => is_constant(operand),
        ExprKind::BinOp { left, right, .. } => is_constant(left) && is_constant(right),
        ExprKind::Tuple(items) => items.iter().all(is_constant),
        _ => false,
    }
}

fn has_starred(items: &[Expr]) -> bool {
    items.iter().any(|e| matches!(e.kind, ExprKind::Starred(_)))
}

fn count(n: usize, span: Span) -> CResult<u16> {
    match u16::try_from(n) {
        Ok(n) => Ok(n),
        Err(_) => error(span, "too many items"),
    }
}

impl<'a> Compiler<'a> {
    pub fn new(table: &'a SymbolTable, globals: Globals, source: &str) -> Compiler<'a> {
        let newlines = source
            .bytes()
            .enumerate()
            .filter_map(|(at, byte)| (byte == b'\n').then_some(at as u32))
            .collect();
        Compiler {
            newlines,
            emitted: 0,
            inlined: 0,
            interactive: false,
            source: source.to_string(),
            table,
            globals,
            unit: Unit::new(None, "<module>", "<module>".into(), CodeKind::Module),
            outer: Vec::new(),
        }
    }

    pub fn module(&mut self, module: &'a Module) -> CResult<CodeObject> {
        self.unit.code.doc = docstring(&module.body);
        self.statements(&module.body)?;
        let span = module.body.last().map(|s| s.span).unwrap_or_default();
        self.emit(Instr::LoadNone, span);
        self.emit(Instr::Return, span);
        Ok(std::mem::replace(
            &mut self.unit,
            Unit::new(None, "", String::new(), CodeKind::Module),
        )
        .code)
    }

    // ----- Emitting -----

    /// The position of an access to `value.name`, whose span is `span`: CPython reports the line
    /// of the name, which may not be the one where the expression starts.
    fn attribute_span(&self, span: Span) -> Span {
        let line = self.newlines.partition_point(|&at| at < span.end) + 1;
        Span {
            line: line as u32,
            ..span
        }
    }

    fn emit(&mut self, instr: Instr, span: Span) -> usize {
        self.emitted += 1;
        self.unit.code.instrs.push(instr);
        self.unit.code.spans.push(span);
        self.unit.code.instrs.len() - 1
    }

    fn here(&self) -> u32 {
        self.unit.code.instrs.len() as u32
    }

    /// Makes the jump at `at` go to `target`.
    fn patch_to(&mut self, at: usize, target: u32) {
        match &mut self.unit.code.instrs[at] {
            Instr::Jump(t)
            | Instr::PopJumpIfFalse(t)
            | Instr::PopJumpIfTrue(t)
            | Instr::JumpIfFalseOrPop(t)
            | Instr::JumpIfTrueOrPop(t)
            | Instr::ForIter(t)
            | Instr::Send(t)
            | Instr::YieldDelegate(t) => *t = target,
            other => unreachable!("not a jump: {other:?}"),
        }
    }

    fn patch(&mut self, at: usize) {
        let target = self.here();
        self.patch_to(at, target);
    }

    fn constant(&mut self, value: Const, span: Span) {
        let key = match &value {
            Const::Int(i) => ConstKey::Int(*i),
            Const::Float(f) => ConstKey::Float(f.to_bits()),
            Const::Str(s) => ConstKey::Str(s.clone()),
        };
        let index = match self.unit.consts.get(&key) {
            Some(&index) => index,
            None => {
                let index = self.unit.code.consts.len() as u32;
                self.unit.code.consts.push(value);
                self.unit.consts.insert(key, index);
                index
            }
        };
        self.emit(Instr::LoadConst(index), span);
    }

    fn string(&mut self, text: &str, span: Span) {
        self.constant(Const::Str(text.to_string()), span);
    }

    fn name_index(&mut self, name: &str) -> u32 {
        let name = &*self.mangled(name);
        if let Some(&index) = self.unit.names.get(name) {
            return index;
        }
        let index = self.unit.code.names.len() as u32;
        self.unit.code.names.push(name.to_string());
        self.unit.names.insert(name.to_string(), index);
        index
    }

    fn keyword_names(&mut self, names: Vec<String>, span: Span) -> CResult<u16> {
        let index = match self.unit.code.kwnames.iter().position(|n| *n == names) {
            Some(index) => index,
            None => {
                self.unit.code.kwnames.push(names);
                self.unit.code.kwnames.len() - 1
            }
        };
        count(index, span)
    }

    // ----- Names -----

    /// The name as the scopes know it: private names of a class are mangled.
    fn mangled<'n>(&self, name: &'n str) -> Cow<'n, str> {
        mangle(name, self.unit.private.as_deref())
    }

    /// The binding of a name that is already mangled.
    fn binding(&self, name: &str) -> Binding {
        match self.unit.scope {
            None => Binding::Global,
            Some(key) => self
                .table
                .scope(key)
                .bindings
                .get(name)
                .copied()
                .unwrap_or(Binding::Global),
        }
    }

    fn load_name(&mut self, name: &str, span: Span) {
        let name = &*self.mangled(name);
        let instr = match self.binding(name) {
            Binding::Local => Instr::LoadFast(self.unit.slots[name]),
            Binding::Cell | Binding::Free => Instr::LoadDeref(self.unit.slots[name]),
            Binding::Global => Instr::LoadGlobal(self.globals.slot(name)),
            Binding::Name => Instr::LoadName(self.globals.slot(name)),
            Binding::ClassFree => Instr::LoadClassDeref(self.unit.slots[name]),
        };
        self.emit(instr, span);
    }

    fn store_name(&mut self, name: &str, span: Span) {
        let name = &*self.mangled(name);
        let instr = match self.binding(name) {
            Binding::Local => Instr::StoreFast(self.unit.slots[name]),
            Binding::Cell | Binding::Free => Instr::StoreDeref(self.unit.slots[name]),
            Binding::Global => Instr::StoreGlobal(self.globals.slot(name)),
            Binding::Name => Instr::StoreName(self.globals.slot(name)),
            Binding::ClassFree => unreachable!("a name that is only read"),
        };
        self.emit(instr, span);
    }

    fn delete_name(&mut self, name: &str, span: Span) {
        let name = &*self.mangled(name);
        let instr = match self.binding(name) {
            Binding::Local => Instr::DeleteFast(self.unit.slots[name]),
            Binding::Cell | Binding::Free => Instr::DeleteDeref(self.unit.slots[name]),
            Binding::Global => Instr::DeleteGlobal(self.globals.slot(name)),
            Binding::Name => Instr::DeleteName(self.globals.slot(name)),
            Binding::ClassFree => unreachable!("a name that is only read"),
        };
        self.emit(instr, span);
    }

    // ----- Statements -----

    fn statements(&mut self, body: &'a [Stmt]) -> CResult {
        body.iter().try_for_each(|stmt| self.statement(stmt))
    }

    fn statement(&mut self, stmt: &'a Stmt) -> CResult {
        let span = stmt.span;
        let nests = matches!(
            stmt.kind,
            StmtKind::While { .. }
                | StmtKind::For { .. }
                | StmtKind::Try { .. }
                | StmtKind::With { .. }
        );
        let blocks = || {
            self.unit
                .blocks
                .iter()
                .filter(|b| !matches!(b.kind, BlockKind::ExceptName(_) | BlockKind::Value))
                .count()
        };
        if self.emitted > MAX_INSTRUCTIONS || nests && blocks() >= MAX_BLOCKS {
            return error(span, "too many statically nested blocks");
        }
        match &stmt.kind {
            StmtKind::Expr(e) => {
                self.expression(e)?;
                if self.interactive && self.outer.is_empty() {
                    self.emit(Instr::PrintExpr, span);
                } else {
                    self.emit(Instr::PopTop, span);
                }
            }
            StmtKind::Assign { targets, value } => {
                self.expression(value)?;
                for (i, target) in targets.iter().enumerate() {
                    if i + 1 < targets.len() {
                        self.emit(Instr::Dup, span);
                    }
                    self.store(target)?;
                }
            }
            StmtKind::AugAssign { target, op, value } => {
                self.augmented(target, *op, value, span)?;
            }
            StmtKind::AnnAssign { target, value, .. } => match value {
                Some(value) => {
                    self.expression(value)?;
                    self.store(target)?;
                }
                // `obj.attr: int` and `obj[i]: int` still evaluate their object.
                None => match &target.kind {
                    ExprKind::Attribute { value, .. } => {
                        self.expression(value)?;
                        self.emit(Instr::PopTop, span);
                    }
                    ExprKind::Subscript { value, index } => {
                        self.expression(value)?;
                        self.emit(Instr::PopTop, span);
                        self.expression(index)?;
                        self.emit(Instr::PopTop, span);
                    }
                    _ => {}
                },
            },
            StmtKind::Return(value) => {
                match value {
                    Some(value) => self.expression(value)?,
                    None => {
                        self.emit(Instr::LoadNone, span);
                    }
                }
                // Loops alone need nothing: the frame goes away with their iterators.
                let cleanup = self.unit.blocks.iter().any(|block| {
                    matches!(
                        block.kind,
                        BlockKind::Except
                            | BlockKind::ExceptName(_)
                            | BlockKind::Protected(_)
                            | BlockKind::Unwinding
                            | BlockKind::With { .. }
                    )
                });
                if cleanup {
                    let left = self.leave(0, true, span)?;
                    self.emit(Instr::Return, span);
                    self.rejoin(left);
                } else {
                    self.emit(Instr::Return, span);
                }
            }
            StmtKind::Delete(targets) => {
                for target in targets {
                    self.delete(target)?;
                }
            }
            StmtKind::Pass | StmtKind::Global(_) | StmtKind::Nonlocal(_) => {}
            StmtKind::Break => self.jump_out(true, span)?,
            StmtKind::Continue => self.jump_out(false, span)?,
            StmtKind::If { test, body, orelse } => {
                let mut to_else = Vec::new();
                self.jump_if(test, false, &mut to_else)?;
                self.statements(body)?;
                if orelse.is_empty() {
                    to_else.into_iter().for_each(|j| self.patch(j));
                } else {
                    let to_end = self.emit(Instr::Jump(0), span);
                    to_else.into_iter().for_each(|j| self.patch(j));
                    self.statements(orelse)?;
                    self.patch(to_end);
                }
            }
            StmtKind::While { test, body, orelse } => {
                let start = self.here();
                let mut to_else = Vec::new();
                self.jump_if(test, false, &mut to_else)?;
                self.open(BlockKind::While {
                    start,
                    breaks: Vec::new(),
                });
                self.statements(body)?;
                self.emit(Instr::Jump(start), span);
                let finished = self.close();
                to_else.into_iter().for_each(|j| self.patch(j));
                self.statements(orelse)?;
                self.patch_breaks(finished);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                is_async,
            } => {
                if *is_async {
                    self.async_for(target, iter, body, orelse, span)?;
                    return Ok(());
                }
                self.walked(iter)?;
                self.emit(Instr::GetIter, iter.span);
                let start = self.here();
                let exhausted = self.emit(Instr::ForIter(0), iter.span);
                // The iterator is on the stack while the target is stored too.
                self.open(BlockKind::For {
                    start,
                    breaks: Vec::new(),
                });
                self.store(target)?;
                self.statements(body)?;
                self.emit(Instr::Jump(start), span);
                let finished = self.close();
                self.patch(exhausted);
                self.statements(orelse)?;
                self.patch_breaks(finished);
            }
            StmtKind::Assert { test, msg } => {
                let mut to_end = Vec::new();
                self.jump_if(test, true, &mut to_end)?;
                if let Some(msg) = msg {
                    self.expression(msg)?;
                }
                self.emit(
                    Instr::AssertFail {
                        has_message: msg.is_some(),
                    },
                    span,
                );
                to_end.into_iter().for_each(|j| self.patch(j));
            }
            StmtKind::FunctionDef(def) => {
                if def.is_async && self.table.scope(node_key(stmt)).is_generator {
                    return not_yet(span, "asynchronous generators are");
                }
                for decorator in &def.decorators {
                    self.expression(decorator)?;
                }
                let function = Function {
                    key: node_key(stmt),
                    name: &def.name,
                    kind: CodeKind::Function,
                    params: &def.params,
                    span,
                };
                self.function(&function, |c| {
                    c.unit.code.doc = docstring(&def.body);
                    c.statements(&def.body)?;
                    let end = def.body.last().map_or(span, |s| s.span);
                    c.emit(Instr::LoadNone, end);
                    c.emit(Instr::Return, end);
                    Ok(())
                })?;
                for decorator in def.decorators.iter().rev() {
                    self.emit(Instr::Call(1), decorator.span);
                }
                self.store_name(&def.name, span);
            }
            StmtKind::With {
                items,
                body,
                is_async,
            } => {
                self.with(items, body, *is_async)?;
            }
            StmtKind::Raise { exc, cause } => {
                for part in exc.iter().chain(cause) {
                    self.expression(part)?;
                }
                let argc = u8::from(exc.is_some()) + u8::from(cause.is_some());
                self.emit(Instr::Raise(argc), span);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                if finalbody.is_empty() {
                    self.try_except(body, handlers, orelse, span)?;
                } else {
                    self.try_finally(body, handlers, orelse, finalbody, span)?;
                }
            }
            StmtKind::Import(names) => {
                for alias in names {
                    let name = self.name_index(&alias.name);
                    let top = alias.asname.is_none();
                    self.emit(
                        Instr::ImportName {
                            name,
                            level: 0,
                            top,
                        },
                        span,
                    );
                    let bound = match &alias.asname {
                        Some(asname) => asname,
                        None => alias.name.split('.').next().unwrap_or(&alias.name),
                    };
                    self.store_name(bound, span);
                }
            }
            StmtKind::ImportFrom {
                module,
                names,
                level,
            } => {
                let name = self.name_index(module.as_deref().unwrap_or(""));
                let level = u16::try_from(*level).unwrap_or(u16::MAX);
                self.emit(
                    Instr::ImportName {
                        name,
                        level,
                        top: false,
                    },
                    span,
                );
                for alias in names {
                    let name = self.name_index(&alias.name);
                    self.emit(Instr::ImportFrom(name), span);
                    self.store_name(alias.asname.as_ref().unwrap_or(&alias.name), span);
                }
                self.emit(Instr::PopTop, span);
            }
            StmtKind::ClassDef(def) => self.class(stmt, def)?,
        }
        Ok(())
    }

    // ----- Blocks -----

    fn open(&mut self, kind: BlockKind<'a>) {
        let region = Region {
            start: self.here(),
            closed: Vec::new(),
        };
        self.unit.blocks.push(Block { kind, region });
    }

    /// Ends the innermost block.
    fn close(&mut self) -> Block<'a> {
        let here = self.here();
        let mut block = self.unit.blocks.pop().expect("the block that was opened");
        block.region.close(here);
        block
    }

    /// Values that the enclosing statements keep on the stack.
    fn depth(&self) -> u32 {
        self.unit.blocks.iter().map(Block::items).sum()
    }

    /// Sends the errors raised in the code of a block to `target`, with the stack cut to `depth`.
    fn protect(&mut self, block: &Block<'_>, target: u32, depth: u32) {
        for &(start, end) in &block.region.closed {
            self.unit.code.handlers.push(Handler {
                start,
                end,
                target,
                depth,
            });
        }
    }

    fn patch_breaks(&mut self, finished: Block<'_>) {
        if let BlockKind::While { breaks, .. } | BlockKind::For { breaks, .. } = finished.kind {
            breaks.into_iter().for_each(|j| self.patch(j));
        }
    }

    /// `name = None; del name`, as `except ... as name` ends.
    fn unbind(&mut self, name: &str, span: Span) {
        self.emit(Instr::LoadNone, span);
        self.store_name(name, span);
        self.delete_name(name, span);
    }

    /// Emits what leaving the blocks above the first `keep` takes; `value` says that the value being
    /// returned is on top of the stack. Gives the blocks left, which [`Self::rejoin`] takes back
    /// once the jump is emitted.
    fn leave(&mut self, keep: usize, value: bool, span: Span) -> CResult<Vec<Block<'a>>> {
        let mut left = Vec::new();
        while self.unit.blocks.len() > keep {
            let block = self.close();
            // Brings what is below the returned value to the top and drops it.
            let drop = |c: &mut Self, instr| {
                if value {
                    c.emit(Instr::Swap, span);
                }
                c.emit(instr, span);
            };
            match block.kind {
                BlockKind::While { .. } | BlockKind::TryBody => {}
                BlockKind::For { .. } | BlockKind::Value => drop(self, Instr::PopTop),
                BlockKind::Except => drop(self, Instr::PopExcept),
                BlockKind::Unwinding => {
                    drop(self, Instr::PopTop);
                    drop(self, Instr::PopExcept);
                }
                BlockKind::ExceptName(name) => self.unbind(name, span),
                BlockKind::Protected(finalbody) => {
                    if value {
                        self.open(BlockKind::Value);
                    }
                    if self.inlined >= MAX_INLINED_FINALLY {
                        return error(span, "too many statically nested blocks");
                    }
                    self.inlined += 1;
                    self.statements(finalbody)?;
                    self.inlined -= 1;
                    if value {
                        self.close();
                    }
                }
                BlockKind::With { is_async, at } => {
                    if value {
                        self.emit(Instr::Swap, span);
                    }
                    self.exit_call(is_async, at);
                }
            }
            left.push(block);
        }
        Ok(left)
    }

    fn rejoin(&mut self, left: Vec<Block<'a>>) {
        let here = self.here();
        for mut block in left.into_iter().rev() {
            block.region.start = here;
            self.unit.blocks.push(block);
        }
    }

    /// `break` (`leaving`) or `continue`.
    fn jump_out(&mut self, leaving: bool, span: Span) -> CResult {
        let found = self
            .unit
            .blocks
            .iter()
            .rposition(|b| matches!(b.kind, BlockKind::While { .. } | BlockKind::For { .. }));
        let Some(at) = found else {
            let message = if leaving {
                "'break' outside loop"
            } else {
                "'continue' not properly in loop"
            };
            return error(span, message);
        };
        let left = self.leave(at + 1, false, span)?;
        let (start, is_for) = match self.unit.blocks[at].kind {
            BlockKind::For { start, .. } => (start, true),
            BlockKind::While { start, .. } => (start, false),
            _ => unreachable!("the block is a loop"),
        };
        if leaving && is_for {
            self.emit(Instr::PopTop, span);
        }
        let jump = self.emit(Instr::Jump(start), span);
        if leaving
            && let BlockKind::While { breaks, .. } | BlockKind::For { breaks, .. } =
                &mut self.unit.blocks[at].kind
        {
            breaks.push(jump);
        }
        self.rejoin(left);
        Ok(())
    }

    // ----- Coroutines -----

    /// `await` of the value on top of the stack.
    fn awaited(&mut self, from: Awaited, span: Span) {
        self.emit(Instr::GetAwaitable(from), span);
        self.delegate(span);
    }

    /// Awaits the next item of the asynchronous iterator on top, and pushes it. The range of the
    /// code that can raise `StopAsyncIteration` is returned, for its handler.
    fn next_awaited(&mut self, span: Span) -> (u32, u32) {
        let start = self.here();
        self.emit(Instr::GetANext, span);
        self.awaited(Awaited::ANext, span);
        (start, self.here())
    }

    fn async_for(
        &mut self,
        target: &'a Expr,
        iter: &'a Expr,
        body: &'a [Stmt],
        orelse: &'a [Stmt],
        span: Span,
    ) -> CResult {
        self.walked(iter)?;
        self.emit(Instr::GetAIter, iter.span);
        let depth = self.depth();
        let start = self.here();
        self.open(BlockKind::For {
            start,
            breaks: Vec::new(),
        });
        // CPython reports the line of the statement for what `__anext__` raises.
        let (from, to) = self.next_awaited(span);
        self.store(target)?;
        self.statements(body)?;
        self.emit(Instr::Jump(start), span);
        let finished = self.close();
        let exhausted = self.here();
        self.emit(Instr::EndAsyncFor, span);
        self.unit.code.handlers.push(Handler {
            start: from,
            end: to,
            target: exhausted,
            depth: depth + 1,
        });
        self.statements(orelse)?;
        self.patch_breaks(finished);
        Ok(())
    }

    // ----- Context managers -----

    /// `__exit__(None, None, None)`, with `__exit__` on top of the stack.
    fn exit_call(&mut self, is_async: bool, span: Span) {
        for _ in 0..3 {
            self.emit(Instr::LoadNone, span);
        }
        self.emit(Instr::Call(3), span);
        if is_async {
            self.awaited(Awaited::AExit, span);
        }
        self.emit(Instr::PopTop, span);
    }

    /// A `with` statement: each item encloses the ones after it.
    fn with(&mut self, items: &'a [WithItem], body: &'a [Stmt], is_async: bool) -> CResult {
        let Some((item, rest)) = items.split_first() else {
            return self.statements(body);
        };
        let span = item.context.span;
        self.expression(&item.context)?;
        if is_async {
            self.emit(Instr::BeforeAsyncWith, span);
            self.awaited(Awaited::AEnter, span);
        } else {
            self.emit(Instr::BeforeWith, span);
        }
        let depth = self.depth();
        self.open(BlockKind::With { is_async, at: span });
        match &item.target {
            Some(target) => self.store(target)?,
            None => {
                self.emit(Instr::PopTop, span);
            }
        }
        self.with(rest, body, is_async)?;
        let protected = self.close();
        self.exit_call(is_async, span);
        let to_end = self.emit(Instr::Jump(0), span);

        // An exception: `__exit__` gets it and may swallow it.
        let target = self.here();
        self.emit(Instr::PushExcInfo, span);
        let handling = self.here();
        self.emit(Instr::WithExceptStart, span);
        if is_async {
            self.awaited(Awaited::AExit, span);
        }
        let swallow = self.emit(Instr::PopJumpIfTrue(0), span);
        self.emit(Instr::Reraise, span);
        self.patch(swallow);
        self.emit(Instr::PopTop, span);
        let handled = self.here();
        self.emit(Instr::PopExcept, span);
        self.emit(Instr::PopTop, span);
        let swallowed = self.emit(Instr::Jump(0), span);
        // An error of `__exit__` restores the previous current exception on its way.
        let cleanup = self.here();
        self.emit(Instr::Swap, span);
        self.emit(Instr::PopExcept, span);
        self.emit(Instr::Reraise, span);

        self.protect(&protected, target, depth + 1);
        self.unit.code.handlers.push(Handler {
            start: handling,
            end: handled,
            target: cleanup,
            depth: depth + 2,
        });
        self.patch(to_end);
        self.patch(swallowed);
        Ok(())
    }

    // ----- Exceptions -----

    fn try_finally(
        &mut self,
        body: &'a [Stmt],
        handlers: &'a [ExceptHandler],
        orelse: &'a [Stmt],
        finalbody: &'a [Stmt],
        span: Span,
    ) -> CResult {
        let depth = self.depth();
        self.open(BlockKind::Protected(finalbody));
        if handlers.is_empty() {
            self.statements(body)?;
        } else {
            self.try_except(body, handlers, orelse, span)?;
        }
        let protected = self.close();
        self.statements(finalbody)?;
        let to_end = self.emit(Instr::Jump(0), span);

        // The same clause again for when an exception goes through: it is raised again after it.
        let target = self.here();
        let start = finalbody.first().map_or(span, |s| s.span);
        self.emit(Instr::PushExcInfo, start);
        self.open(BlockKind::Unwinding);
        self.statements(finalbody)?;
        self.emit(Instr::Reraise, start);
        let unwinding = self.close();
        let cleanup = self.here();
        self.emit(Instr::Swap, start);
        self.emit(Instr::PopExcept, start);
        self.emit(Instr::Reraise, start);

        self.protect(&protected, target, depth);
        self.protect(&unwinding, cleanup, depth + 1);
        self.patch(to_end);
        Ok(())
    }

    fn try_except(
        &mut self,
        body: &'a [Stmt],
        handlers: &'a [ExceptHandler],
        orelse: &'a [Stmt],
        span: Span,
    ) -> CResult {
        let depth = self.depth();
        self.open(BlockKind::TryBody);
        self.statements(body)?;
        let tried = self.close();
        self.statements(orelse)?;
        let mut ends = vec![self.emit(Instr::Jump(0), span)];

        let target = self.here();
        let first = handlers.first().map_or(span, |h| h.span);
        self.emit(Instr::PushExcInfo, first);
        self.open(BlockKind::Except);
        for (i, handler) in handlers.iter().enumerate() {
            let at = handler.span;
            let mut next = None;
            match &handler.typ {
                Some(typ) => {
                    self.expression(typ)?;
                    self.emit(Instr::CheckExcMatch, at);
                    next = Some(self.emit(Instr::PopJumpIfFalse(0), at));
                }
                None if i + 1 < handlers.len() => {
                    return error(at, "default 'except:' must be last");
                }
                None => {}
            }
            match &handler.name {
                Some(name) => {
                    self.store_name(name, at);
                    self.open(BlockKind::ExceptName(name));
                    self.statements(&handler.body)?;
                    let named = self.close();
                    self.emit(Instr::PopExcept, at);
                    self.unbind(name, at);
                    ends.push(self.emit(Instr::Jump(0), at));
                    // An error in the clause unbinds the name too.
                    let cleanup = self.here();
                    self.unbind(name, at);
                    self.emit(Instr::Reraise, at);
                    self.protect(&named, cleanup, depth + 1);
                }
                None => {
                    self.emit(Instr::PopTop, at);
                    self.statements(&handler.body)?;
                    self.emit(Instr::PopExcept, at);
                    ends.push(self.emit(Instr::Jump(0), at));
                }
            }
            if let Some(next) = next {
                self.patch(next);
            }
        }
        if handlers.last().is_some_and(|h| h.typ.is_some()) {
            self.emit(Instr::Reraise, first);
        }
        let handling = self.close();
        // An error among the clauses restores the previous current exception on its way.
        let cleanup = self.here();
        self.emit(Instr::Swap, first);
        self.emit(Instr::PopExcept, first);
        self.emit(Instr::Reraise, first);

        self.protect(&tried, target, depth);
        self.protect(&handling, cleanup, depth + 1);
        ends.into_iter().for_each(|j| self.patch(j));
        Ok(())
    }

    /// Emits the code that evaluates `test` and jumps when its truth is `when`; the jumps are added
    /// to `jumps` to be patched.
    fn jump_if(&mut self, test: &'a Expr, when: bool, jumps: &mut Vec<usize>) -> CResult {
        match &test.kind {
            ExprKind::UnaryOp {
                op: UnaryOp::Not,
                operand,
            } => self.jump_if(operand, !when, jumps)?,
            ExprKind::BoolOp { op, values } => {
                // `a and b` jumps on false as soon as one is false; `a or b` likewise on true.
                let any = (*op == BoolOp::Or) == when;
                if any {
                    for value in values {
                        self.jump_if(value, when, jumps)?;
                    }
                } else {
                    let (last, first) = values.split_last().expect("two or more values");
                    let mut skip = Vec::new();
                    for value in first {
                        self.jump_if(value, !when, &mut skip)?;
                    }
                    self.jump_if(last, when, jumps)?;
                    skip.into_iter().for_each(|j| self.patch(j));
                }
            }
            ExprKind::Constant(Constant::Bool(value)) => {
                if *value == when {
                    jumps.push(self.emit(Instr::Jump(0), test.span));
                }
            }
            _ => {
                self.expression(test)?;
                let instr = if when {
                    Instr::PopJumpIfTrue(0)
                } else {
                    Instr::PopJumpIfFalse(0)
                };
                jumps.push(self.emit(instr, test.span));
            }
        }
        Ok(())
    }

    /// Stores the value on top of the stack into `target`.
    fn store(&mut self, target: &'a Expr) -> CResult {
        let span = target.span;
        match &target.kind {
            ExprKind::Name(name) => self.store_name(name, span),
            ExprKind::Attribute { value, attr } => {
                self.expression(value)?;
                let name = self.name_index(attr);
                self.emit(Instr::StoreAttr(name), self.attribute_span(span));
            }
            ExprKind::Subscript { value, index } => {
                self.expression(value)?;
                self.expression(index)?;
                self.emit(Instr::StoreSubscr, span);
            }
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                let starred = items
                    .iter()
                    .position(|e| matches!(e.kind, ExprKind::Starred(_)));
                let instr = match starred {
                    Some(at) => Instr::UnpackEx {
                        before: count(at, span)?,
                        after: count(items.len() - at - 1, span)?,
                    },
                    None => Instr::Unpack(items.len() as u32),
                };
                self.emit(instr, span);
                for item in items {
                    match &item.kind {
                        ExprKind::Starred(inner) => self.store(inner)?,
                        _ => self.store(item)?,
                    }
                }
            }
            _ => return error(span, "cannot assign to this expression"),
        }
        Ok(())
    }

    fn delete(&mut self, target: &'a Expr) -> CResult {
        let span = target.span;
        match &target.kind {
            ExprKind::Name(name) => self.delete_name(name, span),
            ExprKind::Attribute { value, attr } => {
                self.expression(value)?;
                let name = self.name_index(attr);
                self.emit(Instr::DeleteAttr(name), self.attribute_span(span));
            }
            ExprKind::Subscript { value, index } => {
                self.expression(value)?;
                self.expression(index)?;
                self.emit(Instr::DeleteSubscr, span);
            }
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                for item in items {
                    self.delete(item)?;
                }
            }
            _ => return error(span, "cannot delete this expression"),
        }
        Ok(())
    }

    fn augmented(&mut self, target: &'a Expr, op: BinOp, value: &'a Expr, span: Span) -> CResult {
        match &target.kind {
            ExprKind::Name(name) => {
                self.load_name(name, target.span);
                self.expression(value)?;
                self.emit(Instr::Inplace(op), span);
                self.store_name(name, span);
            }
            ExprKind::Attribute {
                value: object,
                attr,
            } => {
                self.expression(object)?;
                self.emit(Instr::Dup, span);
                let name = self.name_index(attr);
                let at = self.attribute_span(target.span);
                self.emit(Instr::LoadAttr(name), at);
                self.expression(value)?;
                self.emit(Instr::Inplace(op), span);
                self.emit(Instr::Swap, span);
                self.emit(Instr::StoreAttr(name), at);
            }
            ExprKind::Subscript {
                value: object,
                index,
            } => {
                self.expression(object)?;
                self.expression(index)?;
                self.emit(Instr::DupTwo, span);
                self.emit(Instr::Subscr, target.span);
                self.expression(value)?;
                self.emit(Instr::Inplace(op), span);
                self.emit(Instr::RotThree, span);
                self.emit(Instr::StoreSubscr, span);
            }
            _ => return error(span, "illegal expression for augmented assignment"),
        }
        Ok(())
    }

    // ----- Functions -----

    /// Compiles a function and leaves it on the stack of the current one.
    fn function(
        &mut self,
        function: &Function<'a>,
        body: impl FnOnce(&mut Self) -> CResult,
    ) -> CResult {
        let params = function.params;
        let span = function.span;
        let mut signature = Signature {
            posonly: params.posonly.len() as u32,
            args: params.args.len() as u32,
            kwonly: params.kwonly.len() as u32,
            vararg: params.vararg.is_some(),
            kwarg: params.kwarg.is_some(),
            defaults: 0,
            kwonly_defaults: Vec::new(),
        };
        // Defaults are evaluated where the function is defined.
        for param in params.posonly.iter().chain(&params.args) {
            if let Some(default) = &param.default {
                self.expression(default)?;
                signature.defaults += 1;
            }
        }
        for param in &params.kwonly {
            if let Some(default) = &param.default {
                self.expression(default)?;
            }
            signature.kwonly_defaults.push(param.default.is_some());
        }
        let param_names = params
            .iter()
            .map(|p| self.mangled(&p.name).into_owned())
            .collect();
        let code = self.code(function, signature, param_names, body)?;
        self.make_function(code, span);
        Ok(())
    }

    /// Compiles the code of a function, lambda or comprehension.
    fn code(
        &mut self,
        function: &Function<'a>,
        signature: Signature,
        param_names: Vec<String>,
        body: impl FnOnce(&mut Self) -> CResult,
    ) -> CResult<CodeObject> {
        // Comprehensions do not show in qualified names, as in CPython.
        let parent = std::iter::once(&self.unit)
            .chain(self.outer.iter().rev())
            .find(|u| u.code.kind != CodeKind::Comprehension);
        let declared_global = parent.and_then(|u| u.scope).is_some_and(|key| {
            let name = mangle(function.name, self.unit.private.as_deref());
            self.table.scope(key).bindings.get(&*name) == Some(&Binding::Global)
        });
        let qualname = match parent {
            Some(unit) if unit.code.kind == CodeKind::Class && !declared_global => {
                format!("{}.{}", unit.code.qualname, function.name)
            }
            Some(unit) if unit.code.kind != CodeKind::Module && !declared_global => {
                format!("{}.<locals>.{}", unit.code.qualname, function.name)
            }
            _ => function.name.to_string(),
        };
        let owner = parent
            .and_then(|u| u.scope)
            .map(|key| self.table.scope(key));
        let mut unit = Unit::new(Some(function.key), function.name, qualname, function.kind);
        unit.private = match function.kind {
            CodeKind::Class => Some(function.name.to_string()),
            _ => self.unit.private.clone(),
        };
        let scope = self.table.scope(function.key);
        debug_assert!(scope.kind != ScopeKind::Module);
        let mut slot_names = param_names;
        unit.code.signature = signature;
        for name in &scope.names {
            if matches!(scope.bindings[name], Binding::Local | Binding::Cell)
                && !slot_names.contains(name)
            {
                slot_names.push(name.clone());
            }
        }
        slot_names.extend(scope.frees.iter().cloned());
        unit.code.free = scope.frees.len() as u32;
        for (slot, name) in slot_names.iter().enumerate() {
            unit.slots.insert(name.clone(), slot as u32);
            if scope.bindings.get(name) == Some(&Binding::Cell) {
                unit.code.cells.push(slot as u32);
            }
            if function.kind == CodeKind::Comprehension
                && scope.bindings.get(name) == Some(&Binding::Free)
                && owner.is_some_and(|o| o.bindings.get(name) == Some(&Binding::Cell))
            {
                unit.code.outer_locals.push(slot as u32);
            }
        }
        unit.code.slot_names = slot_names;
        unit.code.suspends = if scope.is_async {
            Suspends::Coroutine
        } else if scope.is_generator {
            Suspends::Generator
        } else {
            Suspends::Never
        };

        self.outer.push(std::mem::replace(&mut self.unit, unit));
        // The first resumption pushes the value sent, as every other one does; nothing reads it.
        if self.unit.code.suspends != Suspends::Never {
            self.emit(Instr::PopTop, function.span);
        }
        let result = body(self);
        let parent = self.outer.pop().expect("the enclosing unit");
        let unit = std::mem::replace(&mut self.unit, parent);
        result?;
        Ok(unit.code)
    }

    /// A class statement: its body runs as a function that fills the namespace of the class.
    fn class(&mut self, stmt: &'a Stmt, def: &'a ClassDef) -> CResult {
        let span = stmt.span;
        for decorator in &def.decorators {
            self.expression(decorator)?;
        }
        if let Some(base) = &def.base {
            self.expression(base)?;
        }
        // The namespace is kept below the body to make the class of it.
        self.emit(Instr::BuildMap(0), span);
        self.emit(Instr::Dup, span);
        static NO_PARAMS: Params = Params {
            posonly: Vec::new(),
            args: Vec::new(),
            vararg: None,
            kwonly: Vec::new(),
            kwarg: None,
        };
        let function = Function {
            key: node_key(stmt),
            name: &def.name,
            kind: CodeKind::Class,
            params: &NO_PARAMS,
            span,
        };
        let signature = Signature {
            posonly: 1,
            ..Signature::default()
        };
        let param_names = vec![".namespace".to_string()];
        let code = self.code(&function, signature, param_names, |c| {
            let set = |c: &mut Self, name: &str| {
                let slot = c.globals.slot(name);
                c.emit(Instr::StoreName(slot), span);
            };
            let module = c.globals.slot("__name__");
            c.emit(Instr::LoadName(module), span);
            set(c, "__module__");
            let qualname = c.unit.code.qualname.clone();
            c.string(&qualname, span);
            set(c, "__qualname__");
            if let Some(doc) = docstring(&def.body) {
                c.string(&doc, span);
                set(c, "__doc__");
            }
            c.statements(&def.body)?;
            c.class_record(def, span)?;
            // The cell of `__class__`, for the class to be put in it.
            let end = def.body.last().map_or(span, |s| s.span);
            match c.unit.slots.get("__class__") {
                Some(&slot) => c.emit(Instr::LoadClosure(slot), end),
                None => c.emit(Instr::LoadNone, end),
            };
            c.emit(Instr::Return, end);
            Ok(())
        })?;
        self.make_function(code, span);
        self.emit(Instr::Swap, span);
        self.emit(Instr::Call(1), span);
        let name = self.unit.code.names.len() as u32;
        self.unit.code.names.push(def.name.clone());
        self.emit(
            Instr::MakeClass {
                name,
                has_base: def.base.is_some(),
            },
            span,
        );
        for decorator in def.decorators.iter().rev() {
            self.emit(Instr::Call(1), decorator.span);
        }
        self.store_name(&def.name, span);
        Ok(())
    }

    /// What `dataclass` and `enum` need to know about a class body beyond its namespace: the
    /// annotated names, each with the text of its annotation (which is not evaluated), and the
    /// names that are assigned twice.
    fn class_record(&mut self, def: &'a ClassDef, span: Span) -> CResult<()> {
        let mut annotated: Vec<(&str, String)> = Vec::new();
        // Each name with what it was first given.
        let mut assigned: Vec<(&str, Option<&Expr>)> = Vec::new();
        let mut twice: Vec<(&str, Option<&Expr>)> = Vec::new();
        for stmt in &def.body {
            let mut given = None;
            let targets: &'a [Expr] = match &stmt.kind {
                StmtKind::Assign { targets, value } => {
                    given = Some(value);
                    targets
                }
                StmtKind::AnnAssign {
                    target,
                    annotation,
                    value,
                    simple,
                } => {
                    if let (true, ExprKind::Name(name)) = (*simple, &target.kind) {
                        let range = annotation.span.start as usize..annotation.span.end as usize;
                        let text = self.source.get(range).unwrap_or_default();
                        annotated.push((name, text.to_string()));
                    }
                    given = value.as_ref();
                    if value.is_some() {
                        std::slice::from_ref(target)
                    } else {
                        &[]
                    }
                }
                _ => &[],
            };
            for target in targets {
                if let ExprKind::Name(name) = &target.kind {
                    let constant = given.filter(|e| matches!(e.kind, ExprKind::Constant(_)));
                    match assigned.iter().find(|(known, _)| *known == name.as_str()) {
                        Some(&(_, first)) => twice.push((name, first)),
                        None => assigned.push((name, constant)),
                    }
                }
            }
        }
        if !annotated.is_empty() {
            let count = u16::try_from(annotated.len()).unwrap_or(u16::MAX);
            for (name, text) in annotated.iter().take(count.into()) {
                self.string(name, span);
                self.string(text, span);
                self.emit(Instr::BuildTuple(2), span);
            }
            self.emit(Instr::BuildTuple(count.into()), span);
            let slot = self.globals.slot("__tern_annotated__");
            self.emit(Instr::StoreName(slot), span);
        }
        if !twice.is_empty() {
            let count = u16::try_from(twice.len()).unwrap_or(u16::MAX);
            for &(name, first) in twice.iter().take(count.into()) {
                self.string(name, span);
                if let Some(first) = first {
                    self.expression(first)?;
                }
                self.emit(Instr::BuildTuple(1 + u32::from(first.is_some())), span);
            }
            self.emit(Instr::BuildTuple(count.into()), span);
            let slot = self.globals.slot("__tern_duplicates__");
            self.emit(Instr::StoreName(slot), span);
        }
        Ok(())
    }

    /// `super()` with no arguments, when `super` is not a variable of the program's own.
    fn zero_argument_super(&mut self, func: &'a Expr, span: Span) -> CResult<bool> {
        let ExprKind::Name(name) = &func.kind else {
            return Ok(false);
        };
        if name != "super" || self.binding(name) != Binding::Global {
            return Ok(false);
        }
        self.load_name(name, func.span);
        let mut class_slot = NO_SLOT;
        let mut self_slot = NO_SLOT;
        if let Some(key) = self.unit.scope
            && self.unit.code.kind != CodeKind::Class
        {
            let slot = |name: &str| {
                self.unit
                    .slots
                    .get(name)
                    .and_then(|&slot| u16::try_from(slot).ok())
                    .unwrap_or(NO_SLOT)
            };
            class_slot = slot("__class__");
            if let Some(first) = &self.table.scope(key).first_param {
                self_slot = slot(first);
            }
        }
        self.emit(
            Instr::LoadSuper {
                class_slot,
                self_slot,
            },
            span,
        );
        Ok(true)
    }

    /// Pushes the cells the new function captures and creates it.
    fn make_function(&mut self, code: CodeObject, span: Span) {
        let frees = &code.slot_names[code.slot_names.len() - code.free as usize..];
        for name in frees {
            let slot = self.unit.slots[name.as_str()];
            self.emit(Instr::LoadClosure(slot), span);
        }
        let index = self.unit.code.children.len() as u32;
        self.unit.code.children.push(code);
        self.emit(Instr::MakeFunction(index), span);
    }

    /// A comprehension is a function that receives the outermost iterator and is called at once.
    fn comprehension(
        &mut self,
        node: &'a Expr,
        name: &'a str,
        build: Option<Instr>,
        elements: (&'a Expr, Option<&'a Expr>),
        generators: &'a [Comprehension],
    ) -> CResult {
        let span = node.span;
        let asynchronous = self.table.scope(node_key(node)).is_async;
        if asynchronous && build.is_none() {
            return not_yet(span, "asynchronous generator expressions are");
        }
        // Without a container to fill, it is a generator expression.
        let kind = match build {
            Some(_) => CodeKind::Comprehension,
            None => CodeKind::GeneratorExpression,
        };
        // The hidden function takes only the outermost iterator.
        static NO_PARAMS: Params = Params {
            posonly: Vec::new(),
            args: Vec::new(),
            vararg: None,
            kwonly: Vec::new(),
            kwarg: None,
        };
        let function = Function {
            key: node_key(node),
            name,
            kind,
            params: &NO_PARAMS,
            span,
        };
        let signature = Signature {
            posonly: 1,
            ..Signature::default()
        };
        let code = self.code(&function, signature, vec![".0".to_string()], |c| {
            if let Some(build) = build {
                c.emit(build, span);
            }
            let mut start = 0;
            let mut outermost = None;
            // For each loop: where its next turn starts, the jumps of its filters that reject
            // an item, and its `ForIter`, unless it is the `async for` kind.
            let mut loops = Vec::with_capacity(generators.len());
            // The `async for` loops, whose ends are written after the body.
            let mut awaiting = Vec::new();
            for (i, generator) in generators.iter().enumerate() {
                if i == 0 {
                    c.emit(Instr::LoadFast(0), generator.iter.span);
                } else {
                    c.walked(&generator.iter)?;
                    c.emit(Self::iterate(generator), generator.iter.span);
                }
                // When exhausted, an inner loop goes back to the one that encloses it.
                let outer_start = start;
                start = c.here();
                let mut for_iter = None;
                if generator.is_async {
                    // As for the statement, its errors show the line of the comprehension.
                    let range = c.next_awaited(span);
                    awaiting.push((range, i, outer_start));
                } else {
                    let jump = c.emit(Instr::ForIter(outer_start), generator.iter.span);
                    for_iter = Some(jump);
                    if i == 0 {
                        outermost = Some(jump);
                    }
                }
                c.store(&generator.target)?;
                let mut again = Vec::new();
                for condition in &generator.ifs {
                    c.jump_if(condition, false, &mut again)?;
                }
                loops.push((start, again, for_iter));
            }
            let depth = generators.len() as u32;
            let (first, second) = elements;
            c.expression(first)?;
            if build.is_none() {
                c.emit(Instr::YieldValue, first.span);
                c.emit(Instr::PopTop, first.span);
            } else if let Some(second) = second {
                c.expression(second)?;
                c.emit(Instr::MapAdd(depth), span);
            } else if matches!(build, Some(Instr::BuildSet(_))) {
                c.emit(Instr::SetAdd(depth), first.span);
            } else {
                c.emit(Instr::ListAppend(depth), first.span);
            }
            // Every turn goes back with a `Jump`, where the interrupt hook counts it: the body
            // and what a filter rejects, and an inner loop that has no more items. The innermost
            // loop comes first, right after the body.
            let mut exhausted_inner = None;
            for (start, again, for_iter) in loops.into_iter().rev() {
                let turn = c.here();
                c.emit(Instr::Jump(start), span);
                again.into_iter().for_each(|j| c.patch_to(j, turn));
                if let Some(inner) = exhausted_inner {
                    c.patch_to(inner, turn);
                }
                exhausted_inner = for_iter;
            }
            let mut ends: Vec<usize> = outermost.into_iter().collect();
            for ((from, to), i, outer_start) in awaiting.into_iter().rev() {
                let exhausted = c.here();
                c.emit(Instr::EndAsyncFor, span);
                if i == 0 {
                    ends.push(c.emit(Instr::Jump(0), span));
                } else {
                    c.emit(Instr::Jump(outer_start), span);
                }
                // Below the loop are the container and the iterators of the loops around it.
                c.unit.code.handlers.push(Handler {
                    start: from,
                    end: to,
                    target: exhausted,
                    depth: i as u32 + 2,
                });
            }
            ends.into_iter().for_each(|j| c.patch(j));
            if build.is_none() {
                c.emit(Instr::LoadNone, span);
            }
            c.emit(Instr::Return, span);
            Ok(())
        })?;
        self.make_function(code, span);
        let first = generators.first().expect("at least one generator");
        self.walked(&first.iter)?;
        self.emit(Self::iterate(first), first.iter.span);
        self.emit(Instr::Call(1), span);
        if asynchronous {
            self.awaited(Awaited::Expression, span);
        }
        Ok(())
    }

    /// What makes the iterable of a `for` clause into its iterator.
    fn iterate(generator: &Comprehension) -> Instr {
        if generator.is_async {
            Instr::GetAIter
        } else {
            Instr::GetIter
        }
    }

    // ----- Expressions -----

    /// An expression that is only walked or searched: what a `for` loops over, the right of `in`.
    /// There CPython uses the constant set of a display itself, without the copy.
    fn walked(&mut self, e: &'a Expr) -> CResult {
        match &e.kind {
            ExprKind::Set(items) if items.iter().all(is_constant) => {
                for item in items {
                    self.expression(item)?;
                }
                self.emit(Instr::BuildSet(items.len() as u32), e.span);
                Ok(())
            }
            _ => self.expression(e),
        }
    }

    fn expression(&mut self, e: &'a Expr) -> CResult {
        let span = e.span;
        match &e.kind {
            ExprKind::Constant(constant) => match constant {
                Constant::None => {
                    self.emit(Instr::LoadNone, span);
                }
                Constant::Bool(true) => {
                    self.emit(Instr::LoadTrue, span);
                }
                Constant::Bool(false) => {
                    self.emit(Instr::LoadFalse, span);
                }
                Constant::Int(i) => self.constant(Const::Int(*i), span),
                Constant::Float(f) => self.constant(Const::Float(*f), span),
                Constant::Str(s) => self.string(s, span),
            },
            ExprKind::FString(parts) => self.fstring(parts, span)?,
            ExprKind::Name(name) => self.load_name(name, span),
            ExprKind::Tuple(items) => {
                if has_starred(items) {
                    self.starred_list(items, span)?;
                    self.emit(Instr::ListToTuple, span);
                } else {
                    for item in items {
                        self.expression(item)?;
                    }
                    self.emit(Instr::BuildTuple(items.len() as u32), span);
                }
            }
            ExprKind::List(items) => {
                if has_starred(items) {
                    self.starred_list(items, span)?;
                } else {
                    for item in items {
                        self.expression(item)?;
                    }
                    self.emit(Instr::BuildList(items.len() as u32), span);
                }
            }
            ExprKind::Set(items) => {
                if has_starred(items) {
                    self.emit(Instr::BuildSet(0), span);
                    for item in items {
                        match &item.kind {
                            ExprKind::Starred(inner) => {
                                self.expression(inner)?;
                                self.emit(Instr::SetUpdate(0), item.span);
                            }
                            _ => {
                                self.expression(item)?;
                                self.emit(Instr::SetAdd(0), item.span);
                            }
                        }
                    }
                } else if (3..=STACK_GUIDELINE).contains(&items.len())
                    && items.iter().all(is_constant)
                {
                    // CPython keeps such a display as a constant set and copies it, which orders
                    // the members differently from adding them one by one.
                    self.emit(Instr::BuildSet(0), span);
                    for item in items {
                        self.expression(item)?;
                    }
                    self.emit(Instr::BuildSet(items.len() as u32), span);
                    self.emit(Instr::SetUpdate(0), span);
                } else {
                    for item in items {
                        self.expression(item)?;
                    }
                    self.emit(Instr::BuildSet(items.len() as u32), span);
                }
            }
            ExprKind::Dict(entries) => {
                if entries.iter().any(|entry| entry.key.is_none()) {
                    self.emit(Instr::BuildMap(0), span);
                    for entry in entries {
                        match &entry.key {
                            Some(key) => {
                                self.expression(key)?;
                                self.expression(&entry.value)?;
                                self.emit(Instr::MapAdd(0), key.span);
                            }
                            None => {
                                self.expression(&entry.value)?;
                                self.emit(Instr::MapMerge(0), entry.value.span);
                            }
                        }
                    }
                } else {
                    for entry in entries {
                        if let Some(key) = &entry.key {
                            self.expression(key)?;
                        }
                        self.expression(&entry.value)?;
                    }
                    self.emit(Instr::BuildMap(entries.len() as u32), span);
                }
            }
            ExprKind::ListComp {
                element,
                generators,
            } => self.comprehension(
                e,
                "<listcomp>",
                Some(Instr::BuildList(0)),
                (element, None),
                generators,
            )?,
            ExprKind::SetComp {
                element,
                generators,
            } => self.comprehension(
                e,
                "<setcomp>",
                Some(Instr::BuildSet(0)),
                (element, None),
                generators,
            )?,
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => self.comprehension(
                e,
                "<dictcomp>",
                Some(Instr::BuildMap(0)),
                (key, Some(value)),
                generators,
            )?,
            ExprKind::GeneratorExp {
                element,
                generators,
            } => self.comprehension(e, "<genexpr>", None, (element, None), generators)?,
            ExprKind::BinOp { left, op, right } => {
                self.expression(left)?;
                self.expression(right)?;
                self.emit(Instr::Binary(*op), span);
            }
            ExprKind::UnaryOp { op, operand } => match (op, &operand.kind) {
                (UnaryOp::Neg, ExprKind::Constant(Constant::Int(i)))
                    if i.checked_neg().is_some() =>
                {
                    self.constant(Const::Int(-i), span);
                }
                (UnaryOp::Neg, ExprKind::Constant(Constant::Float(f))) => {
                    self.constant(Const::Float(-f), span);
                }
                _ => {
                    self.expression(operand)?;
                    self.emit(Instr::Unary(*op), span);
                }
            },
            ExprKind::BoolOp { op, values } => {
                let (last, first) = values.split_last().expect("two or more values");
                let mut ends = Vec::new();
                for value in first {
                    self.expression(value)?;
                    let instr = match op {
                        BoolOp::And => Instr::JumpIfFalseOrPop(0),
                        BoolOp::Or => Instr::JumpIfTrueOrPop(0),
                    };
                    ends.push(self.emit(instr, value.span));
                }
                self.expression(last)?;
                ends.into_iter().for_each(|j| self.patch(j));
            }
            ExprKind::Compare { left, rest } => {
                self.expression(left)?;
                let ((last_op, last), chain) = rest.split_last().expect("a comparison");
                let mut fails = Vec::new();
                for (op, right) in chain {
                    self.expression(right)?;
                    self.emit(Instr::Dup, span);
                    self.emit(Instr::RotThree, span);
                    self.emit(Instr::Compare(*op), span);
                    fails.push(self.emit(Instr::JumpIfFalseOrPop(0), span));
                }
                if matches!(last_op, CmpOp::In | CmpOp::NotIn) {
                    self.walked(last)?;
                } else {
                    self.expression(last)?;
                }
                self.emit(Instr::Compare(*last_op), span);
                if !fails.is_empty() {
                    let end = self.emit(Instr::Jump(0), span);
                    fails.into_iter().for_each(|j| self.patch(j));
                    self.emit(Instr::Swap, span);
                    self.emit(Instr::PopTop, span);
                    self.patch(end);
                }
            }
            ExprKind::IfExp { test, body, orelse } => {
                let mut to_else = Vec::new();
                self.jump_if(test, false, &mut to_else)?;
                self.expression(body)?;
                let end = self.emit(Instr::Jump(0), span);
                to_else.into_iter().for_each(|j| self.patch(j));
                self.expression(orelse)?;
                self.patch(end);
            }
            ExprKind::Lambda { params, body } => {
                let function = Function {
                    key: node_key(e),
                    name: "<lambda>",
                    kind: CodeKind::Lambda,
                    params,
                    span,
                };
                self.function(&function, |c| {
                    c.expression(body)?;
                    c.emit(Instr::Return, body.span);
                    Ok(())
                })?;
            }
            ExprKind::NamedExpr { target, value } => {
                self.expression(value)?;
                self.emit(Instr::Dup, span);
                self.store(target)?;
            }
            ExprKind::Attribute { value, attr } => {
                self.expression(value)?;
                let name = self.name_index(attr);
                self.emit(Instr::LoadAttr(name), self.attribute_span(span));
            }
            ExprKind::Subscript { value, index } => {
                self.expression(value)?;
                self.expression(index)?;
                self.emit(Instr::Subscr, span);
            }
            ExprKind::Slice { lower, upper, step } => {
                for part in [lower, upper, step] {
                    match part {
                        Some(part) => self.expression(part)?,
                        None => {
                            self.emit(Instr::LoadNone, span);
                        }
                    }
                }
                self.emit(Instr::BuildSlice, span);
            }
            ExprKind::Starred(_) => return error(span, "can't use starred expression here"),
            ExprKind::Call {
                func,
                args,
                keywords,
            } => self.call(func, args, keywords, span)?,
            ExprKind::Await(value) => {
                self.expression(value)?;
                self.awaited(Awaited::Expression, span);
            }
            ExprKind::Yield(value) => {
                match value {
                    Some(value) => self.expression(value)?,
                    None => {
                        self.emit(Instr::LoadNone, span);
                    }
                }
                self.emit(Instr::YieldValue, span);
            }
            ExprKind::YieldFrom(value) => {
                self.expression(value)?;
                self.emit(Instr::GetYieldFromIter, span);
                self.delegate(span);
            }
        }
        Ok(())
    }

    /// The loop of `yield from`, with the receiver on top of the stack.
    fn delegate(&mut self, span: Span) {
        self.emit(Instr::LoadNone, span);
        let start = self.here();
        let send = self.emit(Instr::Send(0), span);
        let suspend = self.emit(Instr::YieldDelegate(0), span);
        self.emit(Instr::Jump(start), span);
        self.patch(send);
        self.patch(suspend);
    }

    /// Leaves on the stack a list with the items, expanding the starred ones.
    fn starred_list(&mut self, items: &'a [Expr], span: Span) -> CResult {
        self.emit(Instr::BuildList(0), span);
        for item in items {
            match &item.kind {
                ExprKind::Starred(inner) => {
                    self.expression(inner)?;
                    self.emit(Instr::ListExtend(0), item.span);
                }
                _ => {
                    self.expression(item)?;
                    self.emit(Instr::ListAppend(0), item.span);
                }
            }
        }
        Ok(())
    }

    fn call(
        &mut self,
        func: &'a Expr,
        args: &'a [Expr],
        keywords: &'a [Keyword],
        span: Span,
    ) -> CResult {
        if args.is_empty() && keywords.is_empty() && self.zero_argument_super(func, span)? {
            return Ok(());
        }
        let unpacking = has_starred(args) || keywords.iter().any(|k| k.name.is_none());
        if unpacking {
            self.expression(func)?;
            // A single starred argument is handed over as it is, so that the error about one
            // that is not iterable can name the function.
            match args {
                [
                    Expr {
                        kind: ExprKind::Starred(inner),
                        ..
                    },
                ] => self.expression(inner)?,
                _ => self.starred_list(args, span)?,
            }
            self.emit(Instr::BuildMap(0), span);
            for keyword in keywords {
                match &keyword.name {
                    Some(name) => {
                        self.string(name, keyword.span);
                        self.expression(&keyword.value)?;
                        self.emit(Instr::BuildMap(1), keyword.span);
                    }
                    None => self.expression(&keyword.value)?,
                }
                self.emit(Instr::MapMerge(1), keyword.span);
            }
            self.emit(Instr::CallEx, span);
            return Ok(());
        }
        // The call of a method is reported on the line of its name.
        let mut call_span = span;
        let method = match &func.kind {
            ExprKind::Attribute { value, attr } => {
                self.expression(value)?;
                let name = self.name_index(attr);
                call_span = self.attribute_span(func.span);
                self.emit(Instr::LoadMethod(name), call_span);
                true
            }
            _ => {
                self.expression(func)?;
                false
            }
        };
        for arg in args {
            self.expression(arg)?;
        }
        for keyword in keywords {
            self.expression(&keyword.value)?;
        }
        let instr = if keywords.is_empty() {
            let argc = args.len() as u32;
            if method {
                Instr::CallMethod(argc)
            } else {
                Instr::Call(argc)
            }
        } else {
            let names = keywords
                .iter()
                .map(|k| k.name.clone().unwrap_or_default())
                .collect();
            let names = self.keyword_names(names, span)?;
            let argc = count(args.len() + keywords.len(), span)?;
            if method {
                Instr::CallMethodKw { argc, names }
            } else {
                Instr::CallKw { argc, names }
            }
        };
        self.emit(instr, call_span);
        Ok(())
    }

    fn fstring(&mut self, parts: &'a [FStringPart], span: Span) -> CResult {
        for part in parts {
            match part {
                FStringPart::Literal(text) => self.string(text, span),
                FStringPart::Field(field) => {
                    self.expression(&field.value)?;
                    let has_spec = field.format_spec.is_some();
                    if let Some(spec) = &field.format_spec {
                        self.fstring(spec, field.value.span)?;
                    }
                    let conversion = match field.conversion {
                        None => 0,
                        Some(Conversion::Str) => 1,
                        Some(Conversion::Repr) => 2,
                    };
                    self.emit(
                        Instr::FormatValue {
                            conversion,
                            has_spec,
                        },
                        field.value.span,
                    );
                }
            }
        }
        match parts.len() {
            0 => self.string("", span),
            1 => {}
            n => {
                self.emit(Instr::BuildString(n as u32), span);
            }
        }
        Ok(())
    }
}
