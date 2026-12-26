//! The built-in functions and the constructors of the built-in types.

use std::borrow::Cow;

use crate::ast::{BinOp, CmpOp};

use super::Vm;
use super::args::{expected, takes};
use super::class::Layout;
use super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::generator::{Input, Step, stop_iteration};
use super::hash::HashError;
use super::object::{Iter, Object, Property, Range, TypeId, ViewKind};
use super::ops::{Num, check_length, float_divmod, number, too_deep};
use super::pystr::Text;
use super::repr::{ascii_escape, str_repr};
use super::special::Special;
use super::stdlib::Stream;
use super::unicode;
use super::value::{Args, Native, ObjRef, Value};

type R = VmResult<Value>;

macro_rules! functions {
    ($($name:literal => $func:path),* $(,)?) => {
        static FUNCTIONS: &[Native] = &[$(Native { name: $name, func: $func }),*];
    };
}

functions! {
    "abs" => abs, "all" => all, "any" => any, "ascii" => ascii, "bin" => bin,
    "callable" => callable, "chr" => chr, "divmod" => divmod, "format" => format,
    "delattr" => delattr, "getattr" => getattr, "hasattr" => hasattr, "hash" => hash, "hex" => hex, "id" => id,
    "input" => input, "isinstance" => isinstance, "issubclass" => issubclass, "iter" => iter,
    "len" => len, "max" => max, "min" => min, "next" => next, "oct" => oct, "ord" => ord,
    "pow" => pow, "print" => print, "repr" => repr, "round" => round, "setattr" => setattr,
    "sorted" => sorted, "sum" => sum,
}

static OPEN: Native = Native {
    name: "open",
    func: super::stdlib::open,
};

/// `list(vars(builtins))` of CPython, without what Tern does not have.
const BUILTIN_ORDER: &[&str] = &[
    "abs",
    "all",
    "any",
    "ascii",
    "bin",
    "callable",
    "chr",
    "delattr",
    "divmod",
    "format",
    "getattr",
    "hasattr",
    "hash",
    "hex",
    "id",
    "input",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "max",
    "min",
    "next",
    "oct",
    "ord",
    "pow",
    "print",
    "repr",
    "round",
    "setattr",
    "sorted",
    "sum",
    "None",
    "NotImplemented",
    "False",
    "True",
    "bool",
    "dict",
    "enumerate",
    "filter",
    "float",
    "frozenset",
    "property",
    "int",
    "list",
    "map",
    "object",
    "range",
    "reversed",
    "set",
    "slice",
    "staticmethod",
    "classmethod",
    "str",
    "super",
    "tuple",
    "type",
    "zip",
    "BaseException",
    "Exception",
    "GeneratorExit",
    "KeyboardInterrupt",
    "SystemExit",
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "EOFError",
    "ImportError",
    "LookupError",
    "MemoryError",
    "NameError",
    "OSError",
    "RuntimeError",
    "StopAsyncIteration",
    "StopIteration",
    "TypeError",
    "ValueError",
    "OverflowError",
    "ZeroDivisionError",
    "FileNotFoundError",
    "PermissionError",
    "TimeoutError",
    "IndexError",
    "KeyError",
    "ModuleNotFoundError",
    "NotImplementedError",
    "RecursionError",
    "UnboundLocalError",
    "SyntaxError",
    "IndentationError",
    "TabError",
    "FileExistsError",
    "IsADirectoryError",
    "NotADirectoryError",
    "open",
];

/// The types that can be called, with the name they have in the built-in scope.
const TYPES: [(&str, TypeId); 22] = [
    ("object", TypeId::Object),
    ("type", TypeId::Type),
    ("bool", TypeId::Bool),
    ("int", TypeId::Int),
    ("float", TypeId::Float),
    ("str", TypeId::Str),
    ("list", TypeId::List),
    ("tuple", TypeId::Tuple),
    ("dict", TypeId::Dict),
    ("set", TypeId::Set),
    ("frozenset", TypeId::FrozenSet),
    ("range", TypeId::Range),
    ("slice", TypeId::Slice),
    ("enumerate", TypeId::Enumerate),
    ("zip", TypeId::Zip),
    ("map", TypeId::Map),
    ("filter", TypeId::Filter),
    ("reversed", TypeId::Reversed),
    ("property", TypeId::Property),
    ("staticmethod", TypeId::StaticMethod),
    ("classmethod", TypeId::ClassMethod),
    ("super", TypeId::Super),
];

static HASH: Native = Native {
    name: "__hash__",
    func: hash,
};

/// What `__hash__` of a built-in type is: `None` for those whose objects have no hash.
pub(super) fn type_hash(id: TypeId) -> Value {
    match id {
        TypeId::List
        | TypeId::Dict
        | TypeId::Set
        | TypeId::Deque
        | TypeId::DefaultDict
        | TypeId::OrderedDict
        | TypeId::Counter
        | TypeId::DictKeys
        | TypeId::DictItems => Value::None,
        _ => Value::Native(&HASH),
    }
}

impl Vm {
    pub(super) fn define_builtins(&mut self) {
        for native in FUNCTIONS {
            self.builtins.insert(native.name, Value::Native(native));
        }
        // The functions that are types in CPython but need no object of their own here.
        for (name, id) in TYPES {
            let value = self.type_object(id);
            self.builtins.insert(name, value);
        }
        for &kind in ExcKind::ALL {
            let value = Value::Obj(self.exc_types[kind as usize]);
            self.builtins.insert(kind.name(), value);
        }
        self.builtins.insert("open", Value::Native(&OPEN));
        self.builtins.insert("NotImplemented", self.not_implemented);
    }

    /// The names of the built-ins, in the order CPython lists them: it decides which of two names
    /// as close to a misspelled one is suggested.
    pub(super) fn builtin_names(&self) -> Vec<std::rc::Rc<str>> {
        BUILTIN_ORDER
            .iter()
            // The constants are keywords here, but CPython counts them among the built-ins.
            .filter(|&&name| {
                matches!(name, "None" | "False" | "True") || self.builtins.contains_key(name)
            })
            .map(|&name| name.into())
            .collect()
    }

    /// An iterator over an iterable, kept rooted until the mark is cut back.
    fn rooted_iterator(&mut self, iterable: Value) -> VmResult<Value> {
        let iterator = self.iterator(iterable)?;
        self.roots.push(iterator);
        Ok(iterator)
    }

    /// The truth of an optional flag argument.
    pub(super) fn flag(&mut self, value: Option<Value>) -> VmResult<bool> {
        match value {
            Some(value) => self.truthy(value),
            None => Ok(false),
        }
    }

