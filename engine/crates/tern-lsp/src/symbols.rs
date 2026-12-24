//! What the names of a file stand for, as far as the text says it: enough to complete, explain and
//! find the members of the things of `te`, of the classes of the file and of the modules of the
//! project. It does not follow what only running the program would tell.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::api::{Entry, EntryKind, api};
use crate::imports::BUILT_IN;
use crate::project::{self, Found};
use crate::scan::{Logical, Segment, blank, logical_lines, top_level, whole_chain};

/// How far a name is followed through other names.
const DEPTH: u8 = 8;

/// The built-in types whose methods are offered.
const BUILT_IN_TYPES: &[&str] = &["str", "list", "dict", "set", "tuple"];

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    /// `name = expression`
    Assigned(String),
    /// `name: annotation` or a parameter with one.
    Annotated(String),
    /// `import a.b as name`: the module it stands for.
    Module(String),
    /// `from module import name as other`
    Imported {
        module: String,
        name: String,
    },
    /// A function, with its parameters as written.
    Def(String),
    /// A class, with its base.
    Class(Option<String>),
    /// The parameter of an `input` method.
    Event,
    Unknown,
}

#[derive(Clone, Debug)]
pub(crate) struct Binding {
    /// `name`, or `self.name`.
    pub target: String,
    pub value: Value,
    /// Where the name itself is.
    pub offset: usize,
    /// The functions and classes around it, as positions in the logical lines, the outermost first.
    pub scope: Vec<usize>,
}

/// A class of `te`, of the file or of another file of the project.
#[derive(Clone, Debug)]
pub(crate) enum Class {
    Api(String),
    /// The position of its `class` line.
    User(usize),
    /// The same in a module of the project.
    Other(Rc<Loaded>, usize),
}

/// A module of the project that was read to follow a name into it.
#[derive(Debug)]
pub(crate) struct Loaded {
    pub path: PathBuf,
    pub source: String,
    pub symbols: Symbols,
}

impl Loaded {
    fn read(path: &Path) -> Option<Rc<Loaded>> {
        let source = std::fs::read_to_string(path).ok()?;
        let symbols = Symbols::new(&source, path.parent());
        Some(Rc::new(Loaded {
            path: path.to_path_buf(),
            source,
            symbols,
        }))
    }

    /// What was found in this file, as seen from another one.
    fn carried(self: &Rc<Loaded>, found: Type) -> Type {
        let class = |class| match class {
            Class::User(line) => Class::Other(self.clone(), line),
            class => class,
        };
        match found {
            Type::Class(found) => Type::Class(class(found)),
            Type::Instance(found) => Type::Instance(class(found)),
            found => found,
        }
    }
}

