//! The bytecode the compiler produces and the VM runs. `OPCODES.md` describes every instruction.
//!
//! Everything here is plain data (no heap handles), so compiled code can move between threads. The VM
//! turns the constants into heap objects when it loads a program.

use crate::ast::{BinOp, CmpOp, Span, UnaryOp};

/// One instruction. Operands are indexes into the tables of its [`CodeObject`], counts or targets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Instr {
    LoadConst(u32),
    LoadNone,
    LoadTrue,
    LoadFalse,

    LoadFast(u32),
    StoreFast(u32),
    DeleteFast(u32),
    LoadDeref(u32),
    StoreDeref(u32),
    DeleteDeref(u32),
    LoadClosure(u32),
    LoadGlobal(u32),
    StoreGlobal(u32),
    DeleteGlobal(u32),
    /// Imports a module and pushes it: `names[name]`, with `level` leading dots. With `top`,
    /// what is pushed is the first package of a dotted name, which `import a.b` binds.
    ImportName {
        name: u32,
        level: u16,
        top: bool,
    },
    /// `[module] -> [module, module.names[i]]`, or the submodule of that name.
    ImportFrom(u32),
    /// Shows the value of an expression statement typed at the prompt, and keeps it in `_`.
    PrintExpr,

    /// The names of a class body. The operand is the global slot of the name: the name is looked
    /// up in the namespace of the class first, then among the globals and the built-ins.
    LoadName(u32),
    StoreName(u32),
    DeleteName(u32),
    /// Like `LoadName`, for a name that an enclosing function has: the operand is its cell.
    LoadClassDeref(u32),

    LoadAttr(u32),
    StoreAttr(u32),
    DeleteAttr(u32),
    LoadMethod(u32),

    PopTop,
    Dup,
    DupTwo,
    Swap,
    RotThree,

    Unary(UnaryOp),
    Binary(BinOp),
    Inplace(BinOp),
    Compare(CmpOp),

    Jump(u32),
    PopJumpIfFalse(u32),
    PopJumpIfTrue(u32),
    JumpIfFalseOrPop(u32),
    JumpIfTrueOrPop(u32),

    GetIter,
    ForIter(u32),

    BuildTuple(u32),
    BuildList(u32),
    BuildSet(u32),
    BuildMap(u32),
    ListAppend(u32),
    SetAdd(u32),
    MapAdd(u32),
    ListExtend(u32),
    SetUpdate(u32),
    MapMerge(u32),
    ListToTuple,

    Subscr,
    StoreSubscr,
    DeleteSubscr,
    BuildSlice,

    Unpack(u32),
    UnpackEx {
        before: u16,
        after: u16,
    },

    FormatValue {
        conversion: u8,
        has_spec: bool,
    },
    BuildString(u32),

    MakeFunction(u32),
    /// Turns what a class body left into the class. `name` indexes the names of the code.
    MakeClass {
        name: u32,
        has_base: bool,
    },
    /// `super()` with no arguments: the slots of the `__class__` cell and of the first parameter,
    /// or [`NO_SLOT`].
    LoadSuper {
        class_slot: u16,
        self_slot: u16,
    },
    Call(u32),
    CallKw {
        argc: u16,
        names: u16,
    },
    CallEx,
    CallMethod(u32),
    CallMethodKw {
        argc: u16,
        names: u16,
    },
    Return,

    AssertFail {
        has_message: bool,
    },

    /// Starts handling the exception on top: it becomes the current one, and the previous current
    /// one is kept below it.
    PushExcInfo,
    /// Replaces the type on top with whether it catches the exception below it.
    CheckExcMatch,
    /// Restores the current exception that `PushExcInfo` kept.
    PopExcept,
    /// The `raise` statement, with the exception and the cause, or fewer, on the stack.
    Raise(u8),
    /// Raises again the exception on top: the frame is already in its traceback.
    Reraise,

    /// Enters the context manager on top: it becomes its `__exit__` and, above it, what
    /// `__enter__` returned.
    BeforeWith,
    /// Calls the `__exit__` that is two places below the exception on top, with the exception, and
    /// pushes what it returns.
    WithExceptStart,

    /// Suspends the generator with the value on top. Resuming it pushes the value sent.
    YieldValue,
    /// One turn of `yield from`: passes the value on top to the receiver below it, which takes its
    /// place with what comes out. When the receiver is done, its result replaces both and the
    /// instruction at the operand is next.
    Send(u32),
    /// Like `YieldValue` inside `yield from`; the operand is where the expression ends.
    YieldDelegate(u32),
    /// Makes what `yield from` was given into its receiver.
    GetYieldFromIter,
    /// Makes what is awaited into the receiver of the loop that `await` is.
    GetAwaitable(Awaited),
    /// `BeforeWith` with `__aenter__` and `__aexit__`: what entering returned is to be awaited.
    BeforeAsyncWith,
    /// Replaces the value on top with what its `__aiter__` gives.
    GetAIter,
    /// Pushes what `__anext__` of the asynchronous iterator on top gives, to be awaited.
    GetANext,
    /// Handles what awaiting it raised: `StopAsyncIteration` ends the loop.
    EndAsyncFor,
}

