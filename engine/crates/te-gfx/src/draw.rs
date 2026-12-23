//! Drawing primitives: pixels, lines, rectangles, circles, ellipses, triangles and polygons.
//!
//! Coordinates are pixels and may lie anywhere, even far outside the framebuffer: every shape is
//! clipped before it is walked, so what is off screen costs nothing. Colors are blended with their
//! alpha and a shape touches each pixel at most once.
//!
//! A vertex `(x, y)` is the pixel `(x, y)`. Filled triangles and polygons follow the top-left rule:
//! a pixel that lies exactly on an edge belongs to the shape only if that is a top or a left edge, so
//! shapes that share an edge neither overlap nor leave a gap.

use te_core::color::Rgba;

use crate::framebuffer::{Framebuffer, Rect};

/// `a * b / 255`, rounded.
#[inline]
pub(crate) fn mul255(a: u8, b: u8) -> u8 {
    ((u32::from(a) * u32::from(b) + 127) / 255) as u8
}

/// Draws `color` over `dst`. Same result as [`Rgba::over`], faster when `dst` is opaque.
#[inline]
pub(crate) fn blend_over(dst: &mut Rgba, color: Rgba) {
    if color.a == 255 || color.a == 0 || dst.a != 255 {
        *dst = color.over(*dst);
        return;
    }
    let a = u32::from(color.a);
    let mix = |s: u8, d: u8| ((u32::from(s) * a + u32::from(d) * (255 - a) + 127) / 255) as u8;
    *dst = Rgba::rgb(
        mix(color.r, dst.r),
        mix(color.g, dst.g),
        mix(color.b, dst.b),
    );
}

/// Which pixels of an area were already painted, so translucent shapes blend each one only once.
pub(crate) struct Mask {
    left: i64,
    top: i64,
    width: i64,
    height: i64,
    bits: Vec<u64>,
}

impl Mask {
    /// An empty mask for the columns `left..right` and the rows `top..bottom`.
    pub(crate) fn new(left: i64, top: i64, right: i64, bottom: i64) -> Self {
        let width = (right - left).max(0);
        let height = (bottom - top).max(0);
        Self {
            left,
            top,
            width,
            height,
            bits: vec![0; (width * height).unsigned_abs().div_ceil(64) as usize],
        }
    }

    /// Marks a pixel. `true` the first time; `false` if it was marked or is outside the area.
    pub(crate) fn insert(&mut self, x: i64, y: i64) -> bool {
        let (x, y) = (x.saturating_sub(self.left), y.saturating_sub(self.top));
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return false;
        }
        let index = (y * self.width + x) as usize;
        let (word, bit) = (index / 64, 1u64 << (index % 64));
        let new = self.bits[word] & bit == 0;
        self.bits[word] |= bit;
        new
    }
}

impl Framebuffer {
    /// Fills the whole screen with `color`. Nothing is blended and the clip rectangle does not apply.
    pub fn cls(&mut self, color: Rgba) {
        self.clear(color);
    }

    /// Draws one pixel.
    pub fn pset(&mut self, x: i32, y: i32, color: Rgba) {
        self.plot(i64::from(x), i64::from(y), color);
    }

    /// The color of a pixel; transparent outside the framebuffer.
    pub fn pget(&self, x: i32, y: i32) -> Rgba {
        self.get(x, y).unwrap_or(Rgba::TRANSPARENT)
    }

