//! What an uncaught error prints: the tracebacks of the exception and of the ones it came from, as
//! CPython 3.14 writes them with `-X no_debug_ranges` (no `^^^^` marker lines), and the suggestion
//! "Did you mean" of a name or attribute that was not found.

use std::collections::HashSet;
use std::fmt::Write;

use super::Vm;
use super::error::{ExcKind, PyError, TraceEntry};
use super::methods::method_table;
use super::object::Object;
use super::special::Special;
use super::suggest;
use super::value::{ObjRef, Value};

/// Identical consecutive lines shown before the rest are summed up.
const REPEATS_SHOWN: usize = 3;

/// How an exception of a chain led to the one printed after it.
#[derive(Clone, Copy)]
enum Link {
    Last,
    Cause,
    Context,
}

fn write_traceback(out: &mut String, traceback: &[TraceEntry]) {
    out.push_str("Traceback (most recent call last):\n");
    let mut last: Option<(&str, u32, &str)> = None;
    let mut repeats = 0;
    for entry in traceback.iter().rev() {
        let this = (entry.source.name(), entry.line, &*entry.name);
        if last == Some(this) {
            repeats += 1;
            if repeats >= REPEATS_SHOWN {
                continue;
            }
        } else {
            write_repeats(out, repeats);
            repeats = 0;
            last = Some(this);
        }
        // A line without a function is that of a `SyntaxError` of an imported file.
        if this.2.is_empty() {
            let _ = writeln!(out, "  File \"{}\", line {}", this.0, this.1);
        } else {
            let _ = writeln!(out, "  File \"{}\", line {}, in {}", this.0, this.1, this.2);
        }
        let text = entry.source.line(entry.line).trim();
        if !text.is_empty() {
            let _ = writeln!(out, "    {text}");
        }
    }
    write_repeats(out, repeats);
}

fn write_repeats(out: &mut String, repeats: usize) {
    if repeats >= REPEATS_SHOWN {
        let more = repeats + 1 - REPEATS_SHOWN;
        let plural = if more == 1 { "" } else { "s" };
        let _ = writeln!(out, "  [Previous line repeated {more} more time{plural}]");
    }
}

impl Vm {
    /// Writes into the error what it prints when nothing catches it, while the machine can still run
    /// the `__str__` of the exceptions. Gives the `str()` of the exception when writing it took
    /// that, so that nobody has to ask for it again.
    pub(super) fn write_report(&mut self, e: &mut PyError) -> Option<String> {
        let mut message = None;
        let exception = self.materialize(e);
        let roots = self.root_all(&[exception]);
        // Whoever gets the error can still walk the frames, for an error screen of its own.
        if let Some(data) = self.exception(exception) {
            e.traceback = data.traceback.clone();
        }
        if e.passes_handlers() {
            // The script was stopped: no more of its code runs for the report.
            let mut report = String::new();
            if !e.traceback.is_empty() {
                write_traceback(&mut report, &e.traceback);
            }
            if e.fatal {
                report.push_str("MemoryError: ");
                report.push_str(&e.message);
                message = Some(e.message.clone());
            } else {
                report.push_str("KeyboardInterrupt");
                message = Some(String::new());
            }
            e.report = Some(report);
        } else if e.kind.is_a(ExcKind::SystemExit) {
            let (status, text) = self.system_exit(exception, &mut e.interrupted);
            e.status = Some(status);
            // `str()` of the exception is that of its only argument, unless its class says more.
            if matches!(
                self.instance_attribute(exception, "code"),
                Some(code) if !matches!(code, Value::None | Value::Int(_) | Value::Bool(_))
                    && matches!(self.exception_args(exception)[..], [only] if only.identical(code))
                    && self.special(exception, Special::Str).is_none()
            ) {
                message = Some(text.clone());
            }
            e.report = Some(text);
        } else {
            // CPython ends as a program stopped by Ctrl+C does.
            if e.kind.is_a(ExcKind::KeyboardInterrupt) {
                e.status = Some(130);
            }
            let (report, last) = self.chain_report(exception, &mut e.interrupted);
            e.report = Some(report);
            message = Some(last);
        }
        self.roots.truncate(roots);
        message
    }

