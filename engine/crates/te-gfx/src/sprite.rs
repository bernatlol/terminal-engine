//! Sprite sheets (pictures cut into frames of one size) and nine-slice scaling.

use crate::blit::{Area, BlitOptions};
use crate::framebuffer::{Framebuffer, Rect};
use crate::resample::Filter;

/// A picture cut into frames of one size, numbered from 0, left to right and then top to bottom.
/// Pixels left over at the right and bottom edges belong to no frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteSheet {
    image: Framebuffer,
    frame_width: u32,
    frame_height: u32,
}

impl SpriteSheet {
    /// `None` if a side of the frame is zero or larger than the picture.
    pub fn new(image: Framebuffer, frame_width: u32, frame_height: u32) -> Option<Self> {
        let fits = (1..=image.width()).contains(&frame_width)
            && (1..=image.height()).contains(&frame_height);
        fits.then_some(Self {
            image,
            frame_width,
            frame_height,
        })
    }

    /// The whole picture.
    pub fn image(&self) -> &Framebuffer {
        &self.image
    }

    /// Width of each frame.
    pub fn frame_width(&self) -> u32 {
        self.frame_width
    }

    /// Height of each frame.
    pub fn frame_height(&self) -> u32 {
        self.frame_height
    }

    /// Frames in each row of the sheet.
    pub fn columns(&self) -> u32 {
        self.image.width() / self.frame_width
    }

    /// Rows of frames in the sheet.
    pub fn rows(&self) -> u32 {
        self.image.height() / self.frame_height
    }

    /// Number of frames.
    pub fn frame_count(&self) -> u32 {
        self.columns() * self.rows()
    }

    /// Where a frame is inside the picture, or `None` if there is no frame with that number.
    pub fn frame(&self, index: u32) -> Option<Rect> {
        (index < self.frame_count()).then(|| {
            let x = index % self.columns() * self.frame_width;
            let y = index / self.columns() * self.frame_height;
            Rect::new(x as i32, y as i32, self.frame_width, self.frame_height)
        })
    }
}

/// Widths in pixels of the border of a nine-slice picture, which is not stretched along its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Border {
    /// Left side.
    pub left: u32,
    /// Top side.
    pub top: u32,
    /// Right side.
    pub right: u32,
    /// Bottom side.
    pub bottom: u32,
}

impl Border {
    /// The same width on the four sides.
    pub const fn all(size: u32) -> Self {
        Self {
            left: size,
            top: size,
            right: size,
            bottom: size,
        }
    }
}

impl Framebuffer {
    /// Draws a frame of a sheet with its top left corner at (x, y). A number that is not a frame
    /// draws nothing. `options.src` is relative to the frame and cut to it.
    pub fn sprite(
        &mut self,
        sheet: &SpriteSheet,
        index: u32,
        x: i32,
        y: i32,
        options: &BlitOptions,
    ) {
        let Some(frame) = sheet.frame(index) else {
            return;
        };
        let part = options.src.map_or(frame, |src| {
            let moved = Rect {
                x: src.x.saturating_add(frame.x),
                y: src.y.saturating_add(frame.y),
                ..src
            };
            frame.intersect(&moved)
        });
        let options = BlitOptions {
            src: Some(part),
            ..*options
        };
        self.image(&sheet.image, x, y, &options);
    }

    /// Draws a picture stretched over `dest` keeping its border sharp: the corners keep their size,
    /// the sides stretch along one axis and the center along both.
    ///
    /// The border is reduced if needed so that the picture keeps at least one pixel to stretch. If
    /// `dest` is narrower than the two sides together, they shrink in proportion.
    pub fn nine_slice(
        &mut self,
        image: &Framebuffer,
        dest: Rect,
        border: Border,
        filter: Filter,
        alpha: f32,
    ) {
        if image.width() == 0 || image.height() == 0 {
            return;
        }
        let columns = slices(image.width(), border.left, border.right, dest.w);
        let rows = slices(image.height(), border.top, border.bottom, dest.h);
        let options = BlitOptions {
            filter,
            alpha,
            ..BlitOptions::default()
        };
        for row in &rows {
            for column in &columns {
                let part = Rect::new(
                    column.source as i32,
                    row.source as i32,
                    column.source_size,
                    row.source_size,
                );
                let area = Area {
                    x: i64::from(dest.x) + i64::from(column.target),
                    y: i64::from(dest.y) + i64::from(row.target),
                    w: column.target_size,
                    h: row.target_size,
                };
                self.draw_region(image, part, area, &options);
            }
        }
    }
}

/// One of the three pieces of a side.
#[derive(Debug, Clone, Copy)]
struct Slice {
    source: u32,
    source_size: u32,
    target: u32,
    target_size: u32,
}

/// Cuts a side of `source` pixels drawn over `target` pixels into start, middle and end.
fn slices(source: u32, start: u32, end: u32, target: u32) -> [Slice; 3] {
    let start = start.min(source - 1);
    let end = end.min(source - 1 - start);
    let borders = start + end;
    let (first, last) = if target >= borders {
        (start, end)
    } else {
        let first = u64::from(target) * u64::from(start) + u64::from(borders) / 2;
        let first = (first / u64::from(borders)) as u32;
        (first, target - first)
    };
    let slice = |source, source_size, target, target_size| Slice {
        source,
        source_size,
        target,
        target_size,
    };
    [
        slice(0, start, 0, first),
        slice(start, source - borders, first, target - first - last),
        slice(source - end, end, target - last, last),
    ]
}

#[cfg(test)]
mod tests {
    use te_core::color::Rgba;

    use super::*;

