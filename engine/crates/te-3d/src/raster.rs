//! Which pixels a triangle covers: edge functions in fixed point with the top-left rule.
//!
//! A pixel belongs to a triangle when its center is inside it. A center that lies exactly on an edge
//! belongs to the triangle only if that is a top or a left edge, so two triangles that share an edge
//! never leave a crack and never both draw a pixel. All of it is integer arithmetic.

use glam::Vec2;

/// Steps per pixel of the fixed point coordinates.
const SUB: i64 = 256;
/// Coordinates farther than this many pixels are rejected: clipping keeps them well inside.
const LIMIT: f32 = 1_000_000.0;

/// A triangle ready to be filled.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Triangle {
    /// Edge function `i`, of the edge opposite vertex `i`: `a·x + b·y + c >= 0` inside.
    a: [i64; 3],
    b: [i64; 3],
    c: [i64; 3],
    /// -1 for the edges that do not own the centers lying on them.
    bias: [i64; 3],
    inv_area: f32,
    /// Pixels to look at, `[x0, y0, x1, y1)`, within the picture.
    bounds: [i32; 4],
}

impl Triangle {
    /// Sets up the triangle with corners `points`, in pixels with Y down, on a picture of `width` ×
    /// `height`. `None` if it covers no pixel center.
    ///
    /// The second value is `true` if the triangle shows its front (its corners go counter-clockwise
    /// on screen). In that case corners 1 and 2 have been exchanged, and whatever goes with them must
    /// be exchanged too.
    pub(crate) fn new(points: [Vec2; 3], width: u32, height: u32) -> Option<(Self, bool)> {
        if points
            .iter()
            .any(|p| !(p.x.abs() < LIMIT && p.y.abs() < LIMIT))
        {
            return None;
        }
        let snap = |v: f32| (v * SUB as f32).round() as i64;
        let mut x = points.map(|p| snap(p.x));
        let mut y = points.map(|p| snap(p.y));
        let mut area = (x[1] - x[0]) * (y[2] - y[0]) - (y[1] - y[0]) * (x[2] - x[0]);
        if area == 0 {
            return None;
        }
        // With Y down, a triangle that looks counter-clockwise has a negative area.
        let front = area < 0;
        if front {
            x.swap(1, 2);
            y.swap(1, 2);
            area = -area;
        }
        // First and one past the last pixel whose center is within the extremes.
        let first = |v: i64| (v - SUB / 2 + SUB - 1).div_euclid(SUB);
        let past = |v: i64| (v - SUB / 2).div_euclid(SUB) + 1;
        let low = |v: [i64; 3]| v[0].min(v[1]).min(v[2]);
        let high = |v: [i64; 3]| v[0].max(v[1]).max(v[2]);
        let bounds = [
            first(low(x)).clamp(0, i64::from(width)) as i32,
            first(low(y)).clamp(0, i64::from(height)) as i32,
            past(high(x)).clamp(0, i64::from(width)) as i32,
            past(high(y)).clamp(0, i64::from(height)) as i32,
        ];
        if bounds[0] >= bounds[2] || bounds[1] >= bounds[3] {
            return None;
        }
        let mut triangle = Self {
            a: [0; 3],
            b: [0; 3],
            c: [0; 3],
            bias: [0; 3],
            inv_area: 1.0 / area as f32,
            bounds,
        };
        for i in 0..3 {
            let (p, q) = ((i + 1) % 3, (i + 2) % 3);
            let a = y[p] - y[q];
            let b = x[q] - x[p];
            // With a positive area and Y down, a left edge goes up and a top edge goes right.
            let top_left = a > 0 || (a == 0 && b > 0);
            triangle.a[i] = a;
            triangle.b[i] = b;
            triangle.bias[i] = if top_left { 0 } else { -1 };
            triangle.c[i] = -(a * x[p] + b * y[p]) + triangle.bias[i];
        }
        Some((triangle, front))
    }

    /// Pixels the triangle can cover, `[x0, y0, x1, y1)`.
    pub(crate) fn bounds(&self) -> [i32; 4] {
        self.bounds
    }

    /// How the weights of corners 1 and 2 change from one pixel to the next: to the right, and down.
    pub(crate) fn weight_steps(&self) -> (Vec2, Vec2) {
        let step = |v: i64| (v * SUB) as f32 * self.inv_area;
        (
            Vec2::new(step(self.a[1]), step(self.a[2])),
            Vec2::new(step(self.b[1]), step(self.b[2])),
        )
    }

