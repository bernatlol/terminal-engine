//! The part of the [embedding interface](super::host) for running an edited module again while
//! the program goes on: run the new body in the module, keep or take back its globals, move new
//! code into the functions and classes that there were, and put the old objects where the new
//! body made new ones. The host decides what to keep; `docs/decisions/018-hot-reload-primitives.md`
//! says how.
//!
//! What was suspended keeps the code it was running: a coroutine or a generator finishes with
//! the code it started with, and so does a function that is running.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast;
use crate::bytecode::{Program, Suspends};
use crate::diagnostic::Diagnostic;

use super::class::{Layout, Symbol};
use super::error::{ExcKind, VmResult, error, type_error};
use super::host::{Handle, HostValue, ModuleId, ScriptError};
use super::object::{Object, Property};
use super::stdlib::{self, RandomState};
use super::value::{ObjRef, Value};
use super::{SourceFile, Vm};

/// The globals of a module at one moment. It keeps their values alive.
#[derive(Clone, Debug)]
pub struct Globals {
    module: ModuleId,
    names: Vec<Rc<str>>,
    /// A list with the value of each name, unset ones included.
    values: Handle,
}

impl Globals {
    pub fn module(&self) -> ModuleId {
        self.module
    }
}

/// What a function is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionInfo {
    pub name: String,
    /// `Class.method`, `outer.<locals>.inner`: as [`crate::fingerprints`] names it.
    pub qualname: String,
    /// The variables of the functions around it that it uses, and `__class__` for a method that
    /// calls `super()`.
    pub free: Vec<String>,
    pub is_async: bool,
}

/// What a class of a script is.
#[derive(Clone, Debug)]
pub struct ClassInfo {
    pub name: String,
    pub qualname: String,
    /// The name of the module that defines it.
    pub module: String,
    /// The class it derives from.
    pub base: Option<HostValue>,
}

/// Which variables of the functions around it a function has after it gets new code.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cells {
    /// Its own: the new code may not use one that it lacks.
    Kept,
    /// Its own for those it has, those of the new function for the others.
    Shared,
    /// Those of the new function.
    New,
}

/// How deep the functions that close over functions are followed.
const WRAPPERS: u32 = 8;

impl Vm {
    // ----- Modules and globals -----

    /// The modules of the program that are imported, `__main__` among them, with their names and
    /// files. They stay loaded from now on, so their ids can be kept.
    pub fn script_modules(&mut self) -> Vec<(ModuleId, String, String)> {
        let entries: Vec<(Value, Value)> = self.dict(self.sys_modules).iter().collect();
        let mut modules = Vec::new();
        for (name, module) in entries {
            let Some(Object::Module(data)) = self.heap.object(module) else {
                continue;
            };
            let Some(index) = data.script else {
                continue;
            };
            let Some(name) = self.heap.as_str(name).map(|t| t.to_string()) else {
                continue;
            };
            if self.modules[index as usize].code.hidden {
                continue;
            }
            let Some(file) = self.module_text(index, "__file__") else {
                continue;
            };
            self.modules[index as usize].pinned = true;
            modules.push((self.module_id(index), name, file.to_string()));
        }
        modules
    }

    /// Compiles a new body for a module: its names keep their places, so that the functions that
    /// there are go on finding them.
    pub fn compile_body(
        &self,
        module: ModuleId,
        body: &ast::Module,
    ) -> Result<Program, Box<Diagnostic>> {
        let data = &self.modules[self.module_index(module) as usize];
        let globals = data.names.iter().map(|n| n.to_string()).collect();
        crate::compile::compile_in(body, globals, false)
    }

    /// Runs what [`Vm::compile_body`] made as the body of the module, in its globals. It fails
    /// with a `RuntimeError`, running nothing, when the module got other names since it was
    /// compiled.
    pub fn run_body(
        &mut self,
        module: ModuleId,
        program: &Program,
        filename: &str,
        source: &str,
    ) -> Result<(), ScriptError> {
        let index = self.module_index(module);
        self.guarded(|vm| {
            let data = &vm.modules[index as usize];
            let fits = program.globals.len() >= data.names.len()
                && data
                    .names
                    .iter()
                    .zip(&program.globals)
                    .all(|(a, b)| **a == **b)
                && program.globals[data.names.len()..]
                    .iter()
                    .all(|name| !data.index.contains_key(name.as_str()));
            if !fits {
                return Err(error(
                    ExcKind::RuntimeError,
                    "the module changed since its new body was compiled",
                ));
            }
            vm.heap.grew(source.len() * 8);
            let source = Rc::new(SourceFile::new(filename, source));
            let code = vm.load(&program.code, &source, false);
            for name in &program.globals {
                vm.global_slot(index, name);
            }
            let doc = code.doc;
            vm.modules[index as usize].code = code;
            vm.set_module_global(index, "__doc__", doc);
            vm.run_module(index)
        })
    }

    /// The globals of a module that are set, in the order they appeared in it.
    pub fn globals(&mut self, module: ModuleId) -> Vec<(String, HostValue)> {
        let data = &self.modules[self.module_index(module) as usize];
        let set: Vec<(String, Value)> = data
            .names
            .iter()
            .zip(&data.values)
            .filter(|(_, value)| !value.is_undefined())
            .map(|(name, &value)| (name.to_string(), value))
            .collect();
        set.into_iter()
            .map(|(name, value)| (name, self.to_host(value)))
            .collect()
    }