/// What a chain of names stands for.
#[derive(Clone, Debug)]
pub(crate) enum Type {
    Module(String),
    Class(Class),
    Instance(Class),
    Function(&'static Entry),
    /// A function of the file.
    Def,
    /// A module of the project.
    File(PathBuf),
    /// A module of the standard library.
    Std(String),
    /// A built-in type or a value of it.
    Builtin(&'static str),
}

#[derive(Debug)]
pub(crate) struct Symbols {
    pub lines: Vec<Logical>,
    pub bindings: Vec<Binding>,
    /// The scope of each logical line.
    scopes: Vec<Vec<usize>>,
    /// Where the modules of the project are looked for.
    roots: Vec<PathBuf>,
    /// The folder of the file, where `from .x import y` starts.
    folder: Option<PathBuf>,
}

/// A name and where it starts in a text.
fn name_at(text: &str, from: usize) -> (&str, usize) {
    let rest = &text[from..];
    let code = rest.trim_start();
    let end = code
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(code.len());
    (&code[..end], from + (rest.len() - code.len()))
}

/// The items of a list separated by commas, with where each starts.
fn items(text: &str) -> impl Iterator<Item = (&str, usize)> {
    let mut from = 0;
    let commas: Vec<usize> = top_level(text, |c| c == ',').collect();
    commas.into_iter().chain([text.len()]).map(move |at| {
        let piece = &text[from..at];
        let start = from + (piece.len() - piece.trim_start().len());
        from = at + 1;
        (piece.trim(), start)
    })
}

/// The `=` of an assignment: not part of `==`, `<=`, `+=` or `:=`.
fn assignments(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    top_level(text, |c| c == '=')
        .filter(|&at| {
            let before = at.checked_sub(1).map_or(b' ', |i| bytes[i]);
            let after = bytes.get(at + 1).copied().unwrap_or(b' ');
            !b"=!<>+-*/%&|^@:".contains(&before) && after != b'='
        })
        .collect()
}

/// The built-in type of a value written as a literal, strings being blanked inside.
fn literal(text: &str) -> Option<&'static str> {
    let text = text.trim();
    let quoted = text.trim_start_matches(['f', 'F', 'r', 'R']);
    if let Some(quote @ ('"' | '\'')) = quoted.chars().next() {
        let inside = quoted.trim_matches(quote);
        // `"a" in "b"` starts and ends with quotes too.
        return (quoted.len() > 1 && quoted.ends_with(quote) && !inside.contains(quote))
            .then_some("str");
    }
    let open = text.chars().next()?;
    if !matches!(open, '[' | '{') {
        return None;
    }
    let mut depth = 0usize;
    let close = text.char_indices().find(|&(_, c)| {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0
    })?;
    if close.0 + 1 != text.len() {
        return None;
    }
    let inside = &text[1..close.0];
    Some(match open {
        '[' => "list",
        _ if inside.trim().is_empty() || top_level(inside, |c| c == ':').next().is_some() => "dict",
        _ => "set",
    })
}

/// The argument of the call that a text ends with, when it has one only.
fn argument(text: &str) -> Option<&str> {
    let inside = text.trim_end().strip_suffix(')')?;
    let mut depth = 0usize;
    let (open, _) = inside.char_indices().rev().find(|&(_, c)| match c {
        ')' => {
            depth += 1;
            false
        }
        '(' if depth == 0 => true,
        '(' => {
            depth -= 1;
            false
        }
        _ => false,
    })?;
    let argument = &inside[open + 1..];
    top_level(argument, |c| c == ',')
        .next()
        .is_none()
        .then_some(argument.trim())
}

/// `from module import name`: what `name` would be as a module of its own.
pub(crate) fn submodule_of(module: &str, name: &str) -> String {
    match module.ends_with('.') {
        true => format!("{module}{name}"),
        false => format!("{module}.{name}"),
    }
}

/// What follows the keyword, if the line starts with it.
fn after<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    text.strip_prefix(keyword)?.strip_prefix(' ')
}

impl Symbols {
    pub fn new(source: &str, folder: Option<&Path>) -> Symbols {
        let lines = logical_lines(&blank(source));
        let mut symbols = Symbols {
            bindings: Vec::new(),
            scopes: Vec::with_capacity(lines.len()),
            roots: folder.map(project::roots).unwrap_or_default(),
            folder: folder.map(Path::to_path_buf),
            lines,
        };
        // The open functions and classes: the indentation and the line of each.
        let mut open: Vec<(usize, usize)> = Vec::new();
        for i in 0..symbols.lines.len() {
            let indent = symbols.lines[i].indent;
            while open.last().is_some_and(|&(at, _)| indent <= at) {
                open.pop();
            }
            let scope: Vec<usize> = open.iter().map(|&(_, line)| line).collect();
            if symbols.read(i, &scope) {
                open.push((indent, i));
            }
            symbols.scopes.push(scope);
        }
        symbols
    }

