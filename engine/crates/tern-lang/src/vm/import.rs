//! `import`: finding a module (the files of the program, the standard library, the native modules
//! of the host), running it once and keeping it in `sys.modules`.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::class::Attrs;
use super::error::{ExcKind, PyError, TraceEntry, VmResult, error};
use super::object::{Module, Object};
use super::stdlib::{self, StdModule};
use super::value::Value;
use super::{ModuleData, SourceFile, Vm};

/// The modules of the standard library that CPython builds into itself, which no file of the
/// program can take the place of.
const COMPILED_IN: &[&str] = &["sys", "math", "time", "itertools", "__future__"];

/// A file that holds a module.
struct SourceModule {
    path: PathBuf,
    /// The folder of a package.
    package: Option<PathBuf>,
}

/// Whether the folder has a file or folder with exactly this name, capital letters included: a
/// script that works on a system that ignores them must work on the others.
fn has_entry(folder: &Path, name: &str) -> bool {
    // The names of a packed game are looked up exactly.
    if te_pak::is_packed(folder.join(name)) {
        return true;
    }
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    std::fs::read_dir(folder)
        .is_ok_and(|mut entries| entries.any(|e| e.is_ok_and(|e| e.file_name() == name)))
}

/// The module `name` in a folder: the package of that name, else the file.
fn module_file(folder: &Path, name: &str) -> Option<SourceModule> {
    let package = folder.join(name);
    let init = package.join("__init__.tern");
    if te_pak::code_is_file(&init) && has_entry(folder, name) {
        return Some(SourceModule {
            path: init,
            package: Some(package),
        });
    }
    let file = format!("{name}.tern");
    let path = folder.join(&file);
    (te_pak::code_is_file(&path) && has_entry(folder, &file)).then_some(SourceModule {
        path,
        package: None,
    })
}

impl Vm {
    /// Sets where the files that scripts import are looked for: the folder of the script and the
    /// folder of the project, before the standard library, and the `packages` folder of the
    /// project, after it and after the native modules, so that code added to a project never takes
    /// the place of a module that was there. Without this a script can only import the standard
    /// library and the native modules. An empty path is the current folder.
    pub fn set_import_roots(&mut self, script: Option<&Path>, project: Option<&Path>) {
        self.import_roots.clear();
        for folder in [script, project].into_iter().flatten() {
            if !self.import_roots.iter().any(|known| known == folder) {
                self.import_roots.push(folder.to_path_buf());
            }
        }
        self.packages_root = project.map(|p| p.join("packages"));
    }

    /// The module of this full name in `sys.modules`.
    pub(super) fn loaded_module(&mut self, name: &str) -> Option<Value> {
        let key = self.intern(name);
        // The keys of `sys.modules` are strings unless a script puts something else there.
        self.dict_get(self.sys_modules, key).ok().flatten()
    }

    pub(super) fn register_loaded(&mut self, name: &str, module: Value) {
        let key = self.intern(name);
        // A string key cannot fail to hash.
        let _ = self.dict_set(self.sys_modules, key, module);
    }

    fn unregister(&mut self, name: &str) {
        let key = self.intern(name);
        let _ = self.dict_remove(self.sys_modules, key);
    }

    /// The text of a global of a module, if it is a string.
    pub(super) fn module_text(&self, module: u32, name: &str) -> Option<Rc<str>> {
        let data = &self.modules[module as usize];
        let &slot = data.index.get(name)?;
        self.heap
            .as_str(data.values[slot as usize])
            .map(|t| t.into_rc())
    }

    /// The `__name__` of a module value.
    pub(super) fn module_name(&mut self, module: Value) -> Rc<str> {
        match self.heap.object(module) {
            Some(Object::Module(data)) => data.name.clone(),
            _ => "?".into(),
        }
    }

    /// The `ImportError` or `ModuleNotFoundError` with its `name` and `path`.
    pub(super) fn import_error(
        &mut self,
        kind: ExcKind,
        message: String,
        name: Option<&str>,
        path: Option<&str>,
    ) -> Box<PyError> {
        let mut e = error(kind, message);
        let value = self.materialize(&mut e);
        for (attribute, text) in [("name", name), ("path", path)] {
            if let Some(text) = text {
                let text = self.string(text);
                self.set_instance_attribute(value, attribute, text);
            }
        }
        e
    }

