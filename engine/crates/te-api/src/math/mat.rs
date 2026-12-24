//! `mat4`: a 4 by 4 matrix that transforms column vectors (`m @ v`).

use glam::{DMat4, DQuat, DVec3, DVec4};

use crate::error::{ApiError, ApiResult};
use crate::math::funcs::float_repr;

/// `mat4.translation(v)`.
pub fn translation(v: DVec3) -> DMat4 {
    DMat4::from_translation(v)
}

/// `mat4.rotation(q)`.
pub fn rotation(q: DQuat) -> DMat4 {
    DMat4::from_quat(q)
}

/// `mat4.perspective(fov_y, aspect, near, far)`, with the vertical field of view in radians: a
/// right-handed view that looks towards -Z, to a cube from -1 to 1.
pub fn perspective(fov_y: f64, aspect: f64, near: f64, far: f64) -> ApiResult<DMat4> {
    let valid = fov_y > 0.0
        && fov_y < std::f64::consts::PI
        && aspect > 0.0
        && near > 0.0
        && far > near
        && aspect.is_finite()
        && far.is_finite();
    if !valid {
        return Err(ApiError::value(
            "mat4.perspective: needs 0 < fov_y < pi, aspect > 0 and 0 < near < far",
        ));
    }
    Ok(glam::dcamera::rh::proj::opengl::perspective(
        fov_y, aspect, near, far,
    ))
}

/// `.inverse()`.
pub fn inverse(m: DMat4) -> ApiResult<DMat4> {
    let determinant = m.determinant();
    if !(determinant.is_finite() && determinant != 0.0) {
        return Err(ApiError::value("mat4.inverse: this matrix has no inverse"));
    }
    Ok(m.inverse())
}

/// `m @ vec3`: the point moved by the matrix (and divided by `w`, for a projection).
pub fn transform_point(m: DMat4, p: DVec3) -> DVec3 {
    let v: DVec4 = m * p.extend(1.0);
    if v.w == 1.0 || v.w == 0.0 {
        v.truncate()
    } else {
        v.truncate() / v.w
    }
}

/// `repr(m)`: the four rows.
pub fn repr(m: DMat4) -> String {
    let rows: Vec<String> = (0..4)
        .map(|row| {
            let [a, b, c, d] = m.row(row).to_array().map(float_repr);
            format!("({a}, {b}, {c}, {d})")
        })
        .collect();
    format!("mat4({})", rows.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms() {
        let m = translation(DVec3::new(1.0, 2.0, 3.0));
        assert_eq!(transform_point(m, DVec3::ZERO), DVec3::new(1.0, 2.0, 3.0));
        let back = inverse(m).unwrap();
        assert_eq!(transform_point(back * m, DVec3::X), DVec3::X);
        assert!(inverse(DMat4::ZERO).is_err());
        let p = perspective(std::f64::consts::FRAC_PI_2, 2.0, 1.0, 10.0).unwrap();
        let near = transform_point(p, DVec3::new(2.0, 1.0, -1.0));
        assert!(near.distance(DVec3::new(1.0, 1.0, -1.0)) < 1.0e-9, "{near}");
        assert!(perspective(1.0, 1.0, 5.0, 1.0).is_err());
        assert!(repr(m).starts_with("mat4((1.0, 0.0, 0.0, 1.0), (0.0, 1.0, 0.0, 2.0),"));
    }
}
