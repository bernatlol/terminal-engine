//! A picture of a grid of cells, to check what a terminal would show without one.
//!
//! Block and braille characters are drawn by their shape, exactly; text uses a small built-in font, so
//! letters look different from a real terminal's.

use std::collections::HashMap;
use std::sync::OnceLock;

use font8x8::UnicodeFonts;
use te_core::cell::{Attrs, CONTINUATION, CellGrid, Color};
use te_core::color::Rgba;

use crate::color::Palette;
use crate::encode::tables::{OCTANT, QUADRANT, SEXTANT};
use crate::framebuffer::Framebuffer;

/// Width of a cell in the picture.
pub const CELL_WIDTH: u32 = 8;
/// Height of a cell in the picture.
pub const CELL_HEIGHT: u32 = 16;

/// Text color where the grid says "default".
const FOREGROUND: Rgba = Rgba::rgb(204, 204, 204);
/// Background color where the grid says "default".
const BACKGROUND: Rgba = Rgba::rgb(12, 12, 12);

/// The ink of a cell: one bit per pixel, bit 0 on the left, one row per entry.
type Shape = [u8; 16];

/// A shape that covers the pixels where `inside` is true.
fn shape(inside: impl Fn(u32, u32) -> bool) -> Shape {
    let mut out = [0u8; 16];
    for (y, row) in out.iter_mut().enumerate() {
        for x in 0..8 {
            if inside(x, y as u32) {
                *row |= 1 << x;
            }
        }
    }
    out
}

/// The shape of a 2-column pattern whose rows end at the given heights.
fn pattern(bits: usize, rows: &[u32]) -> Shape {
    shape(|x, y| {
        let row = rows.windows(2).position(|r| y >= r[0] && y < r[1]);
        row.is_some_and(|row| bits >> (row * 2 + (x / 4) as usize) & 1 != 0)
    })
}

/// Shapes of the block, braille and shade characters.
fn block_shapes() -> &'static HashMap<char, Shape> {
    static SHAPES: OnceLock<HashMap<char, Shape>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        let mut map = HashMap::new();
        for (bits, &ch) in OCTANT.iter().enumerate() {
            map.insert(ch, pattern(bits, &[0, 4, 8, 12, 16]));
        }
        for (bits, &ch) in SEXTANT.iter().enumerate() {
            map.insert(ch, pattern(bits, &[0, 5, 11, 16]));
        }
        for (bits, &ch) in QUADRANT.iter().enumerate() {
            map.insert(ch, pattern(bits, &[0, 8, 16]));
        }
        for (n, ch) in (1..8).zip(['▁', '▂', '▃', '▄', '▅', '▆', '▇']) {
            map.insert(ch, shape(|_, y| y >= 16 - 2 * n));
        }
        for (n, ch) in (1..8).zip(['▏', '▎', '▍', '▌', '▋', '▊', '▉']) {
            map.insert(ch, shape(|x, _| x < n));
        }
        map.insert('▔', shape(|_, y| y < 2));
        map.insert('▕', shape(|x, _| x == 7));
        map.insert('░', shape(|x, y| x % 2 == 0 && y % 2 == 0));
        map.insert('▒', shape(|x, y| (x + y) % 2 == 0));
        map.insert('▓', shape(|x, y| x % 2 == 0 || y % 2 == 0));
        // Braille dots are small squares, so they can be told apart from solid blocks.
        for dots in 0..256u32 {
            let Some(ch) = char::from_u32(0x2800 + dots) else {
                continue;
            };
            let dot = |x: u32, y: u32| if y < 3 { x * 3 + y } else { 6 + x };
            map.insert(
                ch,
                shape(|x, y| {
                    let inside = (1..3).contains(&(x % 4)) && (1..3).contains(&(y % 4));
                    inside && dots >> dot(x / 4, y / 4) & 1 != 0
                }),
            );
        }
        map
    })
}

/// The 8 x 8 drawing of a character in the built-in font.
fn font_glyph(ch: char) -> Option<[u8; 8]> {
    font8x8::BASIC_FONTS
        .get(ch)
        .or_else(|| font8x8::LATIN_FONTS.get(ch))
        .or_else(|| font8x8::BOX_FONTS.get(ch))
        .or_else(|| font8x8::GREEK_FONTS.get(ch))
        .or_else(|| font8x8::HIRAGANA_FONTS.get(ch))
        .or_else(|| punctuation(ch))
}