    /// Draws a line that includes both ends. With `antialias` it is smoothed (Wu's algorithm),
    /// otherwise it is one pixel thick (Bresenham's algorithm). Swapping the ends changes nothing.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgba, antialias: bool) {
        if color.a == 0 {
            return;
        }
        let line = Line::new((x0, y0), (x1, y1));
        let clip = self.clip();
        if antialias {
            line.walk_smooth(clip, |x, y, coverage| {
                let a = mul255(color.a, coverage);
                self.plot(x, y, Rgba { a, ..color });
            });
        } else {
            line.walk(clip, |x, y| self.plot(x, y, color));
        }
    }

    /// Draws the border of a rectangle of `w` × `h` pixels.
    pub fn rect(&mut self, x: i32, y: i32, w: u32, h: u32, color: Rgba) {
        if w == 0 || h == 0 {
            return;
        }
        let (left, top) = (i64::from(x), i64::from(y));
        let (right, bottom) = (left + i64::from(w), top + i64::from(h));
        self.span(left, right, top, color);
        if h > 1 {
            self.span(left, right, bottom - 1, color);
        }
        let clip = self.clip();
        for row in (top + 1).max(i64::from(clip.y))..(bottom - 1).min(clip.bottom()) {
            self.plot(left, row, color);
            if w > 1 {
                self.plot(right - 1, row, color);
            }
        }
    }

    /// Fills a rectangle of `w` × `h` pixels.
    pub fn rectfill(&mut self, x: i32, y: i32, w: u32, h: u32, color: Rgba) {
        let (left, top) = (i64::from(x), i64::from(y));
        let clip = self.clip();
        let bottom = (top + i64::from(h)).min(clip.bottom());
        for row in top.max(i64::from(clip.y))..bottom {
            self.span(left, left + i64::from(w), row, color);
        }
    }

    /// Draws a circle of radius `r` around the pixel (cx, cy). It is `2r + 1` pixels wide.
    pub fn circ(&mut self, cx: i32, cy: i32, r: u32, color: Rgba) {
        self.oval((cx, cy), (r, r), color, false);
    }

    /// Fills a circle.
    pub fn circfill(&mut self, cx: i32, cy: i32, r: u32, color: Rgba) {
        self.oval((cx, cy), (r, r), color, true);
    }

    /// Draws an ellipse around the pixel (cx, cy) with horizontal radius `rx` and vertical `ry`.
    pub fn ellipse(&mut self, cx: i32, cy: i32, rx: u32, ry: u32, color: Rgba) {
        self.oval((cx, cy), (rx, ry), color, false);
    }

    /// Fills an ellipse.
    pub fn ellipsefill(&mut self, cx: i32, cy: i32, rx: u32, ry: u32, color: Rgba) {
        self.oval((cx, cy), (rx, ry), color, true);
    }

    /// Draws the three sides of a triangle.
    #[allow(clippy::too_many_arguments)]
    pub fn tri(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, x2: i32, y2: i32, color: Rgba) {
        self.outline(&[(x0, y0), (x1, y1), (x2, y2)], color);
    }

    /// Fills a triangle (top-left rule). A triangle with its points in one line is empty.
    #[allow(clippy::too_many_arguments)]
    pub fn trifill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, x2: i32, y2: i32, color: Rgba) {
        self.fill_polygon(&[(x0, y0), (x1, y1), (x2, y2)], color, &mut [0; 3]);
    }

    /// Draws a closed polygon. With `fill`, fills its inside with the even-odd and top-left rules
    /// (the border pixels on the right and bottom are not part of it); otherwise draws its sides.
    pub fn poly(&mut self, points: &[(i32, i32)], color: Rgba, fill: bool) {
        if fill {
            self.fill_polygon(points, color, &mut vec![0; points.len()]);
        } else {
            self.outline(points, color);
        }
    }

    /// Draws the columns `x0..x1` of row `y`.
    pub(crate) fn span(&mut self, x0: i64, x1: i64, y: i64, color: Rgba) {
        let clip = self.clip();
        if y < i64::from(clip.y) || y >= clip.bottom() || color.a == 0 {
            return;
        }
        let x0 = x0.max(i64::from(clip.x));
        let x1 = x1.min(clip.right());
        if x0 >= x1 {
            return;
        }
        let start = y as usize * self.width() as usize + x0 as usize;
        let row = &mut self.pixels_mut()[start..start + (x1 - x0) as usize];
        if color.a == 255 {
            row.fill(color);
        } else {
            row.iter_mut().for_each(|p| blend_over(p, color));
        }
    }

    /// Draws one pixel given with wide coordinates.
    #[inline]
    pub(crate) fn plot(&mut self, x: i64, y: i64, color: Rgba) {
        if x < i64::MAX {
            self.span(x, x + 1, y, color);
        }
    }

    fn oval(&mut self, center: (i32, i32), radii: (u32, u32), color: Rgba, fill: bool) {
        let (cx, cy) = (i64::from(center.0), i64::from(center.1));
        let (rx, ry) = radii;
        let clip = self.clip();
        if color.a == 0
            || cx + i64::from(rx) < i64::from(clip.x)
            || cx - i64::from(rx) >= clip.right()
        {
            return;
        }
        let top = (cy - i64::from(ry)).max(i64::from(clip.y));
        let bottom = (cy + i64::from(ry) + 1).min(clip.bottom());
        for y in top..bottom {
            let dy = (y - cy).unsigned_abs();
            let Some(half) = half_width(rx, ry, dy) else {
                continue;
            };
            // The border is made of the pixels with a neighbor outside: the ends of the row and
            // whatever sticks out past the next row away from the center.
            let inner = if fill {
                0
            } else {
                half_width(rx, ry, dy + 1).map_or(0, |next| (next + 1).min(half))
            };
            if inner == 0 {
                self.span(cx - half, cx + half + 1, y, color);
            } else {
                self.span(cx - half, cx - inner + 1, y, color);
                self.span(cx + inner, cx + half + 1, y, color);
            }
        }
    }

    fn outline(&mut self, points: &[(i32, i32)], color: Rgba) {
        if color.a == 0 {
            return;
        }
        if let [point] = points {
            self.pset(point.0, point.1, color);
            return;
        }
        let clip = self.clip();
        let ends = points.iter().cycle().skip(1);
        let sides = points.iter().zip(ends).map(|(&a, &b)| Line::new(a, b));
        if color.a == 255 {
            for side in sides {
                side.walk(clip, |x, y| self.plot(x, y, color));
            }
            return;
        }
        // Translucent: remember what was painted, so corners and crossings are not blended twice.
        let (Some(left), Some(right), Some(top), Some(bottom)) = (
            points.iter().map(|p| i64::from(p.0)).min(),
            points.iter().map(|p| i64::from(p.0)).max(),
            points.iter().map(|p| i64::from(p.1)).min(),
            points.iter().map(|p| i64::from(p.1)).max(),
        ) else {
            return;
        };
        let mut painted = Mask::new(
            left.max(i64::from(clip.x)),
            top.max(i64::from(clip.y)),
            (right + 1).min(clip.right()),
            (bottom + 1).min(clip.bottom()),
        );
        for side in sides {
            side.walk(clip, |x, y| {
                if painted.insert(x, y) {
                    self.plot(x, y, color);
                }
            });
        }
    }

    /// Scanline fill. `crossings` is working memory with room for one value per point.
    fn fill_polygon(&mut self, points: &[(i32, i32)], color: Rgba, crossings: &mut [i64]) {
        if points.len() < 3 || color.a == 0 {
            return;
        }
        let clip = self.clip();
        let (mut left, mut right) = (i32::MAX, i32::MIN);
        let (mut top, mut bottom) = (i32::MAX, i32::MIN);
        for &(x, y) in points {
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
        }
        if i64::from(right) <= i64::from(clip.x) || i64::from(left) >= clip.right() {
            return;
        }
        let top = i64::from(top).max(i64::from(clip.y));
        let bottom = i64::from(bottom).min(clip.bottom());
        for y in top..bottom {
            let mut count = 0;
            let mut a = points[points.len() - 1];
            for &b in points {
                let (upper, lower) = if a.1 <= b.1 { (a, b) } else { (b, a) };
                if i64::from(upper.1) <= y && y < i64::from(lower.1) {
                    crossings[count] = crossing(upper, lower, y);
                    count += 1;
                }
                a = b;
            }
            let row = &mut crossings[..count];
            row.sort_unstable();
            for pair in row.chunks_exact(2) {
                self.span(pair[0], pair[1], y, color);
            }
        }
    }
}

