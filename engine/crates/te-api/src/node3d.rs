//! The 3D nodes (`docs/API.md` §8): `Node3D`, `Camera3D`, `MeshInstance`, the lights, `Billboard` and
//! `Environment`.
//!
//! `position`, `rotation`, `scale` and `global_position` are the vector properties of
//! [`crate::node`], and so are `direction` of a light and `size` of a billboard
//! ([`vector_field`] says which a node has). Numbers, booleans and colors go through [`get`] and
//! [`set`], and the rest have functions of their own.

use std::collections::HashMap;
use std::rc::Rc;

use glam::{DMat4, DQuat, DVec2, DVec3};
use te_3d::Viewport;
use te_gfx::Rgba;
use te_scene::{
    AmbientLight, Camera3D, DirectionalLight, Node3D, NodeKind, Place, PointLight, SpotLight,
    Transform3, Tree,
};

use crate::engine::{Engine, Setup, Shared};
use crate::error::{ApiError, ApiResult};
use crate::image::Image;
use crate::math::{Field, Ray, Vector, mat};
use crate::mesh::{Material, Mesh};
use crate::node::{self, NodeHandle, NodeId};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Node3D", Group::Base),
    ("Node3D.position", Group::Base),
    ("Node3D.rotation", Group::Base),
    ("Node3D.quaternion", Group::Base),
    ("Node3D.scale", Group::Base),
    ("Node3D.global_position", Group::Base),
    ("Node3D.look_at", Group::Base),
    ("Node3D.forward", Group::Base),
    ("Node3D.right", Group::Base),
    ("Node3D.up", Group::Base),
    ("Node3D.basis", Group::Base),
    ("te.Camera3D", Group::Base),
    ("Camera3D.fov", Group::Base),
    ("Camera3D.near", Group::Base),
    ("Camera3D.far", Group::Base),
    ("Camera3D.current", Group::Base),
    ("Camera3D.orthographic", Group::Base),
    ("Camera3D.size", Group::Base),
    ("Camera3D.screen_to_ray", Group::Base),
    ("Camera3D.renderer", Group::Base),
    ("te.MeshInstance", Group::Base),
    ("MeshInstance.mesh", Group::Base),
    ("MeshInstance.material", Group::Base),
    ("MeshInstance.cast_shadow", Group::Base),
    ("te.DirectionalLight", Group::Base),
    ("DirectionalLight.color", Group::Base),
    ("DirectionalLight.energy", Group::Base),
    ("DirectionalLight.direction", Group::Base),
    ("te.PointLight", Group::Base),
    ("PointLight.color", Group::Base),
    ("PointLight.energy", Group::Base),
    ("PointLight.range", Group::Base),
    ("te.SpotLight", Group::Base),
    ("SpotLight.color", Group::Base),
    ("SpotLight.energy", Group::Base),
    ("SpotLight.range", Group::Base),
    ("SpotLight.angle", Group::Base),
    ("SpotLight.direction", Group::Base),
    ("te.AmbientLight", Group::Base),
    ("AmbientLight.color", Group::Base),
    ("AmbientLight.energy", Group::Base),
    ("te.Billboard", Group::Base),
    ("Billboard.size", Group::Base),
    ("Billboard.texture", Group::Base),
    ("Billboard.tint", Group::Base),
    ("Billboard.upright", Group::Base),
    ("te.Environment", Group::Base),
    ("Environment.sky", Group::Base),
    ("Environment.fog", Group::Base),
    ("Environment.ambient", Group::Base),
];

/// Largest number a property keeps; the renderer works in single precision.
const LARGEST: f64 = 1.0e12;

/// The classes of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind3D {
    /// `Node3D`.
    Node3D,
    /// `Camera3D`.
    Camera3D,
    /// `MeshInstance`.
    MeshInstance,
    /// `DirectionalLight`.
    DirectionalLight,
    /// `PointLight`.
    PointLight,
    /// `SpotLight`.
    SpotLight,
    /// `AmbientLight`.
    AmbientLight,
    /// `Billboard`.
    Billboard,
    /// `Environment`.
    Environment,
}

