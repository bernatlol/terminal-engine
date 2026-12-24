//! The methods that every object has from `object`, and those that exceptions have from
//! `BaseException`: what `super()` reaches at the end of the line.

use super::super::Vm;
use super::super::args::takes;
use super::super::error::{VmResult, type_error};
use super::super::special::Special;
use super::super::value::{Args, Native, Value};
use super::methods;

type R = VmResult<Value>;

/// A method of `object`.
pub(in crate::vm) fn of_object(name: &str) -> Option<&'static Native> {
    OBJECT.iter().find(|native| native.name == name)
}

/// A method of `BaseException`.
pub(in crate::vm) fn of_exception(name: &str) -> Option<&'static Native> {
    EXCEPTION.iter().find(|native| native.name == name)
}

methods!(OBJECT:
    "__init__" => init,
    "__init_subclass__" => init_subclass,
    "__repr__" => repr,
    "__str__" => str,
    "__setattr__" => setattr,
    "__delattr__" => delattr,
    "__format__" => format,
    "__hash__" => hash,
    "__eq__" => eq,
    "__ne__" => ne,
    "__lt__" => unordered,
    "__le__" => unordered,
    "__gt__" => unordered,
    "__ge__" => unordered,
);

methods!(EXCEPTION:
    "__init__" => exception_init,
    "__repr__" => exception_repr,
    "__str__" => exception_str,
);

/// The object that a method of `object` was called on.
fn receiver(args: &Args, name: &str, extra: usize) -> VmResult<Value> {
    args.no_keywords(name)?;
    takes(name, args.positional.len().saturating_sub(1), extra, extra)?;
    match args.positional.first() {
        Some(&object) => Ok(object),
        None => Err(type_error(format!(
            "descriptor '{name}' of 'object' object needs an argument"
        ))),
    }
}

fn init(vm: &mut Vm, args: Args) -> R {
    let Some(&object) = args.positional.first() else {
        return Err(type_error(
            "descriptor '__init__' of 'object' object needs an argument",
        ));
    };
    if args.positional.len() > 1 || !args.keywords.is_empty() {
        // Which wording depends on whether the class has an `__init__` of its own.
        let own = vm.special(object, Special::Init).is_some();
        return Err(type_error(if own {
            "object.__init__() takes exactly one argument (the instance to initialize)".to_string()
        } else {
            format!("{}() takes no arguments", vm.type_name(object))
        }));
    }
    Ok(Value::None)
}

fn init_subclass(vm: &mut Vm, args: Args) -> R {
    let name = match args.positional.first().and_then(|&c| vm.as_class(c)) {
        Some((_, class)) => class.name.to_string(),
        None => "object".to_string(),
    };
    let method = format!("{name}.__init_subclass__");
    receiver(&args, &method, 0)?;
    Ok(Value::None)
}

fn repr(vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__repr__", 0)?;
    let text = vm.default_repr(object);
    Ok(vm.string(text))
}

fn str(vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__str__", 0)?;
    let text = vm.repr_of(object)?;
    Ok(vm.string(text))
}

fn setattr(vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__setattr__", 2)?;
    let name = vm.attribute_name(args.positional[1])?;
    vm.generic_set_attribute(object, &name, args.positional[2])?;
    Ok(Value::None)
}

fn delattr(vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__delattr__", 1)?;
    let name = vm.attribute_name(args.positional[1])?;
    vm.generic_delete_attribute(object, &name)?;
    Ok(Value::None)
}

fn format(vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__format__", 1)?;
    let spec = args.positional[1];
    let Some(spec) = vm.text(spec) else {
        return Err(type_error(format!(
            "__format__() argument must be str, not {}",
            vm.argument_type(spec)
        )));
    };
    if !spec.is_empty() {
        return Err(type_error(format!(
            "unsupported format string passed to {}.__format__",
            vm.type_name(object)
        )));
    }
    let text = vm.str_of(object)?;
    Ok(vm.string(text))
}

fn hash(_vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__hash__", 0)?;
    Ok(Value::Int(Vm::identity_hash(object) as i64))
}

fn eq(vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__eq__", 1)?;
    Ok(match object.identical(args.positional[1]) {
        true => Value::Bool(true),
        false => vm.not_implemented,
    })
}

fn ne(vm: &mut Vm, args: Args) -> R {
    let object = receiver(&args, "object.__ne__", 1)?;
    let other = args.positional[1];
    // The opposite of what the `__eq__` of the object says.
    let equal = match vm.special(object, Special::Eq) {
        Some(method) => vm.call_special(object, method, &[other])?,
        None if object.identical(other) => Value::Bool(true),
        None => vm.not_implemented,
    };
    if equal.identical(vm.not_implemented) {
        return Ok(equal);
    }
    Ok(Value::Bool(!vm.truthy(equal)?))
}

fn unordered(vm: &mut Vm, args: Args) -> R {
    receiver(&args, "object comparison", 1)?;
    Ok(vm.not_implemented)
}

/// The exception that a method of `BaseException` was called on.
fn exception_receiver(vm: &Vm, args: &Args, name: &str) -> VmResult<Value> {
    match args.positional.first() {
        Some(&object) if vm.exception(object).is_some() => Ok(object),
        Some(&object) => Err(type_error(format!(
            "descriptor '{name}' requires a 'BaseException' object but received a '{}'",
            vm.type_name(object)
        ))),
        None => Err(type_error(format!(
            "descriptor '{name}' of 'BaseException' object needs an argument"
        ))),
    }
}

fn exception_init(vm: &mut Vm, args: Args) -> R {
    let object = exception_receiver(vm, &args, "__init__")?;
    if !args.keywords.is_empty() {
        let name = vm.type_name(object);
        return Err(type_error(format!("{name}() takes no keyword arguments")));
    }
    vm.exception_init(object, &args.positional[1..]);
    Ok(Value::None)
}

fn exception_str(vm: &mut Vm, args: Args) -> R {
    let object = exception_receiver(vm, &args, "__str__")?;
    let text = vm.exception_str(object)?;
    Ok(vm.string(text))
}

fn exception_repr(vm: &mut Vm, args: Args) -> R {
    let object = exception_receiver(vm, &args, "__repr__")?;
    let text = vm.exception_repr(object)?;
    Ok(vm.string(text))
}
