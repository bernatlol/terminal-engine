//! `repr()` and `str()` of every built-in value, character for character as CPython prints them.

use super::Vm;
use super::dict::DictKind;
use super::error::{ExcKind, VmResult, error, type_error};
use super::object::{Object, ViewKind};
use super::ops::{DEPTH_LIMIT, check_length};
use super::special::Special;
use super::unicode::is_printable;
use super::value::{ObjRef, Value};

/// Containers that may be nested while printing one; deeper ones raise `RecursionError`.
const NESTING_LIMIT: usize = DEPTH_LIMIT as usize;

/// `repr(float)`: the shortest text that reads back as the same number.
pub(super) fn float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.into();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value == 0.0 {
        return format!("{sign}0.0");
    }
    let (digits, exponent) = shortest_digits(value.abs());
    format!("{sign}{}", layout_shortest(&digits, exponent))
}

/// The digits of the shortest representation and the decimal exponent of the first one.
pub(super) fn shortest_digits(value: f64) -> (String, i32) {
    let mut scientific = format!("{value:e}");
    // When two texts of that length are equally near, Rust may take either and CPython takes the
    // even one. Rounding to that length with ties to even gives it, if it still reads back.
    let length = scientific.split_once('e').map_or(0, |(mantissa, _)| {
        mantissa.chars().filter(char::is_ascii_digit).count()
    });
    let rounded = format!("{value:.p$e}", p = length.saturating_sub(1));
    if rounded != scientific && rounded.parse() == Ok(value) {
        scientific = rounded;
    }
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("scientific notation has an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    (digits, exponent.parse().expect("a decimal exponent"))
}

/// Lays shortest digits out the way `repr` does: positional for exponents in `-4..16`.
fn layout_shortest(digits: &str, exponent: i32) -> String {
    if (-4..16).contains(&exponent) {
        let point = exponent + 1;
        if point <= 0 {
            format!("0.{}{digits}", "0".repeat(point.unsigned_abs() as usize))
        } else if point as usize >= digits.len() {
            format!("{digits}{}.0", "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        }
    } else {
        let rest = &digits[1..];
        let dot = if rest.is_empty() { "" } else { "." };
        format!(
            "{}{dot}{rest}e{}{:02}",
            &digits[..1],
            if exponent < 0 { '-' } else { '+' },
            exponent.abs()
        )
    }
}

/// What `ascii()` does to a `repr`: every character outside ASCII is written as an escape.
pub(super) fn ascii_escape(repr: &str) -> String {
    let mut out = String::with_capacity(repr.len());
    for c in repr.chars() {
        match c as u32 {
            0..=0x7f => out.push(c),
            n @ 0x80..=0xff => out.push_str(&format!("\\x{n:02x}")),
            n @ 0x100..=0xffff => out.push_str(&format!("\\u{n:04x}")),
            n => out.push_str(&format!("\\U{n:08x}")),
        }
    }
    out
}

/// `repr(str)`.
pub(super) fn str_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if is_printable(c) => out.push(c),
            c => match c as u32 {
                n @ 0..=0xff => out.push_str(&format!("\\x{n:02x}")),
                n @ 0x100..=0xffff => out.push_str(&format!("\\u{n:04x}")),
                n => out.push_str(&format!("\\U{n:08x}")),
            },
        }
    }
    out.push(quote);
    out
}

impl Vm {
    /// A stand-in for the address CPython prints in `<... at 0x...>`.
    pub(super) fn address(value: Value) -> usize {
        match value {
            Value::Obj(r) => 0x1000_0000 + r.0 as usize * 32,
            Value::Native(native) => std::ptr::from_ref(native) as usize,
            _ => 0,
        }
    }

