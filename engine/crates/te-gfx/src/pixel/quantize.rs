//! Reducing a picture to the few colors a Sixel image can hold: the colors themselves if there are few
//! enough, and otherwise a palette made for the picture by median cut.

use rayon::prelude::*;

use crate::dither::Dither;

/// A picture as numbers of colors: the colors, and which one each pixel has.
#[derive(Debug)]
pub(super) struct Indexed {
    pub palette: Vec<[u8; 3]>,
    pub pixels: Vec<u8>,
}

/// Bits of each channel that tell the boxes of colors apart.
const BITS: u32 = 5;
/// Boxes of 8 x 8 x 8 colors that the color space is made of.
const BINS: usize = 1 << (3 * BITS);
/// Most cells that the colors of a picture are told apart by, when it has them in few boxes.
const MOST_CELLS: usize = 64 * 1024;
/// A box without pixels, which has no number.
const NO_SLOT: u32 = u32::MAX;
/// How much each channel counts when colors are compared: the eye tells greens apart best.
const WEIGHTS: [f32; 3] = [2.0, 4.0, 3.0];
/// Pixels handed to each thread at a time.
const CHUNK: usize = 16 * 1024;

fn bin(c: [u8; 3]) -> usize {
    let cut = |v: u8| usize::from(v >> (8 - BITS));
    cut(c[0]) << (2 * BITS) | cut(c[1]) << BITS | cut(c[2])
}

/// How finely the colors of a picture are told apart, in the histogram and in the lookup table: by box,
/// or, when the picture has colors in few boxes, by cutting each of those in 8, 64 or 512 cells. Without
/// that, shades that are close together, as in a dark picture or in a sky, would get one color per box.
struct Cells {
    /// Bits of each channel that tell the cells of a box apart: 0 to 3, the last being a cell per color.
    extra: u32,
    /// For each box, its number among those with pixels. Empty when `extra` is 0.
    slots: Vec<u32>,
    /// The boxes with pixels, in order.
    boxes: Vec<usize>,
}

impl Cells {
    fn new(pixels: &[[u8; 3]]) -> Self {
        let mut has = vec![false; BINS];
        for &c in pixels {
            has[bin(c)] = true;
        }
        let boxes: Vec<usize> = (0..BINS).filter(|&i| has[i]).collect();
        let extra = (1..=8 - BITS)
            .rev()
            .find(|extra| boxes.len() << (3 * extra) <= MOST_CELLS)
            .unwrap_or(0);
        let mut slots = Vec::new();
        if extra > 0 {
            slots = vec![NO_SLOT; BINS];
            for (slot, &i) in (0..).zip(&boxes) {
                slots[i] = slot;
            }
        }
        Self {
            extra,
            slots,
            boxes,
        }
    }

    /// Number of cells.
    fn len(&self) -> usize {
        if self.extra == 0 {
            BINS
        } else {
            self.boxes.len() << (3 * self.extra)
        }
    }

    /// The cell of a color, or `None` if it is in a box without pixels, which only dithering asks about.
    #[inline]
    fn of(&self, c: [u8; 3]) -> Option<usize> {
        if self.extra == 0 {
            return Some(bin(c));
        }
        let slot = self.slots[bin(c)];
        let low = |v: u8| usize::from(v >> (8 - BITS - self.extra)) & ((1 << self.extra) - 1);
        (slot != NO_SLOT).then(|| {
            (slot as usize) << (3 * self.extra)
                | low(c[0]) << (2 * self.extra)
                | low(c[1]) << self.extra
                | low(c[2])
        })
    }

    /// The color in the middle of a cell.
    fn middle(&self, cell: usize) -> [f32; 3] {
        let extra = self.extra;
        let box_of = if extra == 0 {
            cell
        } else {
            self.boxes[cell >> (3 * extra)]
        };
        middle(box_of, cell, extra)
    }
}

/// The color in the middle of the cell `cell` of the box `box_of`, cut in `extra` bits per channel.
fn middle(box_of: usize, cell: usize, extra: u32) -> [f32; 3] {
    let step = 1 << (8 - BITS - extra);
    [2, 1, 0].map(|channel: u32| {
        let high = (box_of >> (channel * BITS)) & ((1 << BITS) - 1);
        let low = (cell >> (channel * extra)) & ((1 << extra) - 1);
        (((high << extra) | low) * step + step / 2) as f32
    })
}

