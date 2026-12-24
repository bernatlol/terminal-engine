//! Pictures stretched over surfaces: sampling, wrapping and mipmaps.
//!
//! Texture coordinates have their origin at the bottom left and go up and to the right, as in OBJ
//! files: (0, 0) to (1, 1) covers the whole picture once.

use std::path::Path;

use te_gfx::io::ImageError;
use te_gfx::{Framebuffer, Rgba};

/// How a texture is read between its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextureFilter {
    /// The closest pixel: sharp, blocky up close.
    #[default]
    Nearest,
    /// A blend of the four closest pixels.
    Bilinear,
}

/// What lies outside the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Wrap {
    /// The picture again, side by side.
    #[default]
    Repeat,
    /// The pixels of the border.
    Clamp,
}

#[derive(Debug, Clone)]
struct Level {
    width: u32,
    height: u32,
    pixels: Vec<Rgba>,
}

/// A picture that can be put on a surface.
#[derive(Debug, Clone)]
pub struct Texture {
    levels: Vec<Level>,
    filter: TextureFilter,
    wrap: Wrap,
}

impl Texture {
    /// Adds the size and the pixels of the picture to a hash.
    pub(crate) fn hash_pixels(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        if let Some(level) = self.levels.first() {
            level.pixels.len().hash(hasher);
            for pixel in &level.pixels {
                format!("{pixel:?}").hash(hasher);
            }
        }
    }

    /// The bytes that the pixels of the texture take, smaller copies included.
    pub fn bytes(&self) -> usize {
        self.levels
            .iter()
            .map(|level| size_of_val(&level.pixels[..]))
            .sum()
    }

    /// A texture with the pixels of `image`. An empty image gives a single white pixel.
    pub fn new(image: &Framebuffer) -> Self {
        let level = if image.width() == 0 || image.height() == 0 {
            Level {
                width: 1,
                height: 1,
                pixels: vec![Rgba::WHITE],
            }
        } else {
            Level {
                width: image.width(),
                height: image.height(),
                pixels: image.pixels().to_vec(),
            }
        };
        Self {
            levels: vec![level],
            filter: TextureFilter::default(),
            wrap: Wrap::default(),
        }
    }

    /// Loads an image file (the formats of `te_gfx::io`).
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ImageError> {
        Ok(Self::new(&te_gfx::io::load(path)?))
    }

    /// A square of `side` pixels split into `cells` × `cells` squares of two colors.
    pub fn checker(side: u32, cells: u32, a: Rgba, b: Rgba) -> Self {
        let side = side.clamp(1, 4096);
        let cell = (side / cells.max(1)).max(1);
        let pixels = (0..side * side)
            .map(|i| {
                if (i % side / cell + i / side / cell).is_multiple_of(2) {
                    a
                } else {
                    b
                }
            })
            .collect();
        Self::new(
            &Framebuffer::from_pixels(side, side, pixels).unwrap_or_else(|| {
                // Cannot happen: the number of pixels is side * side.
                Framebuffer::new(0, 0)
            }),
        )
    }

    /// Text in the built-in bitmap font on a transparent ground, to show on a billboard.
    pub fn text(text: &str, color: Rgba) -> Self {
        let lines = text.lines().count().max(1) as u32;
        let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as u32;
        let mut image = Framebuffer::new(longest.clamp(1, 512) * 8 + 2, lines.min(64) * 8 + 2);
        image.pixel_text(1, 1, text, color, 1);
        Self::new(&image).wrapped(Wrap::Clamp)
    }

    /// The same texture read with `filter`.
    pub fn filtered(mut self, filter: TextureFilter) -> Self {
        self.filter = filter;
        self
    }

    /// The same texture with that behaviour outside the picture.
    pub fn wrapped(mut self, wrap: Wrap) -> Self {
        self.wrap = wrap;
        self
    }

    /// The same texture with smaller copies of itself, used where it is seen from far away so that
    /// it does not shimmer.
    pub fn mipmapped(mut self) -> Self {
        self.levels.truncate(1);
        while let Some(last) = self.levels.last() {
            if last.width == 1 && last.height == 1 {
                break;
            }
            let next = halve(last);
            self.levels.push(next);
        }
        self
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.levels[0].width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.levels[0].height
    }

    /// Number of mipmap levels (1 without mipmaps).
    pub fn levels(&self) -> usize {
        self.levels.len()
    }

    /// The mipmap level to read when one pixel of the screen covers `squared` texels of the full
    /// picture, measured as the square of the side of that area.
    #[inline]
    pub(crate) fn level_for(&self, squared: f32) -> usize {
        if self.levels.len() < 2 {
            return 0;
        }
        // The exponent of 2·s² is floor(1 + 2·log2 s): half of it is log2 s rounded to the nearest.
        let exponent = ((squared * 2.0).to_bits() >> 23) as i32 - 127;
        ((exponent.max(0) / 2) as usize).min(self.levels.len() - 1)
    }

