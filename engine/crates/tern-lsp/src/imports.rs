//! Imports and names of `te` that fail when the program runs: a module that is not there, a name it
//! does not have. Only what is certain from the text is reported.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use tern_lang::{Alias, Expr, ExprKind, Module, Node, Span, Stmt, StmtKind};

use crate::analyze::Problem;
use crate::api::{EntryKind, api};
use crate::project::{self, Found};
use crate::types::{bound_names, walk};

const MAX_PROBLEMS: usize = 50;

/// The modules that are built in, whose names no file of a project takes.
pub(crate) const BUILT_IN: &[&str] = &["sys", "math", "time", "itertools", "__future__"];

/// The module of Tern's native plugins (`docs/API.md` §16), which is part of the engine.
const NATIVE_PLUGINS: &str = "te_tern";

/// The parts of `te` that are modules to `import`; `te.screen` and the like are objects.
const SUBMODULES: &[&str] = &[
    "te.ui",
    "te.shapes",
    "te.physics",
    "te.synth",
    "te.audio",
    "te.net",
    "te.web",
    "te.media",
    "te.fs",
    "te.debug",
];

struct Checker<'a> {
    source: &'a str,
    /// Where the modules of the project are looked for; `None` when the folder is not known.
    roots: Option<Vec<PathBuf>>,
    folder: Option<&'a Path>,
    /// The names that stand for `te` wherever they are used.
    aliases: HashSet<&'a str>,
    /// The attributes of `te` that the file sets or asks about.
    own: HashSet<&'a str>,
    /// Those that the other files of the project set, read when one is first needed.
    others: Option<HashSet<String>>,
    seen: HashSet<String>,
    problems: Vec<Problem>,
}

/// Whether a handler catches what is named here, so that trying is on purpose.
fn catches(handler: Option<&Expr>, errors: &[&str]) -> bool {
    match handler.map(|e| &e.kind) {
        None => true,
        Some(ExprKind::Name(name)) => {
            matches!(name.as_str(), "Exception" | "BaseException") || errors.contains(&&**name)
        }
        Some(ExprKind::Tuple(items)) => items.iter().any(|item| catches(Some(item), errors)),
        Some(_) => true,
    }
}

impl<'a> Checker<'a> {
    fn report(&mut self, kind: &str, message: String, span: Span, help: Option<String>) {
        if self.problems.len() < MAX_PROBLEMS && self.seen.insert(message.clone()) {
            self.problems.push(Problem {
                kind: kind.to_string(),
                message,
                span,
                help,
            });
        }
    }

    /// Whether a name is that of the standard library here: a file of the project may take it.
    fn standard(&self, first: &str) -> bool {
        tern_lang::stdlib_modules().any(|m| m == first)
            && (BUILT_IN.contains(&first)
                || self
                    .roots
                    .as_ref()
                    .is_none_or(|roots| project::find(roots, first).is_none()))
    }

    /// Whether some file gives `te` this attribute.
    fn set_by_the_project(&mut self, attr: &str) -> bool {
        self.own.contains(attr)
            || self
                .others
                .get_or_insert_with(|| set_on_te(self.folder))
                .contains(attr)
    }

    fn missing_module(&mut self, name: &str, span: Span) {
        self.report(
            "ModuleNotFoundError",
            format!("No module named '{name}'"),
            span,
            None,
        );
    }

    /// The part of `te` that an expression stands for.
    fn te_path(&self, e: &Expr) -> Option<String> {
        match &e.kind {
            ExprKind::Name(name) => self.aliases.contains(&**name).then(|| "te".to_string()),
            ExprKind::Attribute { value, attr } => {
                let owner = self.te_path(value)?;
                let entry = api().member(&owner, attr)?;
                (entry.kind == EntryKind::Module).then(|| entry.name.clone())
            }
            _ => None,
        }
    }

