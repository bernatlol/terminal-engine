//! `re`, on an engine that takes time in proportion to the text. The patterns are those of Python,
//! without backreferences and lookaround.

use std::any::Any;
use std::cell::OnceCell;
use std::rc::Rc;

use regex_automata::meta::Regex;
use regex_automata::{Anchored, Input};

use super::super::Vm;
use super::super::args::{expected, takes};
use super::super::error::{ExcKind, PyError, VmResult, error, type_error, value_error};
use super::super::native::{ClassSpec, Construct, PropertySpec};
use super::super::object::Object;
use super::super::ops::check_length;
use super::super::repr::str_repr;
use super::super::value::{Args, Native, ObjRef, Value};
use super::Attributes;
use super::re_syntax::{self, ASCII, Bad, DOTALL, IGNORECASE, LOCALE, MULTILINE, UNICODE, VERBOSE};

type R = VmResult<Value>;

/// Patterns kept compiled for the functions of the module.
const CACHE: usize = 512;

/// Where the groups of a match are, in bytes; the first is the whole match.
type Groups = Vec<Option<(usize, usize)>>;

/// A compiled pattern.
#[derive(Debug)]
pub(crate) struct Compiled {
    pattern: String,
    syntax: String,
    flags: i64,
    names: Vec<Option<String>>,
    dollar: bool,
    empty_again: Vec<usize>,
    search: Regex,
    /// The same pattern that has to end where the text ends.
    full: OnceCell<Option<Regex>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Search,
    /// At the position only.
    Match,
    /// From the position to the end.
    Full,
}

fn build(syntax: &str) -> Result<Regex, Box<regex_automata::meta::BuildError>> {
    Regex::builder()
        .configure(Regex::config().nfa_size_limit(Some(16 << 20)))
        .build(syntax)
        .map_err(Box::new)
}

impl Compiled {
    fn search_with(regex: &Regex, text: &str, from: usize, anchored: bool) -> Option<Groups> {
        let mut captures = regex.create_captures();
        let input = Input::new(text)
            .span(from..text.len())
            .anchored(if anchored {
                Anchored::Yes
            } else {
                Anchored::No
            });
        regex.search_captures(&input, &mut captures);
        captures.get_match()?;
        Some(
            (0..captures.group_len())
                .map(|i| captures.get_group(i).map(|span| (span.start, span.end)))
                .collect(),
        )
    }

    /// The first match from a byte position.
    fn run(&self, text: &str, from: usize, mode: Mode) -> Option<Groups> {
        let mut groups = self.matched(text, from, mode)?;
        for &group in &self.empty_again {
            if let Some(Some((start, end))) = groups.get_mut(group) {
                *start = *end;
            }
        }
        Some(groups)
    }

    /// What the engine finds.
    fn matched(&self, text: &str, from: usize, mode: Mode) -> Option<Groups> {
        if mode == Mode::Full {
            let full = self
                .full
                .get_or_init(|| build(&format!("(?:{})\\z", self.syntax)).ok());
            return Compiled::search_with(full.as_ref()?, text, from, true);
        }
        let anchored = mode == Mode::Match;
        let mut found = Compiled::search_with(&self.search, text, from, anchored);
        // `$` also matches before a newline that ends the text.
        if self.dollar
            && let Some(cut) = text.strip_suffix('\n')
            && from <= cut.len()
            && let Some(before) = Compiled::search_with(&self.search, cut, from, anchored)
        {
            let better = match (&found, before[0]) {
                (Some(groups), Some((start, end))) => {
                    groups[0].is_none_or(|(s, e)| start < s || start == s && end > e)
                }
                _ => true,
            };
            if better {
                found = Some(before);
            }
        }
        found
    }

    /// The matches from a position, one after another: after an empty one, the next may not be
    /// empty at the same place.
    fn next_match(&self, text: &str, from: usize, after_empty: bool) -> Option<Groups> {
        let found = self.run(text, from, Mode::Search)?;
        if after_empty && found[0] == Some((from, from)) {
            let width = text[from..].chars().next()?.len_utf8();
            return self.run(text, from + width, Mode::Search);
        }
        Some(found)
    }
}

impl Vm {
    /// A `re.PatternError`, which the module defines.
    fn pattern_error(&mut self, message: &str, pattern: &str, at: Option<usize>) -> Box<PyError> {
        let class = self.pattern_error;
        let message = self.string(message);
        let roots = self.root_all(&[message]);
        let pattern = self.string(pattern);
        self.roots.push(pattern);
        let at = at.map_or(Value::None, |at| Value::Int(at as i64));
        let made = self.call_value(class, &[message, pattern, at]);
        self.roots.truncate(roots);
        match made {
            Ok(exception) => self.raised(exception),
            Err(e) => e,
        }
    }

