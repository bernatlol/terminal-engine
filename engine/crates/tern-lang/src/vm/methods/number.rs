//! The methods of `int` and `float`.

use super::methods;
use crate::vm::Vm;
use crate::vm::args::takes;
use crate::vm::error::{VmResult, type_error};
use crate::vm::value::{Args, Value};

type R = VmResult<Value>;

methods! { INT:
    "bit_count" => bit_count, "bit_length" => bit_length, "conjugate" => conjugate,
    "is_integer" => int_is_integer,
}

methods! { FLOAT:
    "conjugate" => conjugate, "is_integer" => float_is_integer,
}

fn this_int(vm: &Vm, args: &Args, name: &str, max: usize) -> VmResult<i64> {
    args.no_keywords(name)?;
    takes(name, args.positional.len().saturating_sub(1), 0, max)?;
    match args.get(0) {
        Value::Int(i) => Ok(i),
        Value::Bool(b) => Ok(i64::from(b)),
        other => Err(type_error(format!(
            "descriptor requires a 'int' object but received '{}'",
            vm.type_name(other)
        ))),
    }
}

fn bit_length(vm: &mut Vm, args: Args) -> R {
    let n = this_int(vm, &args, "int.bit_length", 0)?;
    Ok(Value::Int(i64::from(64 - n.unsigned_abs().leading_zeros())))
}

fn bit_count(vm: &mut Vm, args: Args) -> R {
    let n = this_int(vm, &args, "int.bit_count", 0)?;
    Ok(Value::Int(i64::from(n.unsigned_abs().count_ones())))
}

fn conjugate(vm: &mut Vm, args: Args) -> R {
    let name = vm.method_name(&args, "conjugate");
    args.no_keywords(&name)?;
    takes(&name, args.positional.len().saturating_sub(1), 0, 0)?;
    let this = args.get(0);
    if matches!(this, Value::Int(_) | Value::Float(_)) {
        return Ok(this);
    }
    Ok(Value::Int(this_int(vm, &args, "conjugate", 0)?))
}

fn int_is_integer(vm: &mut Vm, args: Args) -> R {
    this_int(vm, &args, "int.is_integer", 0)?;
    Ok(Value::Bool(true))
}

fn float_is_integer(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("float.is_integer")?;
    takes(
        "float.is_integer",
        args.positional.len().saturating_sub(1),
        0,
        0,
    )?;
    match args.get(0) {
        Value::Float(f) => Ok(Value::Bool(f.is_finite() && f.fract() == 0.0)),
        other => Err(type_error(format!(
            "descriptor requires a 'float' object but received '{}'",
            vm.type_name(other)
        ))),
    }
}
