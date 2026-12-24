//! `te.Mesh`, `te.Material` and `te.GridMap` (`docs/API.md` §8).

use std::rc::Rc;

use te_api::mesh::{self, Cells, Material, MaterialArgs, Mesh, Surface};
use te_api::node::NodeHandle;
use te_api::{DVec2, Rgba};
use tern_lang::{Args, ClassSpec, Construct, HostValue, Native, PropertySpec, Value, Vm, VmResult};

use crate::context::{ctx, define_class, object};
use crate::convert::{
    absent, color, integer, items, number, optional_color, optional_string, raise, string,
    text_value, truth_or, type_error, vec3,
};
use crate::image::{image_of, new_image, optional_image};
use crate::math::{new_color, new_vector};
use crate::memory::{self, Kind};

pub(crate) fn mesh_of(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<Mesh>> {
    if absent(value) {
        return Ok(None);
    }
    match vm.payload::<Mesh>(value) {
        Some(mesh) => Ok(Some(mesh.clone())),
        None => Err(type_error(format!("{what} must be a Mesh"))),
    }
}

pub(crate) fn material_of(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<Material>> {
    if absent(value) {
        return Ok(None);
    }
    match vm.payload::<Held>(value) {
        Some(Held(Some(material))) => Ok(Some(material.clone())),
        _ => Err(type_error(format!("{what} must be a Material"))),
    }
}

/// The object of a mesh: the one it has, or a new one with its arrays counted.
pub(crate) fn new_mesh(vm: &mut Vm, mesh: Mesh) -> Value {
    let id = mesh.id();
    if let Some(found) = memory::find(vm, Kind::Mesh, id) {
        return found;
    }
    let bytes = mesh.bytes();
    let new = object(vm, "Mesh", mesh);
    memory::count(vm, new, bytes, None);
    memory::remember(vm, Kind::Mesh, id, new);
    new
}

fn optional_number(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<f64>> {
    if absent(value) {
        return Ok(None);
    }
    number(vm, value, what).map(Some)
}

fn cube(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Mesh.cube", 0, &["s"], 0, &[])?;
    let size = optional_number(vm, values[0], "Mesh.cube: s")?;
    let mesh = Mesh::cube(size).map_err(raise)?;
    Ok(new_mesh(vm, mesh))
}

fn sphere(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Mesh.sphere", 0, &["r", "seg"], 0, &[])?;
    let radius = optional_number(vm, values[0], "Mesh.sphere: r")?;
    let segments = if absent(values[1]) {
        None
    } else {
        Some(integer(vm, values[1], "Mesh.sphere: seg")?)
    };
    let mesh = Mesh::sphere(radius, segments).map_err(raise)?;
    Ok(new_mesh(vm, mesh))
}

fn plane(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Mesh.plane", 0, &["s"], 0, &[])?;
    let size = optional_number(vm, values[0], "Mesh.plane: s")?;
    let mesh = Mesh::plane(size).map_err(raise)?;
    Ok(new_mesh(vm, mesh))
}

fn cylinder(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Mesh.cylinder", 0, &["r", "h"], 0, &[])?;
    let radius = optional_number(vm, values[0], "Mesh.cylinder: r")?;
    let height = optional_number(vm, values[1], "Mesh.cylinder: h")?;
    let mesh = Mesh::cylinder(radius, height).map_err(raise)?;
    Ok(new_mesh(vm, mesh))
}

/// Most items that `from_arrays` takes from one list.
const MOST_ITEMS: usize = 6_000_000;

fn list_of<T>(
    vm: &mut Vm,
    value: Value,
    what: &str,
    mut each: impl FnMut(&mut Vm, Value, &str) -> VmResult<T>,
) -> VmResult<Vec<T>> {
    if absent(value) {
        return Ok(Vec::new());
    }
    let items = items(vm, value)?;
    if items.len() > MOST_ITEMS {
        return Err(crate::convert::value_error(format!("{what} is too long")));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in &items {
        let item = vm.to_value(item);
        out.push(each(vm, item, what)?);
    }
    Ok(out)
}

fn from_arrays(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["vertices", "indices", "uvs", "normals", "colors"];
    let values = args.bind("Mesh.from_arrays", 0, names, 2, &[])?;
    let vertices = list_of(vm, values[0], "Mesh.from_arrays: vertices", vec3)?;
    let indices = list_of(vm, values[1], "Mesh.from_arrays: indices", integer)?;
    let uvs: Vec<DVec2> = list_of(
        vm,
        values[2],
        "Mesh.from_arrays: uvs",
        crate::convert::point,
    )?;
    let normals = list_of(vm, values[3], "Mesh.from_arrays: normals", vec3)?;
    let colors: Vec<Rgba> = list_of(vm, values[4], "Mesh.from_arrays: colors", color)?;
    let mesh = Mesh::from_arrays(&vertices, &indices, &uvs, &normals, &colors).map_err(raise)?;
    Ok(new_mesh(vm, mesh))
}

fn load(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Mesh.load", 0, &["path"], 1, &[])?;
    let path = string(vm, values[0], "Mesh.load: path")?;
    let mesh = Mesh::load(&ctx(vm).shared, &path).map_err(raise)?;
    Ok(new_mesh(vm, mesh))
}

static MESH: ClassSpec = ClassSpec {
    static_methods: &[
        Native {
            name: "cube",
            func: cube,
        },
        Native {
            name: "sphere",
            func: sphere,
        },
        Native {
            name: "plane",
            func: plane,
        },
        Native {
            name: "cylinder",
            func: cylinder,
        },
        Native {
            name: "from_arrays",
            func: from_arrays,
        },
        Native {
            name: "load",
            func: load,
        },
    ],
    ..ClassSpec::new("Mesh")
};

// ----- Material -----

/// The payload of a `Material`: nothing until `__init__`.
pub(crate) struct Held(pub(crate) Option<Material>);

fn material_this(vm: &mut Vm, args: &Args) -> VmResult<Material> {
    let held = vm.receiver::<Held>(args.positional[0], "Material")?;
    held.0
        .clone()
        .ok_or_else(|| type_error("this Material was not initialized"))
}

fn material_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &[
        "color",
        "texture",
        "shading",
        "emissive",
        "double_sided",
        "wireframe",
    ];
    let values = args.bind("Material", 1, names, 0, &[])?;
    let shading = optional_string(vm, values[2], "Material: shading")?;
    let material = Material::new(MaterialArgs {
        color: optional_color(vm, values[0], "Material: color")?,
        texture: optional_image(vm, values[1], "Material: texture")?,
        shading: shading.as_deref(),
        emissive: optional_color(vm, values[3], "Material: emissive")?,
        double_sided: truth_or(vm, values[4], false)?,
        wireframe: truth_or(vm, values[5], false)?,
    })
    .map_err(raise)?;
    let id = material.id();
    let textured = material.texture().is_some();
    let held = vm.receiver::<Held>(args.positional[0], "__init__")?;
    let old = held.0.replace(material);
    let old = old.and_then(|old| old.texture().map(|image| image.id()));
    let texture = textured.then_some(values[1]);
    memory::replace(vm, args.positional[0], Kind::Image, old, texture)?;
    memory::remember(vm, Kind::Material, id, args.positional[0]);
    Ok(Value::None)
}

fn material_color(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let color = material_this(vm, &args)?.color();
    Ok(new_color(vm, color))
}

fn set_material_color(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let material = material_this(vm, &args)?;
    material.set_color(color(vm, args.positional[1], "Material.color")?);
    Ok(Value::None)
}

fn emissive(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let color = material_this(vm, &args)?.emissive();
    Ok(new_color(vm, color))
}

fn set_emissive(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let material = material_this(vm, &args)?;
    material.set_emissive(color(vm, args.positional[1], "Material.emissive")?);
    Ok(Value::None)
}

fn texture(vm: &mut Vm, args: Args) -> VmResult<Value> {
    match material_this(vm, &args)?.texture() {
        Some(image) => Ok(new_image(vm, image)),
        None => Ok(Value::None),
    }
}

fn set_texture(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let material = material_this(vm, &args)?;
    let texture = optional_image(vm, args.positional[1], "Material.texture")?;
    let old = material.texture().map(|image| image.id());
    let new = texture.is_some().then_some(args.positional[1]);
    material.set_texture(texture);
    memory::replace(vm, args.positional[0], Kind::Image, old, new)?;
    Ok(Value::None)
}

fn shading(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let name = material_this(vm, &args)?.shading();
    Ok(text_value(vm, name))
}

fn set_shading(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let material = material_this(vm, &args)?;
    let name = string(vm, args.positional[1], "Material.shading")?;
    material.set_shading(&name).map_err(raise)?;
    Ok(Value::None)
}

fn double_sided(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Bool(material_this(vm, &args)?.double_sided()))
}

fn set_double_sided(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let material = material_this(vm, &args)?;
    material.set_double_sided(truth_or(vm, args.positional[1], false)?);
    Ok(Value::None)
}

fn wireframe(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Bool(material_this(vm, &args)?.wireframe()))
}

fn set_wireframe(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let material = material_this(vm, &args)?;
    material.set_wireframe(truth_or(vm, args.positional[1], false)?);
    Ok(Value::None)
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

static MATERIAL: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(Held(None)))),
    methods: &[Native {
        name: "__init__",
        func: material_init,
    }],
    properties: &[
        property!("color", material_color, set_material_color),
        property!("texture", texture, set_texture),
        property!("shading", shading, set_shading),
        property!("emissive", emissive, set_emissive),
        property!("double_sided", double_sided, set_double_sided),
        property!("wireframe", wireframe, set_wireframe),
    ],
    ..ClassSpec::new("Material")
};

