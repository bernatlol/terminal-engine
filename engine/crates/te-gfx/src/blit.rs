//! Drawing one image onto another: alpha, source rectangle, scaling, rotation, flips and opacity.
//!
//! Only the pixels that can be seen are computed, so a picture that is huge or mostly off screen
//! costs no more than its visible part (and, when shrinking, the source pixels it averages).

use std::ops::Range;

use te_core::color::Rgba;

use crate::draw::{blend_over, mul255};
use crate::framebuffer::{Framebuffer, Rect};
use crate::resample::{Filter, resize};

/// How [`Framebuffer::image`] draws a picture. The default draws all of it, once, at its own size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlitOptions {
    /// Size on the destination; `None` keeps the size of the source rectangle.
    pub size: Option<(u32, u32)>,
    /// Rotation around the center, in radians, clockwise on screen.
    pub rot: f32,
    /// Mirror left to right.
    pub flip_x: bool,
    /// Mirror top to bottom.
    pub flip_y: bool,
    /// Opacity of the whole picture, from 0.0 to 1.0.
    pub alpha: f32,
    /// Part of the picture to draw (cut to the picture); `None` draws all of it.
    pub src: Option<Rect>,
    /// How pixels are computed when the size changes or the picture is rotated.
    pub filter: Filter,
}

impl Default for BlitOptions {
    fn default() -> Self {
        Self {
            size: None,
            rot: 0.0,
            flip_x: false,
            flip_y: false,
            alpha: 1.0,
            src: None,
            filter: Filter::default(),
        }
    }
}

/// Where a picture goes. The position is wider than `i32` so that pieces can be added to it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Area {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) w: u32,
    pub(crate) h: u32,
}

/// The visible columns and rows of an [`Area`].
struct View {
    columns: Range<i64>,
    rows: Range<i64>,
}

/// What is read: a part of a picture, possibly mirrored, with an opacity.
#[derive(Clone, Copy)]
struct Source<'a> {
    image: &'a Framebuffer,
    part: Rect,
    flip_x: bool,
    flip_y: bool,
    opacity: u8,
}

impl<'a> Source<'a> {
    /// A row of the source part, counted from its top.
    #[inline]
    fn line(&self, row: usize) -> &'a [Rgba] {
        let start = (self.part.y as usize + row) * self.image.width() as usize;
        &self.image.pixels()[start + self.part.x as usize..][..self.part.w as usize]
    }
}

impl Framebuffer {
    /// Draws a picture with its top left corner at (x, y).
    pub fn blit(&mut self, image: &Framebuffer, x: i32, y: i32) {
        self.image(image, x, y, &BlitOptions::default());
    }

    /// Draws a picture: (x, y) is the top left corner of its rectangle before rotating.
    pub fn image(&mut self, image: &Framebuffer, x: i32, y: i32, options: &BlitOptions) {
        let full = Rect::new(0, 0, image.width(), image.height());
        let part = options.src.map_or(full, |s| full.intersect(&s));
        let (w, h) = options.size.unwrap_or((part.w, part.h));
        let area = Area {
            x: i64::from(x),
            y: i64::from(y),
            w,
            h,
        };
        self.draw_region(image, part, area, options);
    }