    /// `len(value)`. It can fail: classes define `__len__`.
    pub(super) fn length_of(&mut self, value: Value) -> VmResult<u64> {
        Ok(match self.heap.object(value) {
            Some(Object::Str(s)) => s.chars as u64,
            Some(Object::List(items)) => items.len() as u64,
            Some(Object::Tuple(_)) if self.named_override(value, Special::Len).is_some() => {
                self.instance_length(value)?
            }
            Some(Object::Tuple(items)) => items.len() as u64,
            Some(Object::Dict(dict)) => dict.len() as u64,
            Some(Object::Set(set)) => set.len() as u64,
            Some(Object::Range(range)) => range.len(),
            Some(&Object::View { dict, .. }) => self.dict_len(Value::Obj(dict)) as u64,
            Some(Object::Instance(_)) => self.instance_length(value)?,
            Some(Object::Deque(deque)) => deque.items.len() as u64,
            Some(Object::Class(class)) if class.meta.is_some() => self.instance_length(value)?,
            _ => {
                return Err(type_error(format!(
                    "object of type '{}' has no len()",
                    self.type_name(value)
                )));
            }
        })
    }

    // ----- Constructors -----

    /// What calling a class gives.
    pub(super) fn construct(&mut self, class: ObjRef, args: Args) -> VmResult<Value> {
        match self.class(class).layout {
            Layout::Object => {
                if !args.positional.is_empty() || !args.keywords.is_empty() {
                    let name = self.class(class).name.clone();
                    return Err(type_error(format!("{name}() takes no arguments")));
                }
                Ok(self.new_instance(class, None))
            }
            Layout::Exception(kind) => self.construct_exception(class, kind, args),
            Layout::Native(id) => self.new_native_instance(class, id),
            Layout::Builtin(id) => self.construct_type(id, args),
            Layout::NamedTuple => self.new_named_tuple(class, &args),
        }
    }

