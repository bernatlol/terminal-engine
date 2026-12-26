//! `vec2`, `vec3`, `vec4`, `quat`, `mat4`, `color`, `rect`, rays and the functions on numbers
//! (`docs/API.md` §7).

use std::cell::Cell;

use pyo3::basic::CompareOp;
use pyo3::exceptions::{PyAttributeError, PyIndexError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyInt, PyTuple};
use te_api::math::color::{CONSTANTS, color_from_components, color_lerp};
use te_api::math::vec::VecRef;
use te_api::math::{Op, Operand, Ray, Rect, Vector, color_from_name, color_repr, funcs, mat, quat};
use te_api::{DMat4, DQuat, DVec3, Rgba, TargetKey};

use crate::convert::{
    self, bind, given, integer, number, number_or, raise, read_only, rectangle, type_error,
};
use crate::engine::shared;
use crate::pinned::Pinned;

// ----- Vectors -----

enum Store {
    /// A vector of its own.
    Own(Cell<Vector>),
    /// A property of a node.
    View(Pinned<VecRef>),
}

/// What `vec2`, `vec3` and `vec4` are.
#[pyclass(subclass, frozen, name = "vector")]
pub(crate) struct PyVec(Store);

// SAFETY: the `Cell` of an owned vector is only touched with the interpreter held, and a view is
// pinned to its thread.
unsafe impl Sync for PyVec {}

#[pyclass(frozen, extends = PyVec, name = "vec2")]
struct Vec2;
#[pyclass(frozen, extends = PyVec, name = "vec3")]
struct Vec3;
#[pyclass(frozen, extends = PyVec, name = "vec4")]
struct Vec4;

impl PyVec {
    pub fn value(&self) -> PyResult<Vector> {
        match &self.0 {
            Store::Own(value) => Ok(value.get()),
            Store::View(view) => view.get()?.get(&shared()?).map_err(raise),
        }
    }

    /// Changes the vector where it is: its own value, or the property of the node it views.
    fn write(&self, value: Vector) -> PyResult<()> {
        match &self.0 {
            Store::Own(own) => {
                own.set(value);
                Ok(())
            }
            Store::View(view) => view.get()?.set(&shared()?, value).map_err(raise),
        }
    }

    pub fn target_key(&self) -> Option<TargetKey> {
        match &self.0 {
            Store::Own(_) => None,
            Store::View(view) => view.get().ok()?.target_key(),
        }
    }