    fn compile_pattern(&mut self, pattern: &str, flags: i64) -> VmResult<Rc<Compiled>> {
        self.work_bytes(pattern.len())?;
        let key = (pattern.to_string(), flags);
        if let Some(compiled) = self.patterns.get(&key) {
            return Ok(compiled.clone());
        }
        if flags & LOCALE != 0 {
            return Err(value_error("cannot use LOCALE flag with a str pattern"));
        }
        self.check_memory(pattern.len().saturating_mul(64))?;
        let translation = match re_syntax::translate(pattern, flags) {
            Ok(translation) => translation,
            Err(Bad::Pattern(message, at)) => {
                return Err(self.pattern_error(&message, pattern, Some(at)));
            }
            Err(Bad::Unsupported(message)) => {
                return Err(self.pattern_error(&message, pattern, None));
            }
        };
        let search = match build(&translation.syntax) {
            Ok(search) => search,
            Err(_) => {
                return Err(self.pattern_error("the pattern is too large", pattern, None));
            }
        };
        let compiled = Rc::new(Compiled {
            pattern: pattern.to_string(),
            syntax: translation.syntax,
            flags: translation.flags,
            names: translation.groups,
            dollar: translation.dollar,
            empty_again: translation.empty_again,
            search,
            full: OnceCell::new(),
        });
        if self.patterns.len() >= CACHE {
            self.patterns.clear();
        }
        self.patterns.insert(key, compiled.clone());
        Ok(compiled)
    }

    /// The object of a compiled pattern.
    fn pattern_object(&mut self, compiled: Rc<Compiled>) -> R {
        let class = self.pattern_class;
        let object = self.new_instance(class, None);
        let size = 1024 + compiled.search.memory_usage();
        let payload: Box<dyn Any> = Box::new(compiled);
        self.set_payload(object, payload);
        self.grow_payload(object, size);
        Ok(object)
    }

    fn compiled_of(&mut self, object: Value) -> VmResult<Rc<Compiled>> {
        match self.payload::<Rc<Compiled>>(object) {
            Some(compiled) => Ok(compiled.clone()),
            None => Err(type_error(format!(
                "expected a re.Pattern, not '{}'",
                self.type_name(object)
            ))),
        }
    }

    /// A pattern given to a function of the module: a string or a compiled pattern.
    fn pattern_argument(&mut self, value: Value, flags: i64) -> VmResult<Rc<Compiled>> {
        if let Some(compiled) = self.payload::<Rc<Compiled>>(value) {
            let compiled = compiled.clone();
            if flags != 0 {
                return Err(value_error(
                    "cannot process flags argument with a compiled pattern",
                ));
            }
            return Ok(compiled);
        }
        match self.text(value) {
            Some(pattern) => self.compile_pattern(&pattern, flags),
            None => Err(type_error(
                "first argument must be string or compiled pattern",
            )),
        }
    }
}

/// The text a pattern is matched against, between `pos` and `endpos`.
struct Subject {
    value: Value,
    text: super::super::pystr::Text,
    /// Where to start, in bytes.
    start: usize,
    /// Where the text ends, in bytes.
    end: usize,
    pos: usize,
    endpos: usize,
}

impl Subject {
    fn hay(&self) -> &str {
        &self.text[..self.end]
    }

    /// Whether `pos` is after `endpos`, so that nothing can match.
    fn empty(&self) -> bool {
        self.pos > self.endpos
    }
}

impl Vm {
    fn subject(&mut self, value: Value, pos: Value, endpos: Value) -> VmResult<Subject> {
        let Some(text) = self.text(value) else {
            return Err(type_error(format!(
                "expected string or bytes-like object, got '{}'",
                self.type_name(value)
            )));
        };
        let Some(Object::Str(string)) = self.heap.object(value) else {
            return Err(type_error("expected string"));
        };
        let length = string.chars;
        let clamp = |vm: &Vm, value: Value, missing: usize| -> VmResult<usize> {
            Ok(match value {
                Value::Undefined => missing,
                value => (vm.index_arg(value)?.max(0) as u64).min(length as u64) as usize,
            })
        };
        let pos = clamp(self, pos, 0)?;
        let endpos = clamp(self, endpos, length)?;
        let Some(Object::Str(string)) = self.heap.object(value) else {
            return Err(type_error("expected string"));
        };
        let start = string.byte_offset(pos);
        let end = string.byte_offset(endpos.max(pos));
        // Every operation on a pattern walks the text from here.
        self.work_bytes(end.saturating_sub(start))?;
        Ok(Subject {
            value,
            text,
            start,
            end,
            pos,
            endpos,
        })
    }

    fn char_position(&self, string: Value, at: usize) -> i64 {
        match self.heap.object(string) {
            Some(Object::Str(s)) => s.char_index(at) as i64,
            _ => at as i64,
        }
    }
}

/// What a match object holds.
struct Found {
    compiled: Rc<Compiled>,
    groups: Groups,
    pos: usize,
    endpos: usize,
}

impl Vm {
    /// A match object. It keeps the pattern and the string alive.
    fn match_object(
        &mut self,
        compiled: &Rc<Compiled>,
        pattern: Value,
        subject: &Subject,
        groups: Groups,
    ) -> R {
        let class = self.match_class;
        let object = self.new_instance(class, None);
        let size = size_of::<Found>() + groups.len() * size_of::<Option<(usize, usize)>>();
        let payload: Box<dyn Any> = Box::new(Found {
            compiled: compiled.clone(),
            groups,
            pos: subject.pos,
            endpos: subject.endpos,
        });
        self.set_payload(object, payload);
        self.grow_payload(object, size);
        if let Some(instance) = self.instance_mut(object) {
            instance.kept.extend([pattern, subject.value]);
        }
        Ok(object)
    }

    fn kept(&self, object: Value, at: usize) -> Value {
        self.instance(object)
            .and_then(|i| i.kept.get(at).copied())
            .unwrap_or(Value::None)
    }
}

