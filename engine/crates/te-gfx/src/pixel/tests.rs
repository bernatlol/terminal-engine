//! Each protocol, encoded and read back.

use super::*;
use crate::Rgba;

fn options() -> PictureOptions {
    PictureOptions {
        cells: (7, 3),
        colors: 256,
        dither: Dither::None,
    }
}

/// Blocks of a few flat colors, with a transparent corner.
fn flat(width: u32, height: u32) -> Framebuffer {
    let mut image = Framebuffer::filled(width, height, Rgba::rgb(255, 0, 0));
    image.rectfill(0, 0, width / 2, height / 2, Rgba::rgb(0, 255, 0));
    image.rectfill(3, 3, width / 3, height, Rgba::rgb(0, 0, 255));
    image.set(width as i32 - 1, 0, Rgba::TRANSPARENT);
    image
}

/// A smooth picture with far more than 256 colors.
fn smooth(width: u32, height: u32) -> Framebuffer {
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            Rgba::rgb(
                (x * 255 / width) as u8,
                (y * 255 / height) as u8,
                (255 - x * 255 / width) as u8,
            )
        })
        .collect();
    Framebuffer::from_pixels(width, height, pixels).unwrap()
}

/// The picture as it should look: over black.
fn on_black(image: &Framebuffer) -> Framebuffer {
    let mut out = Framebuffer::filled(image.width(), image.height(), Rgba::BLACK);
    out.blit(image, 0, 0);
    out
}

fn sequence(protocol: Protocol, image: &Framebuffer, options: &PictureOptions) -> Vec<u8> {
    let mut out = Vec::new();
    encode(protocol, image, options, &mut out);
    out
}

/// Root mean square difference per channel.
fn difference(a: &Framebuffer, b: &Framebuffer) -> f64 {
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    let sum: f64 = a
        .pixels()
        .iter()
        .zip(b.pixels())
        .flat_map(|(p, q)| {
            [(p.r, q.r), (p.g, q.g), (p.b, q.b)].map(|(a, b)| (f64::from(a) - f64::from(b)).powi(2))
        })
        .sum();
    (sum / (a.pixels().len() * 3) as f64).sqrt()
}

#[test]
fn sixel_gives_back_every_pixel_of_a_picture_with_few_colors() {
    // Sizes that are and are not whole bands of 6 rows.
    for (w, h) in [(1, 1), (7, 6), (40, 13), (123, 60), (300, 5)] {
        let image = flat(w, h);
        let data = sequence(Protocol::Sixel, &image, &options());
        assert!(data.is_ascii());
        let read = decode::sixel(&data).unwrap();
        // Primary colors survive the percentages exactly.
        assert_eq!(read, on_black(&image), "{w} x {h}");
    }
}

#[test]
fn sixel_stays_close_to_a_smooth_picture() {
    let image = smooth(320, 201);
    for dither in Dither::ALL {
        let data = sequence(
            Protocol::Sixel,
            &image,
            &PictureOptions {
                dither,
                ..options()
            },
        );
        let read = decode::sixel(&data).unwrap();
        assert!(read.pixels().iter().all(|p| p.a == 255), "unpainted pixels");
        let off = difference(&read, &image);
        assert!(off < 9.0, "{}: {off}", dither.name());
    }
    let few = sequence(
        Protocol::Sixel,
        &image,
        &PictureOptions {
            colors: 16,
            ..options()
        },
    );
    let text = String::from_utf8(few.clone()).unwrap();
    assert!(text.contains("#15;2;") && !text.contains("#16;2;"));
    assert!(difference(&decode::sixel(&few).unwrap(), &image) < 30.0);
}

#[test]
fn kitty_sends_the_picture_in_pieces_and_replaces_the_same_image() {
    // Noise does not compress: several pieces.
    let pixels = (0..200u32 * 100)
        .map(|i| {
            let v = i.wrapping_mul(2_654_435_761).to_le_bytes();
            Rgba::rgb(v[3], v[2], v[1])
        })
        .collect();
    let image = Framebuffer::from_pixels(200, 100, pixels).unwrap();
    let data = sequence(Protocol::Kitty, &image, &options());
    let text = String::from_utf8(data.clone()).unwrap();
    let pieces: Vec<&str> = text.split_terminator("\x1b\\").collect();
    assert!(pieces.len() > 3, "{}", pieces.len());
    for (i, piece) in pieces.iter().enumerate() {
        let body = piece.strip_prefix("\x1b_G").unwrap();
        let (keys, payload) = body.split_once(';').unwrap();
        assert!(payload.len() <= KITTY_CHUNK && payload.len().is_multiple_of(4));
        assert!(keys.contains("q=2"), "a reply would arrive as input");
        let last = i + 1 == pieces.len();
        assert!(keys.contains(if last { "m=0" } else { "m=1" }), "{keys}");
        assert_eq!(keys.contains("a=T"), i == 0);
    }
    let (read, keys) = decode::kitty(&data).unwrap();
    assert_eq!(read, image);
    for (key, expected) in [
        ("a", "T"),
        ("f", "100"),
        ("p", "1"),
        ("c", "7"),
        ("r", "3"),
        ("C", "1"),
    ] {
        assert_eq!(decode::value(&keys, key), Some(expected), "{key}");
    }
    assert_eq!(
        decode::value(&keys, "i"),
        Some(KITTY_IMAGE_ID.to_string().as_str())
    );
    let z: i64 = decode::value(&keys, "z").unwrap().parse().unwrap();
    assert!(
        z < i64::from(i32::MIN / 2),
        "the picture goes under backgrounds"
    );
}

#[test]
fn iterm2_sends_the_picture_sized_in_cells() {
    let image = flat(50, 31);
    let data = sequence(Protocol::Iterm2, &image, &options());
    let (read, keys) = decode::iterm2(&data).unwrap();
    assert_eq!(read, on_black(&image));
    for (key, expected) in [("inline", "1"), ("width", "7"), ("height", "3")] {
        assert_eq!(decode::value(&keys, key), Some(expected), "{key}");
    }
}

#[test]
fn empty_pictures_send_nothing() {
    for protocol in Protocol::ALL {
        for image in [Framebuffer::new(0, 0), Framebuffer::new(5, 0)] {
            assert!(sequence(protocol, &image, &options()).is_empty());
        }
    }
}

#[test]
fn broken_sequences_are_not_read() {
    let image = flat(20, 20);
    for protocol in Protocol::ALL {
        let data = sequence(protocol, &image, &options());
        for cut in [0, 1, 5, data.len() / 2, data.len() - 1] {
            let part = &data[..cut];
            assert!(decode::sixel(part).is_none());
            assert!(decode::kitty(part).is_none());
            assert!(decode::iterm2(part).is_none());
        }
    }
    assert!(decode::sixel(b"\x1bPq\"1;1;99999;99999\x1b\\").is_none());
    assert!(decode::sixel(b"\x1bPq\"1;1;4;4!4000000000~\x1b\\").is_none());
}
