//! The geometry: how far a moving shape gets before it meets another one.
//!
//! Both questions are reduced to a point against the other shape grown by the moving one (their
//! Minkowski sum), which is again a box with a radius.

use glam::DVec3;

use crate::shape::{Plane, Shape};

/// Overlaps shallower than this are touching.
const TOUCHING: f64 = 1.0e-9;

/// A point about to meet a surface.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    /// Part of the movement done before the contact, from 0 to 1.
    pub t: f64,
    /// Outward normal of the surface there.
    pub normal: DVec3,
}

/// The planes of a cut shape grown by `moving`. Edges are kept sharp.
fn planes(moving: &Shape, still: &Shape, cut: Plane) -> [Plane; 7] {
    let half = still.half + moving.half + DVec3::splat(moving.radius + still.radius);
    let grown = cut.offset + cut.normal.abs().dot(moving.half) + moving.radius;
    let side = |normal: DVec3| Plane {
        normal,
        offset: half.dot(normal.abs()),
    };
    [
        side(DVec3::X),
        side(DVec3::NEG_X),
        side(DVec3::Y),
        side(DVec3::NEG_Y),
        side(DVec3::Z),
        side(DVec3::NEG_Z),
        Plane {
            normal: cut.normal,
            offset: grown,
        },
    ]
}

/// Depth and way out of `moving` at `p` (relative to the center of `still`).
pub(crate) fn penetration(moving: &Shape, p: DVec3, still: &Shape) -> Option<(f64, DVec3)> {
    if !p.is_finite() {
        return None;
    }
    if let Some(cut) = still.cut {
        let mut best = (f64::INFINITY, DVec3::ZERO);
        for plane in planes(moving, still, cut) {
            let depth = plane.offset - plane.normal.dot(p);
            if depth < best.0 {
                best = (depth, plane.normal);
            }
        }
        return (best.0 > TOUCHING).then_some(best);
    }
    let half = moving.half + still.half;
    let radius = moving.radius + still.radius;
    let out = p - p.clamp(-half, half);
    let distance = out.length();
    if distance > 0.0 {
        let depth = radius - distance;
        return (depth > TOUCHING).then(|| (depth, out / distance));
    }
    // Inside the box in the middle: leave by the closest face.
    let mut best = (f64::INFINITY, DVec3::ZERO);
    for axis in 0..3 {
        let depth = half[axis] + radius - p[axis].abs();
        if depth < best.0 {
            let mut normal = DVec3::ZERO;
            normal[axis] = if p[axis] < 0.0 { -1.0 } else { 1.0 };
            best = (depth, normal);
        }
    }
    (best.0 > TOUCHING).then_some(best)
}

/// Keeps the earlier of two entries.
fn keep(best: &mut Option<Entry>, found: Option<Entry>) {
    if let Some(found) = found
        && best.is_none_or(|b| found.t < b.t)
    {
        *best = Some(found);
    }
}

/// Which face of each axis does not belong to a box, for a ray that runs exactly along it: a
/// direction from the center. Two boxes side by side share a face, which must belong to one of
/// them or rays would get through the seam. It is the high face, and on Y the top one, so that a
/// ray along a floor still misses it: -Y in 2D.
fn open_faces(planar: bool) -> DVec3 {
    DVec3::new(1.0, if planar { -1.0 } else { 1.0 }, 1.0)
}

/// Whether a ray running along an axis, `gap` inside the face of normal `normal`, misses the box.
/// `open` is given for a point only: a shape with size slides along both faces.
fn misses(gap: f64, normal: DVec3, open: Option<DVec3>) -> bool {
    match open {
        Some(open) if normal.dot(open) < 0.0 => gap < -TOUCHING,
        _ => gap <= TOUCHING,
    }
}

/// A segment from `p` along `d` entering the box of half size `half`.
fn against_box(p: DVec3, d: DVec3, half: DVec3, open: Option<DVec3>) -> Option<Entry> {
    let mut enter = f64::NEG_INFINITY;
    let mut leave = f64::INFINITY;
    let mut normal = DVec3::ZERO;
    for axis in 0..3 {
        if d[axis] == 0.0 {
            // Running along a face is not hitting it, except on a seam (see `open_faces`).
            let mut normal = DVec3::ZERO;
            for side in [-1.0, 1.0] {
                normal[axis] = side;
                // A box of no thickness has no inside, on either face.
                let open = open.filter(|_| half[axis] > 0.0);
                if misses(half[axis] - side * p[axis], normal, open) {
                    return None;
                }
            }
            continue;
        }
        let near = (-half[axis] * d[axis].signum() - p[axis]) / d[axis];
        let far = (half[axis] * d[axis].signum() - p[axis]) / d[axis];
        if near > enter {
            enter = near;
            normal = DVec3::ZERO;
            normal[axis] = -d[axis].signum();
        }
        leave = leave.min(far);
    }
    // A box of no thickness is entered and left at the same moment.
    let through = enter < leave || (enter == leave && half.dot(normal.abs()) == 0.0);
    (through && leave > 0.0 && (-TOUCHING..=1.0).contains(&enter)).then_some(Entry {
        t: enter.max(0.0),
        normal,
    })
}