    fn create(py: Python<'_>, value: Vector, store: Store) -> PyResult<Bound<'_, PyVec>> {
        let base = PyClassInitializer::from(PyVec(store));
        Ok(match value.len() {
            2 => Bound::new(py, base.add_subclass(Vec2))?.into_super(),
            3 => Bound::new(py, base.add_subclass(Vec3))?.into_super(),
            _ => Bound::new(py, base.add_subclass(Vec4))?.into_super(),
        })
    }

    /// A new vector of its own.
    pub fn owned(py: Python<'_>, value: Vector) -> PyResult<Bound<'_, PyVec>> {
        Self::create(py, value, Store::Own(Cell::new(value)))
    }

    /// A vector that views a property of a node.
    pub fn view(py: Python<'_>, value: Vector, view: VecRef) -> PyResult<Bound<'_, PyVec>> {
        Self::create(py, value, Store::View(Pinned::new(view)))
    }

    fn operate<'py>(
        &self,
        other: &Bound<'py, PyAny>,
        op: Op,
        reflected: bool,
    ) -> PyResult<Option<Vector>> {
        let value = self.value()?;
        let Some(other) = operand(other)? else {
            return Ok(None);
        };
        let (left, right) = if reflected {
            (other, Operand::Vector(value))
        } else {
            (Operand::Vector(value), other)
        };
        Vector::binary(op, left, right).map(Some).map_err(raise)
    }

    fn binary<'py>(
        &self,
        other: &Bound<'py, PyAny>,
        op: Op,
        reflected: bool,
    ) -> PyResult<Py<PyAny>> {
        let py = other.py();
        Ok(match self.operate(other, op, reflected)? {
            Some(result) => PyVec::owned(py, result)?.into_any().unbind(),
            None => py.NotImplemented(),
        })
    }

    fn assign(&self, other: &Bound<'_, PyAny>, op: Op, sign: &str) -> PyResult<()> {
        match self.operate(other, op, false)? {
            Some(result) => self.write(result),
            None => Err(type_error(format!(
                "unsupported operand type(s) for {sign}: '{}' and '{}'",
                self.value()?.type_name(),
                convert::kind_of(other)
            ))),
        }
    }

    fn component(&self, at: i64) -> PyResult<f64> {
        self.value()?.get(at).map_err(raise)
    }

    fn set_component(&self, at: usize, value: &Bound<'_, PyAny>) -> PyResult<()> {
        let now = self.value()?;
        let new = number(value, "a vector component")?;
        self.write(now.with(at, new))
    }
}

fn scalar(value: &Bound<'_, PyAny>) -> Option<f64> {
    number(value, "").ok()
}

/// A vector or a number, or `None` for what a vector does not operate with.
fn operand(value: &Bound<'_, PyAny>) -> PyResult<Option<Operand>> {
    if let Some(vector) = convert::vector(value) {
        return Ok(Some(Operand::Vector(vector?)));
    }
    Ok(scalar(value).map(Operand::Scalar))
}

fn unhashable(kind: &str) -> PyErr {
    type_error(format!("unhashable type: '{kind}'"))
}

/// The vector argument of a method.
fn other_vector(value: &Bound<'_, PyAny>, method: &str) -> PyResult<Vector> {
    match operand(value)? {
        Some(Operand::Vector(vector)) => Ok(vector),
        _ => Err(type_error(format!("{method}() takes a vector"))),
    }
}

fn not_implemented_unless_eq(
    py: Python<'_>,
    equal: Option<bool>,
    op: CompareOp,
) -> PyResult<Py<PyAny>> {
    let result = match (equal, op) {
        (Some(equal), CompareOp::Eq) => equal,
        (Some(equal), CompareOp::Ne) => !equal,
        _ => return Ok(py.NotImplemented()),
    };
    Ok(result.into_pyobject(py)?.to_owned().into_any().unbind())
}

#[pymethods]
impl PyVec {
    /// Vectors change, so they are not keys.
    fn __hash__(&self) -> PyResult<isize> {
        Err(unhashable(self.value()?.type_name()))
    }

