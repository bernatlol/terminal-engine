//! The two halves of `json` that are native: reading the text and writing it.

use std::fmt::Write;

use super::super::Vm;
use super::super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::super::object::Object;
use super::super::ops::check_length;
use super::super::repr::float_repr;
use super::super::value::{Args, Native, ObjRef, Value};
use super::Attributes;

type R = VmResult<Value>;

/// Containers that may be nested, as in CPython's recursion limit.
const MAX_DEPTH: usize = 1000;

fn too_deep(what: &str) -> Box<super::super::PyError> {
    error(
        ExcKind::RecursionError,
        format!("maximum recursion depth exceeded while {what} a JSON object"),
    )
}

// ----- Reading -----

/// The message of a `JSONDecodeError` and the byte it is at.
type Mistake = (String, usize);

enum Failure {
    Syntax(Mistake),
    Raised(Box<super::super::PyError>),
}

impl From<Box<super::super::PyError>> for Failure {
    fn from(e: Box<super::super::PyError>) -> Failure {
        Failure::Raised(e)
    }
}

fn mistake<T>(message: &str, at: usize) -> Result<T, Failure> {
    Err(Failure::Syntax((message.to_string(), at)))
}

struct Decoder<'a> {
    vm: &'a mut Vm,
    text: &'a str,
    at: usize,
    strict: bool,
    object_hook: Value,
    pairs_hook: Value,
    parse_float: Value,
    parse_int: Value,
    parse_constant: Value,
    depth: usize,
}