/// The text of a group of a match.
fn group_text<'a>(groups: &Groups, text: &'a str, group: usize) -> Option<&'a str> {
    groups
        .get(group)
        .copied()
        .flatten()
        .map(|(start, end)| &text[start..end])
}

// ----- Templates -----

enum Piece {
    Text(String),
    Group(usize),
}

impl Vm {
    /// The replacement text of `sub` and `expand`, parsed.
    fn template(&mut self, template: &str, compiled: &Compiled) -> VmResult<Vec<Piece>> {
        if !template.contains('\\') {
            return Ok(vec![Piece::Text(template.to_string())]);
        }
        self.work_bytes(template.len())?;
        let chars: Vec<char> = template.chars().collect();
        let groups = compiled.names.len();
        let mut pieces = Vec::new();
        let mut text = String::new();
        let mut at = 0;
        let octal = |c: Option<&char>| c.is_some_and(|c| ('0'..='7').contains(c));
        macro_rules! fail {
            ($message:expr, $at:expr) => {
                return Err(self.pattern_error(&$message, template, Some($at)))
            };
        }
        macro_rules! group {
            ($number:expr, $at:expr) => {{
                let number: usize = $number;
                if number > groups {
                    fail!(format!("invalid group reference {number}"), $at);
                }
                pieces.push(Piece::Text(std::mem::take(&mut text)));
                pieces.push(Piece::Group(number));
            }};
        }
        while at < chars.len() {
            let c = chars[at];
            at += 1;
            if c != '\\' {
                text.push(c);
                continue;
            }
            let start = at - 1;
            let Some(&c) = chars.get(at) else {
                fail!("bad escape (end of pattern)", start);
            };
            at += 1;
            match c {
                'g' => {
                    if chars.get(at) != Some(&'<') {
                        fail!("missing <", at);
                    }
                    at += 1;
                    let from = at;
                    while chars.get(at).is_some_and(|&c| c != '>') {
                        at += 1;
                    }
                    if at >= chars.len() {
                        fail!("missing >, unterminated name", from);
                    }
                    let name: String = chars[from..at].iter().collect();
                    at += 1;
                    if name.is_empty() {
                        fail!("missing group name", from);
                    }
                    if name.bytes().all(|b| b.is_ascii_digit()) {
                        let number = name.parse().unwrap_or(usize::MAX);
                        group!(number, from);
                    } else {
                        let found = compiled
                            .names
                            .iter()
                            .position(|n| n.as_deref() == Some(&*name));
                        match found {
                            Some(i) => group!(i + 1, from),
                            None if name.chars().all(|c| c == '_' || c.is_alphanumeric()) => {
                                return Err(error(
                                    ExcKind::IndexError,
                                    format!("unknown group name '{name}'"),
                                ));
                            }
                            None => {
                                fail!(format!("bad character in group name '{name}'"), from);
                            }
                        }
                    }
                }
                '0' => {
                    let mut value = 0;
                    for _ in 0..2 {
                        if !octal(chars.get(at)) {
                            break;
                        }
                        value = value * 8 + chars[at].to_digit(8).unwrap_or(0);
                        at += 1;
                    }
                    text.push(char::from(value as u8));
                }
                '1'..='9' => {
                    let mut number = c.to_digit(10).unwrap_or(0) as usize;
                    if let Some(second) = chars.get(at).and_then(|c| c.to_digit(10)) {
                        // Three octal digits are a character.
                        if octal(Some(&c)) && second < 8 && octal(chars.get(at + 1)) {
                            let third = chars[at + 1].to_digit(8).unwrap_or(0);
                            let value = (number as u32 * 8 + second) * 8 + third;
                            let Ok(value) = u8::try_from(value) else {
                                fail!("octal escape value outside of range 0-0o377", start);
                            };
                            text.push(char::from(value));
                            at += 2;
                            continue;
                        }
                        number = number * 10 + second as usize;
                        at += 1;
                    }
                    group!(number, start + 1);
                }
                'n' => text.push('\n'),
                't' => text.push('\t'),
                'r' => text.push('\r'),
                'f' => text.push('\u{c}'),
                'v' => text.push('\u{b}'),
                'a' => text.push('\u{7}'),
                'b' => text.push('\u{8}'),
                '\\' => text.push('\\'),
                c if c.is_ascii_alphabetic() => fail!(format!("bad escape \\{c}"), start),
                c => {
                    text.push('\\');
                    text.push(c);
                }
            }
        }
        pieces.push(Piece::Text(text));
        Ok(pieces)
    }
}

fn expand(out: &mut String, pieces: &[Piece], groups: &Groups, text: &str) {
    for piece in pieces {
        match piece {
            Piece::Text(literal) => out.push_str(literal),
            Piece::Group(group) => {
                out.push_str(group_text(groups, text, *group).unwrap_or_default());
            }
        }
    }
}

// ----- What a pattern does -----

#[derive(Clone, Copy)]
enum Operation {
    Match,
    Search,
    FullMatch,
    FindAll,
    FindIter,
}

impl Vm {
    fn apply(
        &mut self,
        compiled: &Rc<Compiled>,
        pattern: Value,
        subject: &Subject,
        operation: Operation,
    ) -> R {
        let mode = match operation {
            Operation::Match => Mode::Match,
            Operation::FullMatch => Mode::Full,
            Operation::Search => Mode::Search,
            Operation::FindAll | Operation::FindIter => {
                return self.find_all(compiled, pattern, subject, operation);
            }
        };
        if subject.empty() {
            return Ok(Value::None);
        }
        match compiled.run(subject.hay(), subject.start, mode) {
            Some(groups) => self.match_object(compiled, pattern, subject, groups),
            None => Ok(Value::None),
        }
    }