    /// Takes the names that a line binds. True when it opens a function or a class.
    fn read(&mut self, i: usize, scope: &[usize]) -> bool {
        let line = &self.lines[i];
        let (text, start) = (line.text.as_str(), line.start);
        let mut found: Vec<(String, Value, usize, bool)> = Vec::new();
        let mut opens = false;
        let body = after(text, "async").unwrap_or(text);
        let skipped = text.len() - body.len();
        if let Some(rest) = after(body, "def") {
            opens = true;
            let (name, at) = name_at(text, text.len() - rest.len());
            let open = text[at..].find('(').map(|p| at + p + 1);
            let close = open.and_then(|open| {
                let mut depth = 0;
                text[open..]
                    .char_indices()
                    .find(|&(_, c)| {
                        match c {
                            '(' | '[' | '{' => depth += 1,
                            ')' if depth == 0 => return true,
                            ')' | ']' | '}' => depth -= 1,
                            _ => {}
                        }
                        false
                    })
                    .map(|(p, _)| open + p)
            });
            let params = match open {
                Some(open) => &text[open..close.unwrap_or(text.len())],
                None => "",
            };
            let written = params.split_whitespace().collect::<Vec<_>>().join(" ");
            found.push((name.to_string(), Value::Def(written), at, false));
            let in_class = scope
                .last()
                .is_some_and(|&outer| after(&self.lines[outer].text, "class").is_some());
            for (position, (item, from)) in items(params).enumerate() {
                let item_start = open.unwrap_or(0) + from;
                let plain = item.trim_start_matches('*');
                let stars = item.len() - plain.len();
                let (param, _) = name_at(plain, 0);
                if param.is_empty() {
                    continue;
                }
                let annotation = plain[param.len()..]
                    .trim_start()
                    .strip_prefix(':')
                    .map(|a| {
                        let end = assignments(a).first().copied().unwrap_or(a.len());
                        a[..end].trim().to_string()
                    });
                let value = match annotation {
                    // The annotation of `*args` is that of each item.
                    Some(annotation) if stars == 0 => Value::Annotated(annotation),
                    _ if in_class && name == "input" && position == 1 => Value::Event,
                    _ => Value::Unknown,
                };
                found.push((param.to_string(), value, item_start + stars, true));
            }
        } else if let Some(rest) = after(text, "class") {
            opens = true;
            let (name, at) = name_at(text, text.len() - rest.len());
            let base = text[at + name.len()..]
                .trim_start()
                .strip_prefix('(')
                .and_then(|b| b.split(')').next())
                .map(str::trim)
                .filter(|b| !b.is_empty())
                .map(str::to_string);
            found.push((name.to_string(), Value::Class(base), at, false));
        } else if let Some(rest) = after(text, "import") {
            let skip = text.len() - rest.len();
            for (item, from) in items(rest) {
                let words: Vec<&str> = item.split_whitespace().collect();
                let (module, local) = match words.as_slice() {
                    [module] => {
                        let first = module.split('.').next().unwrap_or(module);
                        (first, first)
                    }
                    [module, "as", local] => (*module, *local),
                    _ => continue,
                };
                let at = skip + from + item.rfind(local).unwrap_or(0);
                found.push((
                    local.to_string(),
                    Value::Module(module.to_string()),
                    at,
                    false,
                ));
            }
        } else if let Some(rest) = after(text, "from") {
            if let Some((module, names)) = rest.split_once(" import ") {
                let skip = text.len() - names.len();
                let module = module.trim().to_string();
                let names = names.replace(['(', ')'], " ");
                for (item, from) in items(&names) {
                    let words: Vec<&str> = item.split_whitespace().collect();
                    let (name, local) = match words.as_slice() {
                        [name] => (*name, *name),
                        [name, "as", local] => (*name, *local),
                        _ => continue,
                    };
                    let value = Value::Imported {
                        module: module.clone(),
                        name: name.to_string(),
                    };
                    let at = skip + from + item.rfind(local).unwrap_or(0);
                    found.push((local.to_string(), value, at, false));
                }
            }
        } else if let Some(rest) = after(body, "for") {
            let targets = rest.split(" in ").next().unwrap_or_default();
            for (item, from) in items(targets) {
                let (name, at) = name_at(item.trim_start_matches(['(', '*']), 0);
                let at = skipped + 4 + from + at;
                found.push((name.to_string(), Value::Unknown, at, false));
            }
        } else if let Some(rest) = after(body, "with") {
            for (item, from) in items(rest.trim_end_matches(':')) {
                if let Some((value, target)) = item.split_once(" as ") {
                    let (name, _) = name_at(target, 0);
                    let at = skipped + 5 + from + value.len() + 4;
                    let value = Value::Assigned(value.trim().to_string());
                    found.push((name.to_string(), value, at, false));
                }
            }
        } else {
            let equals = assignments(text);
            let value = equals.last().map(|&at| text[at + 1..].trim().to_string());
            let mut from = 0;
            let targets = if equals.is_empty() {
                // `name: annotation` alone.
                vec![text.len()]
            } else {
                equals
            };
            for (n, &to) in targets.iter().enumerate() {
                let written = &text[from..to];
                let target = written.trim_start();
                let at = from + (written.len() - target.len());
                from = to + 1;
                let (target, annotation) = match target.split_once(':') {
                    Some((target, annotation)) if n == 0 => {
                        (target.trim(), Some(annotation.trim()))
                    }
                    _ => (target.trim(), None),
                };
                let plain = !target.is_empty()
                    && target
                        .strip_prefix("self.")
                        .unwrap_or(target)
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_');
                if plain {
                    let meaning = match (annotation, &value) {
                        (Some(annotation), _) if !annotation.is_empty() => {
                            Value::Annotated(annotation.to_string())
                        }
                        (_, Some(value)) => Value::Assigned(value.clone()),
                        _ => continue,
                    };
                    found.push((target.to_string(), meaning, at, false));
                } else if value.is_some() {
                    for (item, from) in items(target) {
                        let name = item
                            .trim_start_matches(['*', '(', '['])
                            .trim_end_matches([')', ']']);
                        // `a.b = 1` and `a[0] = 1` change `a`, they do not bind it.
                        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                        {
                            found.push((name.to_string(), Value::Unknown, at + from, false));
                        }
                    }
                }
            }
        }
        for (target, value, at, inside) in found {
            if target.is_empty() {
                continue;
            }
            let mut scope = scope.to_vec();
            if inside {
                scope.push(i);
            }
            self.bindings.push(Binding {
                target,
                value,
                offset: start + at,
                scope,
            });
        }
        opens
    }