/// A segment entering the ball of `radius` around the origin, looking only at the axes where
/// `mask` is 1: all of them for a sphere, two for a cylinder.
fn against_ball(p: DVec3, d: DVec3, radius: f64, mask: DVec3) -> Option<Entry> {
    let (p, d) = (p * mask, d * mask);
    let a = d.length_squared();
    let b = p.dot(d);
    if a == 0.0 || b >= 0.0 {
        return None;
    }
    // The closest approach gives a stable discriminant, also for long segments.
    let closest = p - d * (b / a);
    let room = radius * radius - closest.length_squared();
    if room <= 0.0 {
        return None;
    }
    let t = -b / a - (room / a).sqrt();
    (-1.0e-6..=1.0).contains(&t).then(|| {
        let t = t.max(0.0);
        Entry {
            t,
            normal: (p + d * t).normalize_or_zero(),
        }
    })
}

/// A segment entering the box of half size `half` grown by `radius`.
fn against_rounded(
    p: DVec3,
    d: DVec3,
    half: DVec3,
    radius: f64,
    open: Option<DVec3>,
) -> Option<Entry> {
    if radius <= 0.0 {
        return against_box(p, d, half, open);
    }
    let mut best = None;
    // The faces.
    for axis in 0..3 {
        let mut grown = half;
        grown[axis] += radius;
        // A face of no area is left to the edges and corners.
        if half[(axis + 1) % 3] > 0.0 && half[(axis + 2) % 3] > 0.0 {
            let entry = against_box(p, d, grown, None);
            keep(&mut best, entry.filter(|e| e.normal[axis] != 0.0));
        }
    }
    // The twelve edges: cylinders.
    for axis in 0..3 {
        if half[axis] <= 0.0 {
            continue;
        }
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut mask = DVec3::ONE;
        mask[axis] = 0.0;
        for (su, sv) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
            let mut center = DVec3::ZERO;
            center[u] = half[u] * su;
            center[v] = half[v] * sv;
            let entry = against_ball(p - center, d, radius, mask);
            keep(
                &mut best,
                entry.filter(|e| (p[axis] + d[axis] * e.t).abs() <= half[axis]),
            );
        }
    }
    // The eight corners: spheres.
    for corner in 0..8u8 {
        let sign = |bit: u8| if corner & bit == 0 { -1.0 } else { 1.0 };
        let center = half * DVec3::new(sign(1), sign(2), sign(4));
        keep(&mut best, against_ball(p - center, d, radius, DVec3::ONE));
    }
    best
}

/// How far `moving`, starting at `p` relative to the center of `still`, gets along `d` before the
/// two touch. A shape that starts inside is stopped only if it goes deeper. `planar` says that
/// this is a 2D world.
pub(crate) fn sweep(
    moving: &Shape,
    p: DVec3,
    d: DVec3,
    still: &Shape,
    planar: bool,
) -> Option<Entry> {
    if !p.is_finite() || !d.is_finite() {
        return None;
    }
    if let Some((_, normal)) = penetration(moving, p, still) {
        return (normal.dot(d) < 0.0).then_some(Entry { t: 0.0, normal });
    }
    let point = moving.half == DVec3::ZERO && moving.radius == 0.0;
    let open = point.then(|| open_faces(planar));
    let Some(cut) = still.cut else {
        let half = moving.half + still.half;
        return against_rounded(p, d, half, moving.radius + still.radius, open);
    };
    let mut enter = f64::NEG_INFINITY;
    let mut leave = f64::INFINITY;
    let mut normal = DVec3::ZERO;
    for (side, plane) in planes(moving, still, cut).into_iter().enumerate() {
        let speed = plane.normal.dot(d);
        let gap = plane.offset - plane.normal.dot(p);
        if speed.abs() < 1.0e-12 {
            // The last plane is the cut, which no neighbour shares.
            if misses(gap, plane.normal, open.filter(|_| side < 6)) {
                return None;
            }
            continue;
        }
        let t = gap / speed;
        if speed < 0.0 {
            if t > enter {
                enter = t;
                normal = plane.normal;
            }
        } else {
            leave = leave.min(t);
        }
    }
    (enter < leave && leave > 0.0 && (-1.0e-6..=1.0).contains(&enter)).then_some(Entry {
        t: enter.max(0.0),
        normal,
    })
}
