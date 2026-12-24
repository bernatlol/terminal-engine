//! The nodes (`docs/API.md` §8) and the widgets (§10), as functions of a node's handle. The classes
//! themselves are in `te._nodes` and `te.ui`, which keep what each node object was given.

use std::rc::Rc;

use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};
use te_api::image::Image;
use te_api::math::vec::VecRef;
use te_api::math::{Field, Vector};
use te_api::mesh::{self, Cells, Surface};
use te_api::node::{self, NodeHandle, NodeId};
use te_api::node2d::{self, AnimationValue, Kind2D, PixelFont, PropertyValue, SpriteImage};
use te_api::node3d::{self, FogSettings, FogValue, Kind3D, SkyValue};
use te_api::physics::{self, PhysicsClass, ShapeValue};
use te_api::ui::{self, Callback, UiValue, WidgetClass};
use te_api::{ApiError, DVec3, Obj};

use crate::convert::{
    self, bind, color, given, integer, number, number_or, optional_integer, optional_number,
    optional_string, raise, string, type_error,
};
use crate::engine::shared;
use crate::host::{self, PyHost, held, obj};
use crate::media::{
    image_of, list_of, material_of, mesh_of, new_image, new_material, new_mesh, optional_image,
    sheet_of, sound_of,
};
use crate::pinned::Pinned;
use crate::values::{PyColor, PyMat, PyQuat, PyRay, PyVec, quat_of};

/// The name of a node until its `__init__` gives it one: a class that derives from a node and does
/// not call that of its base has the name of the class anyway.
const UNNAMED: &str = "";

/// A node object's hold on its node.
#[pyclass(frozen, name = "NodeRef", module = "te._core")]
pub(crate) struct NodeRef(Pinned<Rc<NodeHandle>>);

impl NodeRef {
    pub fn id(&self) -> PyResult<NodeId> {
        Ok(self.0.get()?.id())
    }

    fn new(handle: Rc<NodeHandle>) -> Self {
        NodeRef(Pinned::new(handle))
    }
}

type Node<'a, 'py> = &'a Bound<'py, NodeRef>;

fn id(node: Node<'_, '_>) -> PyResult<NodeId> {
    node.get().id()
}

const KINDS_3D: [Kind3D; 9] = [
    Kind3D::Node3D,
    Kind3D::Camera3D,
    Kind3D::MeshInstance,
    Kind3D::DirectionalLight,
    Kind3D::PointLight,
    Kind3D::SpotLight,
    Kind3D::AmbientLight,
    Kind3D::Billboard,
    Kind3D::Environment,
];

const KINDS_2D: [Kind2D; 9] = [
    Kind2D::Node2D,
    Kind2D::Sprite,
    Kind2D::AnimatedSprite,
    Kind2D::Label,
    Kind2D::TileMap,
    Kind2D::Camera2D,
    Kind2D::Particles,
    Kind2D::AudioSource,
    Kind2D::Timer,
];

const PHYSICS: [PhysicsClass; 4] = [
    PhysicsClass::Area,
    PhysicsClass::Area3D,
    PhysicsClass::Body,
    PhysicsClass::Body3D,
];

const WIDGETS: [WidgetClass; 19] = [
    WidgetClass::Panel,
    WidgetClass::VBox,
    WidgetClass::HBox,
    WidgetClass::Grid,
    WidgetClass::Label,
    WidgetClass::Button,
    WidgetClass::TextInput,
    WidgetClass::TextArea,
    WidgetClass::Checkbox,
    WidgetClass::Slider,
    WidgetClass::ProgressBar,
    WidgetClass::List,
    WidgetClass::Table,
    WidgetClass::Tabs,
    WidgetClass::ScrollView,
    WidgetClass::ImageView,
    WidgetClass::Dialog,
    WidgetClass::Menu,
    WidgetClass::WebView,
];

/// A new node of a class of the engine; `widget` says which of the two `Label` and `Timer` are
/// meant where a widget has the name of another node.
#[pyfunction]
fn node_create(class: &str, widget: bool) -> PyResult<NodeRef> {
    let shared = shared()?;
    let name = Some(UNNAMED);
    let handle = if widget {
        let kind = WIDGETS
            .into_iter()
            .find(|k| k.name() == class)
            .ok_or_else(|| type_error(format!("there is no widget {class}")))?;
        ui::create(&shared, kind, kind.name(), name)
    } else if class == "Node" {
        node::create(&shared, "Node", name, te_scene::Plain)
    } else if let Some(kind) = KINDS_2D.into_iter().find(|k| k.name() == class) {
        node2d::create(&shared, kind, kind.name(), name)
    } else if let Some(kind) = KINDS_3D.into_iter().find(|k| k.name() == class) {
        node3d::create(&shared, kind, kind.name(), name)
    } else if let Some(kind) = PHYSICS.into_iter().find(|k| k.name() == class) {
        physics::create(&shared, kind, kind.name(), name)
    } else if class == "GridMap" {
        mesh::create_grid_map(&shared, "GridMap", name, Cells::Text(&[]), &[], None, None)
            .map_err(raise)?
    } else {
        return Err(type_error(format!("there is no node class {class}")));
    };
    Ok(NodeRef::new(handle))
}

fn object_or_none<'py>(py: Python<'py>, object: Option<Obj>) -> Bound<'py, PyAny> {
    object.map_or_else(|| py.None().into_bound(py), |o| held(py, &o))
}

fn list<'py>(py: Python<'py>, objects: &[Obj]) -> PyResult<Bound<'py, PyList>> {
    PyList::new(py, objects.iter().map(|o| held(py, o)))
}

#[pyfunction]
fn node_name(node: Node<'_, '_>) -> PyResult<String> {
    Ok(node::name(&shared()?, id(node)?))
}

#[pyfunction]
fn node_set_name(node: Node<'_, '_>, name: &Bound<'_, PyAny>) -> PyResult<()> {
    let name = string(name, "Node.name")?;
    node::set_name(&shared()?, id(node)?, &name);
    Ok(())
}

#[pyfunction]
fn node_add(
    py: Python<'_>,
    parent: Node<'_, '_>,
    parent_object: &Bound<'_, PyAny>,
    child: Node<'_, '_>,
    child_object: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let shared = shared()?;
    let (parent_object, child_object) = (obj(parent_object), obj(child_object));
    node::add(
        &shared,
        &mut PyHost,
        (id(parent)?, &parent_object),
        (id(child)?, &child_object),
    )
    .map_err(|e| host::engine_error(py, e))
}