    fn is_class(&self, line: usize) -> bool {
        after(&self.lines[line].text, "class").is_some()
    }

    /// The functions and classes around a position of the file, given the indentation there.
    pub fn scope_at(&self, offset: usize, indent: Option<usize>) -> Vec<usize> {
        let next = self.lines.partition_point(|l| l.start <= offset);
        let Some(last) = next.checked_sub(1) else {
            return Vec::new();
        };
        let mut scope = self.scopes[last].clone();
        let text = &self.lines[last].text;
        let body = after(text, "async").unwrap_or(text);
        if after(body, "def").is_some() || after(text, "class").is_some() {
            scope.push(last);
        }
        // A new line may have left some blocks behind.
        if let Some(indent) = indent {
            scope.retain(|&line| self.lines[line].indent < indent);
        }
        scope
    }

    /// Whether a binding can be read from a scope. The body of a class is not seen from its methods.
    fn visible(&self, binding: &Binding, from: &[usize]) -> bool {
        from.starts_with(&binding.scope)
            && (binding.scope.len() == from.len()
                || binding.scope.last().is_none_or(|&s| !self.is_class(s)))
    }

    /// The binding that a name read at a position most likely means: the innermost scope that binds
    /// it, and there the last one before the position, or else the first.
    pub fn lookup(&self, name: &str, scope: &[usize], offset: usize) -> Option<&Binding> {
        let mut candidates: Vec<&Binding> = self
            .bindings
            .iter()
            .filter(|b| b.target == name && self.visible(b, scope))
            .collect();
        let depth = candidates.iter().map(|b| b.scope.len()).max()?;
        candidates.retain(|b| b.scope.len() == depth);
        candidates
            .iter()
            .rev()
            .find(|b| b.offset < offset)
            .or_else(|| candidates.first())
            .copied()
    }

    /// The class around a scope, when in one of its methods or its body.
    fn class_around(&self, scope: &[usize]) -> Option<usize> {
        scope
            .iter()
            .rev()
            .copied()
            .find(|&line| self.is_class(line))
    }

    pub fn resolve(&self, chain: &[Segment], scope: &[usize], offset: usize) -> Option<Type> {
        self.follow(chain, scope, offset, 0)
    }

    fn follow(&self, chain: &[Segment], scope: &[usize], offset: usize, depth: u8) -> Option<Type> {
        let (first, rest) = chain.split_first()?;
        if depth > DEPTH {
            return None;
        }
        let mut called = first.called;
        let mut found = if first.name == "self"
            && let Some(class) = self.class_around(scope)
        {
            Type::Instance(Class::User(class))
        } else if first.name == "super"
            && called
            && let Some(class) = self.class_around(scope)
        {
            called = false;
            Type::Instance(self.base_of(class, depth)?)
        } else if let Some(binding) = self.lookup(first.name, scope, offset) {
            self.value_of(binding, depth)?
        } else if first.name == "te" {
            // Also before the import is written.
            Type::Module("te".to_string())
        } else {
            Type::Builtin(BUILT_IN_TYPES.iter().find(|t| **t == first.name)?)
        };
        if called {
            found = call(&found)?;
        }
        for segment in rest {
            found = self.member(&found, segment.name, depth)?;
            if segment.called {
                found = call(&found)?;
            }
        }
        Some(found)
    }