impl Kind3D {
    /// All of them.
    pub const ALL: [Kind3D; 9] = [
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

    /// The name of the class.
    pub fn name(self) -> &'static str {
        match self {
            Kind3D::Node3D => "Node3D",
            Kind3D::Camera3D => "Camera3D",
            Kind3D::MeshInstance => "MeshInstance",
            Kind3D::DirectionalLight => "DirectionalLight",
            Kind3D::PointLight => "PointLight",
            Kind3D::SpotLight => "SpotLight",
            Kind3D::AmbientLight => "AmbientLight",
            Kind3D::Billboard => "Billboard",
            Kind3D::Environment => "Environment",
        }
    }
}

/// The node of a `MeshInstance`.
#[derive(Debug)]
pub(crate) struct MeshNode {
    pub mesh: Option<Mesh>,
    pub material: Option<Material>,
    cast_shadow: bool,
}

/// The node of a `Billboard`.
#[derive(Debug)]
pub(crate) struct BillboardNode {
    pub size: DVec2,
    pub texture: Option<Image>,
    pub tint: Rgba,
    pub upright: bool,
}

/// `Environment.sky`.
#[derive(Debug, Clone, Default)]
pub enum SkyValue {
    /// `None`: black.
    #[default]
    None,
    /// One color.
    Color(Rgba),
    /// `(top, horizon, bottom)`.
    Gradient {
        /// Straight up.
        top: Rgba,
        /// Level with the eyes.
        horizon: Rgba,
        /// Straight down.
        bottom: Rgba,
    },
    /// Six images around the scene: +X, -X, +Y, -Y, +Z, -Z.
    Images(Box<[Image; 6]>),
}

/// `Environment.fog`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogSettings {
    /// `color`.
    pub color: Rgba,
    /// `start`: the distance from the camera where it begins.
    pub start: f64,
    /// `end`: the distance where only the fog is left.
    pub end: f64,
    /// `density`: above 0 the fog thickens at this rate instead of up to `end`.
    pub density: f64,
}

impl Default for FogSettings {
    fn default() -> Self {
        FogSettings {
            color: Rgba::rgb(128, 128, 128),
            start: 0.0,
            end: 100.0,
            density: 0.0,
        }
    }
}

/// A value of the dict given as fog.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FogValue {
    /// `start`, `end` or `density`.
    Number(f64),
    /// `color`.
    Color(Rgba),
}

/// The node of an `Environment`.
#[derive(Debug)]
pub(crate) struct EnvironmentNode {
    pub sky: SkyValue,
    pub fog: Option<FogSettings>,
    pub ambient: Rgba,
}

macro_rules! kind {
    ($type:ty, $name:literal, $place:expr) => {
        impl NodeKind for $type {
            fn type_name(&self) -> &'static str {
                $name
            }

            fn place(&self) -> Place {
                $place
            }
        }
    };
}

kind!(MeshNode, "MeshInstance", Place::D3(Transform3::default()));
kind!(BillboardNode, "Billboard", Place::D3(Transform3::default()));
kind!(EnvironmentNode, "Environment", Place::None);

/// `Camera3D.renderer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RendererKind {
    #[default]
    Raster,
    Raycaster,
}

/// What a camera has besides what the tree keeps of it.
#[derive(Debug, Clone, Copy, Default)]
struct CameraExtra {
    renderer: RendererKind,
    /// When it was last given `current = True`, if it has it.
    current: Option<u64>,
}

/// The 3D nodes of a run.
pub(crate) struct State {
    cameras: HashMap<NodeId, CameraExtra>,
    /// Counts the cameras made current.
    given: u64,
    /// Cameras there may be before those that are gone are forgotten.
    limit: usize,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {
            cameras: HashMap::new(),
            given: 0,
            limit: 64,
        }
    }

    pub(crate) fn renderer(&self, camera: NodeId) -> RendererKind {
        self.cameras
            .get(&camera)
            .map_or_else(RendererKind::default, |c| c.renderer)
    }
}

