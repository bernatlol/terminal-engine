//! The 3D nodes (Y up, a node looks towards its -Z), and turning a tree into a [`te_3d::Scene`].

use std::sync::Arc;

use glam::{DVec3, EulerRot, Mat4, Vec2, Vec3};
use te_3d::{Camera3D as View, Light, Material, Mesh, MeshInstance as Instance, Scene, Texture};
use te_gfx::Rgba;

use crate::tree::{NodeId, NodeKind, Place, Transform3, Tree};

fn place3() -> Place {
    Place::D3(Transform3::default())
}

macro_rules! kind3 {
    ($type:ty, $name:literal) => {
        impl NodeKind for $type {
            fn type_name(&self) -> &'static str {
                $name
            }

            fn place(&self) -> Place {
                place3()
            }
        }
    };
}

/// A node with a 3D position.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Node3D;
kind3!(Node3D, "Node3D");

/// The eye of the 3D world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera3D {
    /// Vertical field of view, in radians.
    pub fov: f64,
    /// Nothing closer than this is drawn.
    pub near: f64,
    /// Nothing farther than this is drawn.
    pub far: f64,
    /// The one that is used when there are several.
    pub current: bool,
    /// Parallel projection.
    pub orthographic: bool,
    /// Height of the orthographic view in world units.
    pub size: f64,
}

impl Default for Camera3D {
    fn default() -> Self {
        Self {
            fov: 60f64.to_radians(),
            near: 0.1,
            far: 100.0,
            current: false,
            orthographic: false,
            size: 10.0,
        }
    }
}
kind3!(Camera3D, "Camera3D");

/// A mesh in the world.
#[derive(Debug, Clone)]
pub struct MeshInstance {
    /// The shape.
    pub mesh: Arc<Mesh>,
    /// Replaces the materials of the mesh.
    pub material: Option<Material>,
}

impl MeshInstance {
    /// A mesh with one material.
    pub fn new(mesh: Arc<Mesh>, material: Material) -> Self {
        Self {
            mesh,
            material: Some(material),
        }
    }
}
kind3!(MeshInstance, "MeshInstance");

/// Light from everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmbientLight {
    /// Color.
    pub color: Rgba,
    /// Strength.
    pub energy: f64,
}
kind3!(AmbientLight, "AmbientLight");

/// Parallel rays, like the sun: they travel the way the node looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalLight {
    /// Color.
    pub color: Rgba,
    /// Strength.
    pub energy: f64,
}
kind3!(DirectionalLight, "DirectionalLight");

/// A lamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointLight {
    /// Color.
    pub color: Rgba,
    /// Strength.
    pub energy: f64,
    /// Distance at which it no longer reaches.
    pub range: f64,
}
kind3!(PointLight, "PointLight");

/// A lamp that shines in a cone, the way the node looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpotLight {
    /// Color.
    pub color: Rgba,
    /// Strength.
    pub energy: f64,
    /// Distance at which it no longer reaches.
    pub range: f64,
    /// Half-angle of the cone in radians.
    pub angle: f64,
}
kind3!(SpotLight, "SpotLight");

/// A flat picture that faces the camera.
#[derive(Debug, Clone)]
pub struct Billboard {
    /// Width and height in world units.
    pub size: Vec2,
    /// The picture.
    pub texture: Arc<Texture>,
    /// Multiplies the picture.
    pub tint: Rgba,
    /// Turns only around Y.
    pub upright: bool,
}

impl Billboard {
    /// A white, upright billboard.
    pub fn new(size: Vec2, texture: Arc<Texture>) -> Self {
        Self {
            size,
            texture,
            tint: Rgba::WHITE,
            upright: true,
        }
    }
}
kind3!(Billboard, "Billboard");

/// Sky, fog and ambient light of the world.
#[derive(Debug, Clone, Default)]
pub struct Environment(pub te_3d::Environment);

impl NodeKind for Environment {
    fn type_name(&self) -> &'static str {
        "Environment"
    }
}

fn vec3(v: DVec3) -> Vec3 {
    v.as_vec3()
}

/// The camera that draws the running tree: the first one marked current, or else the first.
pub fn current_camera(tree: &Tree) -> Option<NodeId> {
    let cameras = tree.find_all::<Camera3D>(tree.root());
    let current = |&id: &NodeId| tree.get::<Camera3D>(id).is_some_and(|c| c.current);
    let found = cameras.iter().copied().find(current);
    found.or_else(|| cameras.first().copied())
}

/// A camera node as the renderer's camera, placed where the node is in the world. Its
/// `screen_to_ray` and `world_to_screen` take the size of the picture. `None` if the node is not a
/// camera.
pub fn view_camera(tree: &Tree, node: NodeId) -> Option<View> {
    let camera = tree.get::<Camera3D>(node)?;
    let (_, rotation, position) = tree.global3(node).to_scale_rotation_translation();
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    Some(View {
        position: vec3(position),
        rotation: vec3(DVec3::new(pitch, yaw, roll)),
        fov: camera.fov as f32,
        near: camera.near as f32,
        far: camera.far as f32,
        orthographic: camera.orthographic,
        size: camera.size as f32,
    })
}

/// What the visible 3D nodes of the running tree look like. `None` if there is no camera.
pub fn scene_of(tree: &Tree) -> Option<Scene> {
    let mut scene = Scene::new(view_camera(tree, current_camera(tree)?)?);
    let mut pending = vec![tree.root()];
    while let Some(id) = pending.pop() {
        if !tree.visible(id) {
            continue;
        }
        pending.extend(tree.children(id).iter().rev());
        if let Some(mesh) = tree.get::<MeshInstance>(id) {
            let global = tree.global3(id);
            scene.meshes.push(Instance {
                mesh: mesh.mesh.clone(),
                material: mesh.material.clone(),
                transform: Mat4::from_cols(
                    vec3(global.matrix3.x_axis).extend(0.0),
                    vec3(global.matrix3.y_axis).extend(0.0),
                    vec3(global.matrix3.z_axis).extend(0.0),
                    vec3(global.translation).extend(1.0),
                ),
            });
        } else if let Some(board) = tree.get::<Billboard>(id) {
            scene.billboards.push(te_3d::Billboard {
                position: vec3(tree.global_position3(id)),
                size: board.size,
                texture: board.texture.clone(),
                tint: board.tint,
                upright: board.upright,
            });
        } else if let Some(light) = tree.get::<AmbientLight>(id) {
            scene.lights.push(Light::Ambient {
                color: light.color,
                energy: light.energy as f32,
            });
        } else if let Some(light) = tree.get::<DirectionalLight>(id) {
            scene.lights.push(Light::Directional {
                direction: vec3(tree.forward(id)),
                color: light.color,
                energy: light.energy as f32,
            });
        } else if let Some(light) = tree.get::<PointLight>(id) {
            scene.lights.push(Light::Point {
                position: vec3(tree.global_position3(id)),
                color: light.color,
                energy: light.energy as f32,
                range: light.range as f32,
            });
        } else if let Some(light) = tree.get::<SpotLight>(id) {
            scene.lights.push(Light::Spot {
                position: vec3(tree.global_position3(id)),
                direction: vec3(tree.forward(id)),
                color: light.color,
                energy: light.energy as f32,
                range: light.range as f32,
                angle: light.angle as f32,
            });
        } else if let Some(environment) = tree.get::<Environment>(id) {
            scene.environment = environment.0.clone();
        }
    }
    Some(scene)
}
