//! Reducing an image to a palette, with or without dithering.

use te_core::color::Rgba;

use crate::color::{Palette, from_linear, to_linear};
use crate::framebuffer::Framebuffer;

/// How the colors that the palette lacks are imitated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dither {
    /// Each pixel takes the closest color.
    #[default]
    None,
    /// Ordered pattern of 4 × 4. Stable between frames.
    Bayer4,
    /// Ordered pattern of 8 × 8. Stable between frames, finer.
    Bayer8,
    /// Error diffusion. The best for still images; it shimmers in animation.
    FloydSteinberg,
}

impl Dither {
    /// All the options, in the order a viewer cycles through them.
    pub const ALL: [Dither; 4] = [
        Dither::None,
        Dither::Bayer4,
        Dither::Bayer8,
        Dither::FloydSteinberg,
    ];

    /// Name used in the command line and the API.
    pub fn name(self) -> &'static str {
        match self {
            Dither::None => "none",
            Dither::Bayer4 => "bayer4",
            Dither::Bayer8 => "bayer8",
            Dither::FloydSteinberg => "fs",
        }
    }

    /// The threshold between 0 and 1 (not included) of the ordered pattern at a pixel. Without an ordered
    /// pattern it is the middle, 0.5.
    #[inline]
    pub fn threshold(self, x: u32, y: u32) -> f32 {
        match self {
            Dither::Bayer4 => (f32::from(bayer(x, y, 2)) + 0.5) / 16.0,
            Dither::Bayer8 => (f32::from(bayer(x, y, 3)) + 0.5) / 64.0,
            Dither::None | Dither::FloydSteinberg => 0.5,
        }
    }
}

/// Entry of the Bayer matrix of side `2^order`.
fn bayer(x: u32, y: u32, order: u32) -> u8 {
    let mut value = 0;
    for bit in 0..order {
        let (bx, by) = ((x >> bit) & 1, (y >> bit) & 1);
        value = value * 4 + (((bx ^ by) << 1) | by);
    }
    value as u8
}

/// The gray that is as bright as a color.
fn gray_of(c: Rgba) -> Rgba {
    let light = 0.2126 * to_linear(c.r) + 0.7152 * to_linear(c.g) + 0.0722 * to_linear(c.b);
    let v = from_linear(light);
    Rgba::new(v, v, v, c.a)
}

/// Replaces every pixel by a color of `palette`. Alpha is kept.
pub fn quantize(image: &mut Framebuffer, palette: &Palette, dither: Dither) {
    let width = image.width() as usize;
    if width == 0 {
        return;
    }
    // A palette of grays can only imitate brightness. Comparing colors with it channel by channel, as
    // dithering does, would treat a dark blue and a bright green as equally light.
    if dither != Dither::None && palette.colors().iter().all(|c| c.r == c.g && c.g == c.b) {
        for pixel in image.pixels_mut() {
            *pixel = gray_of(*pixel);
        }
    }
    match dither {
        Dither::FloydSteinberg => diffuse(image, palette),
        _ => {
            // How far apart the palette colors are, roughly: the strength of the pattern.
            let spread = match dither {
                Dither::None => 0.0,
                _ => 255.0 / (palette.colors().len() as f32).cbrt().max(1.0),
            };
            for (i, pixel) in image.pixels_mut().iter_mut().enumerate() {
                let t = (dither.threshold((i % width) as u32, (i / width) as u32) - 0.5) * spread;
                let shift = |v: u8| (f32::from(v) + t).round().clamp(0.0, 255.0) as u8;
                let shifted = Rgba::rgb(shift(pixel.r), shift(pixel.g), shift(pixel.b));
                let index = match dither {
                    Dither::None => palette.nearest(shifted),
                    _ => palette.nearest_channels(shifted),
                };
                let chosen = palette.colors()[index];
                *pixel = Rgba::new(chosen.r, chosen.g, chosen.b, pixel.a);
            }
        }
    }
}

