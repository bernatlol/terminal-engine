//! What the modules of the standard library that are written in Tern need to look inside objects
//! and classes, which the language itself does not let a script do.

use std::any::Any;

use super::super::Vm;
use super::super::error::{ExcKind, VmResult, error, type_error};
use super::super::object::{Iter, Object, TypeId};
use super::super::value::{Args, Native, ObjRef, Value};
use super::Attributes;

type R = VmResult<Value>;

/// The number that a member of an `IntEnum` stands for.
struct IntValue(i64);

impl Vm {
    /// The number of a member of an `IntEnum`; other values as they are.
    #[inline]
    pub(crate) fn unwrap_int(&self, value: Value) -> Value {
        match self.payload::<IntValue>(value) {
            Some(number) => Value::Int(number.0),
            None => value,
        }
    }

    pub(crate) fn int_value(&self, value: Value) -> Option<i64> {
        self.payload::<IntValue>(value).map(|number| number.0)
    }

    fn takes_int_value(&self, value: Value) -> bool {
        match self.instance(value) {
            Some(instance) => instance
                .payload
                .as_deref()
                .is_none_or(|payload| payload.is::<IntValue>()),
            None => false,
        }
    }

    /// `cls.__annotations__`: the annotations of the class body are evaluated when first asked
    /// for, as in CPython 3.14.
    pub(crate) fn class_annotations(&mut self, class: ObjRef) -> R {
        let symbol = self.symbols.intern("__annotations__");
        if let Some(made) = self.class(class).attrs.get(symbol) {
            return Ok(made);
        }
        let annotated = self.own_class_attribute(class, "__tern_annotated__");
        let pairs: Vec<(Value, Value)> = match annotated.and_then(|a| self.heap.object(a)) {
            Some(Object::Tuple(items)) => items
                .iter()
                .filter_map(|&item| match self.heap.object(item) {
                    Some(Object::Tuple(pair)) => Some((pair[0], pair[1])),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let module = self.class(class).module.clone();
        let result = self.new_dict();
        let roots = self.root_all(&[result, Value::Obj(class)]);
        for (name, source) in pairs {
            let source = self.heap.as_str(source).map(|t| t.to_string());
            let source = format!("__value__ = ({})\n", source.unwrap_or_default());
            let globals = self.globals_of(&module);
            let index = self.execute_snippet(&source, &module, globals)?;
            let value = self
                .module_global(index, "__value__")
                .unwrap_or(Value::None);
            self.dict_set(result, name, value)?;
        }
        self.roots.truncate(roots);
        if let Object::Class(data) = self.heap.get_mut(class) {
            data.attrs.set(symbol, result);
        }
        self.symbols.changed(symbol);
        Ok(result)
    }

    fn own_class_attribute(&self, class: ObjRef, name: &str) -> Option<Value> {
        let symbol = self.symbols.lookup(name)?;
        self.class(class).attrs.get(symbol)
    }

    /// The globals of a module that is loaded.
    fn globals_of(&mut self, module: &str) -> Vec<(std::rc::Rc<str>, Value)> {
        let found = self.loaded_module(module);
        let index = match found.and_then(|m| self.heap.object(m)) {
            Some(Object::Module(data)) => data.script,
            _ => None,
        };
        let Some(index) = index else {
            return Vec::new();
        };
        let data = &self.modules[index as usize];
        data.names
            .iter()
            .zip(&data.values)
            .filter(|(_, value)| !value.is_undefined())
            .map(|(name, &value)| (name.clone(), value))
            .collect()
    }

    /// Compiles and runs some code in a module of its own that starts with these globals.
    fn execute_snippet(
        &mut self,
        source: &str,
        name: &str,
        globals: Vec<(std::rc::Rc<str>, Value)>,
    ) -> VmResult<u32> {
        let program = crate::parser::parse(source, "<string>")
            .map_err(|errors| Box::new(errors[0].clone()))
            .and_then(|module| crate::compile::compile(&module));
        let program = match program {
            Ok(program) => program,
            Err(e) => return Err(error(ExcKind::SyntaxError, e.message.clone())),
        };
        let module = self.load_module_data(&program, name, "<string>", source, true);
        let index = self.module_index(module);
        // Rooted for the caller, which reads what the code left.
        self.roots.push(self.modules[index as usize].object);
        for (global, value) in globals {
            if &*global != "__name__" {
                self.set_module_global(index, &global, value);
            }
        }
        self.run_module(index)?;
        Ok(index)
    }
}

impl Vm {
    /// The work of [`copy_iterator`].
    fn copy_iterator(&mut self, source: Value, duplicate: Value) -> R {
        let Some(Object::Iter(iter)) = self.heap.object(source) else {
            return Err(type_error("expected an iterator"));
        };
        // What the new iterator keeps is rooted until the call ends.
        let mut state = match iter {
            &Iter::Seq { object, index } => Iter::Seq { object, index },
            &Iter::SeqReverse { object, left } => Iter::SeqReverse { object, left },
            &Iter::Str { string, position } => Iter::Str { string, position },
            &Iter::Range { next, step, left } => Iter::Range { next, step, left },
            &Iter::Enumerate { inner, count } => Iter::Enumerate { inner, count },
            Iter::Zip { inners, strict } => Iter::Zip {
                inners: inners.clone(),
                strict: *strict,
            },
            Iter::Map {
                function,
                inners,
                strict,
            } => Iter::Map {
                function: *function,
                inners: inners.clone(),
                strict: *strict,
            },
            &Iter::Filter { function, inner } => Iter::Filter { function, inner },
            &Iter::GetItem { object, index } => Iter::GetItem { object, index },
            &Iter::GetItemReverse { object, left } => Iter::GetItemReverse { object, left },
            &Iter::Deque {
                deque,
                index,
                version,
                reverse,
            } => Iter::Deque {
                deque,
                index,
                version,
                reverse,
            },
            &Iter::Done(kind) => Iter::Done(kind),
            // Over a dictionary or a set, the copy walks a list of what is left, as in CPython.
            &Iter::Dict {
                dict,
                kind,
                position,
                size,
                left,
            } => {
                let walk = Iter::Dict {
                    dict,
                    kind,
                    position,
                    size,
                    left,
                };
                return self.copy_of_remaining(walk, duplicate);
            }
            &Iter::DictReverse {
                dict,
                kind,
                position,
                size,
            } => {
                let walk = Iter::DictReverse {
                    dict,
                    kind,
                    position,
                    size,
                };
                return self.copy_of_remaining(walk, duplicate);
            }
            &Iter::Set {
                set,
                position,
                size,
            } => {
                let walk = Iter::Set {
                    set,
                    position,
                    size,
                };
                return self.copy_of_remaining(walk, duplicate);
            }
        };
        if !matches!(duplicate, Value::None) {
            let mut inside: Vec<&mut Value> = Vec::new();
            let mut held: Option<(&mut ObjRef, Value)> = None;
            match &mut state {
                Iter::Seq { object, .. } | Iter::SeqReverse { object, .. } => {
                    let value = Value::Obj(*object);
                    held = Some((object, value));
                }
                Iter::Str { .. } | Iter::Range { .. } | Iter::Done(_) => {}
                Iter::Enumerate { inner, .. } => inside.push(inner),
                Iter::Zip { inners, .. } => inside.extend(inners.iter_mut()),
                Iter::Map {
                    function, inners, ..
                } => {
                    inside.push(function);
                    inside.extend(inners.iter_mut());
                }
                Iter::Filter { function, inner } => inside.extend([function, inner]),
                Iter::GetItem { object, .. } | Iter::GetItemReverse { object, .. } => {
                    inside.push(object);
                }
                Iter::Deque { deque, .. } => {
                    let value = Value::Obj(*deque);
                    held = Some((deque, value));
                }
                Iter::Dict { .. } | Iter::DictReverse { .. } | Iter::Set { .. } => {}
            }
            // Rooted before any is copied: copying one can run code that moves the source on and
            // drops what it walked.
            self.roots.extend(inside.iter().map(|value| **value));
            self.roots.extend(held.iter().map(|&(_, value)| value));
            for value in inside {
                *value = self.call_value(duplicate, &[*value])?;
                self.roots.push(*value);
            }
            if let Some((object, value)) = held {
                // The iterator reads it as what it was.
                let kind = self.type_of(value);
                let copy = self.call_value(duplicate, &[value])?;
                match copy {
                    Value::Obj(r) if self.type_of(copy) == kind => *object = r,
                    _ => return Err(type_error("the copy of a container is of another type")),
                }
                self.roots.push(copy);
            }
        }
        // The copy of a deque has its own count of changes.
        if let Iter::Deque { deque, version, .. } = &mut state {
            *version = self.deque(Value::Obj(*deque)).map_or(0, |d| d.version);
        }
        Ok(self.heap.value(Object::Iter(state)))
    }

    /// An iterator over a list of what `walk` has left to give, copied by `duplicate`.
    fn copy_of_remaining(&mut self, walk: Iter, duplicate: Value) -> R {
        let walk = self.heap.value(Object::Iter(walk));
        self.roots.push(walk);
        let list = self.list(Vec::new());
        self.roots.push(list);
        self.extend(list, walk)?;
        let list = match duplicate {
            Value::None => list,
            _ => self.call_value(duplicate, &[list])?,
        };
        self.roots.push(list);
        self.iterator(list)
    }
}

fn class_argument(vm: &Vm, value: Value) -> VmResult<ObjRef> {
    match vm.as_class(value) {
        Some((class, _)) => Ok(class),
        None => Err(type_error(format!(
            "expected a class, not '{}'",
            vm.type_name(value)
        ))),
    }
}

/// The class that a helper is about to change: one of the program, since a script can call these
/// functions too and the built-in classes are shared by all the code.
fn own_class_argument(vm: &Vm, value: Value) -> VmResult<ObjRef> {
    let class = class_argument(vm, value)?;
    if vm.class(class).builtin {
        return Err(type_error(format!(
            "cannot set attributes of immutable type '{}'",
            vm.class(class).name
        )));
    }
    Ok(class)
}

/// `_namespace(cls)`: what its body left, in order, as pairs.
fn namespace(vm: &mut Vm, args: Args) -> R {
    let class = class_argument(vm, args.get(0))?;
    let entries: Vec<_> = {
        let data = vm.class(class);
        data.attrs.names().zip(data.attrs.values()).collect()
    };
    let pairs = entries
        .into_iter()
        .map(|(symbol, value)| {
            let name = vm.symbols.name(symbol).clone();
            let name = vm.string(name);
            vm.tuple(vec![name, value])
        })
        .collect();
    Ok(vm.list(pairs))
}

/// `_own(cls, name, default=None)`: an attribute of the class itself, not of its bases.
fn own(vm: &mut Vm, args: Args) -> R {
    let class = class_argument(vm, args.get(0))?;
    let name = vm.attribute_name(args.get(1))?;
    let missing = args.positional.get(2).copied().unwrap_or(Value::None);
    Ok(vm.own_class_attribute(class, &name).unwrap_or(missing))
}

/// `_mro(cls)`: the class and then its ancestors.
fn mro(vm: &mut Vm, args: Args) -> R {
    let class = class_argument(vm, args.get(0))?;
    let ancestors = vm.class(class).mro.iter().map(|&c| Value::Obj(c)).collect();
    Ok(vm.tuple(ancestors))
}

/// `_new(cls)`: an object of the class without running `__init__`.
fn new(vm: &mut Vm, args: Args) -> R {
    let class = class_argument(vm, args.get(0))?;
    match vm.class(class).layout {
        super::super::class::Layout::Object => Ok(vm.new_instance(class, None)),
        super::super::class::Layout::Exception(kind) => vm.construct_exception(
            class,
            kind,
            Args {
                positional: args.positional[1..].to_vec(),
                keywords: Vec::new(),
            },
        ),
        _ => Err(type_error(format!(
            "cannot copy '{}' objects",
            vm.class(class).name
        ))),
    }
}

/// `_attributes(obj)`: the names and values of its dictionary, in order.
fn attributes(vm: &mut Vm, args: Args) -> R {
    let entries: Vec<_> = match vm.instance(args.get(0)) {
        Some(instance) => instance
            .attrs
            .names()
            .zip(instance.attrs.values())
            .collect(),
        None => Vec::new(),
    };
    let pairs = entries
        .into_iter()
        .map(|(symbol, value)| {
            let name = vm.symbols.name(symbol).clone();
            let name = vm.string(name);
            vm.tuple(vec![name, value])
        })
        .collect();
    Ok(vm.list(pairs))
}

/// `_setattr(obj, name, value)`: writes without asking `__setattr__`.
fn set_attribute(vm: &mut Vm, args: Args) -> R {
    let name = vm.attribute_name(args.get(1))?;
    vm.generic_set_attribute(args.get(0), &name, args.get(2))?;
    Ok(Value::None)
}

/// `_execute(source, globals)`: runs some code and gives its globals.
fn execute(vm: &mut Vm, args: Args) -> R {
    let Some(source) = vm.text(args.get(0)) else {
        return Err(type_error("_execute() takes the source as a string"));
    };
    let globals: Vec<(Value, Value)> = match vm.heap.object(args.get(1)) {
        Some(Object::Dict(dict)) => dict.iter().collect(),
        _ => Vec::new(),
    };
    let globals = globals
        .into_iter()
        .filter_map(|(k, v)| Some((vm.heap.as_str(k)?.into_rc(), v)))
        .collect();
    let index = vm.execute_snippet(&source, "__main__", globals)?;
    let data = &vm.modules[index as usize];
    let entries: Vec<_> = data
        .names
        .iter()
        .zip(&data.values)
        .filter(|(_, value)| !value.is_undefined())
        .map(|(name, &value)| (name.clone(), value))
        .collect();
    let result = vm.new_dict();
    for (name, value) in entries {
        let name = vm.string(name);
        vm.dict_set(result, name, value)?;
    }
    Ok(result)
}

/// `_set_meta(cls, meta)`: the special methods of `meta` answer for the class itself.
fn set_meta(vm: &mut Vm, args: Args) -> R {
    let class = own_class_argument(vm, args.get(0))?;
    let meta = own_class_argument(vm, args.get(1))?;
    if let Object::Class(data) = vm.heap.get_mut(class) {
        data.meta = Some(meta);
    }
    Ok(Value::None)
}

/// `_add_base(cls, base)`: makes `isinstance` and `issubclass` see the built-in `base` too.
fn add_base(vm: &mut Vm, args: Args) -> R {
    let class = own_class_argument(vm, args.get(0))?;
    let base = class_argument(vm, args.get(1))?;
    let object = vm.types[TypeId::Object as usize];
    if let Object::Class(data) = vm.heap.get_mut(class)
        && !data.mro.contains(&base)
    {
        let mut mro: Vec<ObjRef> = data.mro.iter().copied().filter(|&c| c != object).collect();
        mro.extend([base, object]);
        data.mro = mro.into_boxed_slice();
    }
    Ok(Value::None)
}

/// `_set_int(obj, value)`: the number an `IntEnum` member stands for.
fn set_int(vm: &mut Vm, args: Args) -> R {
    let value = vm.index_arg(args.get(1))?;
    // Never in the place of what the interpreter keeps in an object.
    if !vm.takes_int_value(args.get(0)) {
        return Err(type_error("_set_int() takes a new object"));
    }
    let payload: Box<dyn Any> = Box::new(IntValue(value));
    vm.set_payload(args.get(0), payload);
    Ok(Value::None)
}

/// `_copy_attributes(wrapper, wrapped)`: the attributes set on a function go to another, as
/// `functools.update_wrapper` does with their dictionaries.
fn copy_attributes(vm: &mut Vm, args: Args) -> R {
    let entries: Vec<(Value, Value)> = match vm.heap.object(args.get(1)) {
        Some(Object::Function(function)) => function
            .attributes
            .as_ref()
            .map_or_else(Vec::new, |a| a.iter().collect()),
        _ => Vec::new(),
    };
    for (name, value) in entries {
        let name = vm.attribute_name(name)?;
        vm.generic_set_attribute(args.get(0), &name, value)?;
    }
    Ok(Value::None)
}

/// `_method_parts(method)`: the function of a method of an object and the object.
fn method_parts(vm: &mut Vm, args: Args) -> R {
    match vm.heap.object(args.get(0)) {
        Some(&Object::BoundMethod { receiver, function }) => Ok(vm.tuple(vec![function, receiver])),
        _ => Err(type_error("expected a method")),
    }
}

/// `_bind(function, object)`: the method of the object that runs the function.
fn bind(vm: &mut Vm, args: Args) -> R {
    let (function, receiver) = (args.get(0), args.get(1));
    // The functions of the interpreter take their receiver for granted.
    if !matches!(vm.heap.object(function), Some(Object::Function(_))) {
        return Err(type_error("expected a function"));
    }
    Ok(vm.heap.value(Object::BoundMethod { receiver, function }))
}

/// `_copy_native(object)`: the copy of an object whose state the interpreter keeps, or
/// `NotImplemented` for the others. A pattern and a match never change, so they are their own
/// copies; a `random.Random` gets its generator, and its attributes are left to the caller.
fn copy_native(vm: &mut Vm, args: Args) -> R {
    let object = args.get(0);
    if vm.is_fixed_pattern(object) {
        return Ok(object);
    }
    let Some(generator) = vm.copied_generator(object) else {
        return Ok(vm.not_implemented);
    };
    let class = vm.class_of(object);
    let copy = vm.new_instance(class, None);
    vm.set_payload(copy, generator);
    Ok(copy)
}

/// `_copy_iterator(iterator, duplicate)`: an iterator that goes on from where this one is, or
/// `NotImplemented` for what is not an iterator of a built-in. With `duplicate`, what it walks is
/// what that function gives for it.
fn copy_iterator(vm: &mut Vm, args: Args) -> R {
    let (source, duplicate) = (args.get(0), args.get(1));
    if !matches!(vm.heap.object(source), Some(Object::Iter(_))) {
        return Ok(vm.not_implemented);
    }
    vm.copy_iterator(source, duplicate)
}

/// `_annotated(cls)`: the names annotated in the class body, each with the text of its
/// annotation.
fn annotated(vm: &mut Vm, args: Args) -> R {
    let class = class_argument(vm, args.get(0))?;
    match vm.own_class_attribute(class, "__tern_annotated__") {
        Some(value) => Ok(value),
        None => Ok(vm.tuple(Vec::new())),
    }
}

macro_rules! table {
    ($($name:literal => $func:path),* $(,)?) => {
        static FUNCTIONS: &[Native] = &[$(Native { name: $name, func: $func }),*];
    };
}

table! {
    "_namespace" => namespace, "_own" => own, "_mro" => mro, "_new" => new,
    "_attributes" => attributes, "_setattr" => set_attribute, "_execute" => execute,
    "_set_meta" => set_meta, "_add_base" => add_base, "_set_int" => set_int,
    "_annotated" => annotated, "_copy_attributes" => copy_attributes,
    "_method_parts" => method_parts, "_bind" => bind, "_copy_native" => copy_native,
    "_copy_iterator" => copy_iterator,
}

pub(super) fn reflection(_vm: &mut Vm) -> Attributes {
    super::natives(FUNCTIONS)
}
