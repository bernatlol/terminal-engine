//! The interface of the program that embeds the machine: handles to its objects, calls into it,
//! errors that come out of it, modules and classes that it adds, and interrupting it.
//!
//! The host never keeps a [`Value`]: the collector knows nothing of the variables of Rust, so what
//! the host holds is a [`HostValue`], whose objects are [`Handle`]s. A native function gets the
//! arguments as values, which stay alive while it runs, and turns them into host values with
//! [`Vm::to_host`] to keep them.
//!
//! Every function here may be called from inside a native function, while a script runs: it uses
//! the machine above what is there, and leaves it as it found it.
//!
//! What a host needs to run an edited module again is in `reload.rs`.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::bytecode::{CodeKind, Program, Suspends};

use super::builtins;
use super::error::{ExcKind, PyError, TraceEntry, VmResult, error, type_error};
use super::generator::{Input, Step};
use super::native::{ClassSpec, ModuleSpec};
use super::object::Object;
use super::value::{ObjRef, Value};
use super::{Frame, Ret, Vm};

/// The place of a handle in a table of the machine. Dropping it gives the place back.
#[derive(Debug)]
struct Slot {
    index: u32,
    released: Rc<RefCell<Vec<u32>>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.released.borrow_mut().push(self.index);
    }
}

/// Keeps an object of the machine alive while it, or a clone of it, exists.
#[derive(Clone, Debug)]
pub struct Handle(Rc<Slot>);

/// Refers to an object without keeping it alive.
#[derive(Clone, Debug)]
pub struct WeakHandle(Rc<Slot>);

/// The values that handles refer to.
#[derive(Debug, Default)]
pub(super) struct HandleTable {
    values: Vec<Value>,
    free: Vec<u32>,
    released: Rc<RefCell<Vec<u32>>>,
}

impl HandleTable {
    /// Takes back the places of the handles that were dropped.
    pub(super) fn reclaim(&mut self) {
        for index in self.released.borrow_mut().drain(..) {
            self.values[index as usize] = Value::Undefined;
            self.free.push(index);
        }
    }

    fn insert(&mut self, value: Value) -> Rc<Slot> {
        self.reclaim();
        let index = match self.free.pop() {
            Some(index) => {
                self.values[index as usize] = value;
                index
            }
            None => {
                self.values.push(value);
                u32::try_from(self.values.len() - 1).expect("fewer than 2^32 handles")
            }
        };
        Rc::new(Slot {
            index,
            released: self.released.clone(),
        })
    }

    fn get(&self, slot: &Slot) -> Value {
        assert!(
            Rc::ptr_eq(&slot.released, &self.released),
            "a handle of another machine"
        );
        self.values[slot.index as usize]
    }

    pub(super) fn values(&self) -> impl Iterator<Item = Value> + '_ {
        self.values.iter().copied()
    }

    pub(super) fn values_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        self.values.iter_mut()
    }

    /// Forgets the objects that a collection did not reach: what weak handles need.
    pub(super) fn forget(&mut self, alive: impl Fn(ObjRef) -> bool) {
        for value in &mut self.values {
            if let Value::Obj(r) = *value
                && !alive(r)
            {
                *value = Value::Undefined;
            }
        }
    }
}

/// A value of a script, as the host holds it. Numbers, strings and the constants are copies; the
/// rest are handles. A copy has no identity of its own: two strings are the same value for the
/// host when they have the same text.
#[derive(Clone, Debug)]
pub enum HostValue {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Object(Handle),
}

/// One line of the traceback of an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorFrame {
    pub file: String,
    pub line: u32,
    /// The function, or `<module>`.
    pub function: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorClass {
    /// An exception that nothing caught, a `KeyboardInterrupt` that the script raised among them.
    Error,
    /// `SystemExit`, with the status it asks for.
    Exit(i32),
    /// The host stopped the script ([`PyError::interrupt`]), with its code.
    Interrupted(u32),
}

/// An error that came out of a script. Its texts are written as it leaves the call, so a
/// `__str__` of the script runs there, once. A native function that only passes an error on uses
/// [`Vm::call_from_native`], which writes nothing.
#[derive(Clone, Debug)]
pub struct ScriptError {
    /// What CPython would print: the tracebacks and the last line.
    pub traceback: String,
    /// `str()` of the exception.
    pub message: String,
    /// The name of its class.
    pub type_name: String,
    /// Where it went through, the outermost first.
    pub frames: Vec<ErrorFrame>,
    pub class: ErrorClass,
    /// Whether it is a `KeyboardInterrupt` or a class of the script's own that derives from it.
    pub keyboard_interrupt: bool,
    /// The exception object, to raise it again with [`Vm::reraise`].
    pub exception: Option<Handle>,
    /// A `MemoryError` that no handler of the script may see, also when it is raised again.
    pub(super) fatal: bool,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.traceback)
    }
}