    fn find_all(
        &mut self,
        compiled: &Rc<Compiled>,
        pattern: Value,
        subject: &Subject,
        operation: Operation,
    ) -> R {
        let roots = self.roots.len();
        let mut at = subject.start;
        let mut after_empty = false;
        let count = compiled.names.len();
        let mut size = 0;
        while !subject.empty() {
            let Some(groups) = compiled.next_match(subject.hay(), at, after_empty) else {
                break;
            };
            let Some((start, end)) = groups[0] else {
                break;
            };
            self.work(1 + (end - at) / 64)?;
            size += 64 + end - start;
            self.check_memory(size)?;
            let item = if matches!(operation, Operation::FindIter) {
                self.match_object(compiled, pattern, subject, groups)?
            } else {
                let text = |vm: &mut Vm, group: usize| {
                    let text = group_text(&groups, &subject.text, group).unwrap_or_default();
                    vm.string(text)
                };
                match count {
                    0 => text(self, 0),
                    1 => text(self, 1),
                    _ => {
                        let items = (1..=count).map(|i| text(self, i)).collect();
                        self.tuple(items)
                    }
                }
            };
            self.roots.push(item);
            after_empty = start == end;
            at = end;
        }
        let items = self.roots.split_off(roots);
        let list = self.list(items);
        if matches!(operation, Operation::FindIter) {
            let roots = self.root_all(&[list]);
            let iterator = self.iterator(list);
            self.roots.truncate(roots);
            return iterator;
        }
        Ok(list)
    }

    /// `sub` and `subn`.
    #[allow(clippy::too_many_arguments)]
    fn re_substitute(
        &mut self,
        compiled: &Rc<Compiled>,
        pattern: Value,
        replacement: Value,
        subject: &Subject,
        count: i64,
        counted: bool,
    ) -> R {
        let template = match self.text(replacement) {
            Some(text) => Some(self.template(&text, compiled)?),
            None if self.is_callable(replacement) => None,
            None => {
                return Err(type_error(format!(
                    "decoding to str: need a bytes-like object, {} found",
                    self.type_name(replacement)
                )));
            }
        };
        let text = &subject.text;
        let mut out = String::new();
        let (mut at, mut copied, mut made) = (0, 0, 0i64);
        let mut after_empty = false;
        while count == 0 || made < count {
            let Some(groups) = compiled.next_match(text, at, after_empty) else {
                break;
            };
            let Some((start, end)) = groups[0] else {
                break;
            };
            self.work(1 + (end - at) / 64)?;
            out.push_str(&text[copied..start]);
            match &template {
                Some(pieces) => expand(&mut out, pieces, &groups, text),
                None => {
                    let found = self.match_object(compiled, pattern, subject, groups)?;
                    let roots = self.root_all(&[found]);
                    let result = self.call_value(replacement, &[found])?;
                    self.roots.truncate(roots);
                    match self.text(result) {
                        Some(part) => out.push_str(&part),
                        None if matches!(result, Value::None) => {}
                        None => {
                            return Err(type_error(format!(
                                "expected str instance, {} found",
                                self.type_name(result)
                            )));
                        }
                    }
                }
            }
            check_length(out.len())?;
            if out.len() > 1 << 16 {
                self.check_memory(out.len() * 2)?;
            }
            copied = end;
            at = end;
            after_empty = start == end;
            made += 1;
        }
        let result = if made == 0 {
            subject.value
        } else {
            out.push_str(&text[copied..]);
            self.string(out)
        };
        if counted {
            return Ok(self.tuple(vec![result, Value::Int(made)]));
        }
        Ok(result)
    }

    fn split_text(&mut self, compiled: &Rc<Compiled>, subject: &Subject, maxsplit: i64) -> R {
        let text = &subject.text;
        let roots = self.roots.len();
        let (mut at, mut copied, mut made) = (0, 0, 0i64);
        let mut after_empty = false;
        while maxsplit == 0 || made < maxsplit {
            let Some(groups) = compiled.next_match(text, at, after_empty) else {
                break;
            };
            let Some((start, end)) = groups[0] else {
                break;
            };
            self.work(1 + (end - at) / 64)?;
            self.check_memory((self.roots.len() - roots) * 64 + text.len())?;
            let part = self.string(&text[copied..start]);
            self.roots.push(part);
            for group in 1..=compiled.names.len() {
                let item = match group_text(&groups, text, group) {
                    Some(part) => self.string(part),
                    None => Value::None,
                };
                self.roots.push(item);
            }
            copied = end;
            at = end;
            after_empty = start == end;
            made += 1;
        }
        let rest = self.string(&text[copied..]);
        self.roots.push(rest);
        let items = self.roots.split_off(roots);
        Ok(self.list(items))
    }
}

// ----- Methods of patterns -----

/// The compiled pattern a method was called on, and its arguments by these names.
fn pattern_method(
    vm: &mut Vm,
    args: &mut Args,
    name: &str,
    parameters: &[&str],
    required: usize,
) -> VmResult<(Rc<Compiled>, Value)> {
    let pattern = args.positional.remove(0);
    let compiled = vm.compiled_of(pattern)?;
    args.by_name(name, parameters, required)?;
    args.positional.resize(parameters.len(), Value::Undefined);
    Ok((compiled, pattern))
}

