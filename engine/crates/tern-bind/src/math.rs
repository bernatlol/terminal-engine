//! `vec2`, `vec3`, `vec4`, `quat`, `mat4`, `color`, `rect`, rays and the functions on numbers
//! (`docs/API.md` §7).

use te_api::math::color::{CONSTANTS, color_from_components, color_lerp};
use te_api::math::vec::VecRef;
use te_api::math::{Op, Operand, Ray, Rect, Vector, color_from_name, color_repr, funcs, mat, quat};
use te_api::{DMat4, DQuat, DVec2, DVec3, DVec4, Rgba};
use tern_lang::{
    Args, ClassSpec, Construct, ExcKind, HostValue, Native, PropertySpec, PyError, Value, Vm,
    VmResult,
};

use crate::context::{ctx, define_class, functions, held, object};
use crate::convert::{
    absent, color, integer, integer_or, number, number_or, raise, rectangle, string, text_value,
    type_error,
};

/// The payload of a `color`.
pub(crate) struct ColorObject(pub Rgba);

/// The payload of a `rect`.
pub(crate) struct RectObject(pub Rect);

struct QuatObject(DQuat);

struct MatObject(DMat4);

struct RayObject(Ray);

pub(crate) fn new_vector(vm: &mut Vm, value: Vector) -> Value {
    let class = value.type_name();
    object(vm, class, VecRef::owned(value))
}

pub(crate) fn new_color(vm: &mut Vm, color: Rgba) -> Value {
    object(vm, "color", ColorObject(color))
}

pub(crate) fn new_rect(vm: &mut Vm, rect: Rect) -> Value {
    object(vm, "rect", RectObject(rect))
}

pub(crate) fn new_quat(vm: &mut Vm, value: DQuat) -> Value {
    object(vm, "quat", QuatObject(value))
}

pub(crate) fn new_ray(vm: &mut Vm, ray: Ray) -> Value {
    object(vm, "Ray", RayObject(ray))
}

/// The rotation of a `quat` object.
pub(crate) fn quat_of(vm: &mut Vm, value: Value, what: &str) -> VmResult<DQuat> {
    match vm.payload::<QuatObject>(value) {
        Some(q) => Ok(q.0),
        None => Err(type_error(format!("{what} must be a quat"))),
    }
}

fn float(value: f64) -> VmResult<Value> {
    Ok(Value::Float(value))
}

// ----- Vectors -----

/// The value of the vector a method is called on.
fn this(vm: &mut Vm, args: &Args) -> VmResult<Vector> {
    let shared = ctx(vm).shared.clone();
    let vector = vm.receiver::<VecRef>(args.positional[0], "vector")?;
    vector.get(&shared).map_err(raise)
}

/// Changes a vector where it is: its own value, or the property of the node it views.
fn write(vm: &mut Vm, target: Value, value: Vector) -> VmResult<()> {
    let shared = ctx(vm).shared.clone();
    let vector = vm.receiver::<VecRef>(target, "vector")?;
    vector.set(&shared, value).map_err(raise)
}

fn scalar(vm: &mut Vm, value: Value) -> Option<f64> {
    match value {
        Value::Float(f) => Some(f),
        Value::Int(i) => Some(i as f64),
        Value::Bool(b) => Some(f64::from(u8::from(b))),
        Value::Obj(_) => number(vm, value, "").ok(),
        _ => None,
    }
}

/// A vector or a number, or `None` for what a vector does not operate with.
fn operand(vm: &mut Vm, value: Value) -> VmResult<Option<Operand>> {
    if let Some(vector) = vm.payload::<VecRef>(value) {
        let vector = vector.get(&ctx(vm).shared).map_err(raise)?;
        return Ok(Some(Operand::Vector(vector)));
    }
    Ok(scalar(vm, value).map(Operand::Scalar))
}