/// Makes a detached node of this module for a script class called `class`; without a `name`, it is
/// called like its class.
pub fn create(shared: &Shared, kind: Kind3D, class: &str, name: Option<&str>) -> Rc<NodeHandle> {
    let white = Rgba::WHITE;
    let handle = match kind {
        Kind3D::Node3D => node::create(shared, class, name, Node3D),
        Kind3D::Camera3D => node::create(shared, class, name, Camera3D::default()),
        Kind3D::MeshInstance => node::create(
            shared,
            class,
            name,
            MeshNode {
                mesh: None,
                material: None,
                cast_shadow: true,
            },
        ),
        Kind3D::DirectionalLight => node::create(
            shared,
            class,
            name,
            DirectionalLight {
                color: white,
                energy: 1.0,
            },
        ),
        Kind3D::PointLight => node::create(
            shared,
            class,
            name,
            PointLight {
                color: white,
                energy: 1.0,
                range: 10.0,
            },
        ),
        Kind3D::SpotLight => node::create(
            shared,
            class,
            name,
            SpotLight {
                color: white,
                energy: 1.0,
                range: 10.0,
                angle: std::f64::consts::FRAC_PI_6,
            },
        ),
        Kind3D::AmbientLight => node::create(
            shared,
            class,
            name,
            AmbientLight {
                color: white,
                energy: 1.0,
            },
        ),
        Kind3D::Billboard => node::create(
            shared,
            class,
            name,
            BillboardNode {
                size: DVec2::ONE,
                texture: None,
                tint: white,
                upright: true,
            },
        ),
        Kind3D::Environment => node::create(
            shared,
            class,
            name,
            EnvironmentNode {
                sky: SkyValue::None,
                fog: None,
                ambient: te_3d::Environment::default().ambient,
            },
        ),
    };
    if kind == Kind3D::Camera3D {
        let id = handle.id();
        shared.with(|e| {
            let state = &mut e.node3d;
            if state.cameras.len() >= state.limit {
                let tree = &e.node.tree;
                state.cameras.retain(|&id, _| tree.contains(id));
                state.limit = 64.max(2 * state.cameras.len());
            }
            state.cameras.insert(id, CameraExtra::default());
        });
    }
    handle
}

/// Marks in the tree the camera that draws it: of those given `current = True` that are in the
/// running tree, the last; with none, the tree's first camera is used.
pub(crate) fn choose_camera(e: &mut Engine) {
    let tree = &mut e.node.tree;
    let cameras = &e.node3d.cameras;
    let winner = cameras
        .iter()
        .filter(|&(&id, camera)| camera.current.is_some() && tree.is_inside_tree(id))
        .max_by_key(|(_, camera)| camera.current)
        .map(|(&id, _)| id);
    for &id in cameras.keys() {
        let wanted = Some(id) == winner;
        // Asked before changing: a change makes the physics look at the node again.
        if tree
            .get::<Camera3D>(id)
            .is_some_and(|c| c.current != wanted)
            && let Some(camera) = tree.get_mut::<Camera3D>(id)
        {
            camera.current = wanted;
        }
    }
}

/// A property that is a number, a boolean or a color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Property {
    /// `fov` of a camera, in radians.
    Fov,
    /// `near`.
    Near,
    /// `far`.
    Far,
    /// `current`.
    Current,
    /// `orthographic`.
    Orthographic,
    /// `size` of an orthographic camera (that of a billboard is a vector).
    Size,
    /// `color` of a light.
    Color,
    /// `energy` of a light.
    Energy,
    /// `range` of a point or spot light.
    Range,
    /// `angle` of a spot light.
    Angle,
    /// `upright` of a billboard.
    Upright,
    /// `tint` of a billboard.
    Tint,
    /// `cast_shadow` of a mesh: kept, with no effect yet.
    CastShadow,
    /// `ambient` of an environment.
    Ambient,
}

impl Property {
    /// All of them.
    pub const ALL: [Property; 14] = [
        Property::Fov,
        Property::Near,
        Property::Far,
        Property::Current,
        Property::Orthographic,
        Property::Size,
        Property::Color,
        Property::Energy,
        Property::Range,
        Property::Angle,
        Property::Upright,
        Property::Tint,
        Property::CastShadow,
        Property::Ambient,
    ];