/// First column at or to the right of the point where an edge crosses row `y`.
fn crossing(upper: (i32, i32), lower: (i32, i32), y: i64) -> i64 {
    let height = i64::from(lower.1) - i64::from(upper.1);
    let width = i64::from(lower.0) - i64::from(upper.0);
    let down = y - i64::from(upper.1);
    // Exact ceiling of `down * width / height`; only huge edges need the slow 128 bit path.
    let offset = match down
        .checked_mul(width)
        .and_then(|p| p.checked_add(height - 1))
    {
        Some(p) => p.div_euclid(height),
        None => {
            let p = i128::from(down) * i128::from(width) + i128::from(height - 1);
            p.div_euclid(i128::from(height)) as i64
        }
    };
    i64::from(upper.0) + offset
}

/// Half the width of an ellipse `dy` rows away from its center, or `None` past its height.
///
/// The radii are widened by 0.4 pixels, which makes small circles look round.
fn half_width(rx: u32, ry: u32, dy: u64) -> Option<i64> {
    if dy > u64::from(ry) {
        return None;
    }
    // Everything is multiplied by 5 to stay in integers: the widened radius r + 0.4 is 5r + 2.
    let a = 5 * u128::from(rx) + 2;
    let b = 5 * u128::from(ry) + 2;
    let d = 5 * u128::from(dy);
    let rest = b * b - d * d;
    let half = if rx == ry {
        (rest / 25).isqrt()
    } else {
        match (a * a).checked_mul(rest) {
            Some(product) => (product / (25 * b * b)).isqrt(),
            // Radii of billions of pixels: an approximation is more than enough.
            None => (a as f64 / (5.0 * b as f64) * (rest as f64).sqrt()) as u128,
        }
    };
    Some(half.min(u128::from(rx)) as i64)
}