    fn __add__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Add, false)
    }
    fn __radd__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Add, true)
    }
    fn __iadd__(&self, o: &Bound<'_, PyAny>) -> PyResult<()> {
        self.assign(o, Op::Add, "+=")
    }
    fn __sub__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Sub, false)
    }
    fn __rsub__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Sub, true)
    }
    fn __isub__(&self, o: &Bound<'_, PyAny>) -> PyResult<()> {
        self.assign(o, Op::Sub, "-=")
    }
    fn __mul__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Mul, false)
    }
    fn __rmul__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Mul, true)
    }
    fn __imul__(&self, o: &Bound<'_, PyAny>) -> PyResult<()> {
        self.assign(o, Op::Mul, "*=")
    }
    fn __truediv__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Div, false)
    }
    fn __rtruediv__(&self, o: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.binary(o, Op::Div, true)
    }
    fn __itruediv__(&self, o: &Bound<'_, PyAny>) -> PyResult<()> {
        self.assign(o, Op::Div, "/=")
    }

    fn __neg__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, self.value()?.negated())
    }
    fn __pos__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, self.value()?)
    }
    fn copy<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, self.value()?)
    }
    fn __copy__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, self.value()?)
    }
    fn __deepcopy__<'py>(
        &self,
        py: Python<'py>,
        _memo: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, self.value()?)
    }

    fn __richcmp__(&self, o: &Bound<'_, PyAny>, op: CompareOp) -> PyResult<Py<PyAny>> {
        let value = self.value()?;
        let equal = match operand(o)? {
            Some(Operand::Vector(other)) => Some(value == other),
            _ => None,
        };
        not_implemented_unless_eq(o.py(), equal, op)
    }

    fn __repr__(&self) -> PyResult<String> {
        Ok(self.value()?.repr())
    }

    fn __len__(&self) -> PyResult<usize> {
        Ok(self.value()?.len())
    }

    fn __getitem__(&self, index: &Bound<'_, PyAny>) -> PyResult<f64> {
        self.component(integer(index, "a vector index")?)
    }

    fn __setitem__(&self, index: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<()> {
        let now = self.value()?;
        let index = integer(index, "a vector index")?;
        let new = number(value, "a vector component")?;
        now.get(index).map_err(raise)?;
        let at = if index < 0 {
            index + now.len() as i64
        } else {
            index
        };
        self.write(now.with(at as usize, new))
    }

    /// The swizzles, such as `v.xy` and `v.xz`.
    fn __getattr__(&self, py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
        let value = self.value()?;
        let picked = (2..=4)
            .contains(&name.len())
            .then(|| value.swizzle(name))
            .flatten();
        match picked {
            Some(Operand::Vector(picked)) => Ok(PyVec::owned(py, picked)?.into_any().unbind()),
            Some(Operand::Scalar(picked)) => Ok(picked.into_pyobject(py)?.into_any().unbind()),
            None => Err(PyAttributeError::new_err(format!(
                "'{}' object has no attribute '{name}'",
                value.type_name()
            ))),
        }
    }

    fn length(&self) -> PyResult<f64> {
        Ok(self.value()?.length())
    }
    fn length_sq(&self) -> PyResult<f64> {
        Ok(self.value()?.length_sq())
    }
    fn normalized<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, self.value()?.normalized())
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn dot(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<f64> {
        let values = bind(args, kwargs, "dot", &["o"], 1, &[])?;
        let other = other_vector(given(&values[0])?, "dot")?;
        self.value()?.dot(other).map_err(raise)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn distance(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<f64> {
        let values = bind(args, kwargs, "distance", &["o"], 1, &[])?;
        let other = other_vector(given(&values[0])?, "distance")?;
        self.value()?.distance(other).map_err(raise)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn lerp<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyVec>> {
        let values = bind(args, kwargs, "lerp", &["o", "t"], 2, &[])?;
        let other = other_vector(given(&values[0])?, "lerp")?;
        let t = number(given(&values[1])?, "lerp: t")?;
        PyVec::owned(args.py(), self.value()?.lerp(other, t).map_err(raise)?)
    }

    #[getter]
    fn x(&self) -> PyResult<f64> {
        self.component(0)
    }
    #[setter]
    fn set_x(&self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        self.set_component(0, v)
    }
    #[getter]
    fn y(&self) -> PyResult<f64> {
        self.component(1)
    }
    #[setter]
    fn set_y(&self, v: &Bound<'_, PyAny>) -> PyResult<()> {
        self.set_component(1, v)
    }
}

/// The value of a new vector from the arguments of its constructor.
fn construct<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
    len: usize,
) -> PyResult<PyClassInitializer<PyVec>> {
    let names = &["x", "y", "z", "w"][..len];
    let values = bind(args, kwargs, &format!("vec{len}"), names, 0, &[])?;
    let mut operands = Vec::new();
    for value in values.iter().flatten() {
        match operand(value)? {
            Some(operand) => operands.push(operand),
            None => {
                return Err(type_error(format!(
                    "vec{len}() takes numbers or a vec{len}"
                )));
            }
        }
    }
    let value = Vector::construct(len, &operands).map_err(raise)?;
    Ok(PyClassInitializer::from(PyVec(Store::Own(Cell::new(
        value,
    )))))
}

#[pymethods]
impl Vec2 {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PyClassInitializer<Vec2>> {
        Ok(construct(args, kwargs, 2)?.add_subclass(Vec2))
    }

    fn angle(slf: PyRef<'_, Self>) -> PyResult<f64> {
        slf.as_super().value()?.angle().map_err(raise)
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn rotated<'py>(
        slf: PyRef<'py, Self>,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyVec>> {
        let values = bind(args, kwargs, "rotated", &["a"], 1, &[])?;
        let angle = number(given(&values[0])?, "rotated: a")?;
        let result = slf.as_super().value()?.rotated(angle).map_err(raise)?;
        PyVec::owned(args.py(), result)
    }
}

#[pymethods]
impl Vec3 {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PyClassInitializer<Vec3>> {
        Ok(construct(args, kwargs, 3)?.add_subclass(Vec3))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn cross<'py>(
        slf: PyRef<'py, Self>,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyVec>> {
        let values = bind(args, kwargs, "cross", &["o"], 1, &[])?;
        let other = other_vector(given(&values[0])?, "cross")?;
        let result = slf.as_super().value()?.cross(other).map_err(raise)?;
        PyVec::owned(args.py(), result)
    }

    #[getter]
    fn z(slf: PyRef<'_, Self>) -> PyResult<f64> {
        slf.as_super().component(2)
    }
    #[setter]
    fn set_z(slf: PyRef<'_, Self>, v: &Bound<'_, PyAny>) -> PyResult<()> {
        slf.as_super().set_component(2, v)
    }
}

#[pymethods]
impl Vec4 {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PyClassInitializer<Vec4>> {
        Ok(construct(args, kwargs, 4)?.add_subclass(Vec4))
    }

    #[getter]
    fn z(slf: PyRef<'_, Self>) -> PyResult<f64> {
        slf.as_super().component(2)
    }
    #[setter]
    fn set_z(slf: PyRef<'_, Self>, v: &Bound<'_, PyAny>) -> PyResult<()> {
        slf.as_super().set_component(2, v)
    }
    #[getter]
    fn w(slf: PyRef<'_, Self>) -> PyResult<f64> {
        slf.as_super().component(3)
    }
    #[setter]
    fn set_w(slf: PyRef<'_, Self>, v: &Bound<'_, PyAny>) -> PyResult<()> {
        slf.as_super().set_component(3, v)
    }
}

// ----- quat -----

#[pyclass(frozen, name = "quat")]
pub(crate) struct PyQuat(pub DQuat);

/// The rotation of a `quat` object.
pub(crate) fn quat_of(value: &Bound<'_, PyAny>, what: &str) -> PyResult<DQuat> {
    value
        .cast::<PyQuat>()
        .map(|q| q.get().0)
        .map_err(|_| type_error(format!("{what} must be a quat")))
}

#[pymethods]
impl PyQuat {
    fn __hash__(&self) -> PyResult<isize> {
        Err(unhashable("quat"))
    }

    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let values = bind(args, kwargs, "quat", &["x", "y", "z", "w"], 0, &[])?;
        if values.iter().all(Option::is_none) {
            return Ok(PyQuat(DQuat::IDENTITY));
        }
        if values.iter().any(Option::is_none) {
            return Err(type_error("quat() takes no arguments or 4 numbers"));
        }
        let mut n = [0.0; 4];
        for (n, value) in n.iter_mut().zip(&values) {
            *n = number(given(value)?, "quat")?;
        }
        Ok(PyQuat(quat::quat(n[0], n[1], n[2], n[3]).map_err(raise)?))
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn from_euler(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let v = bind(args, kwargs, "quat.from_euler", &["x", "y", "z"], 3, &[])?;
        let x = number(given(&v[0])?, "quat.from_euler: x")?;
        let y = number(given(&v[1])?, "quat.from_euler: y")?;
        let z = number(given(&v[2])?, "quat.from_euler: z")?;
        Ok(PyQuat(quat::from_euler(x, y, z)))
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn look_at(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let v = bind(args, kwargs, "quat.look_at", &["dir", "up"], 1, &[])?;
        let dir = convert::vec3(given(&v[0])?, "quat.look_at: dir")?;
        let up = match &v[1] {
            Some(up) if !up.is_none() => convert::vec3(up, "quat.look_at: up")?,
            _ => DVec3::Y,
        };
        Ok(PyQuat(quat::look_at(dir, up).map_err(raise)?))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn slerp(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Self> {
        let v = bind(args, kwargs, "slerp", &["o", "t"], 2, &[])?;
        let other = quat_of(given(&v[0])?, "slerp: o")?;
        let t = number(given(&v[1])?, "slerp: t")?;
        Ok(PyQuat(quat::slerp(self.0, other, t)))
    }

    /// `q @ v` turns a vector; `q @ r` and `q * r` put rotations one after the other.
    fn __matmul__(&self, other: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let py = other.py();
        if let Ok(r) = other.cast::<PyQuat>() {
            let product = (self.0 * r.get().0).normalize();
            return Ok(Py::new(py, PyQuat(product))?.into_any());
        }
        match operand(other)? {
            Some(Operand::Vector(Vector::V3(v))) => Ok(PyVec::owned(py, Vector::V3(self.0 * v))?
                .into_any()
                .unbind()),
            _ => Ok(py.NotImplemented()),
        }
    }

    fn __mul__(&self, other: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        self.__matmul__(other)
    }

    fn __richcmp__(&self, o: &Bound<'_, PyAny>, op: CompareOp) -> PyResult<Py<PyAny>> {
        let equal = o.cast::<PyQuat>().ok().map(|q| self.0 == q.get().0);
        not_implemented_unless_eq(o.py(), equal, op)
    }

    fn __repr__(&self) -> String {
        quat::repr(self.0)
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }
    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }

    #[getter]
    fn x(&self) -> f64 {
        self.0.x
    }
    #[getter]
    fn y(&self) -> f64 {
        self.0.y
    }
    #[getter]
    fn z(&self) -> f64 {
        self.0.z
    }
    #[getter]
    fn w(&self) -> f64 {
        self.0.w
    }
    #[setter]
    fn set_x(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("x", "quat"))
    }
    #[setter]
    fn set_y(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("y", "quat"))
    }
    #[setter]
    fn set_z(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("z", "quat"))
    }
    #[setter]
    fn set_w(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("w", "quat"))
    }
}

