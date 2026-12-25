//! Tern language: lexer, parser, compiler, VM and GC. No engine dependencies.
//!
//! The front end (lexer, parser, checks and formatter), the compiler, the virtual machine with
//! `import` and the part of the standard library of `docs/LANGUAGE.md` are implemented.
//! Asynchronous generators are not part of Tern (see `ROADMAP.md` and `docs/LANGUAGE.md`).
//!
//! ```
//! let source = "x = 1 + 2 * 3\n";
//! let module = tern_lang::parse(source, "example.tern").expect("valid program");
//! assert_eq!(tern_lang::format_module(&module), source);
//!
//! let errors = tern_lang::parse("x = (1 +\n", "broken.tern").unwrap_err();
//! assert!(errors[0].render("x = (1 +\n").contains("'(' was never closed"));
//!
//! let program = tern_lang::compile(&module).expect("it compiles");
//! let output = tern_lang::SharedBuffer::default();
//! let mut vm = tern_lang::Vm::new(Box::new(output.clone()));
//! vm.run(&program, "example.tern", source).expect("it runs");
//! assert_eq!(output.text(), "");
//! ```

pub mod ast;
mod bytecode;
mod check;
mod compile;
mod diagnostic;
mod dump;
mod fingerprint;
mod format;
mod lexer;
mod parser;
mod prompt;
mod stack;
mod token;
mod vm;

pub use ast::{
    Alias, BinOp, BoolOp, ClassDef, CmpOp, Comment, Comprehension, Constant, Conversion, DictEntry,
    ExceptHandler, Expr, ExprKind, FStringField, FStringPart, FunctionDef, Keyword, MAX_NESTING,
    Module, Node, Param, Params, Span, Stmt, StmtKind, UnaryOp, WithItem,
};
pub use bytecode::Program;
pub use compile::compile;
pub use diagnostic::{Diagnostic, DiagnosticKind};
pub use dump::dump_module;
pub use fingerprint::{Fingerprints, fingerprints};
pub use format::{FormatError, format_module, format_source};
pub use parser::parse;
pub use prompt::needs_more;
pub use vm::{
    Access, Args, AttributeHook, BindHook, ClassInfo, ClassSpec, Construct, EnvironmentHook,
    ErrorClass, ErrorFrame, ExcKind, FileHook, FunctionInfo, Globals, Handle, HostValue,
    InputReader, InterruptHook, MemoryStats, ModuleId, ModuleSpec, Native, NativeFn, ObjRef,
    Permission, PermissionHook, PropertySpec, PyError, RandomState, Resume, SCRIPT_STACK_SIZE,
    ScriptError, SharedBuffer, TraceEntry, Value, Vm, VmResult, WeakHandle, stdlib_modules,
};