    fn not_found(&mut self, name: &str, why: &str) -> Box<PyError> {
        let message = format!("No module named '{name}'{why}");
        self.import_error(ExcKind::ModuleNotFoundError, message, Some(name), None)
    }

    /// What the `ImportName` instruction pushes, in code of the module `from`.
    pub(super) fn import_statement(
        &mut self,
        from: u32,
        name: &str,
        level: u16,
        top: bool,
    ) -> VmResult<Value> {
        // What the standard library imports is the standard library, whatever the program calls
        // its own files.
        let data = &self.modules[from as usize];
        if data.code.hidden
            && level == 0
            && let Some(standard) = stdlib::find(name)
            && self.is_shadowed(name)
        {
            return self.standard_apart(standard);
        }
        if level == 0 {
            let module = self.import_module(name)?;
            return match name.split_once('.') {
                // `import a.b` binds `a`.
                Some((first, _)) if top => match self.loaded_module(first) {
                    Some(package) => Ok(package),
                    None => Err(self.not_found(first, "")),
                },
                _ => Ok(module),
            };
        }
        let package = self.module_text(from, "__package__").unwrap_or_default();
        if package.is_empty() {
            return Err(self.import_error(
                ExcKind::ImportError,
                "attempted relative import with no known parent package".into(),
                None,
                None,
            ));
        }
        let parts: Vec<&str> = package.split('.').collect();
        let up = usize::from(level) - 1;
        if up >= parts.len() {
            return Err(self.import_error(
                ExcKind::ImportError,
                "attempted relative import beyond top-level package".into(),
                None,
                None,
            ));
        }
        let mut full = parts[..parts.len() - up].join(".");
        if !name.is_empty() {
            full.push('.');
            full.push_str(name);
        }
        self.import_module(&full)
    }

    /// Whether a file of the program has the name of this module of the standard library.
    fn is_shadowed(&self, name: &str) -> bool {
        !COMPILED_IN.contains(&name)
            && self
                .import_roots
                .iter()
                .any(|folder| module_file(folder, name).is_some())
    }

    /// The module of the standard library for the library itself, when the program has a module
    /// of the same name: it is kept apart from `sys.modules`, which is the program's.
    fn standard_apart(&mut self, standard: &'static StdModule) -> VmResult<Value> {
        if let Some(&(_, module)) = self.apart.iter().find(|(name, _)| *name == standard.name) {
            return Ok(module);
        }
        let theirs = self.loaded_module(standard.name);
        // Out of `sys.modules` while the other one is made, it still has to be kept.
        let roots = self.roots.len();
        self.roots.extend(theirs);
        self.unregister(standard.name);
        let made = self.load_standard(standard);
        if let Ok(module) = made {
            self.apart.push((standard.name, module));
        }
        match theirs {
            Some(theirs) => self.register_loaded(standard.name, theirs),
            None => self.unregister(standard.name),
        }
        self.roots.truncate(roots);
        made
    }

    /// The module of the standard library, as the library sees it: imported if it was not.
    pub(super) fn library_module(&mut self, standard: &'static StdModule) -> VmResult<Value> {
        match self.is_shadowed(standard.name) {
            true => self.standard_apart(standard),
            false => self.import_module(standard.name),
        }
    }

    /// Imports a module by its full name, and the packages it is in.
    pub(super) fn import_module(&mut self, name: &str) -> VmResult<Value> {
        if let Some(module) = self.loaded_module(name) {
            if matches!(module, Value::None) {
                let message = format!("import of {name} halted; None in sys.modules");
                return Err(self.import_error(
                    ExcKind::ModuleNotFoundError,
                    message,
                    Some(name),
                    None,
                ));
            }
            return Ok(module);
        }
        let Some((parent_name, last)) = name.rsplit_once('.') else {
            return self.find_and_load(name, name, None);
        };
        let parent = self.import_module(parent_name)?;
        // The package may have imported it.
        if let Some(module) = self.loaded_module(name) {
            return Ok(module);
        }
        let roots = self.root_all(&[parent]);
        let module = self.find_and_load(name, last, Some((parent, parent_name)));
        let result = module.and_then(|module| {
            self.roots.push(module);
            self.generic_set_attribute(parent, last, module)?;
            Ok(module)
        });
        self.roots.truncate(roots);
        result
    }