#[pyfunction]
fn node_remove(py: Python<'_>, parent: Node<'_, '_>, child: Node<'_, '_>) -> PyResult<()> {
    node::remove(&shared()?, &mut PyHost, id(parent)?, id(child)?)
        .map_err(|e| host::engine_error(py, e))
}

#[pyfunction]
fn node_find<'py>(py: Python<'py>, node: Node<'_, 'py>, path: &str) -> PyResult<Bound<'py, PyAny>> {
    let found = node::find(&shared()?, &mut PyHost, id(node)?, path);
    Ok(object_or_none(py, found))
}

#[pyfunction]
fn node_descendants<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Bound<'py, PyList>> {
    let all = node::descendants(&shared()?, &mut PyHost, id(node)?);
    list(py, &all)
}

#[pyfunction]
fn node_queue_free(node: Node<'_, '_>) -> PyResult<()> {
    node::queue_free(&shared()?, id(node)?);
    Ok(())
}

#[pyfunction]
fn node_add_to_group(node: Node<'_, '_>, group: &str) -> PyResult<()> {
    node::add_to_group(&shared()?, id(node)?, group);
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn get_group<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyList>> {
    let values = bind(args, kwargs, "te.get_group", &["g"], 1, &[])?;
    let group = string(given(&values[0])?, "te.get_group: g")?;
    let nodes = node::group(&shared()?, &mut PyHost, &group);
    list(args.py(), &nodes)
}

#[pyfunction]
fn node_parent<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Bound<'py, PyAny>> {
    let parent = node::parent(&shared()?, &mut PyHost, id(node)?);
    Ok(object_or_none(py, parent))
}

#[pyfunction]
fn node_children<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Bound<'py, PyList>> {
    let children = node::children(&shared()?, &mut PyHost, id(node)?);
    list(py, &children)
}

#[pyfunction]
fn node_flag(node: Node<'_, '_>, name: &str) -> PyResult<bool> {
    let (shared, id) = (shared()?, id(node)?);
    Ok(match name {
        "visible" => node::visible(&shared, id),
        "paused" => node::paused(&shared, id),
        _ => node::is_inside_tree(&shared, id),
    })
}

#[pyfunction]
fn node_set_flag(node: Node<'_, '_>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let (shared, id) = (shared()?, id(node)?);
    let on = value.is_truthy()?;
    match name {
        "visible" => node::set_visible(&shared, id, on),
        _ => node::set_paused(&shared, id, on),
    }
    Ok(())
}

/// Tells the engine that a method it calls was replaced on a node.
#[pyfunction]
fn node_assigned(node: Node<'_, '_>, object: &Bound<'_, PyAny>, name: &str) -> PyResult<()> {
    node::assigned(&shared()?, &mut PyHost, id(node)?, &obj(object), name);
    Ok(())
}

#[pyfunction]
fn node_z(node: Node<'_, '_>) -> PyResult<f64> {
    node::z(&shared()?, id(node)?).ok_or_else(|| type_error("this node has no z"))
}

#[pyfunction]
fn node_set_z(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let z = number(value, "z")?;
    node::set_z(&shared()?, id(node)?, z).map_err(raise)
}

// ----- Vector properties -----

fn field(name: &str) -> PyResult<Field> {
    [
        Field::Position,
        Field::GlobalPosition,
        Field::Scale,
        Field::Rotation,
        Field::Direction,
        Field::Size,
        Field::Velocity,
        Field::Gravity,
    ]
    .into_iter()
    .find(|f| f.name() == name)
    .ok_or_else(|| type_error(format!("there is no vector property {name}")))
}

/// A vector property: a view that reads and writes the node.
#[pyfunction]
fn view<'py>(py: Python<'py>, node: Node<'_, 'py>, name: &str) -> PyResult<Bound<'py, PyVec>> {
    let field = field(name)?;
    let handle = node.get().0.get()?.clone();
    let value = node::vector(&shared()?, handle.id(), field).map_err(raise)?;
    PyVec::view(
        py,
        value,
        VecRef::Node {
            node: handle,
            field,
        },
    )
}

#[pyfunction]
fn assign(node: Node<'_, '_>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let field = field(name)?;
    let value = match convert::vector(value) {
        Some(value) => value?,
        None => return Err(type_error(format!("{name} must be a vector"))),
    };
    node::set_vector(&shared()?, id(node)?, field, value).map_err(raise)
}

// ----- Numbers, booleans, colors and text of the 2D and 3D nodes -----

fn property_2d(name: &str) -> PyResult<node2d::Property> {
    use node2d::Property as P;
    [
        P::Rotation,
        P::Frame,
        P::FlipX,
        P::FlipY,
        P::Tint,
        P::Centered,
        P::Text,
        P::Fg,
        P::Bg,
        P::Align,
        P::Layer,
        P::Zoom,
        P::Amount,
        P::Lifetime,
        P::Spread,
        P::Emitting,
        P::Volume,
        P::Pitch,
        P::Loop,
        P::Spatial,
        P::WaitTime,
        P::OneShot,
    ]
    .into_iter()
    .find(|p| p.name() == name)
    .ok_or_else(|| type_error(format!("there is no property {name}")))
}

fn property_3d(name: &str) -> PyResult<node3d::Property> {
    use node3d::Property as P;
    [
        P::Fov,
        P::Near,
        P::Far,
        P::Current,
        P::Orthographic,
        P::Size,
        P::CastShadow,
        P::Color,
        P::Energy,
        P::Range,
        P::Angle,
        P::Tint,
        P::Upright,
        P::Ambient,
    ]
    .into_iter()
    .find(|p| p.name() == name)
    .ok_or_else(|| type_error(format!("there is no property {name}")))
}

fn color_object<'py>(py: Python<'py>, color: te_api::Rgba) -> PyResult<Bound<'py, PyAny>> {
    Ok(Bound::new(py, PyColor(color))?.into_any())
}

#[pyfunction]
fn get2d<'py>(py: Python<'py>, node: Node<'_, 'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let value = node2d::get(&shared()?, id(node)?, property_2d(name)?).map_err(raise)?;
    Ok(match value {
        PropertyValue::None => py.None().into_bound(py),
        PropertyValue::Int(i) => PyInt::new(py, i).into_any(),
        PropertyValue::Number(n) => PyFloat::new(py, n).into_any(),
        PropertyValue::Bool(b) => PyBool::new(py, b).to_owned().into_any(),
        PropertyValue::Color(c) => color_object(py, c)?,
        PropertyValue::Str(text) => PyString::new(py, &text).into_any(),
    })
}

