//! Completion. After a dot come the members of what is before it, when the text says what that is:
//! `te` and its parts, objects of the classes of `te`, of the file and the modules of the project.
//! Elsewhere the words of the file, the built-ins and the keywords.
//!
//! It works on the text and not on the tree, because a file being typed rarely parses.

use std::collections::BTreeSet;
use std::path::Path;

use crate::api::{Entry, EntryKind, api};
use crate::names::BUILTINS;
use crate::project;
use crate::runtime;
use crate::scan::{blank, chain_before, is_word};
use crate::symbols::{Class, Symbols, Type, Value};
use crate::text::LineIndex;

/// What a completion is, which decides its icon in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Function,
    Method,
    Class,
    Module,
    Property,
    Constant,
    Variable,
    Keyword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub kind: CompletionKind,
    /// How it is declared, for the names of `te`.
    pub detail: Option<String>,
    pub documentation: Option<String>,
}

impl Completion {
    fn new(label: &str, kind: CompletionKind) -> Completion {
        Completion {
            label: label.to_string(),
            kind,
            detail: None,
            documentation: None,
        }
    }
}

const KEYWORDS: &str = "False None True and as assert async await break class continue def del \
    elif else except finally for from global if import in is lambda nonlocal not or pass raise \
    return try while with yield";

/// Whether the end of `text` is inside a comment or a string. It reads from the start of the file,
/// because a docstring spans many lines.
fn in_comment_or_string(text: &str) -> bool {
    /// The string being read.
    struct Open {
        quote: char,
        triple: bool,
        formatted: bool,
        braces: u32,
    }
    let mut string: Option<Open> = None;
    let mut comment = false;
    let mut escaped = false;
    let mut previous = [' ', ' '];
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let is_triple = |quote| {
            let mut ahead = chars.clone();
            ahead.next() == Some(quote) && ahead.next() == Some(quote)
        };
        if comment {
            comment = !matches!(c, '\n' | '\r');
        } else if let Some(open) = &mut string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if open.formatted && c == '{' {
                open.braces += 1;
            } else if open.formatted && c == '}' {
                open.braces = open.braces.saturating_sub(1);
            } else if c == open.quote && open.braces == 0 && (!open.triple || is_triple(c)) {
                if open.triple {
                    chars.nth(1);
                }
                string = None;
            } else if !open.triple && matches!(c, '\n' | '\r') {
                // Left unterminated: the next line is code again.
                string = None;
            }
        } else if c == '#' {
            comment = true;
        } else if c == '"' || c == '\'' {
            let triple = is_triple(c);
            if triple {
                chars.nth(1);
            }
            let formatted = previous.iter().any(|p| matches!(p, 'f' | 'F'));
            string = Some(Open {
                quote: c,
                triple,
                formatted,
                braces: 0,
            });
        }
        previous = [previous[1], c];
    }
    // Inside the braces of an f-string it is code again.
    comment || string.is_some_and(|open| open.braces == 0)
}

/// The lines of the source without comments, with each import that goes on in parentheses or after
/// a backslash joined into one.
fn statements(source: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    // Whether the last statement is an import that is not finished.
    let mut open = false;
    for line in source.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        // Anything but a list of names ends it, so that an unclosed `(` does not take the rest.
        let goes_on = open
            && !line.starts_with("from ")
            && !line.starts_with("import ")
            && line
                .chars()
                .all(|c| is_word(c) || c.is_whitespace() || "(),\\".contains(c));
        let text = line.strip_suffix('\\').unwrap_or(line);
        match found.last_mut() {
            Some(last) if goes_on => {
                last.push(' ');
                last.push_str(text);
            }
            _ => found.push(text.to_string()),
        }
        let whole = found.last().map_or("", String::as_str);
        let import = whole.starts_with("from ") || whole.starts_with("import ");
        open = import && (line.ends_with('\\') || (whole.contains('(') && !whole.contains(')')));
    }
    found
}

fn of_entry(entry: &Entry) -> Completion {
    let kind = match entry.kind {
        EntryKind::Module => CompletionKind::Module,
        EntryKind::Class => CompletionKind::Class,
        EntryKind::Function
            if api()
                .owner(&entry.owner)
                .is_some_and(|o| o.kind == EntryKind::Class) =>
        {
            CompletionKind::Method
        }
        EntryKind::Function => CompletionKind::Function,
        EntryKind::Value if !entry.member.chars().any(char::is_lowercase) => {
            CompletionKind::Constant
        }
        EntryKind::Value => CompletionKind::Property,
    };
    Completion {
        label: entry.member.clone(),
        kind,
        detail: Some(entry.declaration()),
        documentation: Some(entry.doc.clone()),
    }
}

fn te_members(owner: &str, is_static: Option<bool>) -> Vec<Completion> {
    api()
        .members(owner)
        .into_iter()
        .filter(|e| is_static.is_none_or(|wanted| e.is_static == wanted))
        .map(of_entry)
        .collect()
}

