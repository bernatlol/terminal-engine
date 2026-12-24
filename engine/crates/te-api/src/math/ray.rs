//! A ray, such as the one `Camera3D.screen_to_ray` gives. It unpacks as `origin, direction`.

use glam::DVec3;

use crate::error::{ApiError, ApiResult};

/// A half line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where it starts.
    pub origin: DVec3,
    /// Where it goes, of length 1.
    pub direction: DVec3,
}

impl Ray {
    /// A ray towards `direction`, which must not be zero.
    pub fn new(origin: DVec3, direction: DVec3) -> ApiResult<Self> {
        let direction = direction
            .try_normalize()
            .ok_or_else(|| ApiError::value("a ray needs a direction"))?;
        Ok(Ray { origin, direction })
    }

    /// `.at(t)`: the point `t` units along it.
    pub fn at(self, t: f64) -> DVec3 {
        self.origin + self.direction * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_along_a_ray() {
        let ray = Ray::new(DVec3::X, DVec3::new(0.0, 0.0, -5.0)).unwrap();
        assert_eq!(ray.direction, DVec3::NEG_Z);
        assert_eq!(ray.at(2.0), DVec3::new(1.0, 0.0, -2.0));
        assert!(Ray::new(DVec3::ZERO, DVec3::ZERO).is_err());
    }
}
