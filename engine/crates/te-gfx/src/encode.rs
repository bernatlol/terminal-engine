//! Encoders: pixels to terminal cells.
//!
//! Each [`Mode`] looks at a small block of pixels per cell and picks a character and up to two colors.

mod mosaic;
pub(crate) mod tables;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use rayon::prelude::*;
use te_core::cell::{Cell, CellGrid, Color, Style};
use te_core::color::Rgba;

use crate::color::{Lab, Palette, from_linear, oklab, to_linear};
use crate::dither::{self, Dither};
use crate::framebuffer::Framebuffer;
use tables::{OCTANT, QUADRANT, SEXTANT};

/// Characters from dark to light, for [`Mode::Ascii`].
const RAMP: [char; 10] = [' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];

/// Most pixels a cell of any mode has.
const MAX_CELL: usize = 64;

/// How pixels become characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Mode {
    /// 1 × 1: a character whose ink matches the brightness.
    Ascii,
    /// 1 × 2: half blocks, two exact colors per cell. The default.
    #[default]
    Half,
    /// 2 × 2: quadrant blocks.
    Quadrant,
    /// 2 × 3: sextants (Unicode 13).
    Sextant,
    /// 2 × 4: braille dots, one color per cell.
    Braille,
    /// 2 × 4: octants (Unicode 16).
    Octant,
    /// 8 × 8: the block and two colors that fit best.
    Mosaic,
    /// Real pixels, with a terminal graphics protocol (see [`crate::pixel`]). This encoder knows no
    /// protocol: it draws this mode as [`Mode::Mosaic`], which is also what a terminal without real
    /// pictures gets.
    Pixel,
}

impl Mode {
    /// The modes that draw with characters, in the order of the number keys of the viewer.
    /// [`Mode::Pixel`] is not one of them.
    pub const ALL: [Mode; 7] = [
        Mode::Ascii,
        Mode::Half,
        Mode::Quadrant,
        Mode::Sextant,
        Mode::Braille,
        Mode::Octant,
        Mode::Mosaic,
    ];

    /// Name used in the command line and the API.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Ascii => "ascii",
            Mode::Half => "half",
            Mode::Quadrant => "quadrant",
            Mode::Sextant => "sextant",
            Mode::Braille => "braille",
            Mode::Octant => "octant",
            Mode::Mosaic => "mosaic",
            Mode::Pixel => "pixel",
        }
    }

    /// The mode with that name.
    pub fn from_name(name: &str) -> Option<Mode> {
        Mode::ALL
            .into_iter()
            .chain([Mode::Pixel])
            .find(|m| m.name() == name)
    }

    /// Pixels per cell: (width, height). For [`Mode::Pixel`] these are those of its fallback; with real
    /// pictures the size of a cell is the terminal's.
    pub fn cell_pixels(self) -> (u32, u32) {
        match self {
            Mode::Ascii => (1, 1),
            Mode::Half => (1, 2),
            Mode::Quadrant => (2, 2),
            Mode::Sextant => (2, 3),
            Mode::Braille | Mode::Octant => (2, 4),
            Mode::Mosaic | Mode::Pixel => (8, 8),
        }
    }

    /// Width divided by height of one pixel on screen, taking a cell to be twice as tall as wide.
    pub fn pixel_aspect(self) -> f32 {
        let (w, h) = self.cell_pixels();
        h as f32 / (2.0 * w as f32)
    }
}

/// How many colors the terminal can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum ColorDepth {
    /// 24-bit color.
    #[default]
    TrueColor,
    /// The xterm 256-color palette.
    Palette256,
    /// The 16 ANSI colors.
    Ansi16,
    /// Black and white.
    Mono,
}

impl ColorDepth {
    /// All depths, in the order a viewer cycles through them.
    pub const ALL: [ColorDepth; 4] = [
        ColorDepth::TrueColor,
        ColorDepth::Palette256,
        ColorDepth::Ansi16,
        ColorDepth::Mono,
    ];

