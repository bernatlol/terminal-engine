//! `vec2`, `vec3` and `vec4`. A script's vector is mutable and either has its own value or is a live
//! view of a property of a node ([`VecRef`]).

use std::cell::Cell;
use std::rc::Rc;

use glam::{DVec2, DVec3, DVec4};

use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::host::{Arg, TargetKey};
use crate::math::funcs::float_repr;
use crate::node::NodeHandle;

/// The value of a vector of any length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Vector {
    /// `vec2`.
    V2(DVec2),
    /// `vec3`.
    V3(DVec3),
    /// `vec4`.
    V4(DVec4),
}

/// A side of an operator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Operand {
    /// A number.
    Scalar(f64),
    /// A vector.
    Vector(Vector),
}

/// An operator between vectors, or between a vector and a number. They work on each component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/`.
    Div,
}

impl Op {
    fn symbol(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "-",
            Op::Mul => "*",
            Op::Div => "/",
        }
    }
}

impl Operand {
    fn type_name(self) -> &'static str {
        match self {
            Operand::Scalar(_) => "float",
            Operand::Vector(v) => v.type_name(),
        }
    }
}

const LETTERS: [char; 4] = ['x', 'y', 'z', 'w'];

impl Vector {
    /// The call `vec2(...)`, `vec3(...)` or `vec4(...)` (`len` components): no arguments give zeros,
    /// `len` numbers give them, and one vector of that length gives a copy.
    pub fn construct(len: usize, args: &[Operand]) -> ApiResult<Vector> {
        let zero = Vector::from_slice(&[0.0; 4][..len.clamp(2, 4)])
            .ok_or_else(|| ApiError::type_error("a vector has 2 to 4 components"))?;
        let wrong = || {
            ApiError::type_error(format!(
                "{}() takes no arguments, {len} numbers or a {0}",
                zero.type_name()
            ))
        };
        match args {
            [] => Ok(zero),
            [Operand::Vector(v)] if v.len() == len => Ok(*v),
            numbers if numbers.len() == len => {
                numbers
                    .iter()
                    .enumerate()
                    .try_fold(zero, |v, (at, arg)| match arg {
                        Operand::Scalar(n) => Ok(v.with(at, *n)),
                        Operand::Vector(_) => Err(wrong()),
                    })
            }
            _ => Err(wrong()),
        }
    }

    /// A vector of 2, 3 or 4 components.
    pub fn from_slice(values: &[f64]) -> Option<Vector> {
        match *values {
            [x, y] => Some(Vector::V2(DVec2::new(x, y))),
            [x, y, z] => Some(Vector::V3(DVec3::new(x, y, z))),
            [x, y, z, w] => Some(Vector::V4(DVec4::new(x, y, z, w))),
            _ => None,
        }
    }