impl Decoder<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// The four hex digits after the `\u` whose `u` is at `at`.
    fn hex(&self, at: usize) -> Result<u32, Failure> {
        let digits = self
            .text
            .get(at + 1..at + 5)
            .filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
        match digits.and_then(|d| u32::from_str_radix(d, 16).ok()) {
            Some(code) => Ok(code),
            None => mistake("Invalid \\uXXXX escape", at),
        }
    }

    /// A string; `at` is after its opening quote.
    fn string(&mut self) -> Result<String, Failure> {
        let begin = self.at - 1;
        let mut out = String::new();
        loop {
            let rest = &self.text[self.at..];
            let Some(end) = rest.find(|c: char| c == '"' || c == '\\' || c < ' ') else {
                return mistake("Unterminated string starting at", begin);
            };
            out.push_str(&rest[..end]);
            self.at += end + 1;
            match rest.as_bytes()[end] {
                b'"' => return Ok(out),
                b'\\' => {}
                control => {
                    if self.strict {
                        return mistake("Invalid control character at", self.at - 1);
                    }
                    out.push(control as char);
                    continue;
                }
            }
            let Some(escape) = self.text[self.at..].chars().next() else {
                return mistake("Unterminated string starting at", begin);
            };
            if escape != 'u' {
                out.push(match escape {
                    '"' | '\\' | '/' => escape,
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    _ => return mistake("Invalid \\escape", self.at - 1),
                });
                self.at += 1;
                continue;
            }
            let mut code = self.hex(self.at)?;
            self.at += 5;
            if (0xd800..=0xdbff).contains(&code) && self.text[self.at..].starts_with("\\u") {
                let low = self.hex(self.at + 1)?;
                if (0xdc00..=0xdfff).contains(&low) {
                    code = 0x10000 + (((code - 0xd800) << 10) | (low - 0xdc00));
                    self.at += 6;
                }
            }
            match char::from_u32(code) {
                Some(c) => out.push(c),
                None => {
                    return Err(Failure::Raised(value_error(
                        "surrogates are not allowed: a str cannot hold them",
                    )));
                }
            }
        }
    }

    fn call(&mut self, function: Value, text: &str) -> Result<Value, Failure> {
        let roots = self.vm.roots.len();
        let text = self.vm.string(text);
        let result = self.vm.call_value(function, &[text]);
        self.vm.roots.truncate(roots);
        Ok(result?)
    }

    fn number(&mut self) -> Result<Value, Failure> {
        let start = self.at;
        let bytes = self.text.as_bytes();
        let digits = |mut at: usize| {
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            at
        };
        let mut at = start + usize::from(bytes[start] == b'-');
        match bytes.get(at) {
            Some(b'0') => at += 1,
            Some(b'1'..=b'9') => at = digits(at),
            _ => return mistake("Expecting value", start),
        }
        let mut integer = true;
        if bytes.get(at) == Some(&b'.') && bytes.get(at + 1).is_some_and(u8::is_ascii_digit) {
            at = digits(at + 1);
            integer = false;
        }
        if matches!(bytes.get(at), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
            if bytes.get(at + 1 + sign).is_some_and(u8::is_ascii_digit) {
                at = digits(at + 1 + sign);
                integer = false;
            }
        }
        self.at = at;
        let text = &self.text[start..at];
        if integer {
            if !matches!(self.parse_int, Value::None) {
                return self.call(self.parse_int, text);
            }
            text.parse()
                .map(Value::Int)
                .map_err(|_| Failure::Raised(overflow()))
        } else {
            if !matches!(self.parse_float, Value::None) {
                return self.call(self.parse_float, text);
            }
            Ok(Value::Float(text.parse().unwrap_or(f64::NAN)))
        }
    }

    fn value(&mut self) -> Result<Value, Failure> {
        self.vm.work(1)?;
        let Some(first) = self.peek() else {
            return mistake("Expecting value", self.at);
        };
        let rest = &self.text[self.at..];
        for (word, value) in [
            ("null", Value::None),
            ("true", Value::Bool(true)),
            ("false", Value::Bool(false)),
        ] {
            if rest.starts_with(word) {
                self.at += word.len();
                return Ok(value);
            }
        }
        for (word, value) in [
            ("NaN", f64::NAN),
            ("Infinity", f64::INFINITY),
            ("-Infinity", f64::NEG_INFINITY),
        ] {
            if rest.starts_with(word) {
                self.at += word.len();
                if !matches!(self.parse_constant, Value::None) {
                    return self.call(self.parse_constant, word);
                }
                return Ok(Value::Float(value));
            }
        }
        match first {
            b'"' => {
                self.at += 1;
                let text = self.string()?;
                Ok(self.vm.string(text))
            }
            b'[' | b'{' => {
                if self.depth >= MAX_DEPTH {
                    return Err(Failure::Raised(too_deep("decoding")));
                }
                self.depth += 1;
                self.at += 1;
                let value = if first == b'[' {
                    self.array()
                } else {
                    self.object()
                };
                self.depth -= 1;
                value
            }
            b'-' | b'0'..=b'9' => self.number(),
            _ => mistake("Expecting value", self.at),
        }
    }

    /// The items of an array, kept rooted while the rest is read.
    fn array(&mut self) -> Result<Value, Failure> {
        let roots = self.vm.roots.len();
        self.space();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(self.vm.list(Vec::new()));
        }
        loop {
            let item = self.value()?;
            self.vm.roots.push(item);
            self.space();
            match self.peek() {
                Some(b']') => {
                    self.at += 1;
                    break;
                }
                Some(b',') => {}
                _ => return mistake("Expecting ',' delimiter", self.at),
            }
            let comma = self.at;
            self.at += 1;
            self.space();
            if self.peek() == Some(b']') {
                return mistake("Illegal trailing comma before end of array", comma);
            }
        }
        let items = self.vm.roots.split_off(roots);
        Ok(self.vm.list(items))
    }

    fn object(&mut self) -> Result<Value, Failure> {
        let roots = self.vm.roots.len();
        self.space();
        match self.peek() {
            Some(b'"') => loop {
                self.at += 1;
                let key = self.string()?;
                self.vm.work_bytes(key.len())?;
                let key = self.vm.string(key);
                self.vm.roots.push(key);
                self.space();
                if self.peek() != Some(b':') {
                    return mistake("Expecting ':' delimiter", self.at);
                }
                self.at += 1;
                self.space();
                let value = self.value()?;
                self.vm.roots.push(value);
                self.space();
                match self.peek() {
                    Some(b'}') => break,
                    Some(b',') => {}
                    _ => return mistake("Expecting ',' delimiter", self.at),
                }
                let comma = self.at;
                self.at += 1;
                self.space();
                match self.peek() {
                    Some(b'"') => {}
                    Some(b'}') => {
                        return mistake("Illegal trailing comma before end of object", comma);
                    }
                    _ => {
                        return mistake(
                            "Expecting property name enclosed in double quotes",
                            self.at,
                        );
                    }
                }
            },
            Some(b'}') => {}
            _ => return mistake("Expecting property name enclosed in double quotes", self.at),
        }
        // The `}`.
        self.at += 1;
        let entries: Vec<Value> = self.vm.roots[roots..].to_vec();
        let pairs_hook = self.pairs_hook;
        let result = if !matches!(pairs_hook, Value::None) {
            let pairs = entries
                .chunks_exact(2)
                .map(|pair| self.vm.tuple(pair.to_vec()))
                .collect();
            let pairs = self.vm.list(pairs);
            self.vm.roots.push(pairs);
            self.vm.call_value(pairs_hook, &[pairs])?
        } else {
            let dict = self.vm.new_dict();
            self.vm.roots.push(dict);
            for pair in entries.chunks_exact(2) {
                self.vm.work(1)?;
                self.vm.dict_set(dict, pair[0], pair[1])?;
            }
            match self.object_hook {
                Value::None => dict,
                hook => self.vm.call_value(hook, &[dict])?,
            }
        };
        self.vm.roots.truncate(roots);
        Ok(result)
    }
}

