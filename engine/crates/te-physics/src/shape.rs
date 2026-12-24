//! Shapes and the plain questions about two of them: do they overlap, and which way out.

use glam::DVec3;

/// Half the depth of a 2D shape along Z: far more than any 2D world, so Z never takes part.
pub const PLANE_DEPTH: f64 = 1.0e9;

/// A half space: the points `x` with `normal · (x - center) <= offset` are kept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    /// Unit vector pointing out of the solid.
    pub normal: DVec3,
    /// Distance from the center of the shape to the plane, along the normal.
    pub offset: f64,
}

/// A collision shape: all points within `radius` of an axis-aligned box of half size `half`,
/// optionally cut by a plane (a ramp).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// Half the size of the box in the middle.
    pub half: DVec3,
    /// How far the shape reaches around that box.
    pub radius: f64,
    /// Cuts a part of the box away. Only meant for things that do not move, with radius 0.
    pub cut: Option<Plane>,
}

/// A length that is zero instead of negative or not a number.
fn size(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

impl Shape {
    fn rounded(half: DVec3, radius: f64) -> Self {
        Self {
            half,
            radius,
            cut: None,
        }
    }

    /// A single point: a ray is the sweep of one.
    pub fn point() -> Self {
        Self::rounded(DVec3::ZERO, 0.0)
    }

    /// Whether the shape has no size at all (in 2D, its endless depth does not count).
    pub fn is_empty(&self) -> bool {
        self.radius == 0.0
            && self.half.x == 0.0
            && self.half.y == 0.0
            && (self.half.z == 0.0 || self.half.z == PLANE_DEPTH)
    }

    /// A 2D rectangle of `width` × `height`.
    pub fn rect(width: f64, height: f64) -> Self {
        let half = DVec3::new(size(width) * 0.5, size(height) * 0.5, PLANE_DEPTH);
        Self::rounded(half, 0.0)
    }

    /// A 2D circle.
    pub fn circle(radius: f64) -> Self {
        Self::rounded(DVec3::new(0.0, 0.0, PLANE_DEPTH), size(radius))
    }

    /// A 3D box of the given full size.
    pub fn cuboid(extent: DVec3) -> Self {
        let half = DVec3::new(size(extent.x), size(extent.y), size(extent.z)) * 0.5;
        Self::rounded(half, 0.0)
    }

    /// A 3D sphere.
    pub fn sphere(radius: f64) -> Self {
        Self::rounded(DVec3::ZERO, size(radius))
    }

    /// A capsule standing along Y, `height` tall from end to end. In 3D.
    pub fn capsule(radius: f64, height: f64) -> Self {
        let radius = size(radius);
        let straight = (size(height) * 0.5 - radius).max(0.0);
        Self::rounded(DVec3::new(0.0, straight, 0.0), radius)
    }

    /// The same capsule in a 2D world.
    pub fn capsule_2d(radius: f64, height: f64) -> Self {
        let mut shape = Self::capsule(radius, height);
        shape.half.z = PLANE_DEPTH;
        shape
    }

    /// A box cut along a diagonal: its top face rises towards `toward`. `up` and `toward` are
    /// axis directions (in 2D, up is -Y). `extent` is the full size of the box; a zero Z means a
    /// 2D ramp.
    pub fn ramp(extent: DVec3, up: DVec3, toward: DVec3) -> Self {
        let mut shape = if extent.z == 0.0 {
            Self::rect(extent.x, extent.y)
        } else {
            Self::cuboid(extent)
        };
        let rise = shape.half.dot(up.abs());
        let run = shape.half.dot(toward.abs());
        let normal = (up * run - toward * rise).normalize_or_zero();
        if normal != DVec3::ZERO {
            shape.cut = Some(Plane {
                normal,
                offset: 0.0,
            });
        }
        shape
    }

    /// Half the size of the box around the whole shape.
    pub fn extent(&self) -> DVec3 {
        self.half + DVec3::splat(self.radius)
    }

    /// How deep a shape of this kind at `position` is inside `other` at `at`, and the direction
    /// that takes it out. `None` if they do not overlap (touching is not overlapping).
    pub fn overlap(&self, position: DVec3, other: &Shape, at: DVec3) -> Option<(f64, DVec3)> {
        crate::cast::penetration(self, position - at, other)
    }
}