    /// Keeps what the globals of a module are now.
    pub fn snapshot_globals(&mut self, module: ModuleId) -> Globals {
        let data = &self.modules[self.module_index(module) as usize];
        let (names, values) = (data.names.clone(), data.values.clone());
        let list = self.list(values);
        let HostValue::Object(values) = self.to_host(list) else {
            unreachable!("a list is an object");
        };
        Globals {
            module,
            names,
            values,
        }
    }

    /// The value that a name had, or `Undefined` when it was not set.
    fn snapshot_value_of(&self, globals: &Globals, name: &str) -> Value {
        let Some(at) = globals.names.iter().position(|n| **n == *name) else {
            return Value::Undefined;
        };
        match self.heap.object(self.object_value(&globals.values)) {
            Some(Object::List(values)) => values[at],
            _ => unreachable!("the snapshot is a list"),
        }
    }

    /// The value that a global had, if it was set.
    pub fn snapshot_value(&mut self, globals: &Globals, name: &str) -> Option<HostValue> {
        let value = self.snapshot_value_of(globals, name);
        (!value.is_undefined()).then(|| self.to_host(value))
    }

    /// Puts every global back as it was: those that were not set are unset.
    pub fn restore_globals(&mut self, globals: &Globals) {
        let index = self.module_index(globals.module) as usize;
        let Some(Object::List(values)) = self.heap.object(self.object_value(&globals.values))
        else {
            unreachable!("the snapshot is a list");
        };
        let values = values.clone();
        for (at, slot) in self.modules[index].values.iter_mut().enumerate() {
            *slot = values.get(at).copied().unwrap_or_default();
        }
    }

    /// Puts one global back as it was, the same object that it held.
    pub fn restore_global(&mut self, globals: &Globals, name: &str) {
        let index = self.module_index(globals.module);
        let value = self.snapshot_value_of(globals, name);
        if !value.is_undefined() || self.modules[index as usize].index.contains_key(name) {
            self.set_module_global(index, name, value);
        }
    }

    /// `del name` at the top level of the module; nothing when it is not set.
    pub fn delete_global(&mut self, module: ModuleId, name: &str) {
        let index = self.module_index(module);
        if self.modules[index as usize].index.contains_key(name) {
            self.set_module_global(index, name, Value::Undefined);
        }
    }

    // ----- Functions -----

    /// The function behind a value: itself, that of a bound method, of a `staticmethod` or a
    /// `classmethod`, the getter of a `property`, or the one that a coroutine or a generator is
    /// a call of.
    fn underlying_function(&self, value: Value) -> Option<ObjRef> {
        let Value::Obj(r) = value else {
            return None;
        };
        match self.heap.get(r) {
            Object::Function(_) => Some(r),
            &Object::BoundMethod { function, .. } => self.underlying_function(function),
            &Object::StaticMethod(function) | &Object::ClassMethod(function) => {
                self.underlying_function(function)
            }
            Object::Property(property) => self.underlying_function(property.get),
            Object::Generator(generator) => self.underlying_function(generator.function),
            &Object::CoroutineWrapper(coroutine) => self.underlying_function(Value::Obj(coroutine)),
            _ => None,
        }
    }

    /// The function written in a script that is behind a value: the function itself, that of a
    /// bound method, a `staticmethod`, a `classmethod` or a `property` (its getter), or the one
    /// that a coroutine or a generator is running.
    pub fn function_of(&mut self, value: &HostValue) -> Option<HostValue> {
        let value = self.to_value(value);
        let function = self.underlying_function(value)?;
        Some(self.to_host(Value::Obj(function)))
    }

    /// What the function behind a value is.
    pub fn function_info(&mut self, value: &HostValue) -> Option<FunctionInfo> {
        let value = self.to_value(value);
        let function = self.underlying_function(value)?;
        let Object::Function(function) = self.heap.get(function) else {
            return None;
        };
        let code = &function.code;
        let free = code.slot_names[code.slot_names.len() - code.free as usize..]
            .iter()
            .map(|name| name.to_string())
            .collect();
        Some(FunctionInfo {
            name: code.name.to_string(),
            qualname: code.qualname.to_string(),
            free,
            is_async: code.suspends == Suspends::Coroutine,
        })
    }

    /// Puts the code of `new`, with its default values and docstring, into the function object
    /// `old`, which everything that holds it then runs. The variables that `old` closed over
    /// stay, so it goes on with the same state. False, changing nothing, when either is not a
    /// function or the new code uses a variable of an enclosing function that the old did not.
    pub fn replace_code(&mut self, old: &HostValue, new: &HostValue) -> bool {
        let (old, new) = (self.to_value(old), self.to_value(new));
        match (old, new) {
            (Value::Obj(old), Value::Obj(new)) => self.move_code(old, new, Cells::Kept),
            _ => false,
        }
    }

