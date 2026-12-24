//! 2D drawing on the pixel layer (`docs/API.md` §3).
//!
//! Coordinates come as `f64` and are rounded here: a position down, a size to the difference of its
//! rounded ends (so that neighbouring rectangles neither overlap nor gap), a radius to the nearest.
//! A coordinate that is not a finite number, or a negative size, draws nothing. The camera moves all of
//! it; the clip rectangle is in screen pixels. Both stay until changed.

use glam::DVec2;
use te_gfx::blit::BlitOptions;
use te_gfx::resample::Filter;
use te_gfx::{Framebuffer, Rgba};

use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::image::{Image, SpriteSheet};
use crate::math::Rect;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.cls", Group::Base),
    ("te.pset", Group::Base),
    ("te.pget", Group::Base),
    ("te.line", Group::Base),
    ("te.rect", Group::Base),
    ("te.rectfill", Group::Base),
    ("te.circ", Group::Base),
    ("te.circfill", Group::Base),
    ("te.ellipse", Group::Base),
    ("te.tri", Group::Base),
    ("te.trifill", Group::Base),
    ("te.poly", Group::Base),
    ("te.image", Group::Base),
    ("te.sprite", Group::Base),
    ("te.pixel_text", Group::Base),
    ("te.clip", Group::Base),
    ("te.camera2d", Group::Base),
];

/// Farthest a coordinate goes: far past any screen, and safe to add to.
const FAR: f64 = 1.0e9;
/// Most points of one polygon.
const MOST_POINTS: usize = 100_000;
/// Largest `scale` of `pixel_text`.
const MOST_SCALE: i64 = 64;

/// The camera and the clip rectangle.
#[derive(Default)]
pub(crate) struct State {
    camera: (i64, i64),
    clip: Option<te_gfx::Rect>,
}

/// The pixel a coordinate falls in.
fn pixel(v: f64) -> Option<i64> {
    v.is_finite().then(|| v.floor().clamp(-FAR, FAR) as i64)
}

/// The pixels from `at` that a length covers.
fn length(at: f64, size: f64) -> Option<u32> {
    if size.is_nan() || size < 0.0 {
        return None;
    }
    let n = pixel(at + size)? - pixel(at)?;
    Some(n.clamp(0, FAR as i64) as u32)
}

fn radius(r: f64) -> Option<u32> {
    (r >= 0.0 && r.is_finite()).then(|| r.round().min(FAR) as u32)
}

/// A position of the world as one of the canvas.
fn place(camera: (i64, i64), x: f64, y: f64) -> Option<(i32, i32)> {
    let side = |v: i64| v.clamp(i64::from(i32::MIN / 2), i64::from(i32::MAX / 2)) as i32;
    Some((side(pixel(x)? - camera.0), side(pixel(y)? - camera.1)))
}

/// Draws on the canvas with the clip rectangle set.
fn paint(shared: &Shared, f: impl FnOnce(&mut Framebuffer, (i64, i64))) {
    shared.with(|e| {
        let (camera, clip) = (e.draw.camera, e.draw.clip);
        let canvas = &mut e.screen.screen.canvas;
        canvas.set_clip(clip);
        f(canvas, camera);
        // What the engine draws (3D, nodes) is not clipped.
        canvas.set_clip(None);
    });
}

/// `te.cls(c=BLACK)`: fills the canvas, whatever the clip, and forgets the text written.
pub fn cls(shared: &Shared, color: Rgba) {
    shared.with(|e| {
        e.screen.screen.canvas.clear(color);
        e.text.clear();
    });
}

/// `te.pset(x, y, c)`.
pub fn pset(shared: &Shared, x: f64, y: f64, color: Rgba) {
    paint(shared, |canvas, camera| {
        if let Some((x, y)) = place(camera, x, y) {
            canvas.pset(x, y, color);
        }
    });
}

/// `te.pget(x, y)`: the color of a pixel; transparent outside the screen.
pub fn pget(shared: &Shared, x: f64, y: f64) -> Rgba {
    shared.with(|e| {
        place(e.draw.camera, x, y).map_or(Rgba::TRANSPARENT, |(x, y)| {
            e.screen.screen.canvas.pget(x, y)
        })
    })
}

/// `te.line(x0, y0, x1, y1, c, aa=False)`, both ends included.
pub fn line(shared: &Shared, from: DVec2, to: DVec2, color: Rgba, antialias: bool) {
    paint(shared, |canvas, camera| {
        let ends = place(camera, from.x, from.y).zip(place(camera, to.x, to.y));
        if let Some(((x0, y0), (x1, y1))) = ends {
            canvas.line(x0, y0, x1, y1, color, antialias);
        }
    });
}