    /// The name of the type in scripts.
    pub fn type_name(self) -> &'static str {
        match self {
            Vector::V2(_) => "vec2",
            Vector::V3(_) => "vec3",
            Vector::V4(_) => "vec4",
        }
    }

    /// The number of components.
    pub fn len(self) -> usize {
        match self {
            Vector::V2(_) => 2,
            Vector::V3(_) => 3,
            Vector::V4(_) => 4,
        }
    }

    /// Always false: a vector has at least two components.
    pub fn is_empty(self) -> bool {
        false
    }

    /// The components, those past the length being 0.
    fn parts(self) -> [f64; 4] {
        match self {
            Vector::V2(v) => [v.x, v.y, 0.0, 0.0],
            Vector::V3(v) => [v.x, v.y, v.z, 0.0],
            Vector::V4(v) => v.to_array(),
        }
    }

    /// A vector of the same length made of the first components.
    fn same(self, p: [f64; 4]) -> Vector {
        match self {
            Vector::V2(_) => Vector::V2(DVec2::new(p[0], p[1])),
            Vector::V3(_) => Vector::V3(DVec3::new(p[0], p[1], p[2])),
            Vector::V4(_) => Vector::V4(DVec4::from_array(p)),
        }
    }

    /// The components, in order.
    pub fn components(self) -> Vec<f64> {
        self.parts()[..self.len()].to_vec()
    }

    /// Component `index`: what `v[i]` and unpacking read. Negative indices count from the end.
    pub fn get(self, index: i64) -> ApiResult<f64> {
        let len = self.len() as i64;
        let at = if index < 0 { index + len } else { index };
        if !(0..len).contains(&at) {
            return Err(ApiError::index(format!(
                "{} index out of range",
                self.type_name()
            )));
        }
        Ok(self.parts()[at as usize])
    }

    /// This vector with component `index` replaced.
    pub fn with(self, index: usize, value: f64) -> Vector {
        let mut parts = self.parts();
        if index < self.len() {
            parts[index] = value;
        }
        self.same(parts)
    }

    /// Applies an operator. At least one side is a vector, and two vectors have the same length.
    pub fn binary(op: Op, left: Operand, right: Operand) -> ApiResult<Vector> {
        let unsupported = || {
            ApiError::type_error(format!(
                "unsupported operand type(s) for {}: '{}' and '{}'",
                op.symbol(),
                left.type_name(),
                right.type_name()
            ))
        };
        let (shape, a, b) = match (left, right) {
            (Operand::Vector(a), Operand::Vector(b)) if a.len() == b.len() => {
                (a, a.parts(), b.parts())
            }
            (Operand::Vector(a), Operand::Scalar(b)) => (a, a.parts(), [b; 4]),
            (Operand::Scalar(a), Operand::Vector(b)) => (b, [a; 4], b.parts()),
            _ => return Err(unsupported()),
        };
        if op == Op::Div && b[..shape.len()].contains(&0.0) {
            return Err(ApiError::zero_division(format!(
                "{} division by zero",
                shape.type_name()
            )));
        }
        let apply = |i: usize| match op {
            Op::Add => a[i] + b[i],
            Op::Sub => a[i] - b[i],
            Op::Mul => a[i] * b[i],
            Op::Div => a[i] / b[i],
        };
        Ok(shape.same([0, 1, 2, 3].map(apply)))
    }

    /// `-v`.
    pub fn negated(self) -> Vector {
        self.same(self.parts().map(|c| -c))
    }

    /// `.dot(o)`.
    pub fn dot(self, other: Vector) -> ApiResult<f64> {
        self.matching("dot", other)?;
        let (a, b) = (self.parts(), other.parts());
        Ok((0..self.len()).map(|i| a[i] * b[i]).sum())
    }

    fn matching(self, method: &str, other: Vector) -> ApiResult<()> {
        if self.len() != other.len() {
            return Err(ApiError::type_error(format!(
                "{}.{method}() takes a {}, not a {}",
                self.type_name(),
                self.type_name(),
                other.type_name()
            )));
        }
        Ok(())
    }

    /// `.length_sq()`.
    pub fn length_sq(self) -> f64 {
        self.parts().iter().map(|c| c * c).sum()
    }

    /// `.length()`.
    pub fn length(self) -> f64 {
        let p = self.parts();
        let squared = self.length_sq();
        if squared.is_finite() && squared > 1.0e-200 {
            return squared.sqrt();
        }
        // Huge or tiny components: without squaring them.
        libm::hypot(libm::hypot(p[0], p[1]), libm::hypot(p[2], p[3]))
    }

    /// `.normalized()`: the same direction with length 1. The zero vector (and one that has no
    /// direction: not a number, or infinite) stays zero.
    pub fn normalized(self) -> Vector {
        let length = self.length();
        if !(length.is_finite() && length > 0.0) {
            return self.same([0.0; 4]);
        }
        self.same(self.parts().map(|c| c / length))
    }

    /// `.distance(o)`.
    pub fn distance(self, other: Vector) -> ApiResult<f64> {
        self.matching("distance", other)?;
        Vector::binary(Op::Sub, Operand::Vector(self), Operand::Vector(other)).map(Vector::length)
    }

    /// `.lerp(o, t)`.
    pub fn lerp(self, other: Vector, t: f64) -> ApiResult<Vector> {
        self.matching("lerp", other)?;
        let (a, b) = (self.parts(), other.parts());
        Ok(self.same([0, 1, 2, 3].map(|i| crate::math::funcs::lerp(a[i], b[i], t))))
    }

    /// `.cross(o)` of two `vec3`.
    pub fn cross(self, other: Vector) -> ApiResult<Vector> {
        match (self, other) {
            (Vector::V3(a), Vector::V3(b)) => Ok(Vector::V3(a.cross(b))),
            _ => Err(ApiError::type_error(format!(
                "cross() is of two vec3, not {} and {}",
                self.type_name(),
                other.type_name()
            ))),
        }
    }

    fn only_vec2(self, method: &str) -> ApiResult<DVec2> {
        match self {
            Vector::V2(v) => Ok(v),
            _ => Err(ApiError::type_error(format!(
                "{} has no method {method}()",
                self.type_name()
            ))),
        }
    }

    /// `.angle()` of a `vec2`: from the X axis towards Y, in radians, in (-pi, pi].
    pub fn angle(self) -> ApiResult<f64> {
        let v = self.only_vec2("angle")?;
        Ok(libm::atan2(v.y, v.x))
    }

    /// `.rotated(a)` of a `vec2`: turned by `angle` radians from X towards Y.
    pub fn rotated(self, angle: f64) -> ApiResult<Vector> {
        let v = self.only_vec2("rotated")?;
        let (sin, cos) = (libm::sin(angle), libm::cos(angle));
        Ok(Vector::V2(DVec2::new(
            v.x * cos - v.y * sin,
            v.x * sin + v.y * cos,
        )))
    }

    /// An attribute made of component letters: `x` (a number), `xy`, `xz`, `zyx` (vectors).
    pub fn swizzle(self, name: &str) -> Option<Operand> {
        let parts = self.parts();
        let picked: Option<Vec<f64>> = name
            .chars()
            .map(|c| {
                LETTERS[..self.len()]
                    .iter()
                    .position(|&l| l == c)
                    .map(|i| parts[i])
            })
            .collect();
        match picked?.as_slice() {
            [one] => Some(Operand::Scalar(*one)),
            many => Vector::from_slice(many).map(Operand::Vector),
        }
    }

    /// `repr(v)`: `vec2(1.0, 0.0)`.
    pub fn repr(self) -> String {
        let parts: Vec<String> = self.components().into_iter().map(float_repr).collect();
        format!("{}({})", self.type_name(), parts.join(", "))
    }

    /// The value to give to a script, as a new vector of its own.
    pub fn to_arg(self) -> Arg {
        match self {
            Vector::V2(v) => Arg::Vec2(v),
            Vector::V3(v) => Arg::Vec3(v),
            Vector::V4(v) => Arg::Vec4(v),
        }
    }
}