    /// The name of the attribute.
    pub fn name(self) -> &'static str {
        match self {
            Property::Fov => "fov",
            Property::Near => "near",
            Property::Far => "far",
            Property::Current => "current",
            Property::Orthographic => "orthographic",
            Property::Size => "size",
            Property::Color => "color",
            Property::Energy => "energy",
            Property::Range => "range",
            Property::Angle => "angle",
            Property::Upright => "upright",
            Property::Tint => "tint",
            Property::CastShadow => "cast_shadow",
            Property::Ambient => "ambient",
        }
    }

    /// The property of an attribute name.
    pub fn from_name(name: &str) -> Option<Property> {
        Property::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// The value of a [`Property`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PropertyValue {
    /// A float.
    Number(f64),
    /// A boolean.
    Bool(bool),
    /// A color.
    Color(Rgba),
}

fn no_attribute(tree: &Tree, node: NodeId, name: &str) -> ApiError {
    ApiError::type_error(format!("a {} has no {name}", tree.type_name(node)))
}

fn read(tree: &Tree, node: NodeId, property: Property) -> Option<PropertyValue> {
    use Property as P;
    use PropertyValue::{Bool, Color, Number};
    if let Some(c) = tree.get::<Camera3D>(node) {
        return match property {
            P::Fov => Some(Number(c.fov)),
            P::Near => Some(Number(c.near)),
            P::Far => Some(Number(c.far)),
            P::Current => Some(Bool(c.current)),
            P::Orthographic => Some(Bool(c.orthographic)),
            P::Size => Some(Number(c.size)),
            _ => None,
        };
    }
    if let Some(l) = tree.get::<AmbientLight>(node) {
        return match property {
            P::Color => Some(Color(l.color)),
            P::Energy => Some(Number(l.energy)),
            _ => None,
        };
    }
    if let Some(l) = tree.get::<DirectionalLight>(node) {
        return match property {
            P::Color => Some(Color(l.color)),
            P::Energy => Some(Number(l.energy)),
            _ => None,
        };
    }
    if let Some(l) = tree.get::<PointLight>(node) {
        return match property {
            P::Color => Some(Color(l.color)),
            P::Energy => Some(Number(l.energy)),
            P::Range => Some(Number(l.range)),
            _ => None,
        };
    }
    if let Some(l) = tree.get::<SpotLight>(node) {
        return match property {
            P::Color => Some(Color(l.color)),
            P::Energy => Some(Number(l.energy)),
            P::Range => Some(Number(l.range)),
            P::Angle => Some(Number(l.angle)),
            _ => None,
        };
    }
    if let Some(b) = tree.get::<BillboardNode>(node) {
        return match property {
            P::Tint => Some(Color(b.tint)),
            P::Upright => Some(Bool(b.upright)),
            _ => None,
        };
    }
    if let Some(m) = tree.get::<MeshNode>(node) {
        return (property == P::CastShadow).then_some(Bool(m.cast_shadow));
    }
    if let Some(e) = tree.get::<EnvironmentNode>(node) {
        return (property == P::Ambient).then_some(Color(e.ambient));
    }
    None
}

/// Reads a property of a 3D node.
pub fn get(shared: &Shared, node: NodeId, property: Property) -> ApiResult<PropertyValue> {
    shared.with(|e| {
        // What a script reads of `current` is what it set, drawn with or not.
        if property == Property::Current
            && let Some(camera) = e.node3d.cameras.get(&node)
            && e.node.tree.contains(node)
        {
            return Ok(PropertyValue::Bool(camera.current.is_some()));
        }
        read(&e.node.tree, node, property)
            .ok_or_else(|| no_attribute(&e.node.tree, node, property.name()))
    })
}

fn number(property: Property, value: PropertyValue) -> ApiResult<f64> {
    match value {
        PropertyValue::Number(v) if v.is_finite() => Ok(v.clamp(-LARGEST, LARGEST)),
        PropertyValue::Number(_) => Err(ApiError::value(format!(
            "{} must be a finite number",
            property.name()
        ))),
        _ => Err(ApiError::type_error(format!(
            "{} must be a number",
            property.name()
        ))),
    }
}

