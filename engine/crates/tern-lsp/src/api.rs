//! The module `te` as data: `reference.txt` read once. It is what `tern doc`, completion, hover and
//! the check of `te.` names are made from.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::OnceLock;

const REFERENCE: &str = include_str!("reference.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Module,
    Class,
    Function,
    Value,
}

/// One name of the module.
#[derive(Debug)]
pub struct Entry {
    pub kind: EntryKind,
    /// The full name of what a script reaches from `te` (`te.ui.Button`), or `Owner.member` for what
    /// objects have, or the name of a class only the engine makes.
    pub name: String,
    /// The module or class it belongs to; empty for the classes without a public name.
    pub owner: String,
    /// The last part of the name.
    pub member: String,
    /// What is between the parentheses, for what can be called.
    pub params: Option<String>,
    /// The class a class derives from.
    pub base: Option<String>,
    /// The type of its value or of what a call gives.
    pub result: Option<String>,
    /// Called on the class and not on its objects.
    pub is_static: bool,
    pub doc: String,
    pub section: &'static str,
}

impl Entry {
    /// The line that declares it: `te.line(x0, y0, ...)`, `class te.Sprite(image=None)`.
    pub fn declaration(&self) -> String {
        let mut out = String::new();
        match self.kind {
            EntryKind::Module => out.push_str("module "),
            EntryKind::Class => out.push_str("class "),
            EntryKind::Function | EntryKind::Value => {}
        }
        out.push_str(&self.name);
        if let Some(params) = &self.params {
            let _ = write!(out, "({params})");
        }
        if let Some(result) = &self.result {
            let _ = write!(out, " -> {result}");
        }
        out
    }

    /// Whether it says that it is not built.
    pub fn is_planned(&self) -> bool {
        self.doc.starts_with("Not built yet") || self.doc.contains(". Not built yet")
    }
}

/// All the entries, in the order of the reference.
pub struct Api {
    entries: Vec<Entry>,
    /// Modules, objects and classes by their full name.
    owners: HashMap<String, usize>,
    members: HashMap<String, Vec<usize>>,
}

/// The reference.
pub fn api() -> &'static Api {
    static API: OnceLock<Api> = OnceLock::new();
    API.get_or_init(|| parse(REFERENCE))
}

/// Splits `name(params)` and the rest, minding parentheses inside the parameters.
fn declaration(text: &str) -> (&str, Option<&str>, &str) {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let Some(inside) = rest.strip_prefix('(') else {
        return (name, None, rest);
    };
    let mut depth = 0;
    for (at, c) in inside.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return (name, Some(&inside[..at]), &inside[at + 1..]),
            ')' => depth -= 1,
            _ => {}
        }
    }
    (name, Some(inside), "")
}

fn parse(text: &'static str) -> Api {
    let mut entries: Vec<Entry> = Vec::new();
    let mut section = "";
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(title) = line.strip_prefix("section ") {
            section = title;
            continue;
        }
        let Some((head, doc)) = line.split_once(" :: ") else {
            continue;
        };
        let (mut kind, mut is_static) = (None, false);
        let head = if let Some(rest) = head.strip_prefix("module ") {
            kind = Some(EntryKind::Module);
            rest
        } else if let Some(rest) = head.strip_prefix("class ") {
            kind = Some(EntryKind::Class);
            rest
        } else if let Some(rest) = head.strip_prefix("static ") {
            is_static = true;
            rest
        } else {
            head
        };
        let (name, params, rest) = declaration(head);
        let base = rest.trim().strip_prefix("< ").map(str::to_string);
        let result = rest.trim().strip_prefix("-> ").map(str::to_string);
        let kind = kind.unwrap_or(if params.is_some() {
            EntryKind::Function
        } else {
            EntryKind::Value
        });
        let member = name.rsplit('.').next().unwrap_or(name);
        entries.push(Entry {
            kind,
            name: name.to_string(),
            owner: String::new(),
            member: member.to_string(),
            params: params.map(str::to_string),
            base,
            result,
            is_static,
            doc: doc.to_string(),
            section,
        });
    }

    let owners: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| matches!(e.kind, EntryKind::Module | EntryKind::Class))
        .map(|(i, e)| (e.name.clone(), i))
        .collect();
    let mut members: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, entry) in entries.iter_mut().enumerate() {
        let Some((prefix, _)) = entry.name.rsplit_once('.') else {
            continue;
        };
        entry.owner = if entry.name.starts_with("te.") {
            prefix.to_string()
        } else {
            resolve(&owners, prefix).unwrap_or_else(|| prefix.to_string())
        };
        members.entry(entry.owner.clone()).or_default().push(i);
    }
    Api {
        entries,
        owners,
        members,
    }
}

