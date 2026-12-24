//! Making classes and instances of the program: what a `class` statement does, what calling a class
//! does, and `super()`.

use std::rc::Rc;

use super::Vm;
use super::class::{Attrs, Class, Layout};
use super::error::{ExcKind, VmResult, error, type_error};
use super::object::{Object, Super, TypeId};
use super::special::Special;
use super::value::{ObjRef, Value};

/// How many times `call` may unwrap a callable into the one behind it: a class whose `__call__` is
/// an instance of itself would never end.
pub(super) const CALL_CHAIN_LIMIT: usize = 1000;

impl Vm {
    /// The class that a `class` statement makes of what its body left in `namespace`. The caller
    /// keeps the base and the namespace rooted.
    pub(super) fn make_class(
        &mut self,
        name: &str,
        base: Option<Value>,
        namespace: Value,
    ) -> VmResult<ObjRef> {
        let base = match base {
            None => self.types[TypeId::Object as usize],
            Some(base) => self.base_class(base)?,
        };
        let data = self.class(base);
        let layout = data.layout;
        let meta = data.meta;
        let ancestors = data.mro.clone();
        let entries: Vec<(Value, Value)> = self.dict(namespace).iter().collect();

        let mut attrs = Attrs::default();
        let mut qualname: Rc<str> = name.into();
        let mut module: Rc<str> = "__main__".into();
        for (key, mut value) in entries {
            let Some(key) = self.heap.as_str(key) else {
                continue;
            };
            match &*key {
                "__qualname__" => {
                    match self.heap.as_str(value) {
                        Some(text) => qualname = text.into_rc(),
                        None => {
                            return Err(type_error(format!(
                                "type __qualname__ must be a str, not {}",
                                self.type_name(value)
                            )));
                        }
                    }
                    continue;
                }
                "__module__" => {
                    if let Some(text) = self.heap.as_str(value) {
                        module = text.into_rc();
                    }
                }
                // A plain function under this name receives the class that is being made.
                "__init_subclass__"
                    if matches!(self.heap.object(value), Some(Object::Function(_))) =>
                {
                    value = self.heap.value(Object::ClassMethod(value));
                }
                _ => {}
            }
            // As `__set_name__` of `property` does.
            if matches!(self.heap.object(value), Some(Object::Property(_))) {
                let named = self.string(key.to_string());
                if let Value::Obj(r) = value
                    && let Object::Property(property) = self.heap.get_mut(r)
                {
                    property.name = named;
                }
            }
            let symbol = self.symbols.intern(&key);
            attrs.set(symbol, value);
        }
        let doc = self.symbols.intern("__doc__");
        if attrs.get(doc).is_none() {
            attrs.set(doc, Value::None);
        }

        let size = attrs.size_in_bytes();
        self.classes_made += 1;
        let class = self.heap.alloc(Object::Class(Box::new(Class {
            name: name.into(),
            qualname,
            module,
            builtin: false,
            number: self.classes_made,
            layout,
            mro: Box::default(),
            attrs,
            meta,
        })));
        let mro: Vec<ObjRef> = std::iter::once(class)
            .chain(ancestors.iter().copied())
            .collect();
        if let Object::Class(data) = self.heap.get_mut(class) {
            data.mro = mro.into_boxed_slice();
        }
        self.heap.grew(size);
        Ok(class)
    }

    /// The class that a `class` statement names as base.
    fn base_class(&self, base: Value) -> VmResult<ObjRef> {
        let Some((r, class)) = self.as_class(base) else {
            return Err(type_error(format!(
                "a base class must be a class, not '{}'",
                self.type_name(base)
            )));
        };
        match class.layout {
            Layout::Object | Layout::Exception(_) | Layout::NamedTuple => Ok(r),
            Layout::Native(_) if self.native_spec(r).is_some_and(|s| s.subclassable) => Ok(r),
            Layout::Native(_) => Err(type_error(format!(
                "type '{}' is not an acceptable base type",
                class.name
            ))),
            Layout::Builtin(
                TypeId::Bool
                | TypeId::NoneType
                | TypeId::Range
                | TypeId::Slice
                | TypeId::Function
                | TypeId::BuiltinFunction
                | TypeId::Generator
                | TypeId::Coroutine
                | TypeId::CoroutineWrapper,
            ) => Err(type_error(format!(
                "type '{}' is not an acceptable base type",
                class.name
            ))),
            Layout::Builtin(_) => Err(type_error(format!(
                "Tern cannot subclass the built-in type '{}'",
                class.name
            ))),
        }
    }

    /// Lets the ancestors of a new class know about it. The caller keeps the class rooted.
    pub(super) fn init_subclass(&mut self, class: ObjRef) -> VmResult<()> {
        let symbol = self.special_names[Special::InitSubclass as usize];
        let found = self.class(class).mro[1..]
            .iter()
            .find_map(|&ancestor| self.class(ancestor).attrs.get(symbol));
        let Some(method) = found else {
            return Ok(());
        };
        let (callable, receiver) = self.bind_member(method, Value::Undefined, class)?;
        self.call_with(callable, receiver, &[], &[])?;
        Ok(())
    }

