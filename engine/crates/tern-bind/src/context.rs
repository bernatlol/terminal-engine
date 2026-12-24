//! What the natives of `te` share: the engine, the classes of the module and a few helpers of the
//! language, and how functions, classes and objects are added to the machine.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use te_api::Shared;
use te_api::watchdog::Watchdog;
use tern_lang::{ClassSpec, HostValue, ModuleSpec, Native, Value, Vm, VmResult};

/// Functions of the language that the natives need and the host interface does not give: they are
/// read from a module of Tern when `te` is registered.
const PRELUDE: &str = "\
_callable = callable
_setattr = object.__setattr__
def _store(table, key, value):
    table[key] = value
def _hash(value):
    try:
        return hash(value)
    except TypeError:
        return None
";

/// The state of the binding in one machine.
pub(crate) struct Ctx {
    pub shared: Shared,
    pub watchdog: Watchdog,
    /// Which objects stand for what the engine holds, and are counted for it.
    pub memory: crate::memory::Registry,
    /// The objects that nodes were given, to be read back as they are.
    pub given: crate::node2d::Given,
    classes: RefCell<HashMap<&'static str, HostValue>>,
    /// The properties that a script can set on the objects of each class that has any.
    pub properties: RefCell<Vec<(HostValue, Vec<&'static str>)>>,
    /// What hot reload remembers.
    pub reload: crate::reload::State,
    /// The builtin `callable`.
    callable: RefCell<HostValue>,
    /// `object.__setattr__`.
    setattr: RefCell<HostValue>,
    /// `hash`, or `None` for what has none.
    hash: RefCell<HostValue>,
    /// `table[key] = value`.
    store: RefCell<HostValue>,
}

impl Ctx {
    pub fn new(shared: Shared) -> Rc<Ctx> {
        let watchdog = te_api::watchdog::watchdog(&shared);
        Rc::new(Ctx {
            shared,
            watchdog,
            memory: Default::default(),
            given: Default::default(),
            classes: RefCell::default(),
            properties: RefCell::default(),
            reload: Default::default(),
            callable: RefCell::new(HostValue::None),
            setattr: RefCell::new(HostValue::None),
            hash: RefCell::new(HostValue::None),
            store: RefCell::new(HostValue::None),
        })
    }

    /// Reads the helpers of [`PRELUDE`] into the context.
    pub fn load_prelude(&self, vm: &mut Vm) {
        let parsed = tern_lang::parse(PRELUDE, "<te>").expect("the prelude parses");
        let program = tern_lang::compile(&parsed).expect("the prelude compiles");
        let module = vm.load_module(&program, "te._prelude", "<te>", PRELUDE);
        vm.execute(module).expect("the prelude runs");
        *self.callable.borrow_mut() = vm.global(module, "_callable").expect("_callable");
        *self.setattr.borrow_mut() = vm.global(module, "_setattr").expect("_setattr");
        *self.hash.borrow_mut() = vm.global(module, "_hash").expect("_hash");
        *self.store.borrow_mut() = vm.global(module, "_store").expect("_store");
    }

    /// The class of this name, registered with [`define_class`].
    pub fn class(&self, name: &str) -> HostValue {
        self.classes
            .borrow()
            .get(name)
            .cloned()
            .unwrap_or_else(|| panic!("the class {name} is registered"))
    }

    /// `callable(value)`.
    pub fn is_callable(&self, vm: &mut Vm, value: Value) -> bool {
        let callable = self.callable.borrow().clone();
        let value = vm.to_host(value);
        matches!(
            vm.invoke(&callable, &[value], &[]),
            Ok(HostValue::Bool(true))
        )
    }

    /// `table[key] = value`.
    pub fn store(
        &self,
        vm: &mut Vm,
        table: &HostValue,
        key: HostValue,
        value: HostValue,
    ) -> VmResult<()> {
        let store = self.store.borrow().clone();
        vm.invoke(&store, &[table.clone(), key, value], &[])
            .map(drop)
            .map_err(|e| vm.reraise(&e))
    }

    /// `hash(value)`, or `None` if it has none or it fails to give one.
    pub fn hash(&self, vm: &mut Vm, value: Value) -> VmResult<Option<i64>> {
        let hash = self.hash.borrow().clone();
        let value = vm.to_host(value);
        match vm.invoke(&hash, &[value], &[]) {
            Ok(HostValue::Int(hash)) => Ok(Some(hash)),
            // Ctrl+C and the watchdog are not for a native to swallow.
            Err(error) if matches!(error.class, tern_lang::ErrorClass::Interrupted(_)) => {
                Err(vm.reraise(&error))
            }
            _ => Ok(None),
        }
    }

    /// `object.__setattr__(target, name, value)`: what an assignment does without a
    /// `__setattr__` of its own.
    pub fn plain_setattr(
        &self,
        vm: &mut Vm,
        target: Value,
        name: Value,
        value: Value,
    ) -> VmResult<()> {
        let setattr = vm.to_value(&self.setattr.borrow());
        vm.call_from_native(setattr, &[target, name, value])
            .map(drop)
    }
}

/// The context of the machine a native runs in.
pub(crate) fn ctx(vm: &Vm) -> Rc<Ctx> {
    vm.host::<Ctx>().expect("te is registered in this machine")
}

/// A new native module called `name`.
pub(crate) fn module(vm: &mut Vm, spec: &'static ModuleSpec) -> HostValue {
    vm.register_module(spec)
}

/// Adds functions to a module or a class, each under its own name.
pub(crate) fn functions(vm: &mut Vm, target: &HostValue, natives: &'static [Native]) {
    for native in natives {
        let function = vm.to_host(Value::Native(native));
        vm.define_attribute(target, native.name, &function);
    }
}

/// Registers a class of `te`; with `export`, scripts find it in that module under its name.
pub(crate) fn define_class(
    vm: &mut Vm,
    export: Option<&HostValue>,
    spec: &'static ClassSpec,
    base: Option<&str>,
) -> HostValue {
    let ctx = ctx(vm);
    let base = base.map(|name| ctx.class(name));
    let class = vm.register_class(spec, "te", base.as_ref());
    ctx.classes.borrow_mut().insert(spec.name, class.clone());
    let settable: Vec<&'static str> = spec
        .properties
        .iter()
        .filter(|property| property.set.is_some())
        .map(|property| property.get.name)
        .collect();
    if !settable.is_empty() {
        ctx.properties.borrow_mut().push((class.clone(), settable));
    }
    if let Some(module) = export {
        vm.define_attribute(module, spec.name, &class);
    }
    class
}

/// A new object of a class of `te` with its payload. It is not rooted: return it or store it at
/// once.
pub(crate) fn object(vm: &mut Vm, class: &str, payload: impl Any) -> Value {
    let class = ctx(vm).class(class);
    let object = vm.new_object(&class, Box::new(payload));
    vm.to_value(&object)
}

/// As [`object`], held by the host: it stays alive while more values are made.
pub(crate) fn held(vm: &mut Vm, class: &str, payload: impl Any) -> HostValue {
    let class = ctx(vm).class(class);
    vm.new_object(&class, Box::new(payload))
}