/// The full name of a class from a short one: `vec2` is `te.vec2`, `ui.Label` is `te.ui.Label`,
/// `ui.Widget` is `Widget`.
fn resolve(owners: &HashMap<String, usize>, short: &str) -> Option<String> {
    let in_te = format!("te.{short}");
    let last = short.rsplit('.').next().unwrap_or(short);
    [in_te.as_str(), short, last]
        .into_iter()
        .find(|name| owners.contains_key(*name))
        .map(str::to_string)
}

impl Api {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The module or class with this full name.
    pub fn owner(&self, name: &str) -> Option<&Entry> {
        self.owners.get(name).map(|&i| &self.entries[i])
    }

    /// The full name of the class that a type of the reference names, if it is a class.
    pub fn class_of(&self, short: &str) -> Option<String> {
        let name = resolve(&self.owners, short)?;
        (self.owner(&name)?.kind == EntryKind::Class).then_some(name)
    }

    /// What is declared directly in a module or class.
    pub fn own_members<'a>(&'a self, owner: &str) -> impl Iterator<Item = &'a Entry> {
        self.members
            .get(owner)
            .into_iter()
            .flatten()
            .map(|&i| &self.entries[i])
    }

    /// A class and those it derives from, the nearest first.
    pub fn lineage(&self, class: &str) -> Vec<&Entry> {
        let mut found = Vec::new();
        let mut next = self.owner(class);
        while let Some(entry) = next {
            // A mistake in the reference must not loop.
            if found.len() > 8 {
                break;
            }
            found.push(entry);
            next = entry
                .base
                .as_deref()
                .and_then(|base| self.class_of(base))
                .and_then(|base| self.owner(&base));
        }
        found
    }

    /// The members of a module, or of the objects of a class with those of its bases. A name of a
    /// class hides the same name of its base.
    pub fn members<'a>(&'a self, owner: &str) -> Vec<&'a Entry> {
        let mut classes: Vec<&str> = self
            .lineage(owner)
            .iter()
            .map(|class| class.name.as_str())
            .collect();
        if classes.is_empty() {
            classes.push(owner);
        }
        let mut found: Vec<&Entry> = Vec::new();
        for class in classes {
            for entry in self.own_members(class) {
                if !found.iter().any(|e| e.member == entry.member) {
                    found.push(entry);
                }
            }
        }
        found
    }

    pub fn member<'a>(&'a self, owner: &str, name: &str) -> Option<&'a Entry> {
        self.members(owner).into_iter().find(|e| e.member == name)
    }

    /// The entries that a name asks for, as `tern doc` reads it: the full name, with or without
    /// `te.`, and else every entry whose last part it is. Capital letters only count to choose.
    pub fn find<'a>(&'a self, name: &str) -> Vec<&'a Entry> {
        let name = name.trim_end_matches("()");
        let with_te = format!("te.{name}");
        let suffix = format!(".{name}");
        type Rule<'r> = &'r dyn Fn(&Entry) -> bool;
        let rules: [Rule; 6] = [
            &|e| e.name == name,
            &|e| e.name == with_te,
            &|e| e.name.eq_ignore_ascii_case(name) || e.name.eq_ignore_ascii_case(&with_te),
            // `Button.on_click`.
            &|e| e.name.ends_with(&suffix),
            &|e| e.member == name,
            &|e| e.member.eq_ignore_ascii_case(name),
        ];
        for rule in rules {
            let found: Vec<&Entry> = self.entries.iter().filter(|e| rule(e)).collect();
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    /// Full names that hold a text, for "did you mean".
    pub fn like<'a>(&'a self, text: &str) -> Vec<&'a str> {
        let text = text.to_ascii_lowercase();
        self.entries
            .iter()
            .filter(|e| e.name.to_ascii_lowercase().contains(&text))
            .map(|e| e.name.as_str())
            .take(12)
            .collect()
    }
}