fn pattern_apply(vm: &mut Vm, mut args: Args, name: &str, operation: Operation) -> R {
    let (compiled, pattern) = pattern_method(vm, &mut args, name, &["string", "pos", "endpos"], 1)?;
    let given = |value: Value| match value {
        Value::None => Value::Undefined,
        value => value,
    };
    let subject = vm.subject(
        args.positional[0],
        given(args.positional[1]),
        given(args.positional[2]),
    )?;
    vm.apply(&compiled, pattern, &subject, operation)
}

fn pattern_match(vm: &mut Vm, args: Args) -> R {
    pattern_apply(vm, args, "match", Operation::Match)
}

fn pattern_search(vm: &mut Vm, args: Args) -> R {
    pattern_apply(vm, args, "search", Operation::Search)
}

fn pattern_fullmatch(vm: &mut Vm, args: Args) -> R {
    pattern_apply(vm, args, "fullmatch", Operation::FullMatch)
}

fn pattern_findall(vm: &mut Vm, args: Args) -> R {
    pattern_apply(vm, args, "findall", Operation::FindAll)
}

fn pattern_finditer(vm: &mut Vm, args: Args) -> R {
    pattern_apply(vm, args, "finditer", Operation::FindIter)
}

fn optional_int(vm: &Vm, value: Value) -> VmResult<i64> {
    match value {
        Value::Undefined => Ok(0),
        value => vm.index_arg(value),
    }
}

fn pattern_replace(vm: &mut Vm, mut args: Args, name: &str, counted: bool) -> R {
    let (compiled, pattern) = pattern_method(vm, &mut args, name, &["repl", "string", "count"], 2)?;
    let subject = vm.subject(args.positional[1], Value::Undefined, Value::Undefined)?;
    let count = optional_int(vm, args.positional[2])?;
    vm.re_substitute(
        &compiled,
        pattern,
        args.positional[0],
        &subject,
        count,
        counted,
    )
}

fn pattern_sub(vm: &mut Vm, args: Args) -> R {
    pattern_replace(vm, args, "sub", false)
}

fn pattern_subn(vm: &mut Vm, args: Args) -> R {
    pattern_replace(vm, args, "subn", true)
}

fn pattern_split(vm: &mut Vm, mut args: Args) -> R {
    let (compiled, _) = pattern_method(vm, &mut args, "split", &["string", "maxsplit"], 1)?;
    let subject = vm.subject(args.positional[0], Value::Undefined, Value::Undefined)?;
    let maxsplit = optional_int(vm, args.positional[1])?;
    vm.split_text(&compiled, &subject, maxsplit)
}

/// The flags as `repr` lists them.
fn flag_names(flags: i64) -> String {
    let names = [
        (IGNORECASE, "re.IGNORECASE"),
        (LOCALE, "re.LOCALE"),
        (MULTILINE, "re.MULTILINE"),
        (DOTALL, "re.DOTALL"),
        (VERBOSE, "re.VERBOSE"),
        (ASCII, "re.ASCII"),
    ];
    let set: Vec<&str> = names
        .iter()
        .filter(|&&(bit, _)| flags & bit != 0)
        .map(|&(_, name)| name)
        .collect();
    set.join("|")
}

fn pattern_repr(vm: &mut Vm, args: Args) -> R {
    let compiled = vm.compiled_of(args.get(0))?;
    let mut pattern = str_repr(&compiled.pattern);
    if let Some((at, _)) = pattern.char_indices().nth(200) {
        pattern.truncate(at);
    }
    let flags = flag_names(compiled.flags & !UNICODE);
    let flags = if flags.is_empty() {
        String::new()
    } else {
        format!(", {flags}")
    };
    Ok(vm.string(format!("re.compile({pattern}{flags})")))
}

fn pattern_text(vm: &mut Vm, args: Args) -> R {
    let compiled = vm.compiled_of(args.get(0))?;
    Ok(vm.string(compiled.pattern.as_str()))
}

fn pattern_flags(vm: &mut Vm, args: Args) -> R {
    let compiled = vm.compiled_of(args.get(0))?;
    let unicode = if compiled.flags & ASCII == 0 {
        UNICODE
    } else {
        0
    };
    Ok(Value::Int(compiled.flags | unicode))
}

fn pattern_groups(vm: &mut Vm, args: Args) -> R {
    let compiled = vm.compiled_of(args.get(0))?;
    Ok(Value::Int(compiled.names.len() as i64))
}

fn pattern_groupindex(vm: &mut Vm, args: Args) -> R {
    let compiled = vm.compiled_of(args.get(0))?;
    let dict = vm.new_dict();
    for (i, name) in compiled.names.iter().enumerate() {
        if let Some(name) = name {
            let key = vm.string(name.as_str());
            vm.dict_set(dict, key, Value::Int(i as i64 + 1))?;
        }
    }
    Ok(dict)
}

fn pattern_eq(vm: &mut Vm, args: Args) -> R {
    let a = vm.compiled_of(args.get(0))?;
    Ok(match vm.payload::<Rc<Compiled>>(args.get(1)) {
        Some(b) => Value::Bool(a.pattern == b.pattern && a.flags == b.flags),
        None => vm.not_implemented,
    })
}

