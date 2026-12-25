//! Exceptions: the objects that `raise` throws and `except` catches.
//!
//! An error raised by the machine is only a kind and a message ([`PyError`]) until something needs
//! it as an object: a handler that catches it, or a `__context__` to attach. [`Vm::materialize`]
//! builds the instance then, so errors that a built-in catches and drops cost nothing.
//!
//! A [`PyError`] on its way up is not a root of the collector. It does not need to be: collections
//! happen between instructions, and no instruction runs while an error propagates. Native code that
//! catches an error and then calls into Tern must root what it keeps of it.

use std::rc::Rc;

use super::Vm;
use super::class::Layout;
use super::error::{ExcKind, PyError, TraceEntry, VmResult, error, type_error};
use super::object::Object;
use super::ops::too_deep;
use super::value::{Args, ObjRef, Value};

/// What an instance of an exception class holds besides its attributes.
#[derive(Debug)]
pub struct ExcData {
    /// The arguments it was created with, a tuple.
    pub args: Value,
    pub cause: Value,
    pub context: Value,
    pub suppress_context: bool,
    /// Where it has been, the innermost frame first.
    pub traceback: Vec<TraceEntry>,
    /// For a `NameError` or `AttributeError` of the machine: the frame that raised it.
    pub frame: Option<Box<FrameNames>>,
}

/// What the suggestion "Did you mean" needs of the frame where a name was not found.
#[derive(Clone, Debug)]
pub struct FrameNames {
    /// The module of the frame, for its globals.
    pub module: u32,
    /// The locals that had a value.
    pub locals: Vec<Rc<str>>,
    /// The value of the local `self`, if any.
    pub self_value: Value,
}

impl ExcData {
    fn new(args: Value) -> Box<ExcData> {
        Box::new(ExcData {
            args,
            cause: Value::None,
            context: Value::None,
            suppress_context: false,
            traceback: Vec::new(),
            frame: None,
        })
    }

    pub fn traceback_bytes(&self) -> usize {
        size_of::<ExcData>() + self.traceback.capacity() * size_of::<TraceEntry>()
    }

    /// The values it keeps alive.
    pub fn values(&self) -> impl Iterator<Item = Value> {
        let self_value = self
            .frame
            .as_ref()
            .map_or(Value::Undefined, |f| f.self_value);
        [self.args, self.cause, self.context, self_value].into_iter()
    }

    pub(super) fn values_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        let self_value = self.frame.as_mut().map(|f| &mut f.self_value);
        [&mut self.args, &mut self.cause, &mut self.context]
            .into_iter()
            .chain(self_value)
    }
}

/// The message of a bad `except` clause.
const CANNOT_CATCH: &str = "catching classes that do not inherit from BaseException is not allowed";

impl Vm {
    pub(super) fn exception(&self, value: Value) -> Option<&ExcData> {
        self.instance(value)?.exc.as_deref()
    }

    pub(super) fn exception_mut(&mut self, value: Value) -> Option<&mut ExcData> {
        self.instance_mut(value)?.exc.as_deref_mut()
    }

    /// The built-in exception that an instance is an instance of, or derives from.
    pub(super) fn exception_kind(&self, value: Value) -> Option<ExcKind> {
        match self.class(self.instance(value)?.class).layout {
            Layout::Exception(kind) => Some(kind),
            _ => None,
        }
    }

    pub(super) fn exception_args(&self, value: Value) -> Vec<Value> {
        let args = self.exception(value).map(|e| e.args);
        match args.and_then(|args| self.heap.object(args)) {
            Some(Object::Tuple(items)) => items.to_vec(),
            _ => Vec::new(),
        }
    }

    // ----- Creating -----

