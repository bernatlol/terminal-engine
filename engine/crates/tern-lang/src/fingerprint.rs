//! What the source of a module says about each of its names, as numbers that only change when the
//! code does: positions, comments and layout are left out. A host that runs an edited module again
//! tells with them what was edited from what only has another value because the program ran.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::ast::{Expr, ExprKind, Module, Stmt, StmtKind};
use crate::dump::{expression_text, statement_text};

/// The fingerprints of a module. Two runs of [`fingerprints`] on the same code give the same
/// numbers within a build of this crate; they are not meant to be kept longer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fingerprints {
    /// Every name that the body of the module binds, with the statements that bind it: assignments
    /// (to the name or to an item of it), `def`, `class`, `import`, and the targets of `for` and
    /// `with`, with the conditions of the `if`, `while` and `for` around them.
    pub names: BTreeMap<String, u64>,
    /// The same for the attributes of each class, by the qualified name of the class.
    pub classes: BTreeMap<String, BTreeMap<String, u64>>,
    /// Every function and method, by qualified name (`f`, `Class.method`, `f.<locals>.g`): all of
    /// its `def`, decorators included.
    pub functions: BTreeMap<String, u64>,
    /// The `name.attribute = value` statements of the body of the module, by name and attribute.
    pub assignments: BTreeMap<(String, String), u64>,
    /// All of the code: the same only when two texts differ in no more than comments and layout.
    pub whole: u64,
}

impl Fingerprints {
    /// The `name.attribute = value` statements of the module that are not in `before` as they
    /// are now: the new ones and the edited ones.
    pub fn edited_assignments<'a>(
        &'a self,
        before: &'a Fingerprints,
    ) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.assignments
            .iter()
            .filter(|&(key, hash)| before.assignments.get(key) != Some(hash))
            .map(|((name, attribute), _)| (name.as_str(), attribute.as_str()))
    }
}

/// What a module says about its names.
pub fn fingerprints(module: &Module) -> Fingerprints {
    crate::stack::run(|| {
        let mut found = Fingerprints::default();
        let mut names = BTreeMap::new();
        Walk {
            found: &mut found,
            names: &mut names,
            prefix: String::new(),
            top: true,
        }
        .block(&module.body, 0);
        found.names = names;
        let texts = module.body.iter().map(statement_text);
        found.whole = texts.fold(0, |all, text| mix(all, &text));
        found
    })
}

/// Adds `text` to what `hash` already stands for.
fn mix(hash: u64, text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    (hash, text).hash(&mut hasher);
    hasher.finish()
}

/// A walk over the statements of the body of a module or of a class.
struct Walk<'a> {
    found: &'a mut Fingerprints,
    /// Those of the body being walked.
    names: &'a mut BTreeMap<String, u64>,
    /// What the qualified names of this body start with.
    prefix: String,
    top: bool,
}