    /// A chain written in a binding, read where that binding is.
    fn written(&self, text: &str, binding: &Binding, depth: u8) -> Option<Type> {
        if depth > DEPTH {
            return None;
        }
        if let Some(name) = literal(text) {
            return Some(Type::Builtin(name));
        }
        let chain = whole_chain(text)?;
        // `x = x.next` looks for an earlier `x`.
        let found = self.follow(&chain, &binding.scope, binding.offset, depth + 1)?;
        // `add` gives back the node it is given.
        if chain.last().is_some_and(|s| s.called && s.name == "add")
            && matches!(&found, Type::Instance(Class::Api(class)) if class == "te.Node")
            && let Some(given) = argument(text)
            && let Some(node @ Type::Instance(_)) = self.written(given, binding, depth + 1)
        {
            return Some(node);
        }
        Some(found)
    }

    pub fn value_of(&self, binding: &Binding, depth: u8) -> Option<Type> {
        // Two files that import a name from each other.
        if depth > DEPTH {
            return None;
        }
        match &binding.value {
            Value::Assigned(text) => self.written(text, binding, depth),
            Value::Annotated(text) => {
                // `list[int]` is a list. A quoted annotation cannot be read here.
                let plain = text.split('[').next().unwrap_or(text).trim();
                match whole_chain(plain).and_then(|_| self.written(plain, binding, depth))? {
                    Type::Class(class) => Some(Type::Instance(class)),
                    Type::Builtin(name) => Some(Type::Builtin(name)),
                    _ => None,
                }
            }
            Value::Module(module) => self.module(module),
            Value::Imported { module, name } => {
                if let Some(whole) = self.module(module)
                    && let Some(found) = self.member(&whole, name, depth)
                {
                    return Some(found);
                }
                self.module(&submodule_of(module, name))
            }
            Value::Def(_) => Some(Type::Def),
            Value::Class(_) => {
                let at = self
                    .lines
                    .partition_point(|l| l.start <= binding.offset)
                    .checked_sub(1)?;
                Some(Type::Class(Class::User(at)))
            }
            Value::Event => Some(Type::Instance(Class::Api("Event".to_string()))),
            Value::Unknown => None,
        }
    }

    /// The module or package of the project that an import names, with its dots if it is relative.
    pub fn find_module(&self, name: &str) -> Option<Found> {
        let rest = name.trim_start_matches('.');
        let level = name.len() - rest.len();
        if level == 0 {
            return project::find(&self.roots, name);
        }
        let folder = std::path::absolute(self.folder.as_ref()?).ok()?;
        let base = folder.ancestors().nth(level - 1)?;
        if rest.is_empty() {
            return Some(Found {
                file: base.join("__init__.tern"),
                package: Some(base.to_path_buf()),
            });
        }
        project::find(&[base.to_path_buf()], rest)
    }

    pub fn module(&self, name: &str) -> Option<Type> {
        if name == "te" || name.starts_with("te.") {
            return api().owner(name).map(|_| Type::Module(name.to_string()));
        }
        let first = name.split('.').next().unwrap_or(name);
        // A file of the project takes the name of a module of the library, but not of a built-in one.
        if !BUILT_IN.contains(&first)
            && let Some(found) = self.find_module(name)
        {
            return Some(Type::File(found.file));
        }
        tern_lang::stdlib_modules()
            .any(|m| m == first)
            .then(|| Type::Std(name.to_string()))
    }

    /// A name of a module of the project: one that it binds, or a module of the package it is.
    fn file_member(&self, path: &Path, name: &str, depth: u8) -> Option<Type> {
        let loaded = Loaded::read(path);
        if let Some(loaded) = &loaded
            && let Some(binding) = loaded
                .symbols
                .bindings
                .iter()
                .find(|b| b.scope.is_empty() && b.target == name)
        {
            let found = loaded.symbols.value_of(binding, depth + 1)?;
            return Some(loaded.carried(found));
        }
        if !path.ends_with("__init__.tern") {
            return None;
        }
        let package = path.parent()?.to_path_buf();
        project::find(&[package], name).map(|found| Type::File(found.file))
    }