    fn expression(&mut self, e: &Expr) {
        let ExprKind::Attribute { value, attr } = &e.kind else {
            return;
        };
        let Some(owner) = self.te_path(value) else {
            return;
        };
        if api().member(&owner, attr).is_some()
            || attr.starts_with("__")
            || self.set_by_the_project(attr)
        {
            return;
        }
        let end = e.span.end;
        let span = Span {
            start: end.saturating_sub(attr.len() as u32).max(e.span.start),
            ..e.span
        };
        let help = api()
            .members(&owner)
            .into_iter()
            .map(|entry| entry.member.as_str())
            .filter(|name| name.starts_with(&**attr) || one_letter_off(name, attr))
            .min()
            .map(|name| format!("did you mean '{name}'?"));
        self.report(
            "AttributeError",
            format!("module '{owner}' has no attribute '{attr}'"),
            span,
            help,
        );
    }

    /// The names that a module of the project binds, or `None` when reading it cannot tell.
    fn names_of(found: &Found) -> Option<HashSet<String>> {
        let source = std::fs::read_to_string(&found.file).ok()?;
        // A module that makes names up as it runs can have any.
        if ["globals()", "__getattr__", "sys.modules", "setattr("]
            .iter()
            .any(|word| source.contains(word))
        {
            return None;
        }
        let module = tern_lang::parse(&source, "module.tern").ok()?;
        let mut names = HashSet::new();
        for stmt in &module.body {
            module_names(Node::Stmt(stmt), &mut names);
        }
        Some(names)
    }

    fn import(&mut self, names: &[Alias]) {
        for alias in names {
            let name = alias.name.as_str();
            let first = name.split('.').next().unwrap_or(name);
            if first == "te" {
                if name != "te" && !SUBMODULES.contains(&name) {
                    self.missing_module(name, alias.span);
                }
                continue;
            }
            if self.standard(first) {
                if name != first && name != "os.path" {
                    self.missing_module(name, alias.span);
                }
                continue;
            }
            let Some(roots) = &self.roots else {
                continue;
            };
            if name != NATIVE_PLUGINS && project::find(roots, name).is_none() {
                self.missing_module(name, alias.span);
            }
        }
    }

    fn import_from(&mut self, stmt: &Stmt, module: Option<&str>, names: &[Alias], level: u32) {
        let written = module.unwrap_or_default();
        let found = if level == 0 {
            let first = written.split('.').next().unwrap_or_default();
            if first == "te" {
                if written != "te" && !SUBMODULES.contains(&written) {
                    self.missing_module(written, stmt.span);
                    return;
                }
                for alias in names {
                    if api().member(written, &alias.name).is_none()
                        && !alias.name.starts_with("__")
                        && !self.set_by_the_project(&alias.name)
                    {
                        let message =
                            format!("cannot import name '{}' from '{written}'", alias.name);
                        self.report("ImportError", message, alias.span, None);
                    }
                }
                return;
            }
            // The names of the standard library are not listed here.
            if self.standard(first) {
                return;
            }
            let Some(roots) = &self.roots else {
                return;
            };
            match project::find(roots, written) {
                Some(found) => found,
                None if written == NATIVE_PLUGINS => {
                    for alias in names {
                        if alias.name != "load_plugin" && !alias.name.starts_with("__") {
                            let message =
                                format!("cannot import name '{}' from '{written}'", alias.name);
                            self.report("ImportError", message, alias.span, None);
                        }
                    }
                    return;
                }
                None => {
                    self.missing_module(written, stmt.span);
                    return;
                }
            }
        } else {
            // `from .x import y`: from the folder of the file, one folder up for each dot more.
            let Some(folder) = self.folder else {
                return;
            };
            let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
            let Some(base) = folder.ancestors().nth(level as usize - 1) else {
                return;
            };
            if written.is_empty() {
                Found {
                    file: base.join("__init__.tern"),
                    package: Some(base.to_path_buf()),
                }
            } else {
                match project::find(&[base.to_path_buf()], written) {
                    Some(found) => found,
                    None => {
                        self.missing_module(written, stmt.span);
                        return;
                    }
                }
            }
        };
        let Some(bound) = Checker::names_of(&found) else {
            return;
        };
        for alias in names {
            let submodule = found
                .package
                .as_ref()
                .is_some_and(|dir| project::find(std::slice::from_ref(dir), &alias.name).is_some());
            if !submodule && !bound.contains(&alias.name) && !alias.name.starts_with("__") {
                let from = if written.is_empty() { "." } else { written };
                let message = format!("cannot import name '{}' from '{from}'", alias.name);
                self.report("ImportError", message, alias.span, None);
            }
        }
    }

