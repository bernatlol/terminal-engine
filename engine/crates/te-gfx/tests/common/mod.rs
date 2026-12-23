//! A picture used by the reference-image and speed tests.

use te_gfx::{Framebuffer, Rgba};

/// Width of [`scene`].
pub const WIDTH: u32 = 320;
/// Height of [`scene`].
pub const HEIGHT: u32 = 256;

/// Gradients, round and slanted edges, thin lines and text: what tells encoders apart.
pub fn scene() -> Framebuffer {
    let pixels = (0..WIDTH * HEIGHT)
        .map(|i| {
            let (x, y) = (i % WIDTH, i / WIDTH);
            Rgba::rgb(
                (20 + x * 90 / WIDTH) as u8,
                (30 + y * 60 / HEIGHT) as u8,
                (90 + y * 140 / HEIGHT) as u8,
            )
        })
        .collect();
    let mut fb = Framebuffer::from_pixels(WIDTH, HEIGHT, pixels).unwrap();
    fb.circfill(84, 80, 56, Rgba::rgb(250, 200, 60));
    fb.circfill(104, 68, 44, Rgba::rgb(240, 90, 50));
    fb.trifill(170, 230, 250, 40, 310, 230, Rgba::rgb(40, 190, 130));
    fb.rectfill(30, 160, 120, 60, Rgba::new(255, 255, 255, 110));
    for i in 0..6 {
        fb.line(0, 250 - i * 12, 319, 150 - i * 4, Rgba::WHITE, true);
    }
    fb.circ(250, 60, 40, Rgba::rgb(255, 255, 255));
    fb.pixel_text(12, 12, "Terminal\nEngine", Rgba::WHITE, 3);
    fb
}
