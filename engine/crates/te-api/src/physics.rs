//! Collisions (`docs/API.md` §8): `Area`, `Area3D`, `Body`, `Body3D`, the shapes and the queries, over
//! `te_scene::Space`. The loop moves the dynamic bodies and notices who is in the areas
//! ([`step`]); `velocity` is a vector property of [`crate::node`].

use std::collections::HashMap;
use std::rc::Rc;

use glam::{DVec2, DVec3};
use te_scene::{Area, Body, BodyKind, NodeHit, Shape, Space, Tree};

use crate::engine::{Setup, Shared};
use crate::error::{ApiError, ApiResult};
use crate::host::{Obj, ScriptHost};
use crate::math::{Field, Vector};
use crate::node::{self, NodeHandle, NodeId};
use crate::node2d::no_attribute;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Area", Group::Scene2d),
    ("te.Area3D", Group::Scene2d),
    ("Area.shape", Group::Scene2d),
    ("Area.layer", Group::Scene2d),
    ("Area.mask", Group::Scene2d),
    ("Area.body_entered", Group::Scene2d),
    ("Area.body_exited", Group::Scene2d),
    ("te.Body", Group::Scene2d),
    ("te.Body3D", Group::Scene2d),
    ("Body.shape", Group::Scene2d),
    ("Body.kind", Group::Scene2d),
    ("Body.layer", Group::Scene2d),
    ("Body.mask", Group::Scene2d),
    ("Body.velocity", Group::Scene2d),
    ("Body.move_and_slide", Group::Scene2d),
    ("Body.on_floor", Group::Scene2d),
    ("Body.on_wall", Group::Scene2d),
    ("Body.on_ceiling", Group::Scene2d),
    ("te.shapes.Rect", Group::Scene2d),
    ("te.shapes.Circle", Group::Scene2d),
    ("te.shapes.Box", Group::Scene2d),
    ("te.shapes.Sphere", Group::Scene2d),
    ("te.shapes.Capsule", Group::Scene2d),
    ("te.physics.raycast", Group::Scene2d),
    ("te.physics.overlap", Group::Scene2d),
    ("Hit.node", Group::Scene2d),
    ("Hit.point", Group::Scene2d),
    ("Hit.normal", Group::Scene2d),
    ("Hit.distance", Group::Scene2d),
];

/// Largest side or radius of a shape, in pixels or world units.
const LARGEST_SHAPE: f64 = 1.0e6;
/// Largest speed, per second, on each axis.
const FASTEST: f64 = 1.0e9;

/// The physics of a run.
pub(crate) struct State {
    space: Space,
    /// The shapes as they were given.
    shapes: HashMap<NodeId, ShapeValue>,
    /// Shapes there may be before those of nodes that are gone are forgotten.
    limit: usize,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State {
            space: Space::default(),
            shapes: HashMap::new(),
            limit: 64,
        }
    }
}

/// One step: the signals it causes are delivered by the caller.
pub(crate) fn step(shared: &Shared, dt: f64) {
    shared.with(|e| e.physics.space.step(&mut e.node.tree, dt));
}

/// A `te.shapes` value. Shapes are centered on their node and are not turned or scaled with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShapeValue {
    /// `Rect(w, h)`, in 2D.
    Rect(f64, f64),
    /// `Circle(r)`, in 2D.
    Circle(f64),
    /// `Box(vec3)`, the full size, in 3D.
    Box(DVec3),
    /// `Sphere(r)`, in 3D.
    Sphere(f64),
    /// `Capsule(r, h)`, standing along Y, `h` tall from end to end, in 2D or 3D.
    Capsule(f64, f64),
}

fn side(function: &str, value: f64) -> ApiResult<f64> {
    if value.is_finite() && (0.0..=LARGEST_SHAPE).contains(&value) {
        Ok(value)
    } else {
        Err(ApiError::value(format!(
            "{function}: a size is from 0 to {LARGEST_SHAPE:.0}, not {value}"
        )))
    }
}

impl ShapeValue {
    /// `te.shapes.Rect(w, h)`.
    pub fn rect(w: f64, h: f64) -> ApiResult<Self> {
        let f = "te.shapes.Rect";
        Ok(ShapeValue::Rect(side(f, w)?, side(f, h)?))
    }

