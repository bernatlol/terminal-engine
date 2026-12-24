//! Attribute access: the objects of classes, the classes themselves, `super()` and the built-in
//! objects.
//!
//! An attribute found in a class is bound as it is read: a function gives a method, and a property,
//! a `staticmethod` or a `classmethod` do their own thing. A lookup answers with a callable and the
//! object to pass to it first, or `Undefined`, so that calling a method allocates nothing.

use super::Vm;
use super::builtins::type_hash;
use super::class::{Layout, Symbol};
use super::dict::{Dict, DictKind};
use super::error::{ExcKind, Missing, VmResult, error, type_error};
use super::methods::{find_method, is_class_method, object, tuple_slot};
use super::native::BindHook;
use super::object::{Object, Property, Super, Tuple, TypeId};
use super::special::Special;
use super::value::{Native, ObjRef, Value};

/// A callable and the object to pass to it first, or `Undefined` for none.
type Member = (Value, Value);

impl Vm {
    fn no_attribute(&self, object: Value, name: &str) -> Box<super::PyError> {
        let message = match self.as_class(object) {
            Some((_, class)) => {
                format!("type object '{}' has no attribute '{name}'", class.name)
            }
            None => format!(
                "'{}' object has no attribute '{name}'",
                self.type_name(object)
            ),
        };
        let mut e = error(ExcKind::AttributeError, message);
        e.missing = Some(Box::new(Missing {
            name: name.into(),
            object: Some(object),
        }));
        e
    }

    /// An attribute that the class or one of its ancestors defines.
    fn class_attribute(&self, class: ObjRef, name: &str) -> Option<Value> {
        self.class_lookup(class, self.symbols.lookup(name)?)
    }