fn boolean(property: Property, value: PropertyValue) -> ApiResult<bool> {
    match value {
        PropertyValue::Bool(v) => Ok(v),
        _ => Err(ApiError::type_error(format!(
            "{} must be a bool",
            property.name()
        ))),
    }
}

fn color(property: Property, value: PropertyValue) -> ApiResult<Rgba> {
    match value {
        PropertyValue::Color(v) => Ok(v),
        _ => Err(ApiError::type_error(format!(
            "{} must be a color",
            property.name()
        ))),
    }
}

/// Writes a property of a 3D node.
pub fn set(
    shared: &Shared,
    node: NodeId,
    property: Property,
    value: PropertyValue,
) -> ApiResult<()> {
    use Property as P;
    shared.with(|e| {
        let tree = &mut e.node.tree;
        // Whether this node has the property comes before whether the value suits it.
        if read(tree, node, property).is_none() {
            return Err(no_attribute(tree, node, property.name()));
        }
        if let Some(c) = tree.get_mut::<Camera3D>(node) {
            match property {
                P::Fov => c.fov = number(property, value)?,
                P::Near => c.near = number(property, value)?,
                P::Far => c.far = number(property, value)?,
                P::Orthographic => c.orthographic = boolean(property, value)?,
                P::Size => c.size = number(property, value)?,
                P::Current => {
                    let on = boolean(property, value)?;
                    let state = &mut e.node3d;
                    state.given += 1;
                    let given = state.given;
                    state.cameras.entry(node).or_default().current = on.then_some(given);
                    choose_camera(e);
                }
                _ => {}
            }
        } else if let Some(l) = tree.get_mut::<AmbientLight>(node) {
            match property {
                P::Color => l.color = color(property, value)?,
                _ => l.energy = number(property, value)?,
            }
        } else if let Some(l) = tree.get_mut::<DirectionalLight>(node) {
            match property {
                P::Color => l.color = color(property, value)?,
                _ => l.energy = number(property, value)?,
            }
        } else if let Some(l) = tree.get_mut::<PointLight>(node) {
            match property {
                P::Color => l.color = color(property, value)?,
                P::Range => l.range = number(property, value)?.max(0.0),
                _ => l.energy = number(property, value)?,
            }
        } else if let Some(l) = tree.get_mut::<SpotLight>(node) {
            match property {
                P::Color => l.color = color(property, value)?,
                P::Range => l.range = number(property, value)?.max(0.0),
                P::Angle => l.angle = number(property, value)?,
                _ => l.energy = number(property, value)?,
            }
        } else if let Some(b) = tree.get_mut::<BillboardNode>(node) {
            match property {
                P::Tint => b.tint = color(property, value)?,
                _ => b.upright = boolean(property, value)?,
            }
        } else if let Some(m) = tree.get_mut::<MeshNode>(node) {
            m.cast_shadow = boolean(property, value)?;
        } else if let Some(environment) = tree.get_mut::<EnvironmentNode>(node) {
            environment.ambient = color(property, value)?;
        }
        Ok(())
    })
}

/// The vector property that `name` is on this node, if it is one: a binding reads and writes it with
/// [`crate::node::vector`] and [`crate::node::set_vector`], or views it.
pub fn vector_field(shared: &Shared, node: NodeId, name: &str) -> Option<Field> {
    shared.with(|e| {
        let tree = &e.node.tree;
        let spatial = matches!(tree.place(node), Place::D3(_));
        match name {
            "position" if spatial => Some(Field::Position),
            "global_position" if spatial => Some(Field::GlobalPosition),
            "scale" if spatial => Some(Field::Scale),
            "rotation" if spatial => Some(Field::Rotation),
            "direction" => direction(tree, node).map(|_| Field::Direction),
            "size" => billboard_size(tree, node).map(|_| Field::Size),
            _ => None,
        }
    })
}