    /// `te.shapes.Circle(r)`.
    pub fn circle(r: f64) -> ApiResult<Self> {
        Ok(ShapeValue::Circle(side("te.shapes.Circle", r)?))
    }

    /// `te.shapes.Box(size)`.
    pub fn cuboid(size: DVec3) -> ApiResult<Self> {
        let f = "te.shapes.Box";
        Ok(ShapeValue::Box(DVec3::new(
            side(f, size.x)?,
            side(f, size.y)?,
            side(f, size.z)?,
        )))
    }

    /// `te.shapes.Sphere(r)`.
    pub fn sphere(r: f64) -> ApiResult<Self> {
        Ok(ShapeValue::Sphere(side("te.shapes.Sphere", r)?))
    }

    /// `te.shapes.Capsule(r, h)`.
    pub fn capsule(r: f64, h: f64) -> ApiResult<Self> {
        let f = "te.shapes.Capsule";
        Ok(ShapeValue::Capsule(side(f, r)?, side(f, h)?))
    }

    /// The name of the class.
    pub fn name(self) -> &'static str {
        match self {
            ShapeValue::Rect(..) => "Rect",
            ShapeValue::Circle(_) => "Circle",
            ShapeValue::Box(_) => "Box",
            ShapeValue::Sphere(_) => "Sphere",
            ShapeValue::Capsule(..) => "Capsule",
        }
    }

    /// The shape of the collision world of `dimensions` (2 or 3), if it can be there.
    fn solid(self, planar: bool) -> Option<Shape> {
        match (self, planar) {
            (ShapeValue::Rect(w, h), true) => Some(Shape::rect(w, h)),
            (ShapeValue::Circle(r), true) => Some(Shape::circle(r)),
            (ShapeValue::Box(size), false) => Some(Shape::cuboid(size)),
            (ShapeValue::Sphere(r), false) => Some(Shape::sphere(r)),
            (ShapeValue::Capsule(r, h), true) => Some(Shape::capsule_2d(r, h)),
            (ShapeValue::Capsule(r, h), false) => Some(Shape::capsule(r, h)),
            _ => None,
        }
    }
}

/// The shape of a node with none: it collides with nothing.
fn no_shape(planar: bool) -> Shape {
    if planar {
        Shape::rect(0.0, 0.0)
    } else {
        Shape::point()
    }
}

/// The classes of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicsClass {
    /// `Area`, in 2D.
    Area,
    /// `Area3D`.
    Area3D,
    /// `Body`, in 2D.
    Body,
    /// `Body3D`.
    Body3D,
}

impl PhysicsClass {
    /// All of them.
    pub const ALL: [PhysicsClass; 4] = [
        PhysicsClass::Area,
        PhysicsClass::Area3D,
        PhysicsClass::Body,
        PhysicsClass::Body3D,
    ];

    /// The name of the class.
    pub fn name(self) -> &'static str {
        match self {
            PhysicsClass::Area => "Area",
            PhysicsClass::Area3D => "Area3D",
            PhysicsClass::Body => "Body",
            PhysicsClass::Body3D => "Body3D",
        }
    }
}

/// Makes a detached body or area for a script class called `class`, with no shape yet; without a
/// `name`, it is called like its class. A body starts as `"kinematic"`.
pub fn create(
    shared: &Shared,
    kind: PhysicsClass,
    class: &str,
    name: Option<&str>,
) -> Rc<NodeHandle> {
    let body = |planar: bool| {
        if planar {
            Body::new_2d(no_shape(true), BodyKind::Kinematic)
        } else {
            Body::new_3d(no_shape(false), BodyKind::Kinematic)
        }
    };
    match kind {
        PhysicsClass::Area => node::create(shared, class, name, Area::new_2d(no_shape(true))),
        PhysicsClass::Area3D => node::create(shared, class, name, Area::new_3d(no_shape(false))),
        PhysicsClass::Body => node::create(shared, class, name, body(true)),
        PhysicsClass::Body3D => node::create(shared, class, name, body(false)),
    }
}

