//! The methods of `str`.

use super::methods;
use crate::vm::Vm;
use crate::vm::args::{expected, takes};
use crate::vm::containers::reserve;
use crate::vm::error::{ExcKind, VmResult, type_error, value_error};
use crate::vm::object::{Object, PyStr, Text};
use crate::vm::ops::check_length;
use crate::vm::unicode::{
    self, is_alnum, is_alpha, is_cased, is_decimal, is_digit, is_lower, is_numeric, is_printable,
    is_titlecase, is_upper,
};
use crate::vm::value::{Args, Value};

type R = VmResult<Value>;

methods! { STR:
    "capitalize" => capitalize, "casefold" => casefold, "center" => center, "count" => count,
    "endswith" => endswith, "expandtabs" => expandtabs, "find" => find, "format" => format,
    "format_map" => format_map, "index" => index, "isalnum" => isalnum, "isalpha" => isalpha, "isascii" => isascii,
    "isdecimal" => isdecimal, "isdigit" => isdigit, "isidentifier" => isidentifier,
    "islower" => islower, "isnumeric" => isnumeric, "isprintable" => isprintable,
    "isspace" => isspace, "istitle" => istitle, "isupper" => isupper, "join" => join,
    "ljust" => ljust, "lower" => lower, "lstrip" => lstrip, "maketrans" => maketrans,
    "partition" => partition,
    "removeprefix" => removeprefix, "removesuffix" => removesuffix, "replace" => replace,
    "rfind" => rfind, "rindex" => rindex, "rjust" => rjust, "rpartition" => rpartition,
    "rsplit" => rsplit, "rstrip" => rstrip, "split" => split, "splitlines" => splitlines,
    "startswith" => startswith, "strip" => strip, "swapcase" => swapcase, "title" => title,
    "translate" => translate,
    "upper" => upper, "zfill" => zfill,
}

/// Python's whitespace: the Unicode ones plus the separators `\x1c` to `\x1f`.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

fn self_str(vm: &mut Vm, args: &Args, name: &str, min: usize, max: usize) -> VmResult<Text> {
    args.no_keywords(name)?;
    let given = args.positional.len().saturating_sub(1);
    // CPython words the count of the methods with optional arguments another way.
    if min < max {
        expected(name.trim_start_matches("str."), given, min, max)?;
    } else {
        takes(name, given, min, max)?;
    }
    let text = vm.this_str(args)?;
    // The methods that look at the ends alone cost what their argument does.
    if !matches!(name, "str.startswith" | "str.endswith") {
        vm.work_bytes(text.len())?;
    }
    Ok(text)
}

/// Room for a text as long as another one, or `MemoryError`.
fn text_like(vm: &mut Vm, other: &str) -> VmResult<String> {
    vm.check_memory(other.len())?;
    Ok(String::with_capacity(other.len()))
}

fn str_value(vm: &mut Vm, text: String) -> R {
    Ok(vm.string(text))
}

// ----- Case -----

fn upper(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.upper", 0, 0)?;
    let mut text = text_like(vm, &s)?;
    s.chars().for_each(|c| unicode::push_upper(&mut text, c));
    str_value(vm, text)
}

fn lower(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.lower", 0, 0)?;
    let mut text = text_like(vm, &s)?;
    for (at, c) in s.char_indices() {
        unicode::push_lower(&mut text, &s, at, c);
    }
    str_value(vm, text)
}

fn casefold(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.casefold", 0, 0)?;
    let mut text = text_like(vm, &s)?;
    s.chars().for_each(|c| unicode::push_fold(&mut text, c));
    str_value(vm, text)
}

fn capitalize(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.capitalize", 0, 0)?;
    let mut text = text_like(vm, &s)?;
    for (at, c) in s.char_indices() {
        if at == 0 {
            unicode::push_title(&mut text, c);
        } else {
            unicode::push_lower(&mut text, &s, at, c);
        }
    }
    str_value(vm, text)
}