impl std::error::Error for ScriptError {}

/// How a resumed coroutine stopped.
#[derive(Clone, Debug)]
pub enum Resume {
    Yielded(HostValue),
    Returned(HostValue),
}

/// A module of a script that the host loaded. Using it with another machine panics, as with a
/// handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleId {
    machine: u64,
    index: u32,
}

/// A number that no other machine of the process has: what tells their modules apart.
pub(super) fn machine_number() -> u64 {
    static MADE: AtomicU64 = AtomicU64::new(0);
    MADE.fetch_add(1, Ordering::Relaxed)
}

/// What the heap holds, for a statistics overlay.
#[derive(Clone, Copy, Debug)]
pub struct MemoryStats {
    pub live_objects: usize,
    /// Estimated, as of the last collection.
    pub live_bytes: usize,
    /// Estimated, since the last collection.
    pub allocated_bytes: usize,
    pub collections: u64,
}

/// Asked from time to time whether the script has to stop: a code to stop it with, or `None`.
pub type InterruptHook = Box<dyn FnMut() -> Option<u32>>;

/// Told after a script set or deleted an attribute: with the object and the name. See
/// [`Vm::set_attribute_hook`].
pub type AttributeHook = Rc<dyn Fn(&mut Vm, Value, &str)>;

impl Vm {
    // ----- Values -----

    /// What the host holds for a value.
    pub fn to_host(&mut self, value: Value) -> HostValue {
        match value {
            Value::Undefined | Value::None => HostValue::None,
            Value::Bool(b) => HostValue::Bool(b),
            Value::Int(i) => HostValue::Int(i),
            Value::Float(f) => HostValue::Float(f),
            _ => match self.heap.as_str(value) {
                Some(text) => HostValue::Str(text.to_string()),
                None => HostValue::Object(Handle(self.handles.insert(value))),
            },
        }
    }

    /// The value of the script for a host value. A value made here (a string) is not rooted: a
    /// native function gives it back or passes it on before anything can collect.
    pub fn to_value(&mut self, value: &HostValue) -> Value {
        match value {
            HostValue::None => Value::None,
            HostValue::Bool(b) => Value::Bool(*b),
            HostValue::Int(i) => Value::Int(*i),
            HostValue::Float(f) => Value::Float(*f),
            HostValue::Str(text) => self.string(text.as_str()),
            HostValue::Object(handle) => self.handles.get(&handle.0),
        }
    }

    /// The value of a handle, to look at its payload with [`Vm::payload`]. It lives as long as
    /// the handle does.
    pub fn object_value(&self, handle: &Handle) -> Value {
        self.handles.get(&handle.0)
    }

    pub fn downgrade(&mut self, handle: &Handle) -> WeakHandle {
        let value = self.handles.get(&handle.0);
        WeakHandle(self.weak_handles.insert(value))
    }

    /// The object of a weak handle, unless it has been collected.
    pub fn upgrade(&mut self, weak: &WeakHandle) -> Option<Handle> {
        let value = self.weak_handles.get(&weak.0);
        (!value.is_undefined()).then(|| Handle(self.handles.insert(value)))
    }

    /// The `NotImplemented` constant, which a native operator method returns to say that it
    /// cannot answer.
    pub fn not_implemented(&self) -> Value {
        self.not_implemented
    }

    /// The `is` operator. Strings, which the host holds as copies, are compared by their text.
    pub fn identical(&mut self, a: &HostValue, b: &HostValue) -> bool {
        let a = self.to_value(a);
        self.is_value(a, b)
    }

    /// Whether a value of a script is what the host holds.
    fn is_value(&mut self, value: Value, held: &HostValue) -> bool {
        match held {
            HostValue::Str(text) => self.heap.as_str(value).is_some_and(|s| *s == **text),
            _ => value.identical(self.to_value(held)),
        }
    }

    /// Keeps `value` alive for as long as the object `owner`. The collector sees it, so cycles
    /// through it are freed.
    pub fn keep(&mut self, owner: &HostValue, value: &HostValue) -> Result<(), ScriptError> {
        let (owner, value) = (self.to_value(owner), self.to_value(value));
        self.guarded(|vm| match vm.instance_mut(owner) {
            Some(instance) => {
                instance.kept.push(value);
                vm.heap.grew(size_of::<Value>());
                Ok(())
            }
            None => Err(type_error("only the object of a class can keep values")),
        })
    }

