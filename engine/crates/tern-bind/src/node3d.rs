//! The 3D nodes (`docs/API.md` §8): `Node3D`, `Camera3D`, `MeshInstance`, the lights, `Billboard`
//! and `Environment`.
//!
//! Each constructor takes a name (or what the class is made of) by position, and any of the
//! properties of the class by name, as `Camera3D(position=vec3(0, 2, 5), current=True)`.

use std::any::Any;
use std::rc::Rc;

use te_api::math::vec::VecRef;
use te_api::math::{Field, Vector};
use te_api::node::{self, NodeHandle};
use te_api::node3d::{self, FogSettings, FogValue, Kind3D, Property, PropertyValue, SkyValue};
use tern_lang::{Args, ClassSpec, Construct, HostValue, Native, PropertySpec, Value, Vm, VmResult};

use crate::context::{ctx, define_class, held, object};
use crate::convert::{absent, color, items, raise, string, text_value, type_error, vec3, vector};
use crate::image::{new_image, optional_image};
use crate::math::{ColorObject, new_color, new_mat, new_quat, new_ray, new_vector, quat_of};
use crate::memory::{self, Kind};
use crate::mesh::{material_of, mesh_of, new_material, new_mesh};
use crate::node::{UNNAMED, this};

fn payload(vm: &mut Vm, kind: Kind3D) -> VmResult<Box<dyn Any>> {
    let handle = node3d::create(&ctx(vm).shared, kind, kind.name(), Some(UNNAMED));
    Ok(Box::new(handle))
}

// ----- Constructors -----

/// The names every node takes.
pub(crate) const NODE: [&str; 3] = ["name", "visible", "paused"];
/// The names every node of the 3D tree takes.
pub(crate) const PLACE: [&str; 5] = [
    "position",
    "global_position",
    "rotation",
    "quaternion",
    "scale",
];

/// Sets what the constructor was given: `positional` names what may be given by position, and
/// `groups` what may be given by name.
pub(crate) fn init(
    vm: &mut Vm,
    args: Args,
    positional: &[&str],
    groups: &[&[&str]],
) -> VmResult<Value> {
    let target = vm.to_host(args.positional[0]);
    let class = vm.class_name(&target);
    let given = &args.positional[1..];
    if given.len() > positional.len() {
        return Err(type_error(format!(
            "{class}() takes at most {} positional arguments ({} given)",
            positional.len(),
            given.len()
        )));
    }
    let mut settings: Vec<(String, Value)> = positional
        .iter()
        .zip(given)
        .filter(|&(_, &value)| !absent(value))
        .map(|(&name, &value)| (name.to_string(), value))
        .collect();
    for (name, value) in &args.keywords {
        let known = groups.iter().any(|group| group.contains(&&**name));
        if !known {
            return Err(type_error(format!(
                "{class}() got an unexpected keyword argument '{name}'"
            )));
        }
        if settings.iter().any(|(set, _)| set.as_str() == &**name) {
            return Err(type_error(format!(
                "{class}() got multiple values for argument '{name}'"
            )));
        }
        settings.push((name.to_string(), *value));
    }
    if !settings.iter().any(|(name, _)| name == "name") {
        let id = this(vm, &args)?;
        node::set_name(&ctx(vm).shared, id, &class);
    }
    for (name, value) in settings {
        let value = vm.to_host(value);
        vm.set_attr(&target, &name, &value)
            .map_err(|e| vm.reraise(&e))?;
    }
    Ok(Value::None)
}

macro_rules! constructor {
    ($function:ident, $positional:expr, $($group:expr),+) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            init(vm, args, &$positional, &[$(&$group),+])
        }
    };
}

