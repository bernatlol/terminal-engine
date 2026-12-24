//! Hover and go to definition, from the same reading of the text as completion.

use std::path::{Path, PathBuf};

use crate::api::{Entry, api};
use crate::scan::{Segment, blank, chain_before, is_word};
use crate::symbols::{Binding, Class, Symbols, Type, Value, submodule_of};
use crate::text::LineIndex;

/// What a name is, in Markdown, and the bytes of the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    pub markdown: String,
    pub start: usize,
    pub end: usize,
}

/// Where a name is defined: in this file or in another one of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    pub file: Option<PathBuf>,
    /// The text of that file, to turn the bytes into a position.
    pub text: Option<String>,
    pub start: usize,
    pub end: usize,
}

/// The name at a position and the chain that leads to it.
struct At<'a> {
    chain: Vec<Segment<'a>>,
    start: usize,
    end: usize,
}

/// `None` also inside strings and comments, which the blanked text does not have.
fn name_at<'a>(source: &str, blanked: &'a str, line: usize, column: usize) -> Option<At<'a>> {
    let offset = LineIndex::new(source).offset(source, line, column);
    let start = blanked[..offset].trim_end_matches(is_word).len();
    let rest = &blanked[offset..];
    let end = offset + rest.len() - rest.trim_start_matches(is_word).len();
    if start == end || blanked[start..].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let (chain, _) = chain_before(&blanked[..end])?;
    Some(At { chain, start, end })
}

/// The text of a string literal that starts the body of what `line` opens.
fn docstring(source: &str, symbols: &Symbols, line: usize) -> Option<String> {
    let header = &symbols.lines[line];
    let body = symbols.lines.get(line + 1)?;
    if body.indent <= header.indent {
        return None;
    }
    let text = source.get(body.start..)?.trim_start_matches(['r', 'R']);
    let quote = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|q| text.starts_with(q))?;
    let inside = &text[quote.len()..];
    let inside = &inside[..inside.find(quote)?];
    let lines: Vec<&str> = inside.trim().lines().map(str::trim).collect();
    Some(lines.join("\n"))
}

fn code(declaration: &str, doc: &str) -> String {
    let mut out = format!("```tern\n{declaration}\n```");
    if !doc.is_empty() {
        out.push('\n');
        out.push_str(doc);
    }
    out
}

fn describe_entry(entry: &Entry) -> String {
    code(&entry.declaration(), &entry.doc)
}

/// The line of a binding's `def` or `class`.
fn line_of(symbols: &Symbols, binding: &Binding) -> Option<usize> {
    symbols
        .lines
        .partition_point(|l| l.start <= binding.offset)
        .checked_sub(1)
}

fn describe_binding(source: &str, symbols: &Symbols, binding: &Binding) -> Option<String> {
    let name = &binding.target;
    let doc_of = || {
        line_of(symbols, binding)
            .and_then(|line| docstring(source, symbols, line))
            .unwrap_or_default()
    };
    Some(match &binding.value {
        Value::Def(params) => code(&format!("def {name}({params})"), &doc_of()),
        Value::Class(Some(base)) => code(&format!("class {name}({base})"), &doc_of()),
        Value::Class(None) => code(&format!("class {name}"), &doc_of()),
        _ => match symbols.value_of(binding, 0)? {
            Type::Module(owner) => describe_entry(api().owner(&owner)?),
            Type::Class(Class::Api(class)) => describe_entry(api().owner(&class)?),
            Type::Instance(Class::Api(class)) => {
                let entry = api().owner(&class)?;
                code(&format!("{name}: {class}"), &entry.doc)
            }
            Type::Function(entry) => describe_entry(entry),
            _ => return None,
        },
    })
}

/// The binding of a name at a position: that which starts there, or the one it reads.
fn binding_at<'a>(symbols: &'a Symbols, at: &At, name: &str) -> Option<&'a Binding> {
    let scope = symbols.scope_at(at.start, None);
    symbols
        .bindings
        .iter()
        .find(|b| b.offset == at.start && b.target == name)
        .or_else(|| symbols.lookup(name, &scope, at.start))
}

fn top_level<'a>(symbols: &'a Symbols, name: &str) -> Option<&'a Binding> {
    symbols
        .bindings
        .iter()
        .find(|b| b.scope.is_empty() && b.target == name)
}

/// What a name that was imported from a module of the project is there.
fn describe_imported(symbols: &Symbols, binding: &Binding) -> Option<String> {
    let Value::Imported { module, name } = &binding.value else {
        return None;
    };
    let found = symbols.find_module(module)?;
    let text = std::fs::read_to_string(&found.file).ok()?;
    let other = Symbols::new(&text, found.file.parent());
    describe_binding(&text, &other, top_level(&other, name)?)
}