fn kind_of(value: &Value) -> CompletionKind {
    match value {
        Value::Def(_) => CompletionKind::Function,
        Value::Class(_) => CompletionKind::Class,
        Value::Module(_) => CompletionKind::Module,
        _ => CompletionKind::Variable,
    }
}

/// The names that a file of the project defines at its top level.
fn file_members(path: &Path) -> Vec<Completion> {
    let Ok(source) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let symbols = Symbols::new(&source, path.parent());
    let mut seen = BTreeSet::new();
    symbols
        .bindings
        .iter()
        .filter(|b| b.scope.is_empty() && !b.target.contains('.'))
        .filter(|b| seen.insert(b.target.as_str()))
        .map(|b| Completion::new(&b.target, kind_of(&b.value)))
        .collect()
}

/// What can follow a dot after something of this type.
fn members_of(symbols: &Symbols, of: &Type) -> Vec<Completion> {
    match of {
        Type::Module(owner) => te_members(owner, None),
        Type::Class(Class::Api(class)) => te_members(class, Some(true)),
        Type::Instance(Class::Api(class)) => te_members(class, Some(false)),
        Type::Class(class) | Type::Instance(class) => {
            let mut found = Vec::new();
            class_members(symbols, class, &mut found, 0);
            found
        }
        Type::File(path) => file_members(path),
        Type::Std(module) => runtime::members(module)
            .iter()
            .map(|name| Completion::new(name, CompletionKind::Property))
            .collect(),
        Type::Builtin(name) => methods(name),
        Type::Function(_) | Type::Def => Vec::new(),
    }
}

fn methods(of: &str) -> Vec<Completion> {
    runtime::members(of)
        .iter()
        .map(|name| Completion::new(name, CompletionKind::Method))
        .collect()
}

/// What an object of a class of the project has: what the class and those it derives from give it.
fn class_members(symbols: &Symbols, class: &Class, found: &mut Vec<Completion>, depth: u8) {
    if depth > 8 {
        return;
    }
    let mut add = |new: Completion| {
        if !found.iter().any(|c| c.label == new.label) {
            found.push(new);
        }
    };
    match class {
        Class::Api(name) => te_members(name, Some(false)).into_iter().for_each(add),
        Class::User(line) => {
            for binding in symbols.class_bindings(*line) {
                let name = binding
                    .target
                    .strip_prefix("self.")
                    .unwrap_or(&binding.target);
                let kind = match binding.value {
                    Value::Def(_) => CompletionKind::Method,
                    _ => CompletionKind::Property,
                };
                add(Completion::new(name, kind));
            }
            if let Some(base) = symbols.base_of(*line, 0) {
                class_members(symbols, &base, found, depth + 1);
            }
        }
        Class::Other(file, line) => {
            class_members(&file.symbols, &Class::User(*line), found, depth + 1);
        }
    }
}

/// The modules that `import` can name.
fn modules(folder: Option<&Path>) -> Vec<Completion> {
    let mut names: BTreeSet<String> = tern_lang::stdlib_modules().map(str::to_string).collect();
    names.insert("te".to_string());
    for root in folder.map(project::near).unwrap_or_default() {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let module = path.extension().is_some_and(|e| e == "tern")
                || path.join("__init__.tern").is_file();
            if module
                && let Some(name) = path.file_stem().and_then(|s| s.to_str())
                && name != "__init__"
                && !name.contains('.')
            {
                names.insert(name.to_string());
            }
        }
    }
    names
        .iter()
        .map(|name| Completion::new(name, CompletionKind::Module))
        .collect()
}

/// The source with the line of the cursor blanked: a line half typed must not change what the rest
/// of the file means.
fn without_line(source: &str, start: usize) -> String {
    let end = source[start..]
        .find(['\n', '\r'])
        .map_or(source.len(), |at| start + at);
    format!(
        "{}{}{}",
        &source[..start],
        " ".repeat(end - start),
        &source[end..]
    )
}

/// What can be written at a position (line from 0, column in UTF-16 units).
pub fn complete(source: &str, line: usize, column: usize) -> Vec<Completion> {
    complete_in(source, line, column, None)
}