/// Floyd-Steinberg, going left to right and right to left on alternate rows.
fn diffuse(image: &mut Framebuffer, palette: &Palette) {
    let width = image.width() as usize;
    let height = image.height() as usize;
    // Errors carried to this row and to the next one, with one spare column on each side.
    let mut here = vec![[0f32; 3]; width + 2];
    let mut below = vec![[0f32; 3]; width + 2];
    for y in 0..height {
        let reverse = y % 2 == 1;
        for step in 0..width {
            let x = if reverse { width - 1 - step } else { step };
            let pixel = image.pixels()[y * width + x];
            let carried = here[x + 1];
            let wanted = [
                (f32::from(pixel.r) + carried[0]).clamp(0.0, 255.0),
                (f32::from(pixel.g) + carried[1]).clamp(0.0, 255.0),
                (f32::from(pixel.b) + carried[2]).clamp(0.0, 255.0),
            ];
            let rgb = |v: f32| v.round() as u8;
            let asked = Rgba::rgb(rgb(wanted[0]), rgb(wanted[1]), rgb(wanted[2]));
            let chosen = palette.colors()[palette.nearest_channels(asked)];
            image.pixels_mut()[y * width + x] = Rgba::new(chosen.r, chosen.g, chosen.b, pixel.a);
            let got = [chosen.r, chosen.g, chosen.b];
            let ahead = if reverse { x } else { x + 2 };
            let behind = if reverse { x + 2 } else { x };
            for k in 0..3 {
                let error = wanted[k] - f32::from(got[k]);
                here[ahead][k] += error * 7.0 / 16.0;
                below[behind][k] += error * 3.0 / 16.0;
                below[x + 1][k] += error * 5.0 / 16.0;
                below[ahead][k] += error / 16.0;
            }
        }
        std::mem::swap(&mut here, &mut below);
        below.fill([0.0; 3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(value: u8, side: u32) -> Framebuffer {
        Framebuffer::filled(side, side, Rgba::rgb(value, value, value))
    }

    fn white_share(image: &Framebuffer) -> f32 {
        let white = image.pixels().iter().filter(|p| p.r == 255).count();
        white as f32 / image.pixels().len() as f32
    }

    #[test]
    fn bayer_patterns_use_every_level_once() {
        for (order, side) in [(2, 4), (3, 8)] {
            let mut seen = vec![false; side * side];
            for y in 0..side {
                for x in 0..side {
                    seen[usize::from(bayer(x as u32, y as u32, order))] = true;
                }
            }
            assert!(seen.iter().all(|&s| s), "order {order}");
        }
        assert_eq!(
            [
                bayer(0, 0, 1),
                bayer(1, 0, 1),
                bayer(0, 1, 1),
                bayer(1, 1, 1)
            ],
            [0, 2, 3, 1]
        );
    }

    #[test]
    fn without_dithering_a_gray_is_flat() {
        let mut image = gray(100, 8);
        quantize(&mut image, Palette::mono(), Dither::None);
        assert_eq!(white_share(&image), 0.0);
    }

    #[test]
    fn dithering_keeps_the_average_brightness() {
        // In black and white, a gray must become a mix of both, more white the lighter it is.
        for dither in [Dither::Bayer4, Dither::Bayer8, Dither::FloydSteinberg] {
            let mut last = 0.0;
            for value in [64, 128, 192] {
                let mut image = gray(value, 32);
                quantize(&mut image, Palette::mono(), dither);
                let share = white_share(&image);
                assert!(share > last && share < 1.0, "{dither:?} {value}: {share}");
                last = share;
            }
            let mut image = gray(128, 32);
            quantize(&mut image, Palette::mono(), dither);
            assert!((white_share(&image) - 0.5).abs() < 0.1, "{dither:?}");
        }
    }

    #[test]
    fn in_black_and_white_dithering_follows_brightness_not_hue() {
        for dither in [Dither::Bayer4, Dither::Bayer8, Dither::FloydSteinberg] {
            let share = |color: Rgba| {
                let mut image = Framebuffer::filled(32, 32, color);
                quantize(&mut image, Palette::mono(), dither);
                white_share(&image)
            };
            // Green looks far brighter than blue, and both are a mix of black and white.
            let (green, blue) = (share(Rgba::rgb(0, 200, 0)), share(Rgba::rgb(0, 0, 200)));
            assert!(green > blue + 0.2, "{dither:?}: {green} {blue}");
            assert!(green < 1.0 && blue > 0.0, "{dither:?}: {green} {blue}");
        }
    }

    #[test]
    fn alpha_is_kept() {
        let mut image = Framebuffer::filled(2, 2, Rgba::new(10, 200, 30, 77));
        for dither in Dither::ALL {
            quantize(&mut image, Palette::ansi16(), dither);
            assert!(image.pixels().iter().all(|p| p.a == 77));
        }
    }
}
