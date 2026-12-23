//! Software 3D for Terminal Engine: a triangle renderer and a raycaster that draw into a
//! [`te_gfx::Framebuffer`], on as many threads as there are.
//!
//! Conventions: right-handed coordinates with Y up, column vectors, angles in radians, and faces
//! whose corners go counter-clockwise seen from the front.
//!
//! - Describe what there is in a [`Scene`]: a [`Camera3D`], an [`Environment`] (sky, fog, ambient
//!   light), [`Light`]s, [`MeshInstance`]s, [`Billboard`]s and [`Line3D`]s.
//! - Draw it with a [`Renderer`], or draw a [`GridMap`] with a [`Raycaster`] and the same scene.
//!
//! ```
//! use std::sync::Arc;
//! use te_3d::{Camera3D, Material, Mesh, MeshInstance, Renderer, Scene, Vec3};
//! use te_gfx::{Framebuffer, Rgba};
//!
//! let mut scene = Scene::new(Camera3D::looking_at(Vec3::new(2.0, 2.0, 3.0), Vec3::ZERO));
//! let cube = Arc::new(Mesh::cube(1.0));
//! scene.meshes.push(MeshInstance::new(cube, Material::new(Rgba::rgb(230, 120, 40))));
//! let mut picture = Framebuffer::filled(120, 68, Rgba::BLACK);
//! Renderer::new().render(&scene, &mut picture, 1.0);
//! assert_eq!(picture.get(60, 34), Some(Rgba::rgb(230, 120, 40)));
//! ```

mod camera;
mod clip;
mod environment;
mod light;
mod material;
mod mesh;
mod obj;
mod raster;
mod raycaster;
mod render;
mod scene;
mod texture;
mod wavefront;

pub use camera::{Camera3D, Ray, Viewport};
pub use environment::{Environment, Fog, Sky};
pub use glam::{EulerRot, Mat3, Mat4, Quat, Vec2, Vec3, Vec4, vec2, vec3, vec4};
pub use light::Light;
pub use material::{Material, Shading};
pub use mesh::{Mesh, MeshError, Part};
pub use raycaster::{GridMap, Paint, Raycaster};
pub use render::{RenderStats, Renderer};
pub use scene::{Billboard, Line3D, MeshInstance, Scene};
pub use texture::{Texture, TextureFilter, Wrap};
