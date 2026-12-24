//! Collisions (`docs/API.md` §8): `Area`, `Area3D`, `Body`, `Body3D`, `te.shapes` and
//! `te.physics`.

use std::any::Any;

use te_api::DVec3;
use te_api::math::{Field, Vector};
use te_api::physics::{self, PhysicsClass, ShapeValue};
use tern_lang::{
    Args, ClassSpec, Construct, HostValue, ModuleSpec, Native, PropertySpec, Value, Vm, VmResult,
};

use crate::context::{ctx, define_class, functions, held, module};
use crate::convert::{
    absent, integer, number, raise, string, text_value, type_error, vec3, vector,
};
use crate::host::{TernHost, held as object_of};
use crate::math::new_vector;
use crate::node::{UNNAMED, node_of, this};
use crate::node2d::{PLACE, give, given, signal};
use crate::node3d::{NODE, PLACE as PLACE3, assign, init, view};

macro_rules! method {
    ($name:literal, $function:expr) => {
        Native {
            name: $name,
            func: $function,
        }
    };
}

macro_rules! property {
    ($name:literal, $get:expr) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: $get,
            },
            set: None,
        }
    };
    ($name:literal, $get:expr, $set:expr) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: $get,
            },
            set: Some(Native {
                name: $name,
                func: $set,
            }),
        }
    };
}

// ----- Shapes -----

/// The payload of a shape: nothing until `__init__`.
struct Shape(Option<ShapeValue>);

/// The shape of a shape object.
fn shape_of(vm: &mut Vm, value: Value, what: &str) -> VmResult<ShapeValue> {
    match vm.payload::<Shape>(value) {
        Some(Shape(Some(shape))) => Ok(*shape),
        _ => Err(type_error(format!("{what} must be a shape of te.shapes"))),
    }
}

fn keep_shape(vm: &mut Vm, args: &Args, shape: ShapeValue) -> VmResult<Value> {
    vm.receiver::<Shape>(args.positional[0], "__init__")?.0 = Some(shape);
    Ok(Value::None)
}

fn rect_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.shapes.Rect", 1, &["w", "h"], 2, &[])?;
    let w = number(vm, values[0], "te.shapes.Rect: w")?;
    let h = number(vm, values[1], "te.shapes.Rect: h")?;
    let shape = ShapeValue::rect(w, h).map_err(raise)?;
    keep_shape(vm, &args, shape)
}

fn circle_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.shapes.Circle", 1, &["r"], 1, &[])?;
    let r = number(vm, values[0], "te.shapes.Circle: r")?;
    let shape = ShapeValue::circle(r).map_err(raise)?;
    keep_shape(vm, &args, shape)
}

fn box_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.shapes.Box", 1, &["size"], 1, &[])?;
    let size = vec3(vm, values[0], "te.shapes.Box: size")?;
    let shape = ShapeValue::cuboid(size).map_err(raise)?;
    keep_shape(vm, &args, shape)
}

fn sphere_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.shapes.Sphere", 1, &["r"], 1, &[])?;
    let r = number(vm, values[0], "te.shapes.Sphere: r")?;
    let shape = ShapeValue::sphere(r).map_err(raise)?;
    keep_shape(vm, &args, shape)
}

fn capsule_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.shapes.Capsule", 1, &["r", "h"], 2, &[])?;
    let r = number(vm, values[0], "te.shapes.Capsule: r")?;
    let h = number(vm, values[1], "te.shapes.Capsule: h")?;
    let shape = ShapeValue::capsule(r, h).map_err(raise)?;
    keep_shape(vm, &args, shape)
}

/// `copy.copy` and `copy.deepcopy` of a shape, which cannot change: the shape itself.
fn itself(_vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(args.positional[0])
}

fn shape_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let shape = shape_of(vm, args.positional[0], "self")?;
    let text = match shape {
        ShapeValue::Rect(w, h) => format!("Rect({w:?}, {h:?})"),
        ShapeValue::Circle(r) => format!("Circle({r:?})"),
        ShapeValue::Box(DVec3 { x, y, z }) => format!("Box(vec3({x:?}, {y:?}, {z:?}))"),
        ShapeValue::Sphere(r) => format!("Sphere({r:?})"),
        ShapeValue::Capsule(r, h) => format!("Capsule({r:?}, {h:?})"),
    };
    Ok(text_value(vm, &text))
}

macro_rules! shape_class {
    ($static:ident, $name:literal, $init:ident) => {
        static $static: ClassSpec = ClassSpec {
            construct: Construct::Payload(|_| Ok(Box::new(Shape(None)))),
            methods: &[
                method!("__init__", $init),
                method!("__repr__", shape_repr),
                method!("__copy__", itself),
                method!("__deepcopy__", itself),
            ],
            ..ClassSpec::new($name)
        };
    };
}