/// The object of a material that a node has: the one it was made as, or a new one.
pub(crate) fn new_material(vm: &mut Vm, material: Material) -> Value {
    let id = material.id();
    if let Some(found) = memory::find(vm, Kind::Material, id) {
        return found;
    }
    let new = object(vm, "Material", Held(Some(material)));
    memory::remember(vm, Kind::Material, id, new);
    new
}

// ----- GridMap -----

fn surface(vm: &mut Vm, value: Value, what: &str) -> VmResult<Surface> {
    if vm.payload::<crate::math::ColorObject>(value).is_some() {
        return Ok(Surface::Color(color(vm, value, what)?));
    }
    Ok(Surface::Image(image_of(vm, value, what)?))
}

fn optional_surface(vm: &mut Vm, value: Value, what: &str) -> VmResult<Option<Surface>> {
    if absent(value) {
        return Ok(None);
    }
    surface(vm, value, what).map(Some)
}

/// The node of a new `GridMap` from its arguments.
fn grid_node(
    vm: &mut Vm,
    args: &[Value],
    class: &str,
    name: Option<&str>,
) -> VmResult<Rc<NodeHandle>> {
    let [cells, walls, floor, ceiling] = args else {
        unreachable!("four arguments");
    };
    let rows = if absent(*cells) {
        Vec::new()
    } else {
        items(vm, *cells)?
    };
    let text = rows.iter().all(|row| matches!(row, HostValue::Str(_)));
    let mut strings = Vec::new();
    let mut numbers = Vec::new();
    for row in &rows {
        if text {
            let HostValue::Str(row) = row else {
                unreachable!("all are strings");
            };
            strings.push(row.clone());
        } else {
            let row = vm.to_value(row);
            numbers.push(list_of(vm, row, "GridMap: cells", integer)?);
        }
    }
    let cells = if text {
        Cells::Text(&strings)
    } else {
        Cells::Numbers(&numbers)
    };
    let walls = list_of(vm, *walls, "GridMap: walls", surface)?;
    let floor = optional_surface(vm, *floor, "GridMap: floor")?;
    let ceiling = optional_surface(vm, *ceiling, "GridMap: ceiling")?;
    mesh::create_grid_map(&ctx(vm).shared, class, name, cells, &walls, floor, ceiling)
        .map_err(raise)
}

