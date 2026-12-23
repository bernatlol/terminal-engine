//! Cutting triangles and lines at the near plane, and at a wide guard band around the picture.
//!
//! The point where an edge crosses a plane is always computed from the corner that is inside towards
//! the one that is outside. Two triangles that share an edge therefore get exactly the same point,
//! and no crack can appear along the cut.

use glam::{Vec2, Vec3, Vec4};

/// How far past the edges of the picture a triangle may reach before it is cut, in half pictures.
const GUARD: f32 = 4.0;

/// Corners a triangle can have after being cut by the five planes.
const MAX_CORNERS: usize = 8;

/// A vertex on its way from the mesh to the picture.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Vertex {
    /// Clip coordinates: depth goes from 0 to `w`.
    pub(crate) clip: Vec4,
    pub(crate) world: Vec3,
    pub(crate) normal: Vec3,
    pub(crate) uv: Vec2,
    /// Vertex color, as factors.
    pub(crate) color: Vec3,
    /// How much of the second and third corners of the whole triangle this point is, set for the
    /// triangles that need to know after they are cut.
    pub(crate) weights: Vec2,
}

impl Vertex {
    #[inline]
    fn between(a: &Vertex, b: &Vertex, t: f32) -> Vertex {
        Vertex {
            clip: a.clip + (b.clip - a.clip) * t,
            world: a.world + (b.world - a.world) * t,
            normal: a.normal + (b.normal - a.normal) * t,
            uv: a.uv + (b.uv - a.uv) * t,
            color: a.color + (b.color - a.color) * t,
            weights: a.weights + (b.weights - a.weights) * t,
        }
    }
}

/// How far inside plane `plane` a point is: negative means outside.
#[inline]
fn distance(clip: Vec4, plane: usize) -> f32 {
    match plane {
        0 => clip.z,
        1 => GUARD * clip.w + clip.x,
        2 => GUARD * clip.w - clip.x,
        3 => GUARD * clip.w + clip.y,
        _ => GUARD * clip.w - clip.y,
    }
}

/// `true` if the whole triangle is on the outer side of one face of the view volume.
#[inline]
pub(crate) fn invisible(corners: [Vec4; 3]) -> bool {
    let all = |outside: fn(Vec4) -> bool| corners.iter().all(|&c| outside(c));
    all(|c| c.z < 0.0)
        || all(|c| c.z > c.w)
        || all(|c| c.x < -c.w)
        || all(|c| c.x > c.w)
        || all(|c| c.y < -c.w)
        || all(|c| c.y > c.w)
}

/// A convex polygon of up to [`MAX_CORNERS`] vertices.
pub(crate) struct Polygon {
    corners: [Vertex; MAX_CORNERS],
    count: usize,
}

impl Polygon {
    pub(crate) fn corners(&self) -> &[Vertex] {
        &self.corners[..self.count]
    }

    fn push(&mut self, vertex: Vertex) {
        if self.count < MAX_CORNERS {
            self.corners[self.count] = vertex;
            self.count += 1;
        }
    }
}

/// The part of the triangle that may be drawn, or an empty polygon.
pub(crate) fn clip_triangle(triangle: &[Vertex; 3]) -> Polygon {
    let mut polygon = Polygon {
        corners: [Vertex::default(); MAX_CORNERS],
        count: 0,
    };
    for &v in triangle {
        polygon.push(v);
    }
    for plane in 0..5 {
        if polygon
            .corners()
            .iter()
            .all(|v| distance(v.clip, plane) >= 0.0)
        {
            continue;
        }
        let mut next = Polygon {
            corners: polygon.corners,
            count: 0,
        };
        let corners = polygon.corners();
        for (i, current) in corners.iter().enumerate() {
            let following = &corners[(i + 1) % corners.len()];
            let here = distance(current.clip, plane);
            let there = distance(following.clip, plane);
            if here >= 0.0 {
                next.push(*current);
            }
            if (here >= 0.0) != (there >= 0.0) {
                let (inside, outside, di, dout) = if here >= 0.0 {
                    (current, following, here, there)
                } else {
                    (following, current, there, here)
                };
                next.push(Vertex::between(inside, outside, di / (di - dout)));
            }
        }
        polygon = next;
        if polygon.count < 3 {
            polygon.count = 0;
            break;
        }
    }
    polygon
}

/// The part of the segment that may be drawn.
pub(crate) fn clip_line(mut a: Vec4, mut b: Vec4) -> Option<(Vec4, Vec4)> {
    for plane in 0..5 {
        let (da, db) = (distance(a, plane), distance(b, plane));
        match (da >= 0.0, db >= 0.0) {
            (true, true) => {}
            (false, false) => return None,
            (true, false) => b = a + (b - a) * (da / (da - db)),
            (false, true) => a = b + (a - b) * (db / (db - da)),
        }
    }
    Some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(x: f32, y: f32, z: f32, w: f32) -> Vertex {
        Vertex {
            clip: Vec4::new(x, y, z, w),
            ..Vertex::default()
        }
    }

    #[test]
    fn both_sides_of_a_shared_edge_are_cut_at_the_same_point() {
        let a = vertex(0.3, 0.1, 0.7, 1.3);
        let b = vertex(-0.9, 0.55, -0.31, 0.21);
        let left = vertex(-1.0, -1.0, 0.5, 1.0);
        let right = vertex(1.0, 1.0, 0.5, 1.0);
        let cut = |p: &Polygon| {
            p.corners()
                .iter()
                .map(|v| v.clip)
                .filter(|c| c.z.abs() < 1e-6)
                .collect::<Vec<_>>()
        };
        let one = clip_triangle(&[a, b, left]);
        let other = clip_triangle(&[b, a, right]);
        let shared = cut(&one).into_iter().filter(|c| cut(&other).contains(c));
        assert_eq!(shared.count(), 1);
    }

    #[test]
    fn what_is_behind_the_near_plane_is_cut_away() {
        let behind = [
            vertex(0.0, 0.0, -1.0, -0.5),
            vertex(1.0, 0.0, -1.0, -0.5),
            vertex(0.0, 1.0, -1.0, -0.5),
        ];
        assert!(clip_triangle(&behind).corners().is_empty());
        let mut crossing = behind;
        crossing[0] = vertex(0.0, 0.0, 1.0, 2.0);
        let polygon = clip_triangle(&crossing);
        assert_eq!(polygon.corners().len(), 3);
        assert!(polygon.corners().iter().all(|v| v.clip.z >= -1e-6));
        assert!(clip_line(behind[0].clip, behind[1].clip).is_none());
        let (a, b) = clip_line(crossing[0].clip, crossing[1].clip).unwrap();
        assert!(a.z >= 0.0 && b.z.abs() < 1e-6);
    }
}
