//! The calling convention. A call finds `[callee, argument...]` on top of the stack; keyword values
//! come last. A Tern function gets a frame whose locals start at the first argument.

use std::rc::Rc;

use crate::bytecode::Suspends;

use super::class::Layout;
use super::code::Code;
use super::containers::reserve;
use super::error::{ExcKind, VmResult, error, type_error};
use super::model::CALL_CHAIN_LIMIT;
use super::object::Object;
use super::special::Special;
use super::value::{Args, Native, ObjRef, Value};
use super::{Frame, Ret, Vm};

/// `'a'`, `'a' and 'b'`, `'a', 'b', and 'c'`.
fn name_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [a] => format!("'{a}'"),
        [a, b] => format!("'{a}' and '{b}'"),
        [first @ .., last] => {
            let first: Vec<String> = first.iter().map(|n| format!("'{n}'")).collect();
            format!("{}, and '{last}'", first.join(", "))
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

impl Vm {
    /// Calls the value below the `argc` arguments; the last `names.len()` of them are keywords.
    /// A native function leaves its result on the stack; a Tern function only gets its frame.
    pub(super) fn call(&mut self, argc: usize, names: &[Rc<str>]) -> VmResult<()> {
        let callee_at = self.stack.len() - argc - 1;
        // Some callables only stand for another one, which may stand for a third.
        for _ in 0..CALL_CHAIN_LIMIT {
            match self.stack[callee_at] {
                Value::Native(native) => return self.call_native(native, callee_at, names),
                Value::Obj(r) => match self.heap.get(r) {
                    Object::Function(function) => {
                        let (code, module) = (function.code.clone(), function.module);
                        return self.call_function(code, module, callee_at, names, false);
                    }
                    &Object::BoundMethod { receiver, function } => {
                        self.stack[callee_at] = function;
                        self.stack.insert(callee_at + 1, receiver);
                    }
                    &Object::StaticMethod(function) => self.stack[callee_at] = function,
                    &Object::MethodDescriptor {
                        native,
                        class,
                        arguments,
                    } => {
                        self.check_descriptor_call(native, class, arguments, callee_at, names)?;
                        return self.call_native(native, callee_at, names);
                    }
                    // A class with a class of its own that says what calling it does.
                    Object::Class(class)
                        if class.meta.is_some_and(|meta| {
                            self.class_special(meta, Special::Call).is_some()
                        }) =>
                    {
                        let meta = class.meta.expect("just seen");
                        let method = self.class_special(meta, Special::Call).expect("seen");
                        let (callable, receiver) = self.bind_member(method, Value::Obj(r), meta)?;
                        self.stack[callee_at] = callable;
                        if !receiver.is_undefined() {
                            self.stack.insert(callee_at + 1, receiver);
                        }
                    }
                    Object::Class(class)
                        if !class.builtin || matches!(class.layout, Layout::Native(_)) =>
                    {
                        return self.instantiate(r, callee_at, names);
                    }
                    Object::Class(_) => {
                        let args = self.arguments(callee_at, names);
                        let roots = self.roots.len();
                        let result = self.construct(r, args);
                        self.roots.truncate(roots);
                        self.stack.truncate(callee_at);
                        self.stack.push(result?);
                        return Ok(());
                    }
                    Object::Instance(_) | Object::Tuple(_) => {
                        let Some(class) = self.instance_class(Value::Obj(r)) else {
                            return Err(self.not_callable(Value::Obj(r)));
                        };
                        let Some(method) = self.class_special(class, Special::Call) else {
                            return Err(self.not_callable(Value::Obj(r)));
                        };
                        let (callable, receiver) =
                            self.bind_member(method, Value::Obj(r), class)?;
                        self.stack[callee_at] = callable;
                        if !receiver.is_undefined() {
                            self.stack.insert(callee_at + 1, receiver);
                        }
                    }
                    _ => return Err(self.not_callable(Value::Obj(r))),
                },
                other => return Err(self.not_callable(other)),
            }
        }
        Err(error(
            ExcKind::RecursionError,
            "maximum recursion depth exceeded",
        ))
    }

    /// The error of a method of a native class that is called on anything but an object of the
    /// class or of one derived from it. It is what lets the function take its first argument for
    /// granted.
    pub(super) fn check_receiver(
        &self,
        native: &Native,
        class: ObjRef,
        object: Value,
    ) -> VmResult<()> {
        if self.is_subclass(self.class_of(object), class) {
            return Ok(());
        }
        Err(type_error(format!(
            "descriptor '{}' for '{}' objects doesn't apply to a '{}' object",
            native.name,
            self.class(class).name,
            self.type_name(object)
        )))
    }

    /// The checks of a call of a method or property function that was reached through its class:
    /// `Node.add(node, child)`.
    fn check_descriptor_call(
        &self,
        native: &Native,
        class: ObjRef,
        arguments: Option<u8>,
        callee_at: usize,
        names: &[Rc<str>],
    ) -> VmResult<()> {
        let method = || format!("{}.{}()", self.class(class).name, native.name);
        let given = self.stack.len() - callee_at - 1 - names.len();
        if given == 0 {
            return Err(type_error(format!(
                "unbound method {} needs an argument",
                method()
            )));
        }
        self.check_receiver(native, class, self.stack[callee_at + 1])?;
        let Some(takes) = arguments.map(usize::from) else {
            return Ok(());
        };
        if !names.is_empty() {
            return Err(type_error(format!(
                "{} takes no keyword arguments",
                method()
            )));
        }
        if given != takes {
            return Err(type_error(format!(
                "{} takes {takes} positional argument{} but {given} {} given",
                method(),
                plural(takes),
                if given == 1 { "was" } else { "were" }
            )));
        }
        Ok(())
    }

    pub(super) fn not_callable(&self, value: Value) -> Box<super::PyError> {
        type_error(format!(
            "'{}' object is not callable",
            self.type_name(value)
        ))
    }

    /// Turns the `[callable, receiver]` pair left by `LoadMethod` into an ordinary call, and returns
    /// the number of arguments.
    pub(super) fn method_arguments(&mut self, argc: usize) -> usize {
        let receiver_at = self.stack.len() - argc - 1;
        if self.stack[receiver_at].is_undefined() {
            self.stack.remove(receiver_at);
            argc
        } else {
            argc + 1
        }
    }

    pub(super) fn arguments(&self, callee_at: usize, names: &[Rc<str>]) -> Args {
        let keywords_at = self.stack.len() - names.len();
        Args {
            positional: self.stack[callee_at + 1..keywords_at].to_vec(),
            keywords: names
                .iter()
                .cloned()
                .zip(self.stack[keywords_at..].iter().copied())
                .collect(),
        }
    }

    fn call_native(
        &mut self,
        native: &'static Native,
        callee_at: usize,
        names: &[Rc<str>],
    ) -> VmResult<()> {
        let args = self.arguments(callee_at, names);
        // The originals stay on the stack, so the arguments are rooted while the function runs.
        // What it roots on the way is dropped here, also when it fails half way.
        let roots = self.roots.len();
        let result = (native.func)(self, args);
        self.roots.truncate(roots);
        self.stack.truncate(callee_at);
        self.stack.push(result?);
        Ok(())
    }

    pub(super) fn call_function(
        &mut self,
        code: Rc<Code>,
        module: u32,
        callee_at: usize,
        names: &[Rc<str>],
        init: bool,
    ) -> VmResult<()> {
        let base = callee_at + 1;
        let signature = &code.signature;
        let exact = names.is_empty()
            && signature.is_simple()
            && self.stack.len() - base == signature.positional() as usize;
        if !exact {
            self.bind(&code, callee_at, names)?;
        }
        let slots = code.slot_names.len();
        self.stack.resize(base + slots, Value::Undefined);
        if code.free != 0 {
            let first = base + slots - code.free as usize;
            if let Some(Object::Function(function)) = self.heap.object(self.stack[callee_at]) {
                for (i, &cell) in function.closure.iter().enumerate() {
                    self.stack[first + i] = Value::Obj(cell);
                }
            }
        }
        for &slot in &code.cells {
            let at = base + slot as usize;
            self.stack[at] = self.heap.value(Object::Cell(self.stack[at]));
        }
        self.tick()?;
        if code.suspends != Suspends::Never {
            self.make_generator(code, module, callee_at);
            // A generator is not what an `__init__` may give.
            return match init {
                true => self.check_init_result(self.stack[callee_at]),
                false => Ok(()),
            };
        }
        let function = self.stack[callee_at];
        self.enter(Frame {
            code,
            module,
            base,
            ip: 0,
            function,
            ret: if init { Ret::Init } else { Ret::Call },
        })
    }

    /// Rearranges the arguments of a call into the parameter slots, as Python does.
    fn bind(&mut self, code: &Code, callee_at: usize, names: &[Rc<str>]) -> VmResult<()> {
        let signature = &code.signature;
        let base = callee_at + 1;
        let positional = signature.positional() as usize;
        let posonly = signature.posonly as usize;
        let named = positional + signature.kwonly as usize;
        let given = self.stack.len() - base - names.len();
        let fail = |message: String| Err(type_error(format!("{}() {message}", code.qualname)));

        let mut values = vec![Value::Undefined; named];
        let taken = given.min(positional);
        values[..taken].copy_from_slice(&self.stack[base..base + taken]);

        let mut extra_keywords = Vec::new();
        let mut posonly_as_keyword = Vec::new();
        let keywords_at = self.stack.len() - names.len();
        for (i, name) in names.iter().enumerate() {
            let value = self.stack[keywords_at + i];
            let found = (posonly..named).find(|&p| code.slot_names[p] == *name);
            match found {
                Some(p) => {
                    if !values[p].is_undefined() {
                        return fail(format!("got multiple values for argument '{name}'"));
                    }
                    values[p] = value;
                }
                None if signature.kwarg => extra_keywords.push((name.clone(), value)),
                None if code.slot_names[..posonly].contains(name) => {
                    posonly_as_keyword.push(&**name);
                }
                None => return fail(format!("got an unexpected keyword argument '{name}'")),
            }
        }
        if !posonly_as_keyword.is_empty() {
            return fail(format!(
                "got some positional-only arguments passed as keyword arguments: '{}'",
                posonly_as_keyword.join(", ")
            ));
        }

        if given > positional && !signature.vararg {
            let defaults = signature.defaults as usize;
            let takes = if defaults == 0 {
                format!("{positional} positional argument{}", plural(positional))
            } else {
                format!(
                    "from {} to {positional} positional arguments",
                    positional - defaults
                )
            };
            let keyword_only = values[positional..]
                .iter()
                .filter(|v| !v.is_undefined())
                .count();
            let were = if keyword_only > 0 {
                format!(
                    "{given} positional argument{} (and {keyword_only} keyword-only argument{}) were",
                    plural(given),
                    plural(keyword_only)
                )
            } else if given == 1 {
                "1 was".to_string()
            } else {
                format!("{given} were")
            };
            return fail(format!("takes {takes} but {were} given"));
        }

        // Defaults of the function object.
        let (defaults, kwdefaults) = match self.heap.object(self.stack[callee_at]) {
            Some(Object::Function(f)) => (f.defaults.clone(), f.kwdefaults.clone()),
            _ => (Box::default(), Box::default()),
        };
        let required = positional - defaults.len();
        for (p, value) in values
            .iter_mut()
            .enumerate()
            .take(positional)
            .skip(required)
        {
            if value.is_undefined() {
                *value = defaults[p - required];
            }
        }
        let missing: Vec<&str> = (0..required)
            .filter(|&p| values[p].is_undefined())
            .map(|p| &*code.slot_names[p])
            .collect();
        if !missing.is_empty() {
            return fail(format!(
                "missing {} required positional argument{}: {}",
                missing.len(),
                plural(missing.len()),
                name_list(&missing)
            ));
        }
        for (k, &default) in kwdefaults.iter().enumerate() {
            let p = positional + k;
            if values[p].is_undefined() {
                values[p] = default;
            }
        }
        let missing: Vec<&str> = (positional..named)
            .filter(|&p| values[p].is_undefined())
            .map(|p| &*code.slot_names[p])
            .collect();
        if !missing.is_empty() {
            return fail(format!(
                "missing {} required keyword-only argument{}: {}",
                missing.len(),
                plural(missing.len()),
                name_list(&missing)
            ));
        }

        // The new containers are rooted as they are pushed, after the arguments they copy from.
        let roots = self.roots.len();
        if signature.vararg {
            let rest = if given > positional {
                self.stack[base + positional..base + given].to_vec()
            } else {
                Vec::new()
            };
            let rest = self.tuple(rest);
            self.roots.push(rest);
            values.push(rest);
        }
        if signature.kwarg {
            let dict = self.new_dict();
            self.roots.push(dict);
            for (name, value) in extra_keywords {
                let key = self.string(name.clone());
                if self.dict_get(dict, key)?.is_some() {
                    return fail(format!("got multiple values for keyword argument '{name}'"));
                }
                self.dict_set(dict, key, value)?;
            }
            values.push(dict);
        }
        self.roots.truncate(roots);
        self.stack.truncate(base);
        self.stack.append(&mut values);
        Ok(())
    }

    /// `f(*list, **dict)`: the stack holds the function, the positional arguments and the dictionary.
    /// The arguments are a list, or the iterable itself when it is the only one, as in `f(*it)`.
    pub(super) fn call_unpacked(&mut self) -> VmResult<()> {
        let n = self.stack.len();
        let (list, dict) = (self.stack[n - 2], self.stack[n - 1]);
        if !self.is_iterable(list) {
            return Err(type_error(format!(
                "{}() argument after * must be an iterable, not {}",
                self.callable_name(self.stack[n - 3]),
                self.type_name(list)
            )));
        }
        // Both stay rooted while their items are copied to the stack.
        let roots = self.roots.len();
        self.roots.extend([list, dict]);
        let positional = self.sequence_items(list)?;
        let entries: Vec<(Value, Value)> = match self.heap.object(dict) {
            Some(Object::Dict(dict)) => dict.iter().collect(),
            _ => Vec::new(),
        };
        let mut names = Vec::with_capacity(entries.len());
        for &(key, _) in &entries {
            match self.heap.as_str(key) {
                Some(name) => names.push(name.into_rc()),
                None => return Err(type_error("keywords must be strings")),
            }
        }
        self.stack.truncate(n - 2);
        let argc = positional.len() + entries.len();
        reserve(&mut self.stack, argc)?;
        self.stack.extend(positional);
        self.stack
            .extend(entries.into_iter().map(|(_, value)| value));
        self.roots.truncate(roots);
        self.call(argc, &names)
    }
}
