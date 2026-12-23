//! Color math and palettes.
//!
//! Colors are compared in OKLab, where distances are close to how different they look, and averaged in
//! linear light, which is how a screen mixes them.
//!
//! The tables are built on first use, which happens inside the parallel loop of the encoders. Building
//! them must not itself use rayon: a thread waiting for its own parallel work may pick up another cell,
//! ask for the same table and deadlock.

use std::sync::OnceLock;

use te_core::cell::Color;
use te_core::color::Rgba;

/// A color in OKLab: lightness, green-red and blue-yellow.
pub type Lab = [f32; 3];

/// Bits of each channel used to look up OKLab values.
const LAB_BITS: u32 = 6;

fn srgb_to_linear_table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0.0; 256];
        for (i, v) in table.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *v = if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
        }
        table
    })
}

/// Linear light value (0 to 1) of an sRGB channel.
#[inline]
pub fn to_linear(channel: u8) -> f32 {
    srgb_to_linear_table()[usize::from(channel)]
}

/// Entries of the table that goes back from linear light. Fine enough to separate every dark level.
const BACK_STEPS: usize = 1 << 13;

/// sRGB channel of a linear light value.
#[inline]
pub fn from_linear(value: f32) -> u8 {
    static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..=BACK_STEPS)
            .map(|i| {
                let v = i as f32 / BACK_STEPS as f32;
                let c = if v <= 0.003_130_8 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                };
                (c * 255.0 + 0.5) as u8
            })
            .collect()
    });
    table[(value.clamp(0.0, 1.0) * BACK_STEPS as f32 + 0.5) as usize]
}

/// OKLab of an sRGB color, computed exactly.
pub fn oklab_exact(c: Rgba) -> Lab {
    let (r, g, b) = (to_linear(c.r), to_linear(c.g), to_linear(c.b));
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn lab_table() -> &'static [Lab] {
    static TABLE: OnceLock<Vec<Lab>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let side = 1u32 << LAB_BITS;
        let expand = |v: u32| {
            // Spread the levels over the whole 0-255 range, so black and white are exact.
            ((v * 255 + (side - 1) / 2) / (side - 1)) as u8
        };
        (0..side * side * side)
            .map(|i| {
                let r = expand(i >> (2 * LAB_BITS));
                let g = expand((i >> LAB_BITS) & (side - 1));
                let b = expand(i & (side - 1));
                oklab_exact(Rgba::rgb(r, g, b))
            })
            .collect()
    })
}

/// OKLab of an sRGB color, from a table (channels rounded to 64 levels). Fast enough for every pixel.
#[inline]
pub fn oklab(c: Rgba) -> Lab {
    let side = (1u32 << LAB_BITS) - 1;
    let level = |v: u8| (u32::from(v) * side + 127) / 255;
    let i = (level(c.r) << (2 * LAB_BITS)) | (level(c.g) << LAB_BITS) | level(c.b);
    lab_table()[i as usize]
}

/// Squared distance between two OKLab colors.
#[inline]
pub fn distance(a: Lab, b: Lab) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

/// Bits of each channel used to look up the nearest palette color.
const NEAR_BITS: u32 = 5;

/// A fixed set of colors the output is limited to.
#[derive(Debug)]
pub struct Palette {
    colors: Vec<Rgba>,
    labs: Vec<Lab>,
    /// What each entry writes to the terminal.
    codes: Vec<Color>,
    nearest: OnceLock<Vec<u8>>,
    nearest_plain: OnceLock<Vec<u8>>,
}

impl Palette {
    fn build(entries: Vec<(Rgba, Color)>) -> Self {
        let colors: Vec<Rgba> = entries.iter().map(|e| e.0).collect();
        Self {
            labs: colors.iter().map(|&c| oklab_exact(c)).collect(),
            codes: entries.iter().map(|e| e.1).collect(),
            colors,
            nearest: OnceLock::new(),
            nearest_plain: OnceLock::new(),
        }
    }

    /// A palette of up to 256 colors of your own, shown with 24-bit color. `None` if it is empty or larger.
    pub fn custom(colors: &[Rgba]) -> Option<Self> {
        (!colors.is_empty() && colors.len() <= 256).then(|| {
            Self::build(
                colors
                    .iter()
                    .map(|&c| (c, Color::Rgb(c.r, c.g, c.b)))
                    .collect(),
            )
        })
    }

