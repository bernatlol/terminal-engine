//! Sixel: the picture is sent in bands of 6 rows of pixels. Each character of a band is a column of 6
//! pixels of one color, and a band is drawn once for each color it has.

use std::io::Write;

use rayon::prelude::*;

use super::quantize::Indexed;

/// Rows of pixels of a band.
const BAND: usize = 6;

/// Appends the sequence that draws `picture`, `width` pixels wide, from the cursor position.
pub(super) fn write(picture: &Indexed, width: usize, out: &mut Vec<u8>) {
    if width == 0 || picture.pixels.len() < width {
        return;
    }
    let height = picture.pixels.len() / width;
    // Device control string: square pixels, pixels without a color keep what they had (all of them get
    // one), then the size of the picture.
    let _ = write!(out, "\x1bP0;1;0q\"1;1;{width};{height}");
    for (i, c) in picture.palette.iter().enumerate() {
        // Sixel colors are percentages.
        let [r, g, b] = c.map(|v| (u32::from(v) * 100 + 127) / 255);
        let _ = write!(out, "#{i};2;{r};{g};{b}");
    }
    let bands: Vec<Vec<u8>> = picture.pixels[..width * height]
        .par_chunks(width * BAND)
        .map_init(|| Scratch::new(width), |scratch, rows| scratch.band(rows))
        .collect();
    for (i, band) in bands.iter().enumerate() {
        if i > 0 {
            // Next band. None after the last one: the cursor would move past the picture.
            out.push(b'-');
        }
        out.extend_from_slice(band);
    }
    out.extend_from_slice(b"\x1b\\");
}

/// Memory reused from band to band.
struct Scratch {
    width: usize,
    /// For each color, the 6 bits of each column.
    masks: Vec<u8>,
    seen: [bool; 256],
    used: Vec<u8>,
}

impl Scratch {
    fn new(width: usize) -> Self {
        Self {
            width,
            masks: vec![0; 256 * width],
            seen: [false; 256],
            used: Vec::new(),
        }
    }

    /// The band of these rows of color numbers (at most 6 rows).
    fn band(&mut self, rows: &[u8]) -> Vec<u8> {
        let width = self.width;
        for (row, line) in rows.chunks_exact(width).enumerate() {
            for (x, &color) in line.iter().enumerate() {
                let c = usize::from(color);
                if !self.seen[c] {
                    self.seen[c] = true;
                    self.used.push(color);
                }
                self.masks[c * width + x] |= 1 << row;
            }
        }
        let mut out = Vec::new();
        for (n, &color) in self.used.iter().enumerate() {
            if n > 0 {
                // Back to the left edge of the band.
                out.push(b'$');
            }
            let _ = write!(out, "#{color}");
            let c = usize::from(color);
            let masks = &mut self.masks[c * width..][..width];
            run_length(masks, &mut out);
            masks.fill(0);
            self.seen[c] = false;
        }
        self.used.clear();
        out
    }
}

/// Appends the columns, shortening repetitions and leaving out the empty ones at the end.
fn run_length(masks: &[u8], out: &mut Vec<u8>) {
    let end = masks.iter().rposition(|&m| m != 0).map_or(0, |i| i + 1);
    let mut i = 0;
    while i < end {
        let mask = masks[i];
        let count = 1 + masks[i + 1..end].iter().take_while(|&&m| m == mask).count();
        let ch = b'?' + mask;
        if count > 3 {
            let _ = write!(out, "!{count}");
            out.push(ch);
        } else {
            out.extend(std::iter::repeat_n(ch, count));
        }
        i += count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_are_shortened_and_the_empty_tail_dropped() {
        let encoded = |masks: &[u8]| {
            let mut out = Vec::new();
            run_length(masks, &mut out);
            String::from_utf8(out).unwrap()
        };
        assert_eq!(encoded(&[63, 63, 63, 63, 63, 0, 0]), "!5~");
        assert_eq!(encoded(&[1, 1, 1, 0, 32]), "@@@?_");
        assert_eq!(encoded(&[0, 0, 0, 0, 1]), "!4?@");
        assert_eq!(encoded(&[0, 0]), "");
    }

    #[test]
    fn a_small_picture_is_written_as_the_format_says() {
        // 2 x 8 pixels: red on the left, blue on the right, in one full band and a short one.
        let picture = Indexed {
            palette: vec![[255, 0, 0], [0, 0, 255]],
            pixels: [0, 1].repeat(8),
        };
        let mut out = Vec::new();
        write(&picture, 2, &mut out);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\x1bP0;1;0q\"1;1;2;8#0;2;100;0;0#1;2;0;0;100#0~$#1?~-#0B$#1?B\x1b\\"
        );
    }
}