fn swapcase(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.swapcase", 0, 0)?;
    let mut text = text_like(vm, &s)?;
    for (at, c) in s.char_indices() {
        if is_lower(c) {
            unicode::push_upper(&mut text, c);
        } else if is_upper(c) {
            unicode::push_lower(&mut text, &s, at, c);
        } else {
            text.push(c);
        }
    }
    str_value(vm, text)
}

fn title(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.title", 0, 0)?;
    let mut text = text_like(vm, &s)?;
    let mut previous_cased = false;
    for (at, c) in s.char_indices() {
        if previous_cased {
            unicode::push_lower(&mut text, &s, at, c);
        } else {
            unicode::push_title(&mut text, c);
        }
        previous_cased = is_cased(c);
    }
    str_value(vm, text)
}

// ----- Tests of the content -----

fn all_chars(vm: &mut Vm, args: Args, name: &str, test: fn(char) -> bool, empty: bool) -> R {
    let s = self_str(vm, &args, name, 0, 0)?;
    Ok(Value::Bool(if s.is_empty() {
        empty
    } else {
        s.chars().all(test)
    }))
}

fn isalpha(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isalpha", is_alpha, false)
}

fn isalnum(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isalnum", is_alnum, false)
}

fn isdecimal(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isdecimal", is_decimal, false)
}

fn isdigit(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isdigit", is_digit, false)
}

fn isnumeric(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isnumeric", is_numeric, false)
}

fn isspace(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isspace", is_space, false)
}

fn isascii(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isascii", |c| c.is_ascii(), true)
}

fn isprintable(vm: &mut Vm, args: Args) -> R {
    all_chars(vm, args, "str.isprintable", is_printable, true)
}

fn isidentifier(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.isidentifier", 0, 0)?;
    Ok(Value::Bool(unicode::is_identifier(&s)))
}

/// `isupper` and `islower`: some letter of the case asked for, and none of another case.
fn one_case(
    vm: &mut Vm,
    args: Args,
    name: &str,
    wanted: fn(char) -> bool,
    other: fn(char) -> bool,
) -> R {
    let s = self_str(vm, &args, name, 0, 0)?;
    let mut found = false;
    for c in s.chars() {
        if other(c) || is_titlecase(c) {
            return Ok(Value::Bool(false));
        }
        found |= wanted(c);
    }
    Ok(Value::Bool(found))
}

fn isupper(vm: &mut Vm, args: Args) -> R {
    one_case(vm, args, "str.isupper", is_upper, is_lower)
}

fn islower(vm: &mut Vm, args: Args) -> R {
    one_case(vm, args, "str.islower", is_lower, is_upper)
}

fn istitle(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.istitle", 0, 0)?;
    let (mut cased, mut previous_cased) = (false, false);
    for c in s.chars() {
        if is_upper(c) || is_titlecase(c) {
            if previous_cased {
                return Ok(Value::Bool(false));
            }
            previous_cased = true;
            cased = true;
        } else if is_lower(c) {
            if !previous_cased {
                return Ok(Value::Bool(false));
            }
            previous_cased = true;
            cased = true;
        } else {
            previous_cased = false;
        }
    }
    Ok(Value::Bool(cased))
}

// ----- Searching -----

/// The code point range `start..end` that `find` and friends look at, clipped like a slice.
fn bounds(length: usize, start: Option<i64>, end: Option<i64>) -> (usize, usize) {
    let length = length as i64;
    let end = match end {
        None => length,
        Some(e) if e > length => length,
        Some(e) if e < 0 => (e + length).max(0),
        Some(e) => e,
    };
    let start = match start {
        None => 0,
        Some(s) if s < 0 => (s + length).max(0),
        Some(s) => s,
    };
    (start as usize, end as usize)
}

/// The receiver of a method, once [`self_str`] has checked it: it knows its length in code points and
/// finds them without walking the whole text.
fn receiver<'a>(vm: &'a Vm, args: &Args) -> &'a PyStr {
    match vm.heap.object(args.get(0)) {
        Some(Object::Str(s)) => s,
        _ => unreachable!("the receiver is a string"),
    }
}