/// Reduces the pixels, `width` per row, to at most `colors` colors (2 to 256). Dithering only applies
/// when colors have to be lost.
pub(super) fn quantize(pixels: &[[u8; 3]], width: usize, colors: usize, dither: Dither) -> Indexed {
    let colors = colors.clamp(2, 256);
    if let Some(exact) = exact(pixels, colors) {
        return exact;
    }
    let cells = Cells::new(pixels);
    let (palette, filled) = median_cut(pixels, &cells, colors);
    let table = Table::new(&palette, cells, filled, dither);
    let pixels = match dither {
        Dither::None => pixels
            .par_iter()
            .with_min_len(CHUNK)
            .map(|&c| table.color(c))
            .collect(),
        Dither::Bayer4 | Dither::Bayer8 => {
            // Weaker than for a fixed palette: these colors already sit where the picture needs them.
            let spread = 128.0 / (palette.len() as f32).cbrt().max(1.0);
            pixels
                .par_iter()
                .with_min_len(CHUNK)
                .enumerate()
                .map(|(i, &c)| {
                    let (x, y) = ((i % width.max(1)) as u32, (i / width.max(1)) as u32);
                    let t = (dither.threshold(x, y) - 0.5) * spread;
                    let shift = |v: u8| (f32::from(v) + t).clamp(0.0, 255.0) as u8;
                    table.color(c.map(shift))
                })
                .collect()
        }
        Dither::FloydSteinberg => diffuse(pixels, width.max(1), &palette, &table),
    };
    Indexed { palette, pixels }
}

/// The picture with its own colors, if it has no more than `colors`.
fn exact(pixels: &[[u8; 3]], colors: usize) -> Option<Indexed> {
    const SLOTS: usize = 1024;
    const EMPTY: u32 = u32::MAX;
    let mut keys = [EMPTY; SLOTS];
    let mut values = [0u8; SLOTS];
    let mut palette = Vec::new();
    let mut out = Vec::with_capacity(pixels.len());
    let (mut last_key, mut last_value) = (EMPTY, 0u8);
    for &c in pixels {
        let key = u32::from_be_bytes([0, c[0], c[1], c[2]]);
        if key != last_key {
            let mut slot = (key.wrapping_mul(0x9E37_79B1) >> 22) as usize;
            loop {
                if keys[slot] == key {
                    break;
                }
                if keys[slot] == EMPTY {
                    if palette.len() == colors {
                        return None;
                    }
                    keys[slot] = key;
                    values[slot] = palette.len() as u8;
                    palette.push(c);
                    break;
                }
                slot = (slot + 1) % SLOTS;
            }
            (last_key, last_value) = (key, values[slot]);
        }
        out.push(last_value);
    }
    Some(Indexed {
        palette,
        pixels: out,
    })
}

/// The pixels that fall in one cell of the histogram.
#[derive(Debug, Clone, Copy)]
struct Bin {
    index: usize,
    count: u64,
    sum: [u64; 3],
    mean: [f32; 3],
}

/// A group of bins that will get one color.
#[derive(Debug, Clone, Copy)]
struct Group {
    from: usize,
    to: usize,
    /// How much the colors of the group differ from each other along `axis`, counting every pixel.
    spread: f32,
    axis: usize,
}

fn group(bins: &[Bin], from: usize, to: usize) -> Group {
    let part = &bins[from..to];
    let count: f32 = part.iter().map(|b| b.count as f32).sum();
    let mut best = Group {
        from,
        to,
        spread: 0.0,
        axis: 0,
    };
    if part.len() < 2 {
        return best;
    }
    for (axis, weight) in WEIGHTS.iter().enumerate() {
        let mean = part
            .iter()
            .map(|b| b.mean[axis] * b.count as f32)
            .sum::<f32>()
            / count;
        let spread = part
            .iter()
            .map(|b| (b.mean[axis] - mean).powi(2) * b.count as f32)
            .sum::<f32>()
            * weight;
        if spread > best.spread {
            (best.spread, best.axis) = (spread, axis);
        }
    }
    best
}