    /// The 256-color palette of xterm, without its first 16 entries (terminal themes change those).
    pub fn xterm256() -> &'static Palette {
        static PALETTE: OnceLock<Palette> = OnceLock::new();
        PALETTE.get_or_init(|| {
            let levels = [0u8, 95, 135, 175, 215, 255];
            let cube = (0..216u16).map(|i| {
                let c = Rgba::rgb(
                    levels[usize::from(i / 36)],
                    levels[usize::from(i / 6 % 6)],
                    levels[usize::from(i % 6)],
                );
                (c, Color::Indexed(16 + i as u8))
            });
            let grays = (0..24u8).map(|i| {
                let v = 8 + 10 * i;
                (Rgba::rgb(v, v, v), Color::Indexed(232 + i))
            });
            Palette::build(cube.chain(grays).collect())
        })
    }

    /// The 16 ANSI colors, with the values of the default Windows Terminal theme.
    pub fn ansi16() -> &'static Palette {
        static PALETTE: OnceLock<Palette> = OnceLock::new();
        PALETTE.get_or_init(|| {
            const VALUES: [u32; 16] = [
                0x0C0C0C, 0xC50F1F, 0x13A10E, 0xC19C00, 0x0037DA, 0x881798, 0x3A96DD, 0xCCCCCC,
                0x767676, 0xE74856, 0x16C60C, 0xF9F1A5, 0x3B78FF, 0xB4009E, 0x61D6D6, 0xF2F2F2,
            ];
            Palette::build(
                VALUES
                    .iter()
                    .zip(0u8..)
                    .map(|(&v, i)| (from_u32(v), Color::Indexed(i)))
                    .collect(),
            )
        })
    }

    /// Black and white only.
    pub fn mono() -> &'static Palette {
        static PALETTE: OnceLock<Palette> = OnceLock::new();
        PALETTE.get_or_init(|| {
            Palette::build(vec![
                (Rgba::BLACK, Color::Indexed(0)),
                (Rgba::WHITE, Color::Indexed(15)),
            ])
        })
    }

    /// The 16 colors of the PICO-8 console.
    pub fn pico8() -> Palette {
        const VALUES: [u32; 16] = [
            0x000000, 0x1D2B53, 0x7E2553, 0x008751, 0xAB5236, 0x5F574F, 0xC2C3C7, 0xFFF1E8,
            0xFF004D, 0xFFA300, 0xFFEC27, 0x00E436, 0x29ADFF, 0x83769C, 0xFF77A8, 0xFFCCAA,
        ];
        Self::rgb_values(&VALUES)
    }

    /// The four greens of the original Game Boy screen.
    pub fn game_boy() -> Palette {
        Self::rgb_values(&[0x0F380F, 0x306230, 0x8BAC0F, 0x9BBC0F])
    }

    fn rgb_values(values: &[u32]) -> Palette {
        Palette::build(
            values
                .iter()
                .map(|&v| {
                    let c = from_u32(v);
                    (c, Color::Rgb(c.r, c.g, c.b))
                })
                .collect(),
        )
    }

    /// The colors of the palette.
    pub fn colors(&self) -> &[Rgba] {
        &self.colors
    }

    /// What the entry writes to the terminal.
    pub fn code(&self, index: usize) -> Color {
        self.codes[index]
    }

    /// Index of the entry closest to an OKLab color, comparing with every entry.
    pub fn nearest_lab(&self, lab: Lab) -> usize {
        let mut best = (0, f32::MAX);
        for (i, &entry) in self.labs.iter().enumerate() {
            let d = distance(lab, entry);
            if d < best.1 {
                best = (i, d);
            }
        }
        best.0
    }

    /// Index of the entry that looks closest to a color, from a table (channels rounded to 32 levels).
    #[inline]
    pub fn nearest(&self, c: Rgba) -> usize {
        looked_up(&self.nearest, c, |rgb| self.nearest_lab(oklab_exact(rgb)))
    }

    /// Index of the entry closest to a color channel by channel. Dithering needs this one: mixing the
    /// colors it picks averages out to the original, which the perceptual choice does not.
    #[inline]
    pub fn nearest_channels(&self, c: Rgba) -> usize {
        looked_up(&self.nearest_plain, c, |rgb| {
            let distance = |p: &Rgba| {
                let d = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
                d(p.r, rgb.r) + d(p.g, rgb.g) + d(p.b, rgb.b)
            };
            let closest = self
                .colors
                .iter()
                .enumerate()
                .min_by_key(|(_, p)| distance(p));
            closest.map_or(0, |(i, _)| i)
        })
    }
}

