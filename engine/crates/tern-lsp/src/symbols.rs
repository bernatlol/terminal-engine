//! What the names of a file stand for, as far as the text says it: enough to complete, explain and
//! find the members of the things of `te`, of the classes of the file and of the modules of the
//! project. It does not follow what only running the program would tell.

use std::path::{Path, PathBuf};

use crate::api::{Entry, EntryKind, api};
use crate::project;
use crate::scan::{Logical, Segment, blank, logical_lines, top_level, whole_chain};

/// How far a name is followed through other names.
const DEPTH: u8 = 8;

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

#[derive(Debug)]
pub(crate) struct Binding {
    /// `name`, or `self.name`.
    pub target: String,
    pub value: Value,
    /// Where the name itself is.
    pub offset: usize,
    /// The functions and classes around it, as positions in the logical lines, the outermost first.
    pub scope: Vec<usize>,
}

/// A class of `te` or of the file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Class {
    Api(String),
    /// The position of its `class` line.
    User(usize),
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
}

pub(crate) struct Symbols {
    pub lines: Vec<Logical>,
    pub bindings: Vec<Binding>,
    /// The scope of each logical line.
    scopes: Vec<Vec<usize>>,
    /// Where the modules of the project are looked for.
    roots: Vec<PathBuf>,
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
        let mut found = if first.name == "self"
            && let Some(class) = self.class_around(scope)
        {
            Type::Instance(Class::User(class))
        } else if let Some(binding) = self.lookup(first.name, scope, offset) {
            self.value_of(binding, depth)?
        } else if first.name == "te" {
            // Also before the import is written.
            Type::Module("te".to_string())
        } else {
            return None;
        };
        if first.called {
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
        let chain = whole_chain(text)?;
        // `x = x.next` looks for an earlier `x`.
        self.follow(&chain, &binding.scope, binding.offset, depth + 1)
    }

    pub fn value_of(&self, binding: &Binding, depth: u8) -> Option<Type> {
        match &binding.value {
            Value::Assigned(text) => self.written(text, binding, depth),
            Value::Annotated(text) => match self.written(text, binding, depth)? {
                Type::Class(class) => Some(Type::Instance(class)),
                _ => None,
            },
            Value::Module(module) => self.module(module),
            Value::Imported { module, name } => {
                if let Some(whole) = self.module(module)
                    && let Some(found) = self.member(&whole, name, depth)
                {
                    return Some(found);
                }
                self.module(&format!("{module}.{name}"))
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

    pub fn module(&self, name: &str) -> Option<Type> {
        if name == "te" || name.starts_with("te.") {
            return api().owner(name).map(|_| Type::Module(name.to_string()));
        }
        project::find(&self.roots, name).map(|found| Type::File(found.file))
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

    /// The binding of an attribute in a class of the file or in those of the file it derives from.
    pub fn class_member(&self, class: usize, name: &str, depth: u8) -> Option<&Binding> {
        let own = self
            .class_bindings(class)
            .find(|b| b.target.strip_prefix("self.").unwrap_or(&b.target) == name);
        match own {
            Some(found) => Some(found),
            None => match self.base_of(class, depth)? {
                Class::User(base) if depth < DEPTH => self.class_member(base, name, depth + 1),
                _ => None,
            },
        }
    }

    /// The class of `te` that a class is or derives from.
    pub fn api_base(&self, class: &Class) -> Option<String> {
        let mut class = class.clone();
        for depth in 0..DEPTH {
            match class {
                Class::Api(name) => return Some(name),
                Class::User(line) => class = self.base_of(line, depth)?,
            }
        }
        None
    }

    pub fn member(&self, of: &Type, name: &str, depth: u8) -> Option<Type> {
        match of {
            Type::Module(owner) => entry_type(api().member(owner, name)?),
            Type::Class(Class::Api(class)) | Type::Instance(Class::Api(class)) => {
                entry_type(api().member(class, name)?)
            }
            Type::Class(Class::User(line)) | Type::Instance(Class::User(line)) => {
                if let Some(binding) = self.class_member(*line, name, depth) {
                    return self.value_of(binding, depth + 1);
                }
                let base = self.api_base(&Class::User(*line))?;
                entry_type(api().member(&base, name)?)
            }
            Type::File(_) | Type::Function(_) | Type::Def => None,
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
        _ => None,
    }
}
