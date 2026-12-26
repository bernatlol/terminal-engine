//! Values of scripts to Rust and back, and errors of the engine as exceptions.

use te_api::math::Vector;
use te_api::math::vec::VecRef;
use te_api::{ApiError, DVec2, DVec3, Error, ErrorClass, ErrorKind, Interrupt, Rgba};
use tern_lang::{ExcKind, HostValue, PyError, Value, Vm, VmResult};

use crate::context::ctx;
use crate::math::{ColorObject, RectObject};

fn exception(kind: ErrorKind) -> ExcKind {
    match kind {
        ErrorKind::Type => ExcKind::TypeError,
        ErrorKind::Value => ExcKind::ValueError,
        ErrorKind::Index => ExcKind::IndexError,
        ErrorKind::ZeroDivision => ExcKind::ZeroDivisionError,
        ErrorKind::Runtime => ExcKind::RuntimeError,
        ErrorKind::Permission => ExcKind::PermissionError,
        ErrorKind::FileNotFound => ExcKind::FileNotFoundError,
        ErrorKind::Os => ExcKind::OSError,
        ErrorKind::NotImplemented => ExcKind::NotImplementedError,
        ErrorKind::KeyboardInterrupt => ExcKind::KeyboardInterrupt,
    }
}

/// An error of the API as the exception of its kind. Ctrl+C at a question about a permission stops
/// the program as Ctrl+C does anywhere else: no `except` catches it.
pub(crate) fn raise(error: ApiError) -> Box<PyError> {
    if error.stops_program {
        return PyError::interrupt(Interrupt::CtrlC.code());
    }
    PyError::new(exception(error.kind), error.message)
}

pub(crate) fn type_error(message: impl Into<String>) -> Box<PyError> {
    PyError::new(ExcKind::TypeError, message.into())
}

pub(crate) fn value_error(message: impl Into<String>) -> Box<PyError> {
    PyError::new(ExcKind::ValueError, message.into())
}

pub(crate) fn not_implemented(what: &str) -> Box<PyError> {
    raise(ApiError::not_implemented(what))
}

/// What a call of the engine that runs script code failed with: the script's own error goes on as
/// it was.
pub(crate) fn engine_error(vm: &mut Vm, error: Error) -> Box<PyError> {
    match error {
        Error::Api(error) => raise(error),
        Error::Script(error) => script_error(vm, &error),
    }
}

/// An error that came out of a callback, to be raised again.
pub(crate) fn script_error(vm: &mut Vm, error: &te_api::ScriptError) -> Box<PyError> {
    let own = error
        .raised
        .as_ref()
        .and_then(|raised| raised.downcast_ref::<tern_lang::ScriptError>());
    if let Some(own) = own {
        return vm.reraise(own);
    }
    match error.class {
        ErrorClass::Interrupted(interrupt) => PyError::interrupt(interrupt.code()),
        ErrorClass::Error | ErrorClass::Exit(_) => PyError::new(
            error.kind.map_or(ExcKind::RuntimeError, exception),
            error.message.clone(),
        ),
    }
}

/// Whether an argument was left out, or given as `None`.
pub(crate) fn absent(value: Value) -> bool {
    matches!(value, Value::Undefined | Value::None)
}

fn kind_of(vm: &mut Vm, value: Value) -> String {
    let value = vm.to_host(value);
    vm.class_name(&value)
}

fn wrong(vm: &mut Vm, value: Value, what: &str, wanted: &str) -> Box<PyError> {
    let kind = kind_of(vm, value);
    type_error(format!("{what} must be {wanted}, not {kind}"))
}

/// A number. `what` names the function and the argument, as `te.cls: c`.
pub(crate) fn number(vm: &mut Vm, value: Value, what: &str) -> VmResult<f64> {
    match value {
        Value::Float(f) => Ok(f),
        Value::Int(i) => Ok(i as f64),
        Value::Bool(b) => Ok(f64::from(u8::from(b))),
        Value::Obj(_) => {
            // A subclass of `int` or `float`, such as a member of an `IntEnum`.
            let held = vm.to_host(value);
            for method in ["__float__", "__index__"] {
                match vm.invoke_method(&held, method, &[]) {
                    Ok(HostValue::Float(f)) => return Ok(f),
                    Ok(HostValue::Int(i)) => return Ok(i as f64),
                    _ => {}
                }
            }
            Err(wrong(vm, value, what, "a number"))
        }
        _ => Err(wrong(vm, value, what, "a number")),
    }
}

/// A number, or the default when it was left out or is `None`.
pub(crate) fn number_or(vm: &mut Vm, value: Value, what: &str, default: f64) -> VmResult<f64> {
    if absent(value) {
        return Ok(default);
    }
    number(vm, value, what)
}

pub(crate) fn integer(vm: &mut Vm, value: Value, what: &str) -> VmResult<i64> {
    match value {
        Value::Int(i) => Ok(i),
        Value::Bool(b) => Ok(i64::from(b)),
        Value::Obj(_) => {
            let held = vm.to_host(value);
            match vm.invoke_method(&held, "__index__", &[]) {
                Ok(HostValue::Int(i)) => Ok(i),
                _ => Err(wrong(vm, value, what, "an int")),
            }
        }
        _ => Err(wrong(vm, value, what, "an int")),
    }
}

