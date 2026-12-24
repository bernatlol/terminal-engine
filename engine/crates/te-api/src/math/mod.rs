//! The math types and functions of `te` (`docs/API.md` §7): vectors, `quat`, `mat4`, `color`,
//! `rect`, rays, noise and easing curves. All in `f64`, with `libm` for every transcendental, so that a
//! program computes the same on every system.

pub mod color;
pub mod ease;
pub mod funcs;
pub mod mat;
pub mod noise;
pub mod quat;
pub mod ray;
pub mod rect;
pub mod vec;

pub use color::{color_from_name, color_repr};
pub use funcs::float_repr;
pub use ray::Ray;
pub use rect::Rect;
pub use vec::{Field, Op, Operand, VecRef, Vector};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for (`te.rect`, a drawing call and a type,
/// is listed with the drawing calls).
pub const NAMES: &[Name] = &[
    ("te.vec2", Group::Base),
    ("te.vec3", Group::Base),
    ("te.vec4", Group::Base),
    ("te.quat", Group::Base),
    ("te.mat4", Group::Base),
    ("te.color", Group::Base),
    ("te.BLACK", Group::Base),
    ("te.WHITE", Group::Base),
    ("te.RED", Group::Base),
    ("te.GREEN", Group::Base),
    ("te.BLUE", Group::Base),
    ("te.YELLOW", Group::Base),
    ("te.CYAN", Group::Base),
    ("te.MAGENTA", Group::Base),
    ("te.GRAY", Group::Base),
    ("te.ORANGE", Group::Base),
    ("te.PURPLE", Group::Base),
    ("te.TRANSPARENT", Group::Base),
    ("te.lerp", Group::Base),
    ("te.clamp", Group::Base),
    ("te.remap", Group::Base),
    ("te.smoothstep", Group::Base),
    ("te.deg", Group::Base),
    ("te.rad", Group::Base),
    ("te.sign", Group::Base),
    ("te.approach", Group::Base),
    ("te.noise", Group::Base),
    ("te.fbm", Group::Base),
    ("te.ease", Group::Base),
    ("vec2.x", Group::Base),
    ("vec2.y", Group::Base),
    ("vec2.xy", Group::Base),
    ("vec2.length", Group::Base),
    ("vec2.length_sq", Group::Base),
    ("vec2.normalized", Group::Base),
    ("vec2.dot", Group::Base),
    ("vec2.distance", Group::Base),
    ("vec2.lerp", Group::Base),
    ("vec2.angle", Group::Base),
    ("vec2.rotated", Group::Base),
    ("vec2.copy", Group::Base),
    ("vec3.x", Group::Base),
    ("vec3.y", Group::Base),
    ("vec3.z", Group::Base),
    ("vec3.xy", Group::Base),
    ("vec3.xz", Group::Base),
    ("vec3.length", Group::Base),
    ("vec3.length_sq", Group::Base),
    ("vec3.normalized", Group::Base),
    ("vec3.dot", Group::Base),
    ("vec3.cross", Group::Base),
    ("vec3.distance", Group::Base),
    ("vec3.lerp", Group::Base),
    ("vec3.copy", Group::Base),
    ("vec4.x", Group::Base),
    ("vec4.y", Group::Base),
    ("vec4.z", Group::Base),
    ("vec4.w", Group::Base),
    ("vec4.length", Group::Base),
    ("vec4.length_sq", Group::Base),
    ("vec4.normalized", Group::Base),
    ("vec4.dot", Group::Base),
    ("vec4.distance", Group::Base),
    ("vec4.lerp", Group::Base),
    ("vec4.copy", Group::Base),
    ("quat.from_euler", Group::Base),
    ("quat.look_at", Group::Base),
    ("quat.slerp", Group::Base),
    ("mat4.perspective", Group::Base),
    ("mat4.translation", Group::Base),
    ("mat4.rotation", Group::Base),
    ("mat4.inverse", Group::Base),
    ("color.r", Group::Base),
    ("color.g", Group::Base),
    ("color.b", Group::Base),
    ("color.a", Group::Base),
    ("color.rgb", Group::Base),
    ("color.lerp", Group::Base),
    ("rect.x", Group::Base),
    ("rect.y", Group::Base),
    ("rect.w", Group::Base),
    ("rect.h", Group::Base),
    ("rect.contains", Group::Base),
    ("rect.intersects", Group::Base),
    ("Ray.origin", Group::Base),
    ("Ray.direction", Group::Base),
    ("Ray.at", Group::Base),
];