    fn construct_type(&mut self, id: TypeId, mut args: Args) -> VmResult<Value> {
        let name = id.name();
        match id {
            TypeId::Type => {
                args.no_keywords(name)?;
                match args.positional.len() {
                    1 => Ok(Value::Obj(self.class_of(args.positional[0]))),
                    3 => Err(error(
                        ExcKind::NotImplementedError,
                        "classes are not supported by this version of Tern yet",
                    )),
                    _ => Err(type_error("type() takes 1 or 3 arguments")),
                }
            }
            TypeId::Bool => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 0, 1)?;
                Ok(Value::Bool(match args.positional.first() {
                    Some(&value) => self.truthy(value)?,
                    None => false,
                }))
            }
            TypeId::Int => self.construct_int(args),
            TypeId::Float => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 0, 1)?;
                match args.positional.first() {
                    None => Ok(Value::Float(0.0)),
                    Some(&value) => self.float_of(value),
                }
            }
            TypeId::Str => {
                if let Some(object) = args.keyword("object") {
                    if !args.positional.is_empty() {
                        return Err(type_error(
                            "argument for str() given by name ('object') and position (1)",
                        ));
                    }
                    args.positional.push(object);
                }
                args.no_more_keywords(name)?;
                expected(name, args.positional.len(), 0, 3)?;
                if args.positional.len() > 1 {
                    return Err(type_error(format!(
                        "decoding to str: need a bytes-like object, {} found",
                        self.type_name(args.positional[0])
                    )));
                }
                match args.positional.first() {
                    None => Ok(self.string("")),
                    Some(&value) if self.heap.as_str(value).is_some() => Ok(value),
                    Some(&value) => {
                        let text = self.str_of(value)?;
                        Ok(self.string(text))
                    }
                }
            }
            TypeId::List => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 0, 1)?;
                let items = match args.positional.first() {
                    Some(&iterable) => self.copied_items(iterable)?,
                    None => Vec::new(),
                };
                Ok(self.list(items))
            }
            TypeId::Tuple => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 0, 1)?;
                match args.positional.first() {
                    // A named tuple gives a plain one.
                    Some(&value) if matches!(self.heap.object(value), Some(Object::Tuple(t)) if t.class.is_none()) => {
                        Ok(value)
                    }
                    Some(&iterable) => {
                        let items = self.sequence_items(iterable)?;
                        Ok(self.tuple(items))
                    }
                    None => Ok(self.empty_tuple),
                }
            }
            TypeId::Dict => {
                expected(name, args.positional.len(), 0, 1)?;
                let dict = self.new_dict();
                let roots = self.roots.len();
                self.roots.push(dict);
                if let Some(&other) = args.positional.first() {
                    self.dict_update(dict, other)?;
                }
                for (key, value) in &args.keywords {
                    let key = self.string(key.clone());
                    self.dict_set(dict, key, *value)?;
                }
                self.roots.truncate(roots);
                Ok(dict)
            }
            TypeId::Set | TypeId::FrozenSet => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 0, 1)?;
                let frozen = id == TypeId::FrozenSet;
                if frozen
                    && let Some(&value) = args.positional.first()
                    && matches!(self.heap.object(value), Some(Object::Set(s)) if s.frozen)
                {
                    return Ok(value);
                }
                let set = self.new_set(frozen);
                let roots = self.roots.len();
                self.roots.push(set);
                if let Some(&iterable) = args.positional.first() {
                    self.set_update(set, iterable)?;
                }
                self.roots.truncate(roots);
                Ok(set)
            }
            TypeId::Range => self.construct_range(args),
            TypeId::Deque => super::stdlib::deque_from(self, args),
            TypeId::DefaultDict => super::stdlib::defaultdict_from(self, args),
            TypeId::OrderedDict => super::stdlib::ordereddict_from(self, args),
            TypeId::Counter => super::stdlib::counter_from(self, args),
            TypeId::Slice => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 1, 3)?;
                let parts = match args.positional[..] {
                    [stop] => [Value::None, stop, Value::None],
                    [start, stop] => [start, stop, Value::None],
                    [start, stop, step] => [start, stop, step],
                    _ => unreachable!("checked above"),
                };
                Ok(self.heap.value(Object::Slice(Box::new(parts))))
            }
            TypeId::Enumerate => {
                let given = args.positional.len();
                if given > 2 {
                    return Err(type_error(format!(
                        "enumerate() takes at most 2 arguments ({given} given)"
                    )));
                }
                let iterable = match args.positional.first() {
                    Some(&value) => value,
                    None => args.keyword("iterable").ok_or_else(|| {
                        type_error("enumerate() missing required argument 'iterable'")
                    })?,
                };
                let start = match args.positional.get(1) {
                    Some(&value) => Some(value),
                    None => args.keyword("start"),
                };
                if let Some((keyword, _)) = args.keywords.first() {
                    return Err(type_error(format!(
                        "'{keyword}' is an invalid keyword argument for enumerate()"
                    )));
                }
                let start = match start {
                    Some(value) => self.index_arg(value)?,
                    None => 0,
                };
                let inner = self.iterator(iterable)?;
                Ok(self.heap.value(Object::Iter(Iter::Enumerate {
                    inner,
                    count: Some(start),
                })))
            }
            TypeId::Zip => {
                let strict = args.keyword("strict");
                args.no_more_keywords(name)?;
                let strict = self.flag(strict)?;
                let mut inners = Vec::with_capacity(args.positional.len());
                for &iterable in &args.positional {
                    inners.push(self.rooted_iterator(iterable)?);
                }
                Ok(self.heap.value(Object::Iter(Iter::Zip {
                    inners: inners.into_boxed_slice(),
                    strict,
                })))
            }
            TypeId::Map => {
                let strict = args.keyword("strict");
                args.no_more_keywords(name)?;
                let strict = self.flag(strict)?;
                if args.positional.len() < 2 {
                    return Err(type_error("map() must have at least two arguments."));
                }
                let mut inners = Vec::with_capacity(args.positional.len() - 1);
                for &iterable in &args.positional[1..] {
                    inners.push(self.rooted_iterator(iterable)?);
                }
                Ok(self.heap.value(Object::Iter(Iter::Map {
                    function: args.positional[0],
                    inners: inners.into_boxed_slice(),
                    strict,
                })))
            }
            TypeId::Filter => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 2, 2)?;
                let inner = self.iterator(args.positional[1])?;
                Ok(self.heap.value(Object::Iter(Iter::Filter {
                    function: args.positional[0],
                    inner,
                })))
            }
            TypeId::Reversed => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 1, 1)?;
                self.reversed(args.positional[0])
            }
            TypeId::Property => {
                args.by_name(name, &["fget", "fset", "fdel", "doc"], 0)?;
                let get = args.positional.first().copied().unwrap_or(Value::None);
                let given = args.positional.get(3).copied().unwrap_or(Value::None);
                let doc = match given {
                    Value::None => self.doc_of(get),
                    doc => doc,
                };
                Ok(self.property(Property {
                    get,
                    set: args.positional.get(1).copied().unwrap_or(Value::None),
                    delete: args.positional.get(2).copied().unwrap_or(Value::None),
                    doc,
                    name: Value::None,
                }))
            }
            TypeId::StaticMethod => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 1, 1)?;
                let function = args.positional[0];
                Ok(self.heap.value(Object::StaticMethod(function)))
            }
            TypeId::ClassMethod => {
                args.no_keywords(name)?;
                expected(name, args.positional.len(), 1, 1)?;
                let function = args.positional[0];
                Ok(self.heap.value(Object::ClassMethod(function)))
            }
            TypeId::Super => {
                if args.positional.is_empty() && args.keywords.is_empty() {
                    return Err(error(ExcKind::RuntimeError, "super(): no arguments"));
                }
                Err(error(
                    ExcKind::NotImplementedError,
                    "super() with arguments is not supported by this version of Tern yet",
                ))
            }
            other => Err(type_error(format!(
                "cannot create '{}' instances",
                other.name()
            ))),
        }
    }

    /// The `__reversed__` of the class of an enumeration.
    fn class_reversed(&mut self, value: Value) -> Option<Value> {
        let Some(Object::Class(class)) = self.heap.object(value) else {
            return None;
        };
        let meta = class.meta?;
        let symbol = self.symbols.lookup("__reversed__")?;
        self.class_lookup(meta, symbol)
    }

    fn reversed(&mut self, value: Value) -> R {
        let not_reversible = |vm: &Vm| {
            type_error(format!(
                "'{}' object is not reversible",
                vm.type_name(value)
            ))
        };
        let Value::Obj(r) = value else {
            return Err(not_reversible(self));
        };
        if matches!(self.heap.get(r), Object::Deque(_)) {
            return self.deque_iterator(value, true);
        }
        if let Some(method) = self.class_reversed(value) {
            let roots = self.root_all(&[value]);
            let result = self.call_with(method, Value::Undefined, &[value], &[]);
            self.roots.truncate(roots);
            return result;
        }
        let of_class = self.overrides_any(value, &[Special::GetItem, Special::Len]);
        if self.is_instance(value) || of_class {
            // The protocol of sequences: a length and items by position. A named tuple has both.
            if !of_class
                && (self.special(value, Special::GetItem).is_none()
                    || self.special(value, Special::Len).is_none())
            {
                return Err(not_reversible(self));
            }
            let left = i64::try_from(self.length_of(value)?).map_err(|_| overflow())?;
            let iter = Iter::GetItemReverse {
                object: value,
                left,
            };
            return Ok(self.heap.value(Object::Iter(iter)));
        }
        let iter = match self.heap.get(r) {
            Object::List(items) => Iter::SeqReverse {
                object: r,
                left: items.len(),
            },
            Object::Tuple(items) => Iter::SeqReverse {
                object: r,
                left: items.len(),
            },
            Object::Range(range) => {
                let length = range.len();
                if length == 0 {
                    Iter::Range {
                        next: 0,
                        step: 1,
                        left: 0,
                    }
                } else {
                    Iter::Range {
                        next: range.get(length - 1),
                        step: range.step.wrapping_neg(),
                        left: length,
                    }
                }
            }
            Object::Str(s) => {
                let text = s.text();
                self.check_memory(text.len().saturating_mul(32))?;
                self.work(text.len())?;
                let chars: Vec<char> = text.chars().collect();
                let items: Vec<Value> = chars.into_iter().map(|c| self.char_string(c)).collect();
                let left = items.len();
                let tuple = self.tuple(items);
                let Value::Obj(object) = tuple else {
                    return Ok(self.heap.value(Object::Iter(Iter::Done(TypeId::Reversed))));
                };
                Iter::SeqReverse { object, left }
            }
            Object::Dict(dict) => Iter::DictReverse {
                dict: r,
                kind: ViewKind::Keys,
                position: dict.end(),
                size: dict.len(),
            },
            &Object::View { dict, kind } => {
                let entries = self.dict(Value::Obj(dict));
                Iter::DictReverse {
                    dict,
                    kind,
                    position: entries.end(),
                    size: entries.len(),
                }
            }
            _ => return Err(not_reversible(self)),
        };
        Ok(self.heap.value(Object::Iter(iter)))
    }

    fn construct_range(&mut self, args: Args) -> R {
        args.no_keywords("range")?;
        expected("range", args.positional.len(), 1, 3)?;
        let mut parts = Vec::with_capacity(3);
        for &part in &args.positional {
            parts.push(self.index_arg(part)?);
        }
        let (start, stop, step) = match parts[..] {
            [stop] => (0, stop, 1),
            [start, stop] => (start, stop, 1),
            [start, stop, step] => (start, stop, step),
            _ => unreachable!("checked above"),
        };
        if step == 0 {
            return Err(value_error("range() arg 3 must not be zero"));
        }
        Ok(self.heap.value(Object::Range(Range { start, stop, step })))
    }

    fn construct_int(&mut self, mut args: Args) -> R {
        let base = args.keyword("base");
        args.no_more_keywords("int")?;
        expected("int", args.positional.len(), 0, 2)?;
        let base = args.positional.get(1).copied().or(base);
        let Some(&value) = args.positional.first() else {
            return match base {
                None => Ok(Value::Int(0)),
                Some(_) => Err(type_error("int() missing string argument")),
            };
        };
        if let Some(base) = base {
            let base = self.index_arg(base)?;
            let Some(text) = self.text(value) else {
                return Err(type_error(
                    "int() can't convert non-string with explicit base",
                ));
            };
            if base != 0 && !(2..=36).contains(&base) {
                return Err(value_error("int() base must be >= 2 and <= 36, or 0"));
            }
            return self.int_from_text(&text, base as u32);
        }
        match self.unwrap_int(value) {
            value @ Value::Int(_) => Ok(value),
            Value::Bool(b) => Ok(Value::Int(i64::from(b))),
            Value::Float(f) => float_to_int(f).map(Value::Int),
            _ => match self.text(value) {
                Some(text) => self.int_from_text(&text, 10),
                None => Err(type_error(format!(
                    "int() argument must be a string, a bytes-like object or a real number, not '{}'",
                    self.type_name(value)
                ))),
            },
        }
    }

    fn int_from_text(&mut self, text: &str, base: u32) -> R {
        self.work_bytes(text.len())?;
        match parse_int(text, base) {
            Ok(n) => Ok(Value::Int(n)),
            Err(IntError::Overflow) => Err(overflow()),
            Err(IntError::Invalid) => Err(value_error(format!(
                "invalid literal for int() with base {base}: {}",
                str_repr(text)
            ))),
        }
    }

    /// `float(value)`.
    fn float_of(&mut self, value: Value) -> R {
        if self.ask_number(value, "__float__")?.is_some()
            || self.ask_number(value, "__index__")?.is_some()
        {
            return self.real_arg(value).map(Value::Float);
        }
        match self.unwrap_int(value) {
            Value::Float(_) => Ok(value),
            Value::Int(i) => Ok(Value::Float(i as f64)),
            Value::Bool(b) => Ok(Value::Float(f64::from(u8::from(b)))),
            _ => match self.text(value) {
                Some(text) => {
                    self.work_bytes(text.len())?;
                    parse_float(&text).map(Value::Float).ok_or_else(|| {
                        value_error(format!(
                            "could not convert string to float: {}",
                            str_repr(&text)
                        ))
                    })
                }
                None => Err(type_error(format!(
                    "float() argument must be a string or a real number, not '{}'",
                    self.type_name(value)
                ))),
            },
        }
    }
}

