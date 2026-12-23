//! Bitmap text: a built-in 8×8 font and fonts loaded from BDF files.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use font8x8::legacy::{
    BASIC_LEGACY, BLOCK_LEGACY, BOX_LEGACY, GREEK_LEGACY, HIRAGANA_LEGACY, LATIN_LEGACY,
};
use te_core::color::Rgba;

use crate::draw::Mask;
use crate::framebuffer::Framebuffer;

/// Largest BDF file that is read.
const MAX_BDF_BYTES: u64 = 32 * 1024 * 1024;
/// Largest width or height of a character in a loaded font.
const MAX_GLYPH_SIDE: i64 = 256;
/// Largest offset, advance, ascent or line height in a loaded font.
const MAX_METRIC: i64 = 1024;
/// A tab moves to the next multiple of this many spaces.
const TAB_SPACES: u64 = 4;

/// An error while loading a font.
#[derive(Debug)]
pub struct FontError(String);

impl std::fmt::Display for FontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FontError {}

/// A bitmap font. The default one is the built-in 8×8 font, which covers ASCII, Latin-1, Greek,
/// hiragana and the box and block characters. Cloning a font is cheap.
#[derive(Debug, Clone, Default)]
pub struct Font {
    /// `None` is the built-in font.
    loaded: Option<Arc<Loaded>>,
}

/// A font read from a file.
#[derive(Debug)]
struct Loaded {
    glyphs: HashMap<char, Glyph>,
    line_height: u32,
    default_advance: u32,
    /// Drawn instead of the characters that the font does not have.
    fallback: Option<char>,
    /// Some character reaches outside its own cell, so neighbors may share pixels.
    overlaps: bool,
}

#[derive(Debug)]
struct Glyph {
    /// Left edge of the bitmap, from the pen.
    x: i32,
    /// Top edge of the bitmap, from the top of the line.
    y: i32,
    width: u32,
    height: u32,
    advance: u32,
    /// Rows of `width.div_ceil(8)` bytes, the leftmost pixel in the highest bit.
    bits: Vec<u8>,
}

/// A character ready to be drawn, from either kind of font.
#[derive(Clone, Copy)]
struct Shape<'a> {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    advance: u32,
    bits: Bits<'a>,
}

#[derive(Clone, Copy)]
enum Bits<'a> {
    Builtin([u8; 8]),
    Loaded(&'a [u8]),
}

impl Shape<'_> {
    #[inline]
    fn is_set(&self, column: u32, row: u32) -> bool {
        let index = (row * self.width.div_ceil(8) + column / 8) as usize;
        let byte = match &self.bits {
            Bits::Builtin(rows) => rows[index],
            Bits::Loaded(rows) => rows[index],
        };
        byte & (0x80 >> (column % 8)) != 0
    }
}

/// The built-in bitmap of a character, leftmost pixel in the highest bit.
fn builtin_bits(c: char) -> Option<[u8; 8]> {
    let code = u32::from(c);
    let (table, first): (&[[u8; 8]], u32) = match code {
        0x0000..=0x007F => (&BASIC_LEGACY, 0),
        0x00A0..=0x00FF => (&LATIN_LEGACY, 0x00A0),
        0x0390..=0x03C9 => (&GREEK_LEGACY, 0x0390),
        0x2500..=0x257F => (&BOX_LEGACY, 0x2500),
        0x2580..=0x259F => (&BLOCK_LEGACY, 0x2580),
        0x3040..=0x309F => (&HIRAGANA_LEGACY, 0x3040),
        _ => return None,
    };
    // font8x8 puts the leftmost pixel in the lowest bit.
    let rows = table.get((code - first) as usize)?;
    Some(rows.map(u8::reverse_bits))
}

impl Font {
    /// The built-in 8×8 font.
    pub const fn builtin() -> Self {
        Self { loaded: None }
    }

    /// Reads a font in the BDF format from the contents of a file.
    pub fn from_bdf(data: &[u8]) -> Result<Self, FontError> {
        let loaded = parse(&String::from_utf8_lossy(data)).map_err(FontError)?;
        Ok(Self {
            loaded: Some(Arc::new(loaded)),
        })
    }

    /// Loads a BDF font file.
    pub fn load_bdf(path: impl AsRef<Path>) -> Result<Self, FontError> {
        let path = path.as_ref();
        let fail = |what: String| FontError(format!("{}: {what}", path.display()));
        let mut data = Vec::new();
        File::open(path)
            .and_then(|file| file.take(MAX_BDF_BYTES + 1).read_to_end(&mut data))
            .map_err(|e| fail(e.to_string()))?;
        if data.len() as u64 > MAX_BDF_BYTES {
            return Err(fail("the file is too large for a BDF font".into()));
        }
        Self::from_bdf(&data).map_err(|e| fail(e.0))
    }

