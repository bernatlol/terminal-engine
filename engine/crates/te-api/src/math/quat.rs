//! `quat`: a rotation in 3D.

use glam::{DMat3, DQuat, DVec3, EulerRot};

use crate::error::{ApiError, ApiResult};
use crate::math::funcs::float_repr;

/// `quat(x, y, z, w)`, made of length 1. `quat()` is the identity.
pub fn quat(x: f64, y: f64, z: f64, w: f64) -> ApiResult<DQuat> {
    let raw = DQuat::from_xyzw(x, y, z, w);
    let length = raw.length();
    if !(length.is_finite() && length > 1.0e-12) {
        return Err(ApiError::value("quat: these numbers are not a rotation"));
    }
    Ok(raw.normalize())
}

/// `quat.from_euler(x, y, z)`: around Y first, then X, then Z, as the rotation of a `Node3D` and of
/// `Camera3D`.
pub fn from_euler(x: f64, y: f64, z: f64) -> DQuat {
    DQuat::from_euler(EulerRot::YXZ, y, x, z)
}

/// The Euler angles `(x, y, z)` of a rotation, in the order of [`from_euler`].
pub fn to_euler(q: DQuat) -> DVec3 {
    let (y, x, z) = q.to_euler(EulerRot::YXZ);
    DVec3::new(x, y, z)
}

/// `quat.look_at(dir, up)`: the rotation that turns forward (-Z) to `dir`, with `up` upwards. When
/// `dir` is along `up`, another up is taken.
pub fn look_at(dir: DVec3, up: DVec3) -> ApiResult<DQuat> {
    let forward = dir
        .try_normalize()
        .ok_or_else(|| ApiError::value("quat.look_at: the direction must not be zero"))?;
    let right = forward
        .cross(up)
        .try_normalize()
        .filter(|_| forward.cross(up).length() > 1.0e-9)
        .unwrap_or_else(|| {
            let other = if forward.z.abs() < 0.9 {
                DVec3::Z
            } else {
                DVec3::X
            };
            forward.cross(other).normalize()
        });
    let up = right.cross(forward);
    Ok(DQuat::from_mat3(&DMat3::from_cols(right, up, -forward)).normalize())
}

/// `.slerp(o, t)`.
pub fn slerp(a: DQuat, b: DQuat, t: f64) -> DQuat {
    a.slerp(b, t).normalize()
}

/// `repr(q)`: `quat(0.0, 0.0, 0.0, 1.0)`.
pub fn repr(q: DQuat) -> String {
    let [x, y, z, w] = q.to_array().map(float_repr);
    format!("quat({x}, {y}, {z}, {w})")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: DVec3, b: DVec3) -> bool {
        a.distance(b) < 1.0e-9
    }

    #[test]
    fn rotations() {
        assert_eq!(quat(0.0, 0.0, 0.0, 2.0), Ok(DQuat::IDENTITY));
        assert!(quat(0.0, 0.0, 0.0, 0.0).is_err() && quat(f64::NAN, 0.0, 0.0, 1.0).is_err());
        assert_eq!(repr(DQuat::IDENTITY), "quat(0.0, 0.0, 0.0, 1.0)");
        // A quarter turn around Y takes forward to the left.
        let turn = from_euler(0.0, std::f64::consts::FRAC_PI_2, 0.0);
        assert!(close(turn * DVec3::NEG_Z, DVec3::NEG_X));
        assert!(close(
            to_euler(turn),
            DVec3::new(0.0, std::f64::consts::FRAC_PI_2, 0.0)
        ));
        let half = slerp(DQuat::IDENTITY, turn, 0.5);
        assert!(close(
            to_euler(half),
            DVec3::new(0.0, std::f64::consts::FRAC_PI_4, 0.0)
        ));
    }

    #[test]
    fn looking_at() {
        for dir in [
            DVec3::new(3.0, 1.0, -2.0),
            DVec3::X,
            DVec3::Y,
            DVec3::NEG_Y,
            DVec3::Z,
        ] {
            let q = look_at(dir, DVec3::Y).unwrap();
            assert!(close(q * DVec3::NEG_Z, dir.normalize()), "{dir}");
            assert!((q.length() - 1.0).abs() < 1.0e-9);
        }
        // Level: the right of a camera that looks aside stays flat.
        let q = look_at(DVec3::new(1.0, 0.5, 0.0), DVec3::Y).unwrap();
        assert!((q * DVec3::X).y.abs() < 1.0e-9);
        assert!(look_at(DVec3::ZERO, DVec3::Y).is_err());
    }
}