// ----- Parsing numbers -----

pub(super) enum IntError {
    Invalid,
    Overflow,
}

fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// The text with the decimal digits of every script turned into ASCII ones, as CPython reads them.
fn ascii_digits(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    text.chars()
        .map(|c| {
            unicode::decimal_value(c)
                .and_then(|d| char::from_digit(d, 10))
                .unwrap_or(c)
        })
        .collect()
}

/// `int(text, base)`.
fn parse_int(text: &str, base: u32) -> Result<i64, IntError> {
    let text = &*ascii_digits(text.trim_matches(is_space));
    let (negative, mut digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let lower = digits.to_ascii_lowercase();
    let prefix = ["0x", "0o", "0b"]
        .iter()
        .find(|p| lower.starts_with(**p))
        .map(|p| match *p {
            "0x" => 16,
            "0o" => 8,
            _ => 2,
        });
    let mut base = base;
    let mut has_prefix = false;
    match (base, prefix) {
        (0, Some(p)) => {
            base = p;
            digits = &digits[2..];
            has_prefix = true;
        }
        (0, None) => {
            base = 10;
            // `010` is not a valid literal, but `0` and `000` are.
            if digits.len() > 1
                && digits.starts_with('0')
                && digits.chars().any(|c| c != '0' && c != '_')
            {
                return Err(IntError::Invalid);
            }
        }
        (b, Some(p)) if b == p => {
            digits = &digits[2..];
            has_prefix = true;
        }
        _ => {}
    }
    if has_prefix && digits.starts_with('_') {
        digits = &digits[1..];
    }
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
    {
        return Err(IntError::Invalid);
    }
    let mut value: u64 = 0;
    for c in digits.chars().filter(|&c| c != '_') {
        let digit = c.to_digit(base).ok_or(IntError::Invalid)?;
        value = value
            .checked_mul(u64::from(base))
            .and_then(|v| v.checked_add(u64::from(digit)))
            .ok_or(IntError::Overflow)?;
    }
    if negative {
        if value > 1 << 63 {
            return Err(IntError::Overflow);
        }
        Ok((value as i64).wrapping_neg())
    } else {
        i64::try_from(value).map_err(|_| IntError::Overflow)
    }
}

/// `float(text)`.
fn parse_float(text: &str) -> Option<f64> {
    let text = &*ascii_digits(text.trim_matches(is_space));
    if text.contains('_') {
        let bytes = text.as_bytes();
        let valid = bytes.iter().enumerate().all(|(i, &b)| {
            b != b'_'
                || (i > 0
                    && i + 1 < bytes.len()
                    && bytes[i - 1].is_ascii_digit()
                    && bytes[i + 1].is_ascii_digit())
        });
        if !valid {
            return None;
        }
        return parse_float(&text.replace('_', ""));
    }
    // Rust also accepts a few spellings CPython rejects: be strict about what is a number.
    let body = text.trim_start_matches(['+', '-']);
    if text.len() - body.len() > 1 {
        return None;
    }
    let lower = body.to_ascii_lowercase();
    let special = matches!(lower.as_str(), "inf" | "infinity" | "nan");
    let numeric = !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
        && body.bytes().any(|b| b.is_ascii_digit());
    if !special && !numeric {
        return None;
    }
    text.parse().ok()
}

/// `int(float)`: truncation, with the failures of CPython.
fn float_to_int(f: f64) -> VmResult<i64> {
    if f.is_nan() {
        return Err(value_error("cannot convert float NaN to integer"));
    }
    if f.is_infinite() {
        return Err(error(
            ExcKind::OverflowError,
            "cannot convert float infinity to integer",
        ));
    }
    let limit = 2f64.powi(63);
    if !(-limit..limit).contains(&f) {
        return Err(overflow());
    }
    Ok(f as i64)
}

// ----- Functions -----

fn one(name: &str, args: &Args) -> VmResult<Value> {
    args.no_keywords(name)?;
    takes(name, args.positional.len(), 1, 1)?;
    Ok(args.positional[0])
}

fn print(vm: &mut Vm, mut args: Args) -> R {
    let separator = args.keyword("sep");
    let end = args.keyword("end");
    let file = args.keyword("file");
    let flush = args.keyword("flush");
    args.no_more_keywords("print")?;
    let text_of = |vm: &Vm, value: Option<Value>, name: &str, default: &str| -> VmResult<Text> {
        match value {
            None | Some(Value::None) => Ok(default.into()),
            Some(value) => vm.text(value).ok_or_else(|| {
                type_error(format!(
                    "{name} must be None or a string, not {}",
                    vm.type_name(value)
                ))
            }),
        }
    };
    let separator = text_of(vm, separator, "sep", " ")?;
    let end = text_of(vm, end, "end", "\n")?;
    let file = match file {
        None | Some(Value::None) => vm.replaced_stream(Stream::Out),
        Some(file) => Some(file),
    };
    // `sys.stdout = None` silences `print`.
    if matches!(file, Some(Value::None)) {
        return Ok(Value::None);
    }
    // An object of the script gets each piece with a call of its own, as in CPython.
    if let Some(file) = file {
        let roots = vm.root_all(&[file]);
        for (i, &value) in args.positional.iter().enumerate() {
            if i > 0 {
                vm.write_to(file, &separator)?;
            }
            let text = vm.str_of(value)?;
            vm.write_to(file, &text)?;
        }
        vm.write_to(file, &end)?;
        if vm.flag(flush)? {
            vm.flush_file(file)?;
        }
        vm.roots.truncate(roots);
        return Ok(Value::None);
    }
    let mut out = String::new();
    for (i, &value) in args.positional.iter().enumerate() {
        if i > 0 {
            out.push_str(&separator);
        }
        match vm.heap.as_str(value) {
            Some(text) => out.push_str(&text),
            None => {
                let text = vm.str_of(value)?;
                out.push_str(&text);
            }
        }
        check_length(out.len())?;
        vm.check_memory(out.len())?;
        vm.work(1)?;
    }
    out.push_str(&end);
    vm.write_out(&out)?;
    if vm.flag(flush)? {
        vm.flush()?;
    }
    Ok(Value::None)
}

fn len(vm: &mut Vm, args: Args) -> R {
    let value = one("len", &args)?;
    let length = vm.length_of(value)?;
    i64::try_from(length).map(Value::Int).map_err(|_| {
        error(
            ExcKind::OverflowError,
            "Python int too large to convert to C ssize_t",
        )
    })
}

fn repr(vm: &mut Vm, args: Args) -> R {
    let value = one("repr", &args)?;
    let text = vm.repr_of(value)?;
    Ok(vm.string(text))
}

fn ascii(vm: &mut Vm, args: Args) -> R {
    let value = one("ascii", &args)?;
    let text = vm.repr_of(value)?;
    Ok(vm.string(ascii_escape(&text)))
}

fn abs(vm: &mut Vm, args: Args) -> R {
    let value = one("abs", &args)?;
    match number(vm.unwrap_int(value)) {
        Some(Num::Int(i)) => i.checked_abs().map(Value::Int).ok_or_else(overflow),
        Some(Num::Float(f)) => Ok(Value::Float(f.abs())),
        None => match vm.special_unary(value, Special::Abs)? {
            Some(result) => Ok(result),
            None => Err(type_error(format!(
                "bad operand type for abs(): '{}'",
                vm.type_name(value)
            ))),
        },
    }
}

fn all(vm: &mut Vm, args: Args) -> R {
    let iterable = one("all", &args)?;
    let roots = vm.roots.len();
    let iterator = vm.rooted_iterator(iterable)?;
    let mut result = true;
    while let Some(item) = vm.next_in_loop(iterator)? {
        if !vm.truthy(item)? {
            result = false;
            break;
        }
    }
    vm.roots.truncate(roots);
    Ok(Value::Bool(result))
}

fn any(vm: &mut Vm, args: Args) -> R {
    let iterable = one("any", &args)?;
    let roots = vm.roots.len();
    let iterator = vm.rooted_iterator(iterable)?;
    let mut result = false;
    while let Some(item) = vm.next_in_loop(iterator)? {
        if vm.truthy(item)? {
            result = true;
            break;
        }
    }
    vm.roots.truncate(roots);
    Ok(Value::Bool(result))
}

fn radix(vm: &mut Vm, args: Args, name: &str, prefix: &str, base: u32) -> R {
    let value = one(name, &args)?;
    let n = vm.index_arg(value)?;
    let magnitude = n.unsigned_abs();
    let digits = match base {
        2 => format!("{magnitude:b}"),
        8 => format!("{magnitude:o}"),
        _ => format!("{magnitude:x}"),
    };
    let sign = if n < 0 { "-" } else { "" };
    Ok(vm.string(format!("{sign}{prefix}{digits}")))
}

fn bin(vm: &mut Vm, args: Args) -> R {
    radix(vm, args, "bin", "0b", 2)
}

fn oct(vm: &mut Vm, args: Args) -> R {
    radix(vm, args, "oct", "0o", 8)
}

fn hex(vm: &mut Vm, args: Args) -> R {
    radix(vm, args, "hex", "0x", 16)
}

impl Vm {
    pub(super) fn is_callable(&self, value: Value) -> bool {
        match value {
            Value::Native(_) => true,
            _ => match self.heap.object(value) {
                Some(
                    Object::Function(_)
                    | Object::BoundMethod { .. }
                    | Object::Class(_)
                    | Object::StaticMethod(_)
                    | Object::MethodDescriptor { .. },
                ) => true,
                Some(Object::Instance(_) | Object::Tuple(_)) => {
                    self.special(value, Special::Call).is_some()
                }
                _ => false,
            },
        }
    }
}

fn callable(vm: &mut Vm, args: Args) -> R {
    let value = one("callable", &args)?;
    Ok(Value::Bool(vm.is_callable(value)))
}

fn chr(vm: &mut Vm, args: Args) -> R {
    let value = one("chr", &args)?;
    let n = vm.index_arg(value)?;
    match u32::try_from(n).ok().and_then(char::from_u32) {
        Some(c) => Ok(vm.char_string(c)),
        // Surrogates are valid in Python strings, but a Rust string cannot hold them.
        None if (0xD800..=0xDFFF).contains(&n) => Err(value_error(
            "chr() arg is a surrogate code point, which a str of Tern cannot hold",
        )),
        None => Err(value_error("chr() arg not in range(0x110000)")),
    }
}

fn ord(vm: &mut Vm, args: Args) -> R {
    let value = one("ord", &args)?;
    match vm.heap.as_str(value) {
        Some(text) => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Ok(Value::Int(i64::from(c as u32))),
                _ => Err(type_error(format!(
                    "ord() expected a character, but string of length {} found",
                    text.chars().count()
                ))),
            }
        }
        None => Err(type_error(format!(
            "ord() expected string of length 1, but {} found",
            vm.type_name(value)
        ))),
    }
}

