//! The virtual machine: a stack interpreter over the bytecode of [`crate::bytecode`].
//!
//! All frames share one value stack. The locals of a frame start at its `base`, followed by its
//! temporary values, so a call between Tern functions does not copy arguments or recurse in Rust.
//! A suspended generator is such a slice of the stack moved into the heap.

mod args;
mod attr;
mod builtins;
mod cache;
mod call;
mod class;
mod code;
mod containers;
mod context;
mod dict;
mod error;
mod exceptions;
mod fmt_spec;
mod generator;
mod hash;
mod heap;
mod host;
mod import;
mod interp;
mod io;
mod iter;
mod keys;
mod meter;
mod methods;
mod model;
mod native;
mod object;
mod operators;
mod ops;
mod prompt;
mod pystr;
mod reload;
mod report;
mod repr;
mod set;
mod special;
mod stdlib;
mod suggest;
mod unicode;
#[rustfmt::skip]
mod unicode_tables;
mod value;

use std::any::Any;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::rc::Rc;

use crate::bytecode::{CodeObject, Const, Program, Suspends};

pub use code::SourceFile;
pub use error::{ExcKind, PyError, TraceEntry, VmResult};
pub use host::{
    AttributeHook, ErrorClass, ErrorFrame, Handle, HostValue, InterruptHook, MemoryStats, ModuleId,
    Resume, ScriptError, WeakHandle,
};
pub use io::InputReader;
pub use native::{BindHook, ClassSpec, Construct, ModuleSpec, PropertySpec};
pub use reload::{ClassInfo, FunctionInfo, Globals};
pub use stdlib::{Access, EnvironmentHook, FileHook, Permission, PermissionHook, RandomState};
pub use value::{Args, Native, NativeFn, ObjRef, Value};

/// The names of the modules of the standard library, for tools that complete and check imports.
pub fn stdlib_modules() -> impl Iterator<Item = &'static str> {
    stdlib::names()
}

use class::Symbols;
use code::Code;
use dict::DictKind;
use heap::{Heap, Over};
use object::{Object, Tuple, TypeId};

/// An output buffer that can be read after the machine wrote to it: for tests and embedding.
#[derive(Clone, Debug, Default)]
pub struct SharedBuffer(Rc<RefCell<Vec<u8>>>);

impl SharedBuffer {
    /// Everything written so far, as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }
}

impl Write for SharedBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Frames of Tern code at once, the module included: CPython's default recursion limit.
const RECURSION_LIMIT: usize = 1000;
/// Calls from native code back into Tern that may be nested: as many as there can be frames, as in
/// CPython, where the recursion limit counts both kinds of call alike. Each one uses the Rust stack,
/// which is why a script runs on a thread of [`SCRIPT_STACK_SIZE`] bytes.
const NATIVE_DEPTH_LIMIT: u32 = RECURSION_LIMIT as u32;
/// The Rust stack that the thread running a script needs: a debug build recurses 1000 deep through
/// built-ins in less than 24 MiB. It is only reserved address space until it is used, but it counts
/// against a limit on that space, and with much more of it a script that fills the memory can end in
/// an abort of the allocator before its `MemoryError`.
pub const SCRIPT_STACK_SIZE: usize = 32 << 20;

struct Frame {
    code: Rc<Code>,
    /// Index of the module whose globals the code sees.
    module: u32,
    /// Stack position of the first local.
    base: usize,
    /// Next instruction, saved while an inner frame runs.
    ip: usize,
    /// The function object, or `None` for a module.
    function: Value,
    /// What returning from it means.
    ret: Ret,
}

/// What the frame below does with the end of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ret {
    /// It gets the value returned.
    Call,
    /// An `__init__` that the call of a class runs: the instance is below it, and is what the call
    /// gives.
    Init,
    /// A generator that a `for` loop resumed: when it returns, the loop goes to the instruction.
    ForIter(u32),
    /// A generator that `yield from` resumed: what it returns replaces it, and the instruction is
    /// next.
    Send(u32),
    /// A generator that native code resumed.
    Resume,
}

impl Ret {
    /// Whether the frame is that of a generator, which is below it.
    fn resumes(self) -> bool {
        matches!(self, Ret::ForIter(_) | Ret::Send(_) | Ret::Resume)
    }
}

