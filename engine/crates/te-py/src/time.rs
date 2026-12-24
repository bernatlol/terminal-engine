//! The clock, timers, tasks, tweens and signals (`docs/API.md` §6). The awaitables are Python
//! objects (`te._time`) that say here what they wait for.

use std::rc::Rc;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};
use te_api::time::{self, SignalHandle, TaskId, TimerId, TweenId};
use te_api::{Arg, Wait};

use crate::convert::{self, bind, function, given, number, raise, string, value_error};
use crate::engine::shared;
use crate::host::{self, PyHost, obj, to_arg};
use crate::pinned::Pinned;

/// The payload of a signal: its place among what tasks wait for.
#[pyclass(frozen, name = "SignalRef", module = "te._core")]
pub(crate) struct SignalRef(Pinned<Rc<SignalHandle>>);

/// What a coroutine yielded, if it is an `await` of something of the engine: an object of
/// `te._time.Wait`.
pub(crate) fn wait_of(value: &Bound<'_, PyAny>) -> PyResult<Option<Wait>> {
    let py = value.py();
    let class = host::runtime(py)?.getattr("Wait")?;
    if !value.is_instance(&class)? {
        return Ok(None);
    }
    let kind: String = value.getattr("kind")?.extract()?;
    let what = value.getattr("value")?;
    Ok(Some(match kind.as_str() {
        "seconds" => Wait::Seconds(what.extract()?),
        "frame" => Wait::NextFrame,
        "until" => Wait::Until(obj(&what)),
        "signal" => Wait::Signal(what.cast::<SignalRef>()?.get().0.get()?.id()),
        "tween" => Wait::Tween(TweenId(what.extract()?)),
        _ => return Ok(None),
    }))
}

#[pyfunction]
fn clock(py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
    let shared = shared()?;
    let value = match name {
        "time" => time::time(&shared).into_pyobject(py)?.into_any(),
        "dt" => time::dt(&shared).into_pyobject(py)?.into_any(),
        "fps" => time::fps(&shared).into_pyobject(py)?.into_any(),
        _ => time::frame(&shared).into_pyobject(py)?.into_any(),
    };
    Ok(value.unbind())
}

/// The seconds of `te.wait(s)`.
#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn wait_seconds(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<f64> {
    let values = bind(args, kwargs, "te.wait", &["s"], 1, &[])?;
    let seconds = number(given(&values[0])?, "te.wait: s")?;
    if seconds.is_nan() {
        return Err(value_error("te.wait: the time is not a number"));
    }
    Ok(seconds)
}

#[pyclass(frozen, name = "Timer", module = "te")]
struct Timer(TimerId);

#[pymethods]
impl Timer {
    #[pyo3(signature = (*args, **kwargs))]
    fn cancel(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        bind(args, kwargs, "Timer.cancel", &[], 0, &[])?;
        time::cancel_timer(&shared()?, self.0);
        Ok(())
    }
}

fn timer(
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
    name: &str,
    repeats: bool,
) -> PyResult<Timer> {
    let values = bind(args, kwargs, name, &["s", "fn"], 2, &[])?;
    let seconds = number(given(&values[0])?, &format!("{name}: s"))?;
    let call = function(given(&values[1])?, &format!("{name}: fn"))?;
    let shared = shared()?;
    let timer = if repeats {
        time::every(&shared, seconds, call)
    } else {
        time::after(&shared, seconds, call)
    };
    Ok(Timer(timer.map_err(raise)?))
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn after(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Timer> {
    timer(args, kwargs, "te.after", false)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn every(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Timer> {
    timer(args, kwargs, "te.every", true)
}

#[pyclass(frozen, name = "Task", module = "te")]
struct Task(TaskId);

#[pymethods]
impl Task {
    #[pyo3(signature = (*args, **kwargs))]
    fn cancel(
        &self,
        py: Python<'_>,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        bind(args, kwargs, "Task.cancel", &[], 0, &[])?;
        time::cancel_task(&shared()?, &mut PyHost, self.0).map_err(|e| host::engine_error(py, e))
    }

    #[getter]
    fn done(&self) -> PyResult<bool> {
        Ok(time::task_done(&shared()?, self.0))
    }
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn spawn(
    py: Python<'_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Task> {
    let values = bind(args, kwargs, "te.spawn", &["coro"], 1, &[])?;
    let coroutine = obj(given(&values[0])?);
    let task =
        time::spawn(&shared()?, &mut PyHost, coroutine).map_err(|e| host::engine_error(py, e))?;
    Ok(Task(task))
}

/// Starts a tween and gives its number.
#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn tween(
    py: Python<'_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<u64> {
    let names = &["obj", "prop", "to", "dur", "ease"];
    let values = bind(args, kwargs, "te.tween", names, 4, &[])?;
    let property = string(given(&values[1])?, "te.tween: prop")?;
    let duration = number(given(&values[3])?, "te.tween: dur")?;
    let ease = convert::optional_string(&values[4], "te.tween: ease")?;
    let target = obj(given(&values[0])?);
    let to = to_arg(given(&values[2])?);
    let started = time::tween(
        &shared()?,
        &mut PyHost,
        target,
        &property,
        to,
        duration,
        ease.as_deref().unwrap_or("quad_out"),
    );
    Ok(started.map_err(|e| host::engine_error(py, e))?.0)
}

#[pyfunction]
fn tween_cancel(tween: u64) -> PyResult<()> {
    time::cancel_tween(&shared()?, TweenId(tween));
    Ok(())
}

#[pyfunction]
fn tween_done(tween: u64) -> PyResult<bool> {
    Ok(time::tween_done(&shared()?, TweenId(tween)))
}

#[pyfunction]
fn new_signal() -> PyResult<SignalRef> {
    Ok(SignalRef(Pinned::new(time::new_signal(&shared()?))))
}

/// Wakes the tasks that await a signal. What is an object goes by reference, so that whoever
/// awaits gets the very objects.
#[pyfunction]
fn signal_wake(signal: &Bound<'_, SignalRef>, values: &Bound<'_, PyTuple>) -> PyResult<()> {
    let id = signal.get().0.get()?.id();
    let values: Vec<Arg> = values
        .iter()
        .map(|value| match to_arg(&value) {
            arg @ (Arg::None | Arg::Bool(_) | Arg::Int(_) | Arg::Float(_) | Arg::Str(_)) => arg,
            _ => Arg::Obj(obj(&value)),
        })
        .collect();
    time::emit(&shared()?, id, &values);
    Ok(())
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<SignalRef>()?;
    m.add_class::<Timer>()?;
    m.add_class::<Task>()?;
    macro_rules! add {
        ($($f:ident),*) => {
            $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
        };
    }
    add!(
        clock,
        wait_seconds,
        after,
        every,
        spawn,
        tween,
        tween_cancel,
        tween_done,
        new_signal,
        signal_wake
    );
    Ok(())
}