/// The optional `start` and `end` arguments, as slice indices.
fn range_args(vm: &Vm, args: &Args, from: usize) -> VmResult<(Option<i64>, Option<i64>)> {
    let index = |value| match value {
        Value::Undefined | Value::None | Value::Int(_) | Value::Bool(_) => vm.optional_index(value),
        _ => Err(type_error(
            "slice indices must be integers or None or have an __index__ method",
        )),
    };
    Ok((index(args.get(from))?, index(args.get(from + 1))?))
}

/// A string argument. `what` begins the message when it is not one: `find() argument 1 `.
fn sub_arg(vm: &Vm, value: Value, what: &str) -> VmResult<Text> {
    vm.text(value).ok_or_else(|| {
        // Only the messages that name the argument say `None` for `NoneType`.
        let kind = if what.is_empty() {
            vm.type_name(value)
        } else {
            vm.argument_type(value)
        };
        type_error(format!("{what}must be str, not {kind}"))
    })
}

fn search(vm: &mut Vm, args: Args, name: &str, reverse: bool, raise: bool) -> R {
    let s = self_str(vm, &args, name, 1, 3)?;
    let what = format!("{}() argument 1 ", &name[4..]);
    let sub = sub_arg(vm, args.get(1), &what)?;
    let (start, end) = range_args(vm, &args, 2)?;
    let this = receiver(vm, &args);
    let length = this.chars;
    let (start, end) = bounds(length, start, end);
    let found = if start > end || start > length {
        None
    } else {
        let (low, high) = (this.byte_offset(start), this.byte_offset(end));
        let window = &s[low..high];
        let at = if reverse {
            window.rfind(&*sub)
        } else {
            window.find(&*sub)
        };
        at.map(|at| this.char_index(low + at))
    };
    match found {
        Some(at) => Ok(Value::Int(at as i64)),
        None if raise => Err(value_error("substring not found")),
        None => Ok(Value::Int(-1)),
    }
}

fn find(vm: &mut Vm, args: Args) -> R {
    search(vm, args, "str.find", false, false)
}

fn rfind(vm: &mut Vm, args: Args) -> R {
    search(vm, args, "str.rfind", true, false)
}

fn index(vm: &mut Vm, args: Args) -> R {
    search(vm, args, "str.index", false, true)
}

fn rindex(vm: &mut Vm, args: Args) -> R {
    search(vm, args, "str.rindex", true, true)
}

fn count(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.count", 1, 3)?;
    let sub = sub_arg(vm, args.get(1), "count() argument 1 ")?;
    let (start, end) = range_args(vm, &args, 2)?;
    let this = receiver(vm, &args);
    let length = this.chars;
    let (start, end) = bounds(length, start, end);
    if start > end || start > length {
        return Ok(Value::Int(0));
    }
    let window = &s[this.byte_offset(start)..this.byte_offset(end)];
    Ok(Value::Int(window.matches(&*sub).count() as i64))
}

