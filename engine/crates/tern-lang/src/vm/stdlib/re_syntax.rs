//! Translating a pattern of Python's `re` into the syntax of the Rust engine, with the errors of
//! CPython for the patterns that are wrong. Backreferences, lookaround and possessive repeats are
//! what the engine cannot do.

use std::collections::HashMap;

pub(super) const IGNORECASE: i64 = 2;
pub(super) const LOCALE: i64 = 4;
pub(super) const MULTILINE: i64 = 8;
pub(super) const DOTALL: i64 = 16;
pub(super) const UNICODE: i64 = 32;
pub(super) const VERBOSE: i64 = 64;
pub(super) const ASCII: i64 = 256;

const MAX_REPEAT: u32 = 100_000;

/// A mistake in a pattern: the message and the position, in characters.
#[derive(Debug)]
pub(super) enum Bad {
    Pattern(String, usize),
    /// Something CPython does that the engine cannot.
    Unsupported(String),
}

pub(super) struct Translation {
    /// The groups that end empty where their last match ends.
    pub empty_again: Vec<usize>,
    pub syntax: String,
    pub flags: i64,
    /// The name of each group, the first at index 0.
    pub groups: Vec<Option<String>>,
    /// Whether a `$` has to match before a final newline too.
    pub dollar: bool,
}

struct Translator {
    chars: Vec<char>,
    at: usize,
    out: String,
    flags: i64,
    groups: Vec<Option<String>>,
    names: HashMap<String, usize>,
    dollar: bool,
    /// Whether letters match both cases where the translation is.
    fold: bool,
    empty_again: Vec<usize>,
}

/// The four forms of `i` that CPython takes for one another without their case: the engine has no
/// rule that joins the dotted and the dotless ones.
const DOTTED: &str = "iI\\x{130}\\x{131}";

/// A character as the engine reads it anywhere, inside a class too.
fn literal(out: &mut String, c: char) {
    if c.is_ascii_alphanumeric() {
        out.push(c);
    } else {
        out.push_str(&format!("\\x{{{:x}}}", u32::from(c)));
    }
}

/// What an escape stands for.
enum Escape {
    Char(char),
    /// `\d`, `\w`, `\s` and their negations: a class.
    Class(String),
    /// An assertion such as `\b`, only outside classes.
    Assert(&'static str),
    Backreference,
}

impl Translator {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        self.at += usize::from(c.is_some());
        c
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.at += usize::from(found);
        found
    }

    fn error<T>(&self, message: impl Into<String>, at: usize) -> Result<T, Bad> {
        Err(Bad::Pattern(message.into(), at))
    }

    fn class(&self, kind: char) -> String {
        let ascii = self.flags & ASCII != 0;
        let (negated, set) = match kind {
            'd' | 'D' => (kind == 'D', if ascii { "0-9" } else { "\\d" }),
            'w' | 'W' => (
                kind == 'W',
                if ascii { "0-9A-Za-z_" } else { "\\p{L}\\p{N}_" },
            ),
            _ => (
                kind == 'S',
                if ascii {
                    "\\x{9}-\\x{d}\\x{20}"
                } else {
                    "\\s\\x{1c}-\\x{1f}"
                },
            ),
        };
        format!("[{}{set}]", if negated { "^" } else { "" })
    }