    /// Name used in the command line and the API.
    pub fn name(self) -> &'static str {
        match self {
            ColorDepth::TrueColor => "truecolor",
            ColorDepth::Palette256 => "256",
            ColorDepth::Ansi16 => "16",
            ColorDepth::Mono => "mono",
        }
    }

    fn palette(self) -> Option<&'static Palette> {
        match self {
            ColorDepth::TrueColor => None,
            ColorDepth::Palette256 => Some(Palette::xterm256()),
            ColorDepth::Ansi16 => Some(Palette::ansi16()),
            ColorDepth::Mono => Some(Palette::mono()),
        }
    }
}

/// Settings of an encoder.
#[derive(Debug, Clone)]
pub struct EncodeOptions {
    /// Colors the terminal can show.
    pub colors: ColorDepth,
    /// How missing colors (or, in ascii and braille, brightness) are imitated.
    pub dither: Dither,
    /// A palette of your own. It replaces the one of `colors`.
    pub palette: Option<Arc<Palette>>,
    /// Lets [`Mode::Mosaic`] use sextants (needs a font that has them).
    pub mosaic_sextants: bool,
    /// Lets [`Mode::Mosaic`] use octants (needs a font that has them).
    pub mosaic_octants: bool,
    /// What shows through transparent pixels.
    pub background: Rgba,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self {
            colors: ColorDepth::TrueColor,
            dither: Dither::None,
            palette: None,
            mosaic_sextants: true,
            mosaic_octants: false,
            background: Rgba::BLACK,
        }
    }
}

/// What the cell encoders need to know.
struct Context<'a> {
    mode: Mode,
    dither: Dither,
    palette: Option<&'a Palette>,
    mono: bool,
    background: Rgba,
    glyphs: &'a [mosaic::Glyph],
}

impl Context<'_> {
    fn color(&self, c: Rgba) -> Color {
        match self.palette {
            None => Color::Rgb(c.r, c.g, c.b),
            Some(p) => p.code(p.nearest(c)),
        }
    }

    fn blank(&self, c: Rgba) -> Cell {
        cell(' ', Color::Default, self.color(c))
    }

    /// Two colors in one cell. If they end up being the same, the cell is just that color.
    fn two(&self, ch: char, fg: Rgba, bg: Rgba) -> Cell {
        let (f, b) = (self.color(fg), self.color(bg));
        if f == b {
            cell(' ', Color::Default, b)
        } else {
            cell(ch, f, b)
        }
    }
}

fn cell(ch: char, fg: Color, bg: Color) -> Cell {
    let style = Style {
        fg,
        bg,
        ..Style::default()
    };
    Cell { ch, style }
}

/// Turns images into cells. Keep one around: it reuses its memory from frame to frame.
#[derive(Debug, Default)]
pub struct Encoder {
    /// The image reduced to the palette.
    reduced: Option<Framebuffer>,
    cells: Vec<Cell>,
}