    /// As [`Vm::replace_code`], and also when the new code uses variables of the functions around
    /// it that the old one did not: those come with the new function, and the ones that both use
    /// stay those of `old`. False, changing nothing, when either is not a function.
    ///
    /// Other new functions made by the same run still use the new variables: give the pairs of
    /// cells of [`Vm::closure_cells`] to [`Vm::substitute`] so that they share the old ones.
    pub fn adopt_code(&mut self, old: &HostValue, new: &HostValue) -> bool {
        let (old, new) = (self.to_value(old), self.to_value(new));
        match (old, new) {
            (Value::Obj(old), Value::Obj(new)) => self.move_code(old, new, Cells::Shared),
            _ => false,
        }
    }

    /// The variables of the functions around it that the function behind a value uses: the name
    /// of each, the cell that holds it, and what it holds if it is set.
    pub fn closure_cells(
        &mut self,
        value: &HostValue,
    ) -> Vec<(String, HostValue, Option<HostValue>)> {
        let value = self.to_value(value);
        let Some(function) = self.underlying_function(value) else {
            return Vec::new();
        };
        let Object::Function(function) = self.heap.get(function) else {
            return Vec::new();
        };
        let code = &function.code;
        let names = &code.slot_names[code.slot_names.len() - code.free as usize..];
        let cells: Vec<(String, ObjRef, Value)> = names
            .iter()
            .zip(function.closure.iter())
            .filter_map(|(name, &cell)| match self.heap.get(cell) {
                &Object::Cell(content) => Some((name.to_string(), cell, content)),
                _ => None,
            })
            .collect();
        cells
            .into_iter()
            .map(|(name, cell, content)| {
                let cell = self.to_host(Value::Obj(cell));
                let content = (!content.is_undefined()).then(|| self.to_host(content));
                (name, cell, content)
            })
            .collect()
    }

    /// Puts a value in a cell that [`Vm::closure_cells`] gave.
    pub fn set_closure_cell(&mut self, cell: &HostValue, value: &HostValue) {
        let (cell, value) = (self.to_value(cell), self.to_value(value));
        if let Value::Obj(cell) = cell
            && let Object::Cell(content) = self.heap.get_mut(cell)
        {
            *content = value;
        }
    }

    /// The [`Vm::object_id`] of every object that is alive now, after collecting the garbage: what
    /// tells, later, an object that there was from one that was made since. (The place of one that
    /// is freed afterwards can be taken by a new one, which then passes for old.)
    pub fn object_ids(&mut self) -> HashSet<u64> {
        self.collect_garbage();
        self.heap
            .objects()
            .map(|(r, _)| Vm::address(Value::Obj(r)) as u64)
            .collect()
    }

    /// The module whose body is running, the innermost one if a body imports another; `None` when
    /// none is. A function of a module that is called by a body counts for that body.
    pub fn running_body(&self) -> Option<ModuleId> {
        self.frames
            .iter()
            .rev()
            .find(|frame| frame.function.identical(Value::None))
            .map(|frame| self.module_id(frame.module))
    }

    /// [`Vm::replace_code`] and its kin.
    fn move_code(&mut self, old: ObjRef, new: ObjRef, cells: Cells) -> bool {
        let (Object::Function(before), Object::Function(after)) =
            (self.heap.get(old), self.heap.get(new))
        else {
            return false;
        };
        if old == new {
            return true;
        }
        let closure = if cells != Cells::New {
            let free = |function: &super::object::Function| {
                let code = &function.code;
                code.slot_names[code.slot_names.len() - code.free as usize..].to_vec()
            };
            let had = free(before);
            let mut closure = Vec::new();
            for (at, name) in free(after).iter().enumerate() {
                match had.iter().position(|n| n == name) {
                    Some(kept) => closure.push(before.closure[kept]),
                    None if cells == Cells::Shared || **name == *"__class__" => {
                        closure.push(after.closure[at]);
                    }
                    None => return false,
                }
            }
            closure.into_boxed_slice()
        } else {
            after.closure.clone()
        };
        let (code, module) = (after.code.clone(), after.module);
        let (defaults, kwdefaults) = (after.defaults.clone(), after.kwdefaults.clone());
        let attributes = match self.heap.get_mut(new) {
            Object::Function(after) => after.attributes.take(),
            _ => None,
        };
        if let Object::Function(before) = self.heap.get_mut(old) {
            before.code = code;
            before.module = module;
            before.defaults = defaults;
            before.kwdefaults = kwdefaults;
            before.closure = closure;
            if attributes.is_some() {
                before.attributes = attributes;
            }
        }
        true
    }

    // ----- Classes -----

    fn script_class(&self, value: Value) -> Option<ObjRef> {
        self.as_class(value)
            .filter(|(_, class)| !class.builtin)
            .map(|(r, _)| r)
    }

    /// What a class of a script is; `None` for anything else.
    pub fn class_info(&mut self, value: &HostValue) -> Option<ClassInfo> {
        let value = self.to_value(value);
        let class = self.class(self.script_class(value)?);
        let (name, qualname) = (class.name.to_string(), class.qualname.to_string());
        let module = class.module.to_string();
        let base = class.mro.get(1).copied();
        Some(ClassInfo {
            name,
            qualname,
            module,
            base: base.map(|base| self.to_host(Value::Obj(base))),
        })
    }