/// The reference as `tern doc` prints it: everything, or one module or class with what it has.
pub mod doc {
    use super::{Api, Entry, EntryKind, api};
    use std::fmt::Write;

    fn members_of<'a>(api: &'a Api, entry: &Entry) -> Vec<&'a Entry> {
        match entry.kind {
            EntryKind::Module | EntryKind::Class => api.own_members(&entry.name).collect(),
            EntryKind::Function | EntryKind::Value => Vec::new(),
        }
    }

    fn entry_text(out: &mut String, entry: &Entry, indent: &str) {
        let prefix = if entry.is_static { "static " } else { "" };
        let _ = writeln!(out, "{indent}{prefix}{}", entry.declaration());
        let _ = writeln!(out, "{indent}    {}", entry.doc);
    }

    /// What `tern doc NAME` prints, or `None` when nothing has that name.
    pub fn text(name: &str) -> Option<String> {
        let api = api();
        let found = api.find(name);
        if found.is_empty() {
            return None;
        }
        let mut out = String::new();
        for (i, entry) in found.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            entry_text(&mut out, entry, "");
            for member in members_of(api, entry) {
                entry_text(&mut out, member, "  ");
            }
            for base in api.lineage(&entry.name).iter().skip(1) {
                let names: Vec<&str> = api
                    .own_members(&base.name)
                    .map(|e| e.member.as_str())
                    .collect();
                let _ = writeln!(out, "  from {}: {}", base.name, names.join(", "));
            }
        }
        Some(out)
    }

    /// The names by section, what `tern doc` prints on its own.
    pub fn overview() -> String {
        let mut out = String::from(
            "The module te (import te). `tern doc NAME` explains a name, such as `tern doc ui.Button`;\n\
             `tern doc --markdown FILE` writes the whole reference.\n\
             `name=...` in a declaration: it may be left out, and there is no value to write for that.\n",
        );
        let mut section = "";
        let mut line = String::new();
        for entry in api().entries() {
            // What modules and classes have shows with them.
            let top = entry.owner == "te" || !entry.name.contains('.') || entry.owner == "te.ui";
            if !top || entry.name == "te" {
                continue;
            }
            if entry.section != section {
                section = entry.section;
                if !line.is_empty() {
                    let _ = writeln!(out, "{line}");
                    line.clear();
                }
                let _ = writeln!(out, "\n{section}");
            }
            if line.len() + entry.name.len() + 1 > 78 {
                let _ = writeln!(out, "{line}");
                line.clear();
            }
            line.push_str(if line.is_empty() { "  " } else { " " });
            line.push_str(&entry.name);
        }
        let _ = writeln!(out, "{line}");
        out
    }

    fn row(out: &mut String, entry: &Entry) {
        let cell = |text: &str| text.replace('|', "\\|");
        let prefix = if entry.is_static { "static " } else { "" };
        let _ = writeln!(
            out,
            "| `{prefix}{}` | {} |",
            cell(&entry.declaration()),
            cell(&entry.doc)
        );
    }

    /// The reference as Markdown: everything, or what a name asks for.
    pub fn markdown(name: Option<&str>) -> Option<String> {
        let api = api();
        let entries: Vec<&Entry> = match name {
            None => api.entries().iter().collect(),
            Some(name) => {
                let mut entries = Vec::new();
                for entry in api.find(name) {
                    entries.push(entry);
                    entries.extend(members_of(api, entry));
                }
                if entries.is_empty() {
                    return None;
                }
                entries
            }
        };
        let mut out = String::from("# Reference of the `te` module\n");
        let mut section = "";
        for entry in entries {
            if entry.section != section {
                section = entry.section;
                let _ = writeln!(out, "\n## {section}\n\n| Name | What it is |\n|---|---|");
            }
            row(&mut out, entry);
        }
        Some(out)
    }
}