fn affix(vm: &mut Vm, args: Args, name: &str, at_start: bool) -> R {
    let s = self_str(vm, &args, name, 1, 3)?;
    let (start, end) = range_args(vm, &args, 2)?;
    let this = receiver(vm, &args);
    let length = this.chars;
    let (start, end) = bounds(length, start, end);
    // A start past the end matches nothing, not even the empty string. The argument is still checked.
    let window = (start <= length && start <= end)
        .then(|| &s[this.byte_offset(start)..this.byte_offset(end)]);
    let matches = |affix: &str| {
        window.is_some_and(|window| {
            if at_start {
                window.starts_with(affix)
            } else {
                window.ends_with(affix)
            }
        })
    };
    if let Some(affix) = vm.text(args.get(1)) {
        return Ok(Value::Bool(matches(&affix)));
    }
    let Some(Object::Tuple(items)) = vm.heap.object(args.get(1)) else {
        return Err(type_error(format!(
            "{} first arg must be str or a tuple of str, not {}",
            &name[4..],
            vm.type_name(args.get(1))
        )));
    };
    // As in CPython, the items after the first that matches are not looked at.
    let items = items.to_vec();
    vm.work(items.len())?;
    for item in items {
        let Some(affix) = vm.text(item) else {
            return Err(type_error(format!(
                "tuple for {} must only contain str, not {}",
                &name[4..],
                vm.type_name(item)
            )));
        };
        vm.work_bytes(affix.len())?;
        if matches(&affix) {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}

fn startswith(vm: &mut Vm, args: Args) -> R {
    affix(vm, args, "str.startswith", true)
}

fn endswith(vm: &mut Vm, args: Args) -> R {
    affix(vm, args, "str.endswith", false)
}

// ----- Splitting and joining -----

fn split_impl(vm: &mut Vm, mut args: Args, name: &str, from_right: bool) -> R {
    let separator = args.keyword("sep");
    let maxsplit = args.keyword("maxsplit");
    args.no_more_keywords(name.trim_start_matches("str."))?;
    takes(
        name.trim_start_matches("str."),
        args.positional.len().saturating_sub(1),
        0,
        2,
    )?;
    let s = vm.this_str(&args)?;
    let separator = match args.positional.get(1).copied().or(separator) {
        None | Some(Value::None) => None,
        Some(value) => match vm.text(value) {
            Some(text) => Some(text),
            None => {
                return Err(type_error(format!(
                    "must be str or None, not {}",
                    vm.type_name(value)
                )));
            }
        },
    };
    let maxsplit = match args.positional.get(2).copied().or(maxsplit) {
        None => -1,
        Some(value) => vm.index_arg(value)?,
    };
    let limit = usize::try_from(maxsplit).ok();
    vm.work_bytes(s.len())?;
    // Each part goes to the script as it is found: of a long text there can be millions, and the
    // limit of memory has to see them grow.
    let mut items = Vec::new();
    match &separator {
        Some(sep) => {
            if sep.is_empty() {
                return Err(value_error("empty separator"));
            }
            match (limit, from_right) {
                (None, _) => {
                    for part in s.split(&**sep) {
                        vm.push_part(&mut items, part)?;
                    }
                }
                (Some(n), false) => {
                    for part in s.splitn(n.saturating_add(1), &**sep) {
                        vm.push_part(&mut items, part)?;
                    }
                }
                (Some(n), true) => {
                    for part in s.rsplitn(n.saturating_add(1), &**sep) {
                        vm.push_part(&mut items, part)?;
                    }
                    items.reverse();
                }
            }
        }
        None => split_whitespace(vm, &s, limit, from_right, &mut items)?,
    }
    Ok(vm.list(items))
}

impl Vm {
    /// Adds a part of a text to the items of a list being built.
    fn push_part(&mut self, items: &mut Vec<Value>, part: &str) -> VmResult<()> {
        self.work(1 + part.len() / 64)?;
        reserve(items, 1)?;
        items.push(self.string(part));
        self.heap.grew(size_of::<Value>());
        Ok(())
    }
}

fn split_whitespace(
    vm: &mut Vm,
    s: &str,
    limit: Option<usize>,
    from_right: bool,
    parts: &mut Vec<Value>,
) -> VmResult<()> {
    let limit = limit.unwrap_or(usize::MAX);
    if !from_right {
        let mut rest = s;
        while parts.len() < limit {
            rest = rest.trim_start_matches(is_space);
            if rest.is_empty() {
                return Ok(());
            }
            let end = rest.find(is_space).unwrap_or(rest.len());
            vm.push_part(parts, &rest[..end])?;
            rest = &rest[end..];
        }
        let rest = rest.trim_start_matches(is_space);
        if !rest.is_empty() {
            vm.push_part(parts, rest)?;
        }
    } else {
        let mut rest = s;
        while parts.len() < limit {
            rest = rest.trim_end_matches(is_space);
            if rest.is_empty() {
                parts.reverse();
                return Ok(());
            }
            let start = rest.rfind(is_space).map_or(0, |i| {
                i + rest[i..].chars().next().map_or(1, char::len_utf8)
            });
            vm.push_part(parts, &rest[start..])?;
            rest = &rest[..start];
        }
        let rest = rest.trim_end_matches(is_space);
        if !rest.is_empty() {
            vm.push_part(parts, rest)?;
        }
        parts.reverse();
    }
    Ok(())
}

fn split(vm: &mut Vm, args: Args) -> R {
    split_impl(vm, args, "str.split", false)
}

fn rsplit(vm: &mut Vm, args: Args) -> R {
    split_impl(vm, args, "str.rsplit", true)
}

fn splitlines(vm: &mut Vm, mut args: Args) -> R {
    let keepends = args.keyword("keepends");
    args.no_more_keywords("splitlines")?;
    takes("splitlines", args.positional.len().saturating_sub(1), 0, 1)?;
    let s = vm.this_str(&args)?;
    let keep = match args.positional.get(1).copied().or(keepends) {
        Some(value) => vm.truthy(value)?,
        None => false,
    };
    vm.work_bytes(s.len())?;
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let breaks = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !breaks {
            continue;
        }
        let mut end = i + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|&(_, next)| next == '\n') {
            chars.next();
            end += 1;
        }
        vm.push_part(&mut lines, &s[start..if keep { end } else { i }])?;
        start = end;
    }
    if start < s.len() {
        vm.push_part(&mut lines, &s[start..])?;
    }
    Ok(vm.list(lines))
}

