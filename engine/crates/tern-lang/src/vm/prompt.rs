//! What an interactive prompt needs: running one more piece of code in a module that is already
//! loaded, and the names that complete a line.

use std::rc::Rc;

use crate::ast;
use crate::bytecode::Program;
use crate::diagnostic::Diagnostic;

use super::error::VmResult;
use super::object::Object;
use super::stdlib;
use super::value::Value;
use super::{ModuleId, SourceFile, Vm};

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

impl Vm {
    /// Compiles one entry of a prompt as more code of a module: its names are those the module
    /// already has, and its expression statements show their value.
    pub fn compile_entry(
        &self,
        module: ModuleId,
        entry: &ast::Module,
    ) -> Result<Program, Box<Diagnostic>> {
        let data = &self.modules[self.module_index(module) as usize];
        let globals = data.names.iter().map(|n| n.to_string()).collect();
        crate::compile::compile_in(entry, globals, true)
    }

    /// Runs what [`Vm::compile_entry`] made of this module, with nothing compiled for it in
    /// between. The error carries what an uncaught one prints.
    pub fn run_entry(
        &mut self,
        module: ModuleId,
        program: &Program,
        filename: &str,
        source: &str,
    ) -> VmResult<()> {
        let index = self.module_index(module);
        let source = Rc::new(SourceFile::new(filename, source));
        let code = self.load(&program.code, &source, false);
        for name in &program.globals {
            self.global_slot(index, name);
        }
        self.modules[index as usize].code = code;
        self.begin_operation();
        let result = self.restoring(|vm| {
            vm.run_module(index).map_err(|mut e| {
                vm.write_report(&mut e);
                e
            })
        });
        let flushed = self.flush();
        result?;
        flushed
    }

    /// The names that complete the end of `line`: how many bytes of it they take the place of, and
    /// the names, sorted. It runs no code of the script.
    pub fn completions(&mut self, module: ModuleId, line: &str) -> (usize, Vec<String>) {
        let index = self.module_index(module);
        let start = line
            .rfind(|c: char| !(c == '_' || c == '.' || unicode_ident::is_xid_continue(c)))
            .map_or(0, |at| {
                at + line[at..].chars().next().map_or(1, char::len_utf8)
            });
        let word = &line[start..];
        let before = line[..start].trim_start();
        let importing = before == "import " || before == "from ";
        if let Some((path, prefix)) = word.rsplit_once('.') {
            let names = self.member_names(index, path);
            return (prefix.len(), filtered(names, prefix));
        }
        if importing {
            let mut names: Vec<String> = stdlib::names().map(str::to_string).collect();
            names.extend(self.native_modules.iter().map(|(n, _)| n.to_string()));
            for folder in self.import_roots.iter().chain(&self.packages_root) {
                let folder = if folder.as_os_str().is_empty() {
                    std::path::Path::new(".")
                } else {
                    folder
                };
                let Ok(entries) = std::fs::read_dir(folder) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    let is_module = path.extension().is_some_and(|e| e == "tern")
                        || path.join("__init__.tern").is_file();
                    if is_module && let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                        names.push(name.to_string());
                    }
                }
            }
            return (word.len(), filtered(names, word));
        }
        if word.is_empty() {
            return (0, Vec::new());
        }
        let data = &self.modules[index as usize];
        let mut names: Vec<String> = data
            .names
            .iter()
            .zip(&data.values)
            .filter(|(_, value)| !value.is_undefined())
            .map(|(name, _)| name.to_string())
            .collect();
        names.extend(self.builtin_names().iter().map(|n| n.to_string()));
        names.extend(KEYWORDS.iter().map(|k| k.to_string()));
        (word.len(), filtered(names, word))
    }

    /// The attributes of what a dotted path of names leads to.
    fn member_names(&mut self, module: u32, path: &str) -> Vec<String> {
        let mut parts = path.split('.');
        let first = parts.next().unwrap_or_default();
        let found = self
            .module_global(module, first)
            .or_else(|| self.builtins.get(first).copied());
        let Some(mut value) = found else {
            return Vec::new();
        };
        for part in parts {
            match self.plain_attribute(value, part) {
                Some(next) => value = next,
                None => return Vec::new(),
            }
        }
        self.attribute_names(value)
            .iter()
            .map(|n| n.to_string())
            .collect()
    }

    /// An attribute that reading takes no code: a global of a module, or what is stored in an
    /// object or a class.
    fn plain_attribute(&mut self, object: Value, name: &str) -> Option<Value> {
        if let Some(Object::Module(data)) = self.heap.object(object)
            && let Some(index) = data.script
        {
            return self.module_global(index, name);
        }
        let symbol = self.symbols.lookup(name)?;
        match self.heap.object(object) {
            Some(Object::Module(data)) => data.attrs.get(symbol),
            Some(Object::Instance(instance)) => instance
                .attrs
                .get(symbol)
                .or_else(|| self.class_lookup(instance.class, symbol)),
            Some(Object::Class(_)) => match object {
                Value::Obj(r) => self.class_lookup(r, symbol),
                _ => None,
            },
            _ => None,
        }
    }
}

/// The names that start with what was typed, each once. Those that start with an underscore only
/// show when one was typed.
fn filtered(mut names: Vec<String>, prefix: &str) -> Vec<String> {
    names.retain(|n| n.starts_with(prefix) && (prefix.starts_with('_') || !n.starts_with('_')));
    names.sort();
    names.dedup();
    names
}
