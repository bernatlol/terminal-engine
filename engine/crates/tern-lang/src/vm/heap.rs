//! The heap: a slab of objects addressed by [`ObjRef`], collected by mark and sweep.
//!
//! Allocating never collects. The interpreter collects between two instructions, and a native loop
//! over an iterator between two items (`Vm::next_in_loop`), when every live value is reachable from the
//! roots: native code that keeps new objects across a call into Tern, or across such a loop, puts them
//! in the root list of the VM.
//!
//! Special methods make much of that native code run the program: comparing, hashing, printing, truth,
//! `len`, iterating, subscripts and attributes can all call into Tern. So a value that Rust holds across
//! any of them must be on the stack or in `roots`, a walk over a container that such a call could change
//! reads it by position again after each step (or roots a copy), and an operation that probes a table
//! checks afterwards that the table is as it was.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::ModuleData;
use super::class::Symbol;
use super::dict::DictKind;
use super::hash::Secrets;
use super::meter::Meter;
use super::object::{Iter, Object, PyStr, Text};
use super::value::{ObjRef, Value};

/// Collect at least this often, in bytes allocated.
const MIN_THRESHOLD: usize = 4 << 20;
/// The bit of [`Heap::marks`] that the collector sets on what it reaches.
const MARKED: u8 = 1;
/// The bit of [`Heap::marks`] of a slot that was filled since the last collection.
const YOUNG: u8 = 2;
/// Slots of the slab kept free in advance. When it cannot grow by that much, the script fails at its
/// next instruction, while there is still room for what it allocates until then.
const HEADROOM: usize = 4096;

#[derive(Debug, Default)]
pub struct Heap {
    objects: Vec<Object>,
    /// [`MARKED`] and [`YOUNG`] of each slot.
    marks: Vec<u8>,
    free: Vec<u32>,
    live: usize,
    /// Estimated bytes of the live objects, as of the last collection.
    live_bytes: usize,
    /// Estimated bytes allocated since the last collection.
    allocated: usize,
    threshold: usize,
    /// Set when the interpreter has something to do before its next instruction: collect, or raise
    /// the error that [`Heap::eq_overflow`] or [`Heap::out_of_memory`] stands for. Comparing keys
    /// only borrows the heap, hence the cells.
    pub(crate) pending: Cell<bool>,
    /// A comparison of keys went deeper than the limit and could not answer.
    pub(crate) eq_overflow: Cell<bool>,
    /// The slab could not grow.
    pub(crate) out_of_memory: Cell<bool>,
    /// Collect after every allocation, and never reuse a freed slot, to catch missing roots.
    stress: bool,
    collections: u64,
    /// How deep the equality of keys is in nested containers.
    pub(crate) eq_depth: Cell<u32>,
    /// The most bytes the objects may take, or 0 for no limit.
    limit: usize,
    /// A script that went over the limit was told: it is not told again until it is well under.
    told: bool,
    /// Native code that does not let the collector run has allocated past the ceiling.
    pub(crate) runaway: bool,
    /// Bytes that are kept outside the objects: the names of attributes.
    outside: usize,
    /// The steps of the script, and the hook of the host that may stop it.
    pub(crate) meter: Meter,
    /// The names `__hash__` and `__eq__`: a class of named tuples that defines one of them decides
    /// how its objects work as keys.
    pub(super) key_names: Option<[Symbol; 2]>,
    /// The keys of the hashes.
    pub(super) secrets: Secrets,
}

/// How far over its limit of memory a script is.
pub(crate) enum Over {
    /// Over it: the script is told, and has a quarter of the limit more to do something.
    Limit,
    /// Over that too: the script cannot go on.
    Ceiling,
}