    /// A picture whose pixels are numbered 1, 2, 3... from the top left.
    fn numbered(w: u32, h: u32) -> Framebuffer {
        let pixels = (0..w * h).map(|i| Rgba::rgb(i as u8 + 1, 0, 0)).collect();
        Framebuffer::from_pixels(w, h, pixels).unwrap()
    }

    fn numbers(fb: &Framebuffer) -> Vec<Vec<u8>> {
        fb.pixels()
            .chunks(fb.width() as usize)
            .map(|row| row.iter().map(|p| p.r).collect())
            .collect()
    }

    #[test]
    fn frames() {
        let sheet = SpriteSheet::new(numbered(5, 4), 2, 2).unwrap();
        assert_eq!(
            (sheet.columns(), sheet.rows(), sheet.frame_count()),
            (2, 2, 4)
        );
        assert_eq!((sheet.frame_width(), sheet.frame_height()), (2, 2));
        assert_eq!(sheet.image().width(), 5);
        assert_eq!(sheet.frame(1), Some(Rect::new(2, 0, 2, 2)));
        assert_eq!(sheet.frame(3), Some(Rect::new(2, 2, 2, 2)));
        assert_eq!(sheet.frame(4), None);
        assert_eq!(sheet.frame(u32::MAX), None);
        for (w, h) in [(0, 2), (2, 0), (6, 1), (1, 5)] {
            assert!(SpriteSheet::new(numbered(5, 4), w, h).is_none());
        }
        assert!(SpriteSheet::new(Framebuffer::new(0, 0), 1, 1).is_none());
    }

    #[test]
    fn draws_one_frame() {
        let sheet = SpriteSheet::new(numbered(4, 4), 2, 2).unwrap();
        let mut fb = Framebuffer::new(3, 3);
        fb.sprite(&sheet, 3, 1, 1, &BlitOptions::default());
        assert_eq!(numbers(&fb), [[0, 0, 0], [0, 11, 12], [0, 15, 16]]);
        fb.cls(Rgba::TRANSPARENT);
        fb.sprite(&sheet, 4, 0, 0, &BlitOptions::default());
        assert_eq!(numbers(&fb), [[0; 3]; 3]);
        // The source rectangle stays inside the frame.
        let options = BlitOptions {
            src: Some(Rect::new(1, -5, 100, 100)),
            ..BlitOptions::default()
        };
        fb.sprite(&sheet, 1, 0, 0, &options);
        assert_eq!(numbers(&fb), [[4, 0, 0], [8, 0, 0], [0, 0, 0]]);
        let options = BlitOptions {
            src: Some(Rect::new(i32::MAX, i32::MAX, u32::MAX, u32::MAX)),
            ..BlitOptions::default()
        };
        fb.sprite(&sheet, 1, 0, 0, &options);
    }

    #[test]
    fn nine_slice_keeps_corners() {
        let mut fb = Framebuffer::new(5, 4);
        let dest = Rect::new(0, 0, 5, 4);
        fb.nine_slice(&numbered(3, 3), dest, Border::all(1), Filter::Nearest, 1.0);
        assert_eq!(
            numbers(&fb),
            [
                [1, 2, 2, 2, 3],
                [4, 5, 5, 5, 6],
                [4, 5, 5, 5, 6],
                [7, 8, 8, 8, 9]
            ]
        );
        // The smooth filter must not mix the pieces.
        let mut smooth = Framebuffer::new(5, 4);
        smooth.nine_slice(&numbered(3, 3), dest, Border::all(1), Filter::Smooth, 1.0);
        assert_eq!(smooth, fb);
    }

    #[test]
    fn nine_slice_smaller_than_its_border() {
        let mut fb = Framebuffer::new(3, 2);
        let dest = Rect::new(0, 0, 2, 2);
        fb.nine_slice(&numbered(5, 5), dest, Border::all(2), Filter::Nearest, 1.0);
        // Each corner shrinks to one pixel and there is no center.
        assert_eq!(numbers(&fb), [[1, 4, 0], [16, 19, 0]]);
        for size in [0, 1] {
            let dest = Rect::new(0, 0, size, size);
            fb.nine_slice(&numbered(5, 5), dest, Border::all(2), Filter::Nearest, 1.0);
        }
    }

    #[test]
    fn nine_slice_covers_each_pixel_once() {
        let image = Framebuffer::filled(4, 4, Rgba::new(255, 255, 255, 100));
        for border in [
            Border::default(),
            Border::all(1),
            Border::all(u32::MAX),
            Border {
                left: 3,
                top: 0,
                right: 9,
                bottom: 2,
            },
        ] {
            for w in 0..10 {
                for h in 0..10 {
                    let mut fb = Framebuffer::new(12, 12);
                    let dest = Rect::new(1, 1, w, h);
                    fb.nine_slice(&image, dest, border, Filter::Nearest, 1.0);
                    for y in 0..12 {
                        for x in 0..12 {
                            let expected = if dest.contains(x, y) { 100 } else { 0 };
                            assert_eq!(fb.pget(x, y).a, expected, "{border:?} {w}x{h}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn huge_nine_slice_does_not_panic() {
        let mut fb = Framebuffer::new(4, 4);
        for x in [i32::MIN, 0, i32::MAX] {
            let dest = Rect::new(x, x, u32::MAX, u32::MAX);
            fb.nine_slice(&numbered(3, 3), dest, Border::all(1), Filter::Smooth, 1.0);
        }
        let empty = Framebuffer::new(0, 3);
        let dest = Rect::new(0, 0, 4, 4);
        fb.nine_slice(&empty, dest, Border::all(1), Filter::Smooth, 1.0);
    }
}