/// The same for a file of this folder, whose modules it then knows.
pub fn complete_in(
    source: &str,
    line: usize,
    column: usize,
    folder: Option<&Path>,
) -> Vec<Completion> {
    let index = LineIndex::new(source);
    let end = index.offset(source, line, column);
    let start = source[..end].rfind(['\n', '\r']).map_or(0, |i| i + 1);
    let before = &source[start..end];
    if in_comment_or_string(&source[..end]) {
        return Vec::new();
    }
    let partial = before.trim_end_matches(is_word);
    let symbols = || Symbols::new(&without_line(source, start), folder);
    // The statement the cursor is in: an import may have begun some lines above.
    if let Some(statement) = statements(&source[..end]).last() {
        // The blank after `import` was trimmed with the line.
        let spaced = format!("{statement} ");
        if let Some((module, _)) = spaced
            .strip_prefix("from ")
            .and_then(|rest| rest.split_once(" import "))
        {
            let symbols = symbols();
            return match symbols.module(module.trim()) {
                Some(found) => members_of(&symbols, &found),
                None => Vec::new(),
            };
        }
        let naming = spaced
            .strip_prefix("import ")
            .or_else(|| spaced.strip_prefix("from "));
        if naming.is_some_and(|rest| !rest.trim_end().contains([' ', '.'])) {
            return modules(folder);
        }
    }
    let typed = &before[partial.len()..];
    if partial.trim_end().ends_with('.') {
        let blanked = blank(&source[..start + partial.trim_end().len()]);
        let before_dot = blanked[..blanked.len() - 1].trim_end();
        // After the quote of a string.
        if before_dot.ends_with(['"', '\'']) {
            return methods("str");
        }
        let Some((chain, _)) = chain_before(before_dot) else {
            return Vec::new();
        };
        let symbols = symbols();
        let indent = before.len() - before.trim_start().len();
        let scope = symbols.scope_at(start, Some(indent));
        return match symbols.resolve(&chain, &scope, end) {
            Some(found) => members_of(&symbols, &found),
            None => Vec::new(),
        };
    }
    if typed.starts_with(|c: char| c.is_ascii_digit()) {
        return Vec::new();
    }
    let mut words: BTreeSet<&str> = source.split(|c| !is_word(c)).collect();
    // The word being typed is not a suggestion unless it is also somewhere else.
    if !typed.is_empty()
        && source
            .split(|c| !is_word(c))
            .filter(|w| *w == typed)
            .count()
            == 1
    {
        words.remove(typed);
    }
    let keywords: BTreeSet<&str> = KEYWORDS.split_whitespace().collect();
    let builtins = BUILTINS.iter().copied().filter(|n| !n.starts_with("__"));
    words.extend(builtins);
    words
        .into_iter()
        .filter(|w| !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()))
        .filter(|w| !keywords.contains(w))
        .map(|w| {
            let kind = if BUILTINS.contains(&w) {
                CompletionKind::Function
            } else {
                CompletionKind::Variable
            };
            Completion::new(w, kind)
        })
        .chain(
            keywords
                .iter()
                .map(|w| Completion::new(w, CompletionKind::Keyword)),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(source: &str) -> Vec<String> {
        let line = source.matches('\n').count();
        let column = source.rsplit('\n').next().unwrap_or_default().len();
        complete(source, line, column)
            .into_iter()
            .map(|c| c.label)
            .collect()
    }

    #[test]
    fn imports_over_several_lines_give_their_names() {
        for import in [
            "from te import (\n    ui,\n    screen,  # why\n)\n",
            "from te import (ui,\n    screen)\n",
            "from te import ui, \\\n    screen\n",
            "from te import (\r\n    screen as screen,\r\n)\r\n",
        ] {
            let found = labels(&format!("{import}screen."));
            assert!(
                found.contains(&"width".to_string()),
                "{import:?}: {found:?}"
            );
        }
        // Inside the parentheses the names of the module are offered.
        let inside = labels("from te import (\n    ui,\n    sc");
        assert!(inside.contains(&"screen".to_string()), "{inside:?}");
        assert!(!inside.contains(&"def".to_string()), "{inside:?}");
        // A parenthesis left open does not swallow what follows.
        let found = labels("from te import (\n    ui,\nx.y = 1\nfrom te import mouse\nmouse.");
        assert!(found.contains(&"wheel".to_string()), "{found:?}");
        let after = labels("from te import (\n    ui,\nx = ");
        assert!(after.contains(&"def".to_string()), "{after:?}");
    }

    /// Classes of values that scripts get but cannot name.
    const UNNAMED: &[&str] = &["Event", "Gamepad", "TimerHandle", "Widget", "Tween", "Bus"];

    #[test]
    fn every_api_name_is_in_the_api_document() {
        let document = include_str!("../../../../docs/API.md");
        let words: BTreeSet<&str> = document.split(|c| !is_word(c)).collect();
        for entry in api().entries() {
            // The names that only tell apart what the engine makes are not those of scripts.
            let name = entry.name.as_str();
            for part in name.split('.') {
                assert!(
                    words.contains(part) || UNNAMED.contains(&part),
                    "{name}: {part} is not in docs/API.md"
                );
            }
        }
    }

    #[test]
    fn every_builtin_of_the_language_document_is_known() {
        let document = include_str!("../../../../docs/LANGUAGE.md");
        let list = document
            .split("## 7. Built-in functions")
            .nth(1)
            .and_then(|rest| rest.split('`').nth(1))
            .expect("the list in §7");
        assert!(list.split_whitespace().count() > 40);
        for name in list.split_whitespace() {
            assert!(BUILTINS.contains(&name), "{name} is missing");
        }
    }
}