fn divmod(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("divmod")?;
    expected("divmod", args.positional.len(), 2, 2)?;
    let (a, b) = (args.positional[0], args.positional[1]);
    let (a, b) = (vm.unwrap_int(a), vm.unwrap_int(b));
    let (Some(x), Some(y)) = (number(a), number(b)) else {
        return Err(type_error(format!(
            "unsupported operand type(s) for divmod(): '{}' and '{}'",
            vm.type_name(a),
            vm.type_name(b)
        )));
    };
    let items = match (x, y) {
        (Num::Int(_), Num::Int(_)) => {
            let q = vm.binary_op(BinOp::FloorDiv, a, b, false)?;
            let r = vm.binary_op(BinOp::Mod, a, b, false)?;
            vec![q, r]
        }
        _ => {
            let as_float = |n: Num| match n {
                Num::Int(i) => i as f64,
                Num::Float(f) => f,
            };
            let (q, r) = float_divmod(as_float(x), as_float(y))?;
            vec![Value::Float(q), Value::Float(r)]
        }
    };
    Ok(vm.tuple(items))
}

fn pow(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("pow", &["base", "exp", "mod"], 2)?;
    let modulus = args.positional.get(2).copied();
    let (a, b) = (args.positional[0], args.positional[1]);
    let Some(modulus) = modulus.filter(|m| !matches!(m, Value::None)) else {
        return vm.binary_op(BinOp::Pow, a, b, false);
    };
    if [a, b, modulus].iter().any(|&v| vm.is_instance(v)) {
        if let Some(result) = vm.special_power(a, b, modulus)? {
            return Ok(result);
        }
        let [a, b, modulus] = [a, b, modulus].map(|v| vm.type_name(v).into_owned());
        return Err(type_error(format!(
            "unsupported operand type(s) for ** or pow(): '{a}', '{b}', '{modulus}'"
        )));
    }
    let (Some(Num::Int(base)), Some(Num::Int(exponent)), Some(Num::Int(modulus))) =
        (number(a), number(b), number(modulus))
    else {
        return Err(type_error(
            "pow() 3rd argument not allowed unless all arguments are integers",
        ));
    };
    if modulus == 0 {
        return Err(value_error("pow() 3rd argument cannot be 0"));
    }
    let m = i128::from(modulus);
    let mut base = i128::from(base).rem_euclid(m.abs());
    let mut exponent = i128::from(exponent);
    if exponent < 0 {
        // The inverse of the base, by the extended Euclid algorithm.
        let (mut old_r, mut r) = (base, m.abs());
        let (mut old_s, mut s) = (1i128, 0i128);
        while r != 0 {
            let q = old_r / r;
            (old_r, r) = (r, old_r - q * r);
            (old_s, s) = (s, old_s - q * s);
        }
        if old_r != 1 {
            return Err(value_error("base is not invertible for the given modulus"));
        }
        base = old_s.rem_euclid(m.abs());
        exponent = -exponent;
    }
    let mut result: i128 = 1 % m.abs();
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = result * base % m.abs();
        }
        base = base * base % m.abs();
        exponent >>= 1;
    }
    // The result takes the sign of the modulus.
    if m < 0 && result != 0 {
        result += m;
    }
    Ok(Value::Int(result as i64))
}

