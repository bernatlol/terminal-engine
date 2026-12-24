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
];