impl Encoder {
    /// A new encoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fills the whole grid from `image`, taking `mode.cell_pixels()` pixels per cell from its top left
    /// corner. Pixels the image does not have are the background.
    pub fn encode(
        &mut self,
        image: &Framebuffer,
        mode: Mode,
        options: &EncodeOptions,
        grid: &mut CellGrid,
    ) {
        let (cols, rows) = (usize::from(grid.cols()), usize::from(grid.rows()));
        if cols == 0 || rows == 0 {
            return;
        }
        let mode = if mode == Mode::Pixel {
            Mode::Mosaic
        } else {
            mode
        };
        let palette = options
            .palette
            .as_deref()
            .or_else(|| options.colors.palette());
        let mono = options.palette.is_none() && options.colors == ColorDepth::Mono;
        let (pw, ph) = mode.cell_pixels();
        // The pixels only need reducing to the palette beforehand when they are dithered: otherwise it is
        // enough to map the colors of each cell. In black and white, ascii and braille show brightness
        // themselves, and reducing would lose it.
        let reduce = palette.filter(|_| {
            options.dither != Dither::None && !(mono && matches!(mode, Mode::Ascii | Mode::Braille))
        });
        let source = match reduce {
            None => image,
            Some(palette) => {
                let size = (cols as u32 * pw, rows as u32 * ph);
                let reduced = self.reduced.get_or_insert_with(|| Framebuffer::new(0, 0));
                if (reduced.width(), reduced.height()) != size {
                    reduced.resize(size.0, size.1);
                }
                if mode == Mode::Mosaic {
                    dither_in_blocks(image, options.background, reduced, palette, options.dither);
                } else {
                    let width = reduced.width() as usize;
                    reduced
                        .pixels_mut()
                        .par_chunks_mut(width)
                        .enumerate()
                        .for_each(|(y, line)| {
                            for (x, p) in line.iter_mut().enumerate() {
                                *p = image
                                    .get(x as i32, y as i32)
                                    .map_or(options.background, |c| c.over(options.background));
                            }
                        });
                    dither::quantize(reduced, palette, options.dither);
                }
                reduced
            }
        };
        let context = Context {
            mode,
            dither: options.dither,
            palette,
            mono,
            background: options.background,
            glyphs: match mode {
                Mode::Mosaic => mosaic::glyphs(options.mosaic_sextants, options.mosaic_octants),
                _ => &[],
            },
        };

        self.cells.clear();
        self.cells.resize(cols * rows, Cell::default());
        self.cells
            .par_chunks_mut(cols)
            .enumerate()
            .for_each(|(row, line)| {
                let mut pixels = [Rgba::BLACK; MAX_CELL];
                for (col, out) in line.iter_mut().enumerate() {
                    let (x0, y0) = (col as u32 * pw, row as u32 * ph);
                    fetch(source, x0, y0, pw, ph, context.background, &mut pixels);
                    *out = encode_cell(&context, &pixels[..(pw * ph) as usize], x0, y0);
                }
            });
        for (i, &c) in self.cells.iter().enumerate() {
            grid.set((i % cols) as u16, (i / cols) as u16, c);
        }
    }
}

/// Side of the square of pixels that mosaic dithers as one: a quarter of a cell, which quadrant blocks
/// draw exactly. A finer pattern has no character to show it and turns into stray marks.
const MOSAIC_DITHER_BLOCK: u32 = 4;

/// Fills `out` with `image` reduced to the palette, one color per square of [`MOSAIC_DITHER_BLOCK`]
/// pixels.
fn dither_in_blocks(
    image: &Framebuffer,
    background: Rgba,
    out: &mut Framebuffer,
    palette: &Palette,
    dither: Dither,
) {
    let side = MOSAIC_DITHER_BLOCK;
    let mut small = Framebuffer::new(out.width() / side, out.height() / side);
    let cols = small.width();
    if cols == 0 {
        return;
    }
    small
        .pixels_mut()
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, color)| {
            let (x0, y0) = (i as u32 % cols * side, i as u32 / cols * side);
            let mut block = [Rgba::BLACK; MAX_CELL];
            fetch(image, x0, y0, side, side, background, &mut block);
            let pixels = &block[..(side * side) as usize];
            *color = if pixels.iter().all(|&p| p == pixels[0]) {
                pixels[0]
            } else {
                mean(pixels, u64::MAX)
            };
        });
    dither::quantize(&mut small, palette, dither);
    let width = out.width() as usize;
    let side = side as usize;
    out.pixels_mut()
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, line)| {
            let row = &small.pixels()[(y / side) * cols as usize..][..cols as usize];
            for (block, &color) in line.chunks_mut(side).zip(row) {
                block.fill(color);
            }
        });
}