#[pyfunction]
fn set2d(node: Node<'_, '_>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let property = property_2d(name)?;
    let value = if value.is_none() {
        PropertyValue::None
    } else if convert::is_exact_bool(value) {
        PropertyValue::Bool(value.is_truthy()?)
    } else if value.cast::<PyInt>().is_ok() {
        PropertyValue::Int(integer(value, property.name())?)
    } else if let Ok(f) = value.cast::<PyFloat>() {
        PropertyValue::Number(f.value())
    } else if let Ok(color) = value.cast::<PyColor>() {
        PropertyValue::Color(color.get().0)
    } else if let Ok(text) = value.cast::<PyString>() {
        PropertyValue::Str(text.to_string_lossy().into_owned())
    } else {
        PropertyValue::Int(integer(value, property.name())?)
    };
    node2d::set(&shared()?, id(node)?, property, value).map_err(raise)
}

#[pyfunction]
fn get3d<'py>(py: Python<'py>, node: Node<'_, 'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let value = node3d::get(&shared()?, id(node)?, property_3d(name)?).map_err(raise)?;
    Ok(match value {
        node3d::PropertyValue::Number(n) => PyFloat::new(py, n).into_any(),
        node3d::PropertyValue::Bool(b) => PyBool::new(py, b).to_owned().into_any(),
        node3d::PropertyValue::Color(c) => color_object(py, c)?,
    })
}

#[pyfunction]
fn set3d(node: Node<'_, '_>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    use node3d::PropertyValue as V;
    let property = property_3d(name)?;
    let value = if convert::is_exact_bool(value) {
        V::Bool(value.is_truthy()?)
    } else if value.cast::<PyInt>().is_ok() || value.cast::<PyFloat>().is_ok() {
        V::Number(number(value, property.name())?)
    } else if let Ok(color) = value.cast::<PyColor>() {
        V::Color(color.get().0)
    } else {
        return Err(type_error(format!(
            "{} cannot be set to this value",
            property.name()
        )));
    };
    node3d::set(&shared()?, id(node)?, property, value).map_err(raise)
}

// ----- Node3D and Camera3D -----

#[pyfunction]
fn quaternion(node: Node<'_, '_>) -> PyResult<PyQuat> {
    Ok(PyQuat(
        node3d::quaternion(&shared()?, id(node)?).map_err(raise)?,
    ))
}

#[pyfunction]
fn set_quaternion(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let q = quat_of(value, "quaternion")?;
    node3d::set_quaternion(&shared()?, id(node)?, q).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn look_at(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = bind(args, kwargs, "Node3D.look_at", &["target"], 1, &[])?;
    let target = convert::vec3(given(&values[0])?, "Node3D.look_at: target")?;
    node3d::look_at(&shared()?, id(node)?, target).map_err(raise)
}

#[pyfunction]
fn direction<'py>(
    py: Python<'py>,
    node: Node<'_, 'py>,
    which: &str,
) -> PyResult<Bound<'py, PyVec>> {
    let (shared, id) = (shared()?, id(node)?);
    let direction = match which {
        "forward" => node3d::forward(&shared, id),
        "right" => node3d::right(&shared, id),
        _ => node3d::up(&shared, id),
    }
    .map_err(raise)?;
    PyVec::owned(py, Vector::V3(direction))
}

#[pyfunction]
fn basis(node: Node<'_, '_>) -> PyResult<PyMat> {
    Ok(PyMat(node3d::basis(&shared()?, id(node)?).map_err(raise)?))
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn screen_to_ray(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<PyRay> {
    let values = bind(args, kwargs, "Camera3D.screen_to_ray", &["x", "y"], 2, &[])?;
    let x = number(given(&values[0])?, "Camera3D.screen_to_ray: x")?;
    let y = number(given(&values[1])?, "Camera3D.screen_to_ray: y")?;
    Ok(PyRay(
        node3d::screen_to_ray(&shared()?, id(node)?, x, y).map_err(raise)?,
    ))
}

#[pyfunction]
fn renderer(node: Node<'_, '_>) -> PyResult<&'static str> {
    node3d::renderer(&shared()?, id(node)?).map_err(raise)
}

#[pyfunction]
fn set_renderer(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let name = string(value, "Camera3D.renderer")?;
    node3d::set_renderer(&shared()?, id(node)?, &name).map_err(raise)
}

// ----- MeshInstance, Billboard and Environment -----

#[pyfunction]
fn mesh_get<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
    node3d::mesh(&shared()?, id(node)?)
        .map_err(raise)?
        .map(|mesh| new_mesh(py, mesh))
        .transpose()
}

#[pyfunction]
fn mesh_set(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let mesh = mesh_of(value, "MeshInstance.mesh")?;
    node3d::set_mesh(&shared()?, id(node)?, mesh).map_err(raise)
}

#[pyfunction]
fn material_get<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
    node3d::material(&shared()?, id(node)?)
        .map_err(raise)?
        .map(|material| new_material(py, material))
        .transpose()
}

#[pyfunction]
fn material_set(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let material = material_of(value, "MeshInstance.material")?;
    node3d::set_material(&shared()?, id(node)?, material).map_err(raise)
}

#[pyfunction]
fn texture_get<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
    node3d::texture(&shared()?, id(node)?)
        .map_err(raise)?
        .map(|image| new_image(py, image))
        .transpose()
}

#[pyfunction]
fn texture_set(node: Node<'_, '_>, value: Option<Bound<'_, PyAny>>) -> PyResult<()> {
    let texture = optional_image(&value, "Billboard.texture")?;
    node3d::set_texture(&shared()?, id(node)?, texture).map_err(raise)
}

#[pyfunction]
fn sky_get<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Bound<'py, PyAny>> {
    Ok(match node3d::sky(&shared()?, id(node)?).map_err(raise)? {
        SkyValue::None => py.None().into_bound(py),
        SkyValue::Color(color) => color_object(py, color)?,
        SkyValue::Gradient {
            top,
            horizon,
            bottom,
        } => {
            let parts: PyResult<Vec<_>> = [top, horizon, bottom]
                .into_iter()
                .map(|c| color_object(py, c))
                .collect();
            PyTuple::new(py, parts?)?.into_any()
        }
        SkyValue::Images(images) => {
            let parts: PyResult<Vec<_>> = images.into_iter().map(|i| new_image(py, i)).collect();
            PyTuple::new(py, parts?)?.into_any()
        }
    })
}

