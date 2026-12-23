//! The Tern abstract syntax tree.
//!
//! The shape follows CPython's `ast` module closely, so both can be compared node by node (see
//! [`crate::dump_module`]), with a few changes that make the compiler's job easier: each parameter keeps
//! its default next to it, and the context of a name (load, store or delete) is implied by its position
//! in the tree.
//!
//! Comparing two nodes with `==` compares their structure and ignores positions.

/// Deepest tree the parser accepts. Code that walks a tree recursively can rely on this bound.
pub const MAX_NESTING: u32 = 500;

/// A region of the source: byte offsets `start..end` and the 1-based line where it starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub line: u32,
}

impl Span {
    pub fn range(self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// A parsed source file.
#[derive(Clone, Debug)]
pub struct Module {
    pub body: Vec<Stmt>,
    pub filename: String,
    /// The parsed text, for tracebacks and so the formatter can keep literals as they were written.
    pub source: String,
    pub comments: Vec<Comment>,
    /// 1-based numbers of the empty lines, in order.
    pub blank_lines: Vec<u32>,
    /// The `else`, `elif` and `finally` keywords that start a clause, in order.
    pub clause_keywords: Vec<Span>,
}

impl PartialEq for Module {
    fn eq(&self, other: &Module) -> bool {
        self.body == other.body
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub span: Span,
    /// The comment including its `#`, without trailing blanks.
    pub text: String,
    /// True when nothing but blanks precedes the comment on its line.
    pub own_line: bool,
    /// Bytes that precede it on its line.
    pub column: u32,
}

/// A statement or an expression, for generic tree walks.
#[derive(Clone, Copy, Debug)]
pub enum Node<'a> {
    Stmt(&'a Stmt),
    Expr(&'a Expr),
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
    height: u32,
}

impl Stmt {
    pub fn new(kind: StmtKind, span: Span) -> Stmt {
        let mut height = 0;
        kind.for_each_child(&mut |child| {
            height = height.max(match child {
                Node::Stmt(s) => s.height,
                Node::Expr(e) => e.height,
            });
        });
        Stmt {
            kind,
            span,
            height: height + 1,
        }
    }

    /// Levels of the tree below and including this node.
    pub fn height(&self) -> u32 {
        self.height
    }
}

impl PartialEq for Stmt {
    fn eq(&self, other: &Stmt) -> bool {
        self.kind == other.kind
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    Expr(Expr),
    /// `a = b = value`
    Assign {
        targets: Vec<Expr>,
        value: Expr,
    },
    AugAssign {
        target: Expr,
        op: BinOp,
        value: Expr,
    },
    AnnAssign {
        target: Expr,
        annotation: Expr,
        value: Option<Expr>,
        /// True for a bare name (`x: int`, not `(x): int`).
        simple: bool,
    },
    Return(Option<Expr>),
    Delete(Vec<Expr>),
    Pass,
    Break,
    Continue,
    /// An `elif` is an `If` that is the only statement of `orelse`.
    If {
        test: Expr,
        body: Vec<Stmt>,
        orelse: Vec<Stmt>,
    },
    While {
        test: Expr,
        body: Vec<Stmt>,
        orelse: Vec<Stmt>,
    },
    For {
        target: Expr,
        iter: Expr,
        body: Vec<Stmt>,
        orelse: Vec<Stmt>,
        is_async: bool,
    },
    With {
        items: Vec<WithItem>,
        body: Vec<Stmt>,
        is_async: bool,
    },
    Raise {
        exc: Option<Expr>,
        cause: Option<Expr>,
    },
    Try {
        body: Vec<Stmt>,
        handlers: Vec<ExceptHandler>,
        orelse: Vec<Stmt>,
        finalbody: Vec<Stmt>,
    },
    Assert {
        test: Expr,
        msg: Option<Expr>,
    },
    /// `import a.b as c, d`
    Import(Vec<Alias>),
    /// `from ..module import a as b`; `level` is the number of leading dots.
    ImportFrom {
        module: Option<String>,
        names: Vec<Alias>,
        level: u32,
    },
    Global(Vec<String>),
    Nonlocal(Vec<String>),
    FunctionDef(Box<FunctionDef>),
    ClassDef(Box<ClassDef>),
}

/// The span of the statement starts at `def` (or `async`), not at the first decorator.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionDef {
    pub name: String,
    pub params: Params,
    pub body: Vec<Stmt>,
    /// In source order; they apply from last to first.
    pub decorators: Vec<Expr>,
    pub returns: Option<Expr>,
    pub is_async: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassDef {
    pub name: String,
    /// Tern has single inheritance.
    pub base: Option<Expr>,
    pub body: Vec<Stmt>,
    pub decorators: Vec<Expr>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params {
    /// Parameters before `/`.
    pub posonly: Vec<Param>,
    /// Positional or keyword parameters.
    pub args: Vec<Param>,
    /// `*args`
    pub vararg: Option<Box<Param>>,
    /// Parameters after `*` or `*args`.
    pub kwonly: Vec<Param>,
    /// `**kwargs`
    pub kwarg: Option<Box<Param>>,
}

impl Params {
    /// Every parameter, in the order CPython lays them out in the frame.
    pub fn iter(&self) -> impl Iterator<Item = &Param> {
        self.posonly
            .iter()
            .chain(&self.args)
            .chain(&self.kwonly)
            .chain(self.vararg.as_deref())
            .chain(self.kwarg.as_deref())
    }
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub annotation: Option<Expr>,
    pub default: Option<Expr>,
    /// Covers the name and the annotation.
    pub span: Span,
}

impl PartialEq for Param {
    fn eq(&self, other: &Param) -> bool {
        self.name == other.name
            && self.annotation == other.annotation
            && self.default == other.default
    }
}

#[derive(Clone, Debug)]
pub struct ExceptHandler {
    /// `None` for a bare `except:`.
    pub typ: Option<Expr>,
    pub name: Option<String>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

impl PartialEq for ExceptHandler {
    fn eq(&self, other: &ExceptHandler) -> bool {
        self.typ == other.typ && self.name == other.name && self.body == other.body
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WithItem {
    pub context: Expr,
    pub target: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct Alias {
    /// May be dotted in `import a.b`.
    pub name: String,
    pub asname: Option<String>,
    pub span: Span,
}

impl PartialEq for Alias {
    fn eq(&self, other: &Alias) -> bool {
        self.name == other.name && self.asname == other.asname
    }
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
    height: u32,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Expr {
        let mut height = 0;
        kind.for_each_child(&mut |child| height = height.max(child.height));
        Expr {
            kind,
            span,
            height: height + 1,
        }
    }

    /// Levels of the tree below and including this node.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The identifier, if the expression is a plain name.
    pub fn as_name(&self) -> Option<&str> {
        match &self.kind {
            ExprKind::Name(name) => Some(name),
            _ => None,
        }
    }
}

impl PartialEq for Expr {
    fn eq(&self, other: &Expr) -> bool {
        self.kind == other.kind
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Constant(Constant),
    /// An f-string, possibly joined with adjacent plain strings. Literal parts are never empty and
    /// never adjacent.
    FString(Vec<FStringPart>),
    Name(String),
    Tuple(Vec<Expr>),
    List(Vec<Expr>),
    Set(Vec<Expr>),
    Dict(Vec<DictEntry>),
    ListComp {
        element: Box<Expr>,
        generators: Vec<Comprehension>,
    },
    SetComp {
        element: Box<Expr>,
        generators: Vec<Comprehension>,
    },
    DictComp {
        key: Box<Expr>,
        value: Box<Expr>,
        generators: Vec<Comprehension>,
    },
    GeneratorExp {
        element: Box<Expr>,
        generators: Vec<Comprehension>,
    },
    BinOp {
        left: Box<Expr>,
        op: BinOp,
        right: Box<Expr>,
    },
    UnaryOp {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    /// `a and b and c` is one node with three values.
    BoolOp {
        op: BoolOp,
        values: Vec<Expr>,
    },
    /// `a < b <= c` is `left` = a and `rest` = [(<, b), (<=, c)].
    Compare {
        left: Box<Expr>,
        rest: Vec<(CmpOp, Expr)>,
    },
    IfExp {
        test: Box<Expr>,
        body: Box<Expr>,
        orelse: Box<Expr>,
    },
    Lambda {
        params: Box<Params>,
        body: Box<Expr>,
    },
    /// `name := value`; `target` is always a `Name`.
    NamedExpr {
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Attribute {
        value: Box<Expr>,
        attr: String,
    },
    Subscript {
        value: Box<Expr>,
        index: Box<Expr>,
    },
    /// Only found as a subscript index or inside a tuple that is one.
    Slice {
        lower: Option<Box<Expr>>,
        upper: Option<Box<Expr>>,
        step: Option<Box<Expr>>,
    },
    Starred(Box<Expr>),
    /// Positional arguments (and `*x`) come first in evaluation order, then the keywords.
    Call {
        func: Box<Expr>,
        args: Vec<Expr>,
        keywords: Vec<Keyword>,
    },
    Await(Box<Expr>),
    Yield(Option<Box<Expr>>),
    YieldFrom(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Constant {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FStringPart {
    Literal(String),
    Field(Box<FStringField>),
}

/// `{value!conversion:format_spec}`. The `{x=}` form is expanded by the parser into a literal
/// followed by a field, as CPython does.
#[derive(Clone, Debug, PartialEq)]
pub struct FStringField {
    pub value: Expr,
    pub conversion: Option<Conversion>,
    pub format_spec: Option<Vec<FStringPart>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    Str,
    Repr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DictEntry {
    /// `None` for `**mapping`.
    pub key: Option<Expr>,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comprehension {
    pub target: Expr,
    pub iter: Expr,
    pub ifs: Vec<Expr>,
    pub is_async: bool,
}

#[derive(Clone, Debug)]
pub struct Keyword {
    /// `None` for `**kwargs`.
    pub name: Option<String>,
    pub value: Expr,
    pub span: Span,
}

impl PartialEq for Keyword {
    fn eq(&self, other: &Keyword) -> bool {
        self.name == other.name && self.value == other.value
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    MatMul,
    Div,
    FloorDiv,
    Mod,
    Pow,
    LShift,
    RShift,
    BitOr,
    BitXor,
    BitAnd,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::MatMul => "@",
            BinOp::Div => "/",
            BinOp::FloorDiv => "//",
            BinOp::Mod => "%",
            BinOp::Pow => "**",
            BinOp::LShift => "<<",
            BinOp::RShift => ">>",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::BitAnd => "&",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
    Pos,
    Invert,
}

impl UnaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnaryOp::Not => "not",
            UnaryOp::Neg => "-",
            UnaryOp::Pos => "+",
            UnaryOp::Invert => "~",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolOp {
    And,
    Or,
}

impl BoolOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BoolOp::And => "and",
            BoolOp::Or => "or",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    NotEq,
    Lt,
    LtE,
    Gt,
    GtE,
    Is,
    IsNot,
    In,
    NotIn,
}

impl CmpOp {
    pub fn symbol(self) -> &'static str {
        match self {
            CmpOp::Eq => "==",
            CmpOp::NotEq => "!=",
            CmpOp::Lt => "<",
            CmpOp::LtE => "<=",
            CmpOp::Gt => ">",
            CmpOp::GtE => ">=",
            CmpOp::Is => "is",
            CmpOp::IsNot => "is not",
            CmpOp::In => "in",
            CmpOp::NotIn => "not in",
        }
    }
}

fn visit_params<'a>(params: &'a Params, f: &mut dyn FnMut(&'a Expr)) {
    for param in params.iter() {
        param.annotation.iter().for_each(&mut *f);
        param.default.iter().for_each(&mut *f);
    }
}

fn visit_parts<'a>(parts: &'a [FStringPart], f: &mut dyn FnMut(&'a Expr)) {
    for part in parts {
        if let FStringPart::Field(field) = part {
            f(&field.value);
            if let Some(spec) = &field.format_spec {
                visit_parts(spec, f);
            }
        }
    }
}

fn visit_generators<'a>(generators: &'a [Comprehension], f: &mut dyn FnMut(&'a Expr)) {
    for generator in generators {
        f(&generator.target);
        f(&generator.iter);
        generator.ifs.iter().for_each(&mut *f);
    }
}

impl ExprKind {
    /// Calls `f` for every direct sub-expression.
    pub fn for_each_child<'a>(&'a self, f: &mut dyn FnMut(&'a Expr)) {
        match self {
            ExprKind::Constant(_) | ExprKind::Name(_) => {}
            ExprKind::FString(parts) => visit_parts(parts, f),
            ExprKind::Tuple(items) | ExprKind::List(items) | ExprKind::Set(items) => {
                items.iter().for_each(f);
            }
            ExprKind::Dict(entries) => {
                for entry in entries {
                    entry.key.iter().for_each(&mut *f);
                    f(&entry.value);
                }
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
            } => {
                f(element);
                visit_generators(generators, f);
            }
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => {
                f(key);
                f(value);
                visit_generators(generators, f);
            }
            ExprKind::BinOp { left, right, .. } => {
                f(left);
                f(right);
            }
            ExprKind::UnaryOp { operand, .. } => f(operand),
            ExprKind::BoolOp { values, .. } => values.iter().for_each(f),
            ExprKind::Compare { left, rest } => {
                f(left);
                rest.iter().for_each(|(_, e)| f(e));
            }
            ExprKind::IfExp { test, body, orelse } => {
                f(test);
                f(body);
                f(orelse);
            }
            ExprKind::Lambda { params, body } => {
                visit_params(params, f);
                f(body);
            }
            ExprKind::NamedExpr { target, value } => {
                f(target);
                f(value);
            }
            ExprKind::Attribute { value, .. } => f(value),
            ExprKind::Subscript { value, index } => {
                f(value);
                f(index);
            }
            ExprKind::Slice { lower, upper, step } => {
                for part in [lower, upper, step].into_iter().flatten() {
                    f(part);
                }
            }
            ExprKind::Starred(value) | ExprKind::Await(value) | ExprKind::YieldFrom(value) => {
                f(value);
            }
            ExprKind::Call {
                func,
                args,
                keywords,
            } => {
                f(func);
                args.iter().for_each(&mut *f);
                keywords.iter().for_each(|k| f(&k.value));
            }
            ExprKind::Yield(value) => {
                if let Some(value) = value {
                    f(value);
                }
            }
        }
    }
}

impl StmtKind {
    /// Calls `f` for every direct child statement and expression.
    pub fn for_each_child<'a>(&'a self, f: &mut dyn FnMut(Node<'a>)) {
        macro_rules! expr {
            ($($e:expr),*) => {{ $( f(Node::Expr($e)); )* }};
        }
        macro_rules! stmts {
            ($($s:expr),*) => {{ $( for s in $s { f(Node::Stmt(s)); } )* }};
        }
        match self {
            StmtKind::Expr(e) => expr!(e),
            StmtKind::Assign { targets, value } => {
                targets.iter().for_each(|t| expr!(t));
                expr!(value);
            }
            StmtKind::AugAssign { target, value, .. } => expr!(target, value),
            StmtKind::AnnAssign {
                target,
                annotation,
                value,
                ..
            } => {
                expr!(target, annotation);
                value.iter().for_each(|v| expr!(v));
            }
            StmtKind::Return(value) => value.iter().for_each(|v| expr!(v)),
            StmtKind::Delete(targets) => targets.iter().for_each(|t| expr!(t)),
            StmtKind::Pass
            | StmtKind::Break
            | StmtKind::Continue
            | StmtKind::Import(_)
            | StmtKind::ImportFrom { .. }
            | StmtKind::Global(_)
            | StmtKind::Nonlocal(_) => {}
            StmtKind::If { test, body, orelse } | StmtKind::While { test, body, orelse } => {
                expr!(test);
                stmts!(body, orelse);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                ..
            } => {
                expr!(target, iter);
                stmts!(body, orelse);
            }
            StmtKind::With { items, body, .. } => {
                for item in items {
                    expr!(&item.context);
                    item.target.iter().for_each(|t| expr!(t));
                }
                stmts!(body);
            }
            StmtKind::Raise { exc, cause } => {
                exc.iter().chain(cause).for_each(|e| expr!(e));
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                stmts!(body);
                for handler in handlers {
                    handler.typ.iter().for_each(|t| expr!(t));
                    stmts!(&handler.body);
                }
                stmts!(orelse, finalbody);
            }
            StmtKind::Assert { test, msg } => {
                expr!(test);
                msg.iter().for_each(|m| expr!(m));
            }
            StmtKind::FunctionDef(def) => {
                def.decorators.iter().for_each(|d| expr!(d));
                visit_params(&def.params, &mut |e| expr!(e));
                def.returns.iter().for_each(|r| expr!(r));
                stmts!(&def.body);
            }
            StmtKind::ClassDef(def) => {
                def.decorators.iter().for_each(|d| expr!(d));
                def.base.iter().for_each(|b| expr!(b));
                stmts!(&def.body);
            }
        }
    }
}