    /// Draws `part` of `image` (which must be inside it) into `area`. The `size` and `src` of the
    /// options are not used.
    pub(crate) fn draw_region(
        &mut self,
        image: &Framebuffer,
        part: Rect,
        area: Area,
        options: &BlitOptions,
    ) {
        // A NaN opacity becomes 0 in the conversion.
        let opacity = (options.alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        if opacity == 0 || part.w == 0 || part.h == 0 || area.w == 0 || area.h == 0 {
            return;
        }
        let mut source = Source {
            image,
            part,
            flip_x: options.flip_x,
            flip_y: options.flip_y,
            opacity,
        };
        let (sin, cos) = turn(options.rot);
        if sin != 0.0 {
            self.rotated(source, area, (sin, cos), options.filter);
            return;
        }
        // Half a turn is the same as mirroring both ways.
        if cos < 0.0 {
            source.flip_x = !source.flip_x;
            source.flip_y = !source.flip_y;
        }
        let clip = self.clip();
        let view = View {
            columns: area.x.max(i64::from(clip.x))..(area.x + i64::from(area.w)).min(clip.right()),
            rows: area.y.max(i64::from(clip.y))..(area.y + i64::from(area.h)).min(clip.bottom()),
        };
        if view.columns.is_empty() || view.rows.is_empty() {
            return;
        }
        if (area.w, area.h) == (part.w, part.h) {
            self.copied(source, area, view);
        } else if options.filter == Filter::Nearest {
            self.scaled_nearest(source, area, view);
        } else {
            self.scaled_smooth(source, area, view);
        }
    }

    /// The pixels of the columns of a row that are known to be inside the clip rectangle.
    #[inline]
    fn visible_row(&mut self, columns: &Range<i64>, y: i64) -> &mut [Rgba] {
        let start = y as usize * self.width() as usize + columns.start as usize;
        let count = (columns.end - columns.start) as usize;
        &mut self.pixels_mut()[start..start + count]
    }

    /// Same size: rows are copied or blended directly.
    fn copied(&mut self, source: Source, area: Area, view: View) {
        let skip = (view.columns.start - area.x) as usize;
        for y in view.rows {
            let mut row = (y - area.y) as usize;
            if source.flip_y {
                row = source.part.h as usize - 1 - row;
            }
            let line = source.line(row);
            let out = self.visible_row(&view.columns, y);
            if source.flip_x {
                paint_row(out, line[..line.len() - skip].iter().rev(), source.opacity);
            } else {
                paint_row(out, line[skip..].iter(), source.opacity);
            }
        }
    }

    fn scaled_nearest(&mut self, source: Source, area: Area, view: View) {
        let part = source.part;
        let columns: Vec<usize> = view
            .columns
            .clone()
            .map(|x| nearest(x - area.x, part.w, area.w, source.flip_x))
            .collect();
        for y in view.rows {
            let line = source.line(nearest(y - area.y, part.h, area.h, source.flip_y));
            let out = self.visible_row(&view.columns, y);
            for (dst, &column) in out.iter_mut().zip(&columns) {
                paint(dst, line[column], source.opacity);
            }
        }
    }

    /// The same filter as [`resize`], computed only where it is visible.
    fn scaled_smooth(&mut self, source: Source, area: Area, view: View) {
        let part = source.part;
        let columns = Taps::new(&view.columns, area.x, part.w, area.w, source.flip_x);
        let rows = Taps::new(&view.rows, area.y, part.h, area.h, source.flip_y);
        for (j, y) in view.rows.clone().enumerate() {
            let out = self.visible_row(&view.columns, y);
            for (i, dst) in out.iter_mut().enumerate() {
                let mut sum = [0f32; 4];
                for &(row, wy) in rows.of(j) {
                    let line = source.line(row);
                    for &(column, wx) in columns.of(i) {
                        add(&mut sum, line[column], wx * wy);
                    }
                }
                paint(dst, straight(sum), source.opacity);
            }
        }
    }

    /// Any angle: each visible pixel is turned back to find what it shows.
    fn rotated(&mut self, source: Source, area: Area, (sin, cos): (f64, f64), filter: Filter) {
        let part = source.part;
        if filter == Filter::Smooth && (area.w < part.w || area.h < part.h) {
            // Shrink first, averaging areas, so that small rotated pictures do not sparkle.
            let small = resize(
                &crop(source),
                area.w.min(part.w),
                area.h.min(part.h),
                Filter::Smooth,
            );
            let source = Source {
                image: &small,
                part: Rect::new(0, 0, small.width(), small.height()),
                ..source
            };
            self.rotated(source, area, (sin, cos), filter);
            return;
        }
        let (w, h) = (f64::from(area.w), f64::from(area.h));
        let (mut cx, mut cy) = (area.x as f64 + w / 2.0, area.y as f64 + h / 2.0);
        // A quarter turn of sides like 3 and 2 would land between pixels: half a pixel up and left
        // keeps it sharp.
        if cos == 0.0 && (area.w ^ area.h) & 1 == 1 {
            cx -= 0.5;
            cy -= 0.5;
        }
        let reach_x = (w * cos.abs() + h * sin.abs()) / 2.0;
        let reach_y = (w * sin.abs() + h * cos.abs()) / 2.0;
        let clip = self.clip();
        let columns = ((cx - reach_x).floor() as i64).max(i64::from(clip.x))
            ..((cx + reach_x).ceil() as i64).min(clip.right());
        let rows = ((cy - reach_y).floor() as i64).max(i64::from(clip.y))
            ..((cy + reach_y).ceil() as i64).min(clip.bottom());
        if columns.is_empty() || rows.is_empty() {
            return;
        }
        let (scale_x, scale_y) = (f64::from(part.w) / w, f64::from(part.h) / h);
        for y in rows {
            let dy = y as f64 + 0.5 - cy;
            let out = self.visible_row(&columns, y);
            for (dst, x) in out.iter_mut().zip(columns.clone()) {
                let dx = x as f64 + 0.5 - cx;
                let u = dx * cos + dy * sin + w / 2.0;
                let v = dy * cos - dx * sin + h / 2.0;
                if !(0.0..w).contains(&u) || !(0.0..h).contains(&v) {
                    continue;
                }
                let (u, v) = (u * scale_x, v * scale_y);
                let color = match filter {
                    Filter::Nearest => {
                        let mut column = (u as u32).min(part.w - 1);
                        let mut row = (v as u32).min(part.h - 1);
                        if source.flip_x {
                            column = part.w - 1 - column;
                        }
                        if source.flip_y {
                            row = part.h - 1 - row;
                        }
                        source.line(row as usize)[column as usize]
                    }
                    Filter::Smooth => bilinear(source, u - 0.5, v - 0.5),
                };
                paint(dst, color, source.opacity);
            }
        }
    }
}

/// Sine and cosine of a rotation, exact for quarter turns. An angle that is not a number is zero.
fn turn(rot: f32) -> (f64, f64) {
    const NEAR: f64 = 1e-6;
    let rot = f64::from(rot);
    if !rot.is_finite() {
        return (0.0, 1.0);
    }
    let (sin, cos) = rot.sin_cos();
    if sin.abs() < NEAR {
        (0.0, 1f64.copysign(cos))
    } else if cos.abs() < NEAR {
        (1f64.copysign(sin), 0.0)
    } else {
        (sin, cos)
    }
}

/// Draws one pixel of a picture.
#[inline]
fn paint(dst: &mut Rgba, mut color: Rgba, opacity: u8) {
    if opacity != 255 {
        color.a = mul255(color.a, opacity);
    }
    match color.a {
        0 => {}
        255 => *dst = color,
        _ => blend_over(dst, color),
    }
}

#[inline]
fn paint_row<'a>(out: &mut [Rgba], pixels: impl Iterator<Item = &'a Rgba>, opacity: u8) {
    for (dst, &color) in out.iter_mut().zip(pixels) {
        paint(dst, color, opacity);
    }
}

