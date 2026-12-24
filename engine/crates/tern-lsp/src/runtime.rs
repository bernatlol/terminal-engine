//! The names that the modules of the standard library and the built-in types have, asked of a
//! machine that imports them. Nothing of the user's runs.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use tern_lang::{SharedBuffer, Vm};

fn ask(path: &str) -> Vec<String> {
    let first = path.split('.').next().unwrap_or(path);
    let source = match tern_lang::stdlib_modules().any(|m| m == first) {
        true => format!("import {first}\n"),
        false => String::new(),
    };
    let mut vm = Vm::new(Box::new(SharedBuffer::default()));
    let Ok(parsed) = tern_lang::parse(&source, "names.tern") else {
        return Vec::new();
    };
    let Ok(program) = tern_lang::compile(&parsed) else {
        return Vec::new();
    };
    let module = vm.load_module(&program, "__main__", "names.tern", &source);
    if vm.execute(module).is_err() {
        return Vec::new();
    }
    let (_, mut names) = vm.completions(module, &format!("{path}."));
    names.retain(|name| !name.starts_with('_'));
    names
}

/// What can follow `path.`, where the path is `math`, `os.path` or a built-in type such as `str`.
pub(crate) fn members(path: &str) -> Vec<String> {
    static KNOWN: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    let mut known = KNOWN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    known
        .entry(path.to_string())
        .or_insert_with(|| ask(path))
        .clone()
}