/// `direction` of a directional or spot light: its forward as turned by its rotation, in the
/// parent's space.
pub(crate) fn direction(tree: &Tree, node: NodeId) -> Option<DVec3> {
    let shines =
        tree.get::<DirectionalLight>(node).is_some() || tree.get::<SpotLight>(node).is_some();
    let transform = tree.transform3(node)?;
    shines.then(|| transform.quaternion() * DVec3::NEG_Z)
}

/// `size` of a billboard, in world units.
pub(crate) fn billboard_size(tree: &Tree, node: NodeId) -> Option<DVec2> {
    tree.get::<BillboardNode>(node).map(|b| b.size)
}

/// Writes `direction` or `size`.
pub(crate) fn set_extra_vector(
    tree: &mut Tree,
    node: NodeId,
    field: Field,
    value: Vector,
) -> ApiResult<()> {
    let wanted = match field {
        Field::Direction if direction(tree, node).is_some() => "vec3",
        Field::Size if billboard_size(tree, node).is_some() => "vec2",
        _ => return Err(no_attribute(tree, node, field.name())),
    };
    match (field, value) {
        (Field::Direction, Vector::V3(v)) => {
            // Brought near 1 first: the length of huge numbers is not one.
            let largest = v.abs().max_element();
            let towards = (v.is_finite() && largest > 0.0)
                .then(|| (v / largest).try_normalize())
                .flatten()
                .ok_or_else(|| {
                    ApiError::value("direction must be a finite vector that is not zero")
                })?;
            if let Some(t) = tree.transform3_mut(node) {
                let level = towards.x.hypot(towards.z);
                // Straight up or down: the turn around Y stays.
                let yaw = if level < 1.0e-9 {
                    t.rotation().y
                } else {
                    libm::atan2(-towards.x, -towards.z)
                };
                t.set_rotation(DVec3::new(libm::atan2(towards.y, level), yaw, 0.0));
            }
            Ok(())
        }
        (Field::Size, Vector::V2(v)) => {
            if !v.is_finite() {
                return Err(ApiError::value("size must be finite numbers"));
            }
            if let Some(b) = tree.get_mut::<BillboardNode>(node) {
                b.size = v.clamp(DVec2::ZERO, DVec2::splat(LARGEST));
            }
            Ok(())
        }
        _ => Err(ApiError::type_error(format!(
            "{} must be a {wanted}, not a {}",
            field.name(),
            value.type_name()
        ))),
    }
}

fn transform<'a>(tree: &'a Tree, node: NodeId, name: &str) -> ApiResult<&'a Transform3> {
    tree.transform3(node)
        .ok_or_else(|| no_attribute(tree, node, name))
}

/// `.quaternion`.
pub fn quaternion(shared: &Shared, node: NodeId) -> ApiResult<DQuat> {
    shared.with(|e| Ok(transform(&e.node.tree, node, "quaternion")?.quaternion()))
}

/// `.quaternion = q`: it is brought to length 1, and a zero one turns nothing. The last of
/// `rotation` and `quaternion` written wins.
pub fn set_quaternion(shared: &Shared, node: NodeId, q: DQuat) -> ApiResult<()> {
    if !q.is_finite() {
        return Err(ApiError::value("quaternion must be finite numbers"));
    }
    shared.with(|e| {
        let tree = &mut e.node.tree;
        transform(tree, node, "quaternion")?;
        if let Some(t) = tree.transform3_mut(node) {
            t.set_quaternion(q);
        }
        Ok(())
    })
}

/// `.look_at(target)`: turns the node so that its forward points at a point of the world, keeping it
/// level. A target where the node is, or that is not a number, turns nothing.
pub fn look_at(shared: &Shared, node: NodeId, target: DVec3) -> ApiResult<()> {
    shared.with(|e| {
        transform(&e.node.tree, node, "look_at")?;
        e.node.tree.look_at(node, target);
        Ok(())
    })
}

fn turned(shared: &Shared, node: NodeId, name: &str, axis: DVec3) -> ApiResult<DVec3> {
    shared.with(|e| Ok(transform(&e.node.tree, node, name)?.quaternion() * axis))
}