    /// Height of a line of text in pixels, at scale 1.
    pub fn line_height(&self) -> u32 {
        self.loaded.as_ref().map_or(8, |f| f.line_height)
    }

    /// Width and height in pixels that a text takes. Lines are separated by `\n`.
    pub fn measure(&self, text: &str, scale: u32) -> (u32, u32) {
        let (width, height) = self.layout(text, |_, _, _| {});
        let scaled = |v: u64| u32::try_from(v.saturating_mul(u64::from(scale))).unwrap_or(u32::MAX);
        (scaled(width), scaled(height))
    }

    /// Width in pixels of the widest line of a text.
    pub fn text_width(&self, text: &str, scale: u32) -> u32 {
        self.measure(text, scale).0
    }

    fn shape(&self, c: char) -> Option<Shape<'_>> {
        match &self.loaded {
            None => {
                let bits = builtin_bits(c).or_else(|| builtin_bits('?'))?;
                Some(Shape {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                    advance: 8,
                    bits: Bits::Builtin(bits),
                })
            }
            Some(font) => {
                let glyph = font
                    .glyphs
                    .get(&c)
                    .or_else(|| font.glyphs.get(&font.fallback?))?;
                Some(Shape {
                    x: glyph.x,
                    y: glyph.y,
                    width: glyph.width,
                    height: glyph.height,
                    advance: glyph.advance,
                    bits: Bits::Loaded(&glyph.bits),
                })
            }
        }
    }

    /// Calls `visit` with each character, the position of the pen and the top of its line, all in
    /// font pixels from the top left of the text. Returns the width and height of the text.
    fn layout(&self, text: &str, mut visit: impl FnMut(Shape<'_>, u64, u64)) -> (u64, u64) {
        if text.is_empty() {
            return (0, 0);
        }
        let line_height = u64::from(self.line_height());
        let missing = u64::from(self.loaded.as_ref().map_or(8, |f| f.default_advance));
        let space = self.shape(' ').map_or(missing, |s| u64::from(s.advance));
        let tab = (space * TAB_SPACES).max(1);
        let (mut pen, mut top, mut widest) = (0u64, 0u64, 0u64);
        for c in text.chars() {
            match c {
                '\n' => {
                    pen = 0;
                    top += line_height;
                }
                '\r' => {}
                '\t' => pen = (pen / tab + 1) * tab,
                _ => match self.shape(c) {
                    Some(shape) => {
                        visit(shape, pen, top);
                        pen += u64::from(shape.advance);
                    }
                    None => pen += missing,
                },
            }
            widest = widest.max(pen);
        }
        (widest, top + line_height)
    }
}

impl Framebuffer {
    /// Writes text with the built-in 8×8 font. (x, y) is the top left corner of the first line and
    /// `scale` makes each font pixel a square of that side.
    pub fn pixel_text(&mut self, x: i32, y: i32, text: &str, color: Rgba, scale: u32) {
        self.pixel_text_with(&Font::builtin(), x, y, text, color, scale);
    }

    /// Like [`Framebuffer::pixel_text`], with any font.
    pub fn pixel_text_with(
        &mut self,
        font: &Font,
        x: i32,
        y: i32,
        text: &str,
        color: Rgba,
        scale: u32,
    ) {
        let clip = self.clip();
        let (left, top) = (i64::from(clip.x), i64::from(clip.y));
        let (right, bottom) = (clip.right(), clip.bottom());
        if scale == 0 || color.a == 0 || left >= right || top >= bottom {
            return;
        }
        let scale = i64::from(scale);
        // Characters of a loaded font may overlap; translucent text still blends each pixel once.
        let overlaps = font.loaded.as_ref().is_some_and(|f| f.overlaps);
        let mut painted = (color.a < 255 && overlaps).then(|| Mask::new(left, top, right, bottom));
        // Screen position of a point given in font pixels from the start of the text.
        let place = |origin: i32, offset: i64| {
            i64::from(origin).saturating_add(offset.saturating_mul(scale))
        };
        font.layout(text, |shape, pen, line| {
            let gx = place(x, pen as i64 + i64::from(shape.x));
            let gy = place(y, line as i64 + i64::from(shape.y));
            if gx >= right
                || gy >= bottom
                || gx.saturating_add(i64::from(shape.width) * scale) <= left
                || gy.saturating_add(i64::from(shape.height) * scale) <= top
            {
                return;
            }
            for row in 0..shape.height {
                let y0 = gy + i64::from(row) * scale;
                let rows = y0.max(top)..(y0 + scale).min(bottom);
                if rows.is_empty() {
                    continue;
                }
                // Draw each run of set pixels as one block.
                let mut column = 0;
                while column < shape.width {
                    let start = column;
                    while column < shape.width && shape.is_set(column, row) {
                        column += 1;
                    }
                    if column == start {
                        column += 1;
                        continue;
                    }
                    let x0 = gx + i64::from(start) * scale;
                    let x1 = gx + i64::from(column) * scale;
                    for y in rows.clone() {
                        let Some(mask) = &mut painted else {
                            self.span(x0, x1, y, color);
                            continue;
                        };
                        for x in x0.max(left)..x1.min(right) {
                            if mask.insert(x, y) {
                                self.plot(x, y, color);
                            }
                        }
                    }
                }
            }
        });
    }
}