/// What a body and an area share, to read.
fn solid<R>(
    tree: &Tree,
    node: NodeId,
    name: &str,
    f: impl FnOnce(bool, u32, u32) -> R,
) -> ApiResult<R> {
    if let Some(b) = tree.get::<Body>(node) {
        Ok(f(b.is_2d(), b.layer, b.mask))
    } else if let Some(a) = tree.get::<Area>(node) {
        Ok(f(a.is_2d(), a.layer, a.mask))
    } else {
        Err(no_attribute(tree, node, name))
    }
}

/// `.shape`; `None` if it has none.
pub fn shape(shared: &Shared, node: NodeId) -> ApiResult<Option<ShapeValue>> {
    shared.with(|e| {
        solid(&e.node.tree, node, "shape", |_, _, _| ())?;
        Ok(e.physics.shapes.get(&node).copied())
    })
}

/// `.shape = te.shapes...`: `Rect`, `Circle` or `Capsule` in 2D, `Box`, `Sphere` or `Capsule` in 3D.
pub fn set_shape(shared: &Shared, node: NodeId, value: Option<ShapeValue>) -> ApiResult<()> {
    shared.with(|e| {
        let planar = solid(&e.node.tree, node, "shape", |planar, _, _| planar)?;
        let shape = match value {
            Some(value) => value.solid(planar).ok_or_else(|| {
                ApiError::type_error(format!(
                    "a {} cannot have a {} shape",
                    e.node.tree.type_name(node),
                    value.name()
                ))
            })?,
            None => no_shape(planar),
        };
        let state = &mut e.physics;
        if state.shapes.len() >= state.limit {
            let tree = &e.node.tree;
            state.shapes.retain(|&id, _| tree.contains(id));
            state.limit = 64.max(2 * state.shapes.len());
        }
        match value {
            Some(value) => e.physics.shapes.insert(node, value),
            None => e.physics.shapes.remove(&node),
        };
        if let Some(body) = e.node.tree.get_mut::<Body>(node) {
            body.shape = shape;
        } else if let Some(area) = e.node.tree.get_mut::<Area>(node) {
            area.shape = shape;
        }
        Ok(())
    })
}

/// The bits of a `layer` or a `mask`.
pub(crate) fn layers(name: &str, value: i64) -> ApiResult<u32> {
    u32::try_from(value)
        .map_err(|_| ApiError::value(format!("{name} has 32 bits, from 0 to {}", u32::MAX)))
}

/// `.layer`: the layers it is in, one bit each.
pub fn layer(shared: &Shared, node: NodeId) -> ApiResult<i64> {
    shared.with(|e| solid(&e.node.tree, node, "layer", |_, layer, _| i64::from(layer)))
}

/// `.mask`: the layers it collides with, or notices.
pub fn mask(shared: &Shared, node: NodeId) -> ApiResult<i64> {
    shared.with(|e| solid(&e.node.tree, node, "mask", |_, _, mask| i64::from(mask)))
}

fn set_bits(shared: &Shared, node: NodeId, name: &str, value: i64, mask: bool) -> ApiResult<()> {
    shared.with(|e| {
        solid(&e.node.tree, node, name, |_, _, _| ())?;
        let bits = layers(name, value)?;
        if let Some(b) = e.node.tree.get_mut::<Body>(node) {
            *if mask { &mut b.mask } else { &mut b.layer } = bits;
        } else if let Some(a) = e.node.tree.get_mut::<Area>(node) {
            *if mask { &mut a.mask } else { &mut a.layer } = bits;
        }
        Ok(())
    })
}

/// `.layer = bits`.
pub fn set_layer(shared: &Shared, node: NodeId, value: i64) -> ApiResult<()> {
    set_bits(shared, node, "layer", value, false)
}

/// `.mask = bits`.
pub fn set_mask(shared: &Shared, node: NodeId, value: i64) -> ApiResult<()> {
    set_bits(shared, node, "mask", value, true)
}

fn body<'a>(tree: &'a Tree, node: NodeId, name: &str) -> ApiResult<&'a Body> {
    tree.get::<Body>(node)
        .ok_or_else(|| no_attribute(tree, node, name))
}