    /// The attributes that a class of a script has of its own, in the order they were set.
    pub fn class_attributes(&mut self, value: &HostValue) -> Option<Vec<(String, HostValue)>> {
        let value = self.to_value(value);
        let class = self.class(self.script_class(value)?);
        let attributes: Vec<(Rc<str>, Value)> = class
            .attrs
            .names()
            .zip(class.attrs.values())
            .map(|(name, value)| (self.symbols.name(name).clone(), value))
            .collect();
        Some(
            attributes
                .into_iter()
                .map(|(name, value)| (name.to_string(), self.to_host(value)))
                .collect(),
        )
    }

    /// The attributes that an object of a class has of its own, in the order they were set;
    /// `None` for anything else. It runs no code of the script.
    pub fn instance_attributes(&mut self, value: &HostValue) -> Option<Vec<(String, HostValue)>> {
        let value = self.to_value(value);
        let instance = self.instance(value)?;
        let attributes: Vec<(Rc<str>, Value)> = instance
            .attrs
            .names()
            .zip(instance.attrs.values())
            .map(|(name, value)| (self.symbols.name(name).clone(), value))
            .collect();
        Some(
            attributes
                .into_iter()
                .map(|(name, value)| (name.to_string(), self.to_host(value)))
                .collect(),
        )
    }