fn join(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("str.join")?;
    takes("str.join", args.positional.len().saturating_sub(1), 1, 1)?;
    let separator = vm.this_str(&args)?;
    let iterable = args.get(1);
    if !vm.is_iterable(iterable) {
        return Err(type_error("can only join an iterable"));
    }
    let items = vm.sequence_items(iterable)?;
    let mut out = String::new();
    for (i, &item) in items.iter().enumerate() {
        match vm.heap.as_str(item) {
            Some(text) => {
                vm.heap.charge((separator.len() + text.len()) / 64 + 1);
                vm.work(0)?;
                if i > 0 {
                    out.push_str(&separator);
                }
                out.push_str(&text);
                check_length(out.len())?;
                vm.check_memory(out.len() * 2)?;
            }
            None => {
                return Err(type_error(format!(
                    "sequence item {i}: expected str instance, {} found",
                    vm.type_name(item)
                )));
            }
        }
    }
    str_value(vm, out)
}

fn partition_impl(vm: &mut Vm, args: Args, name: &str, from_right: bool) -> R {
    let s = self_str(vm, &args, name, 1, 1)?;
    let sep = sub_arg(vm, args.get(1), "")?;
    if sep.is_empty() {
        return Err(value_error("empty separator"));
    }
    let found = if from_right {
        s.rfind(&*sep)
    } else {
        s.find(&*sep)
    };
    let (before, middle, after) = match found {
        Some(at) => (
            s[..at].to_string(),
            sep.to_string(),
            s[at + sep.len()..].to_string(),
        ),
        None if from_right => (String::new(), String::new(), s.to_string()),
        None => (s.to_string(), String::new(), String::new()),
    };
    let items = vec![vm.string(before), vm.string(middle), vm.string(after)];
    Ok(vm.tuple(items))
}

fn partition(vm: &mut Vm, args: Args) -> R {
    partition_impl(vm, args, "str.partition", false)
}

fn rpartition(vm: &mut Vm, args: Args) -> R {
    partition_impl(vm, args, "str.rpartition", true)
}

// ----- Editing -----