fn grid_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["cells", "walls", "floor", "ceiling"];
    let values = args.bind("GridMap", 1, names, 1, &["name"])?;
    let name = optional_string(vm, values[4], "GridMap: name")?;
    let object = vm.to_host(args.positional[0]);
    let class = vm.class_name(&object);
    let name = name.unwrap_or_else(|| class.clone());
    let node = grid_node(vm, &values[..4], &class, Some(&name))?;
    let bytes = mesh::grid_memory(&ctx(vm).shared, node.id()).map_err(raise)?;
    // The node made with the object gives way to the one with the map.
    *vm.receiver::<Rc<NodeHandle>>(args.positional[0], "__init__")? = node;
    vm.grow_payload(args.positional[0], bytes);
    // The pictures of the map stay, and are counted, while it uses them.
    let mut surfaces = vec![values[2], values[3]];
    if !absent(values[1]) {
        for wall in items(vm, values[1])? {
            surfaces.push(vm.to_value(&wall));
        }
    }
    for surface in surfaces {
        if vm.payload::<te_api::image::Image>(surface).is_some() {
            memory::replace(vm, args.positional[0], Kind::Image, None, Some(surface))?;
        }
    }
    Ok(Value::None)
}

fn grid_get(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = crate::node::this(vm, &args)?;
    let values = args.bind("GridMap.get", 1, &["x", "z"], 2, &[])?;
    let x = integer(vm, values[0], "GridMap.get: x")?;
    let z = integer(vm, values[1], "GridMap.get: z")?;
    let value = mesh::grid_get(&ctx(vm).shared, id, x, z).map_err(raise)?;
    Ok(Value::Int(value))
}