fn pattern_hash(vm: &mut Vm, args: Args) -> R {
    let compiled = vm.compiled_of(args.get(0))?;
    let text = vm.string(compiled.pattern.as_str());
    let hash = vm.heap.hash(text).unwrap_or(0);
    Ok(Value::Int((hash as i64) ^ compiled.flags))
}

fn copy_self(_vm: &mut Vm, args: Args) -> R {
    Ok(args.get(0))
}

// ----- Methods of matches -----

fn found_of(vm: &mut Vm, value: Value) -> VmResult<&Found> {
    let kind = vm.type_name(value);
    vm.payload::<Found>(value)
        .ok_or_else(|| type_error(format!("expected a re.Match, not '{kind}'")))
}

/// The number of the group that an argument names.
fn group_number(vm: &mut Vm, object: Value, group: Value) -> VmResult<usize> {
    let name = vm.text(group);
    let group = vm.unwrap_int(group);
    let found = found_of(vm, object)?;
    let number = match (name, group) {
        (Some(name), _) => found
            .compiled
            .names
            .iter()
            .position(|n| n.as_deref() == Some(&*name))
            .map(|i| i + 1),
        (None, Value::Int(i)) => usize::try_from(i).ok(),
        (None, Value::Bool(b)) => Some(usize::from(b)),
        _ => None,
    };
    number
        .filter(|&n| n <= found.compiled.names.len())
        .ok_or_else(|| error(ExcKind::IndexError, "no such group"))
}

fn group_value(vm: &mut Vm, object: Value, group: usize, missing: Value) -> R {
    let string = vm.kept(object, 1);
    let span = found_of(vm, object)?.groups.get(group).copied().flatten();
    let Some((start, end)) = span else {
        return Ok(missing);
    };
    let Some(text) = vm.text(string) else {
        return Ok(missing);
    };
    Ok(vm.string(&text[start..end]))
}

fn group(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("group")?;
    let object = args.get(0);
    let groups = &args.positional[1..];
    match groups {
        [] => group_value(vm, object, 0, Value::None),
        &[one] => {
            let number = group_number(vm, object, one)?;
            group_value(vm, object, number, Value::None)
        }
        _ => {
            let roots = vm.roots.len();
            for &one in groups {
                let number = group_number(vm, object, one)?;
                let value = group_value(vm, object, number, Value::None)?;
                vm.roots.push(value);
            }
            let values = vm.roots.split_off(roots);
            Ok(vm.tuple(values))
        }
    }
}

fn get_item(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("__getitem__")?;
    takes("Match.__getitem__", args.positional.len() - 1, 1, 1)?;
    let number = group_number(vm, args.get(0), args.positional[1])?;
    group_value(vm, args.get(0), number, Value::None)
}

fn all_groups(vm: &mut Vm, object: Value, missing: Value) -> VmResult<Vec<Value>> {
    let count = found_of(vm, object)?.compiled.names.len();
    let roots = vm.roots.len();
    for group in 1..=count {
        let value = group_value(vm, object, group, missing)?;
        vm.roots.push(value);
    }
    Ok(vm.roots.split_off(roots))
}

fn groups(vm: &mut Vm, mut args: Args) -> R {
    let object = args.positional.remove(0);
    args.by_name("groups", &["default"], 0)?;
    let missing = args.positional.first().copied().unwrap_or(Value::None);
    let values = all_groups(vm, object, missing)?;
    Ok(vm.tuple(values))
}

fn groupdict(vm: &mut Vm, mut args: Args) -> R {
    let object = args.positional.remove(0);
    args.by_name("groupdict", &["default"], 0)?;
    let missing = args.positional.first().copied().unwrap_or(Value::None);
    let names = found_of(vm, object)?.compiled.names.clone();
    let dict = vm.new_dict();
    let roots = vm.root_all(&[dict]);
    for (i, name) in names.iter().enumerate() {
        if let Some(name) = name {
            let value = group_value(vm, object, i + 1, missing)?;
            vm.roots.push(value);
            let key = vm.string(name.as_str());
            vm.dict_set(dict, key, value)?;
        }
    }
    vm.roots.truncate(roots);
    Ok(dict)
}

/// The start and end of a group in characters, `(-1, -1)` for one that matched nothing.
fn span_of(vm: &mut Vm, args: &Args, name: &str) -> VmResult<(i64, i64)> {
    args.no_keywords(name)?;
    expected(name, args.positional.len() - 1, 0, 1)?;
    let object = args.get(0);
    let group = match args.positional.get(1) {
        Some(&group) => group_number(vm, object, group)?,
        None => 0,
    };
    let string = vm.kept(object, 1);
    let span = found_of(vm, object)?.groups.get(group).copied().flatten();
    Ok(match span {
        Some((start, end)) => (
            vm.char_position(string, start),
            vm.char_position(string, end),
        ),
        None => (-1, -1),
    })
}

fn start(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Int(span_of(vm, &args, "start")?.0))
}

fn end(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Int(span_of(vm, &args, "end")?.1))
}

fn span(vm: &mut Vm, args: Args) -> R {
    let (start, end) = span_of(vm, &args, "span")?;
    Ok(vm.tuple(vec![Value::Int(start), Value::Int(end)]))
}