fn operate(vm: &mut Vm, args: &Args, op: Op, reflected: bool, in_place: bool) -> VmResult<Value> {
    let value = this(vm, args)?;
    let Some(other) = operand(vm, args.positional[1])? else {
        return Ok(vm.not_implemented());
    };
    let (left, right) = if reflected {
        (other, Operand::Vector(value))
    } else {
        (Operand::Vector(value), other)
    };
    let result = Vector::binary(op, left, right).map_err(raise)?;
    if in_place {
        write(vm, args.positional[0], result)?;
        return Ok(args.positional[0]);
    }
    Ok(new_vector(vm, result))
}

macro_rules! operator {
    ($function:ident, $op:expr, $reflected:literal, $in_place:literal) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            operate(vm, &args, $op, $reflected, $in_place)
        }
    };
}

operator!(add, Op::Add, false, false);
operator!(radd, Op::Add, true, false);
operator!(iadd, Op::Add, false, true);
operator!(sub, Op::Sub, false, false);
operator!(rsub, Op::Sub, true, false);
operator!(isub, Op::Sub, false, true);
operator!(mul, Op::Mul, false, false);
operator!(rmul, Op::Mul, true, false);
operator!(imul, Op::Mul, false, true);
operator!(truediv, Op::Div, false, false);
operator!(rtruediv, Op::Div, true, false);
operator!(itruediv, Op::Div, false, true);

fn vector_init(vm: &mut Vm, args: Args, len: usize) -> VmResult<Value> {
    let names = &["x", "y", "z", "w"][..len];
    let values = args.bind(&format!("vec{len}"), 1, names, 0, &[])?;
    let mut operands = Vec::new();
    for value in values.into_iter().filter(|v| !v.is_undefined()) {
        match operand(vm, value)? {
            Some(operand) => operands.push(operand),
            None => {
                return Err(type_error(format!(
                    "vec{len}() takes numbers or a vec{len}"
                )));
            }
        }
    }
    let value = Vector::construct(len, &operands).map_err(raise)?;
    *vm.receiver::<VecRef>(args.positional[0], "__init__")? = VecRef::owned(value);
    Ok(Value::None)
}

fn neg(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    Ok(new_vector(vm, value.negated()))
}

fn copy(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    Ok(new_vector(vm, value))
}

/// `copy.copy` and `copy.deepcopy` of a value that cannot change: the value itself.
fn itself(_vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(args.positional[0])
}

/// `copy.deepcopy(v)`: a vector of its own, with nothing in it to copy in turn.
fn deepcopy(vm: &mut Vm, args: Args) -> VmResult<Value> {
    copy(vm, args)
}

fn eq(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    Ok(match operand(vm, args.positional[1])? {
        Some(Operand::Vector(other)) => Value::Bool(value == other),
        _ => vm.not_implemented(),
    })
}

fn repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    Ok(text_value(vm, &value.repr()))
}

fn len(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    Ok(Value::Int(value.len() as i64))
}

fn getitem(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let index = crate::convert::integer(vm, args.positional[1], "a vector index")?;
    float(value.get(index).map_err(raise)?)
}

fn setitem(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let index = crate::convert::integer(vm, args.positional[1], "a vector index")?;
    let new = number(vm, args.positional[2], "a vector component")?;
    value.get(index).map_err(raise)?;
    let at = if index < 0 {
        index + value.len() as i64
    } else {
        index
    };
    write(vm, args.positional[0], value.with(at as usize, new))?;
    Ok(Value::None)
}

/// The swizzles, such as `v.xy` and `v.xz`.
fn swizzle(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let name = string(vm, args.positional[1], "name")?;
    let picked = (2..=4)
        .contains(&name.len())
        .then(|| value.swizzle(&name))
        .flatten();
    match picked {
        Some(Operand::Vector(picked)) => Ok(new_vector(vm, picked)),
        Some(Operand::Scalar(picked)) => float(picked),
        None => Err(PyError::new(
            ExcKind::AttributeError,
            format!("'{}' object has no attribute '{name}'", value.type_name()),
        )),
    }
}

fn length(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    float(value.length())
}

fn length_sq(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    float(value.length_sq())
}

fn normalized(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    Ok(new_vector(vm, value.normalized()))
}