constructor!(node3d_init, ["name"], NODE, PLACE);
constructor!(
    camera_init,
    ["name"],
    NODE,
    PLACE,
    [
        "fov",
        "near",
        "far",
        "current",
        "orthographic",
        "size",
        "renderer"
    ]
);
constructor!(
    mesh_instance_init,
    ["mesh", "material"],
    NODE,
    PLACE,
    ["mesh", "material", "cast_shadow"]
);
constructor!(
    directional_init,
    ["name"],
    NODE,
    PLACE,
    ["color", "energy", "direction"]
);
constructor!(
    point_init,
    ["name"],
    NODE,
    PLACE,
    ["color", "energy", "range"]
);
constructor!(
    spot_init,
    ["name"],
    NODE,
    PLACE,
    ["color", "energy", "range", "angle", "direction"]
);
constructor!(ambient_init, ["name"], NODE, PLACE, ["color", "energy"]);
constructor!(
    billboard_init,
    ["name"],
    NODE,
    PLACE,
    ["size", "texture", "tint", "upright"]
);
constructor!(environment_init, ["name"], NODE, ["sky", "fog", "ambient"]);

// ----- Vectors -----

/// A vector property: a view that reads and writes the node.
pub(crate) fn view(vm: &mut Vm, args: &Args, field: Field) -> VmResult<Value> {
    let handle = vm
        .receiver::<Rc<NodeHandle>>(args.positional[0], field.name())?
        .clone();
    let value = node::vector(&ctx(vm).shared, handle.id(), field).map_err(raise)?;
    let class = value.type_name();
    Ok(object(
        vm,
        class,
        VecRef::Node {
            node: handle,
            field,
        },
    ))
}

pub(crate) fn assign(vm: &mut Vm, args: &Args, field: Field) -> VmResult<Value> {
    let id = this(vm, args)?;
    let value = match vector(vm, args.positional[1]) {
        Some(value) => value?,
        None => {
            return Err(type_error(format!("{} must be a vector", field.name())));
        }
    };
    node::set_vector(&ctx(vm).shared, id, field, value).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! view_property {
    ($name:literal, $field:ident) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: |vm, args| view(vm, &args, Field::$field),
            },
            set: Some(Native {
                name: $name,
                func: |vm, args| assign(vm, &args, Field::$field),
            }),
        }
    };
}

// ----- Numbers, booleans and colors -----

fn read(vm: &mut Vm, args: &Args, property: Property) -> VmResult<Value> {
    let id = this(vm, args)?;
    Ok(
        match node3d::get(&ctx(vm).shared, id, property).map_err(raise)? {
            PropertyValue::Number(n) => Value::Float(n),
            PropertyValue::Bool(b) => Value::Bool(b),
            PropertyValue::Color(c) => new_color(vm, c),
        },
    )
}

fn write(vm: &mut Vm, args: &Args, property: Property) -> VmResult<Value> {
    let id = this(vm, args)?;
    let value = args.positional[1];
    let value = match value {
        Value::Bool(b) => PropertyValue::Bool(b),
        Value::Int(i) => PropertyValue::Number(i as f64),
        Value::Float(f) => PropertyValue::Number(f),
        _ => match vm.payload::<ColorObject>(value) {
            Some(color) => PropertyValue::Color(color.0),
            None => {
                return Err(type_error(format!(
                    "{} cannot be set to this value",
                    property.name()
                )));
            }
        },
    };
    node3d::set(&ctx(vm).shared, id, property, value).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! value_property {
    ($name:literal, $property:ident) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: |vm, args| read(vm, &args, Property::$property),
            },
            set: Some(Native {
                name: $name,
                func: |vm, args| write(vm, &args, Property::$property),
            }),
        }
    };
}