    /// The folder of a package that was loaded from a file, whatever its `__path__` now says and
    /// whatever object a script put in its place in `sys.modules`.
    fn package_folder(&self, package: Value) -> Option<PathBuf> {
        match self.heap.object(package) {
            Some(Object::Module(module)) => self.modules[module.script? as usize].package.clone(),
            _ => None,
        }
    }

    fn find_and_load(
        &mut self,
        name: &str,
        last: &str,
        parent: Option<(Value, &str)>,
    ) -> VmResult<Value> {
        match parent {
            None => {
                if COMPILED_IN.contains(&name)
                    && let Some(module) = stdlib::find(name)
                {
                    return self.load_standard(module);
                }
                let found = self
                    .import_roots
                    .iter()
                    .find_map(|folder| module_file(folder, name));
                if let Some(file) = found {
                    return self.load_source(name, &file);
                }
                if let Some(module) = stdlib::find(name) {
                    return self.load_standard(module);
                }
                if let Some(module) = self.native_module(name) {
                    self.register_loaded(name, module);
                    return Ok(module);
                }
                let packages = self.packages_root.as_deref();
                if let Some(file) = packages.and_then(|folder| module_file(folder, name)) {
                    return self.load_source(name, &file);
                }
                Err(self.not_found(name, ""))
            }
            Some((package, parent_name)) => {
                let folder = self.package_folder(package);
                if let Some(file) = folder.as_ref().and_then(|f| module_file(f, last)) {
                    return self.load_source(name, &file);
                }
                if let Some(module) = stdlib::find(name) {
                    return self.load_standard(module);
                }
                // A submodule of a native module: registered under its full name, or set as an
                // attribute of its parent.
                let native = self.native_module(name).or_else(|| {
                    let value = self.get_attribute(package, last).ok()?;
                    let is_module = matches!(
                        self.heap.object(value),
                        Some(Object::Module(m)) if m.script.is_none()
                    );
                    is_module.then_some(value)
                });
                if let Some(module) = native {
                    self.register_loaded(name, module);
                    return Ok(module);
                }
                let is_package = folder.is_some() || self.native_module(parent_name).is_some();
                let why = if is_package {
                    String::new()
                } else {
                    format!("; '{parent_name}' is not a package")
                };
                Err(self.not_found(name, &why))
            }
        }
    }

    fn native_module(&self, name: &str) -> Option<Value> {
        self.native_modules
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .map(|&(_, module)| module)
    }

    /// Reads, compiles and runs a file of the program.
    fn load_source(&mut self, name: &str, file: &SourceModule) -> VmResult<Value> {
        let shown = file.path.display().to_string();
        // A module that the script has just written is read whole.
        self.flush_written_files();
        let source = match te_pak::code_read(&file.path) {
            Ok(bytes) => String::from_utf8(bytes).map_err(|_| {
                error(
                    ExcKind::SyntaxError,
                    format!("(unicode error) '{shown}' is not valid UTF-8"),
                )
            })?,
            Err(e) => {
                let message = format!("cannot read '{shown}': {e}");
                return Err(self.import_error(
                    ExcKind::ImportError,
                    message,
                    Some(name),
                    Some(&shown),
                ));
            }
        };
        self.check_memory(source.len())?;
        let program = crate::parser::parse(&source, &shown)
            .map_err(|errors| Box::new(errors[0].clone()))
            .and_then(|module| crate::compile::compile(&module));
        let program = match program {
            Ok(program) => program,
            Err(diagnostic) => return Err(syntax_error(&diagnostic, &shown, &source)),
        };
        let package = match &file.package {
            Some(_) => name,
            None => name.rsplit_once('.').map_or("", |(parent, _)| parent),
        };
        let module = self.load_module_data(&program, name, &shown, &source, false);
        let index = self.module_index(module);
        let value = self.string(shown.as_str());
        self.set_module_global(index, "__file__", value);
        let value = self.string(package);
        self.set_module_global(index, "__package__", value);
        if let Some(folder) = &file.package {
            self.modules[index as usize].package = Some(folder.clone());
            let folder = self.string(folder.display().to_string());
            let path = self.list(vec![folder]);
            self.set_module_global(index, "__path__", path);
        }
        self.run_import(name, index)
    }