/// A vector property of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// `position`: `vec2` for a 2D node, `vec3` for a 3D one.
    Position,
    /// `global_position`.
    GlobalPosition,
    /// `scale`.
    Scale,
    /// `rotation` of a 3D node, as Euler angles.
    Rotation,
    /// `direction` of a directional or spot light.
    Direction,
    /// `size` of a billboard, a `vec2`.
    Size,
    /// `velocity` of a body or of particles.
    Velocity,
    /// `gravity` of particles.
    Gravity,
}

impl Field {
    /// The name of the property.
    pub fn name(self) -> &'static str {
        match self {
            Field::Position => "position",
            Field::GlobalPosition => "global_position",
            Field::Scale => "scale",
            Field::Rotation => "rotation",
            Field::Direction => "direction",
            Field::Size => "size",
            Field::Velocity => "velocity",
            Field::Gravity => "gravity",
        }
    }
}

/// What a script's vector object refers to: its own value, or a property of a node, which changes
/// with the node (`node.position.x += 1` moves it). `.copy()` is `VecRef::owned(v.get(shared))`.
#[derive(Debug, Clone)]
pub enum VecRef {
    /// A vector of its own.
    Owned(Cell<Vector>),
    /// A property of a node, which the view keeps alive.
    Node {
        /// The node.
        node: Rc<NodeHandle>,
        /// The property.
        field: Field,
    },
}

impl VecRef {
    /// A vector of its own.
    pub fn owned(value: Vector) -> Self {
        VecRef::Owned(Cell::new(value))
    }

    /// The value now.
    pub fn get(&self, shared: &Shared) -> ApiResult<Vector> {
        match self {
            VecRef::Owned(value) => Ok(value.get()),
            VecRef::Node { node, field } => crate::node::vector(shared, node.id(), *field),
        }
    }

    /// Changes the value: of the node, for a view. The length must be the same.
    pub fn set(&self, shared: &Shared, value: Vector) -> ApiResult<()> {
        match self {
            VecRef::Owned(own) => {
                let was = own.get();
                if was.len() != value.len() {
                    return Err(ApiError::type_error(format!(
                        "a {} cannot take a {}",
                        was.type_name(),
                        value.type_name()
                    )));
                }
                own.set(value);
                Ok(())
            }
            VecRef::Node { node, field } => {
                crate::node::set_vector(shared, node.id(), *field, value)
            }
        }
    }

    /// Writes one component: `v.x = 3`.
    pub fn set_component(&self, shared: &Shared, index: usize, value: f64) -> ApiResult<()> {
        let now = self.get(shared)?;
        self.set(shared, now.with(index, value))
    }