pub(crate) fn integer_or(vm: &mut Vm, value: Value, what: &str, default: i64) -> VmResult<i64> {
    if absent(value) {
        return Ok(default);
    }
    integer(vm, value, what)
}

/// The truth of a value, or the default when it was left out.
pub(crate) fn truth_or(vm: &mut Vm, value: Value, default: bool) -> VmResult<bool> {
    if value.is_undefined() {
        return Ok(default);
    }
    let held = vm.to_host(value);
    vm.truth(&held).map_err(|e| vm.reraise(&e))
}

pub(crate) fn string(vm: &mut Vm, value: Value, what: &str) -> VmResult<String> {
    match vm.to_host(value) {
        HostValue::Str(text) => Ok(text),
        _ => Err(wrong(vm, value, what, "a str")),
    }
}

/// A string that may be left out or `None`.
pub(crate) fn optional_string(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<String>> {
    if absent(value) {
        return Ok(None);
    }
    string(vm, value, what).map(Some)
}

/// A string of the script.
pub(crate) fn text_value(vm: &mut Vm, text: &str) -> Value {
    vm.to_value(&HostValue::Str(text.to_string()))
}

/// The items of any iterable, held so that they stay alive.
pub(crate) fn items(vm: &mut Vm, value: Value) -> VmResult<Vec<HostValue>> {
    let held = vm.to_host(value);
    vm.items(&held).map_err(|e| vm.reraise(&e))
}

/// A `color`. A bare string is not one.
pub(crate) fn color(vm: &mut Vm, value: Value, what: &str) -> VmResult<Rgba> {
    match vm.payload::<ColorObject>(value) {
        Some(color) => Ok(color.0),
        None => Err(wrong(
            vm,
            value,
            what,
            "a color, such as color(\"tomato\") or color(255, 99, 71)",
        )),
    }
}

pub(crate) fn color_or(vm: &mut Vm, value: Value, what: &str, default: Rgba) -> VmResult<Rgba> {
    if absent(value) {
        return Ok(default);
    }
    color(vm, value, what)
}

pub(crate) fn optional_color(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<Rgba>> {
    if absent(value) {
        return Ok(None);
    }
    color(vm, value, what).map(Some)
}

/// The vector of a `vec2`, `vec3` or `vec4` object.
pub(crate) fn vector(vm: &mut Vm, value: Value) -> Option<VmResult<Vector>> {
    let vector = vm.payload::<VecRef>(value)?;
    Some(vector.get(&ctx(vm).shared).map_err(raise))
}

/// A point of the plane: a `vec2`, or a tuple or list of two numbers.
pub(crate) fn point(vm: &mut Vm, value: Value, what: &str) -> VmResult<DVec2> {
    if let Some(vector) = vector(vm, value) {
        return match vector? {
            Vector::V2(v) => Ok(v),
            other => Err(type_error(format!(
                "{what} must be a vec2, not {}",
                other.type_name()
            ))),
        };
    }
    let kind = kind_of(vm, value);
    if kind == "tuple" || kind == "list" {
        let parts = items(vm, value)?;
        if let [x, y] = &parts[..] {
            let x = vm.to_value(x);
            let x = number(vm, x, what)?;
            let y = vm.to_value(y);
            return Ok(DVec2::new(x, number(vm, y, what)?));
        }
    }
    Err(type_error(format!(
        "{what} must be a vec2 or a pair of numbers, not {kind}"
    )))
}

pub(crate) fn vec3(vm: &mut Vm, value: Value, what: &str) -> VmResult<DVec3> {
    match vector(vm, value).transpose()? {
        Some(Vector::V3(v)) => Ok(v),
        _ => Err(wrong(vm, value, what, "a vec3")),
    }
}

/// A `rect`, or a tuple or list of four numbers.
pub(crate) fn rectangle(vm: &mut Vm, value: Value, what: &str) -> VmResult<te_api::math::Rect> {
    if let Some(rect) = vm.payload::<RectObject>(value) {
        return Ok(rect.0);
    }
    let kind = kind_of(vm, value);
    if kind == "tuple" || kind == "list" {
        let parts = items(vm, value)?;
        if parts.len() == 4 {
            let mut numbers = [0.0; 4];
            for (number_of, part) in numbers.iter_mut().zip(&parts) {
                let part = vm.to_value(part);
                *number_of = number(vm, part, what)?;
            }
            let [x, y, w, h] = numbers;
            return Ok(te_api::math::Rect::new(x, y, w, h));
        }
    }
    Err(type_error(format!(
        "{what} must be a rect or four numbers, not {kind}"
    )))
}

/// A callable, or `None` when left out or `None`, held for the engine.
pub(crate) fn callback(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<te_api::Obj>> {
    if absent(value) {
        return Ok(None);
    }
    function(vm, value, what).map(Some)
}

/// A callable, held for the engine.
pub(crate) fn function(vm: &mut Vm, value: Value, what: &str) -> VmResult<te_api::Obj> {
    if !ctx(vm).is_callable(vm, value) {
        return Err(wrong(vm, value, what, "callable"));
    }
    Ok(te_api::Obj::new(vm.to_host(value)))
}