macro_rules! property {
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

macro_rules! method {
    ($name:literal, $function:expr) => {
        Native {
            name: $name,
            func: $function,
        }
    };
}

// ----- Node3D -----

fn quaternion(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let q = node3d::quaternion(&ctx(vm).shared, id).map_err(raise)?;
    Ok(new_quat(vm, q))
}

fn set_quaternion(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let q = quat_of(vm, args.positional[1], "quaternion")?;
    node3d::set_quaternion(&ctx(vm).shared, id, q).map_err(raise)?;
    Ok(Value::None)
}

fn look_at(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("Node3D.look_at", 1, &["target"], 1, &[])?;
    let target = vec3(vm, values[0], "Node3D.look_at: target")?;
    node3d::look_at(&ctx(vm).shared, id, target).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! direction_method {
    ($function:ident, $call:path) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            let id = this(vm, &args)?;
            let direction = $call(&ctx(vm).shared, id).map_err(raise)?;
            Ok(new_vector(vm, Vector::V3(direction)))
        }
    };
}

direction_method!(forward, node3d::forward);
direction_method!(right, node3d::right);
direction_method!(up, node3d::up);

fn basis(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let basis = node3d::basis(&ctx(vm).shared, id).map_err(raise)?;
    Ok(new_mat(vm, basis))
}

static NODE3D: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind3D::Node3D)),
    methods: &[
        method!("__init__", node3d_init),
        method!("look_at", look_at),
        method!("forward", forward),
        method!("right", right),
        method!("up", up),
        method!("basis", basis),
    ],
    properties: &[
        view_property!("position", Position),
        view_property!("global_position", GlobalPosition),
        view_property!("rotation", Rotation),
        view_property!("scale", Scale),
        property!("quaternion", quaternion, set_quaternion),
    ],
    ..ClassSpec::new("Node3D")
};

// ----- Camera3D -----

fn screen_to_ray(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let values = args.bind("Camera3D.screen_to_ray", 1, &["x", "y"], 2, &[])?;
    let x = crate::convert::number(vm, values[0], "Camera3D.screen_to_ray: x")?;
    let y = crate::convert::number(vm, values[1], "Camera3D.screen_to_ray: y")?;
    let ray = node3d::screen_to_ray(&ctx(vm).shared, id, x, y).map_err(raise)?;
    Ok(new_ray(vm, ray))
}

fn renderer(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let name = node3d::renderer(&ctx(vm).shared, id).map_err(raise)?;
    Ok(text_value(vm, name))
}

fn set_renderer(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let name = string(vm, args.positional[1], "Camera3D.renderer")?;
    node3d::set_renderer(&ctx(vm).shared, id, &name).map_err(raise)?;
    Ok(Value::None)
}

static CAMERA: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind3D::Camera3D)),
    methods: &[
        method!("__init__", camera_init),
        method!("screen_to_ray", screen_to_ray),
    ],
    properties: &[
        value_property!("fov", Fov),
        value_property!("near", Near),
        value_property!("far", Far),
        value_property!("current", Current),
        value_property!("orthographic", Orthographic),
        value_property!("size", Size),
        property!("renderer", renderer, set_renderer),
    ],
    ..ClassSpec::new("Camera3D")
};

// ----- MeshInstance -----

fn mesh(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match node3d::mesh(&ctx(vm).shared, id).map_err(raise)? {
        Some(mesh) => new_mesh(vm, mesh),
        None => Value::None,
    })
}

fn set_mesh(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let mesh = mesh_of(vm, args.positional[1], "MeshInstance.mesh")?;
    let old = node3d::mesh(&ctx(vm).shared, id).map_err(raise)?;
    let old = old.map(|mesh| mesh.id());
    let new = mesh.is_some().then_some(args.positional[1]);
    node3d::set_mesh(&ctx(vm).shared, id, mesh).map_err(raise)?;
    memory::replace(vm, args.positional[0], Kind::Mesh, old, new)?;
    Ok(Value::None)
}

fn material(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(
        match node3d::material(&ctx(vm).shared, id).map_err(raise)? {
            Some(material) => new_material(vm, material),
            None => Value::None,
        },
    )
}

fn set_material(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let material = material_of(vm, args.positional[1], "MeshInstance.material")?;
    let old = node3d::material(&ctx(vm).shared, id).map_err(raise)?;
    let old = old.map(|material| material.id());
    let new = material.is_some().then_some(args.positional[1]);
    node3d::set_material(&ctx(vm).shared, id, material).map_err(raise)?;
    memory::replace(vm, args.positional[0], Kind::Material, old, new)?;
    Ok(Value::None)
}