/// The vector argument of a method.
fn other_vector(vm: &mut Vm, value: Value, method: &str) -> VmResult<Vector> {
    match operand(vm, value)? {
        Some(Operand::Vector(vector)) => Ok(vector),
        _ => Err(type_error(format!("{method}() takes a vector"))),
    }
}

fn dot(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let values = args.bind("dot", 1, &["o"], 1, &[])?;
    let other = other_vector(vm, values[0], "dot")?;
    float(value.dot(other).map_err(raise)?)
}

fn cross(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let values = args.bind("cross", 1, &["o"], 1, &[])?;
    let other = other_vector(vm, values[0], "cross")?;
    let result = value.cross(other).map_err(raise)?;
    Ok(new_vector(vm, result))
}

fn distance(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let values = args.bind("distance", 1, &["o"], 1, &[])?;
    let other = other_vector(vm, values[0], "distance")?;
    float(value.distance(other).map_err(raise)?)
}

fn lerp_vector(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let values = args.bind("lerp", 1, &["o", "t"], 2, &[])?;
    let other = other_vector(vm, values[0], "lerp")?;
    let t = number(vm, values[1], "lerp: t")?;
    let result = value.lerp(other, t).map_err(raise)?;
    Ok(new_vector(vm, result))
}

fn angle(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    float(value.angle().map_err(raise)?)
}

fn rotated(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let value = this(vm, &args)?;
    let values = args.bind("rotated", 1, &["a"], 1, &[])?;
    let angle = number(vm, values[0], "rotated: a")?;
    let result = value.rotated(angle).map_err(raise)?;
    Ok(new_vector(vm, result))
}

fn component(vm: &mut Vm, args: &Args, at: usize) -> VmResult<Value> {
    let value = this(vm, args)?;
    float(value.get(at as i64).map_err(raise)?)
}

fn set_component(vm: &mut Vm, args: &Args, at: usize) -> VmResult<Value> {
    let value = this(vm, args)?;
    let new = number(vm, args.positional[1], "a vector component")?;
    write(vm, args.positional[0], value.with(at, new))?;
    Ok(Value::None)
}

macro_rules! component_property {
    ($name:literal, $at:literal) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: |vm, args| component(vm, &args, $at),
            },
            set: Some(Native {
                name: $name,
                func: |vm, args| set_component(vm, &args, $at),
            }),
        }
    };
}

macro_rules! native {
    ($name:literal, $function:expr) => {
        Native {
            name: $name,
            func: $function,
        }
    };
}

macro_rules! vector_methods {
    ($init:expr $(, $extra:expr)*) => {
        &[
            native!("__init__", $init),
            native!("__add__", add),
            native!("__radd__", radd),
            native!("__iadd__", iadd),
            native!("__sub__", sub),
            native!("__rsub__", rsub),
            native!("__isub__", isub),
            native!("__mul__", mul),
            native!("__rmul__", rmul),
            native!("__imul__", imul),
            native!("__truediv__", truediv),
            native!("__rtruediv__", rtruediv),
            native!("__itruediv__", itruediv),
            native!("__neg__", neg),
            native!("__pos__", copy),
            native!("__eq__", eq),
            native!("__repr__", repr),
            native!("__len__", len),
            native!("__getitem__", getitem),
            native!("__setitem__", setitem),
            native!("__getattr__", swizzle),
            native!("copy", copy),
            native!("__copy__", copy),
            native!("__deepcopy__", deepcopy),
            native!("length", length),
            native!("length_sq", length_sq),
            native!("normalized", normalized),
            native!("dot", dot),
            native!("distance", distance),
            native!("lerp", lerp_vector),
            $($extra),*
        ]
    };
}

static VEC2: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(VecRef::owned(Vector::V2(DVec2::ZERO))))),
    methods: vector_methods!(
        |vm, args| vector_init(vm, args, 2),
        native!("angle", angle),
        native!("rotated", rotated)
    ),
    properties: &[component_property!("x", 0), component_property!("y", 1)],
    hashable: false,
    ..ClassSpec::new("vec2")
};