    /// What a tween of an attribute of this object animates, when it is a view: tweening
    /// `node.position.x` and another read of `node.position` are the same target. `None` for a vector
    /// of its own, which the host identifies.
    pub fn target_key(&self) -> Option<TargetKey> {
        match self {
            VecRef::Owned(_) => None,
            VecRef::Node { node, field } => Some(TargetKey(node.id().to_bits(), 1 + *field as u32)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    fn v2(x: f64, y: f64) -> Vector {
        Vector::V2(DVec2::new(x, y))
    }

    #[test]
    fn operators_work_on_each_component() {
        let a = v2(6.0, 8.0);
        let both = |op, b| Vector::binary(op, Operand::Vector(a), b);
        assert_eq!(
            both(Op::Add, Operand::Vector(v2(1.0, 2.0))),
            Ok(v2(7.0, 10.0))
        );
        assert_eq!(both(Op::Sub, Operand::Scalar(1.0)), Ok(v2(5.0, 7.0)));
        assert_eq!(
            both(Op::Mul, Operand::Vector(v2(2.0, 0.5))),
            Ok(v2(12.0, 4.0))
        );
        assert_eq!(both(Op::Div, Operand::Scalar(2.0)), Ok(v2(3.0, 4.0)));
        assert_eq!(
            Vector::binary(Op::Sub, Operand::Scalar(10.0), Operand::Vector(a)),
            Ok(v2(4.0, 2.0))
        );
        let error = both(Op::Div, Operand::Vector(v2(1.0, 0.0))).unwrap_err();
        assert_eq!(error.kind, ErrorKind::ZeroDivision);
        let error = both(Op::Add, Operand::Vector(Vector::V3(DVec3::ONE))).unwrap_err();
        assert_eq!(
            error.to_string(),
            "TypeError: unsupported operand type(s) for +: 'vec2' and 'vec3'"
        );
        assert!(Vector::binary(Op::Add, Operand::Scalar(1.0), Operand::Scalar(1.0)).is_err());
        assert_eq!(a.negated(), v2(-6.0, -8.0));
    }

    #[test]
    fn lengths_and_directions() {
        let a = v2(3.0, 4.0);
        assert_eq!((a.length(), a.length_sq()), (5.0, 25.0));
        assert_eq!(a.normalized(), v2(0.6, 0.8));
        assert_eq!(v2(0.0, 0.0).normalized(), v2(0.0, 0.0));
        assert_eq!(v2(f64::INFINITY, 1.0).normalized(), v2(0.0, 0.0));
        assert_eq!(v2(3e300, 4e300).length(), 5e300);
        assert_eq!(a.dot(v2(1.0, 1.0)), Ok(7.0));
        assert_eq!(a.distance(v2(0.0, 0.0)), Ok(5.0));
        assert_eq!(a.lerp(v2(5.0, 0.0), 0.5), Ok(v2(4.0, 2.0)));
        assert_eq!(
            Vector::V3(DVec3::X).cross(Vector::V3(DVec3::Y)),
            Ok(Vector::V3(DVec3::Z))
        );
        assert!(a.cross(a).is_err() && a.dot(Vector::V3(DVec3::X)).is_err());
        assert_eq!(v2(0.0, 1.0).angle(), Ok(std::f64::consts::FRAC_PI_2));
        let turned = v2(1.0, 0.0).rotated(std::f64::consts::PI).unwrap();
        assert!(turned.distance(v2(-1.0, 0.0)).unwrap() < 1e-12);
        assert!(Vector::V3(DVec3::X).angle().is_err());
    }

    #[test]
    fn construction() {
        let n = Operand::Scalar;
        assert_eq!(Vector::construct(2, &[]), Ok(v2(0.0, 0.0)));
        assert_eq!(Vector::construct(2, &[n(1.0), n(2.0)]), Ok(v2(1.0, 2.0)));
        let copy = Vector::construct(2, &[Operand::Vector(v2(3.0, 4.0))]);
        assert_eq!(copy, Ok(v2(3.0, 4.0)));
        assert_eq!(
            Vector::construct(3, &[n(1.0)]).unwrap_err().message,
            "vec3() takes no arguments, 3 numbers or a vec3"
        );
        assert!(Vector::construct(3, &[Operand::Vector(v2(0.0, 0.0))]).is_err());
        assert!(Vector::construct(2, &[n(1.0), Operand::Vector(v2(0.0, 0.0))]).is_err());
    }

    #[test]
    fn components_swizzles_and_repr() {
        let v = Vector::V3(DVec3::new(1.0, 2.5, -3.0));
        assert_eq!(v.repr(), "vec3(1.0, 2.5, -3.0)");
        assert_eq!(v.components(), [1.0, 2.5, -3.0]);
        assert_eq!((v.get(0), v.get(-1)), (Ok(1.0), Ok(-3.0)));
        assert!(v.get(3).is_err() && v.get(-4).is_err());
        assert_eq!(v.swizzle("y"), Some(Operand::Scalar(2.5)));
        assert_eq!(v.swizzle("xz"), Some(Operand::Vector(v2(1.0, -3.0))));
        assert_eq!(v.swizzle("w"), None);
        assert_eq!(v.swizzle("xyzxy"), None);
        assert_eq!(v.swizzle("length"), None);
        assert_eq!(v.with(1, 0.0).repr(), "vec3(1.0, 0.0, -3.0)");
    }
}