fn grid_set(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = crate::node::this(vm, &args)?;
    let values = args.bind("GridMap.set", 1, &["x", "z", "value"], 3, &[])?;
    let x = integer(vm, values[0], "GridMap.set: x")?;
    let z = integer(vm, values[1], "GridMap.set: z")?;
    let value = integer(vm, values[2], "GridMap.set: value")?;
    mesh::grid_set(&ctx(vm).shared, id, x, z, value).map_err(raise)?;
    Ok(Value::None)
}

fn grid_slide(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let id = crate::node::this(vm, &args)?;
    let names = &["from", "move", "radius"];
    let values = args.bind("GridMap.slide", 1, names, 3, &[])?;
    let from = vec3(vm, values[0], "GridMap.slide: from")?;
    let movement = vec3(vm, values[1], "GridMap.slide: move")?;
    let radius = number(vm, values[2], "GridMap.slide: radius")?;
    let end = mesh::grid_slide(&ctx(vm).shared, id, from, movement, radius).map_err(raise)?;
    Ok(new_vector(vm, te_api::math::Vector::V3(end)))
}

static GRID: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Payload(|vm| {
        let shared = ctx(vm).shared.clone();
        let cells = Cells::Text(&[]);
        let name = Some(crate::node::UNNAMED);
        mesh::create_grid_map(&shared, "GridMap", name, cells, &[], None, None)
            .map(|node| Box::new(node) as Box<dyn std::any::Any>)
            .map_err(raise)
    }),
    methods: &[
        Native {
            name: "__init__",
            func: grid_init,
        },
        Native {
            name: "get",
            func: grid_get,
        },
        Native {
            name: "set",
            func: grid_set,
        },
        Native {
            name: "slide",
            func: grid_slide,
        },
    ],
    ..ClassSpec::new("GridMap")
};

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    define_class(vm, Some(te), &MESH, None);
    define_class(vm, Some(te), &MATERIAL, None);
    define_class(vm, Some(te), &GRID, Some("Node"));
}
