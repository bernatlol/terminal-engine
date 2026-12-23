//! The methods of `property`: each gives a new property with one function replaced.

use super::super::Vm;
use super::super::args::takes;
use super::super::error::{VmResult, type_error};
use super::super::object::{Object, Property};
use super::super::value::{Args, Value};
use super::methods;

type R = VmResult<Value>;

methods!(PROPERTY:
    "getter" => getter,
    "setter" => setter,
    "deleter" => deleter,
);

/// The property called on, and the function given.
fn parts(vm: &Vm, args: &Args, name: &str) -> VmResult<(Property, Value)> {
    args.no_keywords(name)?;
    takes(name, args.positional.len().saturating_sub(1), 1, 1)?;
    match vm.heap.object(args.get(0)) {
        Some(Object::Property(property)) => Ok((**property, args.positional[1])),
        _ => Err(type_error(format!(
            "descriptor requires a 'property' object but received a '{}'",
            vm.type_name(args.get(0))
        ))),
    }
}

fn getter(vm: &mut Vm, args: Args) -> R {
    let (mut property, function) = parts(vm, &args, "property.getter")?;
    if !matches!(function, Value::None) {
        property.get = function;
        property.doc = vm.doc_of(function);
    }
    Ok(vm.property(property))
}

fn setter(vm: &mut Vm, args: Args) -> R {
    let (mut property, function) = parts(vm, &args, "property.setter")?;
    if !matches!(function, Value::None) {
        property.set = function;
    }
    Ok(vm.property(property))
}

fn deleter(vm: &mut Vm, args: Args) -> R {
    let (mut property, function) = parts(vm, &args, "property.deleter")?;
    if !matches!(function, Value::None) {
        property.delete = function;
    }
    Ok(vm.property(property))
}

impl Vm {
    pub(in crate::vm) fn property(&mut self, property: Property) -> Value {
        self.heap.value(Object::Property(Box::new(property)))
    }

    /// The docstring of a function, or `None`.
    pub(in crate::vm) fn doc_of(&self, function: Value) -> Value {
        match self.heap.object(function) {
            Some(Object::Function(function)) => function.code.doc,
            _ => Value::None,
        }
    }
}