shape_class!(RECT, "Rect", rect_init);
shape_class!(CIRCLE, "Circle", circle_init);
shape_class!(BOX, "Box", box_init);
shape_class!(SPHERE, "Sphere", sphere_init);
shape_class!(CAPSULE, "Capsule", capsule_init);

// ----- Bodies and areas -----

fn payload(vm: &mut Vm, class: PhysicsClass) -> VmResult<Box<dyn Any>> {
    let handle = physics::create(&ctx(vm).shared, class, class.name(), Some(UNNAMED));
    Ok(Box::new(handle))
}

macro_rules! constructor {
    ($function:ident, $($group:expr),+) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            init(vm, args, &["shape"], &[$(&$group),+])
        }
    };
}

constructor!(area_init, NODE, PLACE, ["shape", "layer", "mask"]);
constructor!(area3d_init, NODE, PLACE3, ["shape", "layer", "mask"]);
constructor!(
    body_init,
    NODE,
    PLACE,
    ["shape", "kind", "layer", "mask", "velocity"]
);
constructor!(
    body3d_init,
    NODE,
    PLACE3,
    ["shape", "kind", "layer", "mask", "velocity"]
);

fn shape(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match physics::shape(&ctx(vm).shared, id).map_err(raise)? {
        Some(_) => given(vm, id, "shape"),
        None => Value::None,
    })
}

fn set_shape(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let value = args.positional[1];
    let shape = if absent(value) {
        None
    } else {
        Some(shape_of(vm, value, "shape")?)
    };
    physics::set_shape(&ctx(vm).shared, id, shape).map_err(raise)?;
    give(vm, args.positional[0], id, "shape", Some(value))?;
    Ok(Value::None)
}

fn layer(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(Value::Int(
        physics::layer(&ctx(vm).shared, id).map_err(raise)?,
    ))
}

fn set_layer(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let bits = integer(vm, args.positional[1], "layer")?;
    physics::set_layer(&ctx(vm).shared, id, bits).map_err(raise)?;
    Ok(Value::None)
}

fn mask(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(Value::Int(
        physics::mask(&ctx(vm).shared, id).map_err(raise)?,
    ))
}

fn set_mask(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let bits = integer(vm, args.positional[1], "mask")?;
    physics::set_mask(&ctx(vm).shared, id, bits).map_err(raise)?;
    Ok(Value::None)
}

fn kind(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let kind = physics::kind(&ctx(vm).shared, id).map_err(raise)?;
    Ok(text_value(vm, kind))
}

fn set_kind(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let kind = string(vm, args.positional[1], "Body.kind")?;
    physics::set_kind(&ctx(vm).shared, id, &kind).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! flag {
    ($function:ident, $call:path) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            let id = this(vm, &args)?;
            Ok(Value::Bool($call(&ctx(vm).shared, id).map_err(raise)?))
        }
    };
}

flag!(on_floor, physics::on_floor);
flag!(on_wall, physics::on_wall);
flag!(on_ceiling, physics::on_ceiling);