/// A palette of at most `colors` for these pixels, and the cells that have pixels.
fn median_cut(pixels: &[[u8; 3]], cells: &Cells, colors: usize) -> (Vec<[u8; 3]>, Vec<usize>) {
    let mut count = vec![0u64; cells.len()];
    let mut sum = vec![[0u64; 3]; cells.len()];
    for &c in pixels {
        // The box of a pixel has pixels, so it has its cells.
        let i = cells.of(c).unwrap_or(0);
        count[i] += 1;
        for k in 0..3 {
            sum[i][k] += u64::from(c[k]);
        }
    }
    let mut bins: Vec<Bin> = (0..cells.len())
        .filter(|&i| count[i] > 0)
        .map(|i| Bin {
            index: i,
            count: count[i],
            sum: sum[i],
            mean: sum[i].map(|s| s as f32 / count[i] as f32),
        })
        .collect();
    let filled = bins.iter().map(|b| b.index).collect();

    let mut groups = vec![group(&bins, 0, bins.len())];
    while groups.len() < colors {
        // The group whose colors differ the most is cut in two halves of about as many pixels each.
        let Some((widest, g)) = groups
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, g)| g.spread > 0.0)
            .max_by(|a, b| a.1.spread.total_cmp(&b.1.spread))
        else {
            break;
        };
        let part = &mut bins[g.from..g.to];
        part.sort_by(|a, b| a.mean[g.axis].total_cmp(&b.mean[g.axis]));
        let half = part.iter().map(|b| b.count).sum::<u64>() / 2;
        let mut seen = 0;
        let mut cut = 0;
        while cut + 1 < part.len() && seen < half {
            seen += part[cut].count;
            cut += 1;
        }
        let cut = g.from + cut.max(1);
        groups[widest] = group(&bins, g.from, cut);
        groups.push(group(&bins, cut, g.to));
    }

    let palette = groups
        .iter()
        .filter(|g| g.to > g.from)
        .map(|g| {
            let part = &bins[g.from..g.to];
            let total: u64 = part.iter().map(|b| b.count).sum();
            let channel = |k: usize| {
                let sum: u64 = part.iter().map(|b| b.sum[k]).sum();
                ((sum + total / 2) / total) as u8
            };
            [channel(0), channel(1), channel(2)]
        })
        .collect();
    (palette, filled)
}

/// For each color that may be asked about, the number of the closest color of the palette.
struct Table {
    cells: Cells,
    /// By cell.
    fine: Vec<u8>,
    /// By box, for dithering, which moves pixels into boxes without cells of their own.
    boxes: Vec<u8>,
}

impl Table {
    /// Without dithering only the cells that have pixels, `filled`, are needed.
    fn new(palette: &[[u8; 3]], cells: Cells, filled: Vec<usize>, dither: Dither) -> Self {
        let nearest = |c: [f32; 3]| {
            let mut best = (0, f32::MAX);
            for (i, p) in palette.iter().enumerate() {
                let d: f32 = (0..3)
                    .map(|k| (c[k] - f32::from(p[k])).powi(2) * WEIGHTS[k])
                    .sum();
                if d < best.1 {
                    best = (i, d);
                }
            }
            best.0 as u8
        };
        let mut fine = vec![0u8; cells.len()];
        let mut boxes = Vec::new();
        if dither == Dither::None {
            let found: Vec<u8> = filled
                .par_iter()
                .map(|&i| nearest(cells.middle(i)))
                .collect();
            for (i, color) in filled.into_iter().zip(found) {
                fine[i] = color;
            }
        } else {
            fine.par_iter_mut()
                .enumerate()
                .for_each(|(i, slot)| *slot = nearest(cells.middle(i)));
            if cells.extra > 0 {
                boxes = (0..BINS)
                    .into_par_iter()
                    .map(|i| nearest(middle(i, i, 0)))
                    .collect();
            }
        }
        Self { cells, fine, boxes }
    }

    #[inline]
    fn color(&self, c: [u8; 3]) -> u8 {
        match self.cells.of(c) {
            Some(cell) => self.fine[cell],
            None => self.boxes[bin(c)],
        }
    }
}

