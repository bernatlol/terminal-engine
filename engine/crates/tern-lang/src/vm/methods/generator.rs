//! The methods of generators, of coroutines and of what drives a coroutine.

use super::super::Vm;
use super::super::args::{expected, takes};
use super::super::class::Layout;
use super::super::error::{VmResult, type_error};
use super::super::generator::{Input, Step, stop_iteration};
use super::super::object::Object;
use super::super::value::{Args, ObjRef, Value};
use super::methods;

type R = VmResult<Value>;

methods!(COROUTINE:
    "send" => send,
    "throw" => throw,
    "close" => close,
    "__await__" => await_iterator,
);

methods!(WRAPPER:
    "send" => send,
    "throw" => throw,
    "close" => close,
    "__next__" => next,
    "__iter__" => iter,
);

methods!(GENERATOR:
    "send" => send,
    "throw" => throw,
    "close" => close,
    "__next__" => next,
    "__iter__" => iter,
);

/// The generator a method was called on, and the number of arguments after it. `name` is that of
/// the method with the type it was found in, as in the messages of CPython.
fn receiver(vm: &Vm, args: &Args, name: &str) -> VmResult<(ObjRef, usize, String)> {
    let first = args.positional.first().copied().unwrap_or(Value::None);
    let qualified = format!("{}.{name}", vm.type_name(first));
    args.no_keywords(&qualified)?;
    match vm.as_driven(first) {
        Some(r) => Ok((r, args.positional.len() - 1, qualified)),
        None => Err(type_error(format!(
            "descriptor '{name}' requires a 'generator' object but received a '{}'",
            vm.type_name(first)
        ))),
    }
}

/// What a method gives for the way the generator stopped.
fn answer(step: Step) -> R {
    match step {
        Step::Yielded(value) => Ok(value),
        Step::Returned(value) => Err(stop_iteration(value)),
    }
}

fn send(vm: &mut Vm, args: Args) -> R {
    let (r, given, name) = receiver(vm, &args, "send")?;
    takes(&name, given, 1, 1)?;
    answer(vm.resume_generator(r, Input::Send(args.positional[1]))?)
}

/// The methods without arguments that are slots in CPython, which words their errors by itself.
fn slot(vm: &Vm, args: &Args, name: &str) -> VmResult<ObjRef> {
    let (r, given, _) = receiver(vm, args, name)?;
    if given > 0 {
        return Err(type_error(format!("expected 0 arguments, got {given}")));
    }
    Ok(r)
}

fn next(vm: &mut Vm, args: Args) -> R {
    let r = slot(vm, &args, "__next__")?;
    answer(vm.resume_generator(r, Input::Send(Value::None))?)
}

fn iter(vm: &mut Vm, args: Args) -> R {
    slot(vm, &args, "__iter__")?;
    Ok(args.positional[0])
}

fn await_iterator(vm: &mut Vm, args: Args) -> R {
    let r = slot(vm, &args, "__await__")?;
    Ok(vm.heap.value(Object::CoroutineWrapper(r)))
}

fn close(vm: &mut Vm, args: Args) -> R {
    let (r, given, name) = receiver(vm, &args, "close")?;
    takes(&name, given, 0, 0)?;
    vm.close_generator(r)
}

fn throw(vm: &mut Vm, args: Args) -> R {
    let (r, given, _) = receiver(vm, &args, "throw")?;
    expected("throw", given, 1, 3)?;
    let second = args.positional.get(2).copied().unwrap_or(Value::None);
    let exception = vm.thrown_exception(args.positional[1], second)?;
    let roots = vm.root_all(&[exception]);
    let step = vm.throw_into(r, exception, &args.positional[1..]);
    vm.roots.truncate(roots);
    answer(step?)
}

impl Vm {
    /// The exception object that `throw(typ, value)` raises.
    fn thrown_exception(&mut self, typ: Value, value: Value) -> VmResult<Value> {
        if self.exception(typ).is_some() {
            if !matches!(value, Value::None) {
                return Err(type_error(
                    "instance exception may not have a separate value",
                ));
            }
            return Ok(typ);
        }
        match self.as_class(typ) {
            Some((_, class)) if matches!(class.layout, Layout::Exception(_)) => {}
            _ => {
                return Err(type_error(format!(
                    "exceptions must be classes or instances deriving from BaseException, not {}",
                    self.type_name(typ)
                )));
            }
        }
        if self.exception(value).is_some() {
            return Ok(value);
        }
        let args = match value {
            Value::None => Vec::new(),
            value => vec![value],
        };
        let made = self.call_value(typ, &args)?;
        if self.exception(made).is_none() {
            return Err(type_error("exceptions must derive from BaseException"));
        }
        Ok(made)
    }
}