fn expand_template(vm: &mut Vm, mut args: Args) -> R {
    let object = args.positional.remove(0);
    args.by_name("expand", &["template"], 1)?;
    let Some(template) = vm.text(args.positional[0]) else {
        return Err(type_error(format!(
            "expected str instance, {} found",
            vm.type_name(args.positional[0])
        )));
    };
    let found = found_of(vm, object)?;
    let (compiled, groups) = (found.compiled.clone(), found.groups.clone());
    let pieces = vm.template(&template, &compiled)?;
    let text = vm.text(vm.kept(object, 1)).unwrap_or_else(|| "".into());
    let mut out = String::new();
    expand(&mut out, &pieces, &groups, &text);
    Ok(vm.string(out))
}

/// The group that closed last: the one that ends furthest, the outer one of two that end
/// together.
fn last_index(found: &Found) -> Option<usize> {
    let mut last: Option<(usize, usize)> = None;
    for (i, span) in found.groups.iter().enumerate().skip(1) {
        if let Some((_, end)) = *span
            && last.is_none_or(|(_, furthest)| end > furthest)
        {
            last = Some((i, end));
        }
    }
    last.map(|(i, _)| i)
}

fn lastindex(vm: &mut Vm, args: Args) -> R {
    let found = found_of(vm, args.get(0))?;
    Ok(last_index(found).map_or(Value::None, |i| Value::Int(i as i64)))
}

fn lastgroup(vm: &mut Vm, args: Args) -> R {
    let found = found_of(vm, args.get(0))?;
    let name = last_index(found).and_then(|i| found.compiled.names[i - 1].clone());
    Ok(match name {
        Some(name) => vm.string(name),
        None => Value::None,
    })
}

fn match_pattern(vm: &mut Vm, args: Args) -> R {
    Ok(vm.kept(args.get(0), 0))
}

fn match_string(vm: &mut Vm, args: Args) -> R {
    Ok(vm.kept(args.get(0), 1))
}

fn match_pos(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Int(found_of(vm, args.get(0))?.pos as i64))
}

fn match_endpos(vm: &mut Vm, args: Args) -> R {
    Ok(Value::Int(found_of(vm, args.get(0))?.endpos as i64))
}

fn match_repr(vm: &mut Vm, args: Args) -> R {
    let object = args.get(0);
    let string = vm.kept(object, 1);
    let Some((start, end)) = found_of(vm, object)?.groups.first().copied().flatten() else {
        return Err(type_error("an empty match"));
    };
    let text = vm.text(string).unwrap_or_else(|| "".into());
    let mut shown = str_repr(&text[start..end]);
    if let Some((at, _)) = shown.char_indices().nth(50) {
        shown.truncate(at);
    }
    let (start, end) = (
        vm.char_position(string, start),
        vm.char_position(string, end),
    );
    Ok(vm.string(format!(
        "<re.Match object; span=({start}, {end}), match={shown}>"
    )))
}

macro_rules! natives {
    ($($name:literal => $func:path),* $(,)?) => {
        &[$(Native { name: $name, func: $func }),*]
    };
}

macro_rules! getters {
    ($($name:literal => $func:path),* $(,)?) => {
        &[$(PropertySpec { get: Native { name: $name, func: $func }, set: None }),*]
    };
}

static PATTERN: ClassSpec = ClassSpec {
    construct: Construct::Never,
    methods: natives![
        "match" => pattern_match, "search" => pattern_search, "fullmatch" => pattern_fullmatch,
        "findall" => pattern_findall, "finditer" => pattern_finditer, "sub" => pattern_sub,
        "subn" => pattern_subn, "split" => pattern_split, "__repr__" => pattern_repr,
        "__eq__" => pattern_eq, "__hash__" => pattern_hash, "__copy__" => copy_self,
    ],
    properties: getters![
        "pattern" => pattern_text, "flags" => pattern_flags, "groups" => pattern_groups,
        "groupindex" => pattern_groupindex,
    ],
    ..ClassSpec::new("Pattern")
};

static MATCH: ClassSpec = ClassSpec {
    construct: Construct::Never,
    methods: natives![
        "group" => group, "groups" => groups, "groupdict" => groupdict, "start" => start,
        "end" => end, "span" => span, "expand" => expand_template, "__getitem__" => get_item,
        "__repr__" => match_repr, "__copy__" => copy_self,
    ],
    properties: getters![
        "re" => match_pattern, "string" => match_string, "pos" => match_pos,
        "endpos" => match_endpos, "lastindex" => lastindex, "lastgroup" => lastgroup,
    ],
    ..ClassSpec::new("Match")
};

// ----- Functions of the module -----

fn flags_of(vm: &mut Vm, value: Value) -> VmResult<i64> {
    match value {
        Value::Undefined => Ok(0),
        value => {
            let value = vm.unwrap_int(value);
            vm.index_arg(value)
        }
    }
}

fn module_apply(vm: &mut Vm, mut args: Args, name: &str, operation: Operation) -> R {
    args.by_name(name, &["pattern", "string", "flags"], 2)?;
    args.positional.resize(3, Value::Undefined);
    let flags = flags_of(vm, args.positional[2])?;
    let compiled = vm.pattern_argument(args.positional[0], flags)?;
    let subject = vm.subject(args.positional[1], Value::Undefined, Value::Undefined)?;
    let pattern = vm.pattern_object(compiled.clone())?;
    let roots = vm.root_all(&[pattern]);
    let result = vm.apply(&compiled, pattern, &subject, operation);
    vm.roots.truncate(roots);
    result
}