    /// `str()` of an exception for a report, or for the host. A `__str__` that the host stops
    /// leaves its code in `interrupted`, and from then on no more of them run.
    pub(super) fn report_str(&mut self, value: Value, interrupted: &mut Option<u32>) -> String {
        if interrupted.is_none() {
            match self.str_of(value) {
                Ok(text) => return text,
                Err(e) => *interrupted = e.interrupted,
            }
        }
        "<exception str() failed>".to_string()
    }

    /// The exit status of an uncaught `SystemExit`, and what it writes.
    fn system_exit(&mut self, exception: Value, interrupted: &mut Option<u32>) -> (i32, String) {
        match self.instance_attribute(exception, "code") {
            None | Some(Value::None) => (0, String::new()),
            // The system keeps the low bits.
            Some(Value::Int(code)) => (code as i32, String::new()),
            Some(Value::Bool(code)) => (i32::from(code), String::new()),
            Some(code) => {
                let text = match self.str_of(code) {
                    Ok(text) => text,
                    Err(e) => {
                        *interrupted = e.interrupted;
                        String::new()
                    }
                };
                (1, text)
            }
        }
    }

    /// The report of an exception and of those it came from, and the `str()` of the first.
    fn chain_report(
        &mut self,
        exception: Value,
        interrupted: &mut Option<u32>,
    ) -> (String, String) {
        // From the exception that escaped back to the oldest one.
        let mut chain = vec![(exception, Link::Last)];
        let mut seen: HashSet<ObjRef> = HashSet::new();
        let mut at = exception;
        while let (Value::Obj(r), Some(data)) = (at, self.exception(at)) {
            seen.insert(r);
            let fresh = |value: Value| match value {
                Value::Obj(r) => !seen.contains(&r) && self.exception(value).is_some(),
                _ => false,
            };
            at = if fresh(data.cause) {
                chain.push((data.cause, Link::Cause));
                data.cause
            } else if !data.suppress_context && fresh(data.context) {
                chain.push((data.context, Link::Context));
                data.context
            } else {
                break;
            };
        }
        // A `__str__` may cut the chain: each one stays rooted.
        let values: Vec<Value> = chain.iter().map(|&(value, _)| value).collect();
        let roots = self.root_all(&values);
        let mut out = String::new();
        let mut last = String::new();
        for &(value, link) in chain.iter().rev() {
            // The exception itself comes last.
            last = self.exception_report(&mut out, value, interrupted);
            match link {
                Link::Last => {}
                Link::Cause => out.push_str(
                    "\nThe above exception was the direct cause of the following exception:\n\n",
                ),
                Link::Context => out.push_str(
                    "\nDuring handling of the above exception, another exception occurred:\n\n",
                ),
            }
        }
        self.roots.truncate(roots);
        out.truncate(out.trim_end_matches('\n').len());
        (out, last)
    }

    /// The traceback of one exception and its last line. Gives its `str()`.
    fn exception_report(
        &mut self,
        out: &mut String,
        exception: Value,
        interrupted: &mut Option<u32>,
    ) -> String {
        let Some(data) = self.exception(exception) else {
            return String::new();
        };
        if !data.traceback.is_empty() {
            write_traceback(out, &data.traceback);
        }
        let class = self.class(self.class_of(exception));
        if !class.is_builtin() && !matches!(&*class.module, "__main__" | "builtins") {
            out.push_str(&class.module);
            out.push('.');
        }
        out.push_str(&class.qualname);
        let message = self.report_str(exception, interrupted);
        let mut text = message.clone();
        self.add_suggestion(&mut text, exception);
        if !text.is_empty() {
            out.push_str(": ");
            out.push_str(&text);
        }
        out.push('\n');
        message
    }