    /// What calling an exception class gives.
    pub(super) fn construct_exception(
        &mut self,
        class: ObjRef,
        kind: ExcKind,
        mut args: Args,
    ) -> VmResult<Value> {
        // The keyword arguments that the class takes, stored as attributes.
        let keywords: &[&'static str] = if kind.is_a(ExcKind::AttributeError) {
            &["name", "obj"]
        } else if kind.is_a(ExcKind::NameError) {
            &["name"]
        } else if kind.is_a(ExcKind::ImportError) {
            &["name", "path"]
        } else {
            &[]
        };
        let given: Vec<(&str, Value)> = keywords
            .iter()
            .filter_map(|&name| args.keyword(name).map(|value| (name, value)))
            .collect();
        if let Some((keyword, _)) = args.keywords.first() {
            // The classes with keyword arguments of their own word it as the built-in that
            // parses them does.
            let message = if kind.is_a(ExcKind::AttributeError) {
                format!("AttributeError() got an unexpected keyword argument '{keyword}'")
            } else if kind.is_a(ExcKind::NameError) {
                format!("NameError() got an unexpected keyword argument '{keyword}'")
            } else if kind.is_a(ExcKind::ImportError) {
                format!("ImportError() got an unexpected keyword argument '{keyword}'")
            } else {
                let name = &self.class(class).name;
                format!("{name}() takes no keyword arguments")
            };
            return Err(type_error(message));
        }

        let mut class = class;
        // `OSError` picks its subclass from the number of the error.
        if class == self.exc_types[ExcKind::OSError as usize]
            && (2..=5).contains(&args.positional.len())
            && let Value::Int(number) = args.positional[0]
        {
            let subclass = match number {
                2 => Some(ExcKind::FileNotFoundError),
                1 | 13 => Some(ExcKind::PermissionError),
                17 => Some(ExcKind::FileExistsError),
                20 => Some(ExcKind::NotADirectoryError),
                21 => Some(ExcKind::IsADirectoryError),
                110 => Some(ExcKind::TimeoutError),
                _ => None,
            };
            if let Some(subclass) = subclass {
                class = self.exc_types[subclass as usize];
            }
        }
        let all = std::mem::take(&mut args.positional);
        let mut kept = all.clone();
        if kind.is_a(ExcKind::OSError)
            && (3..=5).contains(&all.len())
            && !matches!(all[2], Value::None)
        {
            kept.truncate(2);
        }
        let tuple = self.tuple(kept);
        let value = self.new_instance(class, Some(ExcData::new(tuple)));
        self.initial_attributes(value, kind, &all);
        for (name, given) in given {
            self.set_instance_attribute(value, name, given);
        }
        Ok(value)
    }

    /// What `BaseException.__init__` does with the arguments it is given.
    pub(super) fn exception_init(&mut self, value: Value, args: &[Value]) {
        let Some(kind) = self.exception_kind(value) else {
            return;
        };
        let tuple = self.tuple(args.to_vec());
        if let Some(data) = self.exception_mut(value) {
            data.args = tuple;
        }
        // The others set their attributes when the object is made, from more than the arguments.
        let set_again = [
            ExcKind::OSError,
            ExcKind::AttributeError,
            ExcKind::NameError,
            ExcKind::ImportError,
        ];
        if !set_again.iter().any(|&other| kind.is_a(other)) {
            self.initial_attributes(value, kind, args);
        }
    }

    /// The attributes that some exceptions have from the start.
    fn initial_attributes(&mut self, value: Value, kind: ExcKind, args: &[Value]) {
        let first = args.first().copied().unwrap_or(Value::None);
        if kind.is_a(ExcKind::StopIteration) {
            self.set_instance_attribute(value, "value", first);
        } else if kind.is_a(ExcKind::SystemExit) {
            let code = match args.len() {
                0 | 1 => first,
                _ => self.tuple(args.to_vec()),
            };
            self.set_instance_attribute(value, "code", code);
        } else if kind.is_a(ExcKind::OSError) {
            let (number, text, file) = if (2..=5).contains(&args.len()) {
                let file = args.get(2).copied().unwrap_or(Value::None);
                (args[0], args[1], file)
            } else {
                (Value::None, Value::None, Value::None)
            };
            // The fourth argument is Windows' own error number; the fifth, a second file.
            let second = match args.len() {
                5 => args[4],
                _ => Value::None,
            };
            self.set_instance_attribute(value, "errno", number);
            self.set_instance_attribute(value, "strerror", text);
            self.set_instance_attribute(value, "filename", file);
            self.set_instance_attribute(value, "filename2", second);
        } else if kind.is_a(ExcKind::ImportError) {
            let message = if args.len() == 1 { first } else { Value::None };
            self.set_instance_attribute(value, "msg", message);
            self.set_instance_attribute(value, "name", Value::None);
            self.set_instance_attribute(value, "path", Value::None);
        } else if kind.is_a(ExcKind::AttributeError) {
            self.set_instance_attribute(value, "name", Value::None);
            self.set_instance_attribute(value, "obj", Value::None);
        } else if kind.is_a(ExcKind::NameError) {
            self.set_instance_attribute(value, "name", Value::None);
        }
    }

    /// The exception object of an error, built now if it has none yet.
    pub(super) fn materialize(&mut self, e: &mut PyError) -> Value {
        if !e.value.is_undefined() {
            return e.value;
        }
        let args = if !e.payload.is_undefined() {
            vec![e.payload]
        } else if e.message.is_empty() {
            Vec::new()
        } else {
            vec![self.string(e.message.as_str())]
        };
        let tuple = self.tuple(args.clone());
        let mut data = ExcData::new(tuple);
        data.traceback = std::mem::take(&mut e.traceback);
        data.frame = e.frame.take();
        let class = self.exc_types[e.kind as usize];
        let traced = data.traceback.len() * size_of::<TraceEntry>();
        let value = self.new_instance(class, Some(data));
        self.heap.grew(traced);
        self.initial_attributes(value, e.kind, &args);
        if let Some(missing) = e.missing.take() {
            let name = self.string(missing.name);
            self.set_instance_attribute(value, "name", name);
            if let Some(object) = missing.object {
                self.set_instance_attribute(value, "obj", object);
            }
        }
        e.value = value;
        value
    }