impl Walk<'_> {
    fn bind(&mut self, name: &str, statement: u64) {
        let entry = self.names.entry(name.to_string()).or_insert(0);
        *entry = mix(*entry, &statement.to_string());
    }

    /// The names that assigning to `target` binds or changes.
    fn target(&mut self, target: &Expr, statement: u64) {
        match &target.kind {
            ExprKind::Name(name) => self.bind(name, statement),
            ExprKind::Tuple(items) | ExprKind::List(items) => {
                for item in items {
                    self.target(item, statement);
                }
            }
            ExprKind::Starred(value) => self.target(value, statement),
            ExprKind::Subscript { value, .. } => self.target(value, statement),
            ExprKind::Attribute { value, attr } => {
                if let ExprKind::Name(name) = &value.kind
                    && self.top
                {
                    let entry = self
                        .found
                        .assignments
                        .entry((name.clone(), attr.clone()))
                        .or_insert(0);
                    *entry = mix(*entry, &statement.to_string());
                }
            }
            _ => {}
        }
    }

    /// `around` stands for the headers of the statements that the block is inside.
    fn block(&mut self, block: &[Stmt], around: u64) {
        for statement in block {
            self.statement(statement, around);
        }
    }

    fn statement(&mut self, statement: &Stmt, around: u64) {
        let whole = |s: &Stmt| mix(around, &statement_text(s));
        match &statement.kind {
            StmtKind::Assign { targets, .. } => {
                let hash = whole(statement);
                for target in targets {
                    self.target(target, hash);
                }
            }
            StmtKind::AugAssign { target, .. } | StmtKind::AnnAssign { target, .. } => {
                let hash = whole(statement);
                self.target(target, hash);
            }
            StmtKind::Import(aliases) => {
                let hash = whole(statement);
                for alias in aliases {
                    let first = alias.name.split('.').next().unwrap_or_default();
                    self.bind(alias.asname.as_deref().unwrap_or(first), hash);
                }
            }
            StmtKind::ImportFrom { names, .. } => {
                let hash = whole(statement);
                for alias in names {
                    self.bind(alias.asname.as_deref().unwrap_or(&alias.name), hash);
                }
            }
            StmtKind::FunctionDef(function) => {
                let hash = whole(statement);
                self.bind(&function.name, hash);
                self.function(&function.name, &function.body, hash);
            }
            StmtKind::ClassDef(class) => {
                let hash = whole(statement);
                self.bind(&class.name, hash);
                let qualname = format!("{}{}", self.prefix, class.name);
                let mut names = self.found.classes.remove(&qualname).unwrap_or_default();
                Walk {
                    found: self.found,
                    names: &mut names,
                    prefix: format!("{qualname}."),
                    top: false,
                }
                .block(&class.body, around);
                self.found.classes.insert(qualname, names);
            }
            StmtKind::If { test, body, orelse } | StmtKind::While { test, body, orelse } => {
                let inside = mix(around, &expression_text(test));
                self.block(body, inside);
                self.block(orelse, mix(inside, "else"));
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                ..
            } => {
                let inside = mix(
                    mix(around, &expression_text(target)),
                    &expression_text(iter),
                );
                self.target(target, inside);
                self.block(body, inside);
                self.block(orelse, mix(inside, "else"));
            }
            StmtKind::With { items, body, .. } => {
                let mut inside = around;
                for item in items {
                    inside = mix(inside, &expression_text(&item.context));
                    if let Some(target) = &item.target {
                        self.target(target, inside);
                    }
                }
                self.block(body, inside);
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                self.block(body, around);
                for handler in handlers {
                    self.block(&handler.body, mix(around, "except"));
                }
                self.block(orelse, around);
                self.block(finalbody, around);
            }
            _ => {}
        }
    }

    /// Records the function `name` of this body, and those that are written inside it.
    fn function(&mut self, name: &str, body: &[Stmt], hash: u64) {
        let qualname = format!("{}{name}", self.prefix);
        let entry = self.found.functions.entry(qualname.clone()).or_insert(0);
        *entry = mix(*entry, &hash.to_string());
        self.nested(&format!("{qualname}.<locals>."), body);
    }

    /// The functions of the statements of a function, whose names are its locals.
    fn nested(&mut self, prefix: &str, body: &[Stmt]) {
        for statement in body {
            match &statement.kind {
                StmtKind::FunctionDef(function) => {
                    let mut names = BTreeMap::new();
                    Walk {
                        found: self.found,
                        names: &mut names,
                        prefix: prefix.to_string(),
                        top: false,
                    }
                    .function(
                        &function.name,
                        &function.body,
                        mix(0, &statement_text(statement)),
                    );
                }
                StmtKind::ClassDef(class) => {
                    let mut names = BTreeMap::new();
                    Walk {
                        found: self.found,
                        names: &mut names,
                        prefix: prefix.to_string(),
                        top: false,
                    }
                    .statement(statement, 0);
                    debug_assert!(names.contains_key(&class.name));
                }
                StmtKind::If { body, orelse, .. }
                | StmtKind::While { body, orelse, .. }
                | StmtKind::For { body, orelse, .. } => {
                    self.nested(prefix, body);
                    self.nested(prefix, orelse);
                }
                StmtKind::With { body, .. } => self.nested(prefix, body),
                StmtKind::Try {
                    body,
                    handlers,
                    orelse,
                    finalbody,
                } => {
                    self.nested(prefix, body);
                    for handler in handlers {
                        self.nested(prefix, &handler.body);
                    }
                    self.nested(prefix, orelse);
                    self.nested(prefix, finalbody);
                }
                _ => {}
            }
        }
    }
}