    /// Runs the body of a module that is being imported: it is in `sys.modules` while it runs, and
    /// leaves it if it fails.
    fn run_import(&mut self, name: &str, index: u32) -> VmResult<Value> {
        let module = self.modules[index as usize].object;
        // The body may take itself out of `sys.modules`.
        let roots = self.root_all(&[module]);
        self.register_loaded(name, module);
        self.modules[index as usize].initializing = true;
        let result = self.run_module(index);
        self.modules[index as usize].initializing = false;
        self.roots.truncate(roots);
        if let Err(e) = result {
            self.unregister(name);
            return Err(e);
        }
        // What the module left there is what is imported.
        Ok(self.loaded_module(name).unwrap_or(module))
    }

    /// Makes a module of the standard library.
    fn load_standard(&mut self, standard: &'static StdModule) -> VmResult<Value> {
        let roots = self.roots.len();
        let attributes = (standard.setup)(self);
        self.roots
            .extend(attributes.iter().map(|&(_, value)| value));
        let result = match standard.source {
            None => {
                let mut attrs = Attrs::default();
                let name = self.intern(standard.name);
                attrs.set(self.symbols.intern("__name__"), name);
                for &(attribute, value) in &attributes {
                    attrs.set(self.symbols.intern(attribute), value);
                }
                let module = self.heap.value(Object::Module(Box::new(Module {
                    name: standard.name.into(),
                    attrs,
                    computed: &[],
                    script: None,
                })));
                self.register_loaded(standard.name, module);
                Ok(module)
            }
            Some(source) => {
                let filename = format!("<frozen {}>", standard.name);
                let program = crate::parser::parse(source, &filename)
                    .map_err(|errors| Box::new(errors[0].clone()))
                    .and_then(|module| crate::compile::compile(&module))
                    .unwrap_or_else(|e| panic!("the standard library does not compile: {e}"));
                let module =
                    self.load_module_data(&program, standard.name, &filename, source, true);
                let index = self.module_index(module);
                for &(attribute, value) in &attributes {
                    self.set_module_global(index, attribute, value);
                }
                self.run_import(standard.name, index)
            }
        };
        self.roots.truncate(roots);
        let module = result?;
        self.roots.push(module);
        let finished = (standard.finish)(self, module);
        self.roots.truncate(roots);
        finished?;
        Ok(module)
    }

    /// `from module import name`.
    pub(super) fn import_from(&mut self, module: Value, name: &str) -> VmResult<Value> {
        match self.get_attribute(module, name) {
            Err(e) if e.kind.is_a(ExcKind::AttributeError) => {}
            result => return result,
        }
        let of = self.module_name(module);
        let full = format!("{of}.{name}");
        if let Some(found) = self.loaded_module(&full) {
            return Ok(found);
        }
        if self.package_folder(module).is_some() {
            match self.import_module(&full) {
                Ok(submodule) => return Ok(submodule),
                Err(e) if e.kind == ExcKind::ModuleNotFoundError && missing_is(self, &e, &full) => {
                }
                Err(e) => return Err(e),
            }
        }
        let (file, initializing) = match self.heap.object(module) {
            Some(Object::Module(data)) => match data.script {
                Some(index) => (
                    self.module_text(index, "__file__"),
                    self.modules[index as usize].initializing,
                ),
                None => (None, false),
            },
            _ => (None, false),
        };
        let shown = file.as_deref().unwrap_or("unknown location");
        let message = if initializing {
            format!(
                "cannot import name '{name}' from partially initialized module '{of}' \
                 (most likely due to a circular import) ({shown})"
            )
        } else {
            format!("cannot import name '{name}' from '{of}' ({shown})")
        };
        let mut e = self.import_error(ExcKind::ImportError, message, Some(&of), file.as_deref());
        let value = self.materialize(&mut e);
        let name_from = self.string(name);
        self.set_instance_attribute(value, "name_from", name_from);
        Err(e)
    }