    /// Undoes one [`Vm::keep`].
    pub fn unkeep(&mut self, owner: &HostValue, value: &HostValue) {
        let owner = self.to_value(owner);
        let wanted = match value {
            HostValue::Str(_) => Value::Undefined,
            _ => self.to_value(value),
        };
        let Some(instance) = self.instance(owner) else {
            return;
        };
        let matches = |kept: Value| match value {
            HostValue::Str(text) => self.heap.as_str(kept).is_some_and(|s| *s == **text),
            _ => kept.identical(wanted),
        };
        // From both ends at once: things are mostly given up in the order they were kept, or in the
        // reverse one, and an owner can keep very many, as a node does its children.
        let kept = &instance.kept;
        let length = kept.len();
        let found = (0..length.div_ceil(2)).find_map(|from| {
            [from, length - 1 - from]
                .into_iter()
                .find(|&at| matches(kept[at]))
        });
        if let Some(at) = found {
            self.instance_mut(owner).expect("the owner").kept.remove(at);
        }
    }

    /// What `id()` gives for the object, the same for every handle of it; `None` for the values
    /// that the host holds as copies. Another object can get the number once this one is freed.
    pub fn object_id(&mut self, value: &HostValue) -> Option<u64> {
        match value {
            HostValue::Object(_) => Some(Vm::address(self.to_value(value)) as u64),
            _ => None,
        }
    }

    /// A built-in of the language by its name: `len`, `object`, `ValueError`.
    pub fn builtin(&mut self, name: &str) -> Option<HostValue> {
        let value = *self.builtins.get(name)?;
        Some(self.to_host(value))
    }

    /// An error of a built-in exception class with this message, as if a script had raised it: to
    /// give it to [`Vm::throw`] or [`Vm::reraise`].
    pub fn new_error(&mut self, kind: ExcKind, message: &str) -> ScriptError {
        match self.guarded(|_| Err::<(), _>(error(kind, message))) {
            Err(made) => made,
            Ok(()) => unreachable!("the operation fails"),
        }
    }

    // ----- Calls and operations -----

    /// `callable(value)`.
    pub fn is_callable_value(&mut self, value: &HostValue) -> bool {
        let value = self.to_value(value);
        self.is_callable(value)
    }

    /// `hash(value)`.
    pub fn hash(&mut self, value: &HostValue) -> Result<i64, ScriptError> {
        let value = self.to_value(value);
        self.guarded(|vm| {
            vm.roots.push(value);
            let hash = vm.hash_of(value)?;
            Ok(match builtins::hash_value(hash)? {
                Value::Int(hash) => hash,
                _ => unreachable!("a hash is an int"),
            })
        })
    }

    /// `object[key]`.
    pub fn read_item(
        &mut self,
        object: &HostValue,
        key: &HostValue,
    ) -> Result<HostValue, ScriptError> {
        let (object, key) = (self.to_value(object), self.to_value(key));
        self.guarded(|vm| {
            vm.roots.extend([object, key]);
            let value = vm.get_item(object, key)?;
            Ok(vm.to_host(value))
        })
    }

    /// `object[key] = value`.
    pub fn write_item(
        &mut self,
        object: &HostValue,
        key: &HostValue,
        value: &HostValue,
    ) -> Result<(), ScriptError> {
        let (object, key) = (self.to_value(object), self.to_value(key));
        let value = self.to_value(value);
        self.guarded(|vm| {
            vm.roots.extend([object, key, value]);
            vm.set_item(object, key, value)
        })
    }

    // ----- Changes that the host watches -----

    /// Tells `hook` after a script sets or deletes an attribute of an object of a native class
    /// (or of one derived from it) or of a class, through an assignment, `del`, `setattr` or
    /// `object.__setattr__`. It gets the object, which stays alive while it runs, and the name.
    pub fn set_attribute_hook(&mut self, hook: AttributeHook) {
        self.attribute_hook = Some(hook);
    }

    /// Grows each time an attribute of a class is written, deleted or patched: what a host that
    /// remembers something about classes (which methods they override) compares.
    pub fn class_changes(&self) -> u64 {
        self.symbols.changes()
    }

    /// Forgets what a comparison or an allocation of an earlier operation left to be raised, unless
    /// this one is inside another.
    pub(super) fn begin_operation(&mut self) {
        if self.frames.is_empty() && self.native_depth == 0 {
            self.heap.eq_overflow.set(false);
            self.heap.out_of_memory.set(false);
            self.heap.meter.take();
        }
    }

