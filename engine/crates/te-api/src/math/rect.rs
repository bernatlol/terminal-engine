//! `rect(x, y, w, h)`: an immutable rectangle. (With a color after them, `te.rect` draws one instead.)

use glam::DVec2;

use crate::math::funcs::float_repr;

/// A rectangle from its top left corner and size. A side that is zero or negative makes it empty.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left.
    pub x: f64,
    /// Top.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

impl Rect {
    /// A rectangle.
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Rect { x, y, w, h }
    }

    fn is_empty(self) -> bool {
        !(self.w > 0.0 && self.h > 0.0)
    }

    /// `.contains(p)`: the left and top edges are inside, the right and bottom ones are not.
    pub fn contains(self, p: DVec2) -> bool {
        !self.is_empty()
            && p.x >= self.x
            && p.y >= self.y
            && p.x < self.x + self.w
            && p.y < self.y + self.h
    }

    /// `.intersects(r)`: whether they share some area. Touching edges do not count.
    pub fn intersects(self, o: Rect) -> bool {
        !self.is_empty()
            && !o.is_empty()
            && self.x < o.x + o.w
            && o.x < self.x + self.w
            && self.y < o.y + o.h
            && o.y < self.y + self.h
    }

    /// `repr(r)`: `rect(0.0, 0.0, 2.0, 2.0)`.
    pub fn repr(self) -> String {
        format!(
            "rect({}, {}, {}, {})",
            float_repr(self.x),
            float_repr(self.y),
            float_repr(self.w),
            float_repr(self.h)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges() {
        let r = Rect::new(0.0, 0.0, 2.0, 2.0);
        assert!(r.contains(DVec2::ZERO) && !r.contains(DVec2::new(2.0, 1.0)));
        assert!(r.intersects(Rect::new(1.0, 1.0, 5.0, 5.0)));
        assert!(!r.intersects(Rect::new(2.0, 0.0, 1.0, 1.0)));
        assert!(!r.intersects(Rect::new(0.5, 0.5, -1.0, 1.0)));
        assert!(!Rect::new(0.0, 0.0, 0.0, 1.0).contains(DVec2::ZERO));
        assert_eq!(r.repr(), "rect(0.0, 0.0, 2.0, 2.0)");
    }
}
