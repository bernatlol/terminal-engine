//! Native modules and native classes: what the program that embeds the machine adds to it.
//!
//! A native class is a class object like the others, so `isinstance`, attribute lookup, operators
//! and subclassing go the same way as for the classes of a script. Its methods are [`Native`]
//! functions that get the object first: the machine refuses to call them, however a script reaches
//! them, on anything but an object of the class or of one derived from it, so `positional[0]` is
//! there and is such an object. The other arguments are for the function to check
//! ([`Args::bind`](super::Args)); those of the functions of a property are counted by the machine.
//! Instances of a native class can carry a value of Rust (the
//! *payload*), which is dropped when the collector frees the object. A payload is not traced: a
//! value that an object has to keep alive is given to it with [`Vm::keep`].

use std::any::Any;

use super::Vm;
use super::class::{Attrs, Class, Layout};
use super::error::{ExcKind, VmResult, error, type_error};
use super::object::{Module, Object, Property, TypeId};
use super::value::{Native, ObjRef, Value};

/// What calling a native class makes, before `__init__` gets the arguments.
pub enum Construct {
    /// Scripts cannot make instances: only the host does ([`Vm::new_object`]).
    Never,
    /// An object with no payload.
    Plain,
    /// An object with the payload that the function gives. It takes no arguments, so that a
    /// subclass of a script may have an `__init__` of its own with other parameters.
    Payload(fn(&mut Vm) -> VmResult<Box<dyn Any>>),
}

/// A property of a native class. Both functions get the object first, and `set` the value after
/// it.
pub struct PropertySpec {
    pub get: Native,
    pub set: Option<Native>,
}

/// What reading a class attribute that is an instance of the class gives: the hook gets that
/// instance and the object it was read through, and what it returns is the value of the attribute
/// for the object, kept by it, so it runs once per object and class attribute. It is what gives each
/// object a signal of its own for a signal written in a class body, through `self` or `super()`.
pub type BindHook = fn(&mut Vm, Value, Value) -> VmResult<Value>;

/// The description of a native class.
pub struct ClassSpec {
    pub name: &'static str,
    /// Whether scripts can derive from it.
    pub subclassable: bool,
    /// Whether its own instances take attributes of the script. Those of subclasses always do.
    pub dictionary: bool,
    pub construct: Construct,
    /// Methods, the special ones among them (`__init__`, `__add__`, `__repr__`, ...). Each gets the
    /// object first.
    pub methods: &'static [Native],
    pub static_methods: &'static [Native],
    /// Each gets the class first.
    pub class_methods: &'static [Native],
    pub properties: &'static [PropertySpec],
    /// Whether instances can be keys of a `dict` or members of a `set`. A class with `__eq__` and
    /// no `__hash__` says no.
    pub hashable: bool,
    pub bind: Option<BindHook>,
}

impl ClassSpec {
    /// A class with nothing in it, to start a description from.
    pub const fn new(name: &'static str) -> ClassSpec {
        ClassSpec {
            name,
            subclassable: false,
            dictionary: false,
            construct: Construct::Never,
            methods: &[],
            static_methods: &[],
            class_methods: &[],
            properties: &[],
            hashable: true,
            bind: None,
        }
    }
}

/// The description of a native module. Constants, classes and submodules are added to it with
/// [`Vm::define_attribute`].
pub struct ModuleSpec {
    pub name: &'static str,
    pub functions: &'static [Native],
    /// Attributes that are computed each time they are read, by a function without arguments:
    /// `te.time`.
    pub computed: &'static [Native],
}

impl Vm {
    /// Makes a module, which [`Vm::module`] then finds by its name.
    pub(super) fn make_module(&mut self, spec: &'static ModuleSpec) -> Value {
        let mut attrs = Attrs::default();
        let name = self.intern(spec.name);
        attrs.set(self.symbols.intern("__name__"), name);
        for native in spec.functions {
            attrs.set(self.symbols.intern(native.name), Value::Native(native));
        }
        let module = self.heap.value(Object::Module(Box::new(Module {
            name: spec.name.into(),
            attrs,
            computed: spec.computed,
            script: None,
        })));
        self.native_modules.push((spec.name, module));
        module
    }