struct ModuleData {
    names: Vec<Rc<str>>,
    values: Vec<Value>,
    /// The built-in each global shadows, if any: read when the global is not set.
    fallback: Vec<Value>,
    /// Where each name is.
    index: HashMap<Rc<str>, u32>,
    /// The body of the module.
    code: Rc<Code>,
    /// The module as a value.
    object: Value,
    /// Its body is running for an `import`.
    initializing: bool,
    /// The folder of a package, where its submodules are looked for. It is kept here and not read
    /// from `__path__`, which a script can change: that would let it run and read what is outside
    /// the folders that the host set.
    package: Option<std::path::PathBuf>,
    /// The host loaded it and holds its [`ModuleId`], so it stays for good.
    pinned: bool,
}

pub struct Vm {
    heap: Heap,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    modules: Vec<ModuleData>,
    /// Places in `modules` that the collector emptied.
    free_modules: Vec<u32>,
    /// The classes of the built-in types, indexed by [`TypeId`].
    types: Vec<ObjRef>,
    /// The classes of the built-in exceptions, indexed by [`ExcKind`].
    exc_types: Vec<ObjRef>,
    /// Attribute names.
    symbols: Symbols,
    /// Classes of the program made so far.
    classes_made: u64,
    /// The names of the special methods, in the order of [`special::Special`].
    special_names: Box<[class::Symbol]>,
    /// The exception that an `except` or `finally` clause is handling, or `None`.
    handled: Value,
    /// Those of the callers of the generators that are running, the outermost first.
    outer_handled: Vec<Value>,
    builtins: HashMap<&'static str, Value>,
    /// String constants, one object for each text.
    interned: HashMap<Rc<str>, Value>,
    /// Constants and singletons: never collected.
    pinned: Vec<Value>,
    /// New values that native code holds while it calls into Tern.
    roots: Vec<Value>,
    empty_tuple: Value,
    /// What a special method returns to say that it cannot answer.
    not_implemented: Value,
    /// Next instruction of the innermost frame.
    ip: usize,
    native_depth: u32,
    /// What tells this machine from the others, for [`ModuleId`].
    number: u64,
    /// Iterators that are advancing another one right now.
    iterator_depth: u32,
    /// How deep the comparison that is running is in nested containers.
    compare_depth: u32,
    /// How deep the hashing that asks the machine is in tuples and slices, across the calls of
    /// `__hash__` that hash again.
    hash_depth: u32,
    /// Containers being printed, to show a recursive one as `[...]`.
    repr_stack: Vec<ObjRef>,
    out: Box<dyn Write>,
    /// What the host holds.
    handles: host::HandleTable,
    weak_handles: host::HandleTable,
    native_modules: Vec<(&'static str, Value)>,
    native_classes: Vec<(&'static ClassSpec, ObjRef)>,
    host: Option<Rc<dyn Any>>,
    /// Why `input()` cannot read, if it cannot.
    input_refusal: Option<Rc<str>>,
    /// Where `sys.stderr` writes.
    err: Box<dyn Write>,
    /// What reads the lines of `input()` for the host, instead of the standard input.
    input_reader: Option<io::InputReader>,
    /// `sys.modules`.
    sys_modules: Value,
    /// The modules of the standard library that the program's own take the name of, as the
    /// library itself sees them.
    apart: Vec<(&'static str, Value)>,
    /// Where the files of the program that scripts import are.
    import_roots: Vec<std::path::PathBuf>,
    /// The `packages` folder of the project, looked in after the standard library.
    packages_root: Option<std::path::PathBuf>,
    /// `sys.stdin`, `stdout` and `stderr` as they were made.
    standard_streams: [Value; 3],
    /// `sys.argv`, when the host or [`Vm::run`] set it.
    argv: Option<Vec<String>>,
    /// The seed of the generators that nothing seeds, when the host fixed one.
    random_seed: Option<u64>,
    /// What `open` and `os` ask before they touch a path.
    permissions: Option<stdlib::FileHook>,
    /// Told of the attributes that scripts write.
    attribute_hook: Option<host::AttributeHook>,
    /// Open files with text that is not yet written.
    written_files: Vec<ObjRef>,
    /// Which variables of the environment `os.environ` has.
    environment_hook: Option<stdlib::EnvironmentHook>,
    /// The module `os`, once a script imported it: `os.getenv` reads its `environ`.
    os_module: Value,
    /// The patterns of `re` that are compiled.
    patterns: HashMap<(String, i64), Rc<stdlib::Compiled>>,
    pattern_class: ObjRef,
    match_class: ObjRef,
    /// `re.PatternError`, which the module defines.
    pattern_error: Value,
    /// The class of the files that `open` gives.
    file_class: Option<ObjRef>,
}

impl Vm {
    /// A new machine whose `print` writes to `out`.
    pub fn new(out: Box<dyn Write>) -> Vm {
        let mut heap = Heap::new();
        let (types, exc_types) = class::builtin_classes(&mut heap);
        let empty_tuple = heap.value(Object::Tuple(Tuple::default()));
        let not_implemented = heap.value(Object::NotImplemented);
        let mut symbols = Symbols::default();
        let special_names = special::SPECIAL_NAMES
            .iter()
            .map(|name| symbols.intern(name))
            .collect();
        let mut vm = Vm {
            heap,
            stack: Vec::with_capacity(1024),
            frames: Vec::with_capacity(64),
            modules: Vec::new(),
            free_modules: Vec::new(),
            types,
            exc_types,
            symbols,
            classes_made: 0,
            special_names,
            handled: Value::None,
            outer_handled: Vec::new(),
            builtins: HashMap::new(),
            interned: HashMap::new(),
            pinned: vec![empty_tuple, not_implemented],
            roots: Vec::new(),
            empty_tuple,
            not_implemented,
            ip: 0,
            native_depth: 0,
            number: host::machine_number(),
            iterator_depth: 0,
            compare_depth: 0,
            hash_depth: 0,
            repr_stack: Vec::new(),
            out,
            handles: Default::default(),
            weak_handles: Default::default(),
            native_modules: Vec::new(),
            native_classes: Vec::new(),
            host: None,
            input_refusal: None,
            err: Box::new(std::io::stderr()),
            input_reader: None,
            sys_modules: Value::None,
            apart: Vec::new(),
            import_roots: Vec::new(),
            packages_root: None,
            standard_streams: [Value::None; 3],
            argv: None,
            random_seed: None,
            permissions: None,
            attribute_hook: None,
            environment_hook: None,
            written_files: Vec::new(),
            os_module: Value::None,
            patterns: HashMap::new(),
            pattern_class: ObjRef(0),
            match_class: ObjRef(0),
            pattern_error: Value::None,
            file_class: None,
        };
        vm.heap.key_names = Some(
            [special::Special::Hash, special::Special::Eq].map(|s| vm.special_names[s as usize]),
        );
        vm.define_builtins();
        vm.sys_modules = vm.new_dict();
        vm
    }

    /// Runs a compiled module as `__main__`. `source` is the text it was compiled from. Like the
    /// calls of the host, it may be used from a native function while a script runs.
    pub fn run(&mut self, program: &Program, filename: &str, source: &str) -> VmResult<()> {
        // Unless the host gave the script its arguments, it has its name alone.
        self.argv.get_or_insert_with(|| vec![filename.to_string()]);
        let module = self.load_module(program, "__main__", filename, source);
        let index = self.module_index(module);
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

    pub fn flush(&mut self) -> VmResult<()> {
        self.out.flush().map_err(|e| Self::output_error(&e))
    }

    fn output_error(e: &std::io::Error) -> Box<PyError> {
        error::error(ExcKind::OSError, format!("cannot write the output: {e}"))
    }

    fn write_out(&mut self, text: &str) -> VmResult<()> {
        self.charge(text.len() / 64);
        self.out
            .write_all(text.as_bytes())
            .map_err(|e| Self::output_error(&e))
    }

    fn intern(&mut self, text: &str) -> Value {
        if let Some(&value) = self.interned.get(text) {
            return value;
        }
        let text: Rc<str> = text.into();
        let value = self.heap.string(text.clone());
        self.interned.insert(text, value);
        self.pinned.push(value);
        value
    }

    fn load(&mut self, code: &CodeObject, source: &Rc<SourceFile>, hidden: bool) -> Rc<Code> {
        let consts = code
            .consts
            .iter()
            .map(|c| match c {
                Const::Int(i) => Value::Int(*i),
                Const::Float(f) => Value::Float(*f),
                Const::Str(s) => self.intern(s),
            })
            .collect();
        let children = code
            .children
            .iter()
            .map(|child| self.load(child, source, hidden))
            .collect();
        let doc = match &code.doc {
            Some(text) => self.intern(text),
            None => Value::None,
        };
        let shared = |names: &[String]| -> Box<[Rc<str>]> {
            names.iter().map(|n| n.as_str().into()).collect()
        };
        Rc::new(Code {
            name: code.name.as_str().into(),
            qualname: code.qualname.as_str().into(),
            doc,
            kind: code.kind,
            suspends: code.suspends,
            instrs: code.instrs.as_slice().into(),
            spans: code.spans.as_slice().into(),
            consts,
            names: shared(&code.names),
            sites: self.sites(&code.names),
            kwnames: code.kwnames.iter().map(|k| shared(k)).collect(),
            children,
            signature: code.signature.clone(),
            slot_names: shared(&code.slot_names),
            free: code.free,
            outer_locals: code.outer_locals.as_slice().into(),
            cells: code.cells.as_slice().into(),
            handlers: code.handlers.as_slice().into(),
            source: source.clone(),
            hidden,
        })
    }

    fn sites(&mut self, names: &[String]) -> Box<[cache::Site]> {
        names
            .iter()
            .map(|name| {
                let symbol = self.symbols.intern(name);
                cache::Site::new(symbol, self.symbols.name(symbol))
            })
            .collect()
    }

    // ----- Garbage collection -----

    /// Frees every object that the program can no longer reach.
    pub fn collect_garbage(&mut self) {
        self.handles.reclaim();
        self.weak_handles.reclaim();
        self.mark_reachable();
        self.free_dead_modules();
        // A file that is about to be freed writes itself.
        let heap = &self.heap;
        self.written_files.retain(|&file| heap.is_marked(file));
        let heap = &self.heap;
        self.weak_handles.forget(|r| heap.is_marked(r));
        self.heap.sweep();
    }

    /// Marks in the heap everything that the program can reach.
    fn mark_reachable(&mut self) {
        self.heap.set_outside(self.symbols.bytes());
        let mut work = Vec::new();
        for &value in self
            .stack
            .iter()
            .chain(&self.pinned)
            .chain(&self.roots)
            .chain(self.frames.iter().map(|f| &f.function))
            .chain([&self.handled, &self.sys_modules, &self.pattern_error])
            .chain([&self.os_module])
            .chain(&self.standard_streams)
            .chain(&self.outer_handled)
            .chain(self.builtins.values())
            .chain(
                self.native_modules
                    .iter()
                    .chain(&self.apart)
                    .map(|(_, module)| module),
            )
        {
            self.heap.mark(value, &mut work);
        }
        for value in self.handles.values() {
            self.heap.mark(value, &mut work);
        }
        for &(_, class) in &self.native_classes {
            self.heap.mark_ref(class, &mut work);
        }
        // A module lives while something can reach it: `sys.modules`, a function or a generator
        // of its code, a frame that runs it, or the host that loaded it.
        let running = self.frames.iter().map(|f| &self.modules[f.module as usize]);
        for module in self.modules.iter().filter(|m| m.pinned).chain(running) {
            self.heap.mark(module.object, &mut work);
        }
        for &r in self.types.iter().chain(&self.exc_types) {
            self.heap.mark_ref(r, &mut work);
        }
        self.heap.trace(&mut work, &self.modules);
    }

    /// Empties the places of the modules that nothing reaches any more, for new ones to take.
    fn free_dead_modules(&mut self) {
        for (index, module) in self.modules.iter_mut().enumerate() {
            let Value::Obj(object) = module.object else {
                continue;
            };
            if !self.heap.is_marked(object) {
                module.object = Value::Undefined;
                module.names = Vec::new();
                module.values = Vec::new();
                module.fallback = Vec::new();
                module.index = Default::default();
                module.package = None;
                // Under stress a place is never taken again, to catch what still points to it.
                if !self.heap.stress() {
                    self.free_modules.push(index as u32);
                }
            }
        }
    }

    /// Collects if a collection is due, and raises the error of a comparison that could not finish or
    /// of a heap that could not grow.
    /// The interpreter does it between two instructions, and native loops between two items: every
    /// live value must be reachable from the roots.
    #[inline]
    fn safepoint(&mut self) -> VmResult<()> {
        if self.heap.pending.get() {
            self.attend()?;
        }
        Ok(())
    }

    #[cold]
    fn attend(&mut self) -> VmResult<()> {
        if let Some(code) = self.heap.meter.take() {
            return Err(PyError::interrupt(code));
        }
        if self.heap.eq_overflow.replace(false) {
            return Err(ops::too_deep());
        }
        if self.heap.out_of_memory.replace(false) {
            return Err(error::error(ExcKind::MemoryError, "out of memory"));
        }
        self.collect_garbage();
        match self.heap.over_limit() {
            None => Ok(()),
            Some(Over::Limit) => Err(Self::memory_error()),
            Some(Over::Ceiling) => Err(PyError::out_of_memory_for_good()),
        }
    }

    fn memory_error() -> Box<PyError> {
        error::error(ExcKind::MemoryError, "")
    }

    /// Bounds the memory that the objects of scripts may take, in bytes: a script that goes over it
    /// gets a `MemoryError`. `None`, the default, sets no bound.
    pub fn set_memory_limit(&mut self, limit: Option<usize>) {
        self.heap.set_limit(limit);
    }

    /// Fails if one allocation of this size would go over the limit of memory.
    fn check_memory(&mut self, bytes: usize) -> VmResult<()> {
        if self.no_room_for(bytes) {
            return Err(Self::memory_error());
        }
        Ok(())
    }

    /// Whether one allocation of `bytes` more would go over the limit of memory. What the script
    /// has dropped since the last collection does not count, so before saying so the reachable
    /// objects are measured again. Nothing is freed here: native code may hold values that nothing
    /// else reaches, and the collection before the next instruction frees what was dropped.
    fn no_room_for(&mut self, bytes: usize) -> bool {
        if !self.heap.too_big(bytes) {
            return false;
        }
        self.mark_reachable();
        let held = self.heap.measure_marked();
        self.heap.over(held, bytes)
    }

    /// Whether native code that allocates on and on is really past the ceiling of memory, once
    /// what the script has dropped is left out.
    #[cold]
    fn ran_away(&mut self) -> bool {
        self.mark_reachable();
        self.heap.measure_marked();
        self.heap.runaway
    }

    /// Fails when a text that is being built, now this long, has no room in the limit of memory.
    fn built(&mut self, length: usize) -> VmResult<()> {
        if length > 1 << 16 {
            self.check_memory(length.saturating_mul(2))?;
        }
        Ok(())
    }

    /// The class of the files of `open`, made when first needed.
    fn file_class(&mut self, spec: &'static ClassSpec) -> ObjRef {
        match self.file_class {
            Some(class) => class,
            None => {
                let class = self.make_native_class(spec, "_io", None);
                self.file_class = Some(class);
                class
            }
        }
    }

    /// The name of the module whose code is running.
    fn running_module_name(&self) -> Rc<str> {
        self.frames
            .last()
            .and_then(|frame| self.module_text(frame.module, "__name__"))
            .unwrap_or_else(|| "__main__".into())
    }

    /// Collects after every allocation and never reuses freed memory: for tests of the collector.
    pub fn set_gc_stress(&mut self, stress: bool) {
        self.heap.set_stress(stress);
    }

    pub fn live_objects(&self) -> usize {
        self.heap.live_objects()
    }

    /// The most values native code has held at once, or a little more: for tests.
    pub fn root_capacity(&self) -> usize {
        self.roots.capacity()
    }

    /// Size of the heap's slab, in objects.
    pub fn heap_slots(&self) -> usize {
        self.heap.slots()
    }

    pub fn collections(&self) -> u64 {
        self.heap.collections()
    }

    // ----- Helpers for native code -----

    fn type_object(&self, id: TypeId) -> Value {
        Value::Obj(self.types[id as usize])
    }

    fn type_of(&self, value: Value) -> TypeId {
        use object::{Iter, ViewKind};
        match value {
            Value::Undefined => TypeId::Object,
            Value::None => TypeId::NoneType,
            Value::Bool(_) => TypeId::Bool,
            Value::Int(_) => TypeId::Int,
            Value::Float(_) => TypeId::Float,
            Value::Native(_) => TypeId::BuiltinFunction,
            Value::Obj(r) => match self.heap.get(r) {
                Object::Free => TypeId::Object,
                Object::Str(_) => TypeId::Str,
                Object::List(_) => TypeId::List,
                Object::Tuple(_) => TypeId::Tuple,
                Object::Dict(dict) => match dict.kind {
                    DictKind::Plain => TypeId::Dict,
                    DictKind::Default(_) => TypeId::DefaultDict,
                    DictKind::Ordered => TypeId::OrderedDict,
                    DictKind::Counter => TypeId::Counter,
                },
                Object::Deque(_) => TypeId::Deque,
                Object::TupleGetter(_) => TypeId::TupleGetter,
                Object::Set(set) if set.frozen => TypeId::FrozenSet,
                Object::Set(_) => TypeId::Set,
                Object::Range(_) => TypeId::Range,
                Object::Slice(_) => TypeId::Slice,
                Object::Cell(_) => TypeId::Cell,
                Object::Function(_) => TypeId::Function,
                Object::Generator(generator) => match generator.code.suspends {
                    Suspends::Coroutine => TypeId::Coroutine,
                    _ => TypeId::Generator,
                },
                Object::CoroutineWrapper(_) => TypeId::CoroutineWrapper,
                &Object::BoundMethod { function, .. } => match self.heap.object(function) {
                    Some(Object::Function(_)) => TypeId::Method,
                    _ => TypeId::BuiltinFunction,
                },
                Object::Property(_) => TypeId::Property,
                Object::StaticMethod(_) => TypeId::StaticMethod,
                Object::ClassMethod(_) => TypeId::ClassMethod,
                Object::Super(_) => TypeId::Super,
                Object::Class(_) => TypeId::Type,
                Object::Instance(_) => TypeId::Object,
                Object::NotImplemented => TypeId::NotImplementedType,
                Object::Module(_) => TypeId::Module,
                Object::MethodDescriptor { .. } => TypeId::MethodDescriptor,
                Object::View { kind, .. } => match kind {
                    ViewKind::Keys => TypeId::DictKeys,
                    ViewKind::Values => TypeId::DictValues,
                    ViewKind::Items => TypeId::DictItems,
                },
                Object::Iter(iter) => match iter {
                    Iter::Seq { object, .. } => match self.heap.get(*object) {
                        Object::Tuple(_) => TypeId::TupleIterator,
                        _ => TypeId::ListIterator,
                    },
                    Iter::SeqReverse { object, .. } => match self.heap.get(*object) {
                        Object::List(_) => TypeId::ListReverseIterator,
                        _ => TypeId::Reversed,
                    },
                    Iter::Str { string, .. } if self.is_ascii_str(*string) => {
                        TypeId::StrAsciiIterator
                    }
                    Iter::Str { .. } => TypeId::StrIterator,
                    Iter::Range { .. } => TypeId::RangeIterator,
                    Iter::Dict { kind, .. } => match kind {
                        ViewKind::Keys => TypeId::DictKeyIterator,
                        ViewKind::Values => TypeId::DictValueIterator,
                        ViewKind::Items => TypeId::DictItemIterator,
                    },
                    Iter::DictReverse { kind, .. } => match kind {
                        ViewKind::Keys => TypeId::DictReverseKeyIterator,
                        ViewKind::Values => TypeId::DictReverseValueIterator,
                        ViewKind::Items => TypeId::DictReverseItemIterator,
                    },
                    Iter::Set { .. } => TypeId::SetIterator,
                    Iter::Deque { .. } => TypeId::DequeIterator,
                    Iter::Enumerate { .. } => TypeId::Enumerate,
                    Iter::Zip { .. } => TypeId::Zip,
                    Iter::Map { .. } => TypeId::Map,
                    Iter::Filter { .. } => TypeId::Filter,
                    Iter::GetItem { .. } => TypeId::SeqIterator,
                    Iter::GetItemReverse { .. } => TypeId::Reversed,
                    Iter::Done(id) => *id,
                },
            },
        }
    }

    fn is_ascii_str(&self, string: ObjRef) -> bool {
        matches!(self.heap.get(string), Object::Str(s) if s.is_ascii())
    }

    /// The name of the class of a value, as the error messages give it.
    fn type_name(&self, value: Value) -> Cow<'static, str> {
        match self.instance_class(value) {
            Some(class) => Cow::Owned(self.class(class).name.to_string()),
            // The errors of CPython name the containers of `collections` with their module.
            None => Cow::Borrowed(match self.type_of(value) {
                TypeId::Deque => "collections.deque",
                TypeId::DefaultDict => "collections.defaultdict",
                TypeId::OrderedDict => "collections.OrderedDict",
                id => id.name(),
            }),
        }
    }

    fn tuple(&mut self, items: Vec<Value>) -> Value {
        if items.is_empty() {
            self.empty_tuple
        } else {
            self.heap.value(Object::Tuple(items.into()))
        }
    }

    fn list(&mut self, items: Vec<Value>) -> Value {
        self.heap.value(Object::List(items))
    }

    fn string(&mut self, text: impl Into<Rc<str>>) -> Value {
        self.heap.string(text)
    }
}