/// Copies the block of pixels of one cell, on top of the background.
#[inline]
fn fetch(
    image: &Framebuffer,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    background: Rgba,
    out: &mut [Rgba; MAX_CELL],
) {
    let (iw, ih) = (image.width(), image.height());
    let pixels = image.pixels();
    let mut i = 0;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            out[i] = if x < iw && y < ih {
                pixels[(y * iw + x) as usize].over(background)
            } else {
                background
            };
            i += 1;
        }
    }
}

fn encode_cell(context: &Context<'_>, pixels: &[Rgba], x0: u32, y0: u32) -> Cell {
    match context.mode {
        Mode::Ascii => ascii(context, pixels[0], x0, y0),
        Mode::Half => half(context, pixels[0], pixels[1]),
        Mode::Quadrant => blocks::<4>(context, pixels, &QUADRANT),
        Mode::Sextant => blocks::<6>(context, pixels, &SEXTANT),
        Mode::Octant => blocks::<8>(context, pixels, &OCTANT),
        Mode::Braille => braille(context, pixels, x0, y0),
        Mode::Mosaic | Mode::Pixel => mosaic::cell(context, pixels),
    }
}

/// Average of the pixels whose bit is set in `mask`, mixed as light.
fn mean(pixels: &[Rgba], mask: u64) -> Rgba {
    let mut sum = [0f32; 3];
    let mut count = 0u32;
    for (i, p) in pixels.iter().enumerate() {
        if mask >> i & 1 != 0 {
            sum[0] += to_linear(p.r);
            sum[1] += to_linear(p.g);
            sum[2] += to_linear(p.b);
            count += 1;
        }
    }
    if count == 0 {
        return Rgba::BLACK;
    }
    let k = 1.0 / count as f32;
    Rgba::rgb(
        from_linear(sum[0] * k),
        from_linear(sum[1] * k),
        from_linear(sum[2] * k),
    )
}

/// The same hue at full strength, for the modes where the amount of ink already shows the brightness.
fn brighten(c: Rgba) -> Rgba {
    let top = c.r.max(c.g).max(c.b);
    if top == 0 {
        return c;
    }
    let scale = |v: u8| (u32::from(v) * 255 / u32::from(top)) as u8;
    Rgba::rgb(scale(c.r), scale(c.g), scale(c.b))
}

fn ascii(context: &Context<'_>, pixel: Rgba, x: u32, y: u32) -> Cell {
    let light = oklab(pixel)[0].clamp(0.0, 1.0);
    let top = (RAMP.len() - 1) as f32;
    let index = (light * top + context.dither.threshold(x, y)).floor();
    let ch = RAMP[(index as usize).min(RAMP.len() - 1)];
    let background = context.color(context.background);
    if ch == ' ' {
        return cell(' ', Color::Default, background);
    }
    let ink = if context.mono {
        Rgba::WHITE
    } else {
        brighten(pixel)
    };
    cell(ch, context.color(ink), background)
}

fn half(context: &Context<'_>, top: Rgba, bottom: Rgba) -> Cell {
    if top == bottom {
        context.blank(top)
    } else {
        context.two('▀', top, bottom)
    }
}