    /// Runs `operation` above what the machine is doing, and takes an error of it out as a
    /// [`ScriptError`].
    pub(super) fn guarded<T>(
        &mut self,
        operation: impl FnOnce(&mut Vm) -> VmResult<T>,
    ) -> Result<T, ScriptError> {
        self.begin_operation();
        self.restoring(|vm| operation(vm).map_err(|e| vm.capture(e)))
    }

    /// Runs `operation` and leaves the machine as it was, also when a native function panics and
    /// the panic goes on to the host, which may catch it and go on using the machine.
    pub(super) fn restoring<T>(&mut self, operation: impl FnOnce(&mut Vm) -> T) -> T {
        let (stack, roots, handled) = (self.stack.len(), self.roots.len(), self.handled);
        let (outer, ip, frames) = (self.outer_handled.len(), self.ip, self.frames.len());
        let depths = (self.native_depth, self.iterator_depth);
        let (compared, hashed) = (self.compare_depth, self.hash_depth);
        let printed = self.repr_stack.len();
        // The exception being handled outside stays alive while the operation replaces it.
        self.roots.push(handled);
        let result = panic::catch_unwind(AssertUnwindSafe(|| operation(self)));
        // Only a panic leaves any of these changed, beyond what is put back after every call.
        self.abandon_frames(frames);
        (self.native_depth, self.iterator_depth) = depths;
        (self.compare_depth, self.hash_depth) = (compared, hashed);
        self.repr_stack.truncate(printed);
        self.stack.truncate(stack);
        self.roots.truncate(roots);
        self.outer_handled.truncate(outer);
        self.handled = handled;
        self.ip = ip;
        // The script is over: its files are written, as when CPython ends.
        if self.frames.is_empty() {
            self.flush_written_files();
        }
        match result {
            Ok(result) => result,
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    /// The host's form of an error.
    fn capture(&mut self, mut e: Box<PyError>) -> ScriptError {
        let written = self.write_report(&mut e);
        let exception = e.value;
        let roots = self.root_all(&[exception]);
        let class = self.class(self.class_of(exception));
        let type_name = class.qualname.to_string();
        let message = match written {
            Some(message) => message,
            None => self.report_str(exception, &mut e.interrupted),
        };
        self.roots.truncate(roots);
        let frames = e
            .traceback
            .iter()
            .rev()
            .map(|entry| ErrorFrame {
                file: entry.source.name().to_string(),
                line: entry.line,
                function: entry.name.to_string(),
            })
            .collect();
        let class = match (e.interrupted, e.status) {
            (Some(code), _) => ErrorClass::Interrupted(code),
            // `tern run` ends an uncaught `KeyboardInterrupt` with a status too, but the script
            // did not ask to leave.
            (None, Some(status)) if e.kind.is_a(ExcKind::SystemExit) => ErrorClass::Exit(status),
            (None, _) => ErrorClass::Error,
        };
        ScriptError {
            traceback: e.to_string(),
            message,
            type_name,
            frames,
            class,
            keyboard_interrupt: e.kind.is_a(ExcKind::KeyboardInterrupt),
            exception: Some(Handle(self.handles.insert(exception))),
            fatal: e.fatal,
        }
    }

    /// The error that a native function returns to pass on what a call of its own raised: the same
    /// exception object, which keeps its traceback.
    pub fn reraise(&mut self, error: &ScriptError) -> Box<PyError> {
        let mut e = match &error.exception {
            Some(handle) => {
                let value = self.handles.get(&handle.0);
                self.raised(value)
            }
            None => super::error::error(ExcKind::RuntimeError, error.message.clone()),
        };
        e.in_context = true;
        e.fatal = error.fatal;
        if let ErrorClass::Interrupted(code) = error.class {
            e.interrupted = Some(code);
        }
        e
    }

    /// Where the running script is, as the innermost line a traceback would show, for a native
    /// function to remember with something that runs later. `None` when no script is running.
    pub fn call_site(&self) -> Option<TraceEntry> {
        let mut line = None;
        for (at, frame) in self.frames.iter().enumerate().rev() {
            if frame.code.hidden {
                continue;
            }
            let ip = match self.frames.get(at + 1) {
                Some(_) => frame.ip,
                None => self.ip,
            };
            let here = frame
                .code
                .spans
                .get(ip.saturating_sub(1))
                .map_or(0, |s| s.line);
            // A comprehension shows as the function around it, at the line in it.
            let line = *line.get_or_insert(here);
            if frame.code.kind != CodeKind::Comprehension {
                return Some(TraceEntry {
                    source: frame.code.source.clone(),
                    line,
                    name: frame.code.name.clone(),
                });
            }
        }
        None
    }

    /// The error with a place of [`Vm::call_site`] in its traceback, as the caller of everything in
    /// it: what led to the error without being on the stack when it happened.
    pub fn add_call_site(&mut self, error: &ScriptError, site: TraceEntry) -> ScriptError {
        let added = self.guarded(|vm| -> VmResult<()> {
            let mut e = vm.reraise(error);
            vm.add_trace(&mut e, site);
            Err(e)
        });
        added.expect_err("it always fails")
    }

    /// Calls a value with positional and keyword arguments.
    pub fn invoke(
        &mut self,
        callee: &HostValue,
        args: &[HostValue],
        keywords: &[(&str, HostValue)],
    ) -> Result<HostValue, ScriptError> {
        let callee = self.to_value(callee);
        self.guarded(|vm| {
            // Making a string does not collect, and the call puts them all on the stack.
            let mut values: Vec<Value> = args.iter().map(|a| vm.to_value(a)).collect();
            values.extend(keywords.iter().map(|(_, value)| vm.to_value(value)));
            let names: Vec<Rc<str>> = keywords.iter().map(|&(name, _)| name.into()).collect();
            let result = vm.call_with(callee, Value::Undefined, &values, &names)?;
            Ok(vm.to_host(result))
        })
    }

    /// Calls a value from a native function that passes an error on without looking at it: it
    /// comes back as the machine holds it, to return with `?`. No text of it is written, so no
    /// `__str__` of the script runs, as in CPython. The arguments stay alive during the call.
    /// What comes out, the result or the error, is not rooted: the caller returns it, or roots
    /// it, before anything can collect.
    pub fn call_from_native(&mut self, callee: Value, args: &[Value]) -> VmResult<Value> {
        self.restoring(|vm| vm.call_value(callee, args))
    }

    /// `object.name(...)`.
    pub fn invoke_method(
        &mut self,
        object: &HostValue,
        name: &str,
        args: &[HostValue],
    ) -> Result<HostValue, ScriptError> {
        let method = self.get_attr(object, name)?;
        self.invoke(&method, args, &[])
    }

    pub fn get_attr(&mut self, object: &HostValue, name: &str) -> Result<HostValue, ScriptError> {
        let object = self.to_value(object);
        self.guarded(|vm| {
            vm.roots.push(object);
            let value = vm.get_attribute(object, name)?;
            Ok(vm.to_host(value))
        })
    }

    pub fn set_attr(
        &mut self,
        object: &HostValue,
        name: &str,
        value: &HostValue,
    ) -> Result<(), ScriptError> {
        let (object, value) = (self.to_value(object), self.to_value(value));
        self.guarded(|vm| {
            vm.roots.extend([object, value]);
            vm.set_attribute(object, name, value)
        })
    }

    pub fn truth(&mut self, value: &HostValue) -> Result<bool, ScriptError> {
        let value = self.to_value(value);
        self.guarded(|vm| {
            vm.roots.push(value);
            vm.truthy(value)
        })
    }

    /// `a == b`.
    pub fn are_equal(&mut self, a: &HostValue, b: &HostValue) -> Result<bool, ScriptError> {
        let (a, b) = (self.to_value(a), self.to_value(b));
        self.guarded(|vm| {
            vm.roots.extend([a, b]);
            vm.equals(a, b)
        })
    }

    /// `str(value)`.
    pub fn str(&mut self, value: &HostValue) -> Result<String, ScriptError> {
        let value = self.to_value(value);
        self.guarded(|vm| {
            vm.roots.push(value);
            vm.str_of(value)
        })
    }

    /// `repr(value)`.
    pub fn repr(&mut self, value: &HostValue) -> Result<String, ScriptError> {
        let value = self.to_value(value);
        self.guarded(|vm| {
            vm.roots.push(value);
            vm.repr_of(value)
        })
    }

    /// The items of any iterable.
    pub fn items(&mut self, value: &HostValue) -> Result<Vec<HostValue>, ScriptError> {
        let value = self.to_value(value);
        self.guarded(|vm| {
            vm.roots.push(value);
            let items = vm.sequence_items(value)?;
            Ok(items.into_iter().map(|item| vm.to_host(item)).collect())
        })
    }

    pub fn new_list(&mut self, items: &[HostValue]) -> HostValue {
        let items = items.iter().map(|item| self.to_value(item)).collect();
        let list = self.list(items);
        self.to_host(list)
    }

    pub fn new_tuple(&mut self, items: &[HostValue]) -> HostValue {
        let items = items.iter().map(|item| self.to_value(item)).collect();
        let tuple = self.tuple(items);
        self.to_host(tuple)
    }

    /// A `dict` with these entries. A key may have a `__hash__` of the script, which can fail.
    pub fn new_dict_of(
        &mut self,
        entries: &[(HostValue, HostValue)],
    ) -> Result<HostValue, ScriptError> {
        self.guarded(|vm| {
            let dict = vm.new_dict();
            vm.roots.push(dict);
            for (key, value) in entries {
                let (key, value) = (vm.to_value(key), vm.to_value(value));
                vm.roots.extend([key, value]);
                vm.dict_set(dict, key, value)?;
            }
            Ok(vm.to_host(dict))
        })
    }

    /// The entries of a `dict`, or `None` when the value is not one.
    pub fn dict_entries(&mut self, value: &HostValue) -> Option<Vec<(HostValue, HostValue)>> {
        let value = self.to_value(value);
        let entries: Vec<(Value, Value)> = match self.heap.object(value) {
            Some(Object::Dict(dict)) => dict.iter().collect(),
            _ => return None,
        };
        Some(
            entries
                .into_iter()
                .map(|(key, value)| (self.to_host(key), self.to_host(value)))
                .collect(),
        )
    }

    /// The name of the class of a value.
    pub fn class_name(&mut self, value: &HostValue) -> String {
        let value = self.to_value(value);
        self.type_name(value).into_owned()
    }

    /// `isinstance(value, class)`; false when `class` is not a class.
    pub fn is_instance_of(&mut self, value: &HostValue, class: &HostValue) -> bool {
        let (value, class) = (self.to_value(value), self.to_value(class));
        let Some((class, _)) = self.as_class(class) else {
            return false;
        };
        let actual = self.class_of(value);
        self.is_subclass(actual, class)
    }

    /// Whether an object has its own version of a method: one that a class of a script defines
    /// before the native classes it derives from, or one set on the object. It runs no code.
    pub fn overrides(&mut self, object: &HostValue, name: &str) -> bool {
        let object = self.to_value(object);
        let Some(symbol) = self.symbols.lookup(name) else {
            return false;
        };
        let Some(instance) = self.instance(object) else {
            return false;
        };
        if instance.attrs.get(symbol).is_some() {
            return true;
        }
        self.class(instance.class)
            .mro
            .iter()
            .find(|&&ancestor| self.class(ancestor).attrs.get(symbol).is_some())
            .is_some_and(|&ancestor| !self.class(ancestor).builtin)
    }

    // ----- Coroutines -----

    /// Whether a value is the call of an `async def` function.
    pub fn is_coroutine_value(&mut self, value: &HostValue) -> bool {
        let value = self.to_value(value);
        matches!(
            self.heap.object(value),
            Some(Object::Generator(g)) if g.code.suspends == Suspends::Coroutine
        )
    }

    /// The generator or coroutine that a host value drives.
    fn driven(&mut self, value: &HostValue) -> VmResult<ObjRef> {
        let value = self.to_value(value);
        self.as_driven(value).ok_or_else(|| {
            type_error(format!(
                "a coroutine or a generator was expected, not '{}'",
                self.type_name(value)
            ))
        })
    }

    /// Runs a coroutine or a generator until it yields or returns. `sent` is the value of the
    /// `yield` it stopped at: `None` to start it.
    pub fn resume(
        &mut self,
        coroutine: &HostValue,
        sent: &HostValue,
    ) -> Result<Resume, ScriptError> {
        self.guarded(|vm| {
            let r = vm.driven(coroutine)?;
            vm.roots.push(Value::Obj(r));
            let sent = vm.to_value(sent);
            Ok(match vm.resume_generator(r, Input::Send(sent))? {
                Step::Yielded(value) => Resume::Yielded(vm.to_host(value)),
                Step::Returned(value) => Resume::Returned(vm.to_host(value)),
            })
        })
    }

    /// Raises an error in a suspended coroutine or generator, where it is waiting, as its
    /// `throw()` does: what it awaits or delegates to with `yield from` gets the error first. An
    /// interruption is raised in the coroutine itself, since no code runs for it.
    pub fn throw(
        &mut self,
        coroutine: &HostValue,
        error: &ScriptError,
    ) -> Result<Resume, ScriptError> {
        self.guarded(|vm| {
            let r = vm.driven(coroutine)?;
            vm.roots.push(Value::Obj(r));
            let mut thrown = vm.reraise(error);
            let step = if thrown.passes_handlers() {
                vm.resume_generator(r, Input::Throw(thrown))?
            } else {
                let exception = vm.materialize(&mut thrown);
                vm.roots.push(exception);
                vm.throw_into(r, exception, &[exception])?
            };
            Ok(match step {
                Step::Yielded(value) => Resume::Yielded(vm.to_host(value)),
                Step::Returned(value) => Resume::Returned(vm.to_host(value)),
            })
        })
    }

    /// `close()`: its `finally` clauses run.
    pub fn close(&mut self, coroutine: &HostValue) -> Result<(), ScriptError> {
        self.guarded(|vm| {
            let r = vm.driven(coroutine)?;
            vm.roots.push(Value::Obj(r));
            vm.close_generator(r)?;
            Ok(())
        })
    }

    // ----- Modules of scripts -----

    /// Makes the module of a compiled script, without running it. `source` is the text it was
    /// compiled from, and `name` what its `__name__` says.
    pub fn load_module(
        &mut self,
        program: &Program,
        name: &str,
        filename: &str,
        source: &str,
    ) -> ModuleId {
        let module = self.load_module_data(program, name, filename, source, false);
        let index = self.module_index(module);
        self.modules[index as usize].pinned = true;
        let object = self.modules[index as usize].object;
        self.register_loaded(name, object);
        let file = self.string(filename);
        self.set_module_global(index, "__file__", file);
        let package = self.string("");
        self.set_module_global(index, "__package__", package);
        module
    }

    pub(super) fn module_id(&self, index: u32) -> ModuleId {
        ModuleId {
            machine: self.number,
            index,
        }
    }

    /// Where the module of an id is.
    pub(super) fn module_index(&self, module: ModuleId) -> u32 {
        assert_eq!(module.machine, self.number, "a module of another machine");
        module.index
    }

    /// Runs the body of a loaded module.
    pub fn execute(&mut self, module: ModuleId) -> Result<(), ScriptError> {
        let index = self.module_index(module);
        self.guarded(|vm| vm.run_module(index))
    }

    pub(super) fn run_module(&mut self, module: u32) -> VmResult<()> {
        if self.native_depth >= super::NATIVE_DEPTH_LIMIT {
            return Err(error(
                ExcKind::RecursionError,
                "maximum recursion depth exceeded",
            ));
        }
        let code = self.modules[module as usize].code.clone();
        // A module frame has a slot below its locals too, as a function has its callee there.
        let bottom = self.stack.len();
        self.stack.push(Value::None);
        let base = self.stack.len();
        let depth = self.frames.len();
        let ip = self.ip;
        // A module run by a module counts against the limit on recursion through native code.
        let nested = u32::from(!self.frames.is_empty());
        self.native_depth += nested;
        let entered = self.enter(Frame {
            code,
            module,
            base,
            ip: 0,
            function: Value::None,
            ret: Ret::Call,
        });
        let result = entered.and_then(|()| self.run_frames(depth));
        self.native_depth -= nested;
        self.ip = ip;
        self.stack.truncate(bottom);
        result.map(|_| ())
    }

    /// The value of a global of a module, if it is set.
    pub fn global(&mut self, module: ModuleId, name: &str) -> Option<HostValue> {
        let index = self.module_index(module);
        let value = self.module_global(index, name)?;
        Some(self.to_host(value))
    }

    /// Sets a global of a module, a new one too.
    pub fn set_global(&mut self, module: ModuleId, name: &str, value: &HostValue) {
        let value = self.to_value(value);
        let index = self.module_index(module);
        self.set_module_global(index, name, value);
    }

    // ----- What the host adds -----

    /// Adds a built-in name, which every module sees.
    pub fn define_builtin(&mut self, name: &'static str, value: &HostValue) {
        let value = self.to_value(value);
        self.set_builtin(name, value);
    }

    /// Makes a native module, found by its name with [`Vm::module`].
    pub fn register_module(&mut self, spec: &'static ModuleSpec) -> HostValue {
        let module = self.make_module(spec);
        self.to_host(module)
    }

    /// The native module of a name.
    pub fn module(&mut self, name: &str) -> Option<HostValue> {
        let found = self.native_modules.iter().find(|(n, _)| *n == name)?.1;
        Some(self.to_host(found))
    }

    /// Makes a native class, shown as being in the module `module`. `base` is a native class that
    /// it derives from. The host puts it where scripts find it with [`Vm::define_attribute`].
    pub fn register_class(
        &mut self,
        spec: &'static ClassSpec,
        module: &str,
        base: Option<&HostValue>,
    ) -> HostValue {
        let base = base.map(|base| {
            let value = self.to_value(base);
            match self.as_class(value) {
                Some((r, _)) if self.native_spec(r).is_some() => r,
                _ => panic!("the base of a native class is a native class"),
            }
        });
        let class = self.make_native_class(spec, module, base);
        self.to_host(Value::Obj(class))
    }

    /// Sets an attribute of a module or of a class: of a native one too, which scripts cannot
    /// change.
    pub fn define_attribute(&mut self, target: &HostValue, name: &str, value: &HostValue) {
        let (target, value) = (self.to_value(target), self.to_value(value));
        let symbol = self.symbols.intern(name);
        let Value::Obj(r) = target else {
            panic!("attributes are defined on modules and classes");
        };
        match self.heap.get_mut(r) {
            Object::Module(module) => module.attrs.set(symbol, value),
            Object::Class(class) => {
                class.attrs.set(symbol, value);
                self.symbols.changed(symbol);
            }
            _ => panic!("attributes are defined on modules and classes"),
        }
    }

    /// A new object of a native class, or of a class that derives from one, with a payload and
    /// without running `__init__`: what a function such as `Mesh.load` returns. Panics with any
    /// other value: a built-in class would give an object that is not of its type.
    pub fn new_object(&mut self, class: &HostValue, payload: Box<dyn Any>) -> HostValue {
        let class = self.to_value(class);
        let r = match self.as_class(class) {
            Some((r, _)) if self.native_spec(r).is_some() => r,
            _ => panic!("an object with a payload is made of a native class"),
        };
        let object = self.new_instance(r, None);
        self.set_payload(object, payload);
        self.to_host(object)
    }

    /// State of the host, which native functions read with [`Vm::host`].
    pub fn set_host(&mut self, host: Rc<dyn Any>) {
        self.host = Some(host);
    }

    /// The state of the host, if it is of this type.
    pub fn host<T: Any>(&self) -> Option<Rc<T>> {
        self.host.clone()?.downcast().ok()
    }

    /// Makes `input()` raise a `RuntimeError` with this message, or read again with `None`: a
    /// host that owns the terminal cannot let the script read it.
    pub fn refuse_input(&mut self, reason: Option<&str>) {
        self.input_refusal = reason.map(Into::into);
    }

    pub fn memory(&self) -> MemoryStats {
        let (live_bytes, allocated_bytes) = self.heap.bytes();
        MemoryStats {
            live_objects: self.heap.live_objects(),
            live_bytes,
            allocated_bytes,
            collections: self.heap.collections(),
        }
    }

    // ----- Interrupting -----

    /// Asks `hook` whether to stop, every `every` steps: backward jumps, calls and items of the
    /// loops of native code, which counts its work over a whole string or container in proportion.
    /// When it gives a code the script stops with an error that no `except` or `finally` sees.
    pub fn set_interrupt_hook(&mut self, every: u32, hook: InterruptHook) {
        self.heap.meter.set(every, hook);
    }

    pub fn clear_interrupt_hook(&mut self) {
        self.heap.meter.clear();
    }

    /// Asks the hook now: for what waits, such as `time.sleep` and `input`.
    pub(super) fn check_interrupt(&mut self) -> VmResult<()> {
        if self.heap.meter.has_hook() {
            self.heap.meter.due();
            self.tick()?;
        }
        Ok(())
    }

    /// Sets a built-in name, which every module sees.
    pub(super) fn set_builtin(&mut self, name: &'static str, value: Value) {
        self.builtins.insert(name, value);
        for data in &mut self.modules {
            if let Some(&at) = data.index.get(name) {
                data.fallback[at as usize] = value;
            }
        }
    }

    /// Counts one step of a loop or one call.
    #[inline]
    pub(super) fn tick(&mut self) -> VmResult<()> {
        if self.heap.meter.count(1) {
            return Err(self.interrupted());
        }
        Ok(())
    }

    /// Counts `steps` of a loop of native code, or of work that it does over a whole container at
    /// once. It also stops a loop that builds more than the limit of memory has room for.
    #[inline]
    pub(super) fn work(&mut self, steps: usize) -> VmResult<()> {
        if self.heap.runaway && self.ran_away() {
            return Err(Self::memory_error());
        }
        if self.heap.meter.count(steps) {
            return Err(self.interrupted());
        }
        Ok(())
    }

    /// [`Vm::work`] over text: a step is 64 bytes.
    #[inline]
    pub(super) fn work_bytes(&mut self, bytes: usize) -> VmResult<()> {
        self.work(bytes / 64)
    }

    /// Counts work where no error can be raised: a stop waits for the next step or instruction.
    #[inline]
    pub(super) fn charge(&self, steps: usize) {
        self.heap.charge(steps);
    }

    #[cold]
    fn interrupted(&mut self) -> Box<PyError> {
        PyError::interrupt(self.heap.meter.take().unwrap_or_default())
    }
}

impl TraceEntry {
    /// The file the line is in.
    pub fn file(&self) -> &str {
        self.source.name()
    }
}