fn round(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("round", &["number", "ndigits"], 1)?;
    let value = args.positional[0];
    let digits = match args.positional.get(1).copied() {
        None | Some(Value::None) => None,
        Some(d) => Some(vm.index_arg(d)?),
    };
    match number(vm.unwrap_int(value)) {
        Some(Num::Int(i)) => Ok(Value::Int(match digits {
            Some(d) if d < 0 => round_int(i, d.unsigned_abs())?,
            _ => i,
        })),
        Some(Num::Float(f)) => match digits {
            None => float_to_int(f.round_ties_even()).map(Value::Int),
            Some(d) => {
                let rounded = round_float(f, d);
                if rounded.is_infinite() && f.is_finite() {
                    return Err(error(
                        ExcKind::OverflowError,
                        "rounded value too large to represent",
                    ));
                }
                Ok(Value::Float(rounded))
            }
        },
        None => Err(type_error(format!(
            "type {} doesn't define __round__ method",
            vm.type_name(value)
        ))),
    }
}

/// Rounds an integer to a multiple of ten to the `digits`, halves to even.
fn round_int(value: i64, digits: u64) -> VmResult<i64> {
    let Some(unit) = u32::try_from(digits)
        .ok()
        .and_then(|d| 10i128.checked_pow(d))
    else {
        return Ok(0);
    };
    let value = i128::from(value);
    let mut quotient = value.div_euclid(unit);
    let remainder = value.rem_euclid(unit);
    // Not `remainder * 2`, which overflows for the largest units.
    let above = unit - remainder;
    if remainder > above || (remainder == above && quotient % 2 != 0) {
        quotient += 1;
    }
    i64::try_from(quotient * unit).map_err(|_| overflow())
}

fn round_float(value: f64, digits: i64) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return value;
    }
    if digits > 308 {
        return value;
    }
    if digits >= 0 {
        // The text of the exact value, rounded to even, read back.
        return format!("{value:.p$}", p = digits as usize)
            .parse()
            .unwrap_or(value);
    }
    if digits < -308 {
        return 0.0 * value.signum();
    }
    round_to_tens(value.abs(), digits.unsigned_abs() as usize).copysign(value)
}

/// Rounds a positive number to a multiple of ten to the `places`, on its exact decimal expansion and
/// with ties to even.
fn round_to_tens(value: f64, places: usize) -> f64 {
    // No float has more than 1074 digits after the point: this text is exact.
    let exact = format!("{value:.1074}");
    let (whole, fraction) = exact.split_once('.').expect("a decimal point");
    let whole = format!("{whole:0>width$}", width = places + 1);
    let (kept, dropped) = whole.split_at(whole.len() - places);
    let mut rest = dropped.bytes().chain(fraction.bytes());
    let first = rest.next().unwrap_or(b'0');
    let odd = kept.bytes().last().is_some_and(|d| d % 2 == 1);
    let up = first > b'5' || first == b'5' && (rest.any(|d| d != b'0') || odd);
    let mut kept = kept.as_bytes().to_vec();
    if up {
        let mut carry = true;
        for digit in kept.iter_mut().rev() {
            if *digit == b'9' {
                *digit = b'0';
            } else {
                *digit += 1;
                carry = false;
                break;
            }
        }
        if carry {
            kept.insert(0, b'1');
        }
    }
    let kept = std::str::from_utf8(&kept).expect("digits");
    format!("{kept}e{places}").parse().expect("a number")
}

fn format(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("format")?;
    expected("format", args.positional.len(), 1, 2)?;
    let spec = match args.positional.get(1) {
        None => String::new(),
        Some(&spec) => match vm.text(spec) {
            Some(text) => text.to_string(),
            None => {
                return Err(type_error(format!(
                    "format() argument 2 must be str, not {}",
                    vm.argument_type(spec)
                )));
            }
        },
    };
    let text = vm.format_text(args.positional[0], &spec)?;
    Ok(vm.string(text))
}

impl Vm {
    pub(super) fn attribute_name(&self, name: Value) -> VmResult<Text> {
        self.text(name).ok_or_else(|| {
            type_error(format!(
                "attribute name must be string, not '{}'",
                self.type_name(name)
            ))
        })
    }
}