/// `.kind`: `"static"`, `"kinematic"` or `"dynamic"`.
pub fn kind(shared: &Shared, node: NodeId) -> ApiResult<&'static str> {
    shared.with(|e| {
        Ok(match body(&e.node.tree, node, "kind")?.kind {
            BodyKind::Static => "static",
            BodyKind::Kinematic => "kinematic",
            BodyKind::Dynamic => "dynamic",
        })
    })
}

/// `.kind = name`.
pub fn set_kind(shared: &Shared, node: NodeId, name: &str) -> ApiResult<()> {
    shared.with(|e| {
        body(&e.node.tree, node, "kind")?;
        let kind = match name {
            "static" => BodyKind::Static,
            "kinematic" => BodyKind::Kinematic,
            "dynamic" => BodyKind::Dynamic,
            _ => {
                return Err(ApiError::value(format!(
                    "kind must be \"static\", \"kinematic\" or \"dynamic\", not {name:?}"
                )));
            }
        };
        if let Some(body) = e.node.tree.get_mut::<Body>(node) {
            body.kind = kind;
        }
        Ok(())
    })
}

/// `.on_floor`: it stood on something after the last move.
pub fn on_floor(shared: &Shared, node: NodeId) -> ApiResult<bool> {
    shared.with(|e| Ok(body(&e.node.tree, node, "on_floor")?.on_floor))
}

/// `.on_wall`: it touched a wall in the last move.
pub fn on_wall(shared: &Shared, node: NodeId) -> ApiResult<bool> {
    shared.with(|e| Ok(body(&e.node.tree, node, "on_wall")?.on_wall))
}

/// `.on_ceiling`: it touched a ceiling in the last move.
pub fn on_ceiling(shared: &Shared, node: NodeId) -> ApiResult<bool> {
    shared.with(|e| Ok(body(&e.node.tree, node, "on_ceiling")?.on_ceiling))
}

/// The vector property that `name` is on this body, if it is one (`velocity`, a `vec2` in 2D and a
/// `vec3` in 3D): see [`crate::node::vector`].
pub fn vector_field(shared: &Shared, node: NodeId, name: &str) -> Option<Field> {
    shared.with(|e| {
        (name == "velocity" && e.node.tree.get::<Body>(node).is_some()).then_some(Field::Velocity)
    })
}

/// The velocity of a body.
pub(crate) fn velocity(tree: &Tree, node: NodeId) -> Option<Vector> {
    let body = tree.get::<Body>(node)?;
    Some(if body.is_2d() {
        Vector::V2(body.velocity.truncate())
    } else {
        Vector::V3(body.velocity)
    })
}

/// Writes the velocity of a body.
pub(crate) fn set_velocity(tree: &mut Tree, node: NodeId, value: Vector) -> ApiResult<()> {
    let planar = body(tree, node, "velocity")?.is_2d();
    let velocity = match (value, planar) {
        (Vector::V2(v), true) => v.extend(0.0),
        (Vector::V3(v), false) => v,
        _ => {
            return Err(ApiError::type_error(format!(
                "velocity must be a {}, not a {}",
                if planar { "vec2" } else { "vec3" },
                value.type_name()
            )));
        }
    };
    if !velocity.is_finite() {
        return Err(ApiError::value("velocity must be finite numbers"));
    }
    if let Some(body) = tree.get_mut::<Body>(node) {
        body.velocity = velocity.clamp(DVec3::splat(-FASTEST), DVec3::splat(FASTEST));
    }
    Ok(())
}

/// `.move_and_slide()`: moves the body with its velocity for the time of the step, sliding on what it
/// meets, and sets `on_floor`, `on_wall` and `on_ceiling`.
pub fn move_and_slide(shared: &Shared, node: NodeId) -> ApiResult<()> {
    shared.with(|e| {
        body(&e.node.tree, node, "move_and_slide")?;
        let dt = e.time.dt;
        e.physics.space.move_and_slide(&mut e.node.tree, node, dt);
        Ok(())
    })
}