/// Raised and lowered digits and signs: a small drawing of 3 x 5 pixels at the top or the bottom of
/// the cell.
fn script(ch: char) -> Option<[u8; 8]> {
    // Five rows of three pixels, the lowest bit at the left.
    const SMALL: [[u8; 5]; 15] = [
        [7, 5, 5, 5, 7],
        [2, 3, 2, 2, 7],
        [7, 4, 7, 1, 7],
        [7, 4, 6, 4, 7],
        [5, 5, 7, 4, 4],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 5, 7],
        [7, 4, 4, 2, 2],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 4, 7],
        [0, 2, 7, 2, 0],
        [0, 0, 7, 0, 0],
        [0, 7, 0, 7, 0],
        [4, 2, 2, 2, 4],
        [1, 2, 2, 2, 1],
    ];
    let (rows, top) = match ch {
        '\u{2070}' => (SMALL[0], 0),
        '\u{b9}' => (SMALL[1], 0),
        '\u{b2}' => (SMALL[2], 0),
        '\u{b3}' => (SMALL[3], 0),
        '\u{2074}'..='\u{2079}' => (SMALL[4 + (ch as usize - 0x2074)], 0),
        '\u{207a}'..='\u{207e}' => (SMALL[10 + (ch as usize - 0x207a)], 0),
        '\u{2071}' => ([2, 0, 2, 2, 2], 0),
        '\u{207f}' => ([0, 3, 5, 5, 5], 0),
        '\u{2080}'..='\u{208e}' => (SMALL[ch as usize - 0x2080], 3),
        _ => return None,
    };
    let mut glyph = [0; 8];
    for (row, bits) in glyph[top..].iter_mut().zip(rows) {
        *row = bits << 2;
    }
    Some(glyph)
}

/// Punctuation and signs common in text that the font does not have, drawn the same way: one byte per
/// row, the lowest bit at the left.
fn punctuation(ch: char) -> Option<[u8; 8]> {
    if let Some(script) = script(ch) {
        return Some(script);
    }
    Some(match ch {
        '\u{2013}' => [0, 0, 0, 0x3e, 0, 0, 0, 0],
        '\u{2014}' => [0, 0, 0, 0xff, 0, 0, 0, 0],
        '\u{2018}' => [0x0c, 0x06, 0x06, 0, 0, 0, 0, 0],
        '\u{2019}' => [0x0c, 0x0c, 0x06, 0, 0, 0, 0, 0],
        '\u{201c}' => [0x6c, 0x36, 0x36, 0, 0, 0, 0, 0],
        '\u{201d}' => [0x36, 0x36, 0x1b, 0, 0, 0, 0, 0],
        '\u{2022}' => [0, 0, 0x18, 0x3c, 0x3c, 0x18, 0, 0],
        '\u{2026}' => [0, 0, 0, 0, 0, 0xdb, 0xdb, 0],
        '\u{2039}' => [0, 0x18, 0x0c, 0x06, 0x0c, 0x18, 0, 0],
        '\u{203a}' => [0, 0x06, 0x0c, 0x18, 0x0c, 0x06, 0, 0],
        '\u{2190}' => [0, 0x08, 0x0c, 0xfe, 0x0c, 0x08, 0, 0],
        '\u{2192}' => [0, 0x10, 0x30, 0x7f, 0x30, 0x10, 0, 0],
        '\u{21bb}' => [0, 0x5c, 0x62, 0x72, 0x02, 0x42, 0x3c, 0],
        '\u{25ab}' => [0, 0, 0x3c, 0x24, 0x24, 0x3c, 0, 0],
        '\u{25b8}' => [0, 0x04, 0x0c, 0x1c, 0x0c, 0x04, 0, 0],
        '\u{25be}' => [0, 0, 0, 0x3e, 0x1c, 0x08, 0, 0],
        _ => return None,
    })
}

/// The shape of a character `width` cells wide, one entry per row. Unknown characters are a hollow box.
fn glyph(ch: char, width: u32) -> [u16; 16] {
    let mut out = [0u16; 16];
    if width == 1
        && let Some(shape) = block_shapes().get(&ch)
    {
        for (row, &bits) in out.iter_mut().zip(shape) {
            *row = u16::from(bits);
        }
        return out;
    }
    if let Some(font) = font_glyph(ch) {
        for (y, row) in out.iter_mut().enumerate() {
            let bits = u16::from(font[y / 2]);
            *row = if width == 2 {
                (0..8).fold(0, |wide, x| wide | (((bits >> x) & 1) * (0b11 << (2 * x))))
            } else {
                bits
            };
        }
        return out;
    }
    let right = 8 * width - 2;
    for (y, row) in out.iter_mut().enumerate().take(14).skip(2) {
        *row = if y == 2 || y == 13 {
            (1..=right).fold(0, |bits, x| bits | 1 << x)
        } else {
            1 << 1 | 1 << right
        };
    }
    out
}

/// The sRGB value of a cell color.
fn value(color: Color, default: Rgba) -> Rgba {
    match color {
        Color::Default => default,
        Color::Indexed(n @ 0..=15) => Palette::ansi16().colors()[usize::from(n)],
        Color::Indexed(n) => Palette::xterm256().colors()[usize::from(n) - 16],
        Color::Rgb(r, g, b) => Rgba::rgb(r, g, b),
    }
}