static MESH_INSTANCE: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind3D::MeshInstance)),
    methods: &[method!("__init__", mesh_instance_init)],
    properties: &[
        property!("mesh", mesh, set_mesh),
        property!("material", material, set_material),
        value_property!("cast_shadow", CastShadow),
    ],
    ..ClassSpec::new("MeshInstance")
};

// ----- Lights -----

macro_rules! light {
    ($static:ident, $name:literal, $kind:ident, $init:ident, [$($property:expr),*]) => {
        static $static: ClassSpec = ClassSpec {
            subclassable: true,
            dictionary: true,
            construct: Construct::Payload(|vm| payload(vm, Kind3D::$kind)),
            methods: &[method!("__init__", $init)],
            properties: &[
                value_property!("color", Color),
                value_property!("energy", Energy),
                $($property),*
            ],
            ..ClassSpec::new($name)
        };
    };
}

light!(
    DIRECTIONAL,
    "DirectionalLight",
    DirectionalLight,
    directional_init,
    [view_property!("direction", Direction)]
);
light!(
    POINT,
    "PointLight",
    PointLight,
    point_init,
    [value_property!("range", Range)]
);
light!(
    SPOT,
    "SpotLight",
    SpotLight,
    spot_init,
    [
        value_property!("range", Range),
        value_property!("angle", Angle),
        view_property!("direction", Direction)
    ]
);
light!(AMBIENT, "AmbientLight", AmbientLight, ambient_init, []);

// ----- Billboard -----

fn texture(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match node3d::texture(&ctx(vm).shared, id).map_err(raise)? {
        Some(image) => new_image(vm, image),
        None => Value::None,
    })
}

fn set_texture(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let texture = optional_image(vm, args.positional[1], "Billboard.texture")?;
    let old = node3d::texture(&ctx(vm).shared, id).map_err(raise)?;
    let old = old.map(|image| image.id());
    let new = texture.is_some().then_some(args.positional[1]);
    node3d::set_texture(&ctx(vm).shared, id, texture).map_err(raise)?;
    memory::replace(vm, args.positional[0], Kind::Image, old, new)?;
    Ok(Value::None)
}

static BILLBOARD: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind3D::Billboard)),
    methods: &[method!("__init__", billboard_init)],
    properties: &[
        view_property!("size", Size),
        property!("texture", texture, set_texture),
        value_property!("tint", Tint),
        value_property!("upright", Upright),
    ],
    ..ClassSpec::new("Billboard")
};

// ----- Environment -----

fn sky(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    Ok(match node3d::sky(&ctx(vm).shared, id).map_err(raise)? {
        SkyValue::None => Value::None,
        SkyValue::Color(color) => new_color(vm, color),
        SkyValue::Gradient {
            top,
            horizon,
            bottom,
        } => {
            let parts: Vec<HostValue> = [top, horizon, bottom]
                .into_iter()
                .map(|c| held(vm, "color", ColorObject(c)))
                .collect();
            let tuple = vm.new_tuple(&parts);
            vm.to_value(&tuple)
        }
        SkyValue::Images(images) => {
            let parts: Vec<HostValue> = images
                .into_iter()
                .map(|image| {
                    let object = new_image(vm, image);
                    vm.to_host(object)
                })
                .collect();
            let tuple = vm.new_tuple(&parts);
            vm.to_value(&tuple)
        }
    })
}

const SKY: &str = "Environment.sky must be None, a color, (top, horizon, bottom) or six images";