const SKY: &str = "Environment.sky must be None, a color, (top, horizon, bottom) or six images";

#[pyfunction]
fn sky_set(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let sky = if value.is_none() {
        SkyValue::None
    } else if let Ok(color) = value.cast::<PyColor>() {
        SkyValue::Color(color.get().0)
    } else {
        let parts = convert::items(value).map_err(|_| type_error(SKY))?;
        match &parts[..] {
            [top, horizon, bottom] => SkyValue::Gradient {
                top: color(top, "Environment.sky")?,
                horizon: color(horizon, "Environment.sky")?,
                bottom: color(bottom, "Environment.sky")?,
            },
            six if six.len() == 6 => {
                let images: PyResult<Vec<Image>> =
                    six.iter().map(|i| image_of(i, "Environment.sky")).collect();
                let images = images?.try_into().map_err(|_| type_error(SKY))?;
                SkyValue::Images(Box::new(images))
            }
            _ => return Err(type_error(SKY)),
        }
    };
    node3d::set_sky(&shared()?, id(node)?, sky).map_err(raise)
}

#[pyfunction]
fn fog_get<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Option<Bound<'py, PyDict>>> {
    let Some(FogSettings {
        color,
        start,
        end,
        density,
    }) = node3d::fog(&shared()?, id(node)?).map_err(raise)?
    else {
        return Ok(None);
    };
    let dict = PyDict::new(py);
    dict.set_item("color", color_object(py, color)?)?;
    dict.set_item("start", start)?;
    dict.set_item("end", end)?;
    dict.set_item("density", density)?;
    Ok(Some(dict))
}

#[pyfunction]
fn fog_set(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let fog = if value.is_none() {
        None
    } else {
        let entries = value
            .cast::<PyDict>()
            .map_err(|_| type_error("Environment.fog must be a dict or None"))?
            .copy()?;
        let mut settings: Vec<(String, FogValue)> = Vec::new();
        for (key, value) in entries.iter() {
            let Ok(key) = key.cast::<PyString>() else {
                return Err(type_error("Environment.fog: the keys are strings"));
            };
            let value = match value.cast::<PyColor>() {
                Ok(color) => FogValue::Color(color.get().0),
                Err(_) => FogValue::Number(number(&value, "Environment.fog")?),
            };
            settings.push((key.to_string_lossy().into_owned(), value));
        }
        let settings: Vec<(&str, FogValue)> = settings
            .iter()
            .map(|(key, value)| (key.as_str(), *value))
            .collect();
        Some(node3d::fog_from(&settings).map_err(raise)?)
    };
    node3d::set_fog(&shared()?, id(node)?, fog).map_err(raise)
}

// ----- Sprites, labels, tile maps, cameras, particles, sounds and timers -----

/// The picture of a sprite: an `Image`, `"sheet"` for the sheet it was given, or `None`.
#[pyfunction]
fn sprite_image<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Bound<'py, PyAny>> {
    Ok(match node2d::image(&shared()?, id(node)?).map_err(raise)? {
        Some(SpriteImage::Image(image)) => new_image(py, image)?,
        Some(SpriteImage::Sheet(_)) => PyString::new(py, "sheet").into_any(),
        None => py.None().into_bound(py),
    })
}

#[pyfunction]
fn set_sprite_image(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let picture = if value.is_none() {
        None
    } else if let Ok(image) = image_of(value, "Sprite.image") {
        Some(SpriteImage::Image(image))
    } else {
        let sheet = sheet_of(value, "Sprite.image")
            .map_err(|_| type_error("Sprite.image must be an Image, a SpriteSheet or None"))?;
        Some(SpriteImage::Sheet(sheet))
    };
    node2d::set_image(&shared()?, id(node)?, picture).map_err(raise)
}

/// Fails for a node that has no animations.
#[pyfunction]
fn check_animations(node: Node<'_, '_>) -> PyResult<()> {
    node2d::animations(&shared()?, id(node)?)
        .map(drop)
        .map_err(raise)
}

const ANIMATIONS: &str =
    "AnimatedSprite.animations must be a dict of name: (sheet, frames, frames per second)";

/// Sets the animations and gives a copy of the dict, for the node object to keep.
#[pyfunction]
fn set_animations<'py>(
    node: Node<'_, 'py>,
    value: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let py = node.py();
    let entries = value
        .cast::<PyDict>()
        .map_err(|_| type_error(ANIMATIONS))?
        .copy()?;
    let mut list = Vec::with_capacity(entries.len());
    let kept = PyDict::new(py);
    for (name, entry) in entries.iter() {
        let Ok(name_text) = name.cast::<PyString>() else {
            return Err(type_error(ANIMATIONS));
        };
        let parts = convert::items(&entry)?;
        let [sheet, frames, fps] = &parts[..] else {
            return Err(type_error(ANIMATIONS));
        };
        let sheet_given = sheet_of(sheet, "AnimatedSprite.animations: the sheet")?;
        let mut numbers = Vec::new();
        for frame in convert::items(frames)? {
            numbers.push(integer(&frame, "AnimatedSprite.animations: a frame")?);
        }
        let fps_number = number(fps, "AnimatedSprite.animations: fps")?;
        let numbered = PyList::new(py, &numbers)?;
        let copy = PyTuple::new(py, [sheet.clone(), numbered.into_any(), fps.clone()])?;
        list.push((
            name_text.to_string_lossy().into_owned(),
            AnimationValue {
                sheet: sheet_given,
                frames: numbers,
                fps: fps_number,
            },
        ));
        kept.set_item(&name, copy)?;
    }
    node2d::set_animations(&shared()?, id(node)?, list).map_err(raise)?;
    Ok(kept)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn play_animation(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = bind(args, kwargs, "AnimatedSprite.play", &["name"], 1, &[])?;
    let name = string(given(&values[0])?, "AnimatedSprite.play: name")?;
    node2d::play_animation(&shared()?, id(node)?, &name).map_err(raise)
}

#[pyfunction]
fn pixel_font<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Bound<'py, PyAny>> {
    Ok(
        match node2d::pixel_font(&shared()?, id(node)?).map_err(raise)? {
            PixelFont::Off => PyBool::new(py, false).to_owned().into_any(),
            PixelFont::BuiltIn => PyBool::new(py, true).to_owned().into_any(),
            PixelFont::File(path) => PyString::new(py, &path).into_any(),
        },
    )
}