fn object_size(object: &Object) -> usize {
    let payload = match object {
        Object::Str(s) => s.held_bytes(),
        Object::List(items) => items.capacity() * size_of::<Value>(),
        Object::Tuple(items) => items.len() * size_of::<Value>(),
        Object::Deque(deque) => deque.items.capacity() * size_of::<Value>(),
        Object::Dict(dict) => dict.size_in_bytes(),
        Object::Set(set) => set.size_in_bytes(),
        Object::Class(class) => size_of_val(&**class) + class.attrs.size_in_bytes(),
        Object::Generator(generator) => {
            size_of_val(&**generator) + generator.saved.capacity() * size_of::<Value>()
        }
        Object::Instance(instance) => {
            let traceback = instance.exc.as_ref().map_or(0, |e| e.traceback_bytes());
            let kept = instance.kept.capacity() * size_of::<Value>()
                + instance.bound.capacity() * size_of::<(Value, Value)>();
            size_of_val(&**instance)
                + instance.attrs.size_in_bytes()
                + traceback
                + instance.payload_bytes
                + kept
        }
        Object::Module(module) => size_of_val(&**module) + module.attrs.size_in_bytes(),
        _ => 32,
    };
    size_of::<Object>() + payload
}

impl Heap {
    pub fn new() -> Heap {
        Heap {
            threshold: MIN_THRESHOLD,
            secrets: Secrets::of_process(),
            ..Heap::default()
        }
    }

    /// Bounds the memory of the objects; `None` removes the bound.
    pub fn set_limit(&mut self, limit: Option<usize>) {
        self.limit = limit.map_or(0, |limit| limit.max(1));
        self.told = false;
        self.runaway = false;
        self.threshold = self.next_threshold(self.live_bytes);
        self.pending.set(true);
    }

    /// The most that may survive a collection: the limit and a quarter of it.
    fn ceiling(&self) -> usize {
        self.limit.saturating_add(self.limit / 4)
    }

    /// How many bytes may be allocated before the next collection: with a limit, no more than
    /// what is left of it, but never so little that collecting is all the program does.
    fn next_threshold(&self, live: usize) -> usize {
        let threshold = live.max(MIN_THRESHOLD);
        match self.limit {
            0 => threshold,
            limit => threshold.min(limit.saturating_sub(live).max(limit / 16).max(1)),
        }
    }

    /// Whether the objects that survived a collection are more than the limit allows, and the
    /// script has to hear of it.
    pub fn over_limit(&mut self) -> Option<Over> {
        let limit = self.limit;
        if limit == 0 {
            return None;
        }
        if self.live_bytes <= limit {
            if self.live_bytes <= limit - limit / 8 {
                self.told = false;
            }
            return None;
        }
        // Handling the error takes some memory too: a quarter more is allowed for it. A script
        // that has not heard yet is told first, however far a list or a dictionary that grows
        // by doubling took it at once.
        if !std::mem::replace(&mut self.told, true) {
            return Some(Over::Limit);
        }
        (self.live_bytes > self.ceiling()).then_some(Over::Ceiling)
    }

    /// Whether one allocation of `bytes` more would go over the limit. Small ones are left to the
    /// collector to count.
    pub fn too_big(&self, bytes: usize) -> bool {
        self.limit != 0
            && bytes > self.limit / 16
            && bytes.saturating_add(self.live_bytes) > self.limit
    }

    /// Counts again the objects that are marked, and clears the marks: what a collection would
    /// keep, without freeing anything. Returns the bytes of all of them. Those that were already
    /// there at the last collection become the live bytes, since what was allocated later is
    /// counted apart, and a collection is due before the next instruction.
    pub(crate) fn measure_marked(&mut self) -> usize {
        let (mut old, mut young) = (self.outside, 0);
        for (object, marked) in self.objects.iter().zip(&mut self.marks) {
            if *marked & MARKED != 0 {
                *marked &= !MARKED;
                match *marked & YOUNG {
                    0 => old += object_size(object),
                    _ => young += object_size(object),
                }
            }
        }
        self.live_bytes = old;
        self.runaway = self.runaway && old.saturating_add(self.allocated) > self.ceiling();
        self.pending.set(true);
        old + young
    }

    /// Whether `bytes` more would go over the limit of memory when the reachable objects take
    /// `held`.
    pub(crate) fn over(&self, held: usize, bytes: usize) -> bool {
        self.limit != 0 && bytes.saturating_add(held) > self.limit
    }

    /// Counts work of native code. True when the script is to stop, which happens before its next
    /// instruction.
    #[inline]
    pub(crate) fn charge(&self, steps: usize) -> bool {
        let stop = self.meter.count(steps);
        if stop {
            self.pending.set(true);
        }
        stop
    }

    pub(crate) fn set_outside(&mut self, bytes: usize) {
        self.outside = bytes;
    }