fn strip_impl(vm: &mut Vm, args: Args, name: &str, left: bool, right: bool) -> R {
    let s = self_str(vm, &args, name, 0, 1)?;
    let chars = match args.positional.get(1).copied() {
        None | Some(Value::None) => None,
        Some(value) => match vm.text(value) {
            Some(text) => Some(text),
            None => {
                return Err(type_error(format!(
                    "{} arg must be None or str",
                    &name[4..]
                )));
            }
        },
    };
    let mut text: &str = &s;
    // A long set of characters is sorted, so that looking a character up does not take as long
    // as the set is.
    let sorted: Option<Vec<char>> = match &chars {
        Some(set) if set.len() > 32 => {
            vm.work_bytes(set.len())?;
            let mut sorted: Vec<char> = set.chars().collect();
            sorted.sort_unstable();
            Some(sorted)
        }
        _ => None,
    };
    let test = |c: char| match (&sorted, &chars) {
        (Some(sorted), _) => sorted.binary_search(&c).is_ok(),
        (None, Some(set)) => set.contains(c),
        (None, None) => is_space(c),
    };
    if left {
        text = text.trim_start_matches(test);
    }
    if right {
        text = text.trim_end_matches(test);
    }
    if text.len() == s.len() {
        return Ok(args.positional[0]);
    }
    str_value(vm, text.to_string())
}

fn strip(vm: &mut Vm, args: Args) -> R {
    strip_impl(vm, args, "str.strip", true, true)
}

fn lstrip(vm: &mut Vm, args: Args) -> R {
    strip_impl(vm, args, "str.lstrip", true, false)
}

fn rstrip(vm: &mut Vm, args: Args) -> R {
    strip_impl(vm, args, "str.rstrip", false, true)
}

fn replace(vm: &mut Vm, mut args: Args) -> R {
    let count = args.keyword("count");
    args.no_more_keywords("replace")?;
    let given = args.positional.len().saturating_sub(1);
    if given < 2 {
        return Err(type_error(format!(
            "replace() takes at least 2 positional arguments ({given} given)"
        )));
    }
    takes("replace", given, 2, 3)?;
    let s = vm.this_str(&args)?;
    let (old, new) = (
        vm.text(args.get(1)).ok_or_else(|| {
            type_error(format!(
                "replace() argument 1 must be str, not {}",
                vm.argument_type(args.get(1))
            ))
        })?,
        vm.text(args.get(2)).ok_or_else(|| {
            type_error(format!(
                "replace() argument 2 must be str, not {}",
                vm.argument_type(args.get(2))
            ))
        })?,
    );
    let count = match args.positional.get(3).copied().or(count) {
        None => -1,
        Some(value) => vm.index_arg(value)?,
    };
    vm.work_bytes(s.len())?;
    if count == 0 || !s.contains(&*old) {
        return Ok(args.positional[0]);
    }
    if new.len() > old.len() {
        // Every match grows the text: check before building it.
        let matches = s.matches(&*old).count();
        let replaced = usize::try_from(count).map_or(matches, |n| n.min(matches));
        check_length(
            replaced
                .saturating_mul(new.len() - old.len())
                .saturating_add(s.len()),
        )?;
        vm.check_memory(
            replaced
                .saturating_mul(new.len() - old.len())
                .saturating_add(s.len()),
        )?;
    }
    let text = match usize::try_from(count) {
        Ok(n) => s.replacen(&*old, &new, n),
        Err(_) => s.replace(&*old, &new),
    };
    str_value(vm, text)
}

fn removeprefix(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.removeprefix", 1, 1)?;
    let prefix = sub_arg(vm, args.get(1), "removeprefix() argument ")?;
    match s.strip_prefix(&*prefix) {
        Some(rest) if !prefix.is_empty() => str_value(vm, rest.to_string()),
        _ => Ok(args.positional[0]),
    }
}

fn removesuffix(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.removesuffix", 1, 1)?;
    let suffix = sub_arg(vm, args.get(1), "removesuffix() argument ")?;
    match s.strip_suffix(&*suffix) {
        Some(rest) if !suffix.is_empty() => str_value(vm, rest.to_string()),
        _ => Ok(args.positional[0]),
    }
}