static VEC3: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(VecRef::owned(Vector::V3(DVec3::ZERO))))),
    methods: vector_methods!(|vm, args| vector_init(vm, args, 3), native!("cross", cross)),
    properties: &[
        component_property!("x", 0),
        component_property!("y", 1),
        component_property!("z", 2),
    ],
    hashable: false,
    ..ClassSpec::new("vec3")
};

static VEC4: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(VecRef::owned(Vector::V4(DVec4::ZERO))))),
    methods: vector_methods!(|vm, args| vector_init(vm, args, 4)),
    properties: &[
        component_property!("x", 0),
        component_property!("y", 1),
        component_property!("z", 2),
        component_property!("w", 3),
    ],
    hashable: false,
    ..ClassSpec::new("vec4")
};

// ----- quat -----

fn quat_this(vm: &mut Vm, args: &Args) -> VmResult<DQuat> {
    Ok(vm.receiver::<QuatObject>(args.positional[0], "quat")?.0)
}

fn quat_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("quat", 1, &["x", "y", "z", "w"], 0, &[])?;
    if values.iter().all(|v| v.is_undefined()) {
        return Ok(Value::None);
    }
    if values.iter().any(|v| v.is_undefined()) {
        return Err(type_error("quat() takes no arguments or 4 numbers"));
    }
    let mut n = [0.0; 4];
    for (n, value) in n.iter_mut().zip(&values) {
        *n = number(vm, *value, "quat")?;
    }
    let value = quat::quat(n[0], n[1], n[2], n[3]).map_err(raise)?;
    vm.receiver::<QuatObject>(args.positional[0], "__init__")?.0 = value;
    Ok(Value::None)
}

fn quat_from_euler(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("quat.from_euler", 0, &["x", "y", "z"], 3, &[])?;
    let x = number(vm, values[0], "quat.from_euler: x")?;
    let y = number(vm, values[1], "quat.from_euler: y")?;
    let z = number(vm, values[2], "quat.from_euler: z")?;
    Ok(new_quat(vm, quat::from_euler(x, y, z)))
}

fn quat_look_at(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("quat.look_at", 0, &["dir", "up"], 1, &[])?;
    let dir = crate::convert::vec3(vm, values[0], "quat.look_at: dir")?;
    let up = if absent(values[1]) {
        DVec3::Y
    } else {
        crate::convert::vec3(vm, values[1], "quat.look_at: up")?
    };
    let value = quat::look_at(dir, up).map_err(raise)?;
    Ok(new_quat(vm, value))
}

fn quat_slerp(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let a = quat_this(vm, &args)?;
    let values = args.bind("slerp", 1, &["o", "t"], 2, &[])?;
    let b = quat_of(vm, values[0], "slerp: o")?;
    let t = number(vm, values[1], "slerp: t")?;
    Ok(new_quat(vm, quat::slerp(a, b, t)))
}

/// `q @ v` turns a vector; `q @ r` and `q * r` put rotations one after the other.
fn quat_apply(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let q = quat_this(vm, &args)?;
    let other = args.positional[1];
    if let Some(r) = vm.payload::<QuatObject>(other) {
        let product = (q * r.0).normalize();
        return Ok(new_quat(vm, product));
    }
    match operand(vm, other)? {
        Some(Operand::Vector(Vector::V3(v))) => Ok(new_vector(vm, Vector::V3(q * v))),
        _ => Ok(vm.not_implemented()),
    }
}

fn quat_eq(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let q = quat_this(vm, &args)?;
    Ok(match vm.payload::<QuatObject>(args.positional[1]) {
        Some(r) => Value::Bool(q == r.0),
        None => vm.not_implemented(),
    })
}

fn quat_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let q = quat_this(vm, &args)?;
    Ok(text_value(vm, &quat::repr(q)))
}

macro_rules! quat_part {
    ($name:ident) => {
        PropertySpec {
            get: Native {
                name: stringify!($name),
                func: |vm, args| float(quat_this(vm, &args)?.$name),
            },
            set: None,
        }
    };
}