    pub(crate) fn stress(&self) -> bool {
        self.stress
    }

    pub fn set_stress(&mut self, stress: bool) {
        self.stress = stress;
        if stress {
            self.pending.set(true);
        }
    }

    /// Estimated bytes of the live objects, and of what was allocated since the last collection.
    pub fn bytes(&self) -> (usize, usize) {
        (self.live_bytes, self.allocated)
    }

    /// Whether the collection that is running has found the object alive.
    pub(crate) fn is_marked(&self, r: ObjRef) -> bool {
        self.marks[r.0 as usize] & MARKED != 0
    }

    /// Objects that are allocated and not freed.
    pub fn live_objects(&self) -> usize {
        self.live
    }

    /// Slots of the slab, used or free.
    pub fn slots(&self) -> usize {
        self.objects.len()
    }

    pub fn collections(&self) -> u64 {
        self.collections
    }

    /// Every object of the heap, the unreachable ones that no collection has freed among them.
    pub(super) fn objects(&self) -> impl Iterator<Item = (ObjRef, &Object)> {
        self.objects
            .iter()
            .enumerate()
            .filter(|(_, object)| !matches!(object, Object::Free))
            .map(|(slot, object)| (ObjRef(slot as u32), object))
    }

    /// Rewrites every reference that objects hold to the keys of `map`. The keys of dictionaries
    /// and sets are rewritten too, without moving: the caller builds those that change again.
    /// The names of the class attributes that changed go to `renamed`.
    pub(super) fn replace_references(
        &mut self,
        map: &HashMap<ObjRef, Value>,
        renamed: &mut HashSet<Symbol>,
    ) {
        let value = |value: &mut Value| {
            if let Value::Obj(r) = *value
                && let Some(&to) = map.get(&r)
            {
                *value = to;
            }
        };
        // A slot that only holds objects of one kind, which the caller checked.
        let reference = |r: &mut ObjRef| {
            if let Some(&Value::Obj(to)) = map.get(r) {
                *r = to;
            }
        };
        for object in &mut self.objects {
            match object {
                Object::Free
                | Object::Str(_)
                | Object::Range(_)
                | Object::TupleGetter(_)
                | Object::NotImplemented => {}
                Object::Class(class) => {
                    class.mro.iter_mut().for_each(reference);
                    for (name, attribute) in class.attrs.entries_mut() {
                        if matches!(*attribute, Value::Obj(r) if map.contains_key(&r)) {
                            renamed.insert(name);
                        }
                        value(attribute);
                    }
                    if let Some(meta) = &mut class.meta {
                        reference(meta);
                    }
                }
                Object::Instance(instance) => {
                    reference(&mut instance.class);
                    instance.attrs.entries_mut().for_each(|(_, v)| value(v));
                    instance.kept.iter_mut().for_each(value);
                    for (member, bound) in &mut instance.bound {
                        value(member);
                        value(bound);
                    }
                    if let Some(exception) = &mut instance.exc {
                        exception.values_mut().for_each(value);
                    }
                }
                Object::List(items) => items.iter_mut().for_each(value),
                Object::Tuple(tuple) => {
                    tuple.items.iter_mut().for_each(value);
                    if let Some(class) = &mut tuple.class {
                        reference(class);
                    }
                    // What it hashes to may follow from what was replaced.
                    tuple.hash.set(0);
                    tuple.height.set(0);
                    tuple.custom.set(0);
                }
                Object::Dict(dict) => {
                    dict.entries_mut().for_each(|(k, v)| {
                        value(k);
                        value(v);
                    });
                    if let DictKind::Default(factory) = &mut dict.kind {
                        value(factory);
                    }
                }
                Object::Deque(deque) => deque.items.iter_mut().for_each(value),
                Object::Set(set) => set.keys_mut().for_each(value),
                Object::Slice(parts) => parts.iter_mut().for_each(value),
                Object::Cell(content) => value(content),
                Object::Function(function) => {
                    function.defaults.iter_mut().for_each(value);
                    function.kwdefaults.iter_mut().for_each(value);
                    function.closure.iter_mut().for_each(reference);
                    if let Some(attributes) = &mut function.attributes {
                        attributes.entries_mut().for_each(|(_, v)| value(v));
                    }
                }
                Object::BoundMethod { receiver, function } => {
                    value(receiver);
                    value(function);
                }
                Object::View { dict, .. } => reference(dict),
                Object::Property(property) => {
                    value(&mut property.get);
                    value(&mut property.set);
                    value(&mut property.delete);
                    value(&mut property.doc);
                    value(&mut property.name);
                }
                Object::MethodDescriptor { class, .. } => reference(class),
                Object::Module(module) => module.attrs.entries_mut().for_each(|(_, v)| value(v)),
                Object::CoroutineWrapper(coroutine) => reference(coroutine),
                Object::Generator(generator) => {
                    value(&mut generator.function);
                    value(&mut generator.handled);
                    generator.saved.iter_mut().for_each(value);
                }
                Object::StaticMethod(function) | Object::ClassMethod(function) => value(function),
                Object::Super(proxy) => {
                    reference(&mut proxy.class);
                    value(&mut proxy.object);
                    reference(&mut proxy.object_class);
                }
                Object::Iter(iter) => match iter {
                    Iter::Seq { object, .. } | Iter::SeqReverse { object, .. } => reference(object),
                    Iter::Dict { dict, .. } | Iter::DictReverse { dict, .. } => reference(dict),
                    Iter::Set { set, .. } => reference(set),
                    Iter::Deque { deque, .. } => reference(deque),
                    Iter::Enumerate { inner, .. } => value(inner),
                    Iter::Zip { inners, .. } => inners.iter_mut().for_each(value),
                    Iter::Map {
                        function, inners, ..
                    } => {
                        value(function);
                        inners.iter_mut().for_each(value);
                    }
                    Iter::Filter { function, inner } => {
                        value(function);
                        value(inner);
                    }
                    Iter::Str { string, .. } => reference(string),
                    Iter::GetItem { object, .. } | Iter::GetItemReverse { object, .. } => {
                        value(object);
                    }
                    Iter::Range { .. } | Iter::Done(_) => {}
                },
            }
        }
    }

