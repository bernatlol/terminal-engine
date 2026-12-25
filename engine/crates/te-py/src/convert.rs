//! Values of Python to Rust and back, the arguments of a call, and errors of the engine as
//! exceptions. The messages are those of `tern-bind`, so that both languages say the same.

use pyo3::exceptions::{
    PyAttributeError, PyFileNotFoundError, PyIndexError, PyKeyboardInterrupt,
    PyNotImplementedError, PyOSError, PyPermissionError, PyRuntimeError, PyTypeError, PyValueError,
    PyZeroDivisionError,
};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};
use te_api::math::{Rect, Vector};
use te_api::{ApiError, DVec2, DVec3, ErrorKind, Rgba};

use crate::values::{PyColor, PyRect, PyVec};

/// An error of the API as the exception of its kind.
pub(crate) fn raise(error: ApiError) -> PyErr {
    exception(error.kind, error.message)
}

pub(crate) fn exception(kind: ErrorKind, message: String) -> PyErr {
    match kind {
        ErrorKind::Type => PyTypeError::new_err(message),
        ErrorKind::Value => PyValueError::new_err(message),
        ErrorKind::Index => PyIndexError::new_err(message),
        ErrorKind::ZeroDivision => PyZeroDivisionError::new_err(message),
        ErrorKind::Runtime => PyRuntimeError::new_err(message),
        ErrorKind::Permission => PyPermissionError::new_err(message),
        ErrorKind::FileNotFound => PyFileNotFoundError::new_err(message),
        ErrorKind::Os => PyOSError::new_err(message),
        ErrorKind::NotImplemented => PyNotImplementedError::new_err(message),
        ErrorKind::KeyboardInterrupt => PyKeyboardInterrupt::new_err(()),
    }
}

pub(crate) fn type_error(message: impl Into<String>) -> PyErr {
    PyTypeError::new_err(message.into())
}

pub(crate) fn value_error(message: impl Into<String>) -> PyErr {
    PyValueError::new_err(message.into())
}

/// The error of assigning to what can only be read.
pub(crate) fn read_only(name: &str, class: &str) -> PyErr {
    PyAttributeError::new_err(format!(
        "property '{name}' of '{class}' object has no setter"
    ))
}

/// The arguments of a call, one place per parameter; `None` for one that was left out.
pub(crate) type Bound_<'py> = Option<Bound<'py, PyAny>>;

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Puts the arguments of a call in the places of the parameters, as Python does, with the name of
/// the function as `te.cls` in the messages.
pub(crate) fn bind<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
    function: &str,
    positional: &[&str],
    required: usize,
    keyword_only: &[&str],
) -> PyResult<Vec<Bound_<'py>>> {
    let fail = |message: String| Err(type_error(format!("{function}() {message}")));
    let given = args.len();
    let mut values: Vec<Bound_<'py>> = vec![None; positional.len() + keyword_only.len()];
    for (slot, value) in values.iter_mut().zip(args.iter()).take(positional.len()) {
        *slot = Some(value);
    }
    if let Some(kwargs) = kwargs {
        for (name, value) in kwargs.iter() {
            let name: String = name.extract()?;
            let at = positional
                .iter()
                .chain(keyword_only)
                .position(|&p| p == name);
            match at {
                Some(at) if values[at].is_none() => values[at] = Some(value),
                Some(_) => return fail(format!("got multiple values for argument '{name}'")),
                None => return fail(format!("got an unexpected keyword argument '{name}'")),
            }
        }
    }
    if given > positional.len() {
        let most = positional.len();
        let takes = if required == most {
            format!("{most} positional argument{}", plural(most))
        } else {
            format!("from {required} to {most} positional arguments")
        };
        let were = if given == 1 { "was" } else { "were" };
        return fail(format!("takes {takes} but {given} {were} given"));
    }
    let missing: Vec<String> = (0..required)
        .filter(|&at| values[at].is_none())
        .map(|at| format!("'{}'", positional[at]))
        .collect();
    if !missing.is_empty() {
        let names = match &missing[..] {
            [a] => a.clone(),
            [a, b] => format!("{a} and {b}"),
            [first @ .., last] => format!("{}, and {last}", first.join(", ")),
            [] => String::new(),
        };
        return fail(format!(
            "missing {} required positional argument{}: {names}",
            missing.len(),
            plural(missing.len())
        ));
    }
    Ok(values)
}