static QUAT: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(QuatObject(DQuat::IDENTITY)))),
    methods: &[
        native!("__init__", quat_init),
        native!("__matmul__", quat_apply),
        native!("__mul__", quat_apply),
        native!("__eq__", quat_eq),
        native!("__repr__", quat_repr),
        native!("__copy__", itself),
        native!("__deepcopy__", itself),
        native!("slerp", quat_slerp),
    ],
    static_methods: &[
        native!("from_euler", quat_from_euler),
        native!("look_at", quat_look_at),
    ],
    properties: &[quat_part!(x), quat_part!(y), quat_part!(z), quat_part!(w)],
    hashable: false,
    ..ClassSpec::new("quat")
};

// ----- mat4 -----

fn mat_this(vm: &mut Vm, args: &Args) -> VmResult<DMat4> {
    Ok(vm.receiver::<MatObject>(args.positional[0], "mat4")?.0)
}

pub(crate) fn new_mat(vm: &mut Vm, value: DMat4) -> Value {
    object(vm, "mat4", MatObject(value))
}

fn mat_init(_vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("mat4", 1, &[], 0, &[])?;
    Ok(Value::None)
}

fn mat_perspective(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["fov_y", "aspect", "near", "far"];
    let values = args.bind("mat4.perspective", 0, names, 4, &[])?;
    let mut n = [0.0; 4];
    for (n, value) in n.iter_mut().zip(&values) {
        *n = number(vm, *value, "mat4.perspective")?;
    }
    let value = mat::perspective(n[0], n[1], n[2], n[3]).map_err(raise)?;
    Ok(new_mat(vm, value))
}

fn mat_translation(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("mat4.translation", 0, &["v"], 1, &[])?;
    let v = crate::convert::vec3(vm, values[0], "mat4.translation: v")?;
    Ok(new_mat(vm, mat::translation(v)))
}

fn mat_rotation(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("mat4.rotation", 0, &["q"], 1, &[])?;
    let q = quat_of(vm, values[0], "mat4.rotation: q")?;
    Ok(new_mat(vm, mat::rotation(q)))
}

fn mat_inverse(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let m = mat_this(vm, &args)?;
    let inverse = mat::inverse(m).map_err(raise)?;
    Ok(new_mat(vm, inverse))
}

fn mat_apply(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let m = mat_this(vm, &args)?;
    let other = args.positional[1];
    if let Some(n) = vm.payload::<MatObject>(other) {
        let product = m * n.0;
        return Ok(new_mat(vm, product));
    }
    match operand(vm, other)? {
        Some(Operand::Vector(Vector::V3(v))) => {
            Ok(new_vector(vm, Vector::V3(mat::transform_point(m, v))))
        }
        Some(Operand::Vector(Vector::V4(v))) => Ok(new_vector(vm, Vector::V4(m * v))),
        _ => Ok(vm.not_implemented()),
    }
}

fn mat_eq(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let m = mat_this(vm, &args)?;
    Ok(match vm.payload::<MatObject>(args.positional[1]) {
        Some(n) => Value::Bool(m == n.0),
        None => vm.not_implemented(),
    })
}

fn mat_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let m = mat_this(vm, &args)?;
    Ok(text_value(vm, &mat::repr(m)))
}

static MAT4: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(MatObject(DMat4::IDENTITY)))),
    methods: &[
        native!("__init__", mat_init),
        native!("__matmul__", mat_apply),
        native!("__eq__", mat_eq),
        native!("__copy__", itself),
        native!("__deepcopy__", itself),
        native!("__repr__", mat_repr),
        native!("inverse", mat_inverse),
    ],
    static_methods: &[
        native!("perspective", mat_perspective),
        native!("translation", mat_translation),
        native!("rotation", mat_rotation),
    ],
    hashable: false,
    ..ClassSpec::new("mat4")
};

// ----- color -----

fn color_this(vm: &mut Vm, args: &Args) -> VmResult<Rgba> {
    Ok(vm.receiver::<ColorObject>(args.positional[0], "color")?.0)
}