/// The source position shown at destination position `i` when `src` pixels become `dst`.
fn nearest(i: i64, src: u32, dst: u32, flip: bool) -> usize {
    let i = i as u64;
    let i = if flip { u64::from(dst) - 1 - i } else { i };
    (i * u64::from(src) / u64::from(dst)) as usize
}

/// For some destination positions, the source positions they take and their weights.
struct Taps {
    list: Vec<(usize, f32)>,
    /// Where the entries of each position end.
    ends: Vec<usize>,
}

impl Taps {
    /// The taps of the `visible` positions of a side of `dst` pixels that starts at `origin`.
    fn new(visible: &Range<i64>, origin: i64, src: u32, dst: u32, flip: bool) -> Self {
        let scale = f64::from(src) / f64::from(dst);
        let last = src as usize - 1;
        let mut list = Vec::new();
        let mut ends = Vec::new();
        for position in visible.clone() {
            let mut i = (position - origin) as u64;
            if flip {
                i = u64::from(dst) - 1 - i;
            }
            let i = i as f64;
            if scale > 1.0 {
                // Shrinking: average the covered area.
                let start = i * scale;
                let end = (start + scale).min(f64::from(src));
                let mut s = start.floor() as usize;
                while (s as f64) < end && s <= last {
                    let covered = (end.min(s as f64 + 1.0) - start.max(s as f64)).max(0.0);
                    if covered > 0.0 {
                        list.push((s, (covered / (end - start)) as f32));
                    }
                    s += 1;
                }
            } else {
                // Growing: interpolate between the two nearest pixel centers.
                let (a, t) = between((i + 0.5) * scale - 0.5, last);
                if t > 0.0 {
                    list.push((a, 1.0 - t));
                    list.push((a + 1, t));
                } else {
                    list.push((a, 1.0));
                }
            }
            ends.push(list.len());
        }
        Self { list, ends }
    }