    pub(super) fn repr_of(&mut self, value: Value) -> VmResult<String> {
        self.work(1)?;
        Ok(match value {
            Value::Undefined => "<undefined>".into(),
            Value::None => "None".into(),
            Value::Bool(true) => "True".into(),
            Value::Bool(false) => "False".into(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => float_repr(f),
            Value::Native(native) => format!("<built-in function {}>", native.name),
            Value::Obj(r) => {
                // A `__repr__` of the program runs on its own: printing the object again inside
                // it calls it again, as in Python.
                if let Some(method) = self.special(value, Special::Repr) {
                    return self.special_text(value, method, "__repr__");
                }
                if self.repr_stack.contains(&r) {
                    return Ok(match self.heap.get(r) {
                        Object::List(_) => "[...]".into(),
                        Object::Dict(_) => "{...}".into(),
                        Object::Tuple(_) => "(...)".into(),
                        Object::Deque(_) => "[...]".into(),
                        _ => "...".into(),
                    });
                }
                if self.repr_stack.len() >= NESTING_LIMIT {
                    return Err(error(
                        ExcKind::RecursionError,
                        "maximum recursion depth exceeded while getting the repr of an object",
                    ));
                }
                self.repr_stack.push(r);
                let result = self.repr_object(value);
                self.repr_stack.pop();
                result?
            }
        })
    }

    /// `repr` of each item, separated by commas. The items are rooted while it runs: printing one
    /// can run code that removes the others from their container.
    pub(super) fn repr_items(&mut self, items: &[Value]) -> VmResult<String> {
        let roots = self.root_all(items);
        let text = self.join_reprs(items);
        self.roots.truncate(roots);
        text
    }

    fn join_reprs(&mut self, items: &[Value]) -> VmResult<String> {
        let mut parts = Vec::with_capacity(items.len());
        let mut length = 0;
        for &item in items {
            let part = self.repr_of(item)?;
            length += part.len() + 2;
            self.check_text(length)?;
            parts.push(part);
        }
        Ok(parts.join(", "))
    }

    /// Fails when a text of this length, built of many parts, would be too long to hold: the same
    /// long part many times over could be.
    fn check_text(&mut self, length: usize) -> VmResult<()> {
        check_length(length)?;
        if length > 1 << 16 {
            self.check_memory(length * 2)?;
        }
        Ok(())
    }

    /// `repr` of a list, read as it is at each step: printing an item can change it.
    fn repr_list(&mut self, list: Value) -> VmResult<String> {
        let mut parts = Vec::with_capacity(self.sequence_len(list));
        let mut length = 0;
        while let Some(item) = self.sequence_item(list, parts.len()) {
            let roots = self.root_all(&[item]);
            let part = self.repr_of(item);
            self.roots.truncate(roots);
            let part = part?;
            length += part.len() + 2;
            self.check_text(length)?;
            parts.push(part);
        }
        Ok(format!("[{}]", parts.join(", ")))
    }

    /// `Point(x=1, y=2)`.
    fn repr_named_tuple(&mut self, class: ObjRef, items: &[Value]) -> VmResult<String> {
        let name = self.class(class).name.clone();
        let fields = self.named_tuple_fields(class);
        let roots = self.root_all(items);
        let mut parts = Vec::with_capacity(items.len());
        for (field, &item) in fields.iter().zip(items) {
            match self.repr_of(item) {
                Ok(text) => parts.push(format!("{field}={text}")),
                Err(e) => {
                    self.roots.truncate(roots);
                    return Err(e);
                }
            }
        }
        self.roots.truncate(roots);
        Ok(format!("{name}({})", parts.join(", ")))
    }

    /// A `Counter` shows its entries the most common first, or in order when the counts do not
    /// compare.
    fn repr_counter(&mut self, counter: Value) -> VmResult<String> {
        let ordered = match self.most_common(counter) {
            Ok(entries) => entries,
            Err(e) if e.kind.is_a(ExcKind::TypeError) => self.dict(counter).iter().collect(),
            Err(e) => return Err(e),
        };
        let roots = self.roots.len();
        for &(key, value) in &ordered {
            self.roots.extend([key, value]);
        }
        let mut parts = Vec::with_capacity(ordered.len());
        let mut length = 0;
        for (key, value) in ordered {
            let key = self.repr_of(key)?;
            let part = format!("{key}: {}", self.repr_of(value)?);
            length += part.len() + 2;
            check_length(length)?;
            parts.push(part);
        }
        self.roots.truncate(roots);
        Ok(format!("Counter({{{}}})", parts.join(", ")))
    }

    fn repr_dict(&mut self, dict: Value) -> VmResult<String> {
        let mut parts = Vec::with_capacity(self.dict_len(dict));
        let mut length = 0;
        let mut position = 0;
        while let Some((at, key, value)) = self.dict(dict).next_from(position) {
            position = at + 1;
            let roots = self.root_all(&[key, value]);
            let key = self.repr_of(key);
            let part = key.and_then(|key| Ok(format!("{key}: {}", self.repr_of(value)?)));
            self.roots.truncate(roots);
            let part = part?;
            length += part.len() + 2;
            self.check_text(length)?;
            parts.push(part);
        }
        Ok(format!("{{{}}}", parts.join(", ")))
    }

    fn repr_object(&mut self, value: Value) -> VmResult<String> {
        let Value::Obj(r) = value else {
            unreachable!("only heap values get here");
        };
        Ok(match self.heap.get(r) {
            Object::Free => "<freed object>".into(),
            Object::Str(s) => {
                let text = s.text();
                self.check_memory(text.len().saturating_mul(2))?;
                self.work_bytes(text.len())?;
                str_repr(&text)
            }
            Object::List(_) => self.repr_list(value)?,
            Object::Tuple(tuple) => {
                let (items, class) = (tuple.to_vec(), tuple.class);
                match (class, items.len()) {
                    (Some(class), _) => self.repr_named_tuple(class, &items)?,
                    (None, 1) => format!("({},)", self.repr_items(&items)?),
                    (None, _) => format!("({})", self.repr_items(&items)?),
                }
            }
            Object::Dict(dict) => match dict.kind {
                DictKind::Plain => self.repr_dict(value)?,
                DictKind::Default(factory) => {
                    let factory = match factory {
                        Value::None => "None".to_string(),
                        _ => self.repr_of(factory)?,
                    };
                    format!("defaultdict({factory}, {})", self.repr_dict(value)?)
                }
                DictKind::Ordered if dict.is_empty() => "OrderedDict()".into(),
                DictKind::Ordered => format!("OrderedDict({})", self.repr_dict(value)?),
                DictKind::Counter if dict.is_empty() => "Counter()".into(),
                DictKind::Counter => self.repr_counter(value)?,
            },
            Object::Deque(deque) => {
                let items: Vec<Value> = deque.items.iter().copied().collect();
                let maxlen = deque.maxlen;
                let items = self.repr_items(&items)?;
                match maxlen {
                    Some(maxlen) => format!("deque([{items}], maxlen={maxlen})"),
                    None => format!("deque([{items}])"),
                }
            }
            &Object::TupleGetter(at) => {
                format!("_tuplegetter({at}, 'Alias for field number {at}')")
            }
            Object::Set(set) => {
                let frozen = set.frozen;
                let items: Vec<Value> = set.iter().collect();
                match (frozen, items.is_empty()) {
                    (false, true) => "set()".into(),
                    (true, true) => "frozenset()".into(),
                    (false, false) => format!("{{{}}}", self.repr_items(&items)?),
                    (true, false) => format!("frozenset({{{}}})", self.repr_items(&items)?),
                }
            }
            Object::Range(range) => {
                if range.step == 1 {
                    format!("range({}, {})", range.start, range.stop)
                } else {
                    format!("range({}, {}, {})", range.start, range.stop, range.step)
                }
            }
            Object::Slice(parts) => {
                let parts = **parts;
                format!("slice({})", self.repr_items(&parts)?)
            }
            Object::Cell(_) => format!("<cell at {:#x}>", Self::address(value)),
            Object::Function(function) => {
                // `functools.wraps` gives a function the name of another.
                let renamed = function.attributes.as_ref().and_then(|attributes| {
                    attributes
                        .iter()
                        .find(|&(key, _)| {
                            self.heap.as_str(key).is_some_and(|k| &*k == "__qualname__")
                        })
                        .and_then(|(_, name)| self.heap.as_str(name))
                });
                let name =
                    renamed.map_or_else(|| function.code.qualname.to_string(), |n| n.to_string());
                format!("<function {name} at {:#x}>", Self::address(value))
            }
            &Object::BoundMethod { receiver, function } => {
                if let Some(Object::Function(method)) = self.heap.object(function) {
                    let name = method.code.qualname.clone();
                    let roots = self.root_all(&[receiver]);
                    let text = self.repr_of(receiver);
                    self.roots.truncate(roots);
                    return Ok(format!("<bound method {name} of {}>", text?));
                }
                let name = match function {
                    Value::Native(native) => native.name.to_string(),
                    _ => "?".to_string(),
                };
                let kind = self.type_name(receiver);
                format!(
                    "<built-in method {name} of {kind} object at {:#x}>",
                    Self::address(receiver)
                )
            }
            Object::Class(class) => {
                if class.is_builtin() && &*class.module == "builtins" {
                    format!("<class '{}'>", class.qualname)
                } else {
                    format!("<class '{}.{}'>", class.module, class.qualname)
                }
            }
            Object::Instance(instance) => {
                if instance.exc.is_some() {
                    self.exception_repr(value)?
                } else {
                    self.default_repr(value)
                }
            }
            Object::NotImplemented => "NotImplemented".into(),
            Object::Module(module) => {
                let file = module
                    .script
                    .and_then(|index| self.module_text(index, "__file__"));
                match file {
                    Some(file) if file.starts_with('<') => {
                        format!("<module '{}' (frozen)>", module.name)
                    }
                    Some(file) => format!("<module '{}' from '{file}'>", module.name),
                    None => format!("<module '{}' (built-in)>", module.name),
                }
            }
            &Object::MethodDescriptor { native, class, .. } => format!(
                "<method '{}' of '{}' objects>",
                native.name,
                self.class(class).name
            ),
            Object::Property(_) => format!("<property object at {:#x}>", Self::address(value)),
            &Object::StaticMethod(function) => {
                format!("<staticmethod({})>", self.repr_of(function)?)
            }
            &Object::ClassMethod(function) => {
                format!("<classmethod({})>", self.repr_of(function)?)
            }
            Object::Super(proxy) => {
                let proxy = **proxy;
                let class = self.class(proxy.class).name.clone();
                let object = match self.as_class(proxy.object) {
                    Some(_) => self.class(proxy.object_class).name.clone(),
                    None => format!("{} object", self.class(proxy.object_class).name).into(),
                };
                format!("<super: <class '{class}'>, <{object}>>")
            }
            Object::Generator(generator) => {
                let name = generator.code.qualname.clone();
                let kind = self.type_name(value);
                format!("<{kind} object {name} at {:#x}>", Self::address(value))
            }
            Object::CoroutineWrapper(_) => {
                format!("<coroutine_wrapper object at {:#x}>", Self::address(value))
            }
            Object::Iter(_) => {
                let name = self.type_name(value);
                format!("<{name} object at {:#x}>", Self::address(value))
            }
            &Object::View { kind, dict } => {
                let ordered = matches!(self.dict_kind(Value::Obj(dict)), Some(DictKind::Ordered));
                let items = self.sequence_items(value)?;
                let name = match kind {
                    ViewKind::Keys if ordered => "odict_keys",
                    ViewKind::Values if ordered => "odict_values",
                    ViewKind::Items if ordered => "odict_items",
                    ViewKind::Keys => "dict_keys",
                    ViewKind::Values => "dict_values",
                    ViewKind::Items => "dict_items",
                };
                let text = self.repr_items(&items)?;
                format!("{name}([{text}])")
            }
        })
    }

    /// `object.__repr__`.
    pub(super) fn default_repr(&self, value: Value) -> String {
        let class = self.class(self.class_of(value));
        let module = if &*class.module == "builtins" {
            String::new()
        } else {
            format!("{}.", class.module)
        };
        format!(
            "<{module}{} object at {:#x}>",
            class.qualname,
            Self::address(value)
        )
    }

    /// Calls a `__repr__`, `__str__` or `__format__` of the program, which must give a string.
    fn special_text(&mut self, object: Value, method: Value, name: &str) -> VmResult<String> {
        let result = self.call_special(object, method, &[])?;
        match self.heap.as_str(result) {
            Some(text) => Ok(text.to_string()),
            None => Err(type_error(format!(
                "{name} returned non-string (type {})",
                self.type_name(result)
            ))),
        }
    }

    pub(super) fn str_of(&mut self, value: Value) -> VmResult<String> {
        if let Some(text) = self.heap.as_str(value) {
            return Ok(text.to_string());
        }
        if let Some(method) = self.special(value, Special::Str) {
            return self.special_text(value, method, "__str__");
        }
        if self.exception(value).is_some() {
            return self.exception_str(value);
        }
        // `object.__str__` gives what `__repr__` returns, and `str()` checks it as its own.
        if let Some(method) = self.special(value, Special::Repr) {
            return self.special_text(value, method, "__str__");
        }
        self.repr_of(value)
    }
}
