//! The mosaic mode: of many block characters, the one and the two colors closest to an 8 x 8 block.

use std::sync::OnceLock;

use te_core::cell::Cell;
use te_core::color::Rgba;

use super::tables::{OCTANT, QUADRANT, SEXTANT};
use super::{Context, add, mean, split_score};
use crate::color::{Lab, distance, oklab};

/// Candidates compared exactly after the quick ranking.
const SHORTLIST: usize = 8;

/// A character and the pixels of an 8 x 8 block it covers (bit `y * 8 + x`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Glyph {
    pub(super) mask: u64,
    pub(super) ch: char,
}

/// The pixels of a block that match `inside`.
fn pattern(inside: impl Fn(u32, u32) -> bool) -> u64 {
    let mut mask = 0;
    for y in 0..8 {
        for x in 0..8 {
            if inside(x, y) {
                mask |= 1 << (y * 8 + x);
            }
        }
    }
    mask
}

/// A pattern of `rows.len() - 1` rows and 2 columns, bit 0 top left.
fn grid_pattern(bits: usize, rows: &[u32]) -> u64 {
    pattern(|x, y| {
        let row = rows.windows(2).position(|r| y >= r[0] && y < r[1]);
        row.is_some_and(|row| bits >> (row * 2 + (x / 4) as usize) & 1 != 0)
    })
}

fn build(sextants: bool, octants: bool) -> Vec<Glyph> {
    let mut list: Vec<Glyph> = Vec::new();
    // A pattern and its opposite look the same with the colors swapped: only the first one is kept, so
    // the characters that most fonts have are added first.
    let mut push = |mask: u64, ch: char| {
        if !list.iter().any(|g| g.mask == mask || g.mask == !mask) {
            list.push(Glyph { mask, ch });
        }
    };
    for (bits, &ch) in QUADRANT.iter().enumerate() {
        push(grid_pattern(bits, &[0, 4, 8]), ch);
    }
    // Lower eighths, then left eighths.
    for (n, ch) in (1..8).zip(['▁', '▂', '▃', '▄', '▅', '▆', '▇']) {
        push(pattern(|_, y| y >= 8 - n), ch);
    }
    for (n, ch) in (1..8).zip(['▏', '▎', '▍', '▌', '▋', '▊', '▉']) {
        push(pattern(|x, _| x < n), ch);
    }
    if sextants {
        for (bits, &ch) in SEXTANT.iter().enumerate() {
            push(grid_pattern(bits, &[0, 3, 5, 8]), ch);
        }
    }
    if octants {
        for (bits, &ch) in OCTANT.iter().enumerate() {
            push(grid_pattern(bits, &[0, 2, 4, 6, 8]), ch);
        }
    }
    list
}

/// The characters mosaic may use.
pub(super) fn glyphs(sextants: bool, octants: bool) -> &'static [Glyph] {
    static LISTS: [OnceLock<Vec<Glyph>>; 4] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    LISTS[usize::from(sextants) * 2 + usize::from(octants)].get_or_init(|| build(sextants, octants))
}

pub(super) fn cell(context: &Context<'_>, pixels: &[Rgba]) -> Cell {
    if pixels.iter().all(|&p| p == pixels[0]) {
        return context.blank(pixels[0]);
    }
    let mut labs = [[0f32; 3]; 64];
    let (mut darkest, mut lightest) = (0, 0);
    let mut total = [0f32; 3];
    for i in 0..64 {
        labs[i] = oklab(pixels[i]);
        add(&mut total, labs[i], 1.0);
        if labs[i][0] < labs[darkest][0] {
            darkest = i;
        }
        if labs[i][0] > labs[lightest][0] {
            lightest = i;
        }
    }

    // Two-means: split the pixels into the two colors that describe the block.
    let mut centers: [Lab; 2] = [labs[darkest], labs[lightest]];
    if distance(centers[0], centers[1]) < 1e-6 {
        // Same brightness, different colors: start from the pixel farthest from the first.
        let far = (0..64).max_by(|&a, &b| {
            distance(labs[a], centers[0]).total_cmp(&distance(labs[b], centers[0]))
        });
        centers[1] = labs[far.unwrap_or(0)];
    }
    let mut split = 0u64;
    for _ in 0..3 {
        let mut next = 0u64;
        for (i, &lab) in labs.iter().enumerate() {
            let second = distance(lab, centers[1]) < distance(lab, centers[0]);
            next |= u64::from(second) << i;
        }
        if next == split {
            break;
        }
        split = next;
        // The second center is the average of its pixels, the first one of the rest.
        let mut sum = [0f32; 3];
        let mut rest = split;
        while rest != 0 {
            add(&mut sum, labs[rest.trailing_zeros() as usize], 1.0);
            rest &= rest - 1;
        }
        let count = split.count_ones() as f32;
        if count > 0.0 {
            centers[1] = [sum[0] / count, sum[1] / count, sum[2] / count];
        }
        if count < 64.0 {
            let n = 64.0 - count;
            centers[0] = [
                (total[0] - sum[0]) / n,
                (total[1] - sum[1]) / n,
                (total[2] - sum[2]) / n,
            ];
        }
    }

    // Shortlist the characters whose shape is closest to that split, either way round.
    let mut shortlist = [(u32::MAX, 0usize); SHORTLIST];
    for (i, glyph) in context.glyphs.iter().enumerate() {
        let differs = (glyph.mask ^ split).count_ones();
        let score = differs.min(64 - differs);
        if score < shortlist[SHORTLIST - 1].0 {
            let at = shortlist.partition_point(|s| s.0 <= score);
            shortlist.copy_within(at..SHORTLIST - 1, at + 1);
            shortlist[at] = (score, i);
        }
    }
    // Then measure the real error of each.
    let mut best = (f32::MIN, 0usize);
    for &(_, i) in shortlist.iter().filter(|s| s.0 != u32::MAX) {
        let mask = context.glyphs[i].mask;
        let mut sum = [0f32; 3];
        let mut rest = mask;
        while rest != 0 {
            add(&mut sum, labs[rest.trailing_zeros() as usize], 1.0);
            rest &= rest - 1;
        }
        let fit = split_score(sum, mask.count_ones() as usize, total, 64);
        if fit > best.0 + 1e-5 {
            best = (fit, i);
        }
    }

    let glyph = context.glyphs[best.1];
    match glyph.mask {
        0 | u64::MAX => context.blank(mean(pixels, !0)),
        mask => context.two(glyph.ch, mean(pixels, mask), mean(pixels, !mask)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_character_is_the_opposite_of_another() {
        for (sextants, octants) in [(false, false), (true, false), (false, true), (true, true)] {
            let list = glyphs(sextants, octants);
            for (i, a) in list.iter().enumerate() {
                for b in &list[i + 1..] {
                    assert!(a.mask != b.mask && a.mask != !b.mask, "{} {}", a.ch, b.ch);
                }
            }
        }
        // 16 quadrants make 8 pairs; eighths add 1, 2, 3, 5, 6, 7 rows and columns.
        assert_eq!(glyphs(false, false).len(), 20);
    }
}