    /// The base of a class of the file.
    pub fn base_of(&self, class: usize, depth: u8) -> Option<Class> {
        let binding = self.bindings.iter().find(|b| {
            matches!(b.value, Value::Class(_))
                && b.scope == self.scopes[class]
                && self.lines[class].start <= b.offset
        })?;
        let Value::Class(Some(base)) = &binding.value else {
            return None;
        };
        match self.written(base, binding, depth)? {
            Type::Class(found) => Some(found),
            _ => None,
        }
    }

    /// What the body and the methods of a class of the file give its objects.
    pub fn class_bindings(&self, class: usize) -> impl Iterator<Item = &Binding> {
        self.bindings.iter().filter(move |b| {
            let inside = b.scope.iter().position(|&line| line == class);
            inside.is_some_and(|at| {
                // In the body, a method or attribute; in a method, `self.name`.
                (at + 1 == b.scope.len() && !b.target.starts_with("self."))
                    || (at + 2 == b.scope.len() && b.target.starts_with("self."))
            })
        })
    }

    /// The binding of an attribute in a class of the project or in those it derives from, and the
    /// file it is in when that is not this one.
    pub fn class_member(
        &self,
        class: &Class,
        name: &str,
        depth: u8,
    ) -> Option<(Option<Rc<Loaded>>, Binding)> {
        if depth > DEPTH {
            return None;
        }
        match class {
            Class::Api(_) => None,
            Class::User(line) => {
                let own = self
                    .class_bindings(*line)
                    .find(|b| b.target.strip_prefix("self.").unwrap_or(&b.target) == name);
                match own {
                    Some(found) => Some((None, found.clone())),
                    None => self.class_member(&self.base_of(*line, depth)?, name, depth + 1),
                }
            }
            Class::Other(loaded, line) => {
                let (file, binding) =
                    loaded
                        .symbols
                        .class_member(&Class::User(*line), name, depth + 1)?;
                Some((file.or_else(|| Some(loaded.clone())), binding))
            }
        }
    }

    /// The class of `te` that a class is or derives from.
    pub fn api_base(&self, class: &Class) -> Option<String> {
        self.api_base_within(class, 0)
    }

    fn api_base_within(&self, class: &Class, depth: u8) -> Option<String> {
        if depth > DEPTH {
            return None;
        }
        match class {
            Class::Api(name) => Some(name.clone()),
            Class::User(line) => self.api_base_within(&self.base_of(*line, depth)?, depth + 1),
            Class::Other(loaded, line) => loaded
                .symbols
                .api_base_within(&Class::User(*line), depth + 1),
        }
    }

    pub fn member(&self, of: &Type, name: &str, depth: u8) -> Option<Type> {
        match of {
            Type::Module(owner) => entry_type(api().member(owner, name)?),
            Type::Class(Class::Api(class)) | Type::Instance(Class::Api(class)) => {
                entry_type(api().member(class, name)?)
            }
            Type::Class(class) | Type::Instance(class) => {
                if let Some((file, binding)) = self.class_member(class, name, depth) {
                    return match file {
                        None => self.value_of(&binding, depth + 1),
                        Some(file) => {
                            let found = file.symbols.value_of(&binding, depth + 1)?;
                            Some(file.carried(found))
                        }
                    };
                }
                let base = self.api_base(class)?;
                entry_type(api().member(&base, name)?)
            }
            Type::File(path) => self.file_member(path, name, depth),
            Type::Std(module) => {
                (module == "os" && name == "path").then(|| Type::Std("os.path".to_string()))
            }
            Type::Function(_) | Type::Def | Type::Builtin(_) => None,
        }
    }
}

fn entry_type(entry: &'static Entry) -> Option<Type> {
    match entry.kind {
        EntryKind::Module => Some(Type::Module(entry.name.clone())),
        EntryKind::Class => Some(Type::Class(Class::Api(entry.name.clone()))),
        EntryKind::Function => Some(Type::Function(entry)),
        EntryKind::Value => {
            let class = api().class_of(entry.result.as_deref()?)?;
            Some(Type::Instance(Class::Api(class)))
        }
    }
}

fn call(of: &Type) -> Option<Type> {
    match of {
        Type::Function(entry) => {
            let class = api().class_of(entry.result.as_deref()?)?;
            Some(Type::Instance(Class::Api(class)))
        }
        Type::Class(class) => Some(Type::Instance(class.clone())),
        // `list(x)` gives a list.
        Type::Builtin(name) => Some(Type::Builtin(name)),
        _ => None,
    }
}