// ----- mat4 -----

#[pyclass(frozen, name = "mat4")]
pub(crate) struct PyMat(pub DMat4);

#[pymethods]
impl PyMat {
    fn __hash__(&self) -> PyResult<isize> {
        Err(unhashable("mat4"))
    }

    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        bind(args, kwargs, "mat4", &[], 0, &[])?;
        Ok(PyMat(DMat4::IDENTITY))
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn perspective(
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Self> {
        let names = &["fov_y", "aspect", "near", "far"];
        let v = bind(args, kwargs, "mat4.perspective", names, 4, &[])?;
        let mut n = [0.0; 4];
        for (n, value) in n.iter_mut().zip(&v) {
            *n = number(given(value)?, "mat4.perspective")?;
        }
        Ok(PyMat(
            mat::perspective(n[0], n[1], n[2], n[3]).map_err(raise)?,
        ))
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn translation(
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Self> {
        let v = bind(args, kwargs, "mat4.translation", &["v"], 1, &[])?;
        let v = convert::vec3(given(&v[0])?, "mat4.translation: v")?;
        Ok(PyMat(mat::translation(v)))
    }

    #[staticmethod]
    #[pyo3(signature = (*args, **kwargs))]
    fn rotation(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let v = bind(args, kwargs, "mat4.rotation", &["q"], 1, &[])?;
        let q = quat_of(given(&v[0])?, "mat4.rotation: q")?;
        Ok(PyMat(mat::rotation(q)))
    }

    fn inverse(&self) -> PyResult<Self> {
        Ok(PyMat(mat::inverse(self.0).map_err(raise)?))
    }

    fn __matmul__(&self, other: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let py = other.py();
        if let Ok(n) = other.cast::<PyMat>() {
            return Ok(Py::new(py, PyMat(self.0 * n.get().0))?.into_any());
        }
        let result = match operand(other)? {
            Some(Operand::Vector(Vector::V3(v))) => Vector::V3(mat::transform_point(self.0, v)),
            Some(Operand::Vector(Vector::V4(v))) => Vector::V4(self.0 * v),
            _ => return Ok(py.NotImplemented()),
        };
        Ok(PyVec::owned(py, result)?.into_any().unbind())
    }

    fn __richcmp__(&self, o: &Bound<'_, PyAny>, op: CompareOp) -> PyResult<Py<PyAny>> {
        let equal = o.cast::<PyMat>().ok().map(|m| self.0 == m.get().0);
        not_implemented_unless_eq(o.py(), equal, op)
    }

    fn __repr__(&self) -> String {
        mat::repr(self.0)
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }
    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }
}

// ----- color -----

#[pyclass(frozen, name = "color")]
pub(crate) struct PyColor(pub Rgba);

#[pymethods]
impl PyColor {
    #[new]
    #[pyo3(signature = (*args, **kwargs))]
    fn new(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let values = bind(args, kwargs, "color", &["r", "g", "b", "a"], 1, &[])?;
        let count = values.iter().filter(|v| v.is_some()).count();
        let first = given(&values[0])?;
        let value = if count == 1 && first.cast::<pyo3::types::PyString>().is_ok() {
            color_from_name(&first.extract::<String>()?).map_err(raise)?
        } else if (count == 3 || count == 4) && values[2].is_some() {
            let mut n = [255; 4];
            for (n, value) in n.iter_mut().zip(&values) {
                if let Some(value) = value {
                    *n = integer(value, "color")?;
                }
            }
            color_from_components(n[0], n[1], n[2], n[3]).map_err(raise)?
        } else {
            return Err(type_error(
                "color() takes a name such as \"tomato\" or \"#rrggbb\", or r, g, b and \
                 optionally a",
            ));
        };
        Ok(PyColor(value))
    }

    fn __richcmp__(&self, o: &Bound<'_, PyAny>, op: CompareOp) -> PyResult<Py<PyAny>> {
        let equal = o.cast::<PyColor>().ok().map(|c| self.0 == c.get().0);
        not_implemented_unless_eq(o.py(), equal, op)
    }

    fn __hash__(&self) -> u32 {
        u32::from_be_bytes([self.0.r, self.0.g, self.0.b, self.0.a])
    }

    fn __repr__(&self) -> String {
        color_repr(self.0)
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }
    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn lerp(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Self> {
        let v = bind(args, kwargs, "lerp", &["o", "t"], 2, &[])?;
        let other = convert::color(given(&v[0])?, "lerp: o")?;
        let t = number(given(&v[1])?, "lerp: t")?;
        Ok(PyColor(color_lerp(self.0, other, t)))
    }

    #[getter]
    fn r(&self) -> u8 {
        self.0.r
    }
    #[getter]
    fn g(&self) -> u8 {
        self.0.g
    }
    #[getter]
    fn b(&self) -> u8 {
        self.0.b
    }
    #[getter]
    fn a(&self) -> u8 {
        self.0.a
    }
    #[getter]
    fn rgb<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        let c = self.0;
        let rgb = DVec3::new(f64::from(c.r), f64::from(c.g), f64::from(c.b));
        PyVec::owned(py, Vector::V3(rgb))
    }
    #[setter]
    fn set_r(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("r", "color"))
    }
    #[setter]
    fn set_g(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("g", "color"))
    }
    #[setter]
    fn set_b(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("b", "color"))
    }
    #[setter]
    fn set_a(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("a", "color"))
    }
    #[setter]
    fn set_rgb(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("rgb", "color"))
    }
}