    /// Adds "Did you mean" to the message of a `NameError` or `AttributeError` that has a name.
    fn add_suggestion(&mut self, text: &mut String, exception: Value) {
        let kind = match self.class(self.class_of(exception)).layout {
            super::class::Layout::Exception(kind) => kind,
            _ => return,
        };
        let is_name = kind.is_a(ExcKind::NameError);
        if !is_name && !kind.is_a(ExcKind::AttributeError) {
            return;
        }
        let Some(name) = self
            .instance_attribute(exception, "name")
            .and_then(|name| self.heap.as_str(name))
        else {
            return;
        };
        let frame = self.exception(exception).and_then(|d| d.frame.as_deref());
        let suggestion = if is_name {
            frame.and_then(|frame| {
                let has_it = !frame.self_value.is_undefined()
                    && self
                        .attribute_names(frame.self_value)
                        .iter()
                        .any(|n| **n == *name);
                if has_it {
                    return Some(format!("self.{}", &*name));
                }
                let mut candidates = frame.locals.clone();
                if let Some(module) = self.modules.get(frame.module as usize) {
                    candidates.extend(
                        module
                            .names
                            .iter()
                            .zip(&module.values)
                            .filter(|(_, value)| !value.is_undefined())
                            .map(|(name, _)| name.clone()),
                    );
                }
                candidates.extend(self.builtin_names());
                suggest::closest(&name, &candidates)
            })
        } else {
            let object = self.instance_attribute(exception, "obj");
            object.and_then(|object| {
                let mut candidates = self.attribute_names(object);
                candidates.sort();
                candidates.dedup();
                let own = frame.is_some_and(|f| f.self_value.identical(object));
                if !name.starts_with('_') && !own {
                    candidates.retain(|n| !n.starts_with('_'));
                }
                suggest::closest(&name, &candidates)
            })
        };
        if let Some(suggestion) = &suggestion {
            let _ = write!(text, ". Did you mean: '{suggestion}'?");
        }
        if is_name && suggest::is_stdlib_module(&name) {
            let start = if suggestion.is_some() {
                " Or did"
            } else {
                ". Did"
            };
            let _ = write!(text, "{start} you forget to import '{}'?", &*name);
        }
    }

    /// The names that `dir()` would give for a value, unordered.
    pub(super) fn attribute_names(&self, value: Value) -> Vec<std::rc::Rc<str>> {
        let mut names: Vec<std::rc::Rc<str>> = Vec::new();
        let class = match self.as_class(value) {
            Some((class, _)) => class,
            None => self.class_of(value),
        };
        for &ancestor in &self.class(class).mro {
            let data = self.class(ancestor);
            names.extend(data.attrs.names().map(|s| self.symbols.name(s).clone()));
            if let super::class::Layout::Builtin(id) = data.layout {
                names.extend(method_table(id).iter().map(|n| n.name.into()));
            }
        }
        let data: &[&str] = match value {
            Value::Int(_) | Value::Bool(_) => &["denominator", "imag", "numerator", "real"],
            Value::Float(_) => &["imag", "real"],
            _ => &[],
        };
        names.extend(data.iter().map(|&n| n.into()));
        match self.heap.object(value) {
            Some(Object::Instance(instance)) => {
                names.extend(instance.attrs.names().map(|s| self.symbols.name(s).clone()));
                if instance.exc.is_some() {
                    names.extend(["add_note", "args", "with_traceback"].map(Into::into));
                }
            }
            Some(Object::Function(function)) => {
                if let Some(attributes) = &function.attributes {
                    names.extend(
                        attributes
                            .iter()
                            .filter_map(|(key, _)| self.heap.as_str(key).map(|k| k.into_rc())),
                    );
                }
            }
            Some(Object::Module(module)) => {
                if let Some(index) = module.script {
                    let data = &self.modules[index as usize];
                    names.extend(
                        data.names
                            .iter()
                            .zip(&data.values)
                            .filter(|(_, value)| !value.is_undefined())
                            .map(|(name, _)| name.clone()),
                    );
                }
                names.extend(module.attrs.names().map(|s| self.symbols.name(s).clone()));
                names.extend(module.computed.iter().map(|n| n.name.into()));
            }
            Some(Object::Range(_) | Object::Slice(_)) => {
                names.extend(["start", "step", "stop"].map(Into::into));
            }
            _ => {}
        }
        names
    }
}