/// Where what is awaited comes from, for the message when it cannot be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Awaited {
    /// An `await` expression.
    Expression,
    AEnter,
    AExit,
    ANext,
}

/// What a call of a function gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Suspends {
    /// The result of running its code.
    #[default]
    Never,
    /// A generator: a function with `yield`, or a generator expression.
    Generator,
    /// A coroutine: an `async def` function, or a comprehension that awaits.
    Coroutine,
}

/// The slot that `LoadSuper` names when the function has none.
pub const NO_SLOT: u16 = u16::MAX;

/// A compile-time constant.
#[derive(Clone, Debug, PartialEq)]
pub enum Const {
    Int(i64),
    Float(f64),
    Str(String),
}

/// How a function takes its arguments. The first locals of its code are the parameters, in this order:
/// positional-only, positional-or-keyword, keyword-only, `*args`, `**kwargs`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signature {
    pub posonly: u32,
    /// Positional-or-keyword parameters, without the positional-only ones.
    pub args: u32,
    pub kwonly: u32,
    pub vararg: bool,
    pub kwarg: bool,
    /// Positional parameters with a default (always the last ones).
    pub defaults: u32,
    /// One entry per keyword-only parameter: whether it has a default.
    pub kwonly_defaults: Vec<bool>,
}

impl Signature {
    pub fn positional(&self) -> u32 {
        self.posonly + self.args
    }

    pub fn params(&self) -> u32 {
        self.positional() + self.kwonly + u32::from(self.vararg) + u32::from(self.kwarg)
    }

    /// True when a call with the right number of positional arguments needs no binding work.
    pub fn is_simple(&self) -> bool {
        self.kwonly == 0 && !self.vararg && !self.kwarg
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeKind {
    Module,
    Function,
    Lambda,
    /// A list, set or dict comprehension. It is a function of its own, hidden from tracebacks.
    Comprehension,
    /// The body of a class statement: a function that fills the namespace of the class.
    Class,
    GeneratorExpression,
}

/// An entry of the exception table: an error raised by an instruction in `start..end` cuts the value
/// stack of the frame to `depth` values, pushes the exception and jumps to `target`. An entry comes
/// before the ones that enclose it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub target: u32,
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeObject {
    pub name: String,
    /// Dotted name used in messages: `outer.<locals>.inner`.
    pub qualname: String,
    /// The docstring, without its indentation; CPython's `__doc__`.
    pub doc: Option<String>,
    pub kind: CodeKind,
    /// Whether calling it gives an object that runs the code bit by bit.
    pub suspends: Suspends,
    pub instrs: Vec<Instr>,
    /// Source position of each instruction.
    pub spans: Vec<Span>,
    pub consts: Vec<Const>,
    /// Names of attributes and methods.
    pub names: Vec<String>,
    /// Keyword names of the calls that pass keyword arguments.
    pub kwnames: Vec<Vec<String>>,
    pub children: Vec<CodeObject>,
    pub signature: Signature,
    /// Names of the frame slots: parameters, other locals, then the free variables.
    pub slot_names: Vec<String>,
    /// How many of the last slots are free variables, filled from the closure.
    pub free: u32,
    /// Free slots of a comprehension whose variable is a local of the function it is part of. Unset,
    /// they raise `UnboundLocalError` and not `NameError`, as in CPython, which inlines comprehensions.
    pub outer_locals: Vec<u32>,
    /// Slots that hold a cell because an inner function uses the variable.
    pub cells: Vec<u32>,
    pub handlers: Vec<Handler>,
}

/// A compiled module.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub code: CodeObject,
    /// Names of the global variables; `LoadGlobal` and friends index into it.
    pub globals: Vec<String>,
}