/// `_decode(text, strict, object_hook, object_pairs_hook, parse_float, parse_int,
/// parse_constant)`: `(None, value)`, or the message and the position of a mistake.
fn decode(vm: &mut Vm, args: Args) -> R {
    let &[
        text,
        strict,
        object_hook,
        pairs_hook,
        parse_float,
        parse_int,
        parse_constant,
    ] = &args.positional[..]
    else {
        return Err(type_error("_decode() takes 7 arguments"));
    };
    let Some(text) = vm.text(text) else {
        return Err(type_error("the JSON object must be str"));
    };
    vm.check_memory(text.len().saturating_mul(2))?;
    let strict = vm.truthy(strict)?;
    let roots = vm.roots.len();
    let mut decoder = Decoder {
        vm,
        text: &text,
        at: 0,
        strict,
        object_hook,
        pairs_hook,
        parse_float,
        parse_int,
        parse_constant,
        depth: 0,
    };
    decoder.space();
    let result = decoder.value().and_then(|value| {
        decoder.vm.roots.push(value);
        decoder.space();
        if decoder.at < decoder.text.len() {
            return mistake("Extra data", decoder.at);
        }
        Ok(value)
    });
    let pair = match result {
        Ok(value) => vec![Value::None, value],
        Err(Failure::Syntax((message, at))) => {
            let position = text[..at].chars().count();
            vec![vm.string(message), Value::Int(position as i64)]
        }
        Err(Failure::Raised(e)) => {
            vm.roots.truncate(roots);
            return Err(e);
        }
    };
    let pair = vm.tuple(pair);
    vm.roots.truncate(roots);
    Ok(pair)
}

// ----- Writing -----

struct Encoder {
    skip_keys: bool,
    ascii: bool,
    check_circular: bool,
    allow_nan: bool,
    indent: Option<String>,
    item_separator: String,
    key_separator: String,
    default: Value,
    sort_keys: bool,
    /// The containers that are being written, to notice one inside itself.
    open: Vec<ObjRef>,
    out: String,
    depth: usize,
}

impl Encoder {
    fn string(&mut self, text: &str) {
        self.out.push('"');
        for c in text.chars() {
            match c {
                '"' => self.out.push_str("\\\""),
                '\\' => self.out.push_str("\\\\"),
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                '\u{8}' => self.out.push_str("\\b"),
                '\u{c}' => self.out.push_str("\\f"),
                ' '..='~' => self.out.push(c),
                c if c >= ' ' && !self.ascii => self.out.push(c),
                c => {
                    let mut units = [0; 2];
                    for unit in c.encode_utf16(&mut units) {
                        let _ = write!(self.out, "\\u{unit:04x}");
                    }
                }
            }
        }
        self.out.push('"');
    }