    /// The hex digits of `\x`, `\u` or `\U`.
    fn hex(&mut self, start: usize, count: usize) -> Result<char, Bad> {
        let mut digits = String::new();
        while digits.len() < count && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            digits.extend(self.next());
        }
        let shown: String = self.chars[start..self.at].iter().collect();
        if digits.len() < count {
            return self.error(format!("incomplete escape {shown}"), start);
        }
        match u32::from_str_radix(&digits, 16)
            .ok()
            .and_then(char::from_u32)
        {
            Some(c) => Ok(c),
            None => self.error(format!("bad escape {shown}"), start),
        }
    }

    /// An escape; `start` is its backslash, which was just read.
    fn escape(&mut self, start: usize, in_class: bool) -> Result<Escape, Bad> {
        let Some(c) = self.next() else {
            return self.error("bad escape (end of pattern)", start);
        };
        Ok(match c {
            'd' | 'D' | 'w' | 'W' | 's' | 'S' => Escape::Class(self.class(c)),
            'b' if in_class => Escape::Char('\u{8}'),
            'b' => Escape::Assert(if self.flags & ASCII != 0 {
                "(?-u:\\b)"
            } else {
                "\\b"
            }),
            'B' if !in_class => Escape::Assert(if self.flags & ASCII != 0 {
                "(?-u:\\B)"
            } else {
                "\\B"
            }),
            'A' if !in_class => Escape::Assert("\\A"),
            'Z' | 'z' if !in_class => Escape::Assert("\\z"),
            'n' => Escape::Char('\n'),
            't' => Escape::Char('\t'),
            'r' => Escape::Char('\r'),
            'f' => Escape::Char('\u{c}'),
            'v' => Escape::Char('\u{b}'),
            'a' => Escape::Char('\u{7}'),
            'x' => Escape::Char(self.hex(start, 2)?),
            'u' => Escape::Char(self.hex(start, 4)?),
            'U' => Escape::Char(self.hex(start, 8)?),
            'N' => {
                return Err(Bad::Unsupported(
                    "\\N{...} in patterns is not supported".into(),
                ));
            }
            '0'..='9' => {
                let mut digits = c.to_string();
                let octal = |c: char| ('0'..='7').contains(&c);
                // Three octal digits, or one after a zero, are a character; else a group.
                while digits.len() < 3
                    && self.peek().is_some_and(octal)
                    && (c == '0' || in_class || digits.chars().all(octal))
                {
                    let next = self.chars.get(self.at + 1).copied();
                    if c != '0' && !in_class && digits.len() == 1 && !next.is_some_and(octal) {
                        break;
                    }
                    digits.extend(self.next());
                }
                if c == '0' || in_class || digits.len() == 3 {
                    match u32::from_str_radix(&digits, 8).ok().filter(|&n| n <= 0o377) {
                        Some(n) => Escape::Char(char::from(n as u8)),
                        None => {
                            let message =
                                format!("octal escape value \\{digits} outside of range 0-0o377");
                            return self.error(message, start);
                        }
                    }
                } else {
                    Escape::Backreference
                }
            }
            c if c.is_ascii_alphabetic() => {
                return self.error(format!("bad escape \\{c}"), start);
            }
            c => Escape::Char(c),
        })
    }

    /// A `[...]` whose bracket was just read.
    fn set(&mut self) -> Result<(), Bad> {
        let start = self.at - 1;
        let negated = self.eat('^');
        self.out.push_str(if negated { "[^" } else { "[" });
        let mut first = true;
        // Whether one of the forms of `i` is in the set, and all of them have to be.
        let mut dotted = false;
        let fold = self.fold && self.flags & ASCII == 0;
        loop {
            let item_start = self.at;
            let Some(c) = self.next() else {
                return self.error("unterminated character set", start);
            };
            if c == ']' && !first {
                break;
            }
            first = false;
            let item = if c == '\\' {
                self.escape(item_start, true)?
            } else {
                Escape::Char(c)
            };
            // A range, unless the `-` is the last thing of the set.
            if self.peek() == Some('-') && self.chars.get(self.at + 1) != Some(&']') {
                self.at += 1;
                let end_start = self.at;
                let Some(c) = self.next() else {
                    return self.error("unterminated character set", start);
                };
                let end = if c == '\\' {
                    self.escape(end_start, true)?
                } else {
                    Escape::Char(c)
                };
                let shown: String = self.chars[item_start..self.at].iter().collect();
                match (item, end) {
                    (Escape::Char(low), Escape::Char(high)) if low <= high => {
                        dotted |= fold
                            && ['i', 'I', '\u{130}', '\u{131}']
                                .iter()
                                .any(|c| (low..=high).contains(c));
                        literal(&mut self.out, low);
                        self.out.push('-');
                        literal(&mut self.out, high);
                    }
                    _ => return self.error(format!("bad character range {shown}"), item_start),
                }
                continue;
            }
            match item {
                Escape::Char(c) => {
                    dotted |= fold && matches!(c, 'i' | 'I' | '\u{130}' | '\u{131}');
                    literal(&mut self.out, c);
                }
                Escape::Class(class) => self.out.push_str(&class),
                _ => {
                    let shown: String = self.chars[item_start..self.at].iter().collect();
                    return self.error(format!("bad escape {shown}"), item_start);
                }
            }
        }
        if dotted {
            self.out.push_str(DOTTED);
        }
        self.out.push(']');
        Ok(())
    }

    /// A character outside classes.
    fn character(&mut self, c: char) {
        if self.fold && self.flags & ASCII == 0 && matches!(c, 'i' | 'I' | '\u{130}' | '\u{131}') {
            self.out.push('[');
            self.out.push_str(DOTTED);
            self.out.push(']');
        } else {
            literal(&mut self.out, c);
        }
    }

    /// Notes a group that repeats without end and can match nothing: CPython goes round it once
    /// more at the end, which leaves the group empty there.
    fn repeated_group(&mut self, group: usize, content: usize) {
        let greedy = matches!(self.peek(), Some('*' | '+'))
            && !matches!(self.chars.get(self.at + 1), Some('?' | '+'));
        if !greedy {
            return;
        }
        // Without the `)` at the end.
        let inside = &self.out[content..self.out.len() - 1];
        let empty = regex_automata::meta::Regex::new(&format!("\\A(?:{inside})\\z"));
        if empty.is_ok_and(|regex| regex.is_match("")) {
            self.empty_again.push(group);
        }
    }

    /// `{m}`, `{m,}`, `{,n}` or `{m,n}` after a `{`, or `None` when it is only a brace.
    fn braces(&mut self) -> Result<Option<String>, Bad> {
        let from = self.at;
        let number = |t: &mut Translator| {
            let mut digits = String::new();
            while t.peek().is_some_and(|c| c.is_ascii_digit()) {
                digits.extend(t.next());
            }
            digits
        };
        let low = number(self);
        let comma = self.eat(',');
        let high = if comma { number(self) } else { low.clone() };
        if !self.eat('}') || (low.is_empty() && !comma) {
            self.at = from;
            return Ok(None);
        }
        let parse = |text: &str, missing: u32| -> Option<u32> {
            if text.is_empty() {
                Some(missing)
            } else {
                text.parse().ok().filter(|&n| n <= MAX_REPEAT)
            }
        };
        let (Some(minimum), Some(maximum)) = (parse(&low, 0), parse(&high, u32::MAX)) else {
            return Err(Bad::Unsupported(
                "the repetition number is too large".into(),
            ));
        };
        if minimum > maximum {
            return self.error("min repeat greater than max repeat", from);
        }
        Ok(Some(if maximum == u32::MAX {
            format!("{{{minimum},}}")
        } else {
            format!("{{{minimum},{maximum}}}")
        }))
    }

    fn name(&mut self, closing: char) -> Result<(String, usize), Bad> {
        let start = self.at;
        let mut name = String::new();
        loop {
            match self.next() {
                Some(c) if c == closing => break,
                Some(c) => name.push(c),
                None => {
                    let message = format!("missing {closing}, unterminated name");
                    return self.error(message, start);
                }
            }
        }
        if name.is_empty() {
            return self.error("missing group name", start);
        }
        let mut chars = name.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c == '_' || unicode_ident::is_xid_start(c))
            && chars.all(unicode_ident::is_xid_continue);
        if !valid {
            return self.error(format!("bad character in group name '{name}'"), start);
        }
        Ok((name, start))
    }

    /// The letters of `(?aiLmsux-imsx`.
    fn flag(c: char) -> Option<i64> {
        Some(match c {
            'i' => IGNORECASE,
            'm' => MULTILINE,
            's' => DOTALL,
            'x' => VERBOSE,
            'a' => ASCII,
            'u' => UNICODE,
            'L' => LOCALE,
            _ => return None,
        })
    }

    /// Flags as the engine writes them.
    fn engine_flags(flags: i64) -> String {
        [(IGNORECASE, 'i'), (MULTILINE, 'm'), (DOTALL, 's')]
            .iter()
            .filter(|&&(bit, _)| flags & bit != 0)
            .map(|&(_, letter)| letter)
            .collect()
    }

    /// A group whose parenthesis was just read; true when it was only flags or a comment.
    fn group(&mut self, start: usize) -> Result<bool, Bad> {
        if !self.eat('?') {
            self.groups.push(None);
            self.out.push('(');
            return Ok(false);
        }
        let extension = self.at - 1;
        match self.next() {
            Some(':') => self.out.push_str("(?:"),
            Some('#') => loop {
                match self.next() {
                    Some(')') => return Ok(true),
                    Some(_) => {}
                    None => return self.error("missing ), unterminated comment", start),
                }
            },
            Some('P') => match self.next() {
                Some('<') => {
                    let (name, at) = self.name('>')?;
                    let number = self.groups.len() + 1;
                    if let Some(&before) = self.names.get(&name) {
                        let message = format!(
                            "redefinition of group name '{name}' as group {number}; \
                             was group {before}"
                        );
                        return self.error(message, at);
                    }
                    self.names.insert(name.clone(), number);
                    self.groups.push(Some(name));
                    self.out.push('(');
                }
                Some('=') => {
                    return Err(Bad::Unsupported("backreferences are not supported".into()));
                }
                Some(c) => return self.error(format!("unknown extension ?P{c}"), extension),
                None => return self.error("unexpected end of pattern", self.at),
            },
            Some('=' | '!') => {
                return Err(Bad::Unsupported("lookahead is not supported".into()));
            }
            Some('<') => match self.next() {
                Some('=' | '!') => {
                    return Err(Bad::Unsupported("lookbehind is not supported".into()));
                }
                Some(c) => return self.error(format!("unknown extension ?<{c}"), extension),
                None => return self.error("unexpected end of pattern", self.at),
            },
            Some('>') => {
                return Err(Bad::Unsupported("atomic groups are not supported".into()));
            }
            Some(c) if c == '-' || Translator::flag(c).is_some() => {
                let (mut on, mut off) = (0, 0);
                let mut removing = false;
                let mut c = c;
                loop {
                    if c == '-' {
                        removing = true;
                    } else if let Some(flag) = Translator::flag(c) {
                        if removing {
                            off |= flag;
                        } else {
                            on |= flag;
                        }
                    } else if c == ')' {
                        if start != 0 {
                            let message = "global flags not at the start of the expression";
                            return self.error(message, start);
                        }
                        self.flags |= on;
                        self.fold = self.flags & IGNORECASE != 0;
                        return Ok(true);
                    } else if c == ':' {
                        break;
                    } else {
                        return self.error("unknown flag", self.at - 1);
                    }
                    c = match self.next() {
                        Some(c) => c,
                        None => return self.error("missing -, : or )", self.at),
                    };
                }
                if (on | off) & (VERBOSE | ASCII) != 0 {
                    return Err(Bad::Unsupported(
                        "the x and a flags cannot be set for a part of a pattern".into(),
                    ));
                }
                self.fold = (self.fold || on & IGNORECASE != 0) && off & IGNORECASE == 0;
                let (on, off) = (Translator::engine_flags(on), Translator::engine_flags(off));
                let dash = if off.is_empty() { "" } else { "-" };
                self.out.push_str(&format!("(?{on}{dash}{off}:"));
            }
            Some(c) => return self.error(format!("unknown extension ?{c}"), extension),
            None => return self.error("unexpected end of pattern", self.at),
        }
        Ok(false)
    }

    fn translate(&mut self) -> Result<(), Bad> {
        // The open groups: where each is in the pattern and in the translation, its number if it
        // captures, and whether letters matched both cases around it. And whether the last thing
        // can be repeated.
        let mut open: Vec<(usize, usize, Option<usize>, bool)> = Vec::new();
        let mut repeatable = false;
        let mut repeated = false;
        while let Some(c) = self.next() {
            let start = self.at - 1;
            if self.flags & VERBOSE != 0 {
                if c.is_ascii_whitespace() {
                    continue;
                }
                if c == '#' {
                    while self.next().is_some_and(|c| c != '\n') {}
                    continue;
                }
            }
            let quantifier = match c {
                '*' | '+' | '?' => Some(c.to_string()),
                '{' => self.braces()?,
                _ => None,
            };
            if let Some(mut quantifier) = quantifier {
                if repeated {
                    return self.error("multiple repeat", start);
                }
                if !repeatable {
                    return self.error("nothing to repeat", start);
                }
                if self.eat('?') {
                    quantifier.push('?');
                } else if self.eat('+') {
                    return Err(Bad::Unsupported(
                        "possessive repeats are not supported".into(),
                    ));
                }
                self.out.push_str(&quantifier);
                repeatable = false;
                repeated = true;
                continue;
            }
            repeated = false;
            repeatable = true;
            match c {
                '.' => self.out.push('.'),
                '^' => {
                    self.out.push('^');
                    repeatable = false;
                }
                '$' => {
                    if self.flags & MULTILINE != 0 {
                        self.out.push('$');
                    } else {
                        self.out.push_str("\\z");
                        self.dollar = true;
                    }
                    repeatable = false;
                }
                '|' => {
                    self.out.push('|');
                    repeatable = false;
                }
                '(' => {
                    let (fold, groups) = (self.fold, self.groups.len());
                    if !self.group(start)? {
                        let number = (self.groups.len() > groups).then_some(self.groups.len());
                        open.push((start, self.out.len(), number, fold));
                    }
                    repeatable = false;
                }
                ')' => {
                    let Some((_, content, number, fold)) = open.pop() else {
                        return self.error("unbalanced parenthesis", start);
                    };
                    self.out.push(')');
                    self.fold = fold;
                    if let Some(number) = number {
                        self.repeated_group(number, content);
                    }
                }
                '[' => self.set()?,
                '\\' => match self.escape(start, false)? {
                    Escape::Char(c) => self.character(c),
                    Escape::Class(class) => self.out.push_str(&class),
                    Escape::Assert(assertion) => {
                        self.out.push_str(assertion);
                        repeatable = false;
                    }
                    Escape::Backreference => {
                        return Err(Bad::Unsupported("backreferences are not supported".into()));
                    }
                },
                c => self.character(c),
            }
        }
        match open.pop() {
            Some((at, ..)) => self.error("missing ), unterminated subpattern", at),
            None => Ok(()),
        }
    }
}

/// The pattern in the syntax of the engine.
pub(super) fn translate(pattern: &str, flags: i64) -> Result<Translation, Bad> {
    let mut translator = Translator {
        chars: pattern.chars().collect(),
        at: 0,
        out: String::new(),
        flags,
        groups: Vec::new(),
        names: HashMap::new(),
        dollar: false,
        fold: flags & IGNORECASE != 0,
        empty_again: Vec::new(),
    };
    translator.translate()?;
    if translator.flags & ASCII != 0 && translator.flags & UNICODE != 0 {
        return Err(Bad::Unsupported(
            "ASCII and UNICODE flags are incompatible".into(),
        ));
    }
    let on = Translator::engine_flags(translator.flags);
    let syntax = if on.is_empty() {
        translator.out
    } else {
        format!("(?{on}){}", translator.out)
    };
    Ok(Translation {
        syntax,
        flags: translator.flags,
        groups: translator.groups,
        dollar: translator.dollar,
        empty_again: translator.empty_again,
    })
}