    #[inline]
    fn of(&self, index: usize) -> &[(usize, f32)] {
        let start = if index == 0 { 0 } else { self.ends[index - 1] };
        &self.list[start..self.ends[index]]
    }
}

/// A position among pixel centers `0..=last` as the pixel before it and how far it is to the next.
#[inline]
fn between(position: f64, last: usize) -> (usize, f32) {
    let position = position.clamp(0.0, last as f64);
    let a = position as usize;
    (a, (position - a as f64) as f32)
}

/// The color between the four pixels around a point, never reading outside the source part.
fn bilinear(source: Source, mut u: f64, mut v: f64) -> Rgba {
    let (last_x, last_y) = (source.part.w as usize - 1, source.part.h as usize - 1);
    if source.flip_x {
        u = last_x as f64 - u;
    }
    if source.flip_y {
        v = last_y as f64 - v;
    }
    let (x, tx) = between(u, last_x);
    let (y, ty) = between(v, last_y);
    let (right, below) = ((x + 1).min(last_x), (y + 1).min(last_y));
    let (top, bottom) = (source.line(y), source.line(below));
    let mut sum = [0f32; 4];
    add(&mut sum, top[x], (1.0 - tx) * (1.0 - ty));
    add(&mut sum, top[right], tx * (1.0 - ty));
    add(&mut sum, bottom[x], (1.0 - tx) * ty);
    add(&mut sum, bottom[right], tx * ty);
    straight(sum)
}

/// Adds a color with a weight. Colors count by their alpha, so transparent pixels do not tint.
#[inline]
fn add(sum: &mut [f32; 4], color: Rgba, weight: f32) {
    let a = f32::from(color.a) * weight;
    let k = a * (1.0 / 255.0);
    sum[0] += f32::from(color.r) * k;
    sum[1] += f32::from(color.g) * k;
    sum[2] += f32::from(color.b) * k;
    sum[3] += a;
}

/// The color of a sum made with [`add`].
#[inline]
fn straight(sum: [f32; 4]) -> Rgba {
    let a = sum[3];
    if a < 0.5 {
        return Rgba::TRANSPARENT;
    }
    let k = 255.0 / a;
    let byte = |x: f32| (x + 0.5).clamp(0.0, 255.0) as u8;
    Rgba::new(
        byte(sum[0] * k),
        byte(sum[1] * k),
        byte(sum[2] * k),
        byte(a),
    )
}