fn move_and_slide(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Body.move_and_slide", 1, &[], 0, &[])?;
    let id = this(vm, &args)?;
    physics::move_and_slide(&ctx(vm).shared, id).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! area_class {
    ($static:ident, $name:literal, $class:ident, $init:ident) => {
        static $static: ClassSpec = ClassSpec {
            subclassable: true,
            dictionary: true,
            construct: Construct::Payload(|vm| payload(vm, PhysicsClass::$class)),
            methods: &[method!("__init__", $init)],
            properties: &[
                property!("shape", shape, set_shape),
                property!("layer", layer, set_layer),
                property!("mask", mask, set_mask),
            ],
            ..ClassSpec::new($name)
        };
    };
}

area_class!(AREA, "Area", Area, area_init);
area_class!(AREA3D, "Area3D", Area3D, area3d_init);

macro_rules! body_class {
    ($static:ident, $name:literal, $class:ident, $init:ident) => {
        static $static: ClassSpec = ClassSpec {
            subclassable: true,
            dictionary: true,
            construct: Construct::Payload(|vm| payload(vm, PhysicsClass::$class)),
            methods: &[
                method!("__init__", $init),
                method!("move_and_slide", move_and_slide),
            ],
            properties: &[
                property!("shape", shape, set_shape),
                property!("layer", layer, set_layer),
                property!("mask", mask, set_mask),
                property!("kind", kind, set_kind),
                property!(
                    "velocity",
                    |vm, args| view(vm, &args, Field::Velocity),
                    |vm, args| assign(vm, &args, Field::Velocity)
                ),
                property!("on_floor", on_floor),
                property!("on_wall", on_wall),
                property!("on_ceiling", on_ceiling),
            ],
            ..ClassSpec::new($name)
        };
    };
}

body_class!(BODY, "Body", Body, body_init);
body_class!(BODY3D, "Body3D", Body3D, body3d_init);

// ----- Queries -----

/// What `te.physics.raycast` gives: its attributes are set when it is made.
static HIT: ClassSpec = ClassSpec {
    dictionary: true,
    ..ClassSpec::new("Hit")
};

/// A point or a direction of a query.
fn query_vector(vm: &mut Vm, value: Value, what: &str) -> VmResult<Vector> {
    match vector(vm, value) {
        Some(vector) => vector,
        None => Err(type_error(format!("{what} must be a vec2 or a vec3"))),
    }
}

fn excluded(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<te_api::node::NodeId>> {
    if absent(value) {
        return Ok(None);
    }
    node_of(vm, value, what).map(Some)
}

fn optional_integer(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<i64>> {
    if absent(value) {
        return Ok(None);
    }
    integer(vm, value, what).map(Some)
}

fn raycast(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["origin", "dir", "max_dist", "mask", "exclude"];
    let values = args.bind("te.physics.raycast", 0, names, 2, &[])?;
    let origin = query_vector(vm, values[0], "te.physics.raycast: origin")?;
    let direction = query_vector(vm, values[1], "te.physics.raycast: dir")?;
    let reach = if absent(values[2]) {
        None
    } else {
        Some(number(vm, values[2], "te.physics.raycast: max_dist")?)
    };
    let mask = optional_integer(vm, values[3], "te.physics.raycast: mask")?;
    let exclude = excluded(vm, values[4], "te.physics.raycast: exclude")?;
    let shared = ctx(vm).shared.clone();
    let found = physics::raycast(
        &shared,
        &mut TernHost::new(vm),
        origin,
        direction,
        reach,
        mask,
        exclude,
    )
    .map_err(raise)?;
    let Some(hit) = found else {
        return Ok(Value::None);
    };
    let result = held(vm, "Hit", ());
    let node = hit.node.as_ref().map_or(HostValue::None, object_of);
    let point = new_vector(vm, hit.point);
    let point = vm.to_host(point);
    let normal = new_vector(vm, hit.normal);
    let normal = vm.to_host(normal);
    for (name, value) in [
        ("node", node),
        ("point", point),
        ("normal", normal),
        ("distance", HostValue::Float(hit.distance)),
    ] {
        vm.set_attr(&result, name, &value)
            .map_err(|e| vm.reraise(&e))?;
    }
    Ok(vm.to_value(&result))
}

fn overlap(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["shape", "at", "mask", "exclude"];
    let values = args.bind("te.physics.overlap", 0, names, 2, &[])?;
    let shape = shape_of(vm, values[0], "te.physics.overlap: shape")?;
    let at = query_vector(vm, values[1], "te.physics.overlap: at")?;
    let mask = optional_integer(vm, values[2], "te.physics.overlap: mask")?;
    let exclude = excluded(vm, values[3], "te.physics.overlap: exclude")?;
    let shared = ctx(vm).shared.clone();
    let found = physics::overlap(&shared, &mut TernHost::new(vm), shape, at, mask, exclude)
        .map_err(raise)?;
    let found: Vec<HostValue> = found.iter().map(object_of).collect();
    let list = vm.new_list(&found);
    Ok(vm.to_value(&list))
}

static SHAPES_MODULE: ModuleSpec = ModuleSpec {
    name: "te.shapes",
    functions: &[],
    computed: &[],
};

static PHYSICS_MODULE: ModuleSpec = ModuleSpec {
    name: "te.physics",
    functions: &[],
    computed: &[],
};

static QUERIES: [Native; 2] = [method!("raycast", raycast), method!("overlap", overlap)];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    for (spec, base) in [
        (&AREA, "Node2D"),
        (&AREA3D, "Node3D"),
        (&BODY, "Node2D"),
        (&BODY3D, "Node3D"),
    ] {
        let class = define_class(vm, Some(te), spec, Some(base));
        if matches!(spec.name, "Area" | "Area3D") {
            signal(vm, &class, "body_entered");
            signal(vm, &class, "body_exited");
        }
    }
    let shapes = module(vm, &SHAPES_MODULE);
    for spec in [&RECT, &CIRCLE, &BOX, &SPHERE, &CAPSULE] {
        define_class(vm, Some(&shapes), spec, None);
    }
    vm.define_attribute(te, "shapes", &shapes);
    define_class(vm, None, &HIT, None);
    let queries = module(vm, &PHYSICS_MODULE);
    functions(vm, &queries, &QUERIES);
    vm.define_attribute(te, "physics", &queries);
}