/// A line walked along its longest axis (the major one), one pixel per step.
struct Line {
    /// The major axis is the vertical one.
    steep: bool,
    /// Start on the major axis (its smaller end).
    major: i64,
    /// Start on the minor axis.
    minor: i64,
    /// Steps along the major axis.
    length: i64,
    /// Distance covered on the minor axis, never more than `length`.
    rise: i64,
    /// Direction on the minor axis: 1 or -1.
    sign: i64,
}

impl Line {
    fn new(from: (i32, i32), to: (i32, i32)) -> Self {
        let (x0, y0) = (i64::from(from.0), i64::from(from.1));
        let (x1, y1) = (i64::from(to.0), i64::from(to.1));
        let steep = (y1 - y0).abs() > (x1 - x0).abs();
        let mut start = if steep { (y0, x0) } else { (x0, y0) };
        let mut end = if steep { (y1, x1) } else { (x1, y1) };
        // Always walk the same way, so both directions give the same pixels.
        if start > end {
            std::mem::swap(&mut start, &mut end);
        }
        Self {
            steep,
            major: start.0,
            minor: start.1,
            length: end.0 - start.0,
            rise: (end.1 - start.1).abs(),
            sign: if end.1 < start.1 { -1 } else { 1 },
        }
    }

    /// The pixel `t` steps along the major axis and `k` along the minor one.
    #[inline]
    fn point(&self, t: i64, k: i64) -> (i64, i64) {
        let a = self.major + t;
        let b = self.minor + self.sign * k;
        if self.steep { (b, a) } else { (a, b) }
    }

    /// The first and last steps, and the lowest and highest minor offsets, that are inside `area`.
    fn limits(&self, area: Rect) -> (i64, i64, i64, i64) {
        let across = (i64::from(area.x), area.right() - 1);
        let down = (i64::from(area.y), area.bottom() - 1);
        let (major, minor) = if self.steep {
            (down, across)
        } else {
            (across, down)
        };
        let first = (major.0 - self.major).max(0);
        let last = (major.1 - self.major).min(self.length);
        let (lowest, highest) = if self.sign > 0 {
            (minor.0 - self.minor, minor.1 - self.minor)
        } else {
            (self.minor - minor.1, self.minor - minor.0)
        };
        (first, last, lowest, highest)
    }

    /// Bresenham: calls `plot` for each pixel of the line inside `area`.
    fn walk(&self, area: Rect, mut plot: impl FnMut(i64, i64)) {
        let (mut first, mut last, lowest, highest) = self.limits(area);
        let (length, rise) = (i128::from(self.length), i128::from(self.rise));
        // Step t is k = floor((2 t rise + length) / (2 length)) pixels along the minor axis.
        if rise == 0 {
            if lowest > 0 || highest < 0 {
                return;
            }
        } else {
            let from = div_ceil(length * (2 * i128::from(lowest) - 1), 2 * rise);
            let to = div_ceil(length * (2 * i128::from(highest) + 1), 2 * rise) - 1;
            first = first.max(narrow(from));
            last = last.min(narrow(to));
        }
        if first > last {
            return;
        }
        let period = 2 * self.length.max(1);
        let start = 2 * i128::from(first) * rise + length;
        let mut k = (start / i128::from(period)) as i64;
        let mut error = (start % i128::from(period)) as i64;
        for t in first..=last {
            let (x, y) = self.point(t, k);
            plot(x, y);
            error += 2 * self.rise;
            if error >= period {
                error -= period;
                k += 1;
            }
        }
    }

    /// Wu: each step shares its coverage (0 to 255) between the two pixels nearest to the line.
    fn walk_smooth(&self, area: Rect, mut plot: impl FnMut(i64, i64, u8)) {
        let (mut first, mut last, lowest, highest) = self.limits(area);
        let (length, rise) = (i128::from(self.length), i128::from(self.rise));
        // Step t covers k = floor(t rise / length) and k + 1.
        if rise == 0 {
            if lowest > 1 || highest < 0 {
                return;
            }
        } else {
            let from = div_ceil((i128::from(lowest) - 1) * length, rise);
            let to = div_ceil((i128::from(highest) + 1) * length, rise) - 1;
            first = first.max(narrow(from));
            last = last.min(narrow(to));
        }
        if first > last {
            return;
        }
        let period = self.length.max(1);
        let start = i128::from(first) * rise;
        let mut k = (start / i128::from(period)) as i64;
        let mut error = (start % i128::from(period)) as i64;
        for t in first..=last {
            let second = ((error * 255 + period / 2) / period) as u8;
            let (x, y) = self.point(t, k);
            plot(x, y, 255 - second);
            if second > 0 {
                let (x, y) = self.point(t, k + 1);
                plot(x, y, second);
            }
            error += self.rise;
            if error >= period {
                error -= period;
                k += 1;
            }
        }
    }
}