fn boxed(shared: &Shared, x: f64, y: f64, w: f64, h: f64, color: Rgba, fill: bool) {
    paint(shared, |canvas, camera| {
        let size = length(x, w).zip(length(y, h));
        if let (Some((left, top)), Some((w, h))) = (place(camera, x, y), size) {
            if fill {
                canvas.rectfill(left, top, w, h, color);
            } else {
                canvas.rect(left, top, w, h, color);
            }
        }
    });
}

/// `te.rect(x, y, w, h, c)`: the outline.
pub fn rect(shared: &Shared, x: f64, y: f64, w: f64, h: f64, color: Rgba) {
    boxed(shared, x, y, w, h, color, false);
}

/// `te.rectfill(x, y, w, h, c)`.
pub fn rectfill(shared: &Shared, x: f64, y: f64, w: f64, h: f64, color: Rgba) {
    boxed(shared, x, y, w, h, color, true);
}

fn round(shared: &Shared, x: f64, y: f64, rx: f64, ry: f64, color: Rgba, fill: bool) {
    paint(shared, |canvas, camera| {
        let radii = radius(rx).zip(radius(ry));
        if let (Some((x, y)), Some((rx, ry))) = (place(camera, x, y), radii) {
            if fill {
                canvas.ellipsefill(x, y, rx, ry, color);
            } else {
                canvas.ellipse(x, y, rx, ry, color);
            }
        }
    });
}

/// `te.circ(x, y, r, c)`: the outline of a circle around a pixel, `2r + 1` across.
pub fn circ(shared: &Shared, x: f64, y: f64, r: f64, color: Rgba) {
    round(shared, x, y, r, r, color, false);
}

/// `te.circfill(x, y, r, c)`.
pub fn circfill(shared: &Shared, x: f64, y: f64, r: f64, color: Rgba) {
    round(shared, x, y, r, r, color, true);
}

/// `te.ellipse(x, y, rx, ry, c)`.
pub fn ellipse(shared: &Shared, x: f64, y: f64, rx: f64, ry: f64, color: Rgba) {
    round(shared, x, y, rx, ry, color, false);
}

fn corners(camera: (i64, i64), points: &[DVec2]) -> Option<Vec<(i32, i32)>> {
    points.iter().map(|p| place(camera, p.x, p.y)).collect()
}

/// `te.tri(x0, y0, x1, y1, x2, y2, c)`.
pub fn tri(shared: &Shared, points: [DVec2; 3], color: Rgba) {
    paint(shared, |canvas, camera| {
        if let Some(p) = corners(camera, &points) {
            canvas.tri(p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1, color);
        }
    });
}

/// `te.trifill(...)`: the pixels on the right and bottom edges are left out, so that triangles that
/// share an edge neither overlap nor gap.
pub fn trifill(shared: &Shared, points: [DVec2; 3], color: Rgba) {
    paint(shared, |canvas, camera| {
        if let Some(p) = corners(camera, &points) {
            canvas.trifill(p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1, color);
        }
    });
}

/// `te.poly(points, c, fill=False)`.
pub fn poly(shared: &Shared, points: &[DVec2], color: Rgba, fill: bool) -> ApiResult<()> {
    if points.len() > MOST_POINTS {
        return Err(ApiError::value(format!(
            "te.poly takes at most {MOST_POINTS} points"
        )));
    }
    paint(shared, |canvas, camera| {
        if let Some(points) = corners(camera, points) {
            canvas.poly(&points, color, fill);
        }
    });
    Ok(())
}

/// `te.clip(x, y, w, h)`, or `te.clip()` with `None`: drawing stays inside.
pub fn clip(shared: &Shared, area: Option<Rect>) {
    let area = area.map(|r| {
        let corner = pixel(r.x).zip(pixel(r.y));
        let size = length(r.x, r.w).zip(length(r.y, r.h));
        match (corner, size) {
            (Some((x, y)), Some((w, h))) => te_gfx::Rect::new(x as i32, y as i32, w, h),
            _ => te_gfx::Rect::new(0, 0, 0, 0),
        }
    });
    shared.with(|e| e.draw.clip = area);
}

/// `te.camera2d(x, y)`: what is drawn from now on is moved by `(-x, -y)`. Text is not.
pub fn camera2d(shared: &Shared, x: f64, y: f64) {
    let camera = (pixel(x).unwrap_or(0), pixel(y).unwrap_or(0));
    shared.with(|e| e.draw.camera = camera);
}

/// The keyword arguments of `te.image` and `te.sprite`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageOptions {
    /// `w`: width on screen. With only one of `w` and `h`, the other keeps the shape.
    pub w: Option<f64>,
    /// `h`.
    pub h: Option<f64>,
    /// `rot`: radians, clockwise, around the center.
    pub rot: f64,
    /// `flip_x`.
    pub flip_x: bool,
    /// `flip_y`.
    pub flip_y: bool,
    /// `alpha`: 0 to 1.
    pub alpha: f64,
    /// `src`: the part of the picture (of the frame, for a sprite).
    pub src: Option<Rect>,
}