    /// Calls `visit(x, y, l1, l2)` for every covered pixel inside `region`, where `l1` and `l2` are
    /// the weights of corners 1 and 2 at its center (that of corner 0 is `1 - l1 - l2`).
    #[inline]
    pub(crate) fn cover(&self, region: [i32; 4], mut visit: impl FnMut(i32, i32, f32, f32)) {
        let x0 = region[0].max(self.bounds[0]);
        let y0 = region[1].max(self.bounds[1]);
        let x1 = region[2].min(self.bounds[2]);
        let y1 = region[3].min(self.bounds[3]);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let px = i64::from(x0) * SUB + SUB / 2;
        let py = i64::from(y0) * SUB + SUB / 2;
        let mut row = [0, 1, 2].map(|i| self.a[i] * px + self.b[i] * py + self.c[i]);
        let right = self.a.map(|a| a * SUB);
        let down = self.b.map(|b| b * SUB);
        for y in y0..y1 {
            let mut e = row;
            for x in x0..x1 {
                if (e[0] | e[1] | e[2]) >= 0 {
                    let l1 = (e[1] - self.bias[1]) as f32 * self.inv_area;
                    let l2 = (e[2] - self.bias[2]) as f32 * self.inv_area;
                    visit(x, y, l1, l2);
                }
                e[0] += right[0];
                e[1] += right[1];
                e[2] += right[2];
            }
            row[0] += down[0];
            row[1] += down[1];
            row[2] += down[2];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many times each pixel of a `w` × `h` picture is covered: fronts count 1, backs -1.
    fn coverage(triangles: &[[Vec2; 3]], w: u32, h: u32) -> Vec<i32> {
        let mut count = vec![0; (w * h) as usize];
        for &points in triangles {
            if let Some((triangle, front)) = Triangle::new(points, w, h) {
                triangle.cover([0, 0, w as i32, h as i32], |x, y, l1, l2| {
                    count[(y as u32 * w + x as u32) as usize] += if front { 1 } else { -1 };
                    assert!((-1e-3..=1.001).contains(&l1) && (-1e-3..=1.001).contains(&l2));
                });
            }
        }
        count
    }

    /// A simple repeatable source of numbers from 0 to 1.
    fn random(seed: &mut u64) -> f32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed % 10_000) as f32 / 10_000.0
    }

    /// Triangles that fill the rectangle from (-3, -3) past the picture, with inner corners moved
    /// around by `jitter` of a cell. `exact` puts them on half pixels, where the top-left rule has
    /// to decide.
    fn mesh(w: u32, h: u32, cells: u32, jitter: f32, exact: bool, seed: u64) -> Vec<[Vec2; 3]> {
        let mut seed = seed;
        let step = Vec2::new(w as f32 + 6.0, h as f32 + 6.0) / cells as f32;
        let mut points = Vec::new();
        for j in 0..=cells {
            for i in 0..=cells {
                let mut p = Vec2::new(i as f32, j as f32) * step - Vec2::splat(3.0);
                if i > 0 && i < cells && j > 0 && j < cells {
                    p += (Vec2::new(random(&mut seed), random(&mut seed)) - 0.5) * step * jitter;
                }
                if exact {
                    p = (p * 2.0).round() / 2.0;
                }
                points.push(p);
            }
        }
        let mut triangles = Vec::new();
        for j in 0..cells {
            for i in 0..cells {
                let a = (j * (cells + 1) + i) as usize;
                let (b, c, d) = (a + 1, a + cells as usize + 2, a + cells as usize + 1);
                // Either diagonal, all going the same way round.
                if (i + j) % 2 == 0 {
                    triangles.push([points[a], points[b], points[c]]);
                    triangles.push([points[a], points[c], points[d]]);
                } else {
                    triangles.push([points[a], points[b], points[d]]);
                    triangles.push([points[b], points[c], points[d]]);
                }
            }
        }
        triangles
    }

    #[test]
    fn a_mesh_covers_every_pixel_exactly_once() {
        for seed in 1..80 {
            let cells = 1 + seed as u32 % 13;
            // Up to 0.4 of a cell no triangle can fold over, so each pixel is drawn exactly once.
            // With more, some fold: the folds then cancel out, and there is still no hole.
            for (jitter, exact) in [
                (0.4, false),
                (0.0, false),
                (0.0, true),
                (0.9, false),
                (0.8, true),
            ] {
                let triangles = mesh(64, 48, cells, jitter, exact, seed * 7919);
                let count = coverage(&triangles, 64, 48);
                let wrong = count.iter().filter(|&&n| n != -1).count();
                assert_eq!(wrong, 0, "seed {seed} jitter {jitter} exact {exact}");
            }
        }
    }

    #[test]
    fn a_fan_of_slivers_has_no_cracks() {
        let center = Vec2::new(32.5, 32.5);
        let around: Vec<Vec2> = (0..=997)
            .map(|i| {
                let angle = (i % 997) as f32 / 997.0 * std::f32::consts::TAU;
                center + Vec2::new(angle.cos(), angle.sin()) * 100.0
            })
            .collect();
        let triangles: Vec<[Vec2; 3]> = around
            .windows(2)
            .map(|pair| [center, pair[0], pair[1]])
            .collect();
        let count = coverage(&triangles, 64, 64);
        assert!(count.iter().all(|&n| n == count[0] && n.abs() == 1));
    }

    #[test]
    fn facing_and_degenerate_triangles() {
        let p = |x, y| Vec2::new(x, y);
        // Counter-clockwise as seen on screen (Y down): the front.
        let ccw = [p(0.0, 0.0), p(0.0, 8.0), p(8.0, 8.0)];
        assert!(Triangle::new(ccw, 16, 16).unwrap().1);
        assert!(!Triangle::new([ccw[0], ccw[2], ccw[1]], 16, 16).unwrap().1);
        let line = [p(0.0, 0.0), p(4.0, 4.0), p(8.0, 8.0)];
        assert!(Triangle::new(line, 16, 16).is_none());
        let outside = [p(20.0, 0.0), p(20.0, 8.0), p(30.0, 8.0)];
        assert!(Triangle::new(outside, 16, 16).is_none());
        let broken = [p(f32::NAN, 0.0), p(0.0, 8.0), p(8.0, 8.0)];
        assert!(Triangle::new(broken, 16, 16).is_none());
    }
}