// ----- rect -----

#[pyclass(frozen, name = "rect")]
pub(crate) struct PyRect(pub Rect);

#[pymethods]
impl PyRect {
    fn __richcmp__(&self, o: &Bound<'_, PyAny>, op: CompareOp) -> PyResult<Py<PyAny>> {
        let equal = o.cast::<PyRect>().ok().map(|r| self.0 == r.get().0);
        not_implemented_unless_eq(o.py(), equal, op)
    }

    fn __hash__(&self) -> u64 {
        let r = self.0;
        // Zero and its negative are equal.
        let hash = [r.x, r.y, r.w, r.h]
            .into_iter()
            .fold(0u64, |h, v| h.wrapping_mul(1_000_003) ^ (v + 0.0).to_bits());
        hash >> 3
    }

    fn __repr__(&self) -> String {
        self.0.repr()
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }
    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn contains(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<bool> {
        let v = bind(args, kwargs, "contains", &["p"], 1, &[])?;
        let p = convert::point(given(&v[0])?, "contains: p")?;
        Ok(self.0.contains(p))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn intersects(
        &self,
        args: &Bound<'_, PyTuple>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<bool> {
        let v = bind(args, kwargs, "intersects", &["r"], 1, &[])?;
        let other = rectangle(given(&v[0])?, "intersects: r")?;
        Ok(self.0.intersects(other))
    }

    #[getter]
    fn x(&self) -> f64 {
        self.0.x
    }
    #[getter]
    fn y(&self) -> f64 {
        self.0.y
    }
    #[getter]
    fn w(&self) -> f64 {
        self.0.w
    }
    #[getter]
    fn h(&self) -> f64 {
        self.0.h
    }
    #[setter]
    fn set_x(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("x", "rect"))
    }
    #[setter]
    fn set_y(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("y", "rect"))
    }
    #[setter]
    fn set_w(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("w", "rect"))
    }
    #[setter]
    fn set_h(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("h", "rect"))
    }
}