/// What the name at a position is (line from 0, column in UTF-16 units).
pub fn hover(source: &str, line: usize, column: usize, folder: Option<&Path>) -> Option<Hover> {
    let blanked = blank(source);
    let at = name_at(source, &blanked, line, column)?;
    let symbols = Symbols::new(source, folder);
    let (last, before) = at.chain.split_last()?;
    let markdown = if before.is_empty() {
        match binding_at(&symbols, &at, last.name) {
            Some(binding) => describe_imported(&symbols, binding)
                .or_else(|| describe_binding(source, &symbols, binding))?,
            None if last.name == "te" => describe_entry(api().owner("te")?),
            None => return None,
        }
    } else {
        let scope = symbols.scope_at(at.start, None);
        let class_member = |class: &Class| {
            match symbols.class_member(class, last.name, 0) {
                Some((None, binding)) => describe_binding(source, &symbols, &binding),
                Some((Some(file), binding)) => {
                    describe_binding(&file.source, &file.symbols, &binding)
                }
                None => {
                    let base = symbols.api_base(class)?;
                    api().member(&base, last.name).map(describe_entry)
                }
            }
        };
        match symbols.resolve(before, &scope, at.start)? {
            Type::Module(owner) => describe_entry(api().member(&owner, last.name)?),
            Type::Class(Class::Api(class)) | Type::Instance(Class::Api(class)) => {
                describe_entry(api().member(&class, last.name)?)
            }
            Type::Class(class) | Type::Instance(class) => class_member(&class)?,
            Type::File(path) => {
                let text = std::fs::read_to_string(&path).ok()?;
                let other = Symbols::new(&text, path.parent());
                describe_binding(&text, &other, top_level(&other, last.name)?)?
            }
            Type::Function(_) | Type::Def | Type::Std(_) | Type::Builtin(_) => return None,
        }
    };
    Some(Hover {
        markdown,
        start: at.start,
        end: at.end,
    })
}

fn here(binding: &Binding) -> Definition {
    let name = binding.target.rsplit('.').next().unwrap_or(&binding.target);
    let start = binding.offset + binding.target.len() - name.len();
    Definition {
        file: None,
        text: None,
        start,
        end: start + name.len(),
    }
}

/// A name in another file, or its start when it is not there.
fn elsewhere(file: PathBuf, name: Option<&str>) -> Option<Definition> {
    let text = std::fs::read_to_string(&file).ok()?;
    let symbols = Symbols::new(&text, file.parent());
    let found = name.and_then(|name| top_level(&symbols, name));
    let (start, end) = found.map_or((0, 0), |b| (b.offset, b.offset + b.target.len()));
    Some(Definition {
        file: Some(file),
        text: Some(text),
        start,
        end,
    })
}

/// Where the name at a position is defined, when that is a file of the project.
pub fn definition(
    source: &str,
    line: usize,
    column: usize,
    folder: Option<&Path>,
) -> Option<Definition> {
    let blanked = blank(source);
    let at = name_at(source, &blanked, line, column)?;
    let symbols = Symbols::new(source, folder);
    let (last, before) = at.chain.split_last()?;
    if before.is_empty() {
        let binding = binding_at(&symbols, &at, last.name)?;
        return match &binding.value {
            Value::Module(module) => match symbols.find_module(module) {
                Some(found) => elsewhere(found.file, None),
                None => Some(here(binding)),
            },
            Value::Imported { module, name } => {
                // What the module binds, and else the module of the package with that name.
                let whole = symbols.find_module(module);
                let bound = whole
                    .as_ref()
                    .and_then(|found| elsewhere(found.file.clone(), Some(name)));
                if let Some(found) = bound.as_ref().filter(|d| d.end > d.start) {
                    Some(found.clone())
                } else if let Some(found) = symbols.find_module(&submodule_of(module, name)) {
                    elsewhere(found.file, None)
                } else {
                    bound.or_else(|| Some(here(binding)))
                }
            }
            _ => Some(here(binding)),
        };
    }
    let scope = symbols.scope_at(at.start, None);
    match symbols.resolve(before, &scope, at.start)? {
        Type::Class(class) | Type::Instance(class) => {
            let (file, binding) = symbols.class_member(&class, last.name, 0)?;
            Some(match file {
                None => here(&binding),
                Some(file) => Definition {
                    file: Some(file.path.clone()),
                    text: Some(file.source.clone()),
                    ..here(&binding)
                },
            })
        }
        Type::File(path) => elsewhere(path, Some(last.name)),
        _ => None,
    }
}
