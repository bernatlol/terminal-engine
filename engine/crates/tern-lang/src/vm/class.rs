//! Classes and instances. Every type is a class object in the heap: the built-in types and the
//! built-in exceptions are created with the machine, and their attributes cannot be changed.
//!
//! An instance holds its class and its attributes. An instance of an exception class also holds the
//! data of an exception (see [`super::exceptions`]).

use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;

use super::Vm;
use super::error::ExcKind;
use super::exceptions::ExcData;
use super::heap::Heap;
use super::object::{Object, TypeId};
use super::value::{ObjRef, Value};

/// An interned attribute name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Symbol(u32);

/// The interner of attribute names. A name that is only looked up is not added, so `getattr` with
/// new names does not make the table grow.
#[derive(Debug, Default)]
pub struct Symbols {
    names: Vec<Rc<str>>,
    index: HashMap<Rc<str>, Symbol>,
    /// How many times [`Symbols::changed`] was called.
    changes: u64,
    /// What the names take. They are never freed, so they count against the limit of memory.
    bytes: usize,
    /// For each name, how many times a class has had it written or deleted: what the inline caches
    /// check ([`super::cache`]).
    epochs: Vec<u64>,
}

impl Symbols {
    pub fn intern(&mut self, name: &str) -> Symbol {
        if let Some(&symbol) = self.index.get(name) {
            return symbol;
        }
        let symbol = Symbol(u32::try_from(self.names.len()).expect("fewer than 2^32 names"));
        let name: Rc<str> = name.into();
        self.names.push(name.clone());
        self.epochs.push(0);
        // The text, and what it takes in the list, the map and the counts of changes.
        self.bytes += name.len() + 80;
        self.index.insert(name, symbol);
        symbol
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn lookup(&self, name: &str) -> Option<Symbol> {
        self.index.get(name).copied()
    }

    pub fn name(&self, symbol: Symbol) -> &Rc<str> {
        &self.names[symbol.0 as usize]
    }

    pub fn epoch(&self, symbol: Symbol) -> u64 {
        self.epochs[symbol.0 as usize]
    }

    /// To call whenever a class of the program has the name written or deleted.
    pub fn changed(&mut self, symbol: Symbol) {
        self.epochs[symbol.0 as usize] += 1;
        self.changes += 1;
    }

    pub fn changes(&self) -> u64 {
        self.changes
    }
}

/// From this many attributes on, they are also indexed by name.
const LINEAR: usize = 16;

/// The attributes of a class or of an instance, in the order they were first set.
#[derive(Debug, Default)]
pub struct Attrs {
    entries: Vec<(Symbol, Value)>,
    /// Where each name is, once there are many: a search of them all would be too slow.
    index: Option<HashMap<Symbol, usize>>,
}

impl Attrs {
    fn position(&self, name: Symbol) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(&name).copied(),
            None => self.entries.iter().position(|&(n, _)| n == name),
        }
    }

    fn reindex(&mut self) {
        self.index = (self.entries.len() > LINEAR).then(|| {
            let names = self.entries.iter().enumerate().map(|(i, &(n, _))| (n, i));
            names.collect()
        });
    }

    pub fn get(&self, name: Symbol) -> Option<Value> {
        self.position(name).map(|at| self.entries[at].1)
    }

    /// `get` that tries `position` first, and leaves there where the name is.
    #[inline]
    pub fn get_at(&self, name: Symbol, position: &mut u32) -> Option<Value> {
        match self.entries.get(*position as usize) {
            Some(&(found, value)) if found == name => Some(value),
            _ => {
                let at = self.position(name)?;
                *position = at as u32;
                Some(self.entries[at].1)
            }
        }
    }

    /// `set` that tries `position` first. Returns by how many bytes the attributes grew.
    #[inline]
    pub fn set_at(&mut self, name: Symbol, value: Value, position: &mut u32) -> usize {
        if let Some(entry) = self.entries.get_mut(*position as usize)
            && entry.0 == name
        {
            entry.1 = value;
            return 0;
        }
        let before = self.size_in_bytes();
        self.set(name, value);
        *position = self.position(name).unwrap_or_default() as u32;
        self.size_in_bytes().saturating_sub(before)
    }

    pub fn set(&mut self, name: Symbol, value: Value) {
        if let Some(at) = self.position(name) {
            self.entries[at].1 = value;
            return;
        }
        self.entries.push((name, value));
        match &mut self.index {
            Some(index) => {
                index.insert(name, self.entries.len() - 1);
            }
            None => self.reindex(),
        }
    }

    /// Removes an attribute; false when there is none of that name.
    pub fn remove(&mut self, name: Symbol) -> bool {
        let at = self.position(name);
        if let Some(at) = at {
            self.entries.remove(at);
            self.reindex();
        }
        at.is_some()
    }

    pub fn names(&self) -> impl Iterator<Item = Symbol> + '_ {
        self.entries.iter().map(|&(name, _)| name)
    }

    pub fn values(&self) -> impl Iterator<Item = Value> + '_ {
        self.entries.iter().map(|&(_, value)| value)
    }

    pub(super) fn entries_mut(&mut self) -> impl Iterator<Item = (Symbol, &mut Value)> {
        self.entries.iter_mut().map(|(name, value)| (*name, value))
    }

    pub fn size_in_bytes(&self) -> usize {
        let index = self.index.as_ref().map_or(0, |i| i.capacity() * 24);
        self.entries.capacity() * size_of::<(Symbol, Value)>() + index
    }
}