fn set_sky(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let value = args.positional[1];
    // The objects of the pictures of the new sky.
    let mut pictures = Vec::new();
    let sky = if absent(value) {
        SkyValue::None
    } else if let Some(color) = vm.payload::<ColorObject>(value) {
        SkyValue::Color(color.0)
    } else {
        let parts = items(vm, value).map_err(|_| type_error(SKY))?;
        let parts: Vec<Value> = parts.iter().map(|part| vm.to_value(part)).collect();
        match &parts[..] {
            &[top, horizon, bottom] => SkyValue::Gradient {
                top: color(vm, top, "Environment.sky")?,
                horizon: color(vm, horizon, "Environment.sky")?,
                bottom: color(vm, bottom, "Environment.sky")?,
            },
            six if six.len() == 6 => {
                let mut images = Vec::with_capacity(6);
                for &image in six {
                    images.push(crate::image::image_of(vm, image, "Environment.sky")?);
                }
                pictures = six.to_vec();
                let images = images.try_into().map_err(|_| type_error(SKY))?;
                SkyValue::Images(Box::new(images))
            }
            _ => return Err(type_error(SKY)),
        }
    };
    let old = node3d::sky(&ctx(vm).shared, id).map_err(raise)?;
    node3d::set_sky(&ctx(vm).shared, id, sky).map_err(raise)?;
    for picture in pictures {
        memory::replace(vm, args.positional[0], Kind::Image, None, Some(picture))?;
    }
    if let SkyValue::Images(images) = old {
        for image in images.iter() {
            memory::replace(vm, args.positional[0], Kind::Image, Some(image.id()), None)?;
        }
    }
    Ok(Value::None)
}

fn fog(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let Some(FogSettings {
        color,
        start,
        end,
        density,
    }) = node3d::fog(&ctx(vm).shared, id).map_err(raise)?
    else {
        return Ok(Value::None);
    };
    let color = held(vm, "color", ColorObject(color));
    let entries = [
        ("color", color),
        ("start", HostValue::Float(start)),
        ("end", HostValue::Float(end)),
        ("density", HostValue::Float(density)),
    ]
    .map(|(name, value)| (HostValue::Str(name.to_string()), value));
    let dict = vm.new_dict_of(&entries).map_err(|e| vm.reraise(&e))?;
    Ok(vm.to_value(&dict))
}

fn set_fog(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = this(vm, &args)?;
    let value = args.positional[1];
    let fog = if absent(value) {
        None
    } else {
        let held = vm.to_host(value);
        let entries = vm
            .dict_entries(&held)
            .ok_or_else(|| type_error("Environment.fog must be a dict or None"))?;
        let mut settings: Vec<(String, FogValue)> = Vec::new();
        for (key, value) in &entries {
            let HostValue::Str(key) = key else {
                return Err(type_error("Environment.fog: the keys are strings"));
            };
            let value = vm.to_value(value);
            let value = match vm.payload::<ColorObject>(value) {
                Some(color) => FogValue::Color(color.0),
                None => FogValue::Number(crate::convert::number(vm, value, "Environment.fog")?),
            };
            settings.push((key.clone(), value));
        }
        let settings: Vec<(&str, FogValue)> = settings
            .iter()
            .map(|(key, value)| (key.as_str(), *value))
            .collect();
        Some(node3d::fog_from(&settings).map_err(raise)?)
    };
    node3d::set_fog(&ctx(vm).shared, id, fog).map_err(raise)?;
    Ok(Value::None)
}

static ENVIRONMENT: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| payload(vm, Kind3D::Environment)),
    methods: &[method!("__init__", environment_init)],
    properties: &[
        property!("sky", sky, set_sky),
        property!("fog", fog, set_fog),
        value_property!("ambient", Ambient),
    ],
    ..ClassSpec::new("Environment")
};

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    define_class(vm, Some(te), &NODE3D, Some("Node"));
    for spec in [
        &CAMERA,
        &MESH_INSTANCE,
        &DIRECTIONAL,
        &POINT,
        &SPOT,
        &AMBIENT,
        &BILLBOARD,
    ] {
        define_class(vm, Some(te), spec, Some("Node3D"));
    }
    define_class(vm, Some(te), &ENVIRONMENT, Some("Node"));
}