type Lines<'a, 'b> = dyn Iterator<Item = (usize, &'a str)> + 'b;

/// The first `N` numbers after a keyword.
fn numbers<'a, const N: usize>(
    mut words: impl Iterator<Item = &'a str>,
    line: usize,
) -> Result<[i64; N], String> {
    let mut out = [0; N];
    for value in &mut out {
        *value = words
            .next()
            .and_then(|w| w.parse().ok())
            .ok_or_else(|| format!("line {line}: expected {N} whole numbers"))?;
    }
    Ok(out)
}

fn within(value: i64, low: i64, high: i64, line: usize) -> Result<i64, String> {
    if (low..=high).contains(&value) {
        Ok(value)
    } else {
        Err(format!(
            "line {line}: {value} is out of range ({low} to {high})"
        ))
    }
}

/// A character as it appears in the file.
struct Raw {
    /// Width, height, x offset and y offset from the baseline (upwards).
    bbx: [i64; 4],
    advance: Option<i64>,
    bits: Vec<u8>,
}

/// Reads from the line after `STARTCHAR` to `ENDCHAR`. `None` for characters without a Unicode code.
fn parse_char(lines: &mut Lines<'_, '_>) -> Result<Option<(char, Raw)>, String> {
    let cut = || "the file is cut short inside a character".to_string();
    let (mut code, mut advance, mut bbx) = (None, None, None);
    let start = loop {
        let (number, line) = lines.next().ok_or_else(cut)?;
        let mut words = line.split_whitespace();
        match words.next().unwrap_or_default() {
            "ENCODING" => code = Some(numbers::<1>(words, number)?[0]),
            "DWIDTH" => {
                let [x, _] = numbers(words, number)?;
                advance = Some(within(x, 0, MAX_METRIC, number)?);
            }
            "BBX" => {
                let [w, h, x, y] = numbers(words, number)?;
                bbx = Some([
                    within(w, 0, MAX_GLYPH_SIDE, number)?,
                    within(h, 0, MAX_GLYPH_SIDE, number)?,
                    within(x, -MAX_METRIC, MAX_METRIC, number)?,
                    within(y, -MAX_METRIC, MAX_METRIC, number)?,
                ]);
            }
            "BITMAP" => break number,
            "STARTCHAR" | "ENDCHAR" | "ENDFONT" => {
                return Err(format!("line {number}: a character has no BITMAP"));
            }
            _ => {}
        }
    };
    let code = code.ok_or_else(|| format!("line {start}: a character has no ENCODING"))?;
    let bbx: [i64; 4] = bbx.ok_or_else(|| format!("line {start}: a character has no BBX"))?;
    let (width, height) = (bbx[0], bbx[1]);
    let stride = (width as usize).div_ceil(8);
    let mut bits = Vec::new();
    let mut rows = 0;
    loop {
        let (number, line) = lines.next().ok_or_else(cut)?;
        if line == "ENDCHAR" {
            if width > 0 && rows != height {
                return Err(format!(
                    "line {number}: {rows} bitmap rows where {height} were expected"
                ));
            }
            break;
        }
        rows += 1;
        if width == 0 {
            continue;
        }
        if rows > height {
            return Err(format!("line {number}: too many bitmap rows"));
        }
        if line.len() < stride * 2 || !line.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("line {number}: bad bitmap row"));
        }
        for i in 0..stride {
            let byte = u8::from_str_radix(&line[i * 2..i * 2 + 2], 16);
            bits.push(byte.map_err(|e| format!("line {number}: {e}"))?);
        }
    }
    let code = u32::try_from(code).ok().and_then(char::from_u32);
    Ok(code.map(|c| (c, Raw { bbx, advance, bits })))
}

