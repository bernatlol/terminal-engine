//! The character controller: moving a body that walks, slides along walls, climbs slopes and
//! steps, and never goes through anything.

use glam::DVec3;

use crate::shape::Shape;
use crate::world::{Filter, Hit, World};

/// How a character moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterConfig {
    /// Which way is up: +Y in 3D, -Y in 2D.
    pub up: DVec3,
    /// Steepest floor that can be walked on, in radians from level.
    pub max_slope: f64,
    /// Highest step walked up without jumping.
    pub step_height: f64,
    /// How far down the floor is followed when walking off a slope or a step.
    pub snap: f64,
    /// Space kept between the character and what it touches.
    pub skin: f64,
}

impl CharacterConfig {
    /// For a 3D world measured in meters.
    pub fn new_3d() -> Self {
        Self {
            up: DVec3::Y,
            max_slope: 46f64.to_radians(),
            step_height: 0.3,
            snap: 0.3,
            skin: 0.001,
        }
    }

    /// For a 2D world measured in pixels, with Y growing downward.
    pub fn new_2d() -> Self {
        Self {
            up: DVec3::NEG_Y,
            max_slope: 46f64.to_radians(),
            step_height: 3.0,
            snap: 4.0,
            skin: 0.01,
        }
    }
}

/// What happened in one move.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MoveResult {
    /// Where the character ended.
    pub position: DVec3,
    /// Its velocity without the part that pushed into things.
    pub velocity: DVec3,
    /// Stands on something.
    pub on_floor: bool,
    /// Touched a wall or a slope too steep to walk on.
    pub on_wall: bool,
    /// Touched something above.
    pub on_ceiling: bool,
    /// Normal of the floor, when `on_floor`.
    pub floor_normal: DVec3,
    /// What was met, in order.
    pub hits: Vec<Hit>,
}

/// Most surfaces handled in one pass of one move.
const SLIDES: usize = 5;
/// Most pieces a fast move is cut into.
const PIECES: f64 = 64.0;

struct Mover<'a> {
    world: &'a World,
    shape: &'a Shape,
    filter: Filter,
    up: DVec3,
    /// A floor's normal points at least this much up.
    level: f64,
    skin: f64,
    result: MoveResult,
}

