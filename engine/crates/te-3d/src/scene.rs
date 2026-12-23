//! Everything a renderer needs to draw one picture.

use std::sync::Arc;

use glam::{Mat4, Vec2, Vec3};
use te_gfx::Rgba;

use crate::camera::Camera3D;
use crate::environment::Environment;
use crate::light::Light;
use crate::material::Material;
use crate::mesh::Mesh;
use crate::texture::Texture;

/// A mesh placed in the world.
#[derive(Debug, Clone)]
pub struct MeshInstance {
    /// The shape.
    pub mesh: Arc<Mesh>,
    /// Replaces the materials of the mesh. With `None`, each part of the mesh uses its own, or the
    /// default material.
    pub material: Option<Material>,
    /// From the coordinates of the mesh to those of the world.
    pub transform: Mat4,
}

impl MeshInstance {
    /// `mesh` at the origin with `material`.
    pub fn new(mesh: Arc<Mesh>, material: Material) -> Self {
        Self {
            mesh,
            material: Some(material),
            transform: Mat4::IDENTITY,
        }
    }

    /// The same instance moved to `position`.
    pub fn at(mut self, position: Vec3) -> Self {
        self.transform.w_axis = position.extend(1.0);
        self
    }
}

/// A flat picture that always faces the camera.
#[derive(Debug, Clone)]
pub struct Billboard {
    /// Its center.
    pub position: Vec3,
    /// Width and height in world units.
    pub size: Vec2,
    /// The picture. Its transparent pixels are not drawn.
    pub texture: Arc<Texture>,
    /// Multiplies the picture.
    pub tint: Rgba,
    /// Stays vertical and only turns around the Y axis, like a tree; otherwise it also tilts.
    pub upright: bool,
}

impl Billboard {
    /// An upright billboard of `size` with its center at `position`.
    pub fn new(position: Vec3, size: Vec2, texture: Arc<Texture>) -> Self {
        Self {
            position,
            size,
            texture,
            tint: Rgba::WHITE,
            upright: true,
        }
    }
}

/// A straight line in the world, one pixel wide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line3D {
    /// One end.
    pub from: Vec3,
    /// The other end.
    pub to: Vec3,
    /// Color.
    pub color: Rgba,
}

/// A camera and what is in front of it.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    /// Where it is seen from.
    pub camera: Camera3D,
    /// Sky, fog and ambient light.
    pub environment: Environment,
    /// The lights. Without any, everything is at full brightness.
    pub lights: Vec<Light>,
    /// Solid things. The raycaster ignores them: its walls come from a grid map.
    pub meshes: Vec<MeshInstance>,
    /// Flat pictures facing the camera.
    pub billboards: Vec<Billboard>,
    /// Lines. The raycaster ignores them.
    pub lines: Vec<Line3D>,
}

impl Scene {
    /// An empty scene seen by `camera`.
    pub fn new(camera: Camera3D) -> Self {
        Self {
            camera,
            ..Self::default()
        }
    }
}
