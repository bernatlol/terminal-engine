//! What lives in the heap.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::Deref;
use std::rc::Rc;

pub use super::class::{Attrs, Class, Instance};
use super::code::Code;
use super::dict::Dict;
pub use super::generator::Generator;
pub use super::pystr::{PyStr, Text};
use super::set::Set;
use super::value::{Native, ObjRef, Value};

#[derive(Debug)]
pub struct Function {
    pub code: Rc<Code>,
    /// The module whose globals it sees.
    pub module: u32,
    /// Values of the last positional parameters that have a default.
    pub defaults: Box<[Value]>,
    /// One per keyword-only parameter; `Undefined` when it has no default.
    pub kwdefaults: Box<[Value]>,
    pub closure: Box<[ObjRef]>,
    /// Attributes set on the function object.
    pub attributes: Option<Box<Dict>>,
}

/// An attribute computed by functions: what `property()` makes. A missing function is `None`.
#[derive(Clone, Copy, Debug)]
pub struct Property {
    pub get: Value,
    pub set: Value,
    pub delete: Value,
    pub doc: Value,
    /// The name it has in the class it was written in, or `None`.
    pub name: Value,
}

/// Looks up attributes past one class in the order of another.
#[derive(Clone, Copy, Debug)]
pub struct Super {
    /// The class after which the search starts.
    pub class: ObjRef,
    /// What the methods found are bound to.
    pub object: Value,
    /// The class whose order of ancestors is searched: that of the object, or the object itself
    /// when it is a class.
    pub object_class: ObjRef,
}

/// `range(start, stop, step)`; the step is never zero.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub start: i64,
    pub stop: i64,
    pub step: i64,
}

impl Range {
    pub fn len(self) -> u64 {
        let (low, high) = if self.step > 0 {
            (self.start, self.stop)
        } else {
            (self.stop, self.start)
        };
        if low >= high {
            return 0;
        }
        let span = high.wrapping_sub(low) as u64;
        (span - 1) / self.step.unsigned_abs() + 1
    }

    /// The item at `index`, which must be below `len()`.
    pub fn get(self, index: u64) -> i64 {
        self.start
            .wrapping_add((index as i64).wrapping_mul(self.step))
    }

    pub fn index_of(self, value: i64) -> Option<u64> {
        let inside = if self.step > 0 {
            value >= self.start && value < self.stop
        } else {
            value <= self.start && value > self.stop
        };
        let distance = i128::from(value) - i128::from(self.start);
        (inside && distance % i128::from(self.step) == 0)
            .then(|| (distance / i128::from(self.step)) as u64)
    }
}

/// The items of a tuple. A named tuple (`collections.namedtuple`) is one with a class of its own.
#[derive(Debug, Default)]
pub struct Tuple {
    pub items: Box<[Value]>,
    pub class: Option<ObjRef>,
    /// The hash, once asked for; 0 before.
    pub(crate) hash: Cell<u64>,
    /// The levels of tuples that the hash took.
    pub(crate) height: Cell<u32>,
    /// Whether comparing it may run code of the program: 0 not known, 1 no, 2 yes.
    pub(crate) custom: Cell<u8>,
}

impl From<Vec<Value>> for Tuple {
    fn from(items: Vec<Value>) -> Tuple {
        Tuple {
            items: items.into_boxed_slice(),
            ..Tuple::default()
        }
    }
}

impl Deref for Tuple {
    type Target = [Value];

    fn deref(&self) -> &[Value] {
        &self.items
    }
}

impl<'a> IntoIterator for &'a Tuple {
    type Item = &'a Value;
    type IntoIter = std::slice::Iter<'a, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

/// `collections.deque`.
#[derive(Debug, Default)]
pub struct Deque {
    pub items: VecDeque<Value>,
    pub maxlen: Option<usize>,
    /// Counts the changes of its length or order, to notice the ones made during a walk.
    pub version: u64,
}

/// The built-in types. Each has one type object, created with the VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeId {
    Object,
    Type,
    NoneType,
    Bool,
    Int,
    Float,
    Str,
    List,
    Tuple,
    Dict,
    Set,
    FrozenSet,
    Range,
    Slice,
    Function,
    BuiltinFunction,
    Enumerate,
    Zip,
    Map,
    Filter,
    Reversed,
    ListIterator,
    ListReverseIterator,
    TupleIterator,
    StrAsciiIterator,
    StrIterator,
    RangeIterator,
    DictKeyIterator,
    DictValueIterator,
    DictItemIterator,
    DictReverseKeyIterator,
    DictReverseValueIterator,
    DictReverseItemIterator,
    SetIterator,
    DictKeys,
    DictValues,
    DictItems,
    Cell,
    Method,
    Property,
    StaticMethod,
    ClassMethod,
    Super,
    NotImplementedType,
    SeqIterator,
    Generator,
    Coroutine,
    CoroutineWrapper,
    Module,
    MethodDescriptor,
    Deque,
    DequeIterator,
    DefaultDict,
    OrderedDict,
    Counter,
    TupleGetter,
}