fn color_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("color", 1, &["r", "g", "b", "a"], 1, &[])?;
    let given = values.iter().filter(|v| !v.is_undefined()).count();
    let value = match (given, vm.to_host(values[0])) {
        (1, HostValue::Str(text)) => color_from_name(&text).map_err(raise)?,
        (3 | 4, _) if !values[2].is_undefined() => {
            let mut n = [255; 4];
            for (n, value) in n.iter_mut().zip(&values) {
                if !value.is_undefined() {
                    *n = crate::convert::integer(vm, *value, "color")?;
                }
            }
            color_from_components(n[0], n[1], n[2], n[3]).map_err(raise)?
        }
        _ => {
            return Err(type_error(
                "color() takes a name such as \"tomato\" or \"#rrggbb\", or r, g, b and \
                 optionally a",
            ));
        }
    };
    vm.receiver::<ColorObject>(args.positional[0], "__init__")?
        .0 = value;
    Ok(Value::None)
}

fn color_eq(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let c = color_this(vm, &args)?;
    Ok(match vm.payload::<ColorObject>(args.positional[1]) {
        Some(d) => Value::Bool(c == d.0),
        None => vm.not_implemented(),
    })
}

fn color_hash(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let c = color_this(vm, &args)?;
    Ok(Value::Int(i64::from(u32::from_be_bytes([
        c.r, c.g, c.b, c.a,
    ]))))
}

fn color_repr_of(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let c = color_this(vm, &args)?;
    Ok(text_value(vm, &color_repr(c)))
}

fn color_mix(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let c = color_this(vm, &args)?;
    let values = args.bind("lerp", 1, &["o", "t"], 2, &[])?;
    let other = color(vm, values[0], "lerp: o")?;
    let t = number(vm, values[1], "lerp: t")?;
    Ok(new_color(vm, color_lerp(c, other, t)))
}

fn color_rgb(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let c = color_this(vm, &args)?;
    let rgb = DVec3::new(f64::from(c.r), f64::from(c.g), f64::from(c.b));
    Ok(new_vector(vm, Vector::V3(rgb)))
}

macro_rules! channel {
    ($name:ident) => {
        PropertySpec {
            get: Native {
                name: stringify!($name),
                func: |vm, args| Ok(Value::Int(i64::from(color_this(vm, &args)?.$name))),
            },
            set: None,
        }
    };
}

static COLOR: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(ColorObject(Rgba::BLACK)))),
    methods: &[
        native!("__init__", color_init),
        native!("__eq__", color_eq),
        native!("__hash__", color_hash),
        native!("__repr__", color_repr_of),
        native!("__copy__", itself),
        native!("__deepcopy__", itself),
        native!("lerp", color_mix),
    ],
    properties: &[
        channel!(r),
        channel!(g),
        channel!(b),
        channel!(a),
        PropertySpec {
            get: Native {
                name: "rgb",
                func: color_rgb,
            },
            set: None,
        },
    ],
    ..ClassSpec::new("color")
};

// ----- rect -----

fn rect_this(vm: &mut Vm, args: &Args) -> VmResult<Rect> {
    Ok(vm.receiver::<RectObject>(args.positional[0], "rect")?.0)
}

fn rect_contains(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let rect = rect_this(vm, &args)?;
    let values = args.bind("contains", 1, &["p"], 1, &[])?;
    let p = crate::convert::point(vm, values[0], "contains: p")?;
    Ok(Value::Bool(rect.contains(p)))
}

fn rect_intersects(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let rect = rect_this(vm, &args)?;
    let values = args.bind("intersects", 1, &["r"], 1, &[])?;
    let other = rectangle(vm, values[0], "intersects: r")?;
    Ok(Value::Bool(rect.intersects(other)))
}

fn rect_eq(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let rect = rect_this(vm, &args)?;
    Ok(match vm.payload::<RectObject>(args.positional[1]) {
        Some(other) => Value::Bool(rect == other.0),
        None => vm.not_implemented(),
    })
}

fn rect_hash(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let r = rect_this(vm, &args)?;
    // Zero and its negative are equal.
    let hash = [r.x, r.y, r.w, r.h]
        .into_iter()
        .fold(0u64, |h, v| h.wrapping_mul(1_000_003) ^ (v + 0.0).to_bits());
    Ok(Value::Int((hash >> 3) as i64))
}