    fn statement(&mut self, stmt: &'a Stmt, forgiven: (bool, bool)) {
        let (imports_forgiven, attributes_forgiven) = forgiven;
        match &stmt.kind {
            StmtKind::Import(names) if !imports_forgiven => self.import(names),
            StmtKind::ImportFrom {
                module,
                names,
                level,
            } if !imports_forgiven => {
                self.import_from(stmt, module.as_deref(), names, *level);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                let tried =
                    |errors: &[&str]| handlers.iter().any(|h| catches(h.typ.as_ref(), errors));
                let inside = (
                    imports_forgiven || tried(&["ImportError", "ModuleNotFoundError"]),
                    attributes_forgiven || tried(&["AttributeError", "ImportError"]),
                );
                body.iter().for_each(|s| self.statement(s, inside));
                let others = handlers.iter().flat_map(|h| &h.body);
                others
                    .chain(orelse)
                    .chain(finalbody)
                    .for_each(|s| self.statement(s, forgiven));
                return;
            }
            _ => {}
        }
        stmt.kind.for_each_child(&mut |child| match child {
            Node::Stmt(s) => self.statement(s, forgiven),
            Node::Expr(e) => {
                if !attributes_forgiven {
                    walk(Node::Expr(e), &mut |node| {
                        if let Node::Expr(e) = node {
                            self.expression(e);
                        }
                    });
                }
            }
        });
    }
}

/// The names that running this part of the body of a module can bind in the module, whatever
/// statement it is inside: `if`, `try`, a loop, `with`, an unpacking or a `:=`.
fn module_names(node: Node, names: &mut HashSet<String>) {
    let mut bind = |name: &str| {
        names.insert(name.to_string());
    };
    match node {
        Node::Stmt(stmt) => match &stmt.kind {
            StmtKind::FunctionDef(def) => {
                bind(&def.name);
                def.decorators
                    .iter()
                    .chain(def.params.iter().filter_map(|p| p.default.as_ref()))
                    .for_each(|e| module_names(Node::Expr(e), names));
                def.body
                    .iter()
                    .for_each(|s| global_names(Node::Stmt(s), names));
            }
            StmtKind::ClassDef(def) => {
                bind(&def.name);
                def.decorators
                    .iter()
                    .chain(&def.base)
                    .for_each(|e| module_names(Node::Expr(e), names));
                def.body
                    .iter()
                    .for_each(|s| global_names(Node::Stmt(s), names));
            }
            kind => {
                // `x: int` alone binds nothing.
                if !matches!(kind, StmtKind::AnnAssign { value: None, .. }) {
                    bound_names(node, &mut bind);
                }
                kind.for_each_child(&mut |child| module_names(child, names));
            }
        },
        Node::Expr(e) => match &e.kind {
            // What a lambda assigns is its own; a comprehension's `:=` is not.
            ExprKind::Lambda { .. } => {}
            kind => {
                if let ExprKind::NamedExpr { .. } = kind {
                    bound_names(node, &mut bind);
                }
                kind.for_each_child(&mut |child| module_names(Node::Expr(child), names));
            }
        },
    }
}

/// The names that functions and class bodies declare `global`.
fn global_names(node: Node, names: &mut HashSet<String>) {
    if let Node::Stmt(stmt) = node {
        if let StmtKind::Global(declared) = &stmt.kind {
            names.extend(declared.iter().cloned());
        }
        stmt.kind
            .for_each_child(&mut |child| global_names(child, names));
    }
}