/// What `te.physics.raycast` found.
#[derive(Debug, Clone)]
pub struct Hit {
    /// The body or tile map that was met.
    pub node: Option<Obj>,
    /// Where: a `vec2` or a `vec3`.
    pub point: Vector,
    /// Outward normal of the surface there.
    pub normal: Vector,
    /// How far from the start of the ray.
    pub distance: f64,
}

/// A point or a direction of a query: it says which world is asked.
fn query_vector(function: &str, value: Vector) -> ApiResult<(bool, DVec3)> {
    let (planar, v) = match value {
        Vector::V2(v) => (true, v.extend(0.0)),
        Vector::V3(v) => (false, v),
        Vector::V4(_) => {
            return Err(ApiError::type_error(format!(
                "{function}: a vec2 or a vec3, not a vec4"
            )));
        }
    };
    if !v.is_finite() {
        return Err(ApiError::value(format!("{function}: not finite numbers")));
    }
    Ok((planar, v))
}

fn query_mask(mask: Option<i64>) -> ApiResult<u32> {
    mask.map_or(Ok(u32::MAX), |mask| layers("mask", mask))
}

/// `te.physics.raycast(origin, dir, max_dist, mask, exclude=None)`: the first body or tile on a ray;
/// `vec2`s ask the 2D world, `vec3`s the 3D one. `exclude` is a body the ray goes through, such as the
/// one that casts it.
pub fn raycast(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    origin: Vector,
    direction: Vector,
    max_distance: Option<f64>,
    mask: Option<i64>,
    exclude: Option<NodeId>,
) -> ApiResult<Option<Hit>> {
    let function = "te.physics.raycast";
    let (planar, from) = query_vector(function, origin)?;
    let (flat, towards) = query_vector(function, direction)?;
    if planar != flat {
        return Err(ApiError::type_error(format!(
            "{function}: origin and dir must both be vec2 or both be vec3"
        )));
    }
    let mask = query_mask(mask)?;
    let reach = max_distance.unwrap_or(f64::INFINITY);
    if reach.is_nan() {
        return Err(ApiError::value(format!("{function}: max_dist is a number")));
    }
    // A huge direction is brought near 1 first: its length is not a number otherwise.
    let largest = towards.abs().max_element();
    if largest == 0.0 {
        return Ok(None);
    }
    let towards = towards / largest;
    let found: Option<NodeHit> = shared.with(|e| {
        let (space, tree) = (&mut e.physics.space, &e.node.tree);
        if planar {
            let (from, towards): (DVec2, DVec2) = (from.truncate(), towards.truncate());
            space.raycast_2d(tree, from, towards, reach, mask, exclude)
        } else {
            space.raycast_3d(tree, from, towards, reach, mask, exclude)
        }
    });
    let vector = |v: DVec3| {
        if planar {
            Vector::V2(v.truncate())
        } else {
            Vector::V3(v)
        }
    };
    Ok(found.map(|hit| Hit {
        node: hit.node.and_then(|id| node::object(shared, host, id)),
        point: vector(hit.point),
        normal: vector(hit.normal),
        distance: hit.distance,
    }))
}

/// `te.physics.overlap(shape, at, mask, exclude=None)`: the bodies, and in 2D the tile maps, that a
/// shape at a point touches into.
pub fn overlap(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    shape: ShapeValue,
    at: Vector,
    mask: Option<i64>,
    exclude: Option<NodeId>,
) -> ApiResult<Vec<Obj>> {
    let function = "te.physics.overlap";
    let (planar, at) = query_vector(function, at)?;
    let solid = shape.solid(planar).ok_or_else(|| {
        ApiError::type_error(format!(
            "{function}: a {} shape is not of the {} world",
            shape.name(),
            if planar { "2D" } else { "3D" }
        ))
    })?;
    let mask = query_mask(mask)?;
    if solid.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = shared.with(|e| {
        let (space, tree) = (&mut e.physics.space, &e.node.tree);
        if planar {
            space.overlap_2d(tree, &solid, at.truncate(), mask)
        } else {
            space.overlap_3d(tree, &solid, at, mask)
        }
    });
    found.retain(|&id| Some(id) != exclude);
    Ok(found
        .into_iter()
        .filter_map(|id| node::object(shared, host, id))
        .collect())
}
