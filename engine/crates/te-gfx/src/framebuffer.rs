//! A rectangle of pixels. Images and the drawing surface are the same type.

use te_core::color::Rgba;

/// A rectangle in pixels. It may lie partly or completely outside a framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub w: u32,
    /// Height.
    pub h: u32,
}

impl Rect {
    /// A rectangle from its top left corner and size.
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// Column right after the last one.
    pub fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.w)
    }

    /// Row right after the last one.
    pub fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.h)
    }

    /// `true` if the pixel is inside.
    #[inline]
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && i64::from(x) < self.right() && i64::from(y) < self.bottom()
    }

    /// The part that both rectangles share (with zero size if they do not touch).
    pub fn intersect(&self, other: &Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let w = (self.right().min(other.right()) - i64::from(x)).max(0);
        let h = (self.bottom().min(other.bottom()) - i64::from(y)).max(0);
        Rect {
            x,
            y,
            w: w as u32,
            h: h as u32,
        }
    }
}

/// Largest width or height of a framebuffer.
pub const MAX_SIDE: u32 = 16_384;

/// A grid of RGBA pixels, stored row by row, with a clip rectangle that limits drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Framebuffer {
    width: u32,
    height: u32,
    pixels: Vec<Rgba>,
    clip: Rect,
}

impl Framebuffer {
    /// A transparent framebuffer. Sides larger than [`MAX_SIDE`] are cut to it.
    pub fn new(width: u32, height: u32) -> Self {
        Self::filled(width, height, Rgba::TRANSPARENT)
    }

    /// A framebuffer of one color.
    pub fn filled(width: u32, height: u32, color: Rgba) -> Self {
        let width = width.min(MAX_SIDE);
        let height = height.min(MAX_SIDE);
        Self {
            width,
            height,
            pixels: vec![color; width as usize * height as usize],
            clip: Rect::new(0, 0, width, height),
        }
    }

    /// A framebuffer from its pixels, row by row. `None` if the number of pixels does not match.
    pub fn from_pixels(width: u32, height: u32, pixels: Vec<Rgba>) -> Option<Self> {
        let fits = width <= MAX_SIDE && height <= MAX_SIDE;
        (fits && pixels.len() == width as usize * height as usize).then(|| Self {
            width,
            height,
            pixels,
            clip: Rect::new(0, 0, width, height),
        })
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// All pixels, row by row.
    pub fn pixels(&self) -> &[Rgba] {
        &self.pixels
    }

    /// All pixels, row by row, to change them. The clip rectangle does not apply here.
    pub fn pixels_mut(&mut self) -> &mut [Rgba] {
        &mut self.pixels
    }

    /// The pixel at (x, y), or `None` outside the framebuffer.
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> Option<Rgba> {
        let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
        (x < self.width && y < self.height).then(|| self.pixels[self.index(x, y)])
    }

    /// Replaces the pixel at (x, y). Ignored outside the clip rectangle.
    #[inline]
    pub fn set(&mut self, x: i32, y: i32, color: Rgba) {
        if self.clip.contains(x, y) {
            let i = self.index(x as u32, y as u32);
            self.pixels[i] = color;
        }
    }

    /// Draws a color over the pixel at (x, y), using its alpha. Ignored outside the clip rectangle.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, color: Rgba) {
        if self.clip.contains(x, y) {
            let i = self.index(x as u32, y as u32);
            self.pixels[i] = color.over(self.pixels[i]);
        }
    }

    /// Fills the whole framebuffer, ignoring the clip rectangle.
    pub fn clear(&mut self, color: Rgba) {
        self.pixels.fill(color);
    }

    /// The area where drawing is allowed. Always inside the framebuffer.
    pub fn clip(&self) -> Rect {
        self.clip
    }

    /// Limits drawing to `area`, or to the whole framebuffer with `None`.
    pub fn set_clip(&mut self, area: Option<Rect>) {
        let full = Rect::new(0, 0, self.width, self.height);
        self.clip = area.map_or(full, |a| full.intersect(&a));
    }

    /// Changes the size. The contents are lost and the clip rectangle is reset.
    pub fn resize(&mut self, width: u32, height: u32) {
        *self = Framebuffer::new(width, height);
    }

    #[inline]
    fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_outside_is_ignored() {
        let mut fb = Framebuffer::new(4, 3);
        for (x, y) in [(-1, 0), (0, -1), (4, 0), (0, 3), (i32::MIN, i32::MAX)] {
            fb.set(x, y, Rgba::WHITE);
            fb.blend(x, y, Rgba::WHITE);
            assert_eq!(fb.get(x, y), None);
        }
        assert!(fb.pixels().iter().all(|&p| p == Rgba::TRANSPARENT));
    }

    #[test]
    fn clip_limits_drawing_and_stays_inside() {
        let mut fb = Framebuffer::new(4, 4);
        fb.set_clip(Some(Rect::new(2, 2, 100, 100)));
        assert_eq!(fb.clip(), Rect::new(2, 2, 2, 2));
        for y in 0..4 {
            for x in 0..4 {
                fb.set(x, y, Rgba::WHITE);
            }
        }
        assert_eq!(fb.pixels().iter().filter(|&&p| p == Rgba::WHITE).count(), 4);
        fb.set_clip(Some(Rect::new(-10, -10, 2, 2)));
        assert_eq!(fb.clip().w, 0);
        fb.set_clip(None);
        assert_eq!(fb.clip(), Rect::new(0, 0, 4, 4));
    }
}