    fn float(&mut self, value: f64) -> VmResult<String> {
        let text = if value.is_nan() {
            "NaN".to_string()
        } else if value == f64::INFINITY {
            "Infinity".to_string()
        } else if value == f64::NEG_INFINITY {
            "-Infinity".to_string()
        } else {
            return Ok(float_repr(value));
        };
        if !self.allow_nan {
            return Err(value_error(format!(
                "Out of range float values are not JSON compliant: {}",
                float_repr(value)
            )));
        }
        Ok(text)
    }

    fn open(&mut self, r: ObjRef) -> VmResult<()> {
        if self.check_circular {
            if self.open.contains(&r) {
                return Err(value_error("Circular reference detected"));
            }
            self.open.push(r);
        }
        if self.depth >= MAX_DEPTH {
            return Err(too_deep("encoding"));
        }
        self.depth += 1;
        Ok(())
    }

    fn close(&mut self) {
        if self.check_circular {
            self.open.pop();
        }
        self.depth -= 1;
    }

    fn line(&mut self) -> VmResult<()> {
        if let Some(indent) = &self.indent {
            check_length(indent.len().saturating_mul(self.depth) + self.out.len())?;
            self.out.push('\n');
            for _ in 0..self.depth {
                self.out.push_str(indent);
            }
        }
        Ok(())
    }

    fn value(&mut self, vm: &mut Vm, value: Value) -> VmResult<()> {
        vm.work(1)?;
        check_length(self.out.len())?;
        if self.out.len() > 1 << 16 {
            vm.check_memory(self.out.len() * 2)?;
        }
        let value = vm.unwrap_int(value);
        if let Some(text) = vm.text(value) {
            vm.work_bytes(text.len())?;
            vm.check_memory(self.out.len().saturating_add(text.len()))?;
            self.string(&text);
            return Ok(());
        }
        match value {
            Value::None => self.out.push_str("null"),
            Value::Bool(true) => self.out.push_str("true"),
            Value::Bool(false) => self.out.push_str("false"),
            Value::Int(i) => {
                let _ = write!(self.out, "{i}");
            }
            Value::Float(f) => {
                let text = self.float(f)?;
                self.out.push_str(&text);
            }
            _ => return self.container(vm, value),
        }
        Ok(())
    }