fn rect_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let rect = rect_this(vm, &args)?;
    Ok(text_value(vm, &rect.repr()))
}

macro_rules! side {
    ($name:ident) => {
        PropertySpec {
            get: Native {
                name: stringify!($name),
                func: |vm, args| float(rect_this(vm, &args)?.$name),
            },
            set: None,
        }
    };
}

static RECT: ClassSpec = ClassSpec {
    methods: &[
        native!("__eq__", rect_eq),
        native!("__hash__", rect_hash),
        native!("__repr__", rect_repr),
        native!("__copy__", itself),
        native!("__deepcopy__", itself),
        native!("contains", rect_contains),
        native!("intersects", rect_intersects),
    ],
    properties: &[side!(x), side!(y), side!(w), side!(h)],
    ..ClassSpec::new("rect")
};

// ----- Ray -----

fn ray_this(vm: &mut Vm, args: &Args) -> VmResult<Ray> {
    Ok(vm.receiver::<RayObject>(args.positional[0], "Ray")?.0)
}

fn ray_origin(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ray = ray_this(vm, &args)?;
    Ok(new_vector(vm, Vector::V3(ray.origin)))
}

fn ray_direction(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ray = ray_this(vm, &args)?;
    Ok(new_vector(vm, Vector::V3(ray.direction)))
}

fn ray_at(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ray = ray_this(vm, &args)?;
    let values = args.bind("Ray.at", 1, &["t"], 1, &[])?;
    let t = number(vm, values[0], "Ray.at: t")?;
    Ok(new_vector(vm, Vector::V3(ray.at(t))))
}

/// `origin, direction = ray`.
fn ray_item(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let ray = ray_this(vm, &args)?;
    match crate::convert::integer(vm, args.positional[1], "a Ray index")? {
        0 | -2 => Ok(new_vector(vm, Vector::V3(ray.origin))),
        1 | -1 => Ok(new_vector(vm, Vector::V3(ray.direction))),
        _ => Err(PyError::new(ExcKind::IndexError, "Ray index out of range")),
    }
}

fn ray_len(vm: &mut Vm, args: Args) -> VmResult<Value> {
    ray_this(vm, &args)?;
    Ok(Value::Int(2))
}

static RAY: ClassSpec = ClassSpec {
    methods: &[
        native!("__getitem__", ray_item),
        native!("__copy__", itself),
        native!("__deepcopy__", itself),
        native!("__len__", ray_len),
        native!("at", ray_at),
    ],
    properties: &[
        PropertySpec {
            get: Native {
                name: "origin",
                func: ray_origin,
            },
            set: None,
        },
        PropertySpec {
            get: Native {
                name: "direction",
                func: ray_direction,
            },
            set: None,
        },
    ],
    ..ClassSpec::new("Ray")
};

// ----- Functions -----

/// The numbers of a call whose parameters are all required.
fn numbers<const N: usize>(
    vm: &mut Vm,
    args: &Args,
    function: &str,
    names: [&str; N],
) -> VmResult<[f64; N]> {
    let values = args.bind(function, 0, &names, N, &[])?;
    let mut out = [0.0; N];
    for ((out, value), name) in out.iter_mut().zip(values).zip(names) {
        *out = number(vm, value, &format!("{function}: {name}"))?;
    }
    Ok(out)
}

fn te_lerp(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let [a, b, t] = numbers(vm, &args, "te.lerp", ["a", "b", "t"])?;
    float(funcs::lerp(a, b, t))
}

fn te_clamp(vm: &mut Vm, args: Args) -> VmResult<Value> {
    const NAMES: [&str; 3] = ["x", "low", "high"];
    let values = args.bind("te.clamp", 0, &NAMES, 3, &[])?;
    // Of three ints an int comes out, as `min` and `max` would give.
    if let [Some(x), Some(low), Some(high)] = [0, 1, 2].map(|i| int_of(vm, values[i])) {
        return Ok(Value::Int(funcs::clamp_int(x, low, high).map_err(raise)?));
    }
    let [x, low, high] = numbers(vm, &args, "te.clamp", NAMES)?;
    float(funcs::clamp(x, low, high).map_err(raise)?)
}