/// Floyd-Steinberg, left to right and right to left on alternate rows.
fn diffuse(pixels: &[[u8; 3]], width: usize, palette: &[[u8; 3]], table: &Table) -> Vec<u8> {
    let mut out = vec![0u8; pixels.len()];
    // Errors carried to this row and to the next one, with one spare column on each side.
    let mut here = vec![[0f32; 3]; width + 2];
    let mut below = vec![[0f32; 3]; width + 2];
    for (y, (line, chosen)) in pixels.chunks(width).zip(out.chunks_mut(width)).enumerate() {
        let reverse = y % 2 == 1;
        for step in 0..line.len() {
            let x = if reverse { line.len() - 1 - step } else { step };
            let mut wanted = [0f32; 3];
            let mut asked = [0u8; 3];
            for k in 0..3 {
                wanted[k] = (f32::from(line[x][k]) + here[x + 1][k]).clamp(0.0, 255.0);
                asked[k] = wanted[k] as u8;
            }
            let color = table.color(asked);
            chosen[x] = color;
            let got = palette[usize::from(color)];
            let ahead = if reverse { x } else { x + 2 };
            let behind = if reverse { x + 2 } else { x };
            for k in 0..3 {
                let error = wanted[k] - f32::from(got[k]);
                here[ahead][k] += error * 7.0 / 16.0;
                below[behind][k] += error * 3.0 / 16.0;
                below[x + 1][k] += error * 5.0 / 16.0;
                below[ahead][k] += error * 1.0 / 16.0;
            }
        }
        std::mem::swap(&mut here, &mut below);
        below.fill([0.0; 3]);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::*;

    fn gradient(width: usize, height: usize) -> Vec<[u8; 3]> {
        (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                [
                    (x * 255 / width) as u8,
                    (y * 255 / height) as u8,
                    ((x + y) * 255 / (width + height)) as u8,
                ]
            })
            .collect()
    }

    #[test]
    fn few_colors_are_kept_exactly() {
        let pixels: Vec<[u8; 3]> = (0..1000).map(|i| [(i % 7) as u8, 200, 3]).collect();
        let found = quantize(&pixels, 100, 256, Dither::FloydSteinberg);
        assert_eq!(found.palette.len(), 7);
        for (&p, &i) in pixels.iter().zip(&found.pixels) {
            assert_eq!(found.palette[usize::from(i)], p);
        }
    }

    #[test]
    fn many_colors_are_reduced_and_stay_close() {
        let (w, h) = (160, 100);
        let pixels = gradient(w, h);
        for dither in Dither::ALL {
            for colors in [2, 16, 256] {
                let found = quantize(&pixels, w, colors, dither);
                assert!(found.palette.len() <= colors, "{}", found.palette.len());
                assert_eq!(found.pixels.len(), pixels.len());
                let error: f64 = pixels
                    .iter()
                    .zip(&found.pixels)
                    .flat_map(|(p, &i)| {
                        let q = found.palette[usize::from(i)];
                        (0..3).map(move |k| (f64::from(p[k]) - f64::from(q[k])).powi(2))
                    })
                    .sum::<f64>()
                    / (pixels.len() * 3) as f64;
                let limit = match colors {
                    2 => 80.0f64,
                    16 => 30.0,
                    _ => 9.0,
                };
                assert!(
                    error.sqrt() < limit,
                    "{colors} colors, {}: {}",
                    dither.name(),
                    error.sqrt()
                );
            }
        }
    }

    /// The colors of the palette that `pixels` use, and how far they are from them, root mean square.
    fn used_and_error(pixels: &[[u8; 3]], found: &Indexed, part: Range<usize>) -> (usize, f64) {
        let mut used = [false; 256];
        let mut error = 0.0;
        for i in part.clone() {
            used[usize::from(found.pixels[i])] = true;
            let q = found.palette[usize::from(found.pixels[i])];
            error += (0..3)
                .map(|k| (f64::from(pixels[i][k]) - f64::from(q[k])).powi(2))
                .sum::<f64>();
        }
        (
            used.iter().filter(|&&u| u).count(),
            (error / (part.len() * 3) as f64).sqrt(),
        )
    }

    /// Colors that are all close together still get a palette of their own, not one color for each
    /// cell of 8 x 8 x 8 that they are in.
    #[test]
    fn a_dark_picture_is_not_flattened() {
        for levels in [8, 32] {
            let mut state = 7u32;
            let pixels: Vec<[u8; 3]> = (0..40_000)
                .map(|_| {
                    [0; 3].map(|_| {
                        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                        ((state >> 16) % levels) as u8
                    })
                })
                .collect();
            for dither in Dither::ALL {
                let found = quantize(&pixels, 200, 256, dither);
                let (used, error) = used_and_error(&pixels, &found, 0..pixels.len());
                assert!(used > 200, "{levels} levels, {}: {used}", dither.name());
                let limit = f64::from(levels) / 8.0;
                if dither == Dither::None {
                    assert!(error <= limit, "{levels} levels: {error}");
                }
            }
        }
    }

    /// A smooth sky keeps its shades when something small in the picture has colors of all kinds.
    #[test]
    fn a_gradient_beside_many_colors_is_not_banded() {
        let (w, sky) = (200, 200 * 100);
        let mut pixels: Vec<[u8; 3]> = (0..sky)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                [90 + x * 60 / w, 140 + x * 60 / w, 200 + y * 40 / 100].map(|v| v as u8)
            })
            .collect();
        pixels.extend((0..w * 5).map(|i| {
            let (x, y) = (i % w, i / w);
            [x * 255 / w, 255 - x * 255 / w, y * 50].map(|v| v as u8)
        }));
        let found = quantize(&pixels, w, 256, Dither::None);
        let (used, error) = used_and_error(&pixels, &found, 0..sky);
        assert!(used > 100, "{used}");
        assert!(error < 2.5, "{error}");
    }

    #[test]
    fn odd_sizes_do_not_panic() {
        assert!(quantize(&[], 0, 256, Dither::None).pixels.is_empty());
        let one = quantize(&[[1, 2, 3]], 1, 0, Dither::FloydSteinberg);
        assert_eq!((one.palette.len(), one.pixels.len()), (1, 1));
        // The last row can be shorter than the others.
        let pixels = gradient(30, 30);
        for dither in Dither::ALL {
            assert_eq!(quantize(&pixels[..899], 30, 4, dither).pixels.len(), 899);
        }
    }
}