/// `.forward()`: -Z turned by the rotation, in the parent's space.
pub fn forward(shared: &Shared, node: NodeId) -> ApiResult<DVec3> {
    turned(shared, node, "forward", DVec3::NEG_Z)
}

/// `.right()`.
pub fn right(shared: &Shared, node: NodeId) -> ApiResult<DVec3> {
    turned(shared, node, "right", DVec3::X)
}

/// `.up()`.
pub fn up(shared: &Shared, node: NodeId) -> ApiResult<DVec3> {
    turned(shared, node, "up", DVec3::Y)
}

/// `.basis()`: the rotation as a `mat4`.
pub fn basis(shared: &Shared, node: NodeId) -> ApiResult<DMat4> {
    shared.with(|e| {
        let q = transform(&e.node.tree, node, "basis")?.quaternion();
        Ok(mat::rotation(q))
    })
}

/// `Camera3D.screen_to_ray(x, y)`: the ray through a point of the screen, in pixels.
pub fn screen_to_ray(shared: &Shared, node: NodeId, x: f64, y: f64) -> ApiResult<Ray> {
    let function = "Camera3D.screen_to_ray";
    if !(x.is_finite() && y.is_finite()) {
        return Err(ApiError::value(format!(
            "{function}: the point is not finite numbers"
        )));
    }
    shared.with(|e| {
        let tree = &e.node.tree;
        let camera = te_scene::view_camera(tree, node)
            .ok_or_else(|| no_attribute(tree, node, "screen_to_ray"))?;
        let screen = &e.screen.screen;
        let viewport = Viewport::new(screen.width(), screen.height(), screen.pixel_aspect());
        let ray = camera.screen_to_ray(x as f32, y as f32, viewport);
        // The position in full precision, and what the lens adds to it.
        let origin = tree.global_position3(node) + (ray.origin - camera.position).as_dvec3();
        let direction = ray.direction.as_dvec3();
        if !(origin.is_finite() && direction.is_finite()) {
            return Err(ApiError::value(format!(
                "{function}: the camera has no usable place or lens"
            )));
        }
        Ray::new(origin, direction)
    })
}

/// `Camera3D.renderer`.
pub fn renderer(shared: &Shared, node: NodeId) -> ApiResult<&'static str> {
    shared.with(|e| {
        if e.node.tree.get::<Camera3D>(node).is_none() {
            return Err(no_attribute(&e.node.tree, node, "renderer"));
        }
        Ok(match e.node3d.renderer(node) {
            RendererKind::Raster => "raster",
            RendererKind::Raycaster => "raycaster",
        })
    })
}

/// `Camera3D.renderer = name`: `"raster"` or `"raycaster"` (`"voxel"` and `"gpu"` do not exist yet).
pub fn set_renderer(shared: &Shared, node: NodeId, name: &str) -> ApiResult<()> {
    let kind = match name {
        "raster" => RendererKind::Raster,
        "raycaster" => RendererKind::Raycaster,
        "voxel" | "gpu" => {
            return Err(ApiError::not_implemented(&format!("the {name:?} renderer")));
        }
        _ => {
            return Err(ApiError::value(format!(
                "renderer must be \"raster\" or \"raycaster\", not {name:?}"
            )));
        }
    };
    shared.with(|e| {
        if e.node.tree.get::<Camera3D>(node).is_none() {
            return Err(no_attribute(&e.node.tree, node, "renderer"));
        }
        e.node3d.cameras.entry(node).or_default().renderer = kind;
        Ok(())
    })
}

/// Reads something of a node of kind `K`.
fn of<K: NodeKind, R>(
    shared: &Shared,
    node: NodeId,
    name: &str,
    f: impl FnOnce(&K) -> R,
) -> ApiResult<R> {
    shared.with(|e| {
        let tree = &e.node.tree;
        let kind = tree.get::<K>(node);
        kind.map(f).ok_or_else(|| no_attribute(tree, node, name))
    })
}

