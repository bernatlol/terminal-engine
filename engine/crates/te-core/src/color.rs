//! Colors of pixels (images, drawing), in sRGB with 8 bits per channel.

/// An sRGB color with alpha (255 = opaque). Alpha is straight, not premultiplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rgba {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha.
    pub a: u8,
}

impl Rgba {
    /// Opaque black.
    pub const BLACK: Rgba = Rgba::rgb(0, 0, 0);
    /// Opaque white.
    pub const WHITE: Rgba = Rgba::rgb(255, 255, 255);
    /// Fully transparent.
    pub const TRANSPARENT: Rgba = Rgba::new(0, 0, 0, 0);

    /// A color with alpha.
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// An opaque color.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Parses `#rgb`, `#rrggbb` or `#rrggbbaa` (the `#` is optional).
    pub fn from_hex(text: &str) -> Option<Self> {
        let hex = text.strip_prefix('#').unwrap_or(text);
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        let single = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|v| v * 17);
        match hex.len() {
            3 => Some(Self::rgb(single(0)?, single(1)?, single(2)?)),
            6 => Some(Self::rgb(pair(0)?, pair(2)?, pair(4)?)),
            8 => Some(Self::new(pair(0)?, pair(2)?, pair(4)?, pair(6)?)),
            _ => None,
        }
    }

    /// `self` drawn over `below` (the usual "source over" blending).
    #[inline]
    pub fn over(self, below: Rgba) -> Rgba {
        match self.a {
            255 => self,
            0 => below,
            a => {
                let sa = u32::from(a);
                let da = u32::from(below.a) * (255 - sa) / 255;
                let out = sa + da;
                let mix =
                    |s: u8, d: u8| ((u32::from(s) * sa + u32::from(d) * da + out / 2) / out) as u8;
                Rgba {
                    r: mix(self.r, below.r),
                    g: mix(self.g, below.g),
                    b: mix(self.b, below.b),
                    a: out as u8,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_forms() {
        assert_eq!(Rgba::from_hex("#f00"), Some(Rgba::rgb(255, 0, 0)));
        assert_eq!(Rgba::from_hex("102030"), Some(Rgba::rgb(16, 32, 48)));
        assert_eq!(Rgba::from_hex("#10203040"), Some(Rgba::new(16, 32, 48, 64)));
        assert_eq!(Rgba::from_hex("#12345"), None);
        assert_eq!(Rgba::from_hex("#gg0000"), None);
        assert_eq!(Rgba::from_hex("#é00"), None);
    }

    #[test]
    fn blending() {
        let red = Rgba::rgb(255, 0, 0);
        assert_eq!(red.over(Rgba::BLACK), red);
        assert_eq!(Rgba::TRANSPARENT.over(red), red);
        let half_white = Rgba::new(255, 255, 255, 128);
        assert_eq!(half_white.over(Rgba::BLACK), Rgba::rgb(128, 128, 128));
        // Over a transparent pixel the color stays and only the alpha is partial.
        assert_eq!(half_white.over(Rgba::TRANSPARENT), half_white);
    }
}