    /// The color at (`u`, `v`) in mipmap `level` (0 is the full picture).
    #[inline]
    pub fn sample(&self, u: f32, v: f32, level: usize) -> Rgba {
        let level = &self.levels[level.min(self.levels.len() - 1)];
        match self.filter {
            TextureFilter::Nearest => {
                let x = (u * level.width as f32).floor() as i32;
                let y = (v * level.height as f32).floor() as i32;
                self.texel(level, x, y)
            }
            TextureFilter::Bilinear => {
                let x = u * level.width as f32 - 0.5;
                let y = v * level.height as f32 - 0.5;
                let (left, bottom) = (x.floor(), y.floor());
                let (fx, fy) = (x - left, y - bottom);
                let (left, bottom) = (left as i32, bottom as i32);
                let texels = [
                    (self.texel(level, left, bottom), (1.0 - fx) * (1.0 - fy)),
                    (
                        self.texel(level, left.saturating_add(1), bottom),
                        fx * (1.0 - fy),
                    ),
                    (
                        self.texel(level, left, bottom.saturating_add(1)),
                        (1.0 - fx) * fy,
                    ),
                    (
                        self.texel(level, left.saturating_add(1), bottom.saturating_add(1)),
                        fx * fy,
                    ),
                ];
                blend(&texels)
            }
        }
    }

    /// The pixel in column `x` and row `y`, counted from the bottom.
    #[inline]
    fn texel(&self, level: &Level, x: i32, y: i32) -> Rgba {
        let (w, h) = (level.width as i32, level.height as i32);
        let (x, y) = match self.wrap {
            Wrap::Repeat => (x.rem_euclid(w), y.rem_euclid(h)),
            Wrap::Clamp => (x.clamp(0, w - 1), y.clamp(0, h - 1)),
        };
        level.pixels[((h - 1 - y) * w + x) as usize]
    }
}

/// Weighted mix of colors. Transparent texels do not give their color to the mix.
#[inline]
fn blend(texels: &[(Rgba, f32); 4]) -> Rgba {
    let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
    for &(c, weight) in texels {
        let alpha = f32::from(c.a) * weight;
        r += f32::from(c.r) * alpha;
        g += f32::from(c.g) * alpha;
        b += f32::from(c.b) * alpha;
        a += alpha;
    }
    if a <= 0.0 {
        return Rgba::TRANSPARENT;
    }
    let inv = 1.0 / a;
    Rgba::new(
        (r * inv + 0.5) as u8,
        (g * inv + 0.5) as u8,
        (b * inv + 0.5) as u8,
        (a + 0.5) as u8,
    )
}

/// The picture at half the size, each pixel the mean of a square of four.
fn halve(level: &Level) -> Level {
    let width = (level.width / 2).max(1);
    let height = (level.height / 2).max(1);
    let at = |x: u32, y: u32| {
        level.pixels[(y.min(level.height - 1) * level.width + x.min(level.width - 1)) as usize]
    };
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width * 2, i / width * 2);
            blend(&[
                (at(x, y), 0.25),
                (at(x + 1, y), 0.25),
                (at(x, y + 1), 0.25),
                (at(x + 1, y + 1), 0.25),
            ])
        })
        .collect();
    Level {
        width,
        height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = Rgba::rgb(255, 0, 0);
    const BLUE: Rgba = Rgba::rgb(0, 0, 255);

    /// 2 × 2: red and blue on the top row, white and black on the bottom row.
    fn four() -> Framebuffer {
        Framebuffer::from_pixels(2, 2, vec![RED, BLUE, Rgba::WHITE, Rgba::BLACK]).unwrap()
    }

    #[test]
    fn the_origin_is_at_the_bottom_left() {
        let texture = Texture::new(&four());
        assert_eq!(texture.sample(0.25, 0.75, 0), RED);
        assert_eq!(texture.sample(0.75, 0.75, 0), BLUE);
        assert_eq!(texture.sample(0.25, 0.25, 0), Rgba::WHITE);
        assert_eq!(texture.sample(0.75, 0.25, 0), Rgba::BLACK);
    }

    #[test]
    fn outside_the_picture_repeats_or_clamps() {
        let texture = Texture::new(&four());
        assert_eq!(texture.sample(1.25, 1.75, 0), RED);
        assert_eq!(texture.sample(-0.25, -0.25, 0), BLUE);
        let clamped = texture.wrapped(Wrap::Clamp);
        assert_eq!(clamped.sample(-5.0, 9.0, 0), RED);
        assert_eq!(clamped.sample(9.0, -5.0, 0), Rgba::BLACK);
        // Nonsense coordinates must not panic.
        for v in [f32::NAN, f32::INFINITY, -f32::INFINITY, 1e30] {
            clamped.sample(v, v, 0);
        }
    }

    #[test]
    fn bilinear_blends_neighbors() {
        let texture = Texture::new(&four())
            .filtered(TextureFilter::Bilinear)
            .wrapped(Wrap::Clamp);
        assert_eq!(texture.sample(0.5, 0.75, 0), Rgba::rgb(128, 0, 128));
        assert_eq!(texture.sample(0.25, 0.75, 0), RED);
    }

    #[test]
    fn mipmaps_shrink_to_one_pixel() {
        let texture = Texture::checker(8, 8, Rgba::WHITE, Rgba::BLACK).mipmapped();
        assert_eq!(texture.levels(), 4);
        assert_eq!(texture.sample(0.3, 0.3, 3), Rgba::rgb(128, 128, 128));
        // One texel per pixel reads the full picture; four texels per pixel, the second copy.
        assert_eq!(texture.level_for(1.0), 0);
        assert_eq!(texture.level_for(4.0), 1);
        assert_eq!(texture.level_for(16.0), 2);
        assert_eq!(texture.level_for(1e9), 3);
        assert_eq!(texture.level_for(0.0), 0);
    }
}