impl Mover<'_> {
    fn sweep(&self, from: DVec3, motion: DVec3) -> Option<Hit> {
        self.world.sweep(self.shape, from, motion, &self.filter)
    }

    fn flat(&self, v: DVec3) -> DVec3 {
        v - self.up * v.dot(self.up)
    }

    /// How far going level and then up or down can stray from going straight: the shorter of
    /// the two parts of the move.
    fn detour(&self, motion: DVec3) -> f64 {
        motion.dot(self.up).abs().min(self.flat(motion).length())
    }

    fn land(&mut self, normal: DVec3) {
        self.result.on_floor = true;
        self.result.floor_normal = normal;
    }

    /// Where to stand after meeting a floor: straight above the contact, so that nothing creeps
    /// down a slope.
    fn above(&self, hit: &Hit) -> DVec3 {
        let steepness = hit.normal.dot(self.up).max(0.1);
        hit.point + self.up * (self.skin / steepness)
    }

    /// The point of the shape that touches what `hit` met.
    fn contact(&self, hit: &Hit) -> DVec3 {
        let side = |n: f64, half: f64| {
            if n.abs() > 1.0e-9 {
                n.signum() * half
            } else {
                0.0
            }
        };
        let (normal, half) = (hit.normal, self.shape.half);
        let in_the_box = DVec3::new(
            side(normal.x, half.x),
            side(normal.y, half.y),
            side(normal.z, half.z),
        );
        hit.point - in_the_box - normal * self.shape.radius
    }

    /// The floor under a round shape that rests on the edge of a walkable top, where the normal
    /// of the contact is steep: it stands there, as a box would.
    fn ledge(&self, hit: &Hit) -> Option<DVec3> {
        let normal = hit.normal;
        if self.shape.radius <= 0.0 || normal.dot(self.up) <= 1.0e-6 {
            return None;
        }
        // Just past the point of contact, over the edge.
        let contact = self.contact(hit);
        let into = -self.flat(normal).normalize_or_zero();
        let near = self.skin * 10.0;
        let above = contact + into * near + self.up * (near * 2.0);
        let floor = self.world.sweep(
            &Shape::point(),
            above,
            -self.up * (near * 4.0),
            &self.filter,
        )?;
        (floor.distance > 0.0 && floor.normal.dot(self.up) >= self.level).then_some(floor.normal)
    }

    /// Where to stand after meeting `hit` on the way down, and on what floor; `None` if it
    /// cannot be stood on.
    fn stand(&self, hit: &Hit) -> Option<(DVec3, DVec3)> {
        if hit.normal.dot(self.up) >= self.level {
            return Some((self.above(hit), hit.normal));
        }
        let floor = self.ledge(hit)?;
        // Never higher than where the way down started: the gap left here must not let the next
        // push get a little further up the edge, and so on over something too high.
        Some((hit.point + self.up * self.skin.min(hit.distance), floor))
    }

    /// Where to stay after being stopped by `hit`, a hair away from it.
    fn back_off(&self, hit: &Hit) -> DVec3 {
        let rise = hit.normal.dot(self.up);
        let level = self.flat(hit.normal);
        let flat = level.length();
        if self.shape.radius <= 0.0 || rise <= 0.0 || rise >= self.level || flat < 0.1 {
            return hit.point + hit.normal * self.skin;
        }
        // A round bottom against an edge it cannot walk up: straight back, and far enough that
        // pushing again and again does not creep up over it.
        hit.point + level / flat * (self.skin * (1.0 + rise / flat))
    }

    /// Takes a character out of whatever it starts inside.
    fn free(&mut self) {
        for _ in 0..4 {
            let Some((depth, out)) =
                self.world
                    .deepest(self.shape, self.result.position, &self.filter)
            else {
                return;
            };
            self.result.position += out * (depth + self.skin);
        }
    }

    /// Tries to walk up a step met while going `forward`; `into` is the level direction into
    /// it. On success gives the part of `forward` still to be moved.
    fn step_up(&mut self, into: DVec3, forward: DVec3, height: f64) -> Option<DVec3> {
        if height <= 0.0 || into == DVec3::ZERO {
            return None;
        }
        let from = self.result.position;
        let rise = self.up * height;
        let raised = match self.sweep(from, rise) {
            Some(hit) => hit.point - self.up * self.skin,
            None => from + rise,
        };
        let down = -self.up * (raised - from).dot(self.up);
        // Is there a floor past the edge? A round bottom only rests level once its center is
        // over the step: look that far, straight into it, however slowly it is being met. On
        // stairs with short treads that far is already the next step, so look nearer too.
        let feet = from.dot(self.up) - self.shape.half.dot(self.up.abs()) - self.shape.radius;
        let radius = self.shape.radius;
        let floor_past_the_edge = |reach: f64| {
            let ahead = into * (reach + self.skin * 2.0);
            if self.sweep(raised, ahead).is_some() {
                return false;
            }
            let Some(top) = self.sweep(raised + ahead, down) else {
                return false;
            };
            self.contact(&top).dot(self.up) - feet <= height + self.skin
                && self
                    .stand(&top)
                    .is_some_and(|(at, _)| (at - from).dot(self.up) > self.skin)
        };
        if !(floor_past_the_edge(radius) || radius > 0.0 && floor_past_the_edge(radius * 0.5)) {
            return None;
        }
        // Go only as far as the move goes (and a hair, to end over the step), and rest there:
        // a round bottom rolls up over the edge.
        let wanted = forward + into * (self.skin * 2.0);
        let (moved, left) = match self.sweep(raised, wanted) {
            None => (wanted, DVec3::ZERO),
            Some(hit) => (
                hit.point + hit.normal * self.skin - raised,
                self.flat(wanted * (1.0 - hit.fraction)),
            ),
        };
        let floor = self.sweep(raised + moved, down)?;
        let (position, normal) = self.stand(&floor)?;
        if (position - from).dot(self.up) <= self.skin {
            return None;
        }
        self.result.position = position;
        self.land(normal);
        Some(left)
    }

    /// The level part of a move: walls stop it, slopes lift it, steps are climbed.
    fn walk(&mut self, mut motion: DVec3, grounded: bool, step_height: f64) {
        let mut wall: Option<DVec3> = None;
        for _ in 0..SLIDES {
            if motion.length_squared() < 1.0e-18 {
                return;
            }
            let Some(hit) = self.sweep(self.result.position, motion) else {
                self.result.position += motion;
                return;
            };
            self.result.hits.push(hit);
            let rest = self.flat(motion * (1.0 - hit.fraction));
            let steepness = hit.normal.dot(self.up);
            if steepness >= self.level {
                // A slope: the same distance over the ground, along the surface.
                self.result.position = self.above(&hit);
                self.land(hit.normal);
                motion = rest - self.up * (rest.dot(hit.normal) / steepness);
                continue;
            }
            self.result.position = self.back_off(&hit);
            let into = -self.flat(hit.normal).normalize_or_zero();
            if grounded && let Some(left) = self.step_up(into, rest, step_height) {
                motion = left;
                continue;
            }
            if steepness <= -self.level {
                self.result.on_ceiling = true;
            } else {
                self.result.on_wall = true;
            }
            // A wall pushes along the ground, so that a steep slope is not climbed. In the air,
            // the underside of a corner is slid around.
            let mut out = if !grounded && steepness < 0.0 {
                hit.normal
            } else {
                self.flat(hit.normal).normalize_or_zero()
            };
            if out == DVec3::ZERO {
                out = hit.normal;
            }
            let into = self.result.velocity.dot(out).min(0.0);
            self.result.velocity -= out * into;
            let rest = motion * (1.0 - hit.fraction);
            motion = rest - out * rest.dot(out).min(0.0);
            // In a corner, sliding off one wall must not push into the other.
            if let Some(before) = wall
                && motion.dot(before) < -1.0e-12
            {
                let crease = before.cross(out).normalize_or_zero();
                motion = self.flat(crease * motion.dot(crease));
            }
            wall = Some(out);
        }
    }

    /// A move too fast on both counts to be taken level first and then up or down, which could
    /// go around what is on the way: straight as far as nothing is met, and the rest in pieces
    /// no longer than half the shape.
    fn rush(&mut self, motion: DVec3, dt: f64, mut grounded: bool, step_height: f64) {
        let half = self.shape.half.min_element() + self.shape.radius;
        let half = half.max(self.skin);
        let Some(hit) = self.sweep(self.result.position, motion) else {
            self.result.position += motion;
            return;
        };
        self.result.hits.push(hit);
        self.result.position = self.back_off(&hit);
        // What is left of the move, with the time it takes.
        let time = dt * (1.0 - hit.fraction);
        let left = motion * (1.0 - hit.fraction);
        let pieces = (self.detour(left) / half).ceil().clamp(1.0, PIECES);
        for _ in 0..pieces as u32 {
            // With the velocity there is now: what a piece ran into stops pushing.
            let piece = self.result.velocity * (time / pieces);
            self.result.on_floor = false;
            self.walk(self.flat(piece), grounded, step_height);
            self.fall(self.up * piece.dot(self.up));
            grounded |= self.result.on_floor;
        }
    }

    /// The up-and-down part of a move: floors and ceilings stop it, steep slopes deflect it.
    fn fall(&mut self, mut motion: DVec3) {
        for _ in 0..SLIDES {
            if motion.length_squared() < 1.0e-18 {
                return;
            }
            let Some(hit) = self.sweep(self.result.position, motion) else {
                self.result.position += motion;
                return;
            };
            self.result.hits.push(hit);
            let steepness = hit.normal.dot(self.up);
            let falling = motion.dot(self.up) < 0.0;
            if falling && let Some((position, floor)) = self.stand(&hit) {
                self.result.position = position;
                self.land(floor);
                let down = self.result.velocity.dot(self.up).min(0.0);
                self.result.velocity -= self.up * down;
                return;
            }
            self.result.position = hit.point + hit.normal * self.skin;
            if steepness <= -self.level {
                self.result.on_ceiling = true;
                let rising = self.result.velocity.dot(self.up).max(0.0);
                self.result.velocity -= self.up * rising;
                return;
            }
            self.result.on_wall = true;
            let rest = motion * (1.0 - hit.fraction);
            motion = rest - hit.normal * rest.dot(hit.normal);
            let into = self.result.velocity.dot(hit.normal).min(0.0);
            self.result.velocity -= hit.normal * into;
        }
    }
}