/// Reads a table of the answers of `find` for colors rounded to 32 levels per channel.
#[inline]
fn looked_up(table: &OnceLock<Vec<u8>>, c: Rgba, find: impl Fn(Rgba) -> usize) -> usize {
    let side = (1u32 << NEAR_BITS) - 1;
    let table = table.get_or_init(|| {
        let levels = side + 1;
        let expand = |v: u32| ((v * 255 + side / 2) / side) as u8;
        (0..levels * levels * levels)
            .map(|i| {
                let rgb = Rgba::rgb(
                    expand(i >> (2 * NEAR_BITS)),
                    expand((i >> NEAR_BITS) & side),
                    expand(i & side),
                );
                find(rgb) as u8
            })
            .collect()
    });
    let level = |v: u8| (u32::from(v) * side + 127) / 255;
    let i = (level(c.r) << (2 * NEAR_BITS)) | (level(c.g) << NEAR_BITS) | level(c.b);
    usize::from(table[i as usize])
}

fn from_u32(v: u32) -> Rgba {
    Rgba::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_of_black_white_and_red() {
        assert!(oklab_exact(Rgba::BLACK)[0].abs() < 1e-4);
        let white = oklab_exact(Rgba::WHITE);
        assert!((white[0] - 1.0).abs() < 1e-3 && white[1].abs() < 1e-3 && white[2].abs() < 1e-3);
        let red = oklab_exact(Rgba::rgb(255, 0, 0));
        assert!((red[0] - 0.628).abs() < 0.001, "{red:?}");
        assert!(
            (red[1] - 0.225).abs() < 0.001 && (red[2] - 0.126).abs() < 0.001,
            "{red:?}"
        );
    }

    #[test]
    fn table_is_close_to_exact() {
        for v in (0..=255).step_by(5) {
            let c = Rgba::rgb(v, 255 - v, v / 2);
            assert!(distance(oklab(c), oklab_exact(c)) < 1e-3, "{c:?}");
        }
        assert_eq!(oklab(Rgba::WHITE), oklab_exact(Rgba::WHITE));
        assert_eq!(oklab(Rgba::BLACK), oklab_exact(Rgba::BLACK));
    }

    #[test]
    fn linear_round_trip() {
        for v in 0..=255 {
            assert_eq!(from_linear(to_linear(v)), v);
        }
    }

    #[test]
    fn palette_colors_map_to_themselves() {
        for palette in [
            Palette::ansi16(),
            Palette::mono(),
            &Palette::pico8(),
            &Palette::game_boy(),
        ] {
            for (i, &c) in palette.colors().iter().enumerate() {
                assert_eq!(palette.nearest_lab(oklab_exact(c)), i);
            }
        }
        let p = Palette::xterm256();
        assert_eq!(p.colors().len(), 240);
        assert_eq!(p.code(p.nearest(Rgba::rgb(255, 0, 0))), Color::Indexed(196));
        assert_eq!(p.code(p.nearest(Rgba::BLACK)), Color::Indexed(16));
        assert_eq!(p.code(p.nearest(Rgba::WHITE)), Color::Indexed(231));
    }

    #[test]
    fn custom_palette_limits() {
        assert!(Palette::custom(&[]).is_none());
        assert!(Palette::custom(&[Rgba::BLACK; 257]).is_none());
        let p = Palette::custom(&[Rgba::rgb(1, 2, 3)]).unwrap();
        assert_eq!(p.code(p.nearest(Rgba::WHITE)), Color::Rgb(1, 2, 3));
    }
}
