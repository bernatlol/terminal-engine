//! The compiler: scope resolution ([`symbols`]) and code generation ([`codegen`]).

mod codegen;
mod symbols;

use std::borrow::Cow;

use crate::ast::{Module, Span};
use crate::bytecode::Program;
use crate::diagnostic::{Diagnostic, DiagnosticKind};

/// Compiles a parsed module. The errors are those CPython reports when compiling (`global` and
/// `nonlocal`), plus the constructs this version does not support yet.
pub fn compile(module: &Module) -> Result<Program, Box<Diagnostic>> {
    // The compiler walks the tree recursively, up to `MAX_NESTING` levels.
    crate::stack::run(|| compile_here(module, vec!["__name__".to_string()], false))
}

/// Compiles more code of a module that already has these global names, which keep their places.
/// With `interactive`, the expression statements of the top level show their value.
pub(crate) fn compile_in(
    module: &Module,
    globals: Vec<String>,
    interactive: bool,
) -> Result<Program, Box<Diagnostic>> {
    crate::stack::run(|| compile_here(module, globals.clone(), interactive))
}

fn compile_here(
    module: &Module,
    globals: Vec<String>,
    interactive: bool,
) -> Result<Program, Box<Diagnostic>> {
    let diagnostic = |kind: DiagnosticKind, message: String, span: Span| {
        Box::new(Diagnostic::new(
            kind,
            message,
            &module.filename,
            &module.source,
            span,
        ))
    };
    let table = symbols::SymbolTable::build(module)
        .map_err(|e| diagnostic(DiagnosticKind::SyntaxError, e.message, e.span))?;
    debug_assert!(table.module().kind == symbols::ScopeKind::Module);
    let globals = codegen::Globals::new(globals);
    let mut compiler = codegen::Compiler::new(&table, globals, &module.source);
    compiler.interactive = interactive;
    let code = compiler
        .module(module)
        .map_err(|e| diagnostic(e.kind, e.message, e.span))?;
    Ok(Program {
        code,
        globals: compiler.globals.names,
    })
}

/// Private names: inside `class C`, `__x` stands for `_C__x`, as in Python. `class` is the name of
/// the innermost class around the code, if any.
fn mangle<'a>(name: &'a str, class: Option<&str>) -> Cow<'a, str> {
    if let Some(class) = class
        && name.starts_with("__")
        && !name.ends_with("__")
        && !name.contains('.')
    {
        let class = class.trim_start_matches('_');
        if !class.is_empty() {
            return format!("_{class}{name}").into();
        }
    }
    name.into()
}