    /// Calls a class of the program: the value below the arguments on top of the stack.
    pub(super) fn instantiate(
        &mut self,
        class: ObjRef,
        callee_at: usize,
        names: &[Rc<str>],
    ) -> VmResult<()> {
        let mut init = self.class_special(class, Special::Init);
        let instance = match self.class(class).layout {
            Layout::Exception(kind) => {
                let mut args = self.arguments(callee_at, names);
                // With an `__init__` of its own, the keywords are its business.
                if init.is_some() {
                    args.keywords.clear();
                }
                // Making the object runs no code of the program.
                self.construct_exception(class, kind, args)?
            }
            Layout::NamedTuple => {
                let args = self.arguments(callee_at, names);
                let instance = self.new_named_tuple(class, &args)?;
                // The arguments went to the fields; an `__init__` of a subclass gets them too.
                instance
            }
            layout => {
                self.check_takes_arguments(class, init, callee_at)?;
                match layout {
                    Layout::Native(id) => {
                        let instance = self.new_native_instance(class, id)?;
                        // The constructor of the payload may have run code of the program that
                        // changed the class, and `__init__` was rooted by the class only: as
                        // after `__new__` in CPython, it is looked up now.
                        init = self.class_special(class, Special::Init);
                        self.check_takes_arguments(class, init, callee_at)?;
                        instance
                    }
                    _ => self.new_instance(class, None),
                }
            }
        };
        let Some(init) = init else {
            self.stack.truncate(callee_at);
            self.stack.push(instance);
            return Ok(());
        };
        if let Some(Object::Function(function)) = self.heap.object(init) {
            // The usual case runs without recursion: the instance waits below the call, and
            // the return of `__init__` leaves it as the result.
            let (code, module) = (function.code.clone(), function.module);
            self.stack[callee_at] = instance;
            self.stack.insert(callee_at + 1, init);
            self.stack.insert(callee_at + 2, instance);
            return self.call_function(code, module, callee_at + 1, names, true);
        }
        let args = self.stack[callee_at + 1..].to_vec();
        self.stack[callee_at] = instance;
        let (callable, receiver) = self.bind_member(init, instance, class)?;
        let result = self.call_with(callable, receiver, &args, names)?;
        self.check_init_result(result)?;
        self.stack.truncate(callee_at + 1);
        Ok(())
    }

    /// A class without an `__init__` is called with no arguments.
    fn check_takes_arguments(
        &self,
        class: ObjRef,
        init: Option<Value>,
        callee_at: usize,
    ) -> VmResult<()> {
        if init.is_none() && self.stack.len() > callee_at + 1 {
            let name = &self.class(class).name;
            return Err(type_error(format!("{name}() takes no arguments")));
        }
        Ok(())
    }

    pub(super) fn check_init_result(&self, result: Value) -> VmResult<()> {
        match result {
            Value::None => Ok(()),
            _ => Err(type_error(format!(
                "__init__() should return None, not '{}'",
                self.type_name(result)
            ))),
        }
    }

    /// `super()` in a method: the slots are those of the `__class__` cell and of the first
    /// parameter in the frame that starts at `base`.
    pub(super) fn zero_argument_super(
        &mut self,
        base: usize,
        class_slot: u16,
        self_slot: u16,
    ) -> VmResult<Value> {
        let refused = |message: &str| Err(error(ExcKind::RuntimeError, message));
        if self_slot == crate::bytecode::NO_SLOT {
            return refused("super(): no arguments");
        }
        let mut object = self.stack[base + self_slot as usize];
        if let Some(&Object::Cell(content)) = self.heap.object(object) {
            object = content;
        }
        if object.is_undefined() {
            return refused("super(): arg[0] deleted");
        }
        if class_slot == crate::bytecode::NO_SLOT {
            return refused("super(): __class__ cell not found");
        }
        let Some(&Object::Cell(class)) = self.heap.object(self.stack[base + class_slot as usize])
        else {
            return refused("super(): __class__ cell not found");
        };
        if class.is_undefined() {
            return refused("super(): empty __class__ cell");
        }
        let Some((class, _)) = self.as_class(class) else {
            return refused("super(): __class__ is not a type");
        };
        let object_class = match self.as_class(object) {
            // In a class method the object is the class itself.
            Some((r, _)) if self.is_subclass(r, class) => r,
            _ => {
                let actual = self.class_of(object);
                if !self.is_subclass(actual, class) {
                    let what = self.class(actual).name.clone();
                    let name = self.class(class).name.clone();
                    return Err(type_error(format!(
                        "super(type, obj): obj (instance of {what}) is not an instance or \
                         subtype of type ({name})."
                    )));
                }
                actual
            }
        };
        Ok(self.heap.value(Object::Super(Box::new(Super {
            class,
            object,
            object_class,
        }))))
    }
}