/// Changes something of a node of kind `K`.
fn change<K: NodeKind, R>(
    shared: &Shared,
    node: NodeId,
    name: &str,
    f: impl FnOnce(&mut K) -> R,
) -> ApiResult<R> {
    shared.with(|e| {
        let tree = &mut e.node.tree;
        if tree.get::<K>(node).is_none() {
            return Err(no_attribute(tree, node, name));
        }
        let kind = tree.get_mut::<K>(node);
        kind.map(f)
            .ok_or_else(|| ApiError::runtime(format!("{name}: the node is gone")))
    })
}

/// `MeshInstance.mesh`.
pub fn mesh(shared: &Shared, node: NodeId) -> ApiResult<Option<Mesh>> {
    of(shared, node, "mesh", |m: &MeshNode| m.mesh.clone())
}

/// `MeshInstance.mesh = m`.
pub fn set_mesh(shared: &Shared, node: NodeId, mesh: Option<Mesh>) -> ApiResult<()> {
    change(shared, node, "mesh", |m: &mut MeshNode| m.mesh = mesh)
}

/// `MeshInstance.material`; `None` leaves the mesh with its own.
pub fn material(shared: &Shared, node: NodeId) -> ApiResult<Option<Material>> {
    of(shared, node, "material", |m: &MeshNode| m.material.clone())
}

/// `MeshInstance.material = m`.
pub fn set_material(shared: &Shared, node: NodeId, material: Option<Material>) -> ApiResult<()> {
    change(shared, node, "material", |m: &mut MeshNode| {
        m.material = material;
    })
}

/// `Billboard.texture`.
pub fn texture(shared: &Shared, node: NodeId) -> ApiResult<Option<Image>> {
    of(shared, node, "texture", |b: &BillboardNode| {
        b.texture.clone()
    })
}

/// `Billboard.texture = image`; without one it is a plain square of its tint.
pub fn set_texture(shared: &Shared, node: NodeId, texture: Option<Image>) -> ApiResult<()> {
    change(shared, node, "texture", |b: &mut BillboardNode| {
        b.texture = texture;
    })
}

/// `Environment.sky`.
pub fn sky(shared: &Shared, node: NodeId) -> ApiResult<SkyValue> {
    of(shared, node, "sky", |e: &EnvironmentNode| e.sky.clone())
}

/// `Environment.sky = ...`.
pub fn set_sky(shared: &Shared, node: NodeId, sky: SkyValue) -> ApiResult<()> {
    change(shared, node, "sky", |e: &mut EnvironmentNode| e.sky = sky)
}

/// `Environment.fog`.
pub fn fog(shared: &Shared, node: NodeId) -> ApiResult<Option<FogSettings>> {
    of(shared, node, "fog", |e: &EnvironmentNode| e.fog)
}

/// Reads the dict given as fog: `color`, `start`, `end` or `density`.
pub fn fog_from(entries: &[(&str, FogValue)]) -> ApiResult<FogSettings> {
    let mut fog = FogSettings::default();
    for &(key, value) in entries {
        let distance = || match value {
            FogValue::Number(v) if v.is_finite() => Ok(v.clamp(0.0, LARGEST)),
            FogValue::Number(_) => Err(ApiError::value(format!(
                "fog: {key} must be a finite number"
            ))),
            FogValue::Color(_) => Err(ApiError::type_error(format!("fog: {key} must be a number"))),
        };
        match key {
            "color" => match value {
                FogValue::Color(c) => fog.color = c,
                FogValue::Number(_) => {
                    return Err(ApiError::type_error("fog: color must be a color"));
                }
            },
            "start" => fog.start = distance()?,
            "end" => fog.end = distance()?,
            "density" => fog.density = distance()?,
            _ => {
                return Err(ApiError::value(format!(
                    "fog has \"color\", \"start\", \"end\" and \"density\", not {key:?}"
                )));
            }
        }
    }
    Ok(fog)
}

/// `Environment.fog = ...`; `None` removes it.
pub fn set_fog(shared: &Shared, node: NodeId, fog: Option<FogSettings>) -> ApiResult<()> {
    change(shared, node, "fog", |e: &mut EnvironmentNode| e.fog = fog)
}