/// A parameter that was checked as required by [`bind`].
pub(crate) fn given<'a, 'py>(value: &'a Bound_<'py>) -> PyResult<&'a Bound<'py, PyAny>> {
    value
        .as_ref()
        .ok_or_else(|| type_error("a required argument is missing"))
}

pub(crate) fn kind_of(value: &Bound<'_, PyAny>) -> String {
    value
        .get_type()
        .name()
        .map(|name| name.to_string())
        .unwrap_or_else(|_| "object".to_string())
}

pub(crate) fn wrong(value: &Bound<'_, PyAny>, what: &str, wanted: &str) -> PyErr {
    type_error(format!("{what} must be {wanted}, not {}", kind_of(value)))
}

/// A number. `what` names the function and the argument, as `te.cls: c`.
pub(crate) fn number(value: &Bound<'_, PyAny>, what: &str) -> PyResult<f64> {
    if let Ok(f) = value.cast::<PyFloat>() {
        return Ok(f.value());
    }
    if (value.cast::<PyInt>().is_ok()
        || value.hasattr("__float__")?
        || value.hasattr("__index__")?)
        && let Ok(f) = value.extract::<f64>()
    {
        return Ok(f);
    }
    Err(wrong(value, what, "a number"))
}

/// A number, or the default when it was left out or is `None`.
pub(crate) fn number_or(value: &Bound_<'_>, what: &str, default: f64) -> PyResult<f64> {
    match value {
        Some(v) if !v.is_none() => number(v, what),
        _ => Ok(default),
    }
}

pub(crate) fn optional_number(value: &Bound_<'_>, what: &str) -> PyResult<Option<f64>> {
    match value {
        Some(v) if !v.is_none() => number(v, what).map(Some),
        _ => Ok(None),
    }
}

pub(crate) fn integer(value: &Bound<'_, PyAny>, what: &str) -> PyResult<i64> {
    if value.cast::<PyInt>().is_ok() || value.hasattr("__index__")? {
        return value
            .extract::<i64>()
            .map_err(|_| value_error(format!("{what} is too large")));
    }
    Err(wrong(value, what, "an int"))
}

pub(crate) fn integer_or(value: &Bound_<'_>, what: &str, default: i64) -> PyResult<i64> {
    match value {
        Some(v) if !v.is_none() => integer(v, what),
        _ => Ok(default),
    }
}

pub(crate) fn optional_integer(value: &Bound_<'_>, what: &str) -> PyResult<Option<i64>> {
    match value {
        Some(v) if !v.is_none() => integer(v, what).map(Some),
        _ => Ok(None),
    }
}

/// The truth of a value, or the default when it was left out.
pub(crate) fn truth_or(value: &Bound_<'_>, default: bool) -> PyResult<bool> {
    value.as_ref().map_or(Ok(default), |v| v.is_truthy())
}

pub(crate) fn string(value: &Bound<'_, PyAny>, what: &str) -> PyResult<String> {
    match value.cast::<PyString>() {
        Ok(text) => Ok(text.to_string_lossy().into_owned()),
        Err(_) => Err(wrong(value, what, "a str")),
    }
}

pub(crate) fn optional_string(value: &Bound_<'_>, what: &str) -> PyResult<Option<String>> {
    match value {
        Some(v) if !v.is_none() => string(v, what).map(Some),
        _ => Ok(None),
    }
}

/// The items of any iterable.
pub(crate) fn items<'py>(value: &Bound<'py, PyAny>) -> PyResult<Vec<Bound<'py, PyAny>>> {
    value.try_iter()?.collect()
}