    /// The error that throws an exception object.
    pub(super) fn raised(&self, value: Value) -> Box<PyError> {
        let kind = self.exception_kind(value).unwrap_or(ExcKind::BaseException);
        let mut e = error(kind, "");
        e.value = value;
        e
    }

    /// An exception instance from what `raise` was given: an instance, or a class that is called.
    /// The caller keeps `value` rooted.
    fn exception_from(&mut self, value: Value, refusal: &str) -> VmResult<Value> {
        if self.exception(value).is_some() {
            return Ok(value);
        }
        match self.as_class(value) {
            Some((_, class)) if matches!(class.layout, Layout::Exception(_)) => {
                let name = class.name.clone();
                let made = self.call_value(value, &[])?;
                if self.exception(made).is_none() {
                    return Err(type_error(format!(
                        "calling {name} should have returned an instance of BaseException, not {}",
                        self.type_name(made)
                    )));
                }
                Ok(made)
            }
            _ => Err(type_error(refusal)),
        }
    }

    // ----- The instructions -----

    /// The error that the `raise` statement throws; the exception and the cause, `argc` of them, are
    /// on top of the stack.
    pub(super) fn raise_statement(&mut self, argc: u8) -> VmResult<Box<PyError>> {
        if argc == 0 {
            let current = self.current_exception();
            if matches!(current, Value::None) {
                return Err(error(
                    ExcKind::RuntimeError,
                    "No active exception to reraise",
                ));
            }
            return Ok(self.reraised(current));
        }
        let n = self.stack.len();
        let first = n - usize::from(argc);
        let refusal = "exceptions must derive from BaseException";
        // Both stay on the stack, rooted, while classes are called.
        let exception = self.exception_from(self.stack[first], refusal)?;
        self.stack[first] = exception;
        if argc == 2 {
            let mut cause = self.stack[n - 1];
            if !matches!(cause, Value::None) {
                let refusal = "exception causes must derive from BaseException";
                cause = self.exception_from(cause, refusal)?;
                self.stack[n - 1] = cause;
            }
            if let Some(data) = self.exception_mut(exception) {
                data.cause = cause;
                data.suppress_context = true;
            }
        }
        self.stack.truncate(first);
        Ok(self.raised(exception))
    }

    /// The error that carries on with an exception already raised: the frame is not added to its
    /// traceback again, and its context stays.
    pub(super) fn reraised(&self, value: Value) -> Box<PyError> {
        let mut e = self.raised(value);
        e.reraise = true;
        e.in_context = true;
        e
    }

    /// Whether the clause `except typ:` catches the exception.
    pub(super) fn exception_matches(&self, exception: Value, typ: Value) -> VmResult<bool> {
        let catchable = |value: Value| match self.as_class(value) {
            Some((r, class)) if matches!(class.layout, Layout::Exception(_)) => Ok(r),
            _ => Err(type_error(CANNOT_CATCH)),
        };
        let classes = match self.heap.object(typ) {
            Some(Object::Tuple(items)) => items
                .iter()
                .inspect(|_| {
                    // A stop is raised before the next instruction.
                    self.heap.charge(1);
                })
                .map(|&item| catchable(item))
                .collect::<VmResult<Vec<ObjRef>>>()?,
            _ => vec![catchable(typ)?],
        };
        let actual = self.class_of(exception);
        Ok(classes.iter().any(|&class| self.is_subclass(actual, class)))
    }

    // ----- Context -----

    /// The exception that is being handled: that of the running generator, or of its callers when
    /// it handles none.
    pub(super) fn current_exception(&self) -> Value {
        std::iter::once(&self.handled)
            .chain(self.outer_handled.iter().rev())
            .copied()
            .find(|value| !matches!(value, Value::None))
            .unwrap_or(Value::None)
    }

    /// Gives a new error the exception being handled as its `__context__`, as CPython does at the
    /// moment of raising.
    pub(super) fn attach_context(&mut self, e: &mut PyError) {
        if !e.in_context {
            self.attach_context_of(e, self.current_exception());
        }
    }

