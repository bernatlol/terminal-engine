//! Changing the size of an image.

use te_core::color::Rgba;

use crate::framebuffer::Framebuffer;

/// How pixels are computed when the size changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// The nearest pixel: sharp, for pixel art.
    Nearest,
    /// Average of the covered area when shrinking, interpolation when growing.
    #[default]
    Smooth,
}

/// A copy of `src` scaled to `width` × `height`.
pub fn resize(src: &Framebuffer, width: u32, height: u32, filter: Filter) -> Framebuffer {
    let mut out = Framebuffer::new(width, height);
    let (sw, sh) = (src.width(), src.height());
    if sw == 0 || sh == 0 || out.width() == 0 || out.height() == 0 {
        return out;
    }
    let (width, height) = (out.width(), out.height());
    match filter {
        Filter::Nearest => {
            let mut i = 0;
            for y in 0..height {
                let sy = (u64::from(y) * u64::from(sh) / u64::from(height)) as u32;
                for x in 0..width {
                    let sx = (u64::from(x) * u64::from(sw) / u64::from(width)) as u32;
                    out.pixels_mut()[i] = src.pixels()[(sy * sw + sx) as usize];
                    i += 1;
                }
            }
        }
        Filter::Smooth => {
            // One axis at a time: first the columns, then the rows.
            let columns = weights(sw, width);
            let rows = weights(sh, height);
            let mut middle = vec![[0f32; 4]; width as usize * sh as usize];
            for y in 0..sh as usize {
                let line = &src.pixels()[y * sw as usize..][..sw as usize];
                for (x, taps) in columns.iter().enumerate() {
                    let mut sum = [0f32; 4];
                    for &(sx, w) in taps {
                        add(&mut sum, premultiplied(line[sx]), w);
                    }
                    middle[y * width as usize + x] = sum;
                }
            }
            let mut i = 0;
            for taps in &rows {
                for x in 0..width as usize {
                    let mut sum = [0f32; 4];
                    for &(sy, w) in taps {
                        add(&mut sum, middle[sy * width as usize + x], w);
                    }
                    out.pixels_mut()[i] = straight(sum);
                    i += 1;
                }
            }
        }
    }
    out
}

/// For each destination position, the source positions it takes and their weights (they add up to 1).
fn weights(src: u32, dst: u32) -> Vec<Vec<(usize, f32)>> {
    let scale = f64::from(src) / f64::from(dst);
    let last = src as usize - 1;
    (0..dst)
        .map(|i| {
            if scale > 1.0 {
                // Shrinking: average the covered area.
                let start = f64::from(i) * scale;
                let end = (start + scale).min(f64::from(src));
                let mut taps = Vec::new();
                let mut s = start.floor() as usize;
                while (s as f64) < end && s <= last {
                    let covered = (end.min(s as f64 + 1.0) - start.max(s as f64)).max(0.0);
                    if covered > 0.0 {
                        taps.push((s, (covered / (end - start)) as f32));
                    }
                    s += 1;
                }
                taps
            } else {
                // Growing: interpolate between the two nearest pixel centers.
                let pos = ((f64::from(i) + 0.5) * scale - 0.5).clamp(0.0, last as f64);
                let a = pos.floor() as usize;
                let t = (pos - a as f64) as f32;
                if t > 0.0 && a < last {
                    vec![(a, 1.0 - t), (a + 1, t)]
                } else {
                    vec![(a, 1.0)]
                }
            }
        })
        .collect()
}

/// Colors weighted by their alpha, so transparent pixels do not tint their neighbors.
fn premultiplied(c: Rgba) -> [f32; 4] {
    let a = f32::from(c.a) / 255.0;
    [
        f32::from(c.r) * a,
        f32::from(c.g) * a,
        f32::from(c.b) * a,
        f32::from(c.a),
    ]
}

fn add(sum: &mut [f32; 4], v: [f32; 4], w: f32) {
    for k in 0..4 {
        sum[k] += v[k] * w;
    }
}

fn straight(v: [f32; 4]) -> Rgba {
    let a = v[3];
    if a < 0.5 {
        return Rgba::TRANSPARENT;
    }
    let k = 255.0 / a;
    let byte = |x: f32| (x + 0.5).clamp(0.0, 255.0) as u8;
    Rgba::new(byte(v[0] * k), byte(v[1] * k), byte(v[2] * k), byte(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker() -> Framebuffer {
        let pixels = vec![Rgba::WHITE, Rgba::BLACK, Rgba::BLACK, Rgba::WHITE];
        Framebuffer::from_pixels(2, 2, pixels).unwrap()
    }

    #[test]
    fn nearest_repeats_pixels() {
        let big = resize(&checker(), 4, 4, Filter::Nearest);
        assert_eq!(big.get(1, 1), Some(Rgba::WHITE));
        assert_eq!(big.get(2, 1), Some(Rgba::BLACK));
        assert_eq!(big.get(3, 3), Some(Rgba::WHITE));
    }

    #[test]
    fn shrinking_averages() {
        let one = resize(&checker(), 1, 1, Filter::Smooth);
        assert_eq!(one.get(0, 0), Some(Rgba::rgb(128, 128, 128)));
    }

    #[test]
    fn same_size_is_a_copy() {
        for filter in [Filter::Nearest, Filter::Smooth] {
            assert_eq!(resize(&checker(), 2, 2, filter), checker());
        }
    }

    #[test]
    fn transparent_pixels_do_not_tint() {
        let pixels = vec![Rgba::rgb(200, 0, 0), Rgba::new(0, 255, 0, 0)];
        let src = Framebuffer::from_pixels(2, 1, pixels).unwrap();
        let one = resize(&src, 1, 1, Filter::Smooth);
        assert_eq!(one.get(0, 0), Some(Rgba::new(200, 0, 0, 128)));
    }

    #[test]
    fn empty_sizes_do_not_panic() {
        let empty = Framebuffer::new(0, 5);
        assert_eq!(resize(&empty, 3, 3, Filter::Smooth).width(), 3);
        assert_eq!(resize(&checker(), 0, 0, Filter::Smooth).pixels().len(), 0);
    }
}