/// What the instances of a class are made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// A plain object with attributes.
    Object,
    /// A built-in type, with its own representation.
    Builtin(TypeId),
    /// An exception; the built-in exception that the class is, or derives from.
    Exception(ExcKind),
    /// A native class of the host, or a class derived from one.
    Native(u32),
    /// A class made by `collections.namedtuple`, or derived from one: its objects are tuples.
    NamedTuple,
}

#[derive(Debug)]
pub struct Class {
    pub name: Rc<str>,
    /// The name with the classes and functions it is defined in.
    pub qualname: Rc<str>,
    /// `builtins`, or the name of the module that defines it.
    pub module: Rc<str>,
    /// Whether the machine made it: then its attributes cannot be changed.
    pub builtin: bool,
    /// Tells this class from every other one, also from one that takes its place in the heap: 0
    /// for the built-in classes.
    pub number: u64,
    pub layout: Layout,
    /// The class itself and then its ancestors, down to `object`.
    pub mro: Box<[ObjRef]>,
    pub attrs: Attrs,
    /// The class of this class, when it is not `type`: its special methods answer for the class
    /// itself. Only `enum` uses it.
    pub meta: Option<ObjRef>,
}

impl Class {
    pub fn is_builtin(&self) -> bool {
        self.builtin
    }
}

#[derive(Debug)]
pub struct Instance {
    pub class: ObjRef,
    pub attrs: Attrs,
    /// Only in instances of exception classes.
    pub exc: Option<Box<ExcData>>,
    /// The value of Rust that an object of a native class carries, and its size.
    pub payload: Option<Box<dyn Any>>,
    pub payload_bytes: usize,
    /// Values that the host asked the object to keep alive.
    pub kept: Vec<Value>,
    /// What bind hooks gave the object, each with the class attribute it was given for.
    pub bound: Vec<(Value, Value)>,
}

/// Creates a built-in class whose ancestors are those of `base`.
fn builtin_class(heap: &mut Heap, name: &str, layout: Layout, base: Option<ObjRef>) -> ObjRef {
    let ancestors: Vec<ObjRef> = match base.map(|b| heap.get(b)) {
        Some(Object::Class(base)) => base.mro.to_vec(),
        _ => Vec::new(),
    };
    let name: Rc<str> = name.into();
    let class = heap.alloc(Object::Class(Box::new(Class {
        name: name.clone(),
        qualname: name,
        module: "builtins".into(),
        builtin: true,
        number: 0,
        layout,
        mro: Box::default(),
        attrs: Attrs::default(),
        meta: None,
    })));
    let mro: Vec<ObjRef> = std::iter::once(class).chain(ancestors).collect();
    if let Object::Class(data) = heap.get_mut(class) {
        data.mro = mro.into_boxed_slice();
    }
    class
}