/// The items of a tuple or a list, or nothing for another value.
pub(crate) fn sequence<'py>(value: &Bound<'py, PyAny>) -> PyResult<Option<Vec<Bound<'py, PyAny>>>> {
    if value.cast::<PyList>().is_ok() || value.cast::<PyTuple>().is_ok() {
        items(value).map(Some)
    } else {
        Ok(None)
    }
}

/// A `color`. A bare string is not one.
pub(crate) fn color(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Rgba> {
    match value.cast::<PyColor>() {
        Ok(color) => Ok(color.get().0),
        Err(_) => Err(wrong(
            value,
            what,
            "a color, such as color(\"tomato\") or color(255, 99, 71)",
        )),
    }
}

pub(crate) fn color_or(value: &Bound_<'_>, what: &str, default: Rgba) -> PyResult<Rgba> {
    match value {
        Some(v) if !v.is_none() => color(v, what),
        _ => Ok(default),
    }
}

pub(crate) fn optional_color(value: &Bound_<'_>, what: &str) -> PyResult<Option<Rgba>> {
    match value {
        Some(v) if !v.is_none() => color(v, what).map(Some),
        _ => Ok(None),
    }
}

/// The vector of a `vec2`, `vec3` or `vec4` object.
pub(crate) fn vector(value: &Bound<'_, PyAny>) -> Option<PyResult<Vector>> {
    value.cast::<PyVec>().ok().map(|v| v.get().value())
}

/// A point of the plane: a `vec2`, or a tuple or list of two numbers.
pub(crate) fn point(value: &Bound<'_, PyAny>, what: &str) -> PyResult<DVec2> {
    if let Some(vector) = vector(value) {
        return match vector? {
            Vector::V2(v) => Ok(v),
            other => Err(type_error(format!(
                "{what} must be a vec2, not {}",
                other.type_name()
            ))),
        };
    }
    if let Some(parts) = sequence(value)?
        && let [x, y] = &parts[..]
    {
        return Ok(DVec2::new(number(x, what)?, number(y, what)?));
    }
    Err(type_error(format!(
        "{what} must be a vec2 or a pair of numbers, not {}",
        kind_of(value)
    )))
}

pub(crate) fn vec3(value: &Bound<'_, PyAny>, what: &str) -> PyResult<DVec3> {
    match vector(value).transpose()? {
        Some(Vector::V3(v)) => Ok(v),
        _ => Err(wrong(value, what, "a vec3")),
    }
}

/// A `rect`, or a tuple or list of four numbers.
pub(crate) fn rectangle(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Rect> {
    if let Ok(rect) = value.cast::<PyRect>() {
        return Ok(rect.get().0);
    }
    if let Some(parts) = sequence(value)?
        && let [x, y, w, h] = &parts[..]
    {
        return Ok(Rect::new(
            number(x, what)?,
            number(y, what)?,
            number(w, what)?,
            number(h, what)?,
        ));
    }
    Err(type_error(format!(
        "{what} must be a rect or four numbers, not {}",
        kind_of(value)
    )))
}

/// A callable, held for the engine.
pub(crate) fn function(value: &Bound<'_, PyAny>, what: &str) -> PyResult<te_api::Obj> {
    if !value.is_callable() {
        return Err(wrong(value, what, "callable"));
    }
    Ok(crate::host::obj(value))
}

/// A callable, or `None` when left out or `None`.
pub(crate) fn callback(value: &Bound_<'_>, what: &str) -> PyResult<Option<te_api::Obj>> {
    match value {
        Some(v) if !v.is_none() => function(v, what).map(Some),
        _ => Ok(None),
    }
}

/// A bool as a Python object, without the case of `int`.
pub(crate) fn is_exact_bool(value: &Bound<'_, PyAny>) -> bool {
    value.cast::<PyBool>().is_ok()
}