/// The split of the pixels into two colors that loses the least, tried exhaustively.
fn blocks<const N: usize>(context: &Context<'_>, pixels: &[Rgba], table: &[char]) -> Cell {
    let full: u64 = (1 << N) - 1;
    if pixels.iter().all(|&p| p == pixels[0]) {
        return context.blank(pixels[0]);
    }
    let mut labs = [[0f32; 3]; N];
    let mut total = [0f32; 3];
    for i in 0..N {
        labs[i] = oklab(pixels[i]);
        add(&mut total, labs[i], 1.0);
    }
    // The last pixel stays in the second group (a split and its opposite are the same), so half of the
    // masks are enough. They are visited in Gray code order: one pixel changes group each step.
    let mut mask = 0u64;
    let mut sum = [0f32; 3];
    let mut count = 0usize;
    let mut best = (split_score(sum, 0, total, N), 0u64);
    for step in 1u64..1 << (N - 1) {
        let bit = step.trailing_zeros() as usize;
        mask ^= 1 << bit;
        if mask >> bit & 1 != 0 {
            add(&mut sum, labs[bit], 1.0);
            count += 1;
        } else {
            add(&mut sum, labs[bit], -1.0);
            count -= 1;
        }
        let score = split_score(sum, count, total, N);
        // A tiny margin keeps the first split when two are equal but for rounding.
        if score > best.0 + 1e-6 {
            best = (score, mask);
        }
    }
    let mut mask = best.1;
    if mask == 0 {
        return context.blank(mean(pixels, full));
    }
    // The lighter group is drawn as the character: the same picture gives the same cell every time.
    let light = |m: u64| {
        let (mut l, mut n) = (0.0, 0.0);
        for (i, lab) in labs.iter().enumerate() {
            if m >> i & 1 != 0 {
                l += lab[0];
                n += 1.0;
            }
        }
        l / n
    };
    if light(mask) < light(full ^ mask) {
        mask ^= full;
    }
    context.two(
        table[mask as usize],
        mean(pixels, mask),
        mean(pixels, full ^ mask),
    )
}

#[inline]
fn add(sum: &mut Lab, v: Lab, sign: f32) {
    sum[0] += sign * v[0];
    sum[1] += sign * v[1];
    sum[2] += sign * v[2];
}

/// Higher is better: minimizing the squared error of two flat groups is maximizing this.
#[inline]
fn split_score(a: Lab, count: usize, total: Lab, n: usize) -> f32 {
    let square = |v: Lab| v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    let b = [total[0] - a[0], total[1] - a[1], total[2] - a[2]];
    let mut score = 0.0;
    if count > 0 {
        score += square(a) / count as f32;
    }
    if count < n {
        score += square(b) / (n - count) as f32;
    }
    score
}

/// Bit of the braille character for the dot in column `x` (0-1) and row `y` (0-3).
fn braille_bit(x: usize, y: usize) -> u32 {
    if y < 3 {
        1 << (x * 3 + y)
    } else {
        1 << (6 + x)
    }
}

fn braille(context: &Context<'_>, pixels: &[Rgba], x0: u32, y0: u32) -> Cell {
    let mut light = [0f32; 8];
    for i in 0..8 {
        light[i] = oklab(pixels[i])[0];
    }
    let low = light.iter().fold(1.0f32, |a, &b| a.min(b));
    let high = light.iter().fold(0.0f32, |a, &b| a.max(b));
    // With contrast, the dots draw the shape. A flat cell shows its brightness as the density of the dots,
    // and so does every cell when ordered dithering is on.
    let ordered = matches!(context.dither, Dither::Bayer4 | Dither::Bayer8);
    let shape = !ordered && high - low > 0.12;
    let pattern = if ordered {
        context.dither
    } else {
        Dither::Bayer4
    };
    let mut lit = 0u64;
    for (i, &l) in light.iter().enumerate() {
        let limit = if shape {
            (low + high) / 2.0
        } else {
            pattern.threshold(x0 + i as u32 % 2, y0 + i as u32 / 2)
        };
        if l > limit {
            lit |= 1 << i;
        }
    }
    let background = context.color(context.background);
    if lit == 0 {
        return cell(' ', Color::Default, background);
    }
    let mut dots = 0;
    for i in 0..8 {
        if lit >> i & 1 != 0 {
            dots |= braille_bit(i % 2, i / 2);
        }
    }
    let ch = char::from_u32(0x2800 + dots).unwrap_or(' ');
    // The dots cover only part of the cell: they are drawn at full strength, keeping the hue.
    let ink = if context.mono {
        Rgba::WHITE
    } else {
        brighten(mean(pixels, lit))
    };
    cell(ch, context.color(ink), background)
}