fn fill_arg(vm: &Vm, value: Option<Value>) -> VmResult<char> {
    match value {
        None => Ok(' '),
        Some(value) => match vm.heap.as_str(value) {
            Some(text) if text.chars().count() == 1 => {
                Ok(text.chars().next().expect("one character"))
            }
            Some(_) => Err(type_error(
                "The fill character must be exactly one character long",
            )),
            None => Err(type_error(format!(
                "The fill character must be a unicode character, not {}",
                vm.type_name(value)
            ))),
        },
    }
}

fn justify(vm: &mut Vm, args: Args, name: &str, mode: char) -> R {
    let s = self_str(vm, &args, name, 1, 2)?;
    let width = vm.index_arg(args.get(1))?;
    let fill = fill_arg(vm, args.positional.get(2).copied())?;
    let length = receiver(vm, &args).chars;
    let width = usize::try_from(width).unwrap_or(0);
    if width <= length {
        return Ok(args.positional[0]);
    }
    check_length(width)?;
    vm.check_memory(width.saturating_mul(fill.len_utf8()))?;
    vm.work_bytes(width)?;
    let pad = width - length;
    let (left, right) = match mode {
        'l' => (0, pad),
        'r' => (pad, 0),
        _ => {
            let left = pad / 2 + (pad & width & 1);
            (left, pad - left)
        }
    };
    let text = format!(
        "{}{s}{}",
        fill.to_string().repeat(left),
        fill.to_string().repeat(right)
    );
    str_value(vm, text)
}

fn ljust(vm: &mut Vm, args: Args) -> R {
    justify(vm, args, "str.ljust", 'l')
}

fn rjust(vm: &mut Vm, args: Args) -> R {
    justify(vm, args, "str.rjust", 'r')
}

fn center(vm: &mut Vm, args: Args) -> R {
    justify(vm, args, "str.center", 'c')
}

fn zfill(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.zfill", 1, 1)?;
    let width = usize::try_from(vm.index_arg(args.get(1))?).unwrap_or(0);
    let length = receiver(vm, &args).chars;
    if width <= length {
        return Ok(args.positional[0]);
    }
    check_length(width)?;
    vm.check_memory(width)?;
    vm.work_bytes(width)?;
    let zeros = "0".repeat(width - length);
    let text = match s.chars().next() {
        Some(sign @ ('+' | '-')) => format!("{sign}{zeros}{}", &s[1..]),
        _ => format!("{zeros}{s}"),
    };
    str_value(vm, text)
}

fn expandtabs(vm: &mut Vm, mut args: Args) -> R {
    let tabsize = args.keyword("tabsize");
    args.no_more_keywords("expandtabs")?;
    takes("expandtabs", args.positional.len().saturating_sub(1), 0, 1)?;
    let s = vm.this_str(&args)?;
    let size = match args.positional.get(1).copied().or(tabsize) {
        None => 8,
        Some(value) => vm.index_arg(value)?,
    };
    vm.work_bytes(s.len())?;
    let mut out = String::new();
    let mut column: i64 = 0;
    for c in s.chars() {
        match c {
            '\t' => {
                if size > 0 {
                    let fill = size - column % size;
                    check_length(out.len().saturating_add(fill as usize))?;
                    vm.check_memory(out.len().saturating_add(fill as usize))?;
                    vm.work_bytes(fill as usize)?;
                    out.push_str(&" ".repeat(fill as usize));
                    column += fill;
                }
            }
            '\n' | '\r' => {
                out.push(c);
                column = 0;
            }
            c => {
                out.push(c);
                column += 1;
            }
        }
    }
    str_value(vm, out)
}

fn format(vm: &mut Vm, args: Args) -> R {
    let Some(template) = vm.text(args.get(0)) else {
        return Err(type_error("descriptor 'format' requires a 'str' object"));
    };
    let text = vm.str_format(&template, &args.positional[1..], &args.keywords)?;
    str_value(vm, text)
}