fn getattr(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("getattr")?;
    expected("getattr", args.positional.len(), 2, 3)?;
    let name = vm.attribute_name(args.positional[1])?;
    match vm.get_attribute(args.positional[0], &name) {
        Err(e) if e.kind.is_a(ExcKind::AttributeError) && args.positional.len() == 3 => {
            Ok(args.positional[2])
        }
        result => result,
    }
}

fn hasattr(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("hasattr")?;
    expected("hasattr", args.positional.len(), 2, 2)?;
    let name = vm.attribute_name(args.positional[1])?;
    match vm.get_attribute(args.positional[0], &name) {
        Ok(_) => Ok(Value::Bool(true)),
        Err(e) if e.kind.is_a(ExcKind::AttributeError) => Ok(Value::Bool(false)),
        Err(e) => Err(e),
    }
}

fn setattr(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("setattr")?;
    expected("setattr", args.positional.len(), 3, 3)?;
    let name = vm.attribute_name(args.positional[1])?;
    vm.set_attribute(args.positional[0], &name, args.positional[2])?;
    Ok(Value::None)
}

fn delattr(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("delattr")?;
    expected("delattr", args.positional.len(), 2, 2)?;
    let name = vm.attribute_name(args.positional[1])?;
    vm.delete_attribute(args.positional[0], &name)?;
    Ok(Value::None)
}

fn hash(vm: &mut Vm, args: Args) -> R {
    let value = one("hash", &args)?;
    let hash = vm.hash_of(value)?;
    hash_value(hash)
}

/// What `hash()` returns or raises.
pub(super) fn hash_value(hash: Result<u64, HashError>) -> VmResult<Value> {
    match hash {
        Ok(h) => Ok(Value::Int(h as i64)),
        Err(HashError::Unhashable(kind)) => Err(type_error(format!("unhashable type: '{kind}'"))),
        Err(HashError::TooDeep | HashError::NeedsMachine) => Err(too_deep()),
    }
}

fn id(_vm: &mut Vm, args: Args) -> R {
    let value = one("id", &args)?;
    Ok(Value::Int(match value {
        Value::Obj(_) | Value::Native(_) => Vm::address(value) as i64,
        Value::None => 0x1_0000,
        Value::Bool(b) => 0x2_0000 + i64::from(b),
        Value::Int(i) => i.wrapping_mul(32).wrapping_add(0x4_0000),
        Value::Float(f) => (f.to_bits() >> 3) as i64,
        Value::Undefined => 0,
    }))
}

