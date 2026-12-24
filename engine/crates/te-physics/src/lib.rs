//! Collisions for Terminal Engine: shapes, rays, sweeps, a spatial grid, layers and masks,
//! tilemaps and a character controller. See ADR 013.
//!
//! - Every [`Shape`] is a box grown by a radius: a rectangle or a box (radius 0), a circle or a
//!   sphere (box of no size), a capsule (a segment along Y). Shapes are not rotated.
//! - 2D and 3D share the code. A 2D shape is endlessly deep along Z (see [`PLANE_DEPTH`]).
//! - Nothing is moved in jumps: moving is sweeping the shape, so nothing goes through walls,
//!   however fast it is. A character goes level and then up or down; when both parts of a move
//!   are longer than half its shape it goes straight up to the first thing on its way instead,
//!   and the rest in small pieces.
//!
//! ```
//! use te_physics::{Collider, DVec3, Filter, Shape, World};
//!
//! let mut world = World::new_2d();
//! let wall = world.insert(Collider::new(Shape::rect(4.0, 200.0), DVec3::new(500.0, 0.0, 0.0)));
//! let hit = world.raycast(DVec3::ZERO, DVec3::X, 1000.0, &Filter::default()).unwrap();
//! assert_eq!(hit.collider, Some(wall));
//! assert_eq!(hit.point.x, 498.0);
//! ```

mod cast;
mod character;
mod grid;
mod shape;
mod tiles;
mod world;

pub use character::{CharacterConfig, MoveResult, move_and_slide};
pub use glam::{DVec2, DVec3};
pub use shape::{PLANE_DEPTH, Plane, Shape};
pub use tiles::{Tile, TileGrid};
pub use world::{Collider, ColliderId, Filter, Hit, TileGridId, World};