impl Default for ImageOptions {
    fn default() -> Self {
        ImageOptions {
            w: None,
            h: None,
            rot: 0.0,
            flip_x: false,
            flip_y: false,
            alpha: 1.0,
            src: None,
        }
    }
}

/// Draws the part `whole` of a picture (all of it, or a frame of a sheet).
fn blit(
    shared: &Shared,
    picture: &Framebuffer,
    whole: te_gfx::Rect,
    x: f64,
    y: f64,
    options: &ImageOptions,
) {
    let part = match options.src {
        None => whole,
        Some(src) => {
            let corner = pixel(src.x).zip(pixel(src.y));
            let size = length(src.x, src.w).zip(length(src.y, src.h));
            let (Some((sx, sy)), Some((w, h))) = (corner, size) else {
                return;
            };
            let side = |v: i64| v.clamp(i64::from(i32::MIN / 2), i64::from(i32::MAX / 2)) as i32;
            let moved = te_gfx::Rect::new(
                side(sx + i64::from(whole.x)),
                side(sy + i64::from(whole.y)),
                w,
                h,
            );
            whole.intersect(&moved)
        }
    };
    if part.w == 0 || part.h == 0 || !options.alpha.is_finite() || !options.rot.is_finite() {
        return;
    }
    let size = match (options.w, options.h) {
        (None, None) => None,
        (w, h) => {
            let ratio = f64::from(part.h) / f64::from(part.w);
            let w = w.unwrap_or_else(|| h.map_or(0.0, |h| h / ratio));
            let h = h.unwrap_or(w * ratio);
            let Some(size) = length(x, w).zip(length(y, h)) else {
                return;
            };
            Some(size)
        }
    };
    // Sharp when the size grows or stays (pixel art), averaged when it shrinks (photos).
    let shrinks = size.is_some_and(|(w, h)| w < part.w || h < part.h);
    let blit = BlitOptions {
        filter: if shrinks {
            Filter::Smooth
        } else {
            Filter::Nearest
        },
        size,
        rot: (options.rot % std::f64::consts::TAU) as f32,
        flip_x: options.flip_x,
        flip_y: options.flip_y,
        alpha: options.alpha.clamp(0.0, 1.0) as f32,
        src: Some(part),
    };
    paint(shared, |canvas, camera| {
        if let Some((x, y)) = place(camera, x, y) {
            canvas.image(picture, x, y, &blit);
        }
    });
}

/// `te.image(img, x, y, ...)`.
pub fn image(shared: &Shared, image: &Image, x: f64, y: f64, options: &ImageOptions) {
    let picture = image.pixels();
    let whole = te_gfx::Rect::new(0, 0, picture.width(), picture.height());
    blit(shared, &picture, whole, x, y, options);
}

/// `te.sprite(sheet, index, x, y, ...)`. An index that is not a frame is an `IndexError`.
pub fn sprite(
    shared: &Shared,
    sheet: &SpriteSheet,
    index: i64,
    x: f64,
    y: f64,
    options: &ImageOptions,
) -> ApiResult<()> {
    let frame = sheet.frame(index)?;
    let picture = sheet.image().pixels();
    blit(shared, &picture, frame, x, y, options);
    Ok(())
}

/// `te.pixel_text(x, y, s, c, font=None, scale=1)`: text made of pixels, with the built-in 8 x 8 font
/// or a BDF file.
pub fn pixel_text(
    shared: &Shared,
    x: f64,
    y: f64,
    text: &str,
    color: Rgba,
    font: Option<&str>,
    scale: i64,
) -> ApiResult<()> {
    if !(1..=MOST_SCALE).contains(&scale) {
        return Err(ApiError::value(format!(
            "te.pixel_text: scale goes from 1 to {MOST_SCALE}, not {scale}"
        )));
    }
    let font = crate::image::font(shared, font)?;
    paint(shared, |canvas, camera| {
        if let Some((x, y)) = place(camera, x, y) {
            canvas.pixel_text_with(&font, x, y, text, color, scale as u32);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding() {
        assert_eq!(pixel(1.9), Some(1));
        assert_eq!(pixel(-0.1), Some(-1));
        assert_eq!(pixel(1.0e300), Some(1_000_000_000));
        assert_eq!(pixel(f64::NAN), None);
        // Two halves of 2.5 pixels cover 5 pixels without overlap.
        assert_eq!((length(0.0, 2.5), length(2.5, 2.5)), (Some(2), Some(3)));
        assert_eq!(length(0.0, -1.0), None);
        assert_eq!(length(0.0, f64::NAN), None);
        assert_eq!(radius(2.5), Some(3));
        assert_eq!(radius(-0.5), None);
        assert_eq!(place((10, -10), 0.5, 0.5), Some((-10, 10)));
    }
}