impl TypeId {
    pub const ALL: [TypeId; 56] = [
        TypeId::Object,
        TypeId::Type,
        TypeId::NoneType,
        TypeId::Bool,
        TypeId::Int,
        TypeId::Float,
        TypeId::Str,
        TypeId::List,
        TypeId::Tuple,
        TypeId::Dict,
        TypeId::Set,
        TypeId::FrozenSet,
        TypeId::Range,
        TypeId::Slice,
        TypeId::Function,
        TypeId::BuiltinFunction,
        TypeId::Enumerate,
        TypeId::Zip,
        TypeId::Map,
        TypeId::Filter,
        TypeId::Reversed,
        TypeId::ListIterator,
        TypeId::ListReverseIterator,
        TypeId::TupleIterator,
        TypeId::StrAsciiIterator,
        TypeId::StrIterator,
        TypeId::RangeIterator,
        TypeId::DictKeyIterator,
        TypeId::DictValueIterator,
        TypeId::DictItemIterator,
        TypeId::DictReverseKeyIterator,
        TypeId::DictReverseValueIterator,
        TypeId::DictReverseItemIterator,
        TypeId::SetIterator,
        TypeId::DictKeys,
        TypeId::DictValues,
        TypeId::DictItems,
        TypeId::Cell,
        TypeId::Method,
        TypeId::Property,
        TypeId::StaticMethod,
        TypeId::ClassMethod,
        TypeId::Super,
        TypeId::NotImplementedType,
        TypeId::SeqIterator,
        TypeId::Generator,
        TypeId::Coroutine,
        TypeId::CoroutineWrapper,
        TypeId::Module,
        TypeId::MethodDescriptor,
        TypeId::Deque,
        TypeId::DequeIterator,
        TypeId::DefaultDict,
        TypeId::OrderedDict,
        TypeId::Counter,
        TypeId::TupleGetter,
    ];