    /// The methods that `object` and `BaseException` give to their subclasses.
    fn built_in_member(&self, class: ObjRef, name: &str) -> Option<&'static Native> {
        let class = self.class(class);
        if !class.builtin {
            return None;
        }
        match class.layout {
            Layout::Object => object::of_object(name),
            Layout::Exception(ExcKind::BaseException) => object::of_exception(name),
            Layout::Builtin(TypeId::Tuple) => tuple_slot(name),
            _ => None,
        }
    }

    /// The first of those that a class inherits.
    fn inherited_built_in(&self, class: ObjRef, name: &str) -> Option<&'static Native> {
        self.class(class)
            .mro
            .iter()
            .find_map(|&ancestor| self.built_in_member(ancestor, name))
    }

    /// What `member`, found in a class, gives when it is read through `instance`, or through the
    /// class itself when `instance` is `Undefined`. `class` is that of the instance.
    pub(super) fn bind_member(
        &mut self,
        member: Value,
        instance: Value,
        class: ObjRef,
    ) -> VmResult<Member> {
        Ok(match self.heap.object(member) {
            Some(Object::Function(_)) => (member, instance),
            // Read through the class it stays as it is, and checks what it is called on. The
            // functions of a property do so however they are reached.
            Some(&Object::MethodDescriptor {
                native,
                class: of,
                arguments,
            }) => match arguments {
                None if !instance.is_undefined() => {
                    self.check_receiver(native, of, instance)?;
                    (Value::Native(native), instance)
                }
                _ => (member, instance),
            },
            Some(&Object::StaticMethod(function)) => (function, Value::Undefined),
            Some(&Object::ClassMethod(function)) => (function, Value::Obj(class)),
            Some(Object::Property(property)) if !instance.is_undefined() => {
                let property = **property;
                if matches!(property.get, Value::None) {
                    return Err(self.missing_accessor(property, instance, "getter"));
                }
                // The getter may remove the property, and the object, from where they were.
                let roots = self.root_all(&[member, instance]);
                let value = self.call_value(property.get, &[instance]);
                self.roots.truncate(roots);
                (value?, Value::Undefined)
            }
            _ => (member, Value::Undefined),
        })
    }

    /// A method of `object` or of `BaseException`, bound as `bind_member` binds.
    fn bind_built_in(native: &'static Native, instance: Value, class: ObjRef) -> Member {
        let receiver = match native.name {
            "__init_subclass__" => Value::Obj(class),
            _ => instance,
        };
        (Value::Native(native), receiver)
    }

    /// The attributes of an object of a class, in the order Python looks: a property of the class,
    /// the object itself, the class, `__getattr__`.
    fn instance_member(&mut self, object: Value, class: ObjRef, name: &str) -> VmResult<Member> {
        if name == "__class__" {
            return Ok((Value::Obj(class), Value::Undefined));
        }
        let symbol = self.symbols.lookup(name);
        let found = symbol.and_then(|symbol| self.class_lookup(class, symbol));
        if found.is_none() && name == "__annotations__" && !self.class(class).builtin {
            return Ok((self.class_annotations(class)?, Value::Undefined));
        }
        if let Some(member) = found
            && matches!(self.heap.object(member), Some(Object::Property(_)))
        {
            return match self.bind_member(member, object, class) {
                // As in Python, `__getattr__` answers for a property that raises it too.
                Err(e) if e.kind.is_a(ExcKind::AttributeError) => {
                    match self.class_special(class, Special::GetAttr) {
                        Some(hook) => self.get_attribute_hook(object, hook, name),
                        None => Err(e),
                    }
                }
                result => result,
            };
        }
        if let Some(value) = symbol.and_then(|s| self.own_attribute(object, s)) {
            return Ok((value, Value::Undefined));
        }
        if let Some(value) = self.exception_attribute(object, name) {
            return Ok((value, Value::Undefined));
        }
        if let Some(member) = found {
            if let Some(hook) = self.bind_hook(member) {
                let value = self.bound_value(hook, member, object)?;
                self.set_instance_attribute(object, name, value);
                return Ok((value, Value::Undefined));
            }
            return self.bind_member(member, object, class);
        }
        if let Some(native) = self.inherited_built_in(class, name) {
            return Ok(Self::bind_built_in(native, object, class));
        }
        match self.class_special(class, Special::GetAttr) {
            Some(hook) => self.get_attribute_hook(object, hook, name),
            None => Err(self.no_attribute(object, name)),
        }
    }

    /// What the bind hook of a class attribute gives an object. The hook runs once for the object
    /// and the attribute, however the attribute is reached.
    fn bound_value(&mut self, hook: BindHook, member: Value, object: Value) -> VmResult<Value> {
        if let Some(value) = self.bound_to(object, member) {
            return Ok(value);
        }
        let roots = self.root_all(&[object, member]);
        let value = hook(self, member, object);
        self.roots.truncate(roots);
        let value = value?;
        // The hook may have read the attribute itself.
        if let Some(first) = self.bound_to(object, member) {
            return Ok(first);
        }
        if let Some(instance) = self.instance_mut(object) {
            let before = instance.bound.capacity();
            instance.bound.push((member, value));
            let grown = instance.bound.capacity() - before;
            self.heap.grew(grown * size_of::<(Value, Value)>());
        }
        Ok(value)
    }

    fn bound_to(&self, object: Value, member: Value) -> Option<Value> {
        let bound = &self.instance(object)?.bound;
        bound
            .iter()
            .find(|(of, _)| of.identical(member))
            .map(|&(_, value)| value)
    }

    fn get_attribute_hook(&mut self, object: Value, hook: Value, name: &str) -> VmResult<Member> {
        let name = self.string(name);
        let value = self.call_special(object, hook, &[name])?;
        Ok((value, Value::Undefined))
    }

    fn own_attribute(&self, object: Value, name: Symbol) -> Option<Value> {
        self.instance(object)?.attrs.get(name)
    }

    /// The attributes of a named tuple: its fields and what its class adds, then what tuples have.
    fn named_member(&mut self, object: Value, class: ObjRef, name: &str) -> VmResult<Member> {
        if name == "__class__" {
            return Ok((Value::Obj(class), Value::Undefined));
        }
        if let Some(member) = self.class_attribute(class, name) {
            if let Some(&Object::TupleGetter(at)) = self.heap.object(member) {
                let item = self
                    .sequence_item(object, at as usize)
                    .unwrap_or(Value::None);
                return Ok((item, Value::Undefined));
            }
            return self.bind_member(member, object, class);
        }
        if let Some(method) = find_method(TypeId::Tuple, name) {
            return Ok((Value::Native(method), object));
        }
        if let Some(native) = self.inherited_built_in(class, name) {
            return Ok(Self::bind_built_in(native, object, class));
        }
        match self.class_special(class, Special::GetAttr) {
            Some(hook) => self.get_attribute_hook(object, hook, name),
            None => Err(self.no_attribute(object, name)),
        }
    }

    /// The attributes of a class of the program, and of `object` and the exception classes.
    fn class_member(&mut self, class: ObjRef, name: &str) -> VmResult<Member> {
        let data = self.class(class);
        let text = match name {
            "__name__" => Some(data.name.clone()),
            "__qualname__" => Some(data.qualname.clone()),
            "__module__" => Some(data.module.clone()),
            _ => None,
        };
        if let Some(text) = text {
            return Ok((self.string(text), Value::Undefined));
        }
        if name == "__annotations__" && !self.class(class).builtin {
            return Ok((self.class_annotations(class)?, Value::Undefined));
        }
        if let Some(member) = self.class_attribute(class, name) {
            return self.bind_member(member, Value::Undefined, class);
        }
        if let Some(native) = self.inherited_built_in(class, name) {
            return Ok(Self::bind_built_in(native, Value::Undefined, class));
        }
        if name == "__class__" {
            return Ok((self.type_object(TypeId::Type), Value::Undefined));
        }
        Err(self.no_attribute(Value::Obj(class), name))
    }

    /// `super().name`: what the ancestors after the class of the method give.
    fn super_member(&mut self, proxy: Super, name: &str) -> VmResult<Member> {
        let Super {
            class,
            object,
            object_class,
        } = proxy;
        // In a class method, what is found is read through the class.
        let instance = match object {
            Value::Obj(r) if r == object_class => Value::Undefined,
            _ => object,
        };
        let mro = self.class(object_class).mro.clone();
        let after = mro.iter().position(|&c| c == class).map_or(0, |at| at + 1);
        let symbol = self.symbols.lookup(name);
        for &ancestor in &mro[after..] {
            if let Some(member) = symbol.and_then(|s| self.class(ancestor).attrs.get(s)) {
                // The object gets its own value here too, but the name is left alone: the class
                // of the object may define it anew.
                if !instance.is_undefined()
                    && let Some(hook) = self.bind_hook(member)
                {
                    let value = self.bound_value(hook, member, instance)?;
                    return Ok((value, Value::Undefined));
                }
                return self.bind_member(member, instance, object_class);
            }
            if let Some(native) = self.built_in_member(ancestor, name) {
                return Ok(Self::bind_built_in(native, instance, object_class));
            }
        }
        let super_class = self.types[TypeId::Super as usize];
        if name == "__class__" {
            return Ok((Value::Obj(super_class), Value::Undefined));
        }
        let mut e = error(
            ExcKind::AttributeError,
            format!("'super' object has no attribute '{name}'"),
        );
        e.missing = Some(Box::new(Missing {
            name: name.into(),
            object: None,
        }));
        Err(e)
    }

    /// The attributes of the built-in objects that are not methods.
    fn data_attribute(&mut self, mut object: Value, name: &str) -> Option<Value> {
        // The names and docstring of a wrapper are those of what it wraps, however many
        // wrappers there are: a loop, so that no chain of them is too long.
        if matches!(name, "__name__" | "__qualname__" | "__doc__" | "__module__") {
            while let Some(&Object::StaticMethod(inner) | &Object::ClassMethod(inner)) =
                self.heap.object(object)
            {
                object = inner;
            }
        }
        if name == "__class__" {
            return Some(Value::Obj(self.class_of(object)));
        }
        let Value::Obj(r) = object else {
            return match (object, name) {
                (Value::Int(_), "numerator" | "real") => Some(object),
                (Value::Int(_), "denominator") => Some(Value::Int(1)),
                (Value::Int(_), "imag") => Some(Value::Int(0)),
                (Value::Bool(b), "numerator" | "real") => Some(Value::Int(i64::from(b))),
                (Value::Bool(_), "denominator") => Some(Value::Int(1)),
                (Value::Bool(_), "imag") => Some(Value::Int(0)),
                (Value::Float(_), "real") => Some(object),
                (Value::Float(_), "imag") => Some(Value::Float(0.0)),
                (Value::Native(native), "__name__" | "__qualname__") => {
                    Some(self.string(native.name))
                }
                _ => None,
            };
        };
        match self.heap.get(r) {
            &Object::MethodDescriptor { native, .. } => match name {
                "__name__" | "__qualname__" => Some(self.string(native.name)),
                _ => None,
            },
            Object::Function(function) => {
                if let Some(attributes) = &function.attributes {
                    let found = attributes
                        .iter()
                        .find(|&(key, _)| self.heap.as_str(key).is_some_and(|k| &*k == name));
                    if let Some((_, value)) = found {
                        return Some(value);
                    }
                }
                if name == "__doc__" {
                    return Some(function.code.doc);
                }
                let text = match name {
                    "__name__" => function.code.name.clone(),
                    "__qualname__" => function.code.qualname.clone(),
                    "__module__" => self
                        .module_text(function.module, "__name__")
                        .unwrap_or_else(|| "__main__".into()),
                    _ => return None,
                };
                Some(self.string(text))
            }
            Object::Generator(generator) => {
                let text = match name {
                    "__name__" => generator.code.name.clone(),
                    "__qualname__" => generator.code.qualname.clone(),
                    _ => return None,
                };
                Some(self.string(text))
            }
            Object::Class(class) => {
                let text = match name {
                    "__name__" => class.name.clone(),
                    "__qualname__" => class.qualname.clone(),
                    "__module__" => class.module.clone(),
                    _ => return None,
                };
                Some(self.string(text))
            }
            &Object::BoundMethod { receiver, function } => match name {
                "__self__" => Some(receiver),
                "__func__" if matches!(self.heap.object(function), Some(Object::Function(_))) => {
                    Some(function)
                }
                _ => self.data_attribute(function, name),
            },
            &Object::StaticMethod(function) | &Object::ClassMethod(function) => match name {
                "__func__" | "__wrapped__" => Some(function),
                _ => None,
            },
            Object::Property(property) => match name {
                "fget" => Some(property.get),
                "fset" => Some(property.set),
                "fdel" => Some(property.delete),
                "__doc__" => Some(property.doc),
                _ => None,
            },
            Object::Deque(deque) => match name {
                "maxlen" => Some(deque.maxlen.map_or(Value::None, |m| Value::Int(m as i64))),
                _ => None,
            },
            Object::Dict(dict) => match (dict.kind, name) {
                (DictKind::Default(factory), "default_factory") => Some(factory),
                _ => None,
            },
            Object::Range(range) => match name {
                "start" => Some(Value::Int(range.start)),
                "stop" => Some(Value::Int(range.stop)),
                "step" => Some(Value::Int(range.step)),
                _ => None,
            },
            Object::Slice(parts) => match name {
                "start" => Some(parts[0]),
                "stop" => Some(parts[1]),
                "step" => Some(parts[2]),
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) fn get_attribute(&mut self, object: Value, name: &str) -> VmResult<Value> {
        match self.get_method(object, name)? {
            (callable, Value::Undefined) => Ok(callable),
            (function, receiver) => Ok(self.heap.value(Object::BoundMethod { receiver, function })),
        }
    }

    /// What `object.name(...)` calls: the function and, for a method, the object it receives.
    pub(super) fn get_method(&mut self, object: Value, name: &str) -> VmResult<Member> {
        match self.heap.object(object) {
            Some(Object::Instance(instance)) => {
                let class = instance.class;
                return self.instance_member(object, class, name);
            }
            Some(Object::Super(proxy)) => {
                let proxy = **proxy;
                return self.super_member(proxy, name);
            }
            Some(&Object::Tuple(Tuple {
                class: Some(class), ..
            })) => return self.named_member(object, class, name),
            Some(Object::Module(_)) => {
                let value = self.module_attribute(object, name)?;
                return Ok((value, Value::Undefined));
            }
            Some(Object::Class(class)) => {
                let meta = class.meta;
                match class.layout {
                    // `str.upper`: a method taken from its type receives the object as an
                    // argument.
                    Layout::Builtin(id) => {
                        if name == "__hash__" && id != TypeId::Object {
                            return Ok((type_hash(id), Value::Undefined));
                        }
                        if let Some(method) = find_method(id, name) {
                            return Ok((Value::Native(method), Value::Undefined));
                        }
                    }
                    Layout::Object
                    | Layout::Exception(_)
                    | Layout::Native(_)
                    | Layout::NamedTuple => {
                        if let Value::Obj(r) = object {
                            // What the class lacks, the class of the class may have.
                            return match self.class_member(r, name) {
                                Err(e) if e.kind.is_a(ExcKind::AttributeError) => {
                                    let found = meta.and_then(|meta| {
                                        self.class_attribute(meta, name).map(|m| (meta, m))
                                    });
                                    match found {
                                        Some((meta, member)) => {
                                            self.bind_member(member, object, meta)
                                        }
                                        None => Err(e),
                                    }
                                }
                                found => found,
                            };
                        }
                    }
                }
            }
            _ => {
                let id = match self.type_of(object) {
                    // `bool` inherits from `int`.
                    TypeId::Bool => TypeId::Int,
                    id => id,
                };
                if let Some(method) = find_method(id, name) {
                    // A class method does not receive the object it was found through.
                    let receiver = if is_class_method(id, name) {
                        Value::Undefined
                    } else {
                        object
                    };
                    return Ok((Value::Native(method), receiver));
                }
            }
        }
        match self.data_attribute(object, name) {
            Some(value) => Ok((value, Value::Undefined)),
            None => Err(self.no_attribute(object, name)),
        }
    }

    fn read_only(&mut self, object: Value, name: &str) -> Box<super::PyError> {
        if let Some((_, class)) = self.as_class(object) {
            return type_error(format!(
                "cannot set '{name}' attribute of immutable type '{}'",
                class.name
            ));
        }
        let kind = self.type_name(object);
        // Looking it up must not run code of the program.
        let known = match self.instance_class(object) {
            Some(c) => {
                self.class_attribute(c, name).is_some()
                    || self.inherited_built_in(c, name).is_some()
            }
            None => self.get_method(object, name).is_ok(),
        };
        let message = if known {
            format!("'{kind}' object attribute '{name}' is read-only")
        } else {
            format!(
                "'{kind}' object has no attribute '{name}' and no __dict__ for setting new attributes"
            )
        };
        let mut e = error(ExcKind::AttributeError, message);
        e.missing = Some(Box::new(Missing {
            name: name.into(),
            object: Some(object),
        }));
        e
    }

    /// Whether the instance has a dictionary of attributes: not the ones of `object` itself.
    fn has_dictionary(&self, object: Value) -> bool {
        self.instance(object).is_some_and(|i| {
            i.exc.is_some()
                || !self.class(i.class).builtin
                || self.native_spec(i.class).is_some_and(|s| s.dictionary)
        })
    }

    pub(super) fn set_attribute(
        &mut self,
        object: Value,
        name: &str,
        value: Value,
    ) -> VmResult<()> {
        if let Some(hook) = self.special(object, Special::SetAttr) {
            let name = self.string(name);
            self.call_special(object, hook, &[name, value])?;
            return Ok(());
        }
        self.generic_set_attribute(object, name, value)
    }

    /// The property that a class of the instance has under a name, if it has one.
    fn property_of(&self, object: Value, name: &str) -> Option<Property> {
        let member = self.class_attribute(self.instance_class(object)?, name)?;
        match self.heap.object(member) {
            Some(Object::Property(property)) => Some(**property),
            _ => None,
        }
    }

    /// The error of a property without the function that was needed. CPython names the property as
    /// the class body that defines it does, and after its getter when no class body did.
    fn missing_accessor(
        &self,
        property: Property,
        object: Value,
        what: &str,
    ) -> Box<super::PyError> {
        let name = self
            .heap
            .as_str(property.name)
            .map(|name| name.into_rc())
            .or_else(|| match self.heap.object(property.get) {
                Some(Object::Function(getter)) => Some(getter.code.name.clone()),
                _ => match property.get {
                    Value::Native(native) => Some(native.name.into()),
                    _ => None,
                },
            });
        let of = self.class(self.class_of(object)).qualname.clone();
        let message = match name {
            Some(name) => format!("property '{name}' of '{of}' object has no {what}"),
            None => format!("property of '{of}' object has no {what}"),
        };
        error(ExcKind::AttributeError, message)
    }

    /// Whether writing the name would change in CPython what the object is or holds, which Tern
    /// cannot do: keeping it as one more attribute would change nothing and say nothing.
    fn changes_structure(&self, object: Value, name: &str) -> bool {
        let program_class = || {
            self.as_class(object)
                .is_some_and(|(_, class)| !class.builtin)
        };
        match name {
            "__class__" | "__dict__" => {
                matches!(
                    self.heap.object(object),
                    Some(Object::Module(_) | Object::Function(_))
                ) || self.has_dictionary(object)
                    || program_class()
            }
            "__bases__" => program_class(),
            _ => false,
        }
    }

    /// What `object.__setattr__(name, value)` does: it does not call a `__setattr__` of the class.
    pub(super) fn generic_set_attribute(
        &mut self,
        object: Value,
        name: &str,
        value: Value,
    ) -> VmResult<()> {
        self.write_attribute(object, name, value)?;
        self.attribute_changed(object, name);
        Ok(())
    }

    /// Tells the host of an attribute that was written or deleted, if it asked and the object is
    /// one of those it watches.
    fn attribute_changed(&mut self, object: Value, name: &str) {
        let Some(hook) = self.attribute_hook.clone() else {
            return;
        };
        let watched = match self.heap.object(object) {
            Some(Object::Instance(instance)) => {
                matches!(self.class(instance.class).layout, Layout::Native(_))
            }
            Some(Object::Class(class)) => !class.builtin,
            _ => false,
        };
        if watched {
            let roots = self.root_all(&[object]);
            hook(self, object, name);
            self.roots.truncate(roots);
        }
    }

    fn write_attribute(&mut self, object: Value, name: &str, value: Value) -> VmResult<()> {
        if self.is_tuple_field(object, name) {
            return Err(error(ExcKind::AttributeError, "can't set attribute"));
        }
        if name == "default_factory"
            && let Value::Obj(r) = object
            && let Object::Dict(dict) = self.heap.get_mut(r)
            && matches!(dict.kind, DictKind::Default(_))
        {
            dict.kind = DictKind::Default(value);
            return Ok(());
        }
        if let Some(property) = self.property_of(object, name) {
            if matches!(property.set, Value::None) {
                return Err(self.missing_accessor(property, object, "setter"));
            }
            self.call_value(property.set, &[object, value])?;
            return Ok(());
        }
        if self.changes_structure(object, name) {
            return Err(error(
                ExcKind::NotImplementedError,
                format!("assignment to '{name}' is not supported"),
            ));
        }
        if matches!(self.heap.object(object), Some(Object::Module(_))) {
            return self.set_module_attribute(object, name, Some(value));
        }
        if self.has_dictionary(object) {
            if !self.set_exception_attribute(object, name, value)? {
                self.set_instance_attribute(object, name, value);
            }
            return Ok(());
        }
        if let Some((r, class)) = self.as_class(object) {
            if class.builtin {
                return Err(self.read_only(object, name));
            }
            return self.set_class_attribute(r, name, value);
        }
        if !matches!(self.heap.object(object), Some(Object::Function(_))) {
            return Err(self.read_only(object, name));
        }
        let key = self.string(name);
        let hash = self.hash_for_dict(key)?;
        let Value::Obj(r) = object else {
            unreachable!("checked above");
        };
        let Object::Function(function) = self.heap.get_mut(r) else {
            unreachable!("checked above");
        };
        let mut attributes = function.attributes.take().unwrap_or_default();
        // The keys are strings, whose comparisons are never cut short.
        match attributes.find(&self.heap, hash, key).unwrap_or(None) {
            Some(at) => attributes.set_value(at, value),
            None => attributes.push(hash, key, value),
        }
        self.restore_attributes(object, attributes);
        Ok(())
    }

    fn set_class_attribute(&mut self, class: ObjRef, name: &str, value: Value) -> VmResult<()> {
        if matches!(name, "__name__" | "__qualname__") {
            let Some(text) = self.heap.as_str(value) else {
                return Err(type_error(format!(
                    "can only assign string to {}.{name}, not '{}'",
                    self.class(class).name,
                    self.type_name(value)
                )));
            };
            let text = text.into_rc();
            if let Object::Class(data) = self.heap.get_mut(class) {
                match name {
                    "__name__" => data.name = text,
                    _ => data.qualname = text,
                }
            }
            return Ok(());
        }
        let module = match name {
            "__module__" => self.heap.as_str(value).map(|text| text.into_rc()),
            _ => None,
        };
        let symbol = self.attribute_symbol(name);
        self.symbols.changed(symbol);
        if let Object::Class(data) = self.heap.get_mut(class) {
            if let Some(module) = module {
                data.module = module;
            }
            let before = data.attrs.size_in_bytes();
            data.attrs.set(symbol, value);
            let after = data.attrs.size_in_bytes();
            self.heap.grew(after.saturating_sub(before));
        }
        Ok(())
    }

    fn restore_attributes(&mut self, object: Value, attributes: Box<Dict>) {
        if let Value::Obj(r) = object
            && let Object::Function(function) = self.heap.get_mut(r)
        {
            function.attributes = Some(attributes);
        }
    }

    fn is_tuple_field(&self, object: Value, name: &str) -> bool {
        matches!(
            self.heap.object(object),
            Some(Object::Tuple(Tuple { class: Some(_), .. }))
        ) && self.instance_class(object).is_some_and(|class| {
            self.class_attribute(class, name)
                .is_some_and(|m| matches!(self.heap.object(m), Some(Object::TupleGetter(_))))
        })
    }

    pub(super) fn delete_attribute(&mut self, object: Value, name: &str) -> VmResult<()> {
        if let Some(hook) = self.special(object, Special::DelAttr) {
            let name = self.string(name);
            self.call_special(object, hook, &[name])?;
            return Ok(());
        }
        self.generic_delete_attribute(object, name)
    }

    /// What `object.__delattr__(name)` does.
    pub(super) fn generic_delete_attribute(&mut self, object: Value, name: &str) -> VmResult<()> {
        self.erase_attribute(object, name)?;
        self.attribute_changed(object, name);
        Ok(())
    }

    fn erase_attribute(&mut self, object: Value, name: &str) -> VmResult<()> {
        if self.is_tuple_field(object, name) {
            return Err(error(ExcKind::AttributeError, "can't delete attribute"));
        }
        if let Some(property) = self.property_of(object, name) {
            if matches!(property.delete, Value::None) {
                return Err(self.missing_accessor(property, object, "deleter"));
            }
            self.call_value(property.delete, &[object])?;
            return Ok(());
        }
        if matches!(self.heap.object(object), Some(Object::Module(_))) {
            return self.set_module_attribute(object, name, None);
        }
        if self.has_dictionary(object) {
            let special = match name {
                "args" => self.exception(object).map(|_| "args"),
                "__cause__" => self.exception(object).map(|_| "__cause__"),
                "__context__" => self.exception(object).map(|_| "__context__"),
                _ => None,
            };
            if let Some(special) = special {
                return Err(type_error(if special == "args" {
                    "args may not be deleted".to_string()
                } else {
                    format!("{special} may not be deleted")
                }));
            }
            let symbol = self.symbols.lookup(name);
            let removed = symbol.is_some_and(|symbol| {
                self.instance_mut(object)
                    .is_some_and(|instance| instance.attrs.remove(symbol))
            });
            return if removed {
                Ok(())
            } else {
                Err(self.no_attribute(object, name))
            };
        }
        if let Some((r, class)) = self.as_class(object) {
            if class.builtin {
                return Err(self.read_only(object, name));
            }
            let symbol = self.symbols.lookup(name);
            if let Some(symbol) = symbol {
                self.symbols.changed(symbol);
            }
            let removed = symbol.is_some_and(|symbol| match self.heap.get_mut(r) {
                Object::Class(data) => data.attrs.remove(symbol),
                _ => false,
            });
            return if removed {
                Ok(())
            } else {
                Err(self.no_attribute(object, name))
            };
        }
        if !matches!(self.heap.object(object), Some(Object::Function(_))) {
            return Err(self.read_only(object, name));
        }
        let key = self.string(name);
        let hash = self.hash_for_dict(key)?;
        let Value::Obj(r) = object else {
            unreachable!("checked above");
        };
        let Object::Function(function) = self.heap.get_mut(r) else {
            unreachable!("checked above");
        };
        let Some(mut attributes) = function.attributes.take() else {
            return Err(self.no_attribute(object, name));
        };
        let found = attributes.find(&self.heap, hash, key).unwrap_or(None);
        if let Some(at) = found {
            attributes.remove(at);
        }
        self.restore_attributes(object, attributes);
        match found {
            Some(_) => Ok(()),
            None => Err(self.no_attribute(object, name)),
        }
    }
}