fn input(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("input")?;
    expected("input", args.positional.len(), 0, 1)?;
    let prompt = match args.positional.first() {
        Some(&prompt) => vm.str_of(prompt)?,
        None => String::new(),
    };
    // A reader of the host shows the prompt itself, when nothing else is in the way.
    let by_host =
        vm.replaced_stream(Stream::In).is_none() && vm.replaced_stream(Stream::Out).is_none();
    let from_host = match by_host {
        true => {
            vm.flush()?;
            vm.host_line(&prompt).transpose()?
        }
        false => None,
    };
    if from_host.is_none() {
        vm.print_text(&prompt)?;
        vm.flush()?;
    }
    let line = match vm.replaced_stream(Stream::In) {
        None => match from_host {
            Some(line) => line,
            None => vm.read_input()?,
        },
        Some(file) => {
            let roots = vm.root_all(&[file]);
            let readline = vm.get_attribute(file, "readline")?;
            vm.roots.push(readline);
            let line = vm.call_value(readline, &[])?;
            let text = vm.str_of(line)?;
            vm.roots.truncate(roots);
            text
        }
    };
    if line.is_empty() {
        return Err(error(ExcKind::EOFError, "EOF when reading a line"));
    }
    let line = line.strip_suffix('\n').unwrap_or(&line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    Ok(vm.string(line))
}

impl Vm {
    /// Whether `actual` is one of the classes of the second argument of `isinstance` or
    /// `issubclass`, or derives from one: a class, or a tuple of classes and of such tuples. As in
    /// CPython, what follows the first that matches is not looked at.
    fn is_one_of(
        &mut self,
        actual: ObjRef,
        classes: Value,
        refusal: &str,
        depth: u32,
    ) -> VmResult<bool> {
        self.work(1)?;
        match self.heap.object(classes) {
            Some(Object::Class(_)) => match classes {
                Value::Obj(class) => Ok(self.is_subclass(actual, class)),
                _ => unreachable!("a class is in the heap"),
            },
            Some(Object::Tuple(_)) if depth < 100 => {
                let mut at = 0;
                while let Some(item) = self.sequence_item(classes, at) {
                    if self.is_one_of(actual, item, refusal, depth + 1)? {
                        return Ok(true);
                    }
                    at += 1;
                }
                Ok(false)
            }
            // A union, such as `int | None`, says which classes it is of.
            Some(Object::Instance(_)) if depth < 100 => {
                let members = self
                    .symbols
                    .lookup("__tern_classes__")
                    .zip(self.instance_class(classes))
                    .and_then(|(symbol, class)| self.class_lookup(class, symbol));
                let Some(method) = members else {
                    return Err(type_error(refusal));
                };
                let roots = self.root_all(&[classes, method]);
                let result = self.call_value(method, &[classes]).and_then(|members| {
                    self.roots.push(members);
                    self.is_one_of(actual, members, refusal, depth + 1)
                });
                self.roots.truncate(roots);
                result
            }
            _ => Err(type_error(refusal)),
        }
    }
}

fn isinstance(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("isinstance")?;
    expected("isinstance", args.positional.len(), 2, 2)?;
    let refusal = "isinstance() arg 2 must be a type, a tuple of types, or a union";
    let actual = vm.class_of(args.positional[0]);
    let found = vm.is_one_of(actual, args.positional[1], refusal, 0)?;
    Ok(Value::Bool(found))
}

fn issubclass(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("issubclass")?;
    expected("issubclass", args.positional.len(), 2, 2)?;
    let Some((sub, _)) = vm.as_class(args.positional[0]) else {
        return Err(type_error("issubclass() arg 1 must be a class"));
    };
    let refusal = "issubclass() arg 2 must be a class, a tuple of classes, or a union";
    let found = vm.is_one_of(sub, args.positional[1], refusal, 0)?;
    Ok(Value::Bool(found))
}

fn iter(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("iter")?;
    expected("iter", args.positional.len(), 1, 2)?;
    if args.positional.len() == 2 {
        return Err(error(
            ExcKind::NotImplementedError,
            "iter(callable, sentinel) is not supported by this version of Tern yet",
        ));
    }
    vm.iterator(args.positional[0])
}

fn next(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("next")?;
    expected("next", args.positional.len(), 1, 2)?;
    let iterator = args.positional[0];
    // What a generator returns goes with the `StopIteration`.
    if let Some(generator) = vm.as_iterating(iterator) {
        return match vm.resume_generator(generator, Input::Send(Value::None))? {
            Step::Yielded(item) => Ok(item),
            Step::Returned(value) => match args.positional.get(1) {
                Some(&default) => Ok(default),
                None => Err(stop_iteration(value)),
            },
        };
    }
    // The `StopIteration` of a `__next__` carries on as it was raised.
    if let Some(method) = vm.special(iterator, Special::Next)
        && !matches!(method, Value::None)
    {
        return match vm.call_special(iterator, method, &[]) {
            Err(e) if e.kind.is_a(ExcKind::StopIteration) && args.positional.len() == 2 => {
                Ok(args.positional[1])
            }
            result => result,
        };
    }
    match vm.next_item(iterator)? {
        Some(item) => Ok(item),
        None => match args.positional.get(1) {
            Some(&default) => Ok(default),
            None => Err(error(ExcKind::StopIteration, "")),
        },
    }
}

fn extremum(vm: &mut Vm, mut args: Args, name: &str, op: CmpOp) -> R {
    let key = args.keyword("key");
    let default = args.keyword("default");
    args.no_more_keywords(name)?;
    let key = key.filter(|k| !matches!(k, Value::None));
    if args.positional.is_empty() {
        return Err(type_error(format!(
            "{name} expected at least 1 argument, got 0"
        )));
    }
    if args.positional.len() > 1 && default.is_some() {
        return Err(type_error(format!(
            "Cannot specify a default for {name}() with multiple positional arguments"
        )));
    }
    let roots = vm.roots.len();
    let result = extremum_of(vm, &args, name, op, key, default);
    vm.roots.truncate(roots);
    result
}

fn extremum_of(
    vm: &mut Vm,
    args: &Args,
    name: &str,
    op: CmpOp,
    key: Option<Value>,
    default: Option<Value>,
) -> R {
    let mut best: Option<(Value, Value)> = None;
    let iterator = match args.positional[..] {
        [iterable] => Some(vm.rooted_iterator(iterable)?),
        _ => None,
    };
    // Two root slots hold the best key and item so far: the others are garbage.
    let slot = vm.roots.len();
    vm.roots.extend([Value::Undefined; 2]);
    let consider = |vm: &mut Vm, item: Value, best: &mut Option<(Value, Value)>| -> VmResult<()> {
        vm.roots.push(item);
        let k = match key {
            Some(function) => {
                let k = vm.call_value(function, &[item])?;
                vm.roots.push(k);
                k
            }
            None => item,
        };
        let better = match best {
            None => true,
            Some((best_key, _)) => vm.compare(op, k, *best_key)?,
        };
        if better {
            vm.roots[slot] = k;
            vm.roots[slot + 1] = item;
            *best = Some((k, item));
        }
        vm.roots.truncate(slot + 2);
        Ok(())
    };
    if let Some(iterator) = iterator {
        while let Some(item) = vm.next_in_loop(iterator)? {
            consider(vm, item, &mut best)?;
        }
    } else {
        for &item in &args.positional {
            consider(vm, item, &mut best)?;
        }
    }
    match (best, default) {
        (Some((_, item)), _) => Ok(item),
        (None, Some(default)) => Ok(default),
        (None, None) => Err(value_error(format!("{name}() iterable argument is empty"))),
    }
}

fn max(vm: &mut Vm, args: Args) -> R {
    extremum(vm, args, "max", CmpOp::Gt)
}

fn min(vm: &mut Vm, args: Args) -> R {
    extremum(vm, args, "min", CmpOp::Lt)
}

fn sorted(vm: &mut Vm, mut args: Args) -> R {
    let key = args.keyword("key");
    let reverse = args.keyword("reverse");
    args.no_more_keywords("sorted")?;
    expected("sorted", args.positional.len(), 1, 1)?;
    let key = key.filter(|k| !matches!(k, Value::None));
    let reverse = vm.flag(reverse)?;
    let items = vm.copied_items(args.positional[0])?;
    let sorted = vm.sort_values(items, key, reverse)?;
    Ok(vm.list(sorted))
}

/// The total of a compensated addition. Past an infinity the compensation means nothing.
fn compensated(sum: f64, compensation: f64) -> f64 {
    if compensation != 0.0 && compensation.is_finite() {
        sum + compensation
    } else {
        sum
    }
}

fn sum(vm: &mut Vm, mut args: Args) -> R {
    let start = args.keyword("start");
    args.no_more_keywords("sum")?;
    if args.positional.is_empty() {
        return Err(type_error(
            "sum() takes at least 1 positional argument (0 given)",
        ));
    }
    if args.positional.len() > 2 {
        return Err(type_error(format!(
            "sum() takes at most 2 arguments ({} given)",
            args.positional.len()
        )));
    }
    let start = args
        .positional
        .get(1)
        .copied()
        .or(start)
        .unwrap_or(Value::Int(0));
    if vm.heap.as_str(start).is_some() {
        return Err(type_error(
            "sum() can't sum strings [use ''.join(seq) instead]",
        ));
    }
    let roots = vm.roots.len();
    let iterator = vm.rooted_iterator(args.positional[0])?;
    // One root slot for the running total.
    let slot = vm.roots.len();
    vm.roots.push(start);
    let mut total = start;
    // CPython adds a run of floats with Neumaier's compensation. Only exact floats and ints take part (since
    // a 3.14 bugfix release bools do not), and after the first other item it is never taken up again.
    let mut left_the_run = false;
    let mut compensation = 0.0f64;
    let mut compensating = matches!(start, Value::Float(_));
    while let Some(item) = vm.next_in_loop(iterator)? {
        // Integers need neither the general addition nor the collector: they are not objects.
        if let (Value::Int(a), Value::Int(b)) = (total, item) {
            total = Value::Int(a.checked_add(b).ok_or_else(overflow)?);
            vm.roots[slot] = total;
            continue;
        }
        if let (true, Value::Float(sum)) = (compensating, total) {
            let number = match item {
                Value::Float(x) => Some(x),
                Value::Int(i) => Some(i as f64),
                _ => None,
            };
            if let Some(x) = number {
                let t = sum + x;
                compensation += if sum.abs() >= x.abs() {
                    (sum - t) + x
                } else {
                    (x - t) + sum
                };
                total = Value::Float(t);
                continue;
            }
            total = Value::Float(compensated(sum, compensation));
            compensating = false;
            left_the_run = true;
        }
        total = vm.add(total, item)?;
        vm.roots[slot] = total;
        if !left_the_run && matches!(total, Value::Float(_)) && matches!(item, Value::Float(_)) {
            compensating = true;
            compensation = 0.0;
        }
    }
    if let (true, Value::Float(sum)) = (compensating, total) {
        total = Value::Float(compensated(sum, compensation));
    }
    vm.roots.truncate(roots);
    Ok(total)
}