    /// The module that the type is shown as being in.
    pub fn module(self) -> &'static str {
        match self {
            TypeId::Deque | TypeId::DefaultDict | TypeId::OrderedDict | TypeId::Counter => {
                "collections"
            }
            TypeId::DequeIterator => "_collections",
            _ => "builtins",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TypeId::Object => "object",
            TypeId::Type => "type",
            TypeId::NoneType => "NoneType",
            TypeId::Bool => "bool",
            TypeId::Int => "int",
            TypeId::Float => "float",
            TypeId::Str => "str",
            TypeId::List => "list",
            TypeId::Tuple => "tuple",
            TypeId::Dict => "dict",
            TypeId::Set => "set",
            TypeId::FrozenSet => "frozenset",
            TypeId::Range => "range",
            TypeId::Slice => "slice",
            TypeId::Function => "function",
            TypeId::BuiltinFunction => "builtin_function_or_method",
            TypeId::Enumerate => "enumerate",
            TypeId::Zip => "zip",
            TypeId::Map => "map",
            TypeId::Filter => "filter",
            TypeId::Reversed => "reversed",
            TypeId::ListIterator => "list_iterator",
            TypeId::ListReverseIterator => "list_reverseiterator",
            TypeId::TupleIterator => "tuple_iterator",
            TypeId::StrAsciiIterator => "str_ascii_iterator",
            TypeId::StrIterator => "str_iterator",
            TypeId::RangeIterator => "range_iterator",
            TypeId::DictKeyIterator => "dict_keyiterator",
            TypeId::DictValueIterator => "dict_valueiterator",
            TypeId::DictItemIterator => "dict_itemiterator",
            TypeId::DictReverseKeyIterator => "dict_reversekeyiterator",
            TypeId::DictReverseValueIterator => "dict_reversevalueiterator",
            TypeId::DictReverseItemIterator => "dict_reverseitemiterator",
            TypeId::SetIterator => "set_iterator",
            TypeId::DictKeys => "dict_keys",
            TypeId::DictValues => "dict_values",
            TypeId::DictItems => "dict_items",
            TypeId::Cell => "cell",
            TypeId::Method => "method",
            TypeId::Property => "property",
            TypeId::StaticMethod => "staticmethod",
            TypeId::ClassMethod => "classmethod",
            TypeId::Super => "super",
            TypeId::NotImplementedType => "NotImplementedType",
            TypeId::SeqIterator => "iterator",
            TypeId::Generator => "generator",
            TypeId::Coroutine => "coroutine",
            TypeId::CoroutineWrapper => "coroutine_wrapper",
            TypeId::Module => "module",
            TypeId::MethodDescriptor => "method_descriptor",
            TypeId::Deque => "deque",
            TypeId::DequeIterator => "_deque_iterator",
            TypeId::DefaultDict => "defaultdict",
            TypeId::OrderedDict => "OrderedDict",
            TypeId::Counter => "Counter",
            TypeId::TupleGetter => "_tuplegetter",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    Keys,
    Values,
    Items,
}

#[derive(Debug)]
pub enum Iter {
    /// A list or a tuple, read by index.
    Seq {
        object: ObjRef,
        index: usize,
    },
    /// `reversed()` of a list or a tuple: `left` items remain.
    SeqReverse {
        object: ObjRef,
        left: usize,
    },
    /// `position` is in bytes.
    Str {
        string: ObjRef,
        position: usize,
    },
    Range {
        next: i64,
        step: i64,
        left: u64,
    },
    Dict {
        dict: ObjRef,
        kind: ViewKind,
        position: usize,
        size: usize,
        /// Entries still to come, as far as the size at the start tells.
        left: usize,
    },
    /// The same from the last entry to the first.
    DictReverse {
        dict: ObjRef,
        kind: ViewKind,
        /// One past the next position to look at.
        position: usize,
        size: usize,
    },
    Set {
        set: ObjRef,
        position: usize,
        size: usize,
    },
    Enumerate {
        inner: Value,
        /// `None` once the count has gone past the largest integer.
        count: Option<i64>,
    },
    Zip {
        inners: Box<[Value]>,
        strict: bool,
    },
    Map {
        function: Value,
        inners: Box<[Value]>,
        strict: bool,
    },
    Filter {
        function: Value,
        inner: Value,
    },
    /// An object with `__getitem__` and no `__iter__`, read by index until it says `IndexError`.
    GetItem {
        object: Value,
        index: i64,
    },
    /// `reversed()` of an object with `__len__` and `__getitem__`: `left` items remain.
    GetItemReverse {
        object: Value,
        left: i64,
    },
    Deque {
        deque: ObjRef,
        index: usize,
        version: u64,
        reverse: bool,
    },
    Done(TypeId),
}

#[derive(Debug)]
pub enum Object {
    /// An empty slot of the heap.
    Free,
    Str(PyStr),
    List(Vec<Value>),
    Tuple(Tuple),
    Dict(Box<Dict>),
    Set(Box<Set>),
    Range(Range),
    /// `start`, `stop`, `step`.
    Slice(Box<[Value; 3]>),
    /// A variable shared between a function and its inner functions.
    Cell(Value),
    Function(Box<Function>),
    BoundMethod {
        receiver: Value,
        function: Value,
    },
    Class(Box<Class>),
    Property(Box<Property>),
    /// A function kept in a class that receives no object.
    StaticMethod(Value),
    /// A function kept in a class that receives the class.
    ClassMethod(Value),
    /// What `super()` gives.
    Super(Box<Super>),
    /// The `NotImplemented` constant.
    NotImplemented,
    /// An object of a class, an exception among them.
    Instance(Box<Instance>),
    Iter(Iter),
    /// A call of a generator function or of an `async def` function.
    Generator(Box<Generator>),
    /// What `__await__` of a coroutine gives: an iterator that drives it.
    CoroutineWrapper(ObjRef),
    View {
        dict: ObjRef,
        kind: ViewKind,
    },
    /// A module: a native one, or that of a script.
    Module(Box<Module>),
    Deque(Box<Deque>),
    /// A field of a named tuple, as it is in the class.
    TupleGetter(u32),
    /// A method of a native class, which binds to the object it is read through, or one of the
    /// functions of a property of it. It is only called on objects of the class or of one derived
    /// from it.
    MethodDescriptor {
        native: &'static Native,
        class: ObjRef,
        /// The arguments, the object among them, of a function of a property; a method parses its
        /// own.
        arguments: Option<u8>,
    },
}

#[derive(Debug)]
pub struct Module {
    pub name: Rc<str>,
    pub attrs: Attrs,
    /// Attributes computed when they are read.
    pub computed: &'static [Native],
    /// The globals of a module of a script are its attributes: the index of its data.
    pub script: Option<u32>,
}