fn format_map(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("str.format_map")?;
    takes(
        "str.format_map",
        args.positional.len().saturating_sub(1),
        1,
        1,
    )?;
    let template = vm.this_str(&args)?;
    let text = vm.str_format_map(&template, args.get(1))?;
    str_value(vm, text)
}

// ----- Translation tables -----

/// `str.maketrans(x, y, z)`: the dictionary from code points that `translate` reads.
fn maketrans(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("str.maketrans")?;
    expected("maketrans", args.positional.len(), 1, 3)?;
    let table = vm.new_dict();
    let code = |c: char| Value::Int(i64::from(u32::from(c)));
    let Some(&to) = args.positional.get(1) else {
        let entries: Vec<(Value, Value)> = match vm.heap.object(args.get(0)) {
            Some(Object::Dict(dict)) => dict.iter().collect(),
            _ => {
                return Err(type_error(
                    "if you give only one argument to maketrans it must be a dict",
                ));
            }
        };
        for (key, value) in entries {
            vm.work(1)?;
            let key = match vm.heap.as_str(key) {
                Some(text) => {
                    let mut chars = text.chars();
                    match (chars.next(), chars.next()) {
                        (Some(c), None) => code(c),
                        _ => {
                            return Err(value_error(
                                "string keys in translatetable must be of length 1",
                            ));
                        }
                    }
                }
                None if matches!(key, Value::Int(_) | Value::Bool(_)) => key,
                None => {
                    return Err(type_error(
                        "keys in translate table mustbe strings or integers",
                    ));
                }
            };
            vm.dict_set(table, key, value)?;
        }
        return Ok(table);
    };
    let Some(from) = vm.text(args.get(0)) else {
        return Err(type_error(
            "first maketrans argument must be a string if there is a second argument",
        ));
    };
    let text_argument = |vm: &Vm, value: Value, number: u32| {
        vm.text(value).ok_or_else(|| {
            type_error(format!(
                "maketrans() argument {number} must be str, not {}",
                vm.argument_type(value)
            ))
        })
    };
    let to = text_argument(vm, to, 2)?;
    if from.chars().count() != to.chars().count() {
        return Err(value_error(
            "the first two maketrans arguments must have equal length",
        ));
    }
    for (a, b) in from.chars().zip(to.chars()) {
        vm.work(1)?;
        vm.dict_set(table, code(a), code(b))?;
    }
    if let Some(&removed) = args.positional.get(2) {
        for c in text_argument(vm, removed, 3)?.chars() {
            vm.dict_set(table, code(c), Value::None)?;
        }
    }
    Ok(table)
}

/// `text.translate(table)`: each code point is what `table[ord(c)]` says, itself when the table has
/// no such entry.
fn translate(vm: &mut Vm, args: Args) -> R {
    let s = self_str(vm, &args, "str.translate", 1, 1)?;
    let table = args.get(1);
    let mut out = String::new();
    for c in s.chars() {
        vm.work(1)?;
        if out.len() > 1 << 16 {
            vm.check_memory(out.len() * 2)?;
        }
        let key = Value::Int(i64::from(u32::from(c)));
        let found = match vm.get_item(table, key) {
            Ok(value) => value,
            Err(e) if matches!(e.kind, ExcKind::KeyError | ExcKind::IndexError) => {
                out.push(c);
                continue;
            }
            Err(e) => return Err(e),
        };
        match found {
            Value::None => {}
            Value::Int(n) => out.push(
                u32::try_from(n)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(|| value_error("character mapping must be in range(0x110000)"))?,
            ),
            other => match vm.heap.as_str(other) {
                Some(text) => out.push_str(&text),
                None => {
                    return Err(type_error(
                        "character mapping must return integer, None or str",
                    ));
                }
            },
        }
        check_length(out.len())?;
    }
    str_value(vm, out)
}