    /// Makes the class object of a description. `module` is the name of the module it is shown as
    /// being in, and `base` a native class it derives from.
    pub(super) fn make_native_class(
        &mut self,
        spec: &'static ClassSpec,
        module: &str,
        base: Option<ObjRef>,
    ) -> ObjRef {
        let base = base.unwrap_or(self.types[TypeId::Object as usize]);
        let ancestors = self.class(base).mro.clone();
        let id = u32::try_from(self.native_classes.len()).expect("fewer than 2^32 classes");
        self.classes_made += 1;
        // The class is made first: its methods and properties know which it is.
        let class = self.heap.alloc(Object::Class(Box::new(Class {
            name: spec.name.into(),
            qualname: spec.name.into(),
            module: module.into(),
            builtin: true,
            number: self.classes_made,
            layout: Layout::Native(id),
            mro: Box::default(),
            attrs: Attrs::default(),
            meta: None,
        })));
        let descriptor = |vm: &mut Vm, native: &'static Native, arguments: Option<u8>| {
            vm.heap.value(Object::MethodDescriptor {
                native,
                class,
                arguments,
            })
        };
        let mut attrs = Attrs::default();
        for native in spec.methods {
            let method = descriptor(self, native, None);
            attrs.set(self.symbols.intern(native.name), method);
        }
        for native in spec.static_methods {
            let method = self.heap.value(Object::StaticMethod(Value::Native(native)));
            attrs.set(self.symbols.intern(native.name), method);
        }
        for native in spec.class_methods {
            let method = self.heap.value(Object::ClassMethod(Value::Native(native)));
            attrs.set(self.symbols.intern(native.name), method);
        }
        for property in spec.properties {
            let name = self.intern(property.get.name);
            let get = descriptor(self, &property.get, Some(1));
            let set = match &property.set {
                Some(set) => descriptor(self, set, Some(2)),
                None => Value::None,
            };
            let value = self.property(Property {
                get,
                set,
                delete: Value::None,
                doc: Value::None,
                name,
            });
            attrs.set(self.symbols.intern(property.get.name), value);
        }
        if !spec.hashable {
            attrs.set(self.symbols.intern("__hash__"), Value::None);
        }
        self.heap.grew(attrs.size_in_bytes());
        let mro: Vec<ObjRef> = std::iter::once(class)
            .chain(ancestors.iter().copied())
            .collect();
        if let Object::Class(data) = self.heap.get_mut(class) {
            data.mro = mro.into_boxed_slice();
            data.attrs = attrs;
        }
        self.native_classes.push((spec, class));
        class
    }

    /// The description of the native class that a class is, or derives from.
    pub(super) fn native_spec(&self, class: ObjRef) -> Option<&'static ClassSpec> {
        match self.class(class).layout {
            Layout::Native(id) => Some(self.native_classes[id as usize].0),
            _ => None,
        }
    }

    /// A new object of a class of the native layout `id`, with its payload.
    pub(super) fn new_native_instance(&mut self, class: ObjRef, id: u32) -> VmResult<Value> {
        let (spec, _) = self.native_classes[id as usize];
        let payload = match spec.construct {
            Construct::Never => {
                return Err(type_error(format!(
                    "cannot create '{}' instances",
                    self.class(class).name
                )));
            }
            Construct::Plain => None,
            Construct::Payload(make) => Some(make(self)?),
        };
        let object = self.new_instance(class, None);
        if let Some(payload) = payload {
            self.set_payload(object, payload);
        }
        Ok(object)
    }

    pub(super) fn set_payload(&mut self, object: Value, payload: Box<dyn Any>) {
        let bytes = size_of_val(&*payload);
        if let Some(instance) = self.instance_mut(object) {
            instance.payload_bytes = bytes;
            instance.payload = Some(payload);
            self.heap.grew(bytes);
        }
    }

    /// The payload of an object, if it has one of this type.
    pub fn payload<T: Any>(&self, object: Value) -> Option<&T> {
        self.instance(object)?.payload.as_deref()?.downcast_ref()
    }

    pub fn payload_mut<T: Any>(&mut self, object: Value) -> Option<&mut T> {
        self.instance_mut(object)?
            .payload
            .as_deref_mut()?
            .downcast_mut()
    }

    /// The payload of an object that a native function needs to be of a type, such as the receiver
    /// of a method, or the `TypeError` for one that is not.
    pub fn receiver<T: Any>(&mut self, object: Value, method: &str) -> VmResult<&mut T> {
        let kind = self.type_name(object);
        self.payload_mut(object).ok_or_else(|| {
            type_error(format!(
                "descriptor '{method}' doesn't apply to a '{kind}' object"
            ))
        })
    }

    /// Counts memory that the payload of an object took after it was made, so that the collector
    /// runs often enough.
    pub fn grow_payload(&mut self, object: Value, bytes: usize) {
        if let Some(instance) = self.instance_mut(object) {
            instance.payload_bytes = instance.payload_bytes.saturating_add(bytes);
            self.heap.grew(bytes);
        }
    }

    /// Runs the hook of a class attribute, if its class has one, for an object that does not have
    /// the name yet.
    pub(super) fn bind_hook(&self, member: Value) -> Option<BindHook> {
        let class = self.instance(member)?.class;
        self.native_spec(class)?.bind
    }

    // ----- Modules -----

    fn module_object(&self, module: Value) -> Option<&Module> {
        match self.heap.object(module) {
            Some(Object::Module(module)) => Some(module),
            _ => None,
        }
    }

    /// `module.name`.
    pub(super) fn module_attribute(&mut self, module: Value, name: &str) -> VmResult<Value> {
        if let Some(index) = self.module_object(module).and_then(|data| data.script) {
            return match self.module_global(index, name) {
                Some(value) => Ok(value),
                None => Err(self.no_module_attribute(module, name)),
            };
        }
        let found = self.module_object(module).and_then(|data| {
            if let Some(native) = data.computed.iter().find(|n| n.name == name) {
                return Some(Ok(native));
            }
            let symbol = self.symbols.lookup(name)?;
            data.attrs.get(symbol).map(Err)
        });
        match found {
            Some(Err(value)) => Ok(value),
            Some(Ok(native)) => {
                let roots = self.root_all(&[module]);
                let value = self.call_value(Value::Native(native), &[]);
                self.roots.truncate(roots);
                value
            }
            None => Err(self.no_module_attribute(module, name)),
        }
    }

    fn no_module_attribute(&self, module: Value, name: &str) -> Box<super::PyError> {
        let data = self.module_object(module);
        let of = data.map_or("?", |m| &*m.name);
        let initializing = data
            .and_then(|m| m.script)
            .filter(|&index| self.modules[index as usize].initializing);
        let message = match initializing {
            Some(index) => format!(
                "partially initialized module '{of}' from '{}' has no attribute '{name}' \
                 (most likely due to a circular import)",
                self.module_text(index, "__file__").unwrap_or_default()
            ),
            None => format!("module '{of}' has no attribute '{name}'"),
        };
        let mut e = error(ExcKind::AttributeError, message);
        e.missing = Some(Box::new(super::error::Missing {
            name: name.into(),
            object: Some(module),
        }));
        e
    }

    /// `module.name = value`, or `del module.name` when `value` is `None`.
    pub(super) fn set_module_attribute(
        &mut self,
        module: Value,
        name: &str,
        value: Option<Value>,
    ) -> VmResult<()> {
        if let Some(data) = self.module_object(module)
            && data.computed.iter().any(|n| n.name == name)
        {
            return Err(error(
                ExcKind::AttributeError,
                format!("attribute '{name}' of module '{}' is read-only", data.name),
            ));
        }
        if let Some(index) = self.module_object(module).and_then(|data| data.script) {
            match value {
                Some(value) => self.set_module_global(index, name, value),
                None if self.module_global(index, name).is_some() => {
                    self.set_module_global(index, name, Value::Undefined);
                }
                None => return Err(self.no_module_attribute(module, name)),
            }
            return Ok(());
        }
        let symbol = self.attribute_symbol(name);
        let Value::Obj(r) = module else {
            return Ok(());
        };
        let Object::Module(data) = self.heap.get_mut(r) else {
            return Ok(());
        };
        match value {
            Some(value) => {
                let before = data.attrs.size_in_bytes();
                data.attrs.set(symbol, value);
                let grown = data.attrs.size_in_bytes().saturating_sub(before);
                self.heap.grew(grown);
            }
            None => {
                if !data.attrs.remove(symbol) {
                    return Err(self.no_module_attribute(module, name));
                }
            }
        }
        Ok(())
    }
}