    pub fn alloc(&mut self, object: Object) -> ObjRef {
        self.allocated += match &object {
            Object::Str(s) => size_of::<Object>() + s.new_bytes(),
            other => object_size(other),
        };
        self.live += 1;
        if self.stress || self.allocated >= self.threshold {
            self.collection_due();
        }
        match self.free.pop() {
            Some(slot) => {
                self.objects[slot as usize] = object;
                self.marks[slot as usize] = YOUNG;
                ObjRef(slot)
            }
            None => {
                if self.objects.capacity() - self.objects.len() <= HEADROOM
                    && (self.objects.try_reserve(HEADROOM + 1).is_err()
                        || self.marks.try_reserve(HEADROOM + 1).is_err())
                {
                    self.out_of_memory.set(true);
                    self.pending.set(true);
                }
                let slot = u32::try_from(self.objects.len()).expect("fewer than 2^32 objects");
                self.objects.push(object);
                self.marks.push(YOUNG);
                ObjRef(slot)
            }
        }
    }

    /// Counts memory that a container took after it was allocated. Without this a program that fills
    /// lists and drops them would allocate few objects, so it would rarely collect, and the garbage
    /// would grow without limit.
    #[inline]
    pub fn grew(&mut self, bytes: usize) {
        self.allocated = self.allocated.saturating_add(bytes);
        if self.allocated >= self.threshold {
            self.collection_due();
        }
    }

    fn collection_due(&mut self) {
        self.pending.set(true);
        // Native code that allocates on and on is stopped by its own loops, which look at this.
        if self.limit != 0
            && self.allocated > self.limit / 8
            && self.live_bytes.saturating_add(self.allocated) > self.ceiling()
        {
            self.runaway = true;
        }
    }

    /// `a + b` of two strings.
    pub fn concat(&mut self, a: Value, b: Value) -> Value {
        let (Some(Object::Str(x)), Some(Object::Str(y))) = (self.object(a), self.object(b)) else {
            unreachable!("both values are strings");
        };
        // Adding nothing gives the other string itself, as in CPython.
        if y.is_empty() {
            return a;
        }
        if x.is_empty() {
            return b;
        }
        let (text, taken) = PyStr::concat(x, y);
        let value = self.value(Object::Str(text));
        self.grew(taken);
        self.charge(taken / 64);
        value
    }

