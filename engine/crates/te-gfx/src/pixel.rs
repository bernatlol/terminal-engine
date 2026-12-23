//! Real pictures: the escape sequences that show a framebuffer with one of the terminal graphics
//! protocols (Sixel, Kitty or iTerm2).
//!
//! The sequences draw from the cursor position; whoever sends them places the cursor first. They do not
//! depend on the terminal answering: every answer is turned off.

mod base64;
pub mod decode;
mod quantize;
mod sixel;

use std::io::Write;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use rayon::prelude::*;
use te_core::graphics::{KITTY_IMAGE_ID, Protocol};

use crate::dither::Dither;
use crate::framebuffer::Framebuffer;

/// Most characters of data in one Kitty sequence: the limit the protocol sets.
const KITTY_CHUNK: usize = 4096;

/// Below the background colors of the cells, so that text with a background of its own stays readable
/// over the picture and cells without one let it through.
const KITTY_Z: i32 = -1_073_741_825;

/// What a picture is sent with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureOptions {
    /// Cells the picture covers: (columns, rows). Kitty and iTerm2 stretch the picture over them; Sixel
    /// draws its pixels one for one.
    pub cells: (u16, u16),
    /// Colors a Sixel picture may use (2 to 256).
    pub colors: u16,
    /// How Sixel imitates the colors it has to leave out.
    pub dither: Dither,
}

/// Appends to `out` the sequence that shows `image`, with black where it is transparent. Nothing is
/// appended for an empty picture.
pub fn encode(
    protocol: Protocol,
    image: &Framebuffer,
    options: &PictureOptions,
    out: &mut Vec<u8>,
) {
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return;
    }
    let pixels = opaque(image);
    match protocol {
        Protocol::Sixel => {
            let colors = usize::from(options.colors);
            let width = width as usize;
            let indexed = quantize::quantize(&pixels, width, colors, options.dither);
            sixel::write(&indexed, width, out);
        }
        Protocol::Kitty => {
            if let Some(png) = png(&pixels, width, height) {
                kitty(&png, options.cells, out);
            }
        }
        Protocol::Iterm2 => {
            if let Some(png) = png(&pixels, width, height) {
                iterm2(&png, options.cells, out);
            }
        }
    }
}

/// The pixels over black.
fn opaque(image: &Framebuffer) -> Vec<[u8; 3]> {
    image
        .pixels()
        .par_iter()
        .with_min_len(16 * 1024)
        .map(|p| {
            let over = |v: u8| ((u32::from(v) * u32::from(p.a) + 127) / 255) as u8;
            [over(p.r), over(p.g), over(p.b)]
        })
        .collect()
}

/// The picture as a PNG file, compressed fast rather than small.
fn png(pixels: &[[u8; 3]], width: u32, height: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Up)
        .write_image(
            pixels.as_flattened(),
            width,
            height,
            ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

/// Kitty: the file in pieces, the first of which says what to do with it: keep it under our number
/// (replacing the previous picture) and show it now, over these cells, without moving the cursor and
/// without answering.
fn kitty(png: &[u8], (cols, rows): (u16, u16), out: &mut Vec<u8>) {
    let data = base64::encode(png);
    let mut pieces = data.as_bytes().chunks(KITTY_CHUNK).peekable();
    let mut first = true;
    while let Some(piece) = pieces.next() {
        let more = u8::from(pieces.peek().is_some());
        out.extend_from_slice(b"\x1b_G");
        if first {
            let _ = write!(
                out,
                "a=T,f=100,i={KITTY_IMAGE_ID},p=1,c={cols},r={rows},z={KITTY_Z},C=1,q=2,m={more}"
            );
        } else {
            let _ = write!(out, "m={more},q=2");
        }
        out.push(b';');
        out.extend_from_slice(piece);
        out.extend_from_slice(b"\x1b\\");
        first = false;
    }
}

/// iTerm2: the whole file in one sequence, sized in cells.
fn iterm2(png: &[u8], (cols, rows): (u16, u16), out: &mut Vec<u8>) {
    let _ = write!(
        out,
        "\x1b]1337;File=inline=1;size={};width={cols};height={rows};preserveAspectRatio=0;\
         doNotMoveCursor=1:",
        png.len()
    );
    out.extend_from_slice(base64::encode(png).as_bytes());
    out.push(0x07);
}

#[cfg(test)]
mod tests;
