//! Keys, actions, the mouse, gamepads, typed text, the clipboard and the events that nodes get
//! (`docs/API.md` §5).

use std::rc::Rc;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};
use te_api::input::{self, InputEvent};

use crate::convert::{self, bind, given, raise, string, truth_or, type_error};
use crate::engine::shared;
use crate::pinned::Pinned;

/// The one argument of a function of one name.
fn name(
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
    function: &str,
    parameter: &str,
) -> PyResult<String> {
    let values = bind(args, kwargs, function, &[parameter], 1, &[])?;
    string(given(&values[0])?, function)
}

macro_rules! question {
    ($rust:ident, $export:literal, $what:literal, $parameter:literal, |$s:ident, $n:ident| $call:expr) => {
        #[pyfunction]
        #[pyo3(name = $export, signature = (*args, **kwargs))]
        #[allow(unused_braces)]
        fn $rust(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<bool> {
            let $n = name(args, kwargs, $what, $parameter)?;
            let $s = &shared()?;
            $call
        }
    };
}

question!(key_down, "key_down", "te.key_down", "k", |s, n| {
    input::key_down(s, &n).map_err(raise)
});
question!(key_pressed, "key_pressed", "te.key_pressed", "k", |s, n| {
    input::key_pressed(s, &n).map_err(raise)
});
question!(
    key_released,
    "key_released",
    "te.key_released",
    "k",
    |s, n| { input::key_released(s, &n).map_err(raise) }
);
question!(mouse_down, "mouse_down", "te.mouse.down", "b", |s, n| {
    input::mouse_down(s, &n).map_err(raise)
});
question!(
    mouse_pressed,
    "mouse_pressed",
    "te.mouse.pressed",
    "b",
    |s, n| { input::mouse_pressed(s, &n).map_err(raise) }
);
question!(
    mouse_released,
    "mouse_released",
    "te.mouse.released",
    "b",
    |s, n| { input::mouse_released(s, &n).map_err(raise) }
);
question!(
    action_down,
    "action_down",
    "te.action_down",
    "a",
    |s, n| Ok(input::action_down(s, &n))
);
question!(
    action_pressed,
    "action_pressed",
    "te.action_pressed",
    "a",
    |s, n| { Ok(input::action_pressed(s, &n)) }
);
question!(
    action_released,
    "action_released",
    "te.action_released",
    "a",
    |s, n| { Ok(input::action_released(s, &n)) }
);

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn axis(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<f64> {
    let values = bind(args, kwargs, "te.axis", &["neg", "pos"], 2, &[])?;
    let negative = string(given(&values[0])?, "te.axis: neg")?;
    let positive = string(given(&values[1])?, "te.axis: pos")?;
    input::axis(&shared()?, &negative, &positive).map_err(raise)
}

#[pyfunction]
#[pyo3(name = "bind", signature = (*args, **kwargs))]
fn bind_action(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.bind", &["action", "keys"], 2, &[])?;
    let action = string(given(&values[0])?, "te.bind: action")?;
    let keys = given(&values[1])?;
    let keys = if keys.cast::<pyo3::types::PyString>().is_ok() {
        vec![keys.extract::<String>()?]
    } else {
        let mut out = Vec::new();
        for key in convert::items(keys)? {
            out.push(string(&key, "te.bind: each key")?);
        }
        out
    };
    input::bind(&shared()?, &action, &keys).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn text_input(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<String> {
    bind(args, kwargs, "te.text_input", &[], 0, &[])?;
    Ok(input::text_input(&shared()?))
}

#[pyfunction]
fn mouse_get(py: Python<'_>, field: &str) -> PyResult<Py<PyAny>> {
    let mouse = input::mouse(&shared()?);
    let value = match field {
        "x" => mouse.x.into_pyobject(py)?.into_any(),
        "y" => mouse.y.into_pyobject(py)?.into_any(),
        "col" => mouse.col.into_pyobject(py)?.into_any(),
        "row" => mouse.row.into_pyobject(py)?.into_any(),
        "dx" => mouse.dx.into_pyobject(py)?.into_any(),
        "dy" => mouse.dy.into_pyobject(py)?.into_any(),
        "wheel" => mouse.wheel.into_pyobject(py)?.into_any(),
        _ => return Err(type_error(format!("te.mouse has no {field}"))),
    };
    Ok(value.unbind())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn mouse_capture(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<bool> {
    let values = bind(args, kwargs, "te.mouse.capture", &["on"], 1, &[])?;
    let on = truth_or(&values[0], false)?;
    Ok(input::mouse_capture(&shared()?, on))
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn clipboard_get(
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<String> {
    bind(args, kwargs, "te.clipboard.get", &[], 0, &[])?;
    Ok(input::clipboard_get(&shared()?))
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn clipboard_set(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.clipboard.set", &["s"], 1, &[])?;
    let text = string(given(&values[0])?, "te.clipboard.set: s")?;
    input::clipboard_set(&shared()?, &text);
    Ok(())
}

#[pyfunction]
fn gamepad_count() -> PyResult<usize> {
    Ok(input::gamepads(&shared()?))
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn gamepad_axis(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<f64> {
    let values = bind(args, kwargs, "Gamepad.axis", &["name"], 1, &[])?;
    let name = string(given(&values[0])?, "Gamepad.axis: name")?;
    input::gamepad_axis(&shared()?, &name).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn gamepad_down(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<bool> {
    let values = bind(args, kwargs, "Gamepad.down", &["btn"], 1, &[])?;
    let name = string(given(&values[0])?, "Gamepad.down: btn")?;
    input::gamepad_down(&shared()?, &name).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*_args, **_kwargs))]
fn gamepad_rumble(_args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    input::gamepad_rumble(&shared()?);
    Ok(())
}

// ----- Events -----

/// What a node's `input` gets. It shares the event, so that `consume()` is seen.
#[pyclass(frozen, name = "Event", module = "te")]
struct Event(Pinned<Rc<InputEvent>>);

pub(crate) fn event_object(py: Python<'_>, event: Rc<InputEvent>) -> PyResult<Bound<'_, PyAny>> {
    Ok(Bound::new(py, Event(Pinned::new(event)))?.into_any())
}

#[pymethods]
impl Event {
    #[getter]
    fn r#type(&self) -> PyResult<&'static str> {
        Ok(self.0.get()?.kind.name())
    }
    #[getter]
    fn key(&self) -> PyResult<Option<String>> {
        Ok(self.0.get()?.key.clone())
    }
    #[getter]
    fn pressed(&self) -> PyResult<Option<bool>> {
        Ok(self.0.get()?.pressed)
    }
    #[getter]
    fn x(&self) -> PyResult<Option<f64>> {
        Ok(self.0.get()?.x)
    }
    #[getter]
    fn y(&self) -> PyResult<Option<f64>> {
        Ok(self.0.get()?.y)
    }
    #[getter]
    fn col(&self) -> PyResult<Option<u16>> {
        Ok(self.0.get()?.col)
    }
    #[getter]
    fn row(&self) -> PyResult<Option<u16>> {
        Ok(self.0.get()?.row)
    }
    #[getter]
    fn button(&self) -> PyResult<Option<&'static str>> {
        Ok(self.0.get()?.button)
    }
    #[getter]
    fn wheel(&self) -> PyResult<Option<i64>> {
        Ok(self.0.get()?.wheel)
    }
    #[getter]
    fn text(&self) -> PyResult<Option<String>> {
        Ok(self.0.get()?.text.clone())
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn consume(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        bind(args, kwargs, "Event.consume", &[], 0, &[])?;
        self.0.get()?.consume();
        Ok(())
    }
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Event>()?;
    macro_rules! add {
        ($($f:ident),*) => {
            $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
        };
    }
    add!(
        key_down,
        key_pressed,
        key_released,
        mouse_down,
        mouse_pressed,
        mouse_released,
        action_down,
        action_pressed,
        action_released,
        axis,
        bind_action,
        text_input,
        mouse_get,
        mouse_capture,
        clipboard_get,
        clipboard_set,
        gamepad_count,
        gamepad_axis,
        gamepad_down,
        gamepad_rumble
    );
    Ok(())
}