// ----- Ray -----

#[pyclass(frozen, name = "Ray")]
pub(crate) struct PyRay(pub Ray);

#[pymethods]
impl PyRay {
    #[getter]
    fn origin<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, Vector::V3(self.0.origin))
    }

    #[getter]
    fn direction<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyVec>> {
        PyVec::owned(py, Vector::V3(self.0.direction))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn at<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyVec>> {
        let v = bind(args, kwargs, "Ray.at", &["t"], 1, &[])?;
        let t = number(given(&v[0])?, "Ray.at: t")?;
        PyVec::owned(args.py(), Vector::V3(self.0.at(t)))
    }

    /// `origin, direction = ray`.
    fn __getitem__<'py>(
        &self,
        py: Python<'py>,
        index: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyVec>> {
        match integer(index, "a Ray index")? {
            0 | -2 => self.origin(py),
            1 | -1 => self.direction(py),
            _ => Err(PyIndexError::new_err("Ray index out of range")),
        }
    }

    fn __len__(&self) -> usize {
        2
    }

    fn __copy__(slf: Py<Self>) -> Py<Self> {
        slf
    }
    fn __deepcopy__(slf: Py<Self>, _memo: &Bound<'_, PyAny>) -> Py<Self> {
        slf
    }
    #[setter]
    fn set_origin(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("origin", "Ray"))
    }
    #[setter]
    fn set_direction(&self, _value: &Bound<'_, PyAny>) -> PyResult<()> {
        Err(read_only("direction", "Ray"))
    }
}