/// Moves `shape` from `position` with `velocity` during `dt` seconds. `grounded` says whether it
/// stood on the floor after the move before: that is what lets it step up and stick to slopes.
#[expect(clippy::too_many_arguments, reason = "the state of a character")]
pub fn move_and_slide(
    world: &World,
    shape: &Shape,
    position: DVec3,
    velocity: DVec3,
    dt: f64,
    grounded: bool,
    config: &CharacterConfig,
    filter: &Filter,
) -> MoveResult {
    let finite = |v: DVec3| if v.is_finite() { v } else { DVec3::ZERO };
    let up = config.up.try_normalize().unwrap_or(DVec3::Y);
    let mut mover = Mover {
        world,
        shape,
        filter: *filter,
        up,
        level: libm::cos(config.max_slope) - 1.0e-9,
        skin: config.skin.max(1.0e-6),
        result: MoveResult {
            position,
            velocity: finite(velocity),
            ..MoveResult::default()
        },
    };
    // A position that is not a number is left alone: there is nowhere to move it from.
    if !position.is_finite() {
        mover.result.position = position;
        return mover.result;
    }
    mover.free();
    let motion = finite(mover.result.velocity * dt.max(0.0));
    let rising = motion.dot(up) > 1.0e-12;
    let grounded = grounded && !rising;
    let half = shape.half.min_element() + shape.radius;
    if mover.detour(motion) > half.max(mover.skin) {
        mover.rush(motion, dt.max(0.0), grounded, config.step_height);
    } else {
        let along = mover.flat(motion);
        mover.walk(along, grounded, config.step_height);
        mover.fall(up * motion.dot(up));
    }
    // Follow the floor down, or notice the one right under the feet.
    if !mover.result.on_floor && !rising {
        let reach = if grounded { config.snap } else { 0.0 };
        let reach = reach.max(mover.skin * 2.0);
        if let Some(hit) = mover.sweep(mover.result.position, -up * reach)
            && let Some((position, floor)) = mover.stand(&hit)
        {
            mover.result.position = position;
            mover.land(floor);
            let down = mover.result.velocity.dot(up).min(0.0);
            mover.result.velocity -= up * down;
        }
    }
    mover.result
}