/// The value of an int, one of a subclass such as a member of an `IntEnum` included.
fn int_of(vm: &mut Vm, value: Value) -> Option<i64> {
    match value {
        Value::Int(_) | Value::Bool(_) | Value::Obj(_) => integer(vm, value, "").ok(),
        _ => None,
    }
}

fn te_remap(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let [x, a, b, c, d] = numbers(vm, &args, "te.remap", ["x", "a", "b", "c", "d"])?;
    float(funcs::remap(x, a, b, c, d).map_err(raise)?)
}

fn te_smoothstep(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let [e0, e1, x] = numbers(vm, &args, "te.smoothstep", ["edge0", "edge1", "x"])?;
    float(funcs::smoothstep(e0, e1, x))
}

fn te_deg(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let [r] = numbers(vm, &args, "te.deg", ["r"])?;
    float(funcs::deg(r))
}

fn te_rad(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let [d] = numbers(vm, &args, "te.rad", ["d"])?;
    float(funcs::rad(d))
}

fn te_sign(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let [x] = numbers(vm, &args, "te.sign", ["x"])?;
    Ok(Value::Int(funcs::sign(x)))
}

fn te_approach(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let [v, target, step] = numbers(vm, &args, "te.approach", ["value", "target", "step"])?;
    float(funcs::approach(v, target, step).map_err(raise)?)
}

fn te_noise(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.noise", 0, &["x", "y", "z"], 1, &[])?;
    let x = number(vm, values[0], "te.noise: x")?;
    let y = number_or(vm, values[1], "te.noise: y", 0.0)?;
    let z = number_or(vm, values[2], "te.noise: z", 0.0)?;
    float(te_api::math::noise::noise(x, y, z))
}

fn te_fbm(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["x", "y", "z", "octaves", "lacunarity", "gain"];
    let values = args.bind("te.fbm", 0, names, 1, &[])?;
    let x = number(vm, values[0], "te.fbm: x")?;
    let y = number_or(vm, values[1], "te.fbm: y", 0.0)?;
    let z = number_or(vm, values[2], "te.fbm: z", 0.0)?;
    let octaves = integer_or(vm, values[3], "te.fbm: octaves", 4)?;
    let lacunarity = number_or(vm, values[4], "te.fbm: lacunarity", 2.0)?;
    let gain = number_or(vm, values[5], "te.fbm: gain", 0.5)?;
    let value = te_api::math::noise::fbm(x, y, z, octaves, lacunarity, gain);
    float(value.map_err(raise)?)
}

fn te_ease(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.ease", 0, &["name", "t"], 2, &[])?;
    let name = string(vm, values[0], "te.ease: name")?;
    let t = number(vm, values[1], "te.ease: t")?;
    float(te_api::math::ease::ease(&name, t).map_err(raise)?)
}

static FUNCTIONS: [Native; 11] = [
    native!("lerp", te_lerp),
    native!("clamp", te_clamp),
    native!("remap", te_remap),
    native!("smoothstep", te_smoothstep),
    native!("deg", te_deg),
    native!("rad", te_rad),
    native!("sign", te_sign),
    native!("approach", te_approach),
    native!("noise", te_noise),
    native!("fbm", te_fbm),
    native!("ease", te_ease),
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    for spec in [&VEC2, &VEC3, &VEC4, &QUAT, &MAT4, &COLOR] {
        define_class(vm, Some(te), spec, None);
    }
    // `te.rect` is the function that draws or makes one, and `Ray` comes from a camera.
    define_class(vm, None, &RECT, None);
    define_class(vm, None, &RAY, None);
    functions(vm, te, &FUNCTIONS);
    for (name, value) in CONSTANTS {
        let value = held(vm, "color", ColorObject(value));
        vm.define_attribute(te, name, &value);
    }
}