fn parse(text: &str) -> Result<Loaded, String> {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty());
    let first = lines.next().and_then(|(_, l)| l.split_whitespace().next());
    if first != Some("STARTFONT") {
        return Err("not a BDF font: it does not start with STARTFONT".into());
    }
    let (mut bbox, mut ascent, mut descent) = (None, None, None);
    let (mut default_char, mut default_advance) = (None, None);
    let mut characters = HashMap::new();
    let mut ended = false;
    while let Some((number, line)) = lines.next() {
        let mut words = line.split_whitespace();
        let metric = |v: i64| within(v, -MAX_METRIC, MAX_METRIC, number);
        match words.next().unwrap_or_default() {
            "FONTBOUNDINGBOX" => {
                let [w, h, x, y] = numbers(words, number)?;
                bbox = Some([metric(w)?, metric(h)?, metric(x)?, metric(y)?]);
            }
            "FONT_ASCENT" => ascent = Some(metric(numbers::<1>(words, number)?[0])?),
            "FONT_DESCENT" => descent = Some(metric(numbers::<1>(words, number)?[0])?),
            "DEFAULT_CHAR" => default_char = Some(numbers::<1>(words, number)?[0]),
            // Outside a character, this is the advance of those that do not give one.
            "DWIDTH" => {
                let [x, _] = numbers(words, number)?;
                default_advance = Some(within(x, 0, MAX_METRIC, number)?);
            }
            "STARTCHAR" => {
                if let Some((c, raw)) = parse_char(&mut lines)? {
                    characters.insert(c, raw);
                }
            }
            "ENDFONT" => {
                ended = true;
                break;
            }
            // Comments and properties that are not needed.
            _ => {}
        }
    }
    if !ended {
        return Err("the file is cut short: ENDFONT is missing".into());
    }
    let [box_width, box_height, _, box_y] = bbox.ok_or("FONTBOUNDINGBOX is missing")?;
    let ascent = ascent.unwrap_or(box_height + box_y);
    let line_height = ascent + descent.unwrap_or(-box_y);
    if !(1..=MAX_METRIC).contains(&line_height) {
        return Err(format!("the line height, {line_height}, is not usable"));
    }
    if characters.is_empty() {
        return Err("the font has no characters".into());
    }
    let default_advance = default_advance.unwrap_or(box_width).max(0);
    let mut overlaps = false;
    let glyphs: HashMap<char, Glyph> = characters
        .into_iter()
        .map(|(c, raw)| {
            let [width, height, x, y] = raw.bbx;
            let advance = raw.advance.unwrap_or(default_advance);
            let top = ascent - (y + height);
            overlaps |= x < 0 || x + width > advance || top < 0 || top + height > line_height;
            let glyph = Glyph {
                x: x as i32,
                y: top as i32,
                width: width as u32,
                height: height as u32,
                advance: advance as u32,
                bits: raw.bits,
            };
            (c, glyph)
        })
        .collect();
    let fallback = default_char
        .and_then(|code| u32::try_from(code).ok().and_then(char::from_u32))
        .filter(|c| glyphs.contains_key(c))
        .or_else(|| glyphs.contains_key(&'?').then_some('?'));
    Ok(Loaded {
        glyphs,
        line_height: line_height as u32,
        default_advance: default_advance as u32,
        fallback,
        overlaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::art;

    const INK: Rgba = Rgba::WHITE;
    const GLASS: Rgba = Rgba::new(255, 255, 255, 100);

    fn draw(w: u32, h: u32, text: &str, scale: u32) -> Vec<String> {
        let mut fb = Framebuffer::new(w, h);
        fb.pixel_text(0, 0, text, INK, scale);
        art(&fb)
    }

    const A: [&str; 8] = [
        "..##....", ".####...", "##..##..", "##..##..", "######..", "##..##..", "##..##..",
        "........",
    ];

    const SMALL: &str = "STARTFONT 2.1
FONT test
SIZE 8 75 75
FONTBOUNDINGBOX 10 6 -1 -1
STARTPROPERTIES 3
FONT_ASCENT 5
FONT_DESCENT 1
DEFAULT_CHAR 63
ENDPROPERTIES
CHARS 4
STARTCHAR question
ENCODING 63
SWIDTH 500 0
DWIDTH 3 0
BBX 2 2 0 0
BITMAP
C0
40
ENDCHAR
STARTCHAR wide
ENCODING 87
DWIDTH 11 0
BBX 10 1 0 0
BITMAP
FFC0
ENDCHAR
STARTCHAR space
ENCODING 32
DWIDTH 3 0
BBX 0 0 0 0
BITMAP
ENDCHAR
STARTCHAR unmapped
ENCODING -1
BBX 1 1 0 0
BITMAP
80
ENDCHAR
ENDFONT
";

    fn small() -> Font {
        Font::from_bdf(SMALL.as_bytes()).unwrap()
    }

    fn draw_with(font: &Font, w: u32, h: u32, text: &str) -> Vec<String> {
        let mut fb = Framebuffer::new(w, h);
        fb.pixel_text_with(font, 0, 0, text, INK, 1);
        art(&fb)
    }

    #[test]
    fn builtin_letters() {
        assert_eq!(draw(8, 8, "A", 1), A);
        let two_lines = draw(8, 16, "A\r\nA", 1);
        assert_eq!(two_lines[..8], A);
        assert_eq!(two_lines[8..], A);
        let double = draw(16, 16, "A", 2);
        for (y, row) in double.iter().enumerate() {
            let expected: String = A[y / 2].chars().flat_map(|c| [c, c]).collect();
            assert_eq!(*row, expected);
        }
    }

    #[test]
    fn builtin_covers_spanish_and_falls_back() {
        let question = draw(8, 8, "?", 1);
        for c in ["ñ", "Ñ", "á", "é", "¿", "¡", "ü", "π", "─", "█", "あ"] {
            let drawn = draw(8, 8, c, 1);
            assert_ne!(drawn, question, "{c}");
            assert!(drawn.iter().any(|row| row.contains('#')), "{c}");
        }
        assert_eq!(draw(8, 8, "€", 1), question);
        assert_eq!(draw(8, 8, "\u{10FFFF}", 1), question);
    }

    #[test]
    fn measuring() {
        let font = Font::default();
        assert_eq!(font.line_height(), 8);
        assert_eq!(font.measure("", 3), (0, 0));
        assert_eq!(font.measure("AB", 1), (16, 8));
        assert_eq!(font.measure("AB\nC", 3), (48, 48));
        assert_eq!(font.measure("A\n", 1), (8, 16));
        assert_eq!(font.measure("\tA", 1), (40, 8));
        assert_eq!(font.measure("abc\tA", 1), (40, 8));
        assert_eq!(font.text_width("año", 2), 48);
        assert_eq!(font.measure("AA", u32::MAX), (u32::MAX, u32::MAX));
        assert_eq!(font.measure("A", 0), (0, 0));
    }

    #[test]
    fn color_clip_and_far_away_text() {
        let mut fb = Framebuffer::new(20, 10);
        fb.pixel_text(1, 1, "AW", GLASS, 1);
        assert!(fb.pixels().iter().all(|&p| p.a == 0 || p == GLASS));
        fb.cls(Rgba::TRANSPARENT);
        fb.pixel_text(-2, -3, "A", INK, 1);
        assert_eq!(art(&fb)[0], "..##................");
        fb.cls(Rgba::TRANSPARENT);
        for x in [i32::MIN, -100, i32::MAX] {
            for y in [i32::MIN, -100, i32::MAX] {
                for scale in [0, 1, 1000, u32::MAX] {
                    fb.pixel_text(x, y, "hello\nworld\t!", INK, scale);
                    fb.pixel_text_with(&small(), x, y, "W ?\nW", GLASS, scale);
                }
            }
        }
        Framebuffer::new(0, 0).pixel_text(0, 0, "A", INK, 1);
        // A full block, enormously scaled, covers the whole screen.
        let mut fb = Framebuffer::new(3, 3);
        fb.pixel_text(0, 0, "█", INK, u32::MAX);
        assert!(fb.pixels().iter().all(|&p| p == INK));
    }

    #[test]
    fn bdf_font() {
        let font = small();
        assert_eq!(font.line_height(), 6);
        assert_eq!(
            draw_with(&font, 3, 6, "?"),
            ["...", "...", "...", "##.", ".#.", "..."]
        );
        assert_eq!(draw_with(&font, 11, 6, "W")[4], "##########.");
        // Missing characters use the default one.
        assert_eq!(draw_with(&font, 3, 6, "z"), draw_with(&font, 3, 6, "?"));
        assert_eq!(font.measure("W z", 2), (34, 12));
        assert_eq!(font.measure("?\n?", 1), (3, 12));
        assert_eq!(font.measure("\t", 1), (12, 6));
        let two = draw_with(&font, 3, 12, "?\n?");
        assert_eq!(two[9..11], ["##.", ".#."]);
    }

    #[test]
    fn overlapping_characters_blend_once() {
        let data = "STARTFONT 2.1
FONTBOUNDINGBOX 4 2 -1 0
CHARS 1
STARTCHAR o
ENCODING 111
DWIDTH 2 0
BBX 4 2 -1 0
BITMAP
F0
F0
ENDCHAR
ENDFONT";
        let font = Font::from_bdf(data.as_bytes()).unwrap();
        let mut fb = Framebuffer::new(8, 2);
        fb.pixel_text_with(&font, 1, 0, "ooo", GLASS, 1);
        assert!(fb.pixels().iter().all(|&p| p == GLASS));
        // Without a default character, missing ones only take space.
        assert_eq!(font.measure("xx", 1), (8, 2));
        assert_eq!(draw_with(&font, 4, 2, "x"), ["....", "...."]);
    }

    #[test]
    fn malformed_bdf_files_give_errors() {
        let broken = [
            ("", "STARTFONT"),
            ("hello", "STARTFONT"),
            ("STARTFONT 2.1", "ENDFONT"),
            ("STARTFONT 2.1\nENDFONT", "FONTBOUNDINGBOX"),
        ];
        for (data, part) in broken {
            let error = Font::from_bdf(data.as_bytes()).unwrap_err().to_string();
            assert!(error.contains(part), "{data:?}: {error}");
        }
        let changes = [
            ("C0\n40", "C0\nZZ"),
            ("C0\n40", "C0\n+1"),
            ("C0\n40", "C0"),
            ("C0\n40", "C0\n40\n00"),
            ("FFC0", "FF"),
            ("FFC0", "ñ€ñ€"),
            ("BBX 2 2 0 0", "BBX 2 2 0"),
            ("BBX 2 2 0 0", "BBX 100000 2 0 0"),
            ("BBX 2 2 0 0", "BBX 2 -1 0 0"),
            ("BBX 2 2 0 0", "BBX 2 2 0 99999999999999999999"),
            ("BBX 2 2 0 0\n", ""),
            ("ENCODING 63\n", ""),
            ("BITMAP\nC0", "C0"),
            ("DWIDTH 3 0", "DWIDTH -3 0"),
            ("FONTBOUNDINGBOX 10 6 -1 -1", "FONTBOUNDINGBOX 10 6"),
            ("FONT_ASCENT 5", "FONT_ASCENT -5"),
            ("FONT_ASCENT 5", "FONT_ASCENT 9223372036854775807"),
            ("ENDFONT", ""),
        ];
        for (from, to) in changes {
            let data = SMALL.replacen(from, to, 1);
            assert_ne!(data, SMALL);
            assert!(
                Font::from_bdf(data.as_bytes()).is_err(),
                "{from:?} -> {to:?}"
            );
        }
        let no_characters = "STARTFONT 2.1\nFONTBOUNDINGBOX 8 8 0 0\nENDFONT";
        assert!(Font::from_bdf(no_characters.as_bytes()).is_err());
        // Cut anywhere or full of garbage, it must not panic.
        for end in 0..SMALL.len() - 8 {
            assert!(Font::from_bdf(&SMALL.as_bytes()[..end]).is_err(), "{end}");
        }
        assert!(Font::from_bdf(&[0xFF, 0x00, 0x80, b'\n', 0xC3]).is_err());
    }

    #[test]
    fn bdf_files_are_loaded_from_disk() {
        let path = std::env::temp_dir().join(format!("te-gfx-font-{}.bdf", std::process::id()));
        std::fs::write(&path, SMALL).unwrap();
        assert_eq!(Font::load_bdf(&path).unwrap().line_height(), 6);
        std::fs::write(&path, "nonsense").unwrap();
        let error = Font::load_bdf(&path).unwrap_err().to_string();
        assert!(error.contains("te-gfx-font"), "{error}");
        std::fs::remove_file(path).unwrap();
        let error = Font::load_bdf("does-not-exist.bdf")
            .unwrap_err()
            .to_string();
        assert!(error.contains("does-not-exist.bdf"), "{error}");
    }
}