// ----- Functions -----

/// The numbers of a call whose parameters are all required.
fn numbers<const N: usize>(
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
    function: &str,
    names: [&str; N],
) -> PyResult<[f64; N]> {
    let values = bind(args, kwargs, function, &names, N, &[])?;
    let mut out = [0.0; N];
    for ((out, value), name) in out.iter_mut().zip(&values).zip(names) {
        *out = number(given(value)?, &format!("{function}: {name}"))?;
    }
    Ok(out)
}

macro_rules! function {
    ($rust:ident, $name:literal, [$($param:literal),+], |$($v:ident),+| -> $out:ty { $body:expr }) => {
        #[pyfunction]
        #[pyo3(name = $name, signature = (*args, **kwargs))]
        fn $rust(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<$out> {
            let [$($v),+] = numbers(args, kwargs, concat!("te.", $name), [$($param),+])?;
            $body
        }
    };
}

function!(lerp, "lerp", ["a", "b", "t"], |a, b, t| -> f64 {
    Ok(funcs::lerp(a, b, t))
});
/// `te.clamp`: of three ints an int comes out, and a float otherwise.
#[pyfunction]
#[pyo3(name = "clamp", signature = (*args, **kwargs))]
fn clamp<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = args.py();
    let names = ["x", "low", "high"];
    let values = bind(args, kwargs, "te.clamp", &names, 3, &[])?;
    // A float is not extracted as an int.
    let int = |i: usize| values[i].as_ref().and_then(|v| v.extract::<i64>().ok());
    if let (Some(x), Some(low), Some(high)) = (int(0), int(1), int(2)) {
        let out = funcs::clamp_int(x, low, high).map_err(raise)?;
        return Ok(out.into_pyobject(py)?.into_any());
    }
    // Ints too large for that are compared as the ints they are: as floats they would lose digits.
    if let [Some(x), Some(low), Some(high)] = [0, 1, 2].map(|i| values[i].as_ref())
        && [x, low, high].iter().all(|v| v.is_instance_of::<PyInt>())
    {
        if low.gt(high)? {
            return Err(PyValueError::new_err(format!(
                "te.clamp: low ({low}) must not be above high ({high})"
            )));
        }
        let out = if x.lt(low)? {
            low
        } else if x.gt(high)? {
            high
        } else {
            x
        };
        return Ok(out.clone());
    }
    let [x, low, high] = numbers(args, kwargs, "te.clamp", names)?;
    let out = funcs::clamp(x, low, high).map_err(raise)?;
    Ok(out.into_pyobject(py)?.into_any())
}
function!(remap, "remap", ["x", "a", "b", "c", "d"], |x,
                                                      a,
                                                      b,
                                                      c,
                                                      d|
 -> f64 {
    funcs::remap(x, a, b, c, d).map_err(raise)
});
function!(
    smoothstep,
    "smoothstep",
    ["edge0", "edge1", "x"],
    |a, b, x| -> f64 { Ok(funcs::smoothstep(a, b, x)) }
);
function!(deg, "deg", ["r"], |r| -> f64 { Ok(funcs::deg(r)) });
function!(rad, "rad", ["d"], |d| -> f64 { Ok(funcs::rad(d)) });
function!(sign, "sign", ["x"], |x| -> i64 { Ok(funcs::sign(x)) });
function!(
    approach,
    "approach",
    ["value", "target", "step"],
    |v, t, s| -> f64 { funcs::approach(v, t, s).map_err(raise) }
);

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn noise(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<f64> {
    let v = bind(args, kwargs, "te.noise", &["x", "y", "z"], 1, &[])?;
    let x = number(given(&v[0])?, "te.noise: x")?;
    let y = number_or(&v[1], "te.noise: y", 0.0)?;
    let z = number_or(&v[2], "te.noise: z", 0.0)?;
    Ok(te_api::math::noise::noise(x, y, z))
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn fbm(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<f64> {
    let names = &["x", "y", "z", "octaves", "lacunarity", "gain"];
    let v = bind(args, kwargs, "te.fbm", names, 1, &[])?;
    let x = number(given(&v[0])?, "te.fbm: x")?;
    let y = number_or(&v[1], "te.fbm: y", 0.0)?;
    let z = number_or(&v[2], "te.fbm: z", 0.0)?;
    let octaves = convert::integer_or(&v[3], "te.fbm: octaves", 4)?;
    let lacunarity = number_or(&v[4], "te.fbm: lacunarity", 2.0)?;
    let gain = number_or(&v[5], "te.fbm: gain", 0.5)?;
    te_api::math::noise::fbm(x, y, z, octaves, lacunarity, gain).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn ease(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<f64> {
    let v = bind(args, kwargs, "te.ease", &["name", "t"], 2, &[])?;
    let name = convert::string(given(&v[0])?, "te.ease: name")?;
    let t = number(given(&v[1])?, "te.ease: t")?;
    te_api::math::ease::ease(&name, t).map_err(raise)
}

/// The named colors, `te.WHITE` and the others.
#[pyfunction]
fn color_constants() -> Vec<(&'static str, PyColor)> {
    CONSTANTS
        .into_iter()
        .map(|(name, value)| (name, PyColor(value)))
        .collect()
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    // The names of the types are the bare ones, as messages say them in Tern; the module is told
    // apart.
    for class in [
        py.get_type::<PyVec>(),
        py.get_type::<Vec2>(),
        py.get_type::<Vec3>(),
        py.get_type::<Vec4>(),
        py.get_type::<PyQuat>(),
        py.get_type::<PyMat>(),
        py.get_type::<PyColor>(),
        py.get_type::<PyRect>(),
        py.get_type::<PyRay>(),
    ] {
        // Assigning its name leaves the type without the module in it, which is what messages
        // print.
        let name = class.name()?;
        class.setattr("__name__", name)?;
        class.setattr("__module__", "te")?;
    }
    m.add_class::<PyVec>()?;
    m.add_class::<Vec2>()?;
    m.add_class::<Vec3>()?;
    m.add_class::<Vec4>()?;
    m.add_class::<PyQuat>()?;
    m.add_class::<PyMat>()?;
    m.add_class::<PyColor>()?;
    m.add_class::<PyRect>()?;
    m.add_class::<PyRay>()?;
    macro_rules! add {
        ($($f:ident),*) => {
            $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
        };
    }
    add!(
        lerp,
        clamp,
        remap,
        smoothstep,
        deg,
        rad,
        sign,
        approach,
        noise,
        fbm,
        ease,
        color_constants
    );
    Ok(())
}