    fn container(&mut self, vm: &mut Vm, value: Value) -> VmResult<()> {
        let kind = match (value, vm.heap.object(value)) {
            (Value::Obj(r), Some(Object::List(_) | Object::Tuple(_))) => Some((r, true)),
            (Value::Obj(r), Some(Object::Dict(_))) => Some((r, false)),
            _ => None,
        };
        let Some((r, is_list)) = kind else {
            return self.unknown(vm, value);
        };
        if is_list {
            if vm.sequence_len(value) == 0 {
                self.out.push_str("[]");
                return Ok(());
            }
            self.open(r)?;
            self.out.push('[');
            let mut at = 0;
            // Read by position: `default` may change the list.
            while let Some(item) = vm.sequence_item(value, at) {
                if at > 0 {
                    self.out.push_str(&self.item_separator);
                }
                self.line()?;
                let roots = vm.root_all(&[item]);
                self.value(vm, item)?;
                vm.roots.truncate(roots);
                at += 1;
            }
            self.close();
            self.line()?;
            self.out.push(']');
            return Ok(());
        }
        if vm.dict_len(value) == 0 {
            self.out.push_str("{}");
            return Ok(());
        }
        self.open(r)?;
        self.out.push('{');
        vm.work(vm.dict_len(value))?;
        let entries: Vec<(Value, Value)> = vm.dict(value).iter().collect();
        let roots = vm.roots.len();
        for &(key, item) in &entries {
            vm.roots.extend([key, item]);
        }
        let entries = if self.sort_keys {
            // As `sorted(dict.items())`: by key, and the keys are all different.
            let positions = (0..entries.len() as i64).map(Value::Int).collect();
            let keys = entries.iter().map(|&(key, _)| key).collect();
            vm.sort_by_keys(positions, keys, false)?
                .into_iter()
                .filter_map(|at| match at {
                    Value::Int(at) => entries.get(at as usize).copied(),
                    _ => None,
                })
                .collect()
        } else {
            entries
        };
        let mut first = true;
        for (key, item) in entries {
            let key = vm.unwrap_int(key);
            let name = match (vm.text(key), key) {
                (Some(text), _) => text.to_string(),
                (None, Value::Float(f)) => self.float(f)?,
                (None, Value::Bool(true)) => "true".into(),
                (None, Value::Bool(false)) => "false".into(),
                (None, Value::None) => "null".into(),
                (None, Value::Int(i)) => i.to_string(),
                (None, _) if self.skip_keys => continue,
                (None, _) => {
                    return Err(type_error(format!(
                        "keys must be str, int, float, bool or None, not {}",
                        vm.type_name(key)
                    )));
                }
            };
            if !first {
                self.out.push_str(&self.item_separator);
            }
            first = false;
            self.line()?;
            self.string(&name);
            self.out.push_str(&self.key_separator);
            self.value(vm, item)?;
        }
        vm.roots.truncate(roots);
        self.close();
        if !first {
            self.line()?;
        }
        self.out.push('}');
        Ok(())
    }

    /// What is not JSON: `default` may turn it into something that is.
    fn unknown(&mut self, vm: &mut Vm, value: Value) -> VmResult<()> {
        if matches!(self.default, Value::None) {
            return Err(type_error(format!(
                "Object of type {} is not JSON serializable",
                vm.type_name(value)
            )));
        }
        let r = match value {
            Value::Obj(r) => Some(r),
            _ => None,
        };
        if let Some(r) = r {
            self.open(r)?;
        }
        let roots = vm.root_all(&[value]);
        let replacement = vm.call_value(self.default, &[value])?;
        vm.roots.push(replacement);
        self.value(vm, replacement)?;
        vm.roots.truncate(roots);
        if r.is_some() {
            self.close();
        }
        Ok(())
    }
}

/// `_encode(value, skipkeys, ensure_ascii, check_circular, allow_nan, indent, item_separator,
/// key_separator, default, sort_keys)`.
fn encode(vm: &mut Vm, args: Args) -> R {
    let &[
        value,
        skip_keys,
        ascii,
        check,
        nan,
        indent,
        item,
        key,
        default,
        sort,
    ] = &args.positional[..]
    else {
        return Err(type_error("_encode() takes 10 arguments"));
    };
    let text = |vm: &Vm, value: Value| -> VmResult<String> {
        vm.text(value)
            .map(|t| t.to_string())
            .ok_or_else(|| type_error("separators must be strings"))
    };
    let mut encoder = Encoder {
        skip_keys: vm.truthy(skip_keys)?,
        ascii: vm.truthy(ascii)?,
        check_circular: vm.truthy(check)?,
        allow_nan: vm.truthy(nan)?,
        indent: match indent {
            Value::None => None,
            _ => Some(text(vm, indent)?),
        },
        item_separator: text(vm, item)?,
        key_separator: text(vm, key)?,
        default,
        sort_keys: vm.truthy(sort)?,
        open: Vec::new(),
        out: String::new(),
        depth: 0,
    };
    let roots = vm.roots.len();
    let result = encoder.value(vm, value);
    vm.roots.truncate(roots);
    result?;
    Ok(vm.string(encoder.out))
}

static FUNCTIONS: &[Native] = &[
    Native {
        name: "_decode",
        func: decode,
    },
    Native {
        name: "_encode",
        func: encode,
    },
];

pub(super) fn setup(_vm: &mut Vm) -> Attributes {
    super::natives(FUNCTIONS)
}