/// `n / d` rounded up, for a positive `d`.
fn div_ceil(n: i128, d: i128) -> i128 {
    (n + d - 1).div_euclid(d)
}

fn narrow(v: i128) -> i64 {
    v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// The pixels as text, one string per row: `#` where something was drawn.
#[cfg(test)]
pub(crate) fn art(fb: &Framebuffer) -> Vec<String> {
    let width = fb.width().max(1) as usize;
    fb.pixels()
        .chunks(width)
        .map(|row| {
            row.iter()
                .map(|p| if p.a == 0 { '.' } else { '#' })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Rgba = Rgba::WHITE;
    const GLASS: Rgba = Rgba::new(255, 255, 255, 100);
    const EXTREMES: [i32; 7] = [i32::MIN, -1_000_000, -1, 0, 3, 1_000_000, i32::MAX];

    fn draw(w: u32, h: u32, f: impl FnOnce(&mut Framebuffer)) -> Vec<String> {
        let mut fb = Framebuffer::new(w, h);
        f(&mut fb);
        art(&fb)
    }

    /// Every painted pixel was blended exactly once.
    fn blended_once(fb: &Framebuffer) -> bool {
        fb.pixels().iter().all(|&p| p.a == 0 || p == GLASS)
    }

    /// A small deterministic random number generator.
    struct Random(u64);

    impl Random {
        fn next(&mut self, low: i32, high: i32) -> i32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
            low + ((self.0 >> 33) % (high - low + 1) as u64) as i32
        }
    }

    #[test]
    fn pixels_blend_and_read_back() {
        let mut fb = Framebuffer::filled(2, 1, Rgba::BLACK);
        fb.pset(0, 0, Rgba::new(255, 255, 255, 128));
        assert_eq!(fb.pget(0, 0), Rgba::rgb(128, 128, 128));
        assert_eq!(fb.pget(1, 0), Rgba::BLACK);
        assert_eq!(fb.pget(2, 0), Rgba::TRANSPARENT);
        assert_eq!(fb.pget(i32::MIN, i32::MAX), Rgba::TRANSPARENT);
    }

    #[test]
    fn cls_replaces_everything() {
        let mut fb = Framebuffer::filled(3, 3, INK);
        fb.set_clip(Some(Rect::new(1, 1, 1, 1)));
        fb.cls(GLASS);
        assert!(fb.pixels().iter().all(|&p| p == GLASS));
    }

    #[test]
    fn blend_shortcut_matches_over() {
        for a in 0..=255u8 {
            for d in [0u8, 1, 77, 128, 254, 255] {
                let color = Rgba::new(d, 255 - a, a, a);
                for alpha in [0, 9, 200, 255] {
                    let mut dst = Rgba::new(a, d, 255 - d, alpha);
                    let expected = color.over(dst);
                    blend_over(&mut dst, color);
                    assert_eq!(dst, expected);
                }
            }
        }
    }

    #[test]
    fn line_patterns() {
        assert_eq!(
            draw(6, 3, |f| f.line(0, 0, 5, 2, INK, false)),
            ["##....", "..##..", "....##"]
        );
        assert_eq!(
            draw(3, 4, |f| f.line(0, 3, 1, 0, INK, false)),
            [".#.", ".#.", "#..", "#.."]
        );
        assert_eq!(
            draw(4, 3, |f| f.line(3, 1, 0, 1, INK, false)),
            ["....", "####", "...."]
        );
        assert_eq!(draw(2, 2, |f| f.line(1, 1, 1, 1, INK, false)), ["..", ".#"]);
    }

    #[test]
    fn lines_do_not_depend_on_direction() {
        let mut random = Random(1);
        for _ in 0..300 {
            let [a, b, c, d] = std::array::from_fn(|_| random.next(-8, 24));
            for aa in [false, true] {
                let one = draw(16, 16, |f| f.line(a, b, c, d, INK, aa));
                let two = draw(16, 16, |f| f.line(c, d, a, b, INK, aa));
                assert_eq!(one, two);
            }
        }
    }

    #[test]
    fn clipped_lines_match_the_whole_ones() {
        let mut random = Random(2);
        let window = Rect::new(20, 25, 9, 7);
        for i in 0..2000 {
            let [a, b, c, d] = std::array::from_fn(|_| random.next(0, 63));
            let aa = i % 2 == 0;
            let mut whole = Framebuffer::new(64, 64);
            whole.line(a, b, c, d, INK, aa);
            let mut part = Framebuffer::new(64, 64);
            part.set_clip(Some(window));
            part.line(a, b, c, d, INK, aa);
            for y in 0..64 {
                for x in 0..64 {
                    let expected = if window.contains(x, y) {
                        whole.pget(x, y)
                    } else {
                        Rgba::TRANSPARENT
                    };
                    assert_eq!(part.pget(x, y), expected, "line {a},{b} {c},{d} aa={aa}");
                }
            }
        }
    }

    #[test]
    fn lines_from_far_away_are_right() {
        // The diagonal of the whole coordinate space passes through the diagonal of the screen.
        let d = draw(4, 4, |f| {
            f.line(i32::MIN, i32::MIN, i32::MAX, i32::MAX, INK, false)
        });
        assert_eq!(d, ["#...", ".#..", "..#.", "...#"]);
        // A far end with a simple slope gives the same pixels as a near one.
        let near = draw(8, 8, |f| f.line(-10, -5, 10, 5, INK, false));
        let far = draw(8, 8, |f| {
            f.line(-2_000_000_000, -1_000_000_000, 10, 5, INK, false)
        });
        assert_eq!(near, far);
    }

    #[test]
    fn smooth_line_shares_coverage() {
        let mut fb = Framebuffer::new(3, 2);
        fb.line(0, 0, 2, 1, INK, true);
        let alpha: Vec<u8> = fb.pixels().iter().map(|p| p.a).collect();
        assert_eq!(alpha, [255, 127, 0, 0, 128, 255]);
    }

    #[test]
    fn rectangles() {
        assert_eq!(
            draw(5, 4, |f| f.rect(1, 0, 4, 3, INK)),
            [".####", ".#..#", ".####", "....."]
        );
        assert_eq!(
            draw(5, 4, |f| f.rectfill(-2, 1, 4, 2, INK)),
            [".....", "##...", "##...", "....."]
        );
        assert_eq!(draw(3, 3, |f| f.rect(1, 1, 1, 1, INK))[1], ".#.");
        for (w, h) in [(0, 3), (3, 0), (0, 0)] {
            assert_eq!(draw(2, 2, |f| f.rect(0, 0, w, h, INK)), ["..", ".."]);
            assert_eq!(draw(2, 2, |f| f.rectfill(0, 0, w, h, INK)), ["..", ".."]);
        }
        let mut fb = Framebuffer::new(6, 6);
        for (w, h) in [(1, 5), (5, 1), (2, 2), (5, 5)] {
            fb.cls(Rgba::TRANSPARENT);
            fb.rect(0, 0, w, h, GLASS);
            assert!(blended_once(&fb), "{w}x{h}");
        }
        fb.rectfill(i32::MIN, i32::MIN, u32::MAX, u32::MAX, INK);
        assert!(fb.pixels().iter().all(|&p| p == INK));
    }

    #[test]
    fn small_circles() {
        assert_eq!(
            draw(3, 3, |f| f.circfill(1, 1, 0, INK)),
            ["...", ".#.", "..."]
        );
        assert_eq!(
            draw(3, 3, |f| f.circfill(1, 1, 1, INK)),
            [".#.", "###", ".#."]
        );
        assert_eq!(draw(3, 3, |f| f.circ(1, 1, 1, INK)), [".#.", "#.#", ".#."]);
        assert_eq!(
            draw(5, 5, |f| f.circ(2, 2, 2, INK)),
            [".###.", "#...#", "#...#", "#...#", ".###."]
        );
        assert_eq!(
            draw(7, 7, |f| f.circfill(3, 3, 3, INK)),
            [
                "..###..", ".#####.", "#######", "#######", "#######", ".#####.", "..###.."
            ]
        );
        assert_eq!(
            draw(7, 7, |f| f.circ(3, 3, 3, INK)),
            [
                "..###..", ".#...#.", "#.....#", "#.....#", "#.....#", ".#...#.", "..###.."
            ]
        );
    }

    #[test]
    fn small_ellipses() {
        assert_eq!(
            draw(7, 3, |f| f.ellipsefill(3, 1, 3, 1, INK)),
            [".#####.", "#######", ".#####."]
        );
        assert_eq!(
            draw(7, 3, |f| f.ellipse(3, 1, 3, 1, INK)),
            [".#####.", "#.....#", ".#####."]
        );
        assert_eq!(draw(5, 3, |f| f.ellipse(2, 1, 2, 0, INK))[1], "#####");
        assert_eq!(
            draw(3, 3, |f| f.ellipsefill(1, 1, 0, 1, INK)),
            [".#.", ".#.", ".#."]
        );
    }

    #[test]
    fn ovals_blend_once_and_have_closed_borders() {
        for rx in 0..12 {
            for ry in 0..12 {
                let mut fill = Framebuffer::new(27, 27);
                fill.ellipsefill(13, 13, rx, ry, GLASS);
                assert!(blended_once(&fill));
                let mut border = Framebuffer::new(27, 27);
                border.ellipse(13, 13, rx, ry, GLASS);
                assert!(blended_once(&border));
                // The border is exactly the filled pixels that touch the outside.
                for y in 0..27 {
                    for x in 0..27 {
                        let inside = |x, y| fill.pget(x, y).a != 0;
                        let edge = inside(x, y)
                            && !(inside(x - 1, y)
                                && inside(x + 1, y)
                                && inside(x, y - 1)
                                && inside(x, y + 1));
                        assert_eq!(border.pget(x, y).a != 0, edge, "{rx}x{ry} at {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn huge_ovals_cover_what_they_should() {
        for (rx, ry) in [(u32::MAX, u32::MAX), (u32::MAX, u32::MAX - 1)] {
            let mut fb = Framebuffer::new(4, 4);
            fb.ellipsefill(2, 2, rx, ry, INK);
            assert!(fb.pixels().iter().all(|&p| p == INK));
        }
        // The lowest rows of a circle whose center is very far above the screen.
        let d = draw(3, 3, |f| f.circfill(1, -1_000_000_000, 1_000_000_001, INK));
        assert_eq!(d, ["###", "###", "..."]);
    }

    #[test]
    fn filled_triangles() {
        assert_eq!(
            draw(5, 5, |f| f.trifill(0, 0, 4, 0, 0, 4, INK)),
            ["####.", "###..", "##...", "#....", "....."]
        );
        // The other half of the square has the diagonal and not the right or bottom sides.
        assert_eq!(
            draw(5, 5, |f| f.trifill(4, 0, 4, 4, 0, 4, INK)),
            [".....", "...#.", "..##.", ".###.", "....."]
        );
        for line in [(0, 0, 2, 2, 4, 4), (0, 1, 3, 1, 4, 1), (1, 1, 1, 1, 1, 1)] {
            let (a, b, c, d, e, f) = line;
            let drawn = draw(5, 5, |fb| fb.trifill(a, b, c, d, e, f, INK));
            assert!(drawn.iter().all(|row| row == "....."));
        }
    }

    #[test]
    fn triangles_that_share_edges_tile_without_gaps_or_overlaps() {
        let mut random = Random(3);
        for _ in 0..500 {
            // A fan around a center inside a quadrilateral covers it exactly once.
            let c = (random.next(10, 20), random.next(10, 20));
            let quad = [
                (random.next(-4, 9), random.next(-4, 9)),
                (random.next(21, 34), random.next(-4, 9)),
                (random.next(21, 34), random.next(21, 34)),
                (random.next(-4, 9), random.next(21, 34)),
            ];
            let mut whole = Framebuffer::new(32, 32);
            whole.poly(&quad, GLASS, true);
            let mut fan = Framebuffer::new(32, 32);
            for i in 0..4 {
                let (a, b) = (quad[i], quad[(i + 1) % 4]);
                fan.trifill(a.0, a.1, b.0, b.1, c.0, c.1, GLASS);
            }
            assert_eq!(art(&fan), art(&whole), "{quad:?} {c:?}");
            assert_eq!(fan, whole, "{quad:?} {c:?}");
        }
    }

    #[test]
    fn two_triangles_make_a_rectangle() {
        let mut two = Framebuffer::new(12, 9);
        two.trifill(1, 2, 11, 2, 11, 7, GLASS);
        two.trifill(1, 2, 11, 7, 1, 7, GLASS);
        let mut one = Framebuffer::new(12, 9);
        one.rectfill(1, 2, 10, 5, GLASS);
        assert_eq!(two, one);
    }

    #[test]
    fn concave_polygons_use_even_odd() {
        let u_shape = [
            (0, 0),
            (2, 0),
            (2, 3),
            (4, 3),
            (4, 0),
            (6, 0),
            (6, 5),
            (0, 5),
        ];
        assert_eq!(
            draw(7, 6, |f| f.poly(&u_shape, INK, true)),
            [
                "##..##.", "##..##.", "##..##.", "######.", "######.", "......."
            ]
        );
        // Two squares drawn as one path: the shared part is a hole.
        let twice = [
            (0, 0),
            (4, 0),
            (4, 4),
            (0, 4),
            (0, 0),
            (1, 1),
            (3, 1),
            (3, 3),
            (1, 3),
            (1, 1),
        ];
        assert_eq!(
            draw(5, 5, |f| f.poly(&twice, INK, true)),
            ["####.", "#..#.", "#..#.", "####.", "....."]
        );
    }

    #[test]
    fn polygon_outlines_blend_once() {
        let star = [(8, 0), (13, 15), (0, 5), (16, 5), (3, 15)];
        let mut fb = Framebuffer::new(20, 20);
        fb.poly(&star, GLASS, false);
        assert!(blended_once(&fb));
        let mut opaque = Framebuffer::new(20, 20);
        opaque.poly(&star, INK, false);
        assert_eq!(art(&fb), art(&opaque));
        fb.cls(Rgba::TRANSPARENT);
        fb.tri(1, 1, 9, 1, 1, 9, GLASS);
        assert!(blended_once(&fb));
        fb.cls(Rgba::TRANSPARENT);
        fb.tri(1, 1, 9, 9, 5, 5, GLASS);
        assert!(blended_once(&fb));
    }

    #[test]
    fn short_point_lists() {
        for fill in [false, true] {
            assert_eq!(draw(2, 1, |f| f.poly(&[], INK, fill)), [".."]);
        }
        assert_eq!(draw(2, 1, |f| f.poly(&[(1, 0)], INK, false)), [".#"]);
        assert_eq!(draw(2, 1, |f| f.poly(&[(1, 0)], INK, true)), [".."]);
        assert_eq!(
            draw(3, 1, |f| f.poly(&[(0, 0), (2, 0)], INK, false)),
            ["###"]
        );
        let mut fb = Framebuffer::new(3, 1);
        fb.poly(&[(0, 0), (2, 0)], GLASS, false);
        assert!(blended_once(&fb));
    }

    #[test]
    fn extreme_coordinates_do_not_panic() {
        let mut empty_clip = Framebuffer::new(5, 5);
        empty_clip.set_clip(Some(Rect::new(50, 50, 1, 1)));
        let mut buffers = [
            Framebuffer::new(5, 5),
            Framebuffer::new(0, 0),
            Framebuffer::new(0, 5),
            Framebuffer::new(5, 0),
            empty_clip,
        ];
        let mut random = Random(4);
        for _ in 0..1500 {
            let [a, b, c, d, e, f] = std::array::from_fn(|_| EXTREMES[random.next(0, 6) as usize]);
            let (w, h) = (c.unsigned_abs(), d.unsigned_abs().wrapping_add(e as u32));
            for fb in &mut buffers {
                fb.pset(a, b, GLASS);
                fb.pget(a, b);
                fb.line(a, b, c, d, GLASS, false);
                fb.line(a, b, c, d, GLASS, true);
                fb.rect(a, b, w, h, GLASS);
                fb.rectfill(a, b, w, h, GLASS);
                fb.circ(a, b, w, GLASS);
                fb.circfill(a, b, h, GLASS);
                fb.ellipse(a, b, w, h, GLASS);
                fb.ellipsefill(a, b, w, h, GLASS);
                fb.tri(a, b, c, d, e, f, GLASS);
                fb.trifill(a, b, c, d, e, f, INK);
                fb.poly(&[(a, b), (c, d), (e, f), (b, a)], GLASS, true);
                fb.poly(&[(a, b), (c, d), (e, f), (b, a)], GLASS, false);
            }
        }
        assert!(buffers[4].pixels().iter().all(|&p| p == Rgba::TRANSPARENT));
    }

    #[test]
    fn huge_triangles_are_exact() {
        // Both halves of an enormous square: together they cover the screen exactly once.
        let (lo, hi) = (i32::MIN, i32::MAX);
        let mut fb = Framebuffer::new(6, 6);
        fb.trifill(lo, lo, hi, lo, hi, hi, GLASS);
        fb.trifill(lo, lo, hi, hi, lo, hi, GLASS);
        assert!(fb.pixels().iter().all(|&p| p == GLASS));
    }

    #[test]
    fn shapes_respect_the_clip_rectangle() {
        let window = Rect::new(2, 3, 4, 3);
        let mut fb = Framebuffer::new(10, 10);
        fb.set_clip(Some(window));
        fb.rectfill(0, 0, 10, 10, INK);
        fb.circfill(5, 5, 8, INK);
        fb.line(0, 0, 9, 9, INK, true);
        fb.trifill(-5, -5, 30, -5, -5, 30, INK);
        for y in 0..10 {
            for x in 0..10 {
                assert_eq!(fb.pget(x, y).a != 0, window.contains(x, y));
            }
        }
    }
}