    /// The properties that a script can set on an object because of the native classes that its
    /// class is or derives from, those of the most basic class first.
    pub fn settable_properties(&mut self, value: &HostValue) -> Vec<&'static str> {
        let value = self.to_value(value);
        let class = self.class_of(value);
        let mut names: Vec<&'static str> = Vec::new();
        for &ancestor in self.class(class).mro.iter().rev() {
            let Some(spec) = self.native_spec(ancestor) else {
                continue;
            };
            for property in spec.properties.iter().filter(|p| p.set.is_some()) {
                if !names.contains(&property.get.name) {
                    names.push(property.get.name);
                }
            }
        }
        names
    }

    /// Why the objects of `old` could not be taken for those of `new`.
    fn incompatible(&self, old: ObjRef, new: ObjRef) -> Option<&'static str> {
        let (a, b) = (self.class(old), self.class(new));
        if a.layout != b.layout {
            return Some("its objects are of another kind");
        }
        if a.layout == Layout::NamedTuple
            && self.named_tuple_fields(old) != self.named_tuple_fields(new)
        {
            return Some("its fields changed");
        }
        let same = |(&x, &y): (&ObjRef, &ObjRef)| {
            let (bx, by) = (self.class(x), self.class(y));
            x == y
                || !bx.builtin
                    && !by.builtin
                    && bx.qualname == by.qualname
                    && bx.module == by.module
        };
        // All of them: the order in which methods are looked for is not rewritten.
        let same_bases =
            a.mro.len() == b.mro.len() && a.mro.iter().skip(1).zip(b.mro.iter().skip(1)).all(same);
        if !same_bases {
            return Some("its base class changed");
        }
        if a.meta.is_some() != b.meta.is_some() {
            return Some("the class of the class changed");
        }
        None
    }

    /// Why [`Vm::patch_class`] would not do all of its work on these two classes: the first of
    /// them, or a class written inside them, whose objects could not be taken for those of the new
    /// one. `None` also when either is not a class of a script. It changes nothing.
    pub fn patch_refusal(&mut self, old: &HostValue, new: &HostValue) -> Option<String> {
        let (old, new) = (self.to_value(old), self.to_value(new));
        let (a, b) = (self.script_class(old)?, self.script_class(new)?);
        self.refusal(a, b, 0)
    }

    fn refusal(&self, old: ObjRef, new: ObjRef, depth: u32) -> Option<String> {
        if old == new {
            return None;
        }
        let class = self.class(old);
        if let Some(why) = self.incompatible(old, new) {
            return Some(format!("class {}: {why}", class.qualname));
        }
        if depth > WRAPPERS {
            return None;
        }
        let inner = format!("{}.", class.qualname);
        for (symbol, value) in self
            .class(new)
            .attrs
            .names()
            .zip(self.class(new).attrs.values())
        {
            let Some(before) = class.attrs.get(symbol) else {
                continue;
            };
            if let (Some(a), Some(b)) = (self.script_class(before), self.script_class(value))
                && self.class(a).qualname == self.class(b).qualname
                && self.class(a).qualname.starts_with(&inner)
                && let Some(why) = self.refusal(a, b, depth + 1)
            {
                return Some(why);
            }
        }
        None
    }

    /// Whether [`Vm::substitute`] would take `new` for `old`.
    pub fn substitutable(&mut self, new: &HostValue, old: &HostValue) -> bool {
        let pair = (self.to_value(new), self.to_value(old));
        self.substitution(&[pair]).is_ok()
    }

    /// The arguments of a coroutine or a generator that has not run yet, or its local variables
    /// as they are now; `None` for anything else.
    pub fn coroutine_locals(&mut self, value: &HostValue) -> Option<Vec<HostValue>> {
        let value = self.to_value(value);
        let Some(Object::Generator(generator)) = self.heap.object(value) else {
            return None;
        };
        let locals: Vec<Value> = generator
            .saved
            .iter()
            .take(generator.code.slot_names.len())
            .copied()
            .filter(|value| !value.is_undefined())
            .collect();
        Some(locals.into_iter().map(|v| self.to_host(v)).collect())
    }

    /// Makes the class `old` what the class `new` is, in place, so that its objects and
    /// subclasses get the new methods. The functions that there were stay as objects and get the
    /// new code; other attributes are those of `new`, except the names in `keep`, which stay as
    /// they are when `old` has them. The names in `remove` that `new` lacks are deleted, and so are
    /// the names between two underscores, which the body or a decorator wrote. A class
    /// written inside the class is patched in the same way: `Inner.name` in `keep` or `remove`
    /// stands for an attribute of it.
    ///
    /// Returns what has a new object standing for an old one (the class, its methods, the members
    /// of an enumeration), for [`Vm::substitute`]. A `TypeError`, changing nothing, when the two
    /// are not compatible: another base class, another kind of object.
    pub fn patch_class(
        &mut self,
        old: &HostValue,
        new: &HostValue,
        keep: &[&str],
        remove: &[&str],
    ) -> Result<Vec<(HostValue, HostValue)>, ScriptError> {
        let (old, new) = (self.to_value(old), self.to_value(new));
        self.guarded(|vm| {
            let (Some(a), Some(b)) = (vm.script_class(old), vm.script_class(new)) else {
                return Err(type_error("patch_class() needs two classes of a script"));
            };
            if let Some(why) = vm.incompatible(a, b) {
                return Err(type_error(format!(
                    "class {} cannot be patched: {why}",
                    vm.class(a).qualname
                )));
            }
            let mut pairs = Vec::new();
            vm.patch(a, b, keep, remove, &mut pairs);
            Ok(pairs
                .into_iter()
                .map(|(from, to)| (vm.to_host(from), vm.to_host(to)))
                .collect())
        })
    }

    /// The work of [`Vm::patch_class`] on two compatible classes. It runs no code of the script
    /// and collects nothing.
    fn patch<'a>(
        &mut self,
        old: ObjRef,
        new: ObjRef,
        keep: &[&'a str],
        remove: &[&'a str],
        pairs: &mut Vec<(Value, Value)>,
    ) {
        if old == new {
            return;
        }
        pairs.push((Value::Obj(new), Value::Obj(old)));
        self.patch_members(old, new, pairs);
        let data = self.class(new);
        let (name, qualname, module) = (
            data.name.clone(),
            data.qualname.clone(),
            data.module.clone(),
        );
        let attributes: Vec<(Symbol, Value)> =
            data.attrs.names().zip(data.attrs.values()).collect();
        for (symbol, value) in attributes {
            let attribute = self.symbols.name(symbol).clone();
            let before = self.class(old).attrs.get(symbol);
            if before.is_some() && keep.contains(&&*attribute) {
                continue;
            }
            // What `keep` and `remove` say of a class of that name inside this one.
            let inside = |names: &[&'a str]| -> Vec<&'a str> {
                names
                    .iter()
                    .filter_map(|name| name.strip_prefix(&*attribute)?.strip_prefix('.'))
                    .collect()
            };
            if let Some(before) = before
                && self.merge_attribute(old, before, value, &inside(keep), &inside(remove), pairs)
            {
                self.symbols.changed(symbol);
                continue;
            }
            self.repoint(value, new, old, 0);
            self.symbols.changed(symbol);
            if let Object::Class(data) = self.heap.get_mut(old) {
                data.attrs.set(symbol, value);
            }
        }
        // What `@dataclass` and its like wrote and no longer do, and the annotations worked out
        // from the old body.
        let written: Vec<Symbol> = self
            .class(old)
            .attrs
            .names()
            .filter(|&symbol| {
                let name = self.symbols.name(symbol);
                name.len() > 4 && name.starts_with("__") && name.ends_with("__")
            })
            .collect();
        let named: Vec<Symbol> = remove
            .iter()
            .filter_map(|name| self.symbols.lookup(name))
            .collect();
        for symbol in written.into_iter().chain(named) {
            if keep.contains(&&**self.symbols.name(symbol)) {
                continue;
            }
            if self.class(new).attrs.get(symbol).is_none()
                && let Object::Class(data) = self.heap.get_mut(old)
                && data.attrs.remove(symbol)
            {
                self.symbols.changed(symbol);
            }
        }
        let size = self.class(old).attrs.size_in_bytes();
        if let Object::Class(data) = self.heap.get_mut(old) {
            data.name = name;
            data.qualname = qualname;
            data.module = module;
        }
        self.heap.grew(size);
    }

    /// The members of an enumeration that is patched keep their objects: each takes the value of
    /// the new member of its name, which then stands for it.
    fn patch_members(&mut self, old: ObjRef, new: ObjRef, pairs: &mut Vec<(Value, Value)>) {
        if self.class(old).meta.is_none() {
            return;
        }
        let Some(symbol) = self.symbols.lookup("_member_map_") else {
            return;
        };
        let members = |vm: &Vm, class: ObjRef| -> Vec<(Value, Value)> {
            match vm.class(class).attrs.get(symbol).map(|v| vm.heap.object(v)) {
                Some(Some(Object::Dict(dict))) => dict.iter().collect(),
                _ => Vec::new(),
            }
        };
        let before: HashMap<String, Value> = members(self, old)
            .into_iter()
            .filter_map(|(name, member)| Some((self.heap.as_str(name)?.to_string(), member)))
            .collect();
        for (name, member) in members(self, new) {
            let Some(&kept) = self.heap.as_str(name).and_then(|name| before.get(&*name)) else {
                continue;
            };
            let Some(data) = self.instance(member) else {
                continue;
            };
            let attributes: Vec<(Symbol, Value)> =
                data.attrs.names().zip(data.attrs.values()).collect();
            if let Some(instance) = self.instance_mut(kept) {
                for (symbol, value) in attributes {
                    instance.attrs.set(symbol, value);
                }
                pairs.push((member, kept));
            }
        }
    }

    /// Updates an attribute of the class `old` in place with the one of the new class; false when
    /// the new value has to take its place.
    fn merge_attribute(
        &mut self,
        old: ObjRef,
        before: Value,
        after: Value,
        keep: &[&str],
        remove: &[&str],
        pairs: &mut Vec<(Value, Value)>,
    ) -> bool {
        let (Value::Obj(a), Value::Obj(b)) = (before, after) else {
            return false;
        };
        if a == b {
            return true;
        }
        match (self.heap.get(a), self.heap.get(b)) {
            (Object::Function(_), Object::Function(_)) => self.merge_function(old, a, b, pairs),
            (&Object::StaticMethod(x), &Object::StaticMethod(y))
            | (&Object::ClassMethod(x), &Object::ClassMethod(y)) => {
                let merged = match (x, y) {
                    (Value::Obj(x), Value::Obj(y)) => self.merge_function(old, x, y, pairs),
                    _ => false,
                };
                if merged {
                    pairs.push((after, before));
                }
                merged
            }
            (Object::Property(x), Object::Property(y)) => {
                let (mut x, y) = (**x, **y);
                for (mine, theirs) in [
                    (&mut x.get, y.get),
                    (&mut x.set, y.set),
                    (&mut x.delete, y.delete),
                ] {
                    let merged = match (*mine, theirs) {
                        (Value::Obj(f), Value::Obj(g)) => self.merge_function(old, f, g, pairs),
                        _ => false,
                    };
                    if !merged {
                        self.repoint_to(theirs, old, 0);
                        *mine = theirs;
                    }
                }
                let property = Property {
                    doc: y.doc,
                    name: y.name,
                    ..x
                };
                if let Object::Property(before) = self.heap.get_mut(a) {
                    **before = property;
                }
                pairs.push((after, before));
                true
            }
            (Object::Class(x), Object::Class(y)) => {
                // A class written inside the class, not one that an attribute refers to.
                let nested = |name: &str| {
                    name.strip_suffix(&*x.name)
                        .is_some_and(|outer| *outer == format!("{}.", self.class(old).qualname))
                };
                if x.builtin
                    || y.builtin
                    || x.qualname != y.qualname
                    || !nested(&x.qualname)
                    || self.incompatible(a, b).is_some()
                {
                    return false;
                }
                self.patch(a, b, keep, remove, pairs);
                true
            }
            _ => false,
        }
    }

    /// Moves the code of the method `b` of the new class into the method `a` of the old one.
    /// False when they are not the same function of the source.
    fn merge_function(
        &mut self,
        class: ObjRef,
        a: ObjRef,
        b: ObjRef,
        pairs: &mut Vec<(Value, Value)>,
    ) -> bool {
        let (Object::Function(x), Object::Function(y)) = (self.heap.get(a), self.heap.get(b))
        else {
            return false;
        };
        if x.code.qualname != y.code.qualname {
            return false;
        }
        // The state of a method is in its object, so what its new code closes over comes with
        // it: the fields that `dataclass` found, for one.
        self.move_code(a, b, Cells::New);
        self.repoint_to(Value::Obj(a), class, 0);
        if a != b {
            pairs.push((Value::Obj(b), Value::Obj(a)));
        }
        true
    }

    /// Makes the functions of a value that close over the class `from` close over `to`, as
    /// `super()` and `__class__` need in a method that moved to another class.
    fn repoint(&mut self, value: Value, from: ObjRef, to: ObjRef, depth: u32) {
        let Value::Obj(r) = value else {
            return;
        };
        if depth > WRAPPERS {
            return;
        }
        match self.heap.get(r) {
            Object::Function(function) => {
                for cell in function.closure.clone() {
                    let Object::Cell(content) = self.heap.get_mut(cell) else {
                        continue;
                    };
                    let content_now = *content;
                    if content_now.identical(Value::Obj(from)) {
                        *content = Value::Obj(to);
                    } else {
                        self.repoint(content_now, from, to, depth + 1);
                    }
                }
            }
            &Object::StaticMethod(function) | &Object::ClassMethod(function) => {
                self.repoint(function, from, to, depth + 1);
            }
            Object::Property(property) => {
                for function in [property.get, property.set, property.delete] {
                    self.repoint(function, from, to, depth + 1);
                }
            }
            _ => {}
        }
    }

    /// [`Vm::repoint`] for a function that is now in `class`, whatever class of that name its
    /// cells point at.
    fn repoint_to(&mut self, value: Value, class: ObjRef, depth: u32) {
        let Value::Obj(r) = value else {
            return;
        };
        if depth > WRAPPERS {
            return;
        }
        let Object::Function(function) = self.heap.get(r) else {
            return;
        };
        let code = function.code.clone();
        let free = &code.slot_names[code.slot_names.len() - code.free as usize..];
        for (name, cell) in free.iter().zip(function.closure.clone()) {
            let Object::Cell(content) = self.heap.get(cell) else {
                continue;
            };
            let content = *content;
            let namesake = self.as_class(content).is_some_and(|(r, data)| {
                r != class && !data.builtin && data.qualname == self.class(class).qualname
            });
            if namesake && (&**name == "__class__" || &**name == "cls") {
                if let Object::Cell(content) = self.heap.get_mut(cell) {
                    *content = Value::Obj(class);
                }
            } else {
                self.repoint_to(content, class, depth + 1);
            }
        }
    }

    // ----- Substitution -----

    /// Puts, everywhere that a script or the host can reach, the second object of each pair where
    /// the first one was: in globals, containers, closures, attributes, classes of objects,
    /// coroutines and the handles of the host. Weak handles are left alone. Dictionaries and
    /// sets whose keys change are built again, which calls the `__hash__` and `__eq__` of the
    /// script. Both objects of a pair must be of the same kind.
    ///
    /// Call it when the machine is not running code, or from a native function that holds no
    /// value of the script outside handles.
    pub fn substitute(&mut self, pairs: &[(HostValue, HostValue)]) -> Result<(), ScriptError> {
        let pairs: Vec<(Value, Value)> = pairs
            .iter()
            .map(|(from, to)| (self.to_value(from), self.to_value(to)))
            .collect();
        self.guarded(|vm| {
            let map = vm.substitution(&pairs)?;
            if map.is_empty() {
                return Ok(());
            }
            // Garbage is not rewritten, and its keys are not hashed.
            vm.collect_garbage();
            let rebuild = vm.containers_to_rebuild(&map);
            vm.replace_everywhere(&map);
            // All of them are kept before any code runs: a `__hash__` may collect, and some
            // may only be reachable from an object that was just replaced.
            vm.roots.extend_from_slice(&rebuild);
            for container in rebuild {
                vm.rebuild(container)?;
            }
            Ok(())
        })
    }

    /// The pairs as a map, after checking that each can stand for the other.
    fn substitution(&self, pairs: &[(Value, Value)]) -> VmResult<HashMap<ObjRef, Value>> {
        let mut map = HashMap::new();
        for &(from, to) in pairs {
            if from.identical(to) {
                continue;
            }
            let (Value::Obj(a), Value::Obj(b)) = (from, to) else {
                return Err(type_error("only objects can be substituted"));
            };
            // The machine itself holds these.
            let own = from.identical(self.empty_tuple) || from.identical(self.not_implemented);
            let fits = !own
                && match (self.heap.get(a), self.heap.get(b)) {
                    // The machine knows its modules by their objects.
                    (Object::Module(_), _) => false,
                    (Object::Class(x), Object::Class(y)) => {
                        !x.builtin && !y.builtin && x.layout == y.layout
                    }
                    (Object::Instance(x), Object::Instance(y)) => {
                        x.exc.is_some() == y.exc.is_some()
                    }
                    (x, y) => std::mem::discriminant(x) == std::mem::discriminant(y),
                };
            if !fits {
                return Err(type_error(format!(
                    "a '{}' cannot take the place of a '{}'",
                    self.type_name(to),
                    self.type_name(from)
                )));
            }
            map.insert(a, to);
        }
        Ok(map)
    }

    /// Whether a key is replaced, or holds something that is.
    fn key_changes(
        &self,
        key: Value,
        map: &HashMap<ObjRef, Value>,
        seen: &mut HashMap<ObjRef, bool>,
    ) -> bool {
        let Value::Obj(r) = key else {
            return false;
        };
        if map.contains_key(&r) {
            return true;
        }
        if let Some(&known) = seen.get(&r) {
            return known;
        }
        let parts: Vec<Value> = match self.heap.get(r) {
            Object::Tuple(tuple) => tuple.to_vec(),
            Object::Set(set) if set.frozen => set.iter().collect(),
            Object::Slice(parts) => parts.to_vec(),
            &Object::BoundMethod { receiver, function } => vec![receiver, function],
            _ => return false,
        };
        // Hashing bounds how deep these can be nested.
        seen.insert(r, false);
        let changes = parts.iter().any(|&part| self.key_changes(part, map, seen));
        seen.insert(r, changes);
        changes
    }

    /// The dictionaries and sets whose keys a substitution changes, those that can be inside the
    /// keys of others first.
    fn containers_to_rebuild(&self, map: &HashMap<ObjRef, Value>) -> Vec<Value> {
        let mut seen = HashMap::new();
        let (mut frozen, mut others) = (Vec::new(), Vec::new());
        for (r, object) in self.heap.objects() {
            // What is replaced is left as it is.
            if map.contains_key(&r) {
                continue;
            }
            let mut changes = |key: Value| self.key_changes(key, map, &mut seen);
            let into = match object {
                Object::Dict(dict) if dict.iter().any(|(key, _)| changes(key)) => &mut others,
                Object::Set(set) if set.iter().any(&mut changes) => match set.frozen {
                    true => &mut frozen,
                    false => &mut others,
                },
                _ => continue,
            };
            into.push(Value::Obj(r));
        }
        // A frozenset inside another was made first.
        frozen.sort_by_key(|&v| match v {
            Value::Obj(r) => self.frozen_depth(r, 0),
            _ => 0,
        });
        frozen.extend(others);
        frozen
    }

    fn frozen_depth(&self, set: ObjRef, depth: u32) -> u32 {
        let Object::Set(members) = self.heap.get(set) else {
            return depth;
        };
        members
            .iter()
            .map(|member| match member {
                Value::Obj(r) if depth < 100 => self.frozen_depth(r, depth + 1),
                _ => depth,
            })
            .max()
            .unwrap_or(depth)
    }

    /// Rewrites every reference of the heap and of the roots.
    fn replace_everywhere(&mut self, map: &HashMap<ObjRef, Value>) {
        let mut renamed: HashSet<Symbol> = HashSet::new();
        self.heap.replace_references(map, &mut renamed);
        // What the inline caches remember of a class is stale.
        for symbol in renamed {
            self.symbols.changed(symbol);
        }
        let replace = |value: &mut Value| {
            if let Value::Obj(r) = *value
                && let Some(&to) = map.get(&r)
            {
                *value = to;
            }
        };
        self.handles.reclaim();
        self.handles.values_mut().for_each(replace);
        for module in &mut self.modules {
            module.values.iter_mut().for_each(replace);
            module.fallback.iter_mut().for_each(replace);
        }
        self.stack.iter_mut().for_each(replace);
        self.outer_handled.iter_mut().for_each(replace);
        replace(&mut self.handled);
        self.builtins.values_mut().for_each(replace);
        for frame in &mut self.frames {
            replace(&mut frame.function);
        }
        self.roots.iter_mut().for_each(replace);
    }

    /// Puts the entries of a dictionary or a set back under the hashes they have now.
    fn rebuild(&mut self, container: Value) -> VmResult<()> {
        let roots = self.roots.len();
        self.roots.push(container);
        let result = match self.heap.object(container) {
            Some(Object::Dict(_)) => {
                let entries = self.rooted_entries(container);
                let mut hashed = Vec::with_capacity(entries.len());
                for (old, key, value) in entries {
                    hashed.push((self.new_hash(key, old)?, key, value));
                }
                self.dict_mut(container).clear();
                for (hash, key, value) in hashed {
                    // Two keys that are now one keep the place of the first.
                    match self.dict_find(container, hash, key)? {
                        Some(at) => self.dict_mut(container).set_value(at, value),
                        None => self.dict_push(container, hash, key, value),
                    }
                }
                Ok(())
            }
            Some(Object::Set(_)) => {
                let members = self.rooted_members(container);
                let mut hashed = Vec::with_capacity(members.len());
                for (old, key) in members {
                    hashed.push((self.new_hash(key, old)?, key));
                }
                self.set_mut(container).clear();
                for (hash, key) in hashed {
                    self.set_insert(container, hash, key)?;
                }
                Ok(())
            }
            _ => Ok(()),
        };
        self.roots.truncate(roots);
        result
    }

    fn new_hash(&mut self, key: Value, old: u64) -> VmResult<u64> {
        Ok(self.hash_of(key)?.unwrap_or(old))
    }

    // ----- Files -----

    /// The files that are open and whose writes were being thrown away
    /// ([`Permission::Discard`](super::stdlib::Permission::Discard)) refuse to be written from now
    /// on: what a program writes to one that it kept would be lost without a word.
    pub fn seal_discarded_files(&mut self) {
        let files: Vec<ObjRef> = self.heap.objects().map(|(r, _)| r).collect();
        for object in files {
            stdlib::seal_file(self, Value::Obj(object));
        }
    }

    /// Whether this is a file that [`Vm::seal_discarded_files`] closed to writing.
    pub fn is_sealed_file(&mut self, value: &HostValue) -> bool {
        let value = self.to_value(value);
        stdlib::sealed_file(self, value)
    }

    // ----- Random numbers -----

    /// The generator of the module `random`, which the functions of the module draw from.
    fn random_generator(&mut self) -> VmResult<Value> {
        let standard = stdlib::find("random").expect("random is a module of the library");
        let module = self.library_module(standard)?;
        self.module_attribute(module, "_inst")
    }

    /// The state of the generator of the module `random`, which is imported if it was not.
    pub fn random_state(&mut self) -> Result<RandomState, ScriptError> {
        self.guarded(|vm| {
            let generator = vm.random_generator()?;
            vm.generator_state(generator)
                .ok_or_else(|| type_error("random has no generator of its own"))
        })
    }

    /// Puts back what [`Vm::random_state`] gave.
    pub fn set_random_state(&mut self, state: &RandomState) -> Result<(), ScriptError> {
        self.guarded(|vm| {
            let generator = vm.random_generator()?;
            vm.set_generator_state(generator, state);
            Ok(())
        })
    }
}