    pub fn value(&mut self, object: Object) -> Value {
        Value::Obj(self.alloc(object))
    }

    pub fn string(&mut self, text: impl Into<Rc<str>>) -> Value {
        self.value(Object::Str(PyStr::new(text.into())))
    }

    #[inline]
    pub fn get(&self, r: ObjRef) -> &Object {
        let object = &self.objects[r.0 as usize];
        debug_assert!(!matches!(object, Object::Free), "use of a freed object");
        object
    }

    #[inline]
    pub fn get_mut(&mut self, r: ObjRef) -> &mut Object {
        let object = &mut self.objects[r.0 as usize];
        debug_assert!(!matches!(object, Object::Free), "use of a freed object");
        object
    }

    /// The object behind a value, if it is not an immediate.
    #[inline]
    pub fn object(&self, value: Value) -> Option<&Object> {
        match value {
            Value::Obj(r) => Some(self.get(r)),
            _ => None,
        }
    }

    /// The item of a list or a tuple at an index, counted from the end when negative. `None` for
    /// other objects, named tuples among them, since their classes may say otherwise, and for an
    /// index out of range.
    #[inline]
    pub fn item(&self, r: ObjRef, index: i64) -> Option<Value> {
        let items: &[Value] = match self.get(r) {
            Object::List(items) => items,
            Object::Tuple(items) if items.class.is_none() => items,
            _ => return None,
        };
        let index = if index < 0 {
            index.checked_add(items.len() as i64)?
        } else {
            index
        };
        items.get(usize::try_from(index).ok()?).copied()
    }

    /// The text of a value that is a string.
    #[inline]
    pub fn as_str(&self, value: Value) -> Option<Text> {
        match self.object(value) {
            Some(Object::Str(s)) => Some(s.text()),
            _ => None,
        }
    }

    // ----- Collection -----

    pub(crate) fn mark(&mut self, value: Value, work: &mut Vec<ObjRef>) {
        if let Value::Obj(r) = value {
            self.mark_ref(r, work);
        }
    }

    pub(crate) fn mark_ref(&mut self, r: ObjRef, work: &mut Vec<ObjRef>) {
        let marked = &mut self.marks[r.0 as usize];
        if *marked & MARKED == 0 {
            *marked |= MARKED;
            work.push(r);
        }
    }