/// Calls `f` with the object and the name of each attribute that this statement assigns.
fn attribute_targets<'a>(node: Node<'a>, f: &mut dyn FnMut(&'a Expr, &'a str)) {
    fn inside<'a>(target: &'a Expr, f: &mut dyn FnMut(&'a Expr, &'a str)) {
        match &target.kind {
            ExprKind::Attribute { value, attr } => f(value, attr),
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                items.iter().for_each(|item| inside(item, f));
            }
            ExprKind::Starred(inner) => inside(inner, f),
            _ => {}
        }
    }
    let Node::Stmt(stmt) = node else {
        return;
    };
    match &stmt.kind {
        StmtKind::Assign { targets, .. } => targets.iter().for_each(|t| inside(t, f)),
        StmtKind::AugAssign { target, .. }
        | StmtKind::AnnAssign { target, .. }
        | StmtKind::For { target, .. } => inside(target, f),
        StmtKind::With { items, .. } => {
            items
                .iter()
                .filter_map(|i| i.target.as_ref())
                .for_each(|t| inside(t, f));
        }
        _ => {}
    }
}

/// Most files of a project that are read for what they set.
const MAX_FILES: usize = 200;

/// The attributes that the modules of the project give to `te`: what one of them sets, the others
/// find.
fn set_on_te(folder: Option<&Path>) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut folders = folder.map(project::near).unwrap_or_default();
    let mut read = 0;
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.join("__init__.tern").is_file() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "tern") && read < MAX_FILES {
                read += 1;
                if let Ok(source) = std::fs::read_to_string(&path)
                    && let Ok(module) = tern_lang::parse(&source, "module.tern")
                {
                    te_attributes(&module, &mut found);
                }
            }
        }
    }
    found
}

fn te_attributes(module: &Module, found: &mut HashSet<String>) {
    let mut aliases = HashSet::new();
    for stmt in &module.body {
        walk(Node::Stmt(stmt), &mut |node| {
            if let Node::Stmt(s) = node
                && let StmtKind::Import(names) = &s.kind
            {
                for alias in names.iter().filter(|a| a.name == "te") {
                    aliases.insert(alias.asname.as_deref().unwrap_or("te"));
                }
            }
        });
    }
    for stmt in &module.body {
        walk(Node::Stmt(stmt), &mut |node| {
            attribute_targets(node, &mut |object, attr| {
                if object.as_name().is_some_and(|name| aliases.contains(name)) {
                    found.insert(attr.to_string());
                }
            });
        });
    }
}

/// Whether one change of a letter, more or less, turns one name into the other.
fn one_letter_off(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    a.len() - start - end <= 1 && b.len() - start - end <= 1
}

pub(crate) fn wrong_names(module: &Module, source: &str, folder: Option<&Path>) -> Vec<Problem> {
    let mut checker = Checker {
        source,
        roots: folder.map(project::roots),
        folder,
        aliases: HashSet::new(),
        own: HashSet::new(),
        others: None,
        seen: HashSet::new(),
        problems: Vec::new(),
    };
    let mut bindings: HashMap<&str, usize> = HashMap::new();
    let mut as_te: HashMap<&str, usize> = HashMap::new();
    let mut own = HashSet::new();
    for stmt in &module.body {
        walk(Node::Stmt(stmt), &mut |node| {
            attribute_targets(node, &mut |_, attr| {
                own.insert(attr);
            });
            bound_names(node, &mut |name| *bindings.entry(name).or_insert(0) += 1);
            match node {
                Node::Stmt(s) => {
                    if let StmtKind::Import(names) = &s.kind {
                        for alias in names.iter().filter(|a| a.name == "te") {
                            let local = alias.asname.as_deref().unwrap_or("te");
                            *as_te.entry(local).or_insert(0) += 1;
                        }
                    }
                }
                // `hasattr(te, "name")` asks before using.
                Node::Expr(e) => {
                    if let ExprKind::Constant(tern_lang::Constant::Str(text)) = &e.kind
                        && checker.source.contains("attr(")
                    {
                        own.insert(text.as_str());
                    }
                }
            }
        });
    }
    // A `te.tern` of the project comes before the engine's `te` (`docs/LANGUAGE.md` §9).
    let engine = checker
        .roots
        .as_ref()
        .is_none_or(|roots| project::find(roots, "te").is_none());
    if !engine {
        return Vec::new();
    }
    checker.aliases = as_te
        .into_iter()
        .filter(|(name, count)| bindings.get(name) == Some(count))
        .map(|(name, _)| name)
        .collect();
    checker.own = own;
    for stmt in &module.body {
        checker.statement(stmt, (false, false));
    }
    checker.problems
}