/// A copy of the source part.
fn crop(source: Source) -> Framebuffer {
    let part = source.part;
    let mut out = Framebuffer::new(part.w, part.h);
    for (row, target) in out.pixels_mut().chunks_mut(part.w as usize).enumerate() {
        target.copy_from_slice(source.line(row));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};

    use super::*;

    const O: Rgba = Rgba::TRANSPARENT;

    fn gray(v: u8) -> Rgba {
        Rgba::rgb(v, v, v)
    }

    /// A picture whose pixels are numbered 1, 2, 3... from the top left.
    fn numbered(w: u32, h: u32) -> Framebuffer {
        let pixels = (0..w * h).map(|i| gray(i as u8 + 1)).collect();
        Framebuffer::from_pixels(w, h, pixels).unwrap()
    }

    /// The numbers of the pixels, 0 where nothing was drawn.
    fn numbers(fb: &Framebuffer) -> Vec<Vec<u8>> {
        fb.pixels()
            .chunks(fb.width() as usize)
            .map(|row| row.iter().map(|p| p.r).collect())
            .collect()
    }

    fn draw(size: (u32, u32), at: (i32, i32), options: BlitOptions) -> Vec<Vec<u8>> {
        let mut fb = Framebuffer::new(size.0, size.1);
        fb.image(&numbered(3, 2), at.0, at.1, &options);
        numbers(&fb)
    }

    fn nearest_options() -> BlitOptions {
        BlitOptions {
            filter: Filter::Nearest,
            ..BlitOptions::default()
        }
    }

    #[test]
    fn plain_copy_and_position() {
        let mut fb = Framebuffer::new(4, 3);
        fb.blit(&numbered(3, 2), 1, 1);
        assert_eq!(numbers(&fb), [[0, 0, 0, 0], [0, 1, 2, 3], [0, 4, 5, 6]]);
        assert_eq!(
            draw((3, 2), (-1, -1), BlitOptions::default()),
            [[5, 6, 0], [0, 0, 0]]
        );
    }

    #[test]
    fn flips() {
        let flipped = |flip_x, flip_y| BlitOptions {
            flip_x,
            flip_y,
            ..BlitOptions::default()
        };
        assert_eq!(
            draw((3, 2), (0, 0), flipped(true, false)),
            [[3, 2, 1], [6, 5, 4]]
        );
        assert_eq!(
            draw((3, 2), (0, 0), flipped(false, true)),
            [[4, 5, 6], [1, 2, 3]]
        );
        assert_eq!(
            draw((3, 2), (0, 0), flipped(true, true)),
            [[6, 5, 4], [3, 2, 1]]
        );
        // Flipped and partly off screen.
        assert_eq!(
            draw((2, 2), (-1, 0), flipped(true, false)),
            [[2, 1], [5, 4]]
        );
    }

    #[test]
    fn alpha_and_opacity() {
        let pixels = vec![Rgba::new(255, 255, 255, 128), O];
        let image = Framebuffer::from_pixels(2, 1, pixels).unwrap();
        let mut fb = Framebuffer::filled(2, 1, Rgba::BLACK);
        fb.blit(&image, 0, 0);
        assert_eq!(fb.pixels(), [gray(128), Rgba::BLACK]);
        let mut fb = Framebuffer::filled(2, 1, Rgba::BLACK);
        let half = BlitOptions {
            alpha: 0.5,
            ..BlitOptions::default()
        };
        fb.image(&Framebuffer::filled(2, 1, Rgba::WHITE), 0, 0, &half);
        assert_eq!(fb.pixels(), [gray(128), gray(128)]);
        for alpha in [0.0, -3.0, f32::NAN] {
            let none = BlitOptions { alpha, ..half };
            let mut fb = Framebuffer::new(2, 1);
            fb.image(&image, 0, 0, &none);
            assert_eq!(fb.pixels(), [O, O]);
        }
    }

    #[test]
    fn source_rectangle() {
        let part = |src| BlitOptions {
            src: Some(src),
            ..BlitOptions::default()
        };
        assert_eq!(
            draw((3, 2), (0, 0), part(Rect::new(1, 0, 2, 2))),
            [[2, 3, 0], [5, 6, 0]]
        );
        // What is outside the picture is cut off.
        assert_eq!(
            draw((3, 2), (0, 0), part(Rect::new(2, 1, 50, 50))),
            [[6, 0, 0], [0, 0, 0]]
        );
        for empty in [
            Rect::new(9, 9, 2, 2),
            Rect::new(0, 0, 0, 2),
            Rect::new(-5, -5, 5, 5),
        ] {
            assert_eq!(draw((3, 2), (0, 0), part(empty)), [[0; 3]; 2]);
        }
    }

    #[test]
    fn nearest_scaling() {
        let double = BlitOptions {
            size: Some((6, 4)),
            ..nearest_options()
        };
        assert_eq!(
            draw((6, 4), (0, 0), double),
            [
                [1, 1, 2, 2, 3, 3],
                [1, 1, 2, 2, 3, 3],
                [4, 4, 5, 5, 6, 6],
                [4, 4, 5, 5, 6, 6]
            ]
        );
        let mirrored = BlitOptions {
            flip_x: true,
            ..double
        };
        assert_eq!(
            draw((3, 1), (-2, -2), mirrored),
            // Columns 2, 3 and 4 of row 2 of the mirrored double picture.
            [[5, 5, 4]]
        );
    }

    #[test]
    fn smooth_scaling_matches_resize() {
        let image = numbered(5, 4);
        for (w, h) in [(5, 4), (11, 9), (2, 3), (1, 1), (7, 2)] {
            let mut fb = Framebuffer::new(w, h);
            let options = BlitOptions {
                size: Some((w, h)),
                ..BlitOptions::default()
            };
            fb.image(&image, 0, 0, &options);
            let expected = resize(&image, w, h, Filter::Smooth);
            for (got, want) in fb.pixels().iter().zip(expected.pixels()) {
                assert!(got.r.abs_diff(want.r) <= 1, "{w}x{h}: {got:?} {want:?}");
                assert_eq!(got.a, want.a);
            }
        }
    }

    #[test]
    fn scaled_pictures_do_not_bleed_outside_their_source() {
        // A red pixel between green ones, as in a sprite sheet.
        let (red, green) = (Rgba::rgb(255, 0, 0), Rgba::rgb(0, 255, 0));
        let image = Framebuffer::from_pixels(3, 1, vec![green, red, green]).unwrap();
        for rot in [0.0, 0.3] {
            let options = BlitOptions {
                size: Some((9, 9)),
                src: Some(Rect::new(1, 0, 1, 1)),
                rot,
                ..BlitOptions::default()
            };
            let mut fb = Framebuffer::new(15, 15);
            fb.image(&image, 3, 3, &options);
            assert_eq!(fb.pget(7, 7), red);
            assert!(fb.pixels().iter().all(|&p| p == red || p == O));
        }
    }

    #[test]
    fn quarter_turns() {
        for filter in [Filter::Nearest, Filter::Smooth] {
            let turned = |rot| BlitOptions {
                rot,
                filter,
                ..BlitOptions::default()
            };
            // 3x2 becomes 2x3, turned clockwise around its center.
            assert_eq!(
                draw((4, 4), (1, 1), turned(FRAC_PI_2)),
                [[0, 4, 1, 0], [0, 5, 2, 0], [0, 6, 3, 0], [0, 0, 0, 0]]
            );
            assert_eq!(
                draw((4, 4), (1, 1), turned(-FRAC_PI_2)),
                [[0, 3, 6, 0], [0, 2, 5, 0], [0, 1, 4, 0], [0, 0, 0, 0]]
            );
            assert_eq!(draw((3, 2), (0, 0), turned(PI)), [[6, 5, 4], [3, 2, 1]]);
            assert_eq!(draw((3, 2), (0, 0), turned(TAU)), [[1, 2, 3], [4, 5, 6]]);
            assert_eq!(
                draw((3, 2), (0, 0), turned(f32::NAN)),
                [[1, 2, 3], [4, 5, 6]]
            );
            assert_eq!(
                draw((5, 5), (1, 1), turned(-FRAC_PI_2)),
                draw((5, 5), (1, 1), turned(3.0 * FRAC_PI_2))
            );
        }
    }

    #[test]
    fn free_rotation_keeps_the_area() {
        let square = Framebuffer::filled(20, 20, Rgba::WHITE);
        for filter in [Filter::Nearest, Filter::Smooth] {
            let options = BlitOptions {
                rot: PI / 4.0,
                filter,
                ..BlitOptions::default()
            };
            let mut fb = Framebuffer::new(60, 60);
            fb.image(&square, 20, 20, &options);
            let drawn = fb.pixels().iter().filter(|p| p.a != 0).count();
            assert!((370..=430).contains(&drawn), "{drawn}");
            // The tips of the diamond are drawn and the corners of the square are not.
            assert_eq!(fb.pget(30, 17), Rgba::WHITE);
            assert_eq!(fb.pget(17, 30), Rgba::WHITE);
            assert_eq!(fb.pget(21, 21), O);
        }
    }

    #[test]
    fn rotated_and_shrunk_smooth_averages() {
        // Fine stripes shrunk to half become gray instead of flickering between black and white.
        let pixels = (0..64)
            .map(|i| if i % 2 == 0 { gray(0) } else { gray(200) })
            .collect();
        let stripes = Framebuffer::from_pixels(8, 8, pixels).unwrap();
        let options = BlitOptions {
            size: Some((4, 4)),
            rot: FRAC_PI_2,
            ..BlitOptions::default()
        };
        let mut fb = Framebuffer::new(4, 4);
        fb.image(&stripes, 0, 0, &options);
        assert!(fb.pixels().iter().all(|&p| p == gray(100)));
    }

    #[test]
    fn clip_rectangle_limits_every_path() {
        let window = Rect::new(3, 2, 4, 5);
        let image = Framebuffer::filled(4, 4, Rgba::WHITE);
        for (rot, size) in [
            (0.0, None),
            (0.0, Some((30, 30))),
            (1.0, Some((30, 30))),
            (PI, None),
        ] {
            for filter in [Filter::Nearest, Filter::Smooth] {
                let options = BlitOptions {
                    rot,
                    size,
                    filter,
                    ..BlitOptions::default()
                };
                let mut fb = Framebuffer::new(10, 10);
                fb.set_clip(Some(window));
                fb.image(&image, 2, 1, &options);
                for y in 0..10 {
                    for x in 0..10 {
                        if !window.contains(x, y) {
                            assert_eq!(fb.pget(x, y), O);
                        }
                    }
                }
                assert!(fb.pixels().contains(&Rgba::WHITE));
            }
        }
    }

    #[test]
    fn huge_sizes_and_positions_do_not_panic() {
        let image = numbered(3, 2);
        let empty = Framebuffer::new(0, 4);
        let positions = [i32::MIN, -5, 0, 2, i32::MAX];
        let sizes = [0, 1, 7, u32::MAX];
        let mut fb = Framebuffer::new(5, 5);
        for x in positions {
            for y in positions {
                for w in sizes {
                    for h in sizes {
                        for rot in [0.0, 0.7, PI, f32::INFINITY, f32::MAX] {
                            let options = BlitOptions {
                                size: Some((w, h)),
                                rot,
                                flip_x: x > 0,
                                flip_y: y > 0,
                                filter: if x < y {
                                    Filter::Nearest
                                } else {
                                    Filter::Smooth
                                },
                                ..BlitOptions::default()
                            };
                            fb.image(&image, x, y, &options);
                            fb.image(&empty, x, y, &options);
                        }
                    }
                }
                fb.blit(&image, x, y);
                Framebuffer::new(0, 0).blit(&image, x, y);
            }
        }
    }

    #[test]
    fn a_huge_picture_shows_its_visible_part() {
        // Twice as wide as the coordinate space: the screen is at its middle pixel.
        let image = numbered(3, 1);
        for filter in [Filter::Nearest, Filter::Smooth] {
            let options = BlitOptions {
                size: Some((u32::MAX, 1)),
                filter,
                ..BlitOptions::default()
            };
            let mut fb = Framebuffer::new(2, 1);
            fb.image(&image, i32::MIN, 0, &options);
            assert_eq!(numbers(&fb), [[2, 2]]);
        }
    }
}