    /// The same with `handled` as the exception being handled.
    pub(super) fn attach_context_of(&mut self, e: &mut PyError, handled: Value) {
        e.in_context = true;
        if matches!(handled, Value::None) {
            return;
        }
        let value = self.materialize(e);
        if value.identical(handled) {
            return;
        }
        // Cut the chain where it comes back to the new exception, so that it does not turn into a
        // cycle. `slow` follows at half speed, to stop on a cycle that was already there.
        let (mut at, mut slow, mut advance) = (handled, handled, false);
        while let Some(context) = self.exception(at).map(|d| d.context) {
            if matches!(context, Value::None) {
                break;
            }
            if context.identical(value) {
                if let Some(data) = self.exception_mut(at) {
                    data.context = Value::None;
                }
                break;
            }
            at = context;
            if at.identical(slow) {
                break;
            }
            if advance {
                slow = self.exception(slow).map_or(Value::None, |d| d.context);
            }
            advance = !advance;
        }
        if let Some(data) = self.exception_mut(value) {
            data.context = handled;
        }
    }

    // ----- Printing -----

    /// `str()` of an exception.
    pub(super) fn exception_str(&mut self, value: Value) -> VmResult<String> {
        let Value::Obj(r) = value else {
            return Ok(String::new());
        };
        // An exception that is its own argument has no end.
        if self.repr_stack.contains(&r) || self.repr_stack.len() >= super::ops::DEPTH_LIMIT as usize
        {
            return Err(too_deep());
        }
        self.repr_stack.push(r);
        let text = self.exception_text(value);
        self.repr_stack.pop();
        text
    }

    /// `repr()` of an exception: its class and arguments.
    pub(super) fn exception_repr(&mut self, value: Value) -> VmResult<String> {
        let name = self.class(self.class_of(value)).name.clone();
        let args = self.exception_args(value);
        Ok(format!("{name}({})", self.repr_items(&args)?))
    }

    fn exception_text(&mut self, value: Value) -> VmResult<String> {
        let kind = self.exception_kind(value).unwrap_or(ExcKind::BaseException);
        let args = self.exception_args(value);
        if kind.is_a(ExcKind::KeyError) && args.len() == 1 {
            return self.repr_of(args[0]);
        }
        if kind.is_a(ExcKind::OSError) {
            let of = |vm: &Vm, name| {
                vm.instance_attribute(value, name)
                    .filter(|v| !matches!(v, Value::None))
            };
            if let (Some(number), Some(text)) = (of(self, "errno"), of(self, "strerror")) {
                let file = of(self, "filename");
                let second = of(self, "filename2");
                let number = self.str_of(number)?;
                let mut out = format!("[Errno {number}] {}", self.str_of(text)?);
                if let Some(file) = file {
                    out.push_str(": ");
                    out.push_str(&self.repr_of(file)?);
                    if let Some(second) = second {
                        out.push_str(" -> ");
                        out.push_str(&self.repr_of(second)?);
                    }
                }
                return Ok(out);
            }
        }
        match args[..] {
            [] => Ok(String::new()),
            [only] => {
                let roots = self.root_all(&[only]);
                let text = self.str_of(only);
                self.roots.truncate(roots);
                text
            }
            _ => {
                let args = self.exception(value).map_or(Value::None, |d| d.args);
                let roots = self.root_all(&[args]);
                let text = self.repr_of(args);
                self.roots.truncate(roots);
                text
            }
        }
    }

    // ----- Attributes -----

    /// The attributes of every exception; the others are in the dictionary of the instance.
    pub(super) fn exception_attribute(&self, object: Value, name: &str) -> Option<Value> {
        let data = self.exception(object)?;
        match name {
            "args" => Some(data.args),
            "__cause__" => Some(data.cause),
            "__context__" => Some(data.context),
            "__suppress_context__" => Some(Value::Bool(data.suppress_context)),
            _ => None,
        }
    }

    /// Sets one of those attributes; false when `name` is not one of them.
    pub(super) fn set_exception_attribute(
        &mut self,
        object: Value,
        name: &str,
        value: Value,
    ) -> VmResult<bool> {
        let chained = |vm: &Vm, what: &str| {
            if matches!(value, Value::None) || vm.exception(value).is_some() {
                Ok(())
            } else {
                Err(type_error(format!(
                    "exception {what} must be None or derive from BaseException"
                )))
            }
        };
        match name {
            "args" => {
                let items = self.sequence_items(value)?;
                let tuple = self.tuple(items);
                if let Some(data) = self.exception_mut(object) {
                    data.args = tuple;
                }
            }
            "__cause__" => {
                chained(self, "cause")?;
                if let Some(data) = self.exception_mut(object) {
                    data.cause = value;
                    data.suppress_context = true;
                }
            }
            "__context__" => {
                chained(self, "context")?;
                if let Some(data) = self.exception_mut(object) {
                    data.context = value;
                }
            }
            "__suppress_context__" => {
                let Value::Bool(flag) = value else {
                    return Err(type_error("attribute value type must be bool"));
                };
                if let Some(data) = self.exception_mut(object) {
                    data.suppress_context = flag;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