    // ----- Data of modules -----

    /// Makes the data and the object of a module of compiled code, without running it.
    pub(super) fn load_module_data(
        &mut self,
        program: &crate::bytecode::Program,
        name: &str,
        filename: &str,
        source: &str,
        hidden: bool,
    ) -> super::ModuleId {
        // What the code takes is not an object: it is counted so that a script that makes many
        // modules, as one that declares dataclasses in a loop does, collects them in time.
        self.heap.grew(source.len() * 8);
        let source = Rc::new(SourceFile::new(filename, source));
        let code = self.load(&program.code, &source, hidden);
        let free = self.free_modules.pop();
        let index = free.unwrap_or(self.modules.len() as u32);
        let object = self.heap.value(Object::Module(Box::new(Module {
            name: name.into(),
            attrs: Attrs::default(),
            computed: &[],
            script: Some(index),
        })));
        let doc = code.doc;
        let data = ModuleData {
            names: Vec::new(),
            values: Vec::new(),
            fallback: Vec::new(),
            index: Default::default(),
            code,
            object,
            initializing: false,
            package: None,
            pinned: false,
        };
        match free {
            Some(at) => self.modules[at as usize] = data,
            None => self.modules.push(data),
        }
        for global in &program.globals {
            self.global_slot(index, global);
        }
        let name = self.intern(name);
        self.set_module_global(index, "__name__", name);
        self.set_module_global(index, "__doc__", doc);
        self.module_id(index)
    }

    /// The place of a global of a module, made when it has none.
    pub(super) fn global_slot(&mut self, module: u32, name: &str) -> u32 {
        if let Some(&slot) = self.modules[module as usize].index.get(name) {
            return slot;
        }
        let fallback = self.builtins.get(name).copied().unwrap_or_default();
        let data = &mut self.modules[module as usize];
        let slot = data.names.len() as u32;
        let name: Rc<str> = name.into();
        data.names.push(name.clone());
        data.values.push(Value::Undefined);
        data.fallback.push(fallback);
        data.index.insert(name, slot);
        slot
    }

    pub(super) fn set_module_global(&mut self, module: u32, name: &str, value: Value) {
        let slot = self.global_slot(module, name);
        self.modules[module as usize].values[slot as usize] = value;
    }

    /// The value of a global of a module, if it is set.
    pub(super) fn module_global(&self, module: u32, name: &str) -> Option<Value> {
        let data = &self.modules[module as usize];
        let &slot = data.index.get(name)?;
        let value = data.values[slot as usize];
        (!value.is_undefined()).then_some(value)
    }
}

/// Whether an error says that this module, and not one that it imports, was not found.
fn missing_is(vm: &mut Vm, e: &PyError, name: &str) -> bool {
    vm.instance_attribute(e.value, "name")
        .and_then(|value| vm.heap.as_str(value))
        .is_some_and(|found| *found == *name)
}

/// The `SyntaxError` of a file that does not compile, shown with its line as CPython shows it.
fn syntax_error(
    diagnostic: &crate::diagnostic::Diagnostic,
    filename: &str,
    source: &str,
) -> Box<PyError> {
    use crate::diagnostic::DiagnosticKind as Kind;
    let kind = match diagnostic.kind {
        Kind::SyntaxError => ExcKind::SyntaxError,
        Kind::IndentationError => ExcKind::IndentationError,
        Kind::TabError => ExcKind::TabError,
        Kind::NotImplementedError => ExcKind::NotImplementedError,
    };
    let mut e = error(kind, diagnostic.message.clone());
    e.traceback.push(TraceEntry {
        source: Rc::new(SourceFile::new(filename, source)),
        line: diagnostic.line,
        // No function: the line of the mistake.
        name: "".into(),
    });
    e
}