/// Draws the grid, [`CELL_WIDTH`] × [`CELL_HEIGHT`] pixels per cell.
pub fn render(grid: &CellGrid) -> Framebuffer {
    let mut out = Framebuffer::filled(
        u32::from(grid.cols()) * CELL_WIDTH,
        u32::from(grid.rows()) * CELL_HEIGHT,
        BACKGROUND,
    );
    for row in 0..grid.rows() {
        for col in 0..grid.cols() {
            let Some(&cell) = grid.get(col, row) else {
                continue;
            };
            if cell.ch == CONTINUATION {
                continue;
            }
            let wide = grid.get(col + 1, row).is_some_and(|c| c.ch == CONTINUATION);
            let width = if wide { 2 } else { 1 };
            let style = cell.style;
            let mut fg = value(style.fg, FOREGROUND);
            let mut bg = value(style.bg, BACKGROUND);
            if style.attrs.contains(Attrs::REVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let mut ink = glyph(cell.ch, width);
            if style.attrs.contains(Attrs::BOLD) && cell.ch != ' ' {
                ink.iter_mut().for_each(|r| *r |= *r << 1);
            }
            if style.attrs.contains(Attrs::UNDERLINE) {
                ink[14] = u16::MAX;
            }
            let (x0, y0) = (u32::from(col) * CELL_WIDTH, u32::from(row) * CELL_HEIGHT);
            for (y, bits) in ink.iter().enumerate() {
                for x in 0..CELL_WIDTH * width {
                    let color = if bits >> x & 1 != 0 { fg } else { bg };
                    out.set((x0 + x) as i32, (y0 + y as u32) as i32, color);
                }
            }
        }
    }
    out
}

/// The characters of the grid, one line per row, without colors or trailing spaces.
pub fn to_text(grid: &CellGrid) -> String {
    let mut text = String::new();
    for line in grid.cells().chunks(usize::from(grid.cols()).max(1)) {
        let chars: String = line
            .iter()
            .map(|c| c.ch)
            .filter(|&c| c != CONTINUATION)
            .collect();
        text.push_str(chars.trim_end());
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use te_core::cell::{Cell, Style};

    use super::*;

    fn one(ch: char) -> Framebuffer {
        let mut grid = CellGrid::new(1, 1);
        let style = Style {
            fg: Color::Rgb(255, 0, 0),
            bg: Color::Rgb(0, 0, 255),
            ..Style::default()
        };
        grid.set(0, 0, Cell { ch, style });
        render(&grid)
    }

    fn inked(image: &Framebuffer) -> usize {
        image.pixels().iter().filter(|p| p.r == 255).count()
    }

    #[test]
    fn blocks_cover_their_share_of_the_cell() {
        assert_eq!(inked(&one(' ')), 0);
        assert_eq!(inked(&one('█')), 128);
        assert_eq!(inked(&one('▀')), 64);
        assert_eq!(inked(&one('▘')), 32);
        assert_eq!(inked(&one('▂')), 32);
        assert_eq!(inked(&one('▍')), 48);
        assert_eq!(inked(&one('⣿')), 8 * 4);
        assert_eq!(inked(&one('\u{1CD00}')), 16);
        assert_eq!(one('▀').get(0, 0), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(one('▀').get(0, 15), Some(Rgba::rgb(0, 0, 255)));
    }

    #[test]
    fn letters_and_unknown_characters_have_ink() {
        for ch in ['A', 'ñ', '┼', 'Ω', '\u{E000}'] {
            let ink = inked(&one(ch));
            assert!(ink > 0 && ink < 128, "{ch:?}: {ink}");
        }
    }

    #[test]
    fn raised_and_lowered_digits_are_drawn() {
        for ch in "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿⁱ₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎".chars()
        {
            assert!(font_glyph(ch).is_some(), "{ch}");
        }
    }

    #[test]
    fn every_block_character_is_known() {
        let known = |ch: &char| *ch == ' ' || block_shapes().contains_key(ch);
        assert!(QUADRANT.iter().all(known));
        assert!(SEXTANT.iter().all(known));
        assert!(OCTANT.iter().all(known));
    }

    #[test]
    fn wide_characters_span_two_cells() {
        let mut grid = CellGrid::new(2, 1);
        grid.put_text(0, 0, "漢", Style::default());
        let image = render(&grid);
        let right_half = (8..16).any(|x| image.get(x, 7) != Some(BACKGROUND));
        assert!(right_half);
    }

    #[test]
    fn text_of_a_grid() {
        let mut grid = CellGrid::new(8, 2);
        grid.put_text(0, 0, "a漢b", Style::default());
        grid.put_text(2, 1, "x", Style::default());
        assert_eq!(to_text(&grid), "a漢b\n  x\n");
        assert_eq!(to_text(&CellGrid::new(0, 0)), "");
    }
}