    /// Marks everything reachable from the objects in `work`, without recursion. The globals of
    /// `modules` are reached through their objects and through the functions of their code.
    pub(super) fn trace(&mut self, work: &mut Vec<ObjRef>, modules: &[ModuleData]) {
        let Heap { objects, marks, .. } = self;
        while let Some(r) = work.pop() {
            let mut visit = |value: Value| {
                if let Value::Obj(r) = value {
                    let marked = &mut marks[r.0 as usize];
                    if *marked & MARKED == 0 {
                        *marked |= MARKED;
                        work.push(r);
                    }
                }
            };
            match &objects[r.0 as usize] {
                Object::Free => debug_assert!(false, "a freed object is still referenced"),
                Object::Str(_) | Object::Range(_) => {}
                Object::Class(class) => {
                    class.mro.iter().for_each(|&c| visit(Value::Obj(c)));
                    class.attrs.values().for_each(&mut visit);
                    if let Some(meta) = class.meta {
                        visit(Value::Obj(meta));
                    }
                }
                Object::Instance(instance) => {
                    visit(Value::Obj(instance.class));
                    instance.attrs.values().for_each(&mut visit);
                    instance.kept.iter().for_each(|&v| visit(v));
                    for &(member, value) in &instance.bound {
                        visit(member);
                        visit(value);
                    }
                    if let Some(exception) = &instance.exc {
                        exception.values().for_each(&mut visit);
                    }
                }
                Object::List(items) => items.iter().for_each(|&v| visit(v)),
                Object::Tuple(items) => {
                    items.iter().for_each(|&v| visit(v));
                    if let Some(class) = items.class {
                        visit(Value::Obj(class));
                    }
                }
                Object::Dict(dict) => {
                    dict.iter().for_each(|(k, v)| {
                        visit(k);
                        visit(v);
                    });
                    if let DictKind::Default(factory) = dict.kind {
                        visit(factory);
                    }
                }
                Object::Deque(deque) => deque.items.iter().for_each(|&v| visit(v)),
                Object::TupleGetter(_) => {}
                Object::Set(set) => set.iter().for_each(visit),
                Object::Slice(parts) => parts.iter().for_each(|&v| visit(v)),
                Object::Cell(value) => visit(*value),
                Object::Function(function) => {
                    visit(modules[function.module as usize].object);
                    function.defaults.iter().for_each(|&v| visit(v));
                    function.kwdefaults.iter().for_each(|&v| visit(v));
                    function.closure.iter().for_each(|&c| visit(Value::Obj(c)));
                    if let Some(attributes) = &function.attributes {
                        attributes.iter().for_each(|(k, v)| {
                            visit(k);
                            visit(v);
                        });
                    }
                }
                Object::BoundMethod { receiver, function } => {
                    visit(*receiver);
                    visit(*function);
                }
                Object::View { dict, .. } => visit(Value::Obj(*dict)),
                Object::Property(property) => {
                    let property = **property;
                    [
                        property.get,
                        property.set,
                        property.delete,
                        property.doc,
                        property.name,
                    ]
                    .into_iter()
                    .for_each(&mut visit);
                }
                Object::NotImplemented => {}
                Object::MethodDescriptor { class, .. } => visit(Value::Obj(*class)),
                Object::Module(module) => {
                    module.attrs.values().for_each(&mut visit);
                    if let Some(index) = module.script {
                        modules[index as usize]
                            .values
                            .iter()
                            .for_each(|&v| visit(v));
                    }
                }
                Object::CoroutineWrapper(coroutine) => visit(Value::Obj(*coroutine)),
                Object::Generator(generator) => {
                    visit(modules[generator.module as usize].object);
                    visit(generator.function);
                    visit(generator.handled);
                    generator.saved.iter().for_each(|&v| visit(v));
                }
                Object::StaticMethod(value) | Object::ClassMethod(value) => visit(*value),
                Object::Super(proxy) => {
                    visit(Value::Obj(proxy.class));
                    visit(proxy.object);
                    visit(Value::Obj(proxy.object_class));
                }
                Object::Iter(iter) => match iter {
                    Iter::Seq { object, .. } | Iter::SeqReverse { object, .. } => {
                        visit(Value::Obj(*object));
                    }
                    Iter::Dict { dict, .. } | Iter::DictReverse { dict, .. } => {
                        visit(Value::Obj(*dict));
                    }
                    Iter::Set { set, .. } => visit(Value::Obj(*set)),
                    Iter::Deque { deque, .. } => visit(Value::Obj(*deque)),
                    Iter::Enumerate { inner, .. } => visit(*inner),
                    Iter::Zip { inners, .. } => inners.iter().for_each(|&v| visit(v)),
                    Iter::Map {
                        function, inners, ..
                    } => {
                        visit(*function);
                        inners.iter().for_each(|&v| visit(v));
                    }
                    Iter::Filter { function, inner } => {
                        visit(*function);
                        visit(*inner);
                    }
                    Iter::Str { string, .. } => visit(Value::Obj(*string)),
                    Iter::GetItem { object, .. } | Iter::GetItemReverse { object, .. } => {
                        visit(*object);
                    }
                    Iter::Range { .. } | Iter::Done(_) => {}
                },
            }
        }
    }

    /// Frees the objects that were not marked, and clears the marks.
    pub(crate) fn sweep(&mut self) {
        let mut live = 0;
        let mut bytes = self.outside;
        for (slot, (object, marked)) in self.objects.iter_mut().zip(&mut self.marks).enumerate() {
            if *marked & MARKED != 0 {
                if let Object::Str(s) = object {
                    s.trim();
                }
                *marked = 0;
                live += 1;
                bytes += object_size(object);
            } else if !matches!(object, Object::Free) {
                *object = Object::Free;
                if !self.stress {
                    self.free.push(slot as u32);
                }
            }
        }
        self.live = live;
        self.live_bytes = bytes;
        self.allocated = 0;
        self.runaway = false;
        self.threshold = self.next_threshold(bytes);
        self.pending.set(false);
        self.collections += 1;
    }
}