/// The classes of the built-in types, indexed by [`TypeId`], and of the built-in exceptions, indexed
/// by [`ExcKind`].
pub(super) fn builtin_classes(heap: &mut Heap) -> (Vec<ObjRef>, Vec<ObjRef>) {
    let object = builtin_class(heap, TypeId::Object.name(), Layout::Object, None);
    let mut types: Vec<ObjRef> = Vec::with_capacity(TypeId::ALL.len());
    for id in TypeId::ALL {
        let class = if id == TypeId::Object {
            object
        } else {
            builtin_class(heap, id.name(), Layout::Builtin(id), Some(object))
        };
        types.push(class);
    }
    for id in TypeId::ALL {
        let class = types[id as usize];
        if let Object::Class(data) = heap.get_mut(class) {
            data.module = id.module().into();
        }
    }
    // The kinds of `dict` inherit from it.
    let dict = types[TypeId::Dict as usize];
    for id in [TypeId::DefaultDict, TypeId::OrderedDict, TypeId::Counter] {
        let class = types[id as usize];
        if let Object::Class(data) = heap.get_mut(class) {
            data.mro = Box::new([class, dict, object]);
        }
    }
    // `bool` inherits from `int`.
    let int = types[TypeId::Int as usize];
    let bool_class = types[TypeId::Bool as usize];
    if let Object::Class(data) = heap.get_mut(bool_class) {
        data.mro = Box::new([bool_class, int, object]);
    }
    let mut exceptions: Vec<ObjRef> = Vec::with_capacity(ExcKind::ALL.len());
    for &kind in ExcKind::ALL {
        // A parent is listed before its children.
        let base = kind.parent().map_or(object, |p| exceptions[p as usize]);
        let class = builtin_class(heap, kind.name(), Layout::Exception(kind), Some(base));
        exceptions.push(class);
    }
    (types, exceptions)
}

impl Vm {
    pub(super) fn class(&self, class: ObjRef) -> &Class {
        match self.heap.get(class) {
            Object::Class(class) => class,
            _ => unreachable!("the object is a class"),
        }
    }

    /// The class that a value names, if it is one.
    pub(super) fn as_class(&self, value: Value) -> Option<(ObjRef, &Class)> {
        match value {
            Value::Obj(r) => match self.heap.get(r) {
                Object::Class(class) => Some((r, class)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The class of any value: what `type(value)` returns.
    pub(super) fn class_of(&self, value: Value) -> ObjRef {
        match self.instance_class(value) {
            Some(class) => class,
            None => self.types[self.type_of(value) as usize],
        }
    }

    pub(super) fn is_subclass(&self, class: ObjRef, base: ObjRef) -> bool {
        self.class(class).mro.contains(&base)
    }

    pub(super) fn instance(&self, value: Value) -> Option<&Instance> {
        match self.heap.object(value) {
            Some(Object::Instance(instance)) => Some(instance),
            _ => None,
        }
    }

    pub(super) fn instance_mut(&mut self, value: Value) -> Option<&mut Instance> {
        match value {
            Value::Obj(r) => match self.heap.get_mut(r) {
                Object::Instance(instance) => Some(instance),
                _ => None,
            },
            _ => None,
        }
    }

    /// The symbol of a name that the program gives to an attribute while it runs.
    pub(super) fn attribute_symbol(&mut self, name: &str) -> Symbol {
        let before = self.symbols.bytes();
        let symbol = self.symbols.intern(name);
        let grown = self.symbols.bytes() - before;
        if grown > 0 {
            self.heap.grew(grown);
        }
        symbol
    }

    /// Sets an attribute in the dictionary of an instance.
    pub(super) fn set_instance_attribute(&mut self, object: Value, name: &str, value: Value) {
        let symbol = self.attribute_symbol(name);
        if let Some(instance) = self.instance_mut(object) {
            let before = instance.attrs.size_in_bytes();
            instance.attrs.set(symbol, value);
            let after = instance.attrs.size_in_bytes();
            self.heap.grew(after.saturating_sub(before));
        }
    }

    /// An attribute of the dictionary of an instance.
    pub(super) fn instance_attribute(&self, object: Value, name: &str) -> Option<Value> {
        let symbol = self.symbols.lookup(name)?;
        self.instance(object)?.attrs.get(symbol)
    }

    /// A new instance without attributes.
    pub(super) fn new_instance(&mut self, class: ObjRef, exc: Option<Box<ExcData>>) -> Value {
        self.heap.value(Object::Instance(Box::new(Instance {
            class,
            attrs: Attrs::default(),
            exc,
            payload: None,
            payload_bytes: 0,
            kept: Vec::new(),
            bound: Vec::new(),
        })))
    }
}