fn re_match(vm: &mut Vm, args: Args) -> R {
    module_apply(vm, args, "match", Operation::Match)
}

fn search(vm: &mut Vm, args: Args) -> R {
    module_apply(vm, args, "search", Operation::Search)
}

fn fullmatch(vm: &mut Vm, args: Args) -> R {
    module_apply(vm, args, "fullmatch", Operation::FullMatch)
}

fn findall(vm: &mut Vm, args: Args) -> R {
    module_apply(vm, args, "findall", Operation::FindAll)
}

fn finditer(vm: &mut Vm, args: Args) -> R {
    module_apply(vm, args, "finditer", Operation::FindIter)
}

fn module_replace(vm: &mut Vm, mut args: Args, name: &str, counted: bool) -> R {
    args.by_name(name, &["pattern", "repl", "string", "count", "flags"], 3)?;
    args.positional.resize(5, Value::Undefined);
    let count = match args.positional[3] {
        Value::Undefined | Value::None => 0,
        value => vm.index_arg(value)?,
    };
    let flags = match args.positional[4] {
        Value::None => 0,
        value => flags_of(vm, value)?,
    };
    let compiled = vm.pattern_argument(args.positional[0], flags)?;
    let subject = vm.subject(args.positional[2], Value::Undefined, Value::Undefined)?;
    let pattern = vm.pattern_object(compiled.clone())?;
    let roots = vm.root_all(&[pattern]);
    let result = vm.re_substitute(
        &compiled,
        pattern,
        args.positional[1],
        &subject,
        count,
        counted,
    );
    vm.roots.truncate(roots);
    result
}

fn sub(vm: &mut Vm, args: Args) -> R {
    module_replace(vm, args, "sub", false)
}

fn subn(vm: &mut Vm, args: Args) -> R {
    module_replace(vm, args, "subn", true)
}

fn split(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("split", &["pattern", "string", "maxsplit", "flags"], 2)?;
    args.positional.resize(4, Value::Undefined);
    let maxsplit = match args.positional[2] {
        Value::Undefined | Value::None => 0,
        value => vm.index_arg(value)?,
    };
    let flags = match args.positional[3] {
        Value::None => 0,
        value => flags_of(vm, value)?,
    };
    let compiled = vm.pattern_argument(args.positional[0], flags)?;
    let subject = vm.subject(args.positional[1], Value::Undefined, Value::Undefined)?;
    vm.split_text(&compiled, &subject, maxsplit)
}

fn compile(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("compile", &["pattern", "flags"], 1)?;
    args.positional.resize(2, Value::Undefined);
    let flags = flags_of(vm, args.positional[1])?;
    if vm.payload::<Rc<Compiled>>(args.positional[0]).is_some() {
        vm.pattern_argument(args.positional[0], flags)?;
        return Ok(args.positional[0]);
    }
    let compiled = vm.pattern_argument(args.positional[0], flags)?;
    vm.pattern_object(compiled)
}

fn escape(vm: &mut Vm, mut args: Args) -> R {
    args.by_name("escape", &["pattern"], 1)?;
    let Some(text) = vm.text(args.positional[0]) else {
        return Err(type_error(format!(
            "decoding to str: need a bytes-like object, {} found",
            vm.type_name(args.positional[0])
        )));
    };
    vm.check_memory(text.len() * 2)?;
    vm.work_bytes(text.len())?;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "()[]{}?*+-|^$\\.&~# \t\n\r\u{b}\u{c}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    Ok(vm.string(out))
}

fn purge(vm: &mut Vm, _args: Args) -> R {
    vm.patterns.clear();
    Ok(Value::None)
}

/// Gives the native half the class of the errors it raises.
fn set_error(vm: &mut Vm, args: Args) -> R {
    vm.pattern_error = args.get(0);
    Ok(Value::None)
}

static FUNCTIONS: &[Native] = &[
    Native {
        name: "match",
        func: re_match,
    },
    Native {
        name: "search",
        func: search,
    },
    Native {
        name: "fullmatch",
        func: fullmatch,
    },
    Native {
        name: "findall",
        func: findall,
    },
    Native {
        name: "finditer",
        func: finditer,
    },
    Native {
        name: "sub",
        func: sub,
    },
    Native {
        name: "subn",
        func: subn,
    },
    Native {
        name: "split",
        func: split,
    },
    Native {
        name: "compile",
        func: compile,
    },
    Native {
        name: "escape",
        func: escape,
    },
    Native {
        name: "purge",
        func: purge,
    },
    Native {
        name: "_set_error",
        func: set_error,
    },
];

pub(super) fn setup(vm: &mut Vm) -> Attributes {
    let mut attributes = super::natives(FUNCTIONS);
    let pattern: ObjRef = vm.make_native_class(&PATTERN, "re", None);
    let found = vm.make_native_class(&MATCH, "re", None);
    vm.pattern_class = pattern;
    vm.match_class = found;
    attributes.push(("Pattern", Value::Obj(pattern)));
    attributes.push(("Match", Value::Obj(found)));
    // The flags are objects of a class of the module's own, made with these.
    attributes.extend(super::helpers::reflection(vm));
    attributes
}

impl Vm {
    /// Whether the object is a compiled pattern or a match, which never change.
    pub(super) fn is_fixed_pattern(&self, object: Value) -> bool {
        self.payload::<Rc<Compiled>>(object).is_some() || self.payload::<Found>(object).is_some()
    }
}
