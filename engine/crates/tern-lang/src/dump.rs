//! Canonical text form of a tree. `tests/dump_ast.py` writes the same form from CPython's `ast`
//! module, which is how the parser is checked against Python.

use std::fmt::Write;

use crate::ast::*;

/// Writes the tree as s-expressions, each statement on its own line. With `positions`, every node
/// that has a span is followed by `@line:column-line:column` (columns in bytes, as in CPython).
pub fn dump_module(module: &Module, positions: bool) -> String {
    crate::stack::run(|| {
        let mut line_starts = vec![0];
        let source = module.source.as_bytes();
        for (i, &byte) in source.iter().enumerate() {
            if byte == b'\n' || (byte == b'\r' && source.get(i + 1) != Some(&b'\n')) {
                line_starts.push(i + 1);
            }
        }
        if module.source.starts_with('\u{feff}') {
            line_starts[0] = 3;
        }
        let mut dump = Dump {
            out: String::new(),
            line_starts,
            positions,
        };
        dump.out.push_str("(Module");
        dump.statements(&module.body);
        dump.out.push_str(")\n");
        dump.out
    })
}

/// The same form of one statement or expression, without positions: what
/// [`fingerprints`](crate::fingerprints) hashes.
pub(crate) fn statement_text(statement: &Stmt) -> String {
    let mut dump = Dump::plain();
    dump.statement(statement);
    dump.out
}

pub(crate) fn expression_text(expression: &Expr) -> String {
    let mut dump = Dump::plain();
    dump.expression(expression);
    dump.out
}

struct Dump {
    out: String,
    line_starts: Vec<usize>,
    positions: bool,
}

impl Dump {
    fn plain() -> Dump {
        Dump {
            out: String::new(),
            line_starts: Vec::new(),
            positions: false,
        }
    }

    fn position(&mut self, span: Span) {
        if !self.positions {
            return;
        }
        for (i, offset) in [span.start, span.end].into_iter().enumerate() {
            let offset = offset as usize;
            let line = self.line_starts.partition_point(|&start| start <= offset);
            let column = offset.saturating_sub(self.line_starts[line.saturating_sub(1)]);
            let separator = if i == 0 { '@' } else { '-' };
            let _ = write!(self.out, "{separator}{line}:{column}");
        }
    }

    fn open(&mut self, name: &str, span: Span) {
        self.out.push('(');
        self.out.push_str(name);
        self.position(span);
    }

    fn close(&mut self) {
        self.out.push(')');
    }

    fn word(&mut self, word: &str) {
        self.out.push(' ');
        self.out.push_str(word);
    }

    fn flag(&mut self, flag: bool) {
        self.word(if flag { "1" } else { "0" });
    }

    fn string(&mut self, text: &str) {
        self.out.push_str(" \"");
        for c in text.chars() {
            if (' '..='~').contains(&c) && c != '"' && c != '\\' {
                self.out.push(c);
            } else {
                let _ = write!(self.out, "\\{:x};", c as u32);
            }
        }
        self.out.push('"');
    }

    fn optional_string(&mut self, text: Option<&str>) {
        match text {
            Some(text) => self.string(text),
            None => self.word("-"),
        }
    }

    fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        self.out.push_str(" [");
        for item in items {
            each(self, item);
        }
        self.out.push(']');
    }

    fn statements(&mut self, body: &[Stmt]) {
        self.list(body, |d, s| {
            d.out.push('\n');
            d.statement(s);
        });
    }

    fn expressions(&mut self, items: &[Expr]) {
        self.list(items, |d, e| d.child(e));
    }

    fn child(&mut self, e: &Expr) {
        self.out.push(' ');
        self.expression(e);
    }

    fn optional(&mut self, e: Option<&Expr>) {
        match e {
            Some(e) => self.child(e),
            None => self.word("-"),
        }
    }

    fn statement(&mut self, s: &Stmt) {
        let name = match &s.kind {
            StmtKind::Expr(_) => "Expr",
            StmtKind::Assign { .. } => "Assign",
            StmtKind::AugAssign { .. } => "AugAssign",
            StmtKind::AnnAssign { .. } => "AnnAssign",
            StmtKind::Return(_) => "Return",
            StmtKind::Delete(_) => "Delete",
            StmtKind::Pass => "Pass",
            StmtKind::Break => "Break",
            StmtKind::Continue => "Continue",
            StmtKind::If { .. } => "If",
            StmtKind::While { .. } => "While",
            StmtKind::For { .. } => "For",
            StmtKind::With { .. } => "With",
            StmtKind::Raise { .. } => "Raise",
            StmtKind::Try { .. } => "Try",
            StmtKind::Assert { .. } => "Assert",
            StmtKind::Import(_) => "Import",
            StmtKind::ImportFrom { .. } => "ImportFrom",
            StmtKind::Global(_) => "Global",
            StmtKind::Nonlocal(_) => "Nonlocal",
            StmtKind::FunctionDef(_) => "FunctionDef",
            StmtKind::ClassDef(_) => "ClassDef",
        };
        self.open(name, s.span);
        match &s.kind {
            StmtKind::Expr(e) => self.child(e),
            StmtKind::Assign { targets, value } => {
                self.expressions(targets);
                self.child(value);
            }
            StmtKind::AugAssign { target, op, value } => {
                self.child(target);
                self.word(op.symbol());
                self.child(value);
            }
            StmtKind::AnnAssign {
                target,
                annotation,
                value,
                simple,
            } => {
                self.child(target);
                self.child(annotation);
                self.optional(value.as_ref());
                self.flag(*simple);
            }
            StmtKind::Return(value) => self.optional(value.as_ref()),
            StmtKind::Delete(targets) => self.expressions(targets),
            StmtKind::Pass | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::If { test, body, orelse } | StmtKind::While { test, body, orelse } => {
                self.child(test);
                self.statements(body);
                self.statements(orelse);
            }
            StmtKind::For {
                target,
                iter,
                body,
                orelse,
                is_async,
            } => {
                self.flag(*is_async);
                self.child(target);
                self.child(iter);
                self.statements(body);
                self.statements(orelse);
            }
            StmtKind::With {
                items,
                body,
                is_async,
            } => {
                self.flag(*is_async);
                self.list(items, |d, item| {
                    d.out.push_str(" (item");
                    d.child(&item.context);
                    d.optional(item.target.as_ref());
                    d.close();
                });
                self.statements(body);
            }
            StmtKind::Raise { exc, cause } => {
                self.optional(exc.as_ref());
                self.optional(cause.as_ref());
            }
            StmtKind::Try {
                body,
                handlers,
                orelse,
                finalbody,
            } => {
                self.statements(body);
                self.list(handlers, |d, h| {
                    d.out.push('\n');
                    d.open("except", h.span);
                    d.optional(h.typ.as_ref());
                    d.optional_string(h.name.as_deref());
                    d.statements(&h.body);
                    d.close();
                });
                self.statements(orelse);
                self.statements(finalbody);
            }
            StmtKind::Assert { test, msg } => {
                self.child(test);
                self.optional(msg.as_ref());
            }
            StmtKind::Import(names) => self.aliases(names),
            StmtKind::ImportFrom {
                module,
                names,
                level,
            } => {
                self.optional_string(module.as_deref());
                self.word(&level.to_string());
                self.aliases(names);
            }
            StmtKind::Global(names) | StmtKind::Nonlocal(names) => {
                self.list(names, |d, n| d.string(n));
            }
            StmtKind::FunctionDef(def) => {
                self.flag(def.is_async);
                self.string(&def.name);
                self.params(&def.params);
                self.statements(&def.body);
                self.expressions(&def.decorators);
                self.optional(def.returns.as_ref());
            }
            StmtKind::ClassDef(def) => {
                self.string(&def.name);
                self.optional(def.base.as_ref());
                self.statements(&def.body);
                self.expressions(&def.decorators);
            }
        }
        self.close();
    }

    fn aliases(&mut self, names: &[Alias]) {
        self.list(names, |d, a| {
            d.out.push(' ');
            d.open("alias", a.span);
            d.string(&a.name);
            d.optional_string(a.asname.as_deref());
            d.close();
        });
    }

    fn param(&mut self, p: Option<&Param>) {
        match p {
            Some(p) => {
                self.out.push(' ');
                self.open("arg", p.span);
                self.string(&p.name);
                self.optional(p.annotation.as_ref());
                self.close();
            }
            None => self.word("-"),
        }
    }

    fn params(&mut self, params: &Params) {
        self.out.push_str(" (args");
        self.list(&params.posonly, |d, p| d.param(Some(p)));
        self.list(&params.args, |d, p| d.param(Some(p)));
        self.param(params.vararg.as_deref());
        self.list(&params.kwonly, |d, p| d.param(Some(p)));
        self.list(&params.kwonly, |d, p| d.optional(p.default.as_ref()));
        self.param(params.kwarg.as_deref());
        self.out.push_str(" [");
        for p in params.posonly.iter().chain(&params.args) {
            if let Some(default) = &p.default {
                self.child(default);
            }
        }
        self.out.push_str("])");
    }

    fn generators(&mut self, generators: &[Comprehension]) {
        self.list(generators, |d, g| {
            d.out.push_str(" (comp");
            d.child(&g.target);
            d.child(&g.iter);
            d.expressions(&g.ifs);
            d.flag(g.is_async);
            d.close();
        });
    }

    fn parts(&mut self, parts: &[FStringPart]) {
        self.list(parts, |d, part| match part {
            FStringPart::Literal(text) => {
                d.out.push_str(" (Lit");
                d.string(text);
                d.close();
            }
            FStringPart::Field(field) => {
                d.out.push_str(" (Value");
                d.child(&field.value);
                d.word(match field.conversion {
                    Some(Conversion::Str) => "s",
                    Some(Conversion::Repr) => "r",
                    None => "-",
                });
                match &field.format_spec {
                    Some(spec) => d.parts(spec),
                    None => d.word("-"),
                }
                d.close();
            }
        });
    }

    fn expression(&mut self, e: &Expr) {
        let name = match &e.kind {
            ExprKind::Constant(Constant::None) => "None",
            ExprKind::Constant(Constant::Bool(true)) => "True",
            ExprKind::Constant(Constant::Bool(false)) => "False",
            ExprKind::Constant(Constant::Int(_)) => "Int",
            ExprKind::Constant(Constant::Float(_)) => "Float",
            ExprKind::Constant(Constant::Str(_)) => "Str",
            ExprKind::FString(_) => "JoinedStr",
            ExprKind::Name(_) => "Name",
            ExprKind::Tuple(_) => "Tuple",
            ExprKind::List(_) => "List",
            ExprKind::Set(_) => "Set",
            ExprKind::Dict(_) => "Dict",
            ExprKind::ListComp { .. } => "ListComp",
            ExprKind::SetComp { .. } => "SetComp",
            ExprKind::DictComp { .. } => "DictComp",
            ExprKind::GeneratorExp { .. } => "GeneratorExp",
            ExprKind::BinOp { .. } => "BinOp",
            ExprKind::UnaryOp { .. } => "UnaryOp",
            ExprKind::BoolOp { .. } => "BoolOp",
            ExprKind::Compare { .. } => "Compare",
            ExprKind::IfExp { .. } => "IfExp",
            ExprKind::Lambda { .. } => "Lambda",
            ExprKind::NamedExpr { .. } => "NamedExpr",
            ExprKind::Attribute { .. } => "Attribute",
            ExprKind::Subscript { .. } => "Subscript",
            ExprKind::Slice { .. } => "Slice",
            ExprKind::Starred(_) => "Starred",
            ExprKind::Call { .. } => "Call",
            ExprKind::Await(_) => "Await",
            ExprKind::Yield(_) => "Yield",
            ExprKind::YieldFrom(_) => "YieldFrom",
        };
        self.open(name, e.span);
        match &e.kind {
            ExprKind::Constant(Constant::None | Constant::Bool(_)) => {}
            ExprKind::Constant(Constant::Int(value)) => self.word(&value.to_string()),
            ExprKind::Constant(Constant::Float(value)) => {
                self.word(&format!("{:016x}", value.to_bits()));
            }
            ExprKind::Constant(Constant::Str(value)) => self.string(value),
            ExprKind::FString(parts) => self.parts(parts),
            ExprKind::Name(name) => self.string(name),
            ExprKind::Tuple(items) | ExprKind::List(items) | ExprKind::Set(items) => {
                self.expressions(items);
            }
            ExprKind::Dict(entries) => {
                self.list(entries, |d, entry| d.optional(entry.key.as_ref()));
                self.list(entries, |d, entry| d.child(&entry.value));
            }
            ExprKind::ListComp {
                element,
                generators,
            }
            | ExprKind::SetComp {
                element,
                generators,
            }
            | ExprKind::GeneratorExp {
                element,
                generators,
            } => {
                self.child(element);
                self.generators(generators);
            }
            ExprKind::DictComp {
                key,
                value,
                generators,
            } => {
                self.child(key);
                self.child(value);
                self.generators(generators);
            }
            ExprKind::BinOp { left, op, right } => {
                self.child(left);
                self.word(op.symbol());
                self.child(right);
            }
            ExprKind::UnaryOp { op, operand } => {
                self.word(op.symbol());
                self.child(operand);
            }
            ExprKind::BoolOp { op, values } => {
                self.word(op.symbol());
                self.expressions(values);
            }
            ExprKind::Compare { left, rest } => {
                self.child(left);
                self.list(rest, |d, (op, _)| d.string(op.symbol()));
                self.list(rest, |d, (_, value)| d.child(value));
            }
            ExprKind::IfExp { test, body, orelse } => {
                self.child(test);
                self.child(body);
                self.child(orelse);
            }
            ExprKind::Lambda { params, body } => {
                self.params(params);
                self.child(body);
            }
            ExprKind::NamedExpr { target, value } => {
                self.child(target);
                self.child(value);
            }
            ExprKind::Attribute { value, attr } => {
                self.child(value);
                self.string(attr);
            }
            ExprKind::Subscript { value, index } => {
                self.child(value);
                self.child(index);
            }
            ExprKind::Slice { lower, upper, step } => {
                self.optional(lower.as_deref());
                self.optional(upper.as_deref());
                self.optional(step.as_deref());
            }
            ExprKind::Starred(value) | ExprKind::Await(value) | ExprKind::YieldFrom(value) => {
                self.child(value);
            }
            ExprKind::Call {
                func,
                args,
                keywords,
            } => {
                self.child(func);
                self.expressions(args);
                self.list(keywords, |d, k| {
                    d.out.push(' ');
                    d.open("kw", k.span);
                    d.optional_string(k.name.as_deref());
                    d.child(&k.value);
                    d.close();
                });
            }
            ExprKind::Yield(value) => self.optional(value.as_deref()),
        }
        self.close();
    }
}
