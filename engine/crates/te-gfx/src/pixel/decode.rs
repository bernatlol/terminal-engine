//! Reading the pictures back out of the sequences, to check what a terminal would show without one.
//!
//! These read what this engine writes, not everything the protocols allow.

use crate::framebuffer::{Framebuffer, MAX_SIDE};
use crate::{Rgba, io};

use super::base64;

/// The settings of a sequence, as `key=value` pairs.
pub type Keys = Vec<(String, String)>;

/// The value of `key`.
pub fn value<'a>(keys: &'a Keys, key: &str) -> Option<&'a str> {
    keys.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn keys(text: &[u8], separator: u8) -> Keys {
    text.split(|&c| c == separator)
        .filter_map(|pair| {
            let pair = std::str::from_utf8(pair).ok()?;
            let (k, v) = pair.split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

/// Reads a number at the start of `data` and moves past it.
fn number(data: &mut &[u8]) -> Option<u32> {
    let digits = data.iter().take_while(|c| c.is_ascii_digit()).count();
    let value = std::str::from_utf8(&data[..digits]).ok()?.parse().ok()?;
    *data = &data[digits..];
    Some(value)
}

/// Reads numbers separated by semicolons.
fn numbers(data: &mut &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    while let Some(n) = number(data) {
        out.push(n);
        match data.split_first() {
            Some((b';', rest)) => *data = rest,
            _ => break,
        }
    }
    out
}

/// The picture of a Sixel sequence. It must declare its size; pixels that no sixel paints are left
/// transparent.
pub fn sixel(data: &[u8]) -> Option<Framebuffer> {
    let data = data.strip_prefix(b"\x1bP")?.strip_suffix(b"\x1b\\")?;
    let start = data.iter().position(|&c| c == b'q')?;
    let mut data = &data[start + 1..];
    let (mut palette, mut color) = (vec![Rgba::BLACK; 256], Rgba::BLACK);
    let (mut x, mut y, mut repeat) = (0u32, 0u32, 1u32);
    let mut out: Option<Framebuffer> = None;
    while let Some((&first, rest)) = data.split_first() {
        data = rest;
        match first {
            b'"' => {
                let size = numbers(&mut data);
                let (w, h) = (*size.get(2)?, *size.get(3)?);
                if w > MAX_SIDE || h > MAX_SIDE {
                    return None;
                }
                out = Some(Framebuffer::new(w, h));
            }
            b'#' => {
                let n = numbers(&mut data);
                let index = *n.first()? as usize;
                if n.len() == 5 && n[1] == 2 {
                    let byte = |v: u32| ((v.min(100) * 255 + 50) / 100) as u8;
                    *palette.get_mut(index)? = Rgba::rgb(byte(n[2]), byte(n[3]), byte(n[4]));
                } else {
                    color = *palette.get(index)?;
                }
            }
            b'!' => repeat = number(&mut data)?,
            b'$' => x = 0,
            b'-' => (x, y) = (0, y + 6),
            b'?'..=b'~' => {
                let picture = out.as_mut()?;
                let mask = first - b'?';
                if x.saturating_add(repeat) > picture.width() {
                    return None;
                }
                for column in x..x + repeat {
                    for bit in 0..6 {
                        if mask >> bit & 1 != 0 {
                            picture.set(column as i32, (y + bit) as i32, color);
                        }
                    }
                }
                x += repeat;
                repeat = 1;
            }
            _ => return None,
        }
    }
    out
}

/// The picture of a Kitty transmission, in one or more sequences, and the settings of the first one.
pub fn kitty(mut data: &[u8]) -> Option<(Framebuffer, Keys)> {
    let mut settings = None;
    let mut text = Vec::new();
    loop {
        data = data.strip_prefix(b"\x1b_G")?;
        let end = data.windows(2).position(|w| w == b"\x1b\\")?;
        let sequence = &data[..end];
        data = &data[end + 2..];
        let middle = sequence.iter().position(|&c| c == b';')?;
        let these = keys(&sequence[..middle], b',');
        let more = value(&these, "m") == Some("1");
        text.extend_from_slice(&sequence[middle + 1..]);
        settings.get_or_insert(these);
        if !more {
            break;
        }
    }
    let file = base64::decode(&text)?;
    Some((io::load_bytes(&file, "kitty data").ok()?, settings?))
}

/// The picture of an iTerm2 sequence, and its settings.
pub fn iterm2(data: &[u8]) -> Option<(Framebuffer, Keys)> {
    let data = data
        .strip_prefix(b"\x1b]1337;File=")?
        .strip_suffix(b"\x07")?;
    let middle = data.iter().position(|&c| c == b':')?;
    let settings = keys(&data[..middle], b';');
    let file = base64::decode(&data[middle + 1..])?;
    let picture = io::load_bytes(&file, "iterm2 data").ok()?;
    let size = value(&settings, "size")?.parse::<usize>().ok()?;
    (size == file.len()).then_some((picture, settings))
}