#[pyfunction]
fn set_pixel_font(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let choice = if value.is_none() {
        PixelFont::Off
    } else if convert::is_exact_bool(value) {
        if value.is_truthy()? {
            PixelFont::BuiltIn
        } else {
            PixelFont::Off
        }
    } else {
        PixelFont::File(string(value, "Label.pixel_font")?)
    };
    node2d::set_pixel_font(&shared()?, id(node)?, choice).map_err(raise)
}

#[pyfunction]
fn has_tileset(node: Node<'_, '_>) -> PyResult<bool> {
    Ok(node2d::tileset(&shared()?, id(node)?)
        .map_err(raise)?
        .is_some())
}

#[pyfunction]
fn set_tileset(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let sheet = if value.is_none() {
        None
    } else {
        Some(sheet_of(value, "TileMap.tileset")?)
    };
    node2d::set_tileset(&shared()?, id(node)?, sheet).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn set_tile(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = bind(args, kwargs, "TileMap.set", &["cx", "cy", "id"], 3, &[])?;
    let cx = integer(given(&values[0])?, "TileMap.set: cx")?;
    let cy = integer(given(&values[1])?, "TileMap.set: cy")?;
    let tile = optional_integer(&values[2], "TileMap.set: id")?;
    node2d::set_tile(&shared()?, id(node)?, cx, cy, tile).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn get_tile(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Option<i64>> {
    let values = bind(args, kwargs, "TileMap.get", &["cx", "cy"], 2, &[])?;
    let cx = integer(given(&values[0])?, "TileMap.get: cx")?;
    let cy = integer(given(&values[1])?, "TileMap.get: cy")?;
    node2d::tile(&shared()?, id(node)?, cx, cy).map_err(raise)
}

#[pyfunction]
fn solid_ids(node: Node<'_, '_>) -> PyResult<Vec<i64>> {
    node2d::solid_ids(&shared()?, id(node)?).map_err(raise)
}

#[pyfunction]
fn set_solid_ids(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let mut ids = Vec::new();
    for part in convert::items(value)? {
        ids.push(integer(&part, "TileMap.solid_ids: a tile")?);
    }
    node2d::set_solid_ids(&shared()?, id(node)?, &ids).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn follow(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = bind(args, kwargs, "Camera2D.follow", &["node", "smooth"], 1, &[])?;
    let target = match &values[0] {
        Some(value) if !value.is_none() => Some(node_of(value, "Camera2D.follow: node")?),
        _ => None,
    };
    let smooth = number_or(&values[1], "Camera2D.follow: smooth", 0.0)?;
    node2d::follow(&shared()?, id(node)?, target, smooth).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn shake(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = bind(args, kwargs, "Camera2D.shake", &["amount", "dur"], 2, &[])?;
    let amount = number(given(&values[0])?, "Camera2D.shake: amount")?;
    let duration = number(given(&values[1])?, "Camera2D.shake: dur")?;
    node2d::shake(&shared()?, id(node)?, amount, duration).map_err(raise)
}

#[pyfunction]
fn color_ramp<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Bound<'py, PyList>> {
    let colors = node2d::color_ramp(&shared()?, id(node)?).map_err(raise)?;
    let colors: PyResult<Vec<_>> = colors.into_iter().map(|c| color_object(py, c)).collect();
    PyList::new(py, colors?)
}

#[pyfunction]
fn set_color_ramp(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let mut colors = Vec::new();
    for part in convert::items(value)? {
        colors.push(color(&part, "Particles.color_ramp: a color")?);
    }
    node2d::set_color_ramp(&shared()?, id(node)?, &colors).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn burst(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = bind(args, kwargs, "Particles.burst", &["n"], 1, &[])?;
    let n = integer(given(&values[0])?, "Particles.burst: n")?;
    node2d::burst(&shared()?, id(node)?, n).map_err(raise)
}

#[pyfunction]
fn has_sound(node: Node<'_, '_>) -> PyResult<bool> {
    Ok(node2d::sound(&shared()?, id(node)?)
        .map_err(raise)?
        .is_some())
}

#[pyfunction]
fn set_sound(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let sound = if value.is_none() {
        None
    } else {
        Some(sound_of(value)?)
    };
    node2d::set_sound(&shared()?, id(node)?, sound).map_err(raise)
}

/// `AudioSource.play`, `.stop`, `Timer.start` and `.stop`.
#[pyfunction]
#[pyo3(signature = (node, what, *args, **kwargs))]
fn node_do(
    node: Node<'_, '_>,
    what: &str,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    bind(args, kwargs, what, &[], 0, &[])?;
    let (shared, id) = (shared()?, id(node)?);
    match what {
        "AudioSource.play" => node2d::play_source(&shared, id),
        "AudioSource.stop" => node2d::stop_source(&shared, id),
        "Timer.start" => node2d::start_timer(&shared, id),
        "Timer.stop" => node2d::stop_timer(&shared, id),
        "Body.move_and_slide" => physics::move_and_slide(&shared, id),
        "focus" => ui::focus(&shared, id),
        _ => Err(ApiError::type_error(format!("there is no {what}"))),
    }
    .map_err(raise)
}

/// The node of a node object.
fn node_of(value: &Bound<'_, PyAny>, what: &str) -> PyResult<NodeId> {
    let found = host::runtime(value.py())?.call_method1("node_of", (value,))?;
    match found.cast::<NodeRef>() {
        Ok(node) => node.get().id(),
        Err(_) => Err(type_error(format!("{what} must be a node"))),
    }
}

// ----- Shapes, bodies and queries -----

#[pyclass(frozen, name = "Shape", module = "te._core")]
struct Shape(ShapeValue);

#[pymethods]
impl Shape {
    fn __repr__(&self) -> String {
        match self.0 {
            ShapeValue::Rect(w, h) => format!("Rect({w:?}, {h:?})"),
            ShapeValue::Circle(r) => format!("Circle({r:?})"),
            ShapeValue::Box(DVec3 { x, y, z }) => format!("Box(vec3({x:?}, {y:?}, {z:?}))"),
            ShapeValue::Sphere(r) => format!("Sphere({r:?})"),
            ShapeValue::Capsule(r, h) => format!("Capsule({r:?}, {h:?})"),
        }
    }
}

#[pyfunction]
#[pyo3(signature = (kind, *args, **kwargs))]
fn shape(
    kind: &str,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<Shape> {
    let name = format!("te.shapes.{kind}");
    let parameters: &[&str] = match kind {
        "Rect" => &["w", "h"],
        "Circle" | "Sphere" => &["r"],
        "Box" => &["size"],
        _ => &["r", "h"],
    };
    let values = bind(args, kwargs, &name, parameters, parameters.len(), &[])?;
    let what = |at: usize| format!("{name}: {}", parameters[at]);
    let n = |at: usize| number(given(&values[at])?, &what(at));
    let shape = match kind {
        "Rect" => ShapeValue::rect(n(0)?, n(1)?),
        "Circle" => ShapeValue::circle(n(0)?),
        "Sphere" => ShapeValue::sphere(n(0)?),
        "Box" => ShapeValue::cuboid(convert::vec3(given(&values[0])?, &what(0))?),
        _ => ShapeValue::capsule(n(0)?, n(1)?),
    };
    Ok(Shape(shape.map_err(raise)?))
}

/// The shape of a shape object of `te.shapes`.
fn shape_of(value: &Bound<'_, PyAny>, what: &str) -> PyResult<ShapeValue> {
    let found = host::runtime(value.py())?.call_method1("shape_of", (value,))?;
    found
        .cast::<Shape>()
        .map(|s| s.get().0)
        .map_err(|_| type_error(format!("{what} must be a shape of te.shapes")))
}

#[pyfunction]
fn has_shape(node: Node<'_, '_>) -> PyResult<bool> {
    Ok(physics::shape(&shared()?, id(node)?)
        .map_err(raise)?
        .is_some())
}

#[pyfunction]
fn set_shape(node: Node<'_, '_>, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let shape = if value.is_none() {
        None
    } else {
        Some(shape_of(value, "shape")?)
    };
    physics::set_shape(&shared()?, id(node)?, shape).map_err(raise)
}

#[pyfunction]
fn body_get<'py>(py: Python<'py>, node: Node<'_, 'py>, name: &str) -> PyResult<Py<PyAny>> {
    let (shared, id) = (shared()?, id(node)?);
    let value = match name {
        "layer" => physics::layer(&shared, id)
            .map_err(raise)?
            .into_pyobject(py)?
            .into_any(),
        "mask" => physics::mask(&shared, id)
            .map_err(raise)?
            .into_pyobject(py)?
            .into_any(),
        "kind" => physics::kind(&shared, id)
            .map_err(raise)?
            .into_pyobject(py)?
            .into_any(),
        _ => {
            let flag = match name {
                "on_floor" => physics::on_floor(&shared, id),
                "on_wall" => physics::on_wall(&shared, id),
                _ => physics::on_ceiling(&shared, id),
            };
            PyBool::new(py, flag.map_err(raise)?).to_owned().into_any()
        }
    };
    Ok(value.unbind())
}

#[pyfunction]
fn body_set(node: Node<'_, '_>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let (shared, id) = (shared()?, id(node)?);
    match name {
        "layer" => physics::set_layer(&shared, id, integer(value, "layer")?),
        "mask" => physics::set_mask(&shared, id, integer(value, "mask")?),
        _ => physics::set_kind(&shared, id, &string(value, "Body.kind")?),
    }
    .map_err(raise)
}

/// A point or a direction of a query.
fn query_vector(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Vector> {
    match convert::vector(value) {
        Some(vector) => vector,
        None => Err(type_error(format!("{what} must be a vec2 or a vec3"))),
    }
}

fn excluded(value: &convert::Bound_<'_>, what: &str) -> PyResult<Option<NodeId>> {
    match value {
        Some(value) if !value.is_none() => node_of(value, what).map(Some),
        _ => Ok(None),
    }
}

/// What a ray meets: `(node, point, normal, distance)`, or `None`.
#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn raycast<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Option<Bound<'py, PyTuple>>> {
    let py = args.py();
    let names = &["origin", "dir", "max_dist", "mask", "exclude"];
    let values = bind(args, kwargs, "te.physics.raycast", names, 2, &[])?;
    let origin = query_vector(given(&values[0])?, "te.physics.raycast: origin")?;
    let direction = query_vector(given(&values[1])?, "te.physics.raycast: dir")?;
    let reach = optional_number(&values[2], "te.physics.raycast: max_dist")?;
    let mask = optional_integer(&values[3], "te.physics.raycast: mask")?;
    let exclude = excluded(&values[4], "te.physics.raycast: exclude")?;
    let found = physics::raycast(
        &shared()?,
        &mut PyHost,
        origin,
        direction,
        reach,
        mask,
        exclude,
    )
    .map_err(raise)?;
    let Some(hit) = found else {
        return Ok(None);
    };
    let parts = [
        object_or_none(py, hit.node),
        PyVec::owned(py, hit.point)?.into_any(),
        PyVec::owned(py, hit.normal)?.into_any(),
        PyFloat::new(py, hit.distance).into_any(),
    ];
    Ok(Some(PyTuple::new(py, parts)?))
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn overlap<'py>(
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyList>> {
    let names = &["shape", "at", "mask", "exclude"];
    let values = bind(args, kwargs, "te.physics.overlap", names, 2, &[])?;
    let shape = shape_of(given(&values[0])?, "te.physics.overlap: shape")?;
    let at = query_vector(given(&values[1])?, "te.physics.overlap: at")?;
    let mask = optional_integer(&values[2], "te.physics.overlap: mask")?;
    let exclude = excluded(&values[3], "te.physics.overlap: exclude")?;
    let found =
        physics::overlap(&shared()?, &mut PyHost, shape, at, mask, exclude).map_err(raise)?;
    list(args.py(), &found)
}

// ----- GridMap -----

fn surface(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Surface> {
    if let Ok(color) = value.cast::<PyColor>() {
        return Ok(Surface::Color(color.get().0));
    }
    Ok(Surface::Image(image_of(value, what)?))
}

fn optional_surface(value: &convert::Bound_<'_>, what: &str) -> PyResult<Option<Surface>> {
    match value {
        Some(value) if !value.is_none() => surface(value, what).map(Some),
        _ => Ok(None),
    }
}

/// The node of a `GridMap` from the arguments of its constructor, and the name it gets.
#[pyfunction]
fn grid_create(
    class: &str,
    args: &Bound<'_, PyTuple>,
    kwargs: &Bound<'_, PyDict>,
) -> PyResult<NodeRef> {
    let names = &["cells", "walls", "floor", "ceiling"];
    let values = bind(args, Some(kwargs), "GridMap", names, 0, &["name"])?;
    let name = optional_string(&values[4], "GridMap: name")?.unwrap_or_else(|| class.to_string());
    let rows = match &values[0] {
        Some(cells) if !cells.is_none() => convert::items(cells)?,
        _ => Vec::new(),
    };
    let text = rows.iter().all(|row| row.cast::<PyString>().is_ok());
    let mut strings = Vec::new();
    let mut numbers = Vec::new();
    for row in &rows {
        if text {
            strings.push(row.extract::<String>()?);
        } else {
            numbers.push(list_of(&Some(row.clone()), "GridMap: cells", integer)?);
        }
    }
    let cells = if text {
        Cells::Text(&strings)
    } else {
        Cells::Numbers(&numbers)
    };
    let walls = list_of(&values[1], "GridMap: walls", surface)?;
    let floor = optional_surface(&values[2], "GridMap: floor")?;
    let ceiling = optional_surface(&values[3], "GridMap: ceiling")?;
    let handle = mesh::create_grid_map(
        &shared()?,
        class,
        Some(&name),
        cells,
        &walls,
        floor,
        ceiling,
    )
    .map_err(raise)?;
    Ok(NodeRef::new(handle))
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn grid_get(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<i64> {
    let values = bind(args, kwargs, "GridMap.get", &["x", "z"], 2, &[])?;
    let x = integer(given(&values[0])?, "GridMap.get: x")?;
    let z = integer(given(&values[1])?, "GridMap.get: z")?;
    mesh::grid_get(&shared()?, id(node)?, x, z).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn grid_set(
    node: Node<'_, '_>,
    args: &Bound<'_, PyTuple>,
    kwargs: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let values = bind(args, kwargs, "GridMap.set", &["x", "z", "value"], 3, &[])?;
    let x = integer(given(&values[0])?, "GridMap.set: x")?;
    let z = integer(given(&values[1])?, "GridMap.set: z")?;
    let value = integer(given(&values[2])?, "GridMap.set: value")?;
    mesh::grid_set(&shared()?, id(node)?, x, z, value).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (node, *args, **kwargs))]
fn grid_slide<'py>(
    node: Node<'_, 'py>,
    args: &Bound<'py, PyTuple>,
    kwargs: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyVec>> {
    let names = &["from", "move", "radius"];
    let values = bind(args, kwargs, "GridMap.slide", names, 3, &[])?;
    let from = convert::vec3(given(&values[0])?, "GridMap.slide: from")?;
    let movement = convert::vec3(given(&values[1])?, "GridMap.slide: move")?;
    let radius = number(given(&values[2])?, "GridMap.slide: radius")?;
    let end = mesh::grid_slide(&shared()?, id(node)?, from, movement, radius).map_err(raise)?;
    PyVec::owned(args.py(), Vector::V3(end))
}

// ----- Widgets -----

fn ui_property(name: &str) -> PyResult<ui::Property> {
    ui::Property::from_name(name).ok_or_else(|| type_error(format!("there is no property {name}")))
}

fn text_item(item: &Bound<'_, PyAny>, what: &str) -> PyResult<String> {
    string(item, what)
}

fn texts(value: &Bound<'_, PyAny>, what: &str) -> PyResult<Vec<String>> {
    let parts = convert::sequence(value)?
        .ok_or_else(|| type_error(format!("{what} must be a list of str")))?;
    parts.iter().map(|part| text_item(part, what)).collect()
}

/// The items of a menu or a list: labels, or `(label, hint)` for a menu.
fn entries(value: &Bound<'_, PyAny>) -> PyResult<UiValue> {
    let what = "items: each one";
    let parts = convert::sequence(value)?.ok_or_else(|| type_error("items must be a list"))?;
    let mut labels = Vec::with_capacity(parts.len());
    let mut pairs = Vec::new();
    let mut hinted = false;
    for part in &parts {
        match convert::sequence(part)? {
            Some(pair) => {
                let [label, hint] = &pair[..] else {
                    return Err(type_error("items: a pair is (label, hint)"));
                };
                hinted = true;
                let label = text_item(label, what)?;
                pairs.push((label.clone(), text_item(hint, what)?));
                labels.push(label);
            }
            None => {
                let label = text_item(part, what)?;
                pairs.push((label.clone(), String::new()));
                labels.push(label);
            }
        }
    }
    Ok(if hinted {
        UiValue::Pairs(pairs)
    } else {
        UiValue::Strs(labels)
    })
}

/// A value of the script as the property takes it.
fn ui_value(value: &Bound<'_, PyAny>, property: ui::Property) -> PyResult<UiValue> {
    use ui::Property as P;
    let name = property.name();
    if value.is_none() {
        return Ok(UiValue::None);
    }
    match property {
        P::Items => return entries(value),
        P::Rows => {
            let rows =
                convert::sequence(value)?.ok_or_else(|| type_error("rows must be a list"))?;
            let out: PyResult<Vec<_>> = rows
                .iter()
                .map(|row| texts(row, "rows: each row"))
                .collect();
            return Ok(UiValue::Rows(out?));
        }
        P::Columns => {
            if convert::sequence(value)?.is_some() {
                return texts(value, name).map(UiValue::Strs);
            }
        }
        P::Padding | P::Margin => {
            if let Some(parts) = convert::sequence(value)? {
                let sides: PyResult<Vec<_>> =
                    parts.iter().map(|part| integer(part, name)).collect();
                return Ok(UiValue::Ints(sides?));
            }
        }
        _ => {}
    }
    Ok(if convert::is_exact_bool(value) {
        UiValue::Bool(value.is_truthy()?)
    } else if value.cast::<PyInt>().is_ok() {
        UiValue::Int(integer(value, name)?)
    } else if let Ok(f) = value.cast::<PyFloat>() {
        UiValue::Float(f.value())
    } else if let Ok(color) = value.cast::<PyColor>() {
        UiValue::Color(color.get().0)
    } else if let Ok(text) = value.cast::<PyString>() {
        UiValue::Str(text.to_string_lossy().into_owned())
    } else {
        UiValue::Int(integer(value, name)?)
    })
}

/// A value of a property as the script sees it. Lists and tuples are new each time.
#[pyfunction]
fn ui_get<'py>(py: Python<'py>, node: Node<'_, 'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    let value = ui::get(&shared()?, id(node)?, ui_property(name)?).map_err(raise)?;
    Ok(match value {
        UiValue::None => py.None().into_bound(py),
        UiValue::Bool(b) => PyBool::new(py, b).to_owned().into_any(),
        UiValue::Int(i) => PyInt::new(py, i).into_any(),
        UiValue::Float(f) => PyFloat::new(py, f).into_any(),
        UiValue::Str(text) => PyString::new(py, &text).into_any(),
        UiValue::Color(color) => color_object(py, color)?,
        UiValue::Ints(sides) => PyTuple::new(py, sides)?.into_any(),
        UiValue::Strs(texts) => PyList::new(py, texts)?.into_any(),
        UiValue::Pairs(pairs) => PyList::new(py, pairs)?.into_any(),
        UiValue::Rows(rows) => PyList::new(py, rows)?.into_any(),
    })
}

#[pyfunction]
fn ui_set(node: Node<'_, '_>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let property = ui_property(name)?;
    let value = ui_value(value, property)?;
    ui::set(&shared()?, id(node)?, property, value).map_err(raise)
}

fn which_callback(name: &str) -> PyResult<Callback> {
    Callback::from_name(name).ok_or_else(|| type_error(format!("there is no callback {name}")))
}

/// The callbacks that the class of a widget calls.
#[pyfunction]
fn widget_callbacks(node: Node<'_, '_>) -> PyResult<Vec<&'static str>> {
    let class = ui::class(&shared()?, id(node)?);
    Ok(Callback::ALL
        .into_iter()
        .filter(|which| class.is_some_and(|class| which.belongs(class)))
        .map(Callback::name)
        .collect())
}

#[pyfunction]
fn get_callback<'py>(
    py: Python<'py>,
    node: Node<'_, 'py>,
    name: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let which = which_callback(name)?;
    let function = ui::callback(&shared()?, &mut PyHost, id(node)?, which).map_err(raise)?;
    Ok(object_or_none(py, function))
}

#[pyfunction]
fn set_callback(
    node: Node<'_, '_>,
    object: &Bound<'_, PyAny>,
    name: &str,
    function: Option<Bound<'_, PyAny>>,
) -> PyResult<()> {
    let which = which_callback(name)?;
    let function = convert::callback(&function, which.name())?;
    ui::set_callback(
        &shared()?,
        &mut PyHost,
        (id(node)?, &obj(object)),
        which,
        function,
    )
    .map_err(raise)
}

#[pyfunction]
fn add_tab(
    py: Python<'_>,
    tabs: Node<'_, '_>,
    tabs_object: &Bound<'_, PyAny>,
    title: &str,
    page: Node<'_, '_>,
    page_object: &Bound<'_, PyAny>,
) -> PyResult<()> {
    let (tabs_object, page_object) = (obj(tabs_object), obj(page_object));
    ui::add_tab(
        &shared()?,
        &mut PyHost,
        (id(tabs)?, &tabs_object),
        title,
        (id(page)?, &page_object),
    )
    .map_err(|e| host::engine_error(py, e))
}

#[pyfunction]
fn view_image<'py>(py: Python<'py>, node: Node<'_, 'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
    ui::image(&shared()?, id(node)?)
        .map_err(raise)?
        .map(|image| new_image(py, image))
        .transpose()
}

#[pyfunction]
fn set_view_image(node: Node<'_, '_>, value: Option<Bound<'_, PyAny>>) -> PyResult<()> {
    let picture = optional_image(&value, "ImageView.image")?;
    ui::set_image(&shared()?, id(node)?, picture).map_err(raise)
}

#[pyfunction]
fn theme() -> PyResult<&'static str> {
    Ok(ui::theme(&shared()?))
}

#[pyfunction]
fn set_theme(value: &Bound<'_, PyAny>) -> PyResult<()> {
    let name = string(value, "te.ui.theme")?;
    ui::set_theme(&shared()?, &name).map_err(raise)
}

#[pyfunction]
fn auto_focus() -> PyResult<bool> {
    Ok(ui::auto_focus(&shared()?))
}

#[pyfunction]
fn set_auto_focus(value: &Bound<'_, PyAny>) -> PyResult<()> {
    ui::set_auto_focus(&shared()?, value.is_truthy()?);
    Ok(())
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn shortcut(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.ui.shortcut", &["keys", "fn"], 2, &[])?;
    let keys = string(given(&values[0])?, "te.ui.shortcut: keys")?;
    let function = convert::function(given(&values[1])?, "te.ui.shortcut: fn")?;
    ui::shortcut(&shared()?, &keys, function).map_err(raise)
}

#[pyfunction]
#[pyo3(signature = (*args, **kwargs))]
fn remove_shortcut(args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
    let values = bind(args, kwargs, "te.ui.remove_shortcut", &["keys"], 1, &[])?;
    let keys = string(given(&values[0])?, "te.ui.remove_shortcut: keys")?;
    ui::remove_shortcut(&shared()?, &keys).map_err(raise)
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<NodeRef>()?;
    m.add_class::<Shape>()?;
    macro_rules! add {
        ($($f:ident),*) => {
            $(m.add_function(wrap_pyfunction!($f, m)?)?;)*
        };
    }
    add!(
        node_create,
        node_name,
        node_set_name,
        node_add,
        node_remove,
        node_find,
        node_descendants,
        node_queue_free,
        node_add_to_group,
        get_group,
        node_parent,
        node_children,
        node_flag,
        node_set_flag,
        node_assigned,
        node_z,
        node_set_z,
        view,
        assign,
        get2d,
        set2d,
        get3d,
        set3d,
        quaternion,
        set_quaternion,
        look_at,
        direction,
        basis,
        screen_to_ray,
        renderer,
        set_renderer,
        mesh_get,
        mesh_set,
        material_get,
        material_set,
        texture_get,
        texture_set,
        sky_get,
        sky_set,
        fog_get,
        fog_set,
        sprite_image,
        set_sprite_image,
        check_animations,
        set_animations,
        play_animation,
        pixel_font,
        set_pixel_font,
        has_tileset,
        set_tileset,
        set_tile,
        get_tile,
        solid_ids,
        set_solid_ids,
        follow,
        shake,
        color_ramp,
        set_color_ramp,
        burst,
        has_sound,
        set_sound,
        node_do,
        shape,
        has_shape,
        set_shape,
        body_get,
        body_set,
        raycast,
        overlap,
        grid_create,
        grid_get,
        grid_set,
        grid_slide,
        ui_get,
        ui_set,
        widget_callbacks,
        get_callback,
        set_callback,
        add_tab,
        view_image,
        set_view_image,
        theme,
        set_theme,
        auto_focus,
        set_auto_focus,
        shortcut,
        remove_shortcut
    );
    Ok(())
}
