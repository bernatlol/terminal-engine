//! `color`: immutable 8-bit sRGB with alpha.

use te_core::color::Rgba;

use crate::error::{ApiError, ApiResult};

/// The constants of the module (`te.WHITE`, ...), with the CSS values.
pub const CONSTANTS: [(&str, Rgba); 12] = [
    ("BLACK", Rgba::BLACK),
    ("WHITE", Rgba::WHITE),
    ("RED", Rgba::rgb(255, 0, 0)),
    ("GREEN", Rgba::rgb(0, 128, 0)),
    ("BLUE", Rgba::rgb(0, 0, 255)),
    ("YELLOW", Rgba::rgb(255, 255, 0)),
    ("CYAN", Rgba::rgb(0, 255, 255)),
    ("MAGENTA", Rgba::rgb(255, 0, 255)),
    ("GRAY", Rgba::rgb(128, 128, 128)),
    ("ORANGE", Rgba::rgb(255, 165, 0)),
    ("PURPLE", Rgba::rgb(128, 0, 128)),
    ("TRANSPARENT", Rgba::TRANSPARENT),
];

/// The CSS color names, in alphabetical order.
#[rustfmt::skip]
const CSS: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc), ("darkred", 0x8b0000), ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22), ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080),
    ("green", 0x008000), ("greenyellow", 0xadff2f), ("grey", 0x808080), ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082), ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899), ("lightslategrey", 0x778899), ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f), ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6),
    ("purple", 0x800080), ("rebeccapurple", 0x663399), ("red", 0xff0000), ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee), ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd), ("slategray", 0x708090),
    ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

/// `color("#rrggbb")`, `color("#rrggbbaa")`, a CSS name (any case) or `"transparent"`.
pub fn color_from_name(text: &str) -> ApiResult<Rgba> {
    let unknown = || {
        ApiError::value(format!(
            "color: not a color: {text:?} (use \"#rrggbb\", \"#rrggbbaa\" or a CSS name)"
        ))
    };
    if let Some(hex) = text.strip_prefix('#') {
        if !matches!(hex.len(), 6 | 8) {
            return Err(unknown());
        }
        return Rgba::from_hex(hex).ok_or_else(unknown);
    }
    let name = text.to_ascii_lowercase();
    if name == "transparent" {
        return Ok(Rgba::TRANSPARENT);
    }
    let at = CSS
        .binary_search_by_key(&name.as_str(), |&(n, _)| n)
        .map_err(|_| unknown())?;
    let [_, r, g, b] = CSS[at].1.to_be_bytes();
    Ok(Rgba::rgb(r, g, b))
}

/// `color(r, g, b, a=255)`: whole numbers from 0 to 255.
pub fn color_from_components(r: i64, g: i64, b: i64, a: i64) -> ApiResult<Rgba> {
    let channel = |v: i64| {
        u8::try_from(v)
            .map_err(|_| ApiError::value(format!("color: components go from 0 to 255, not {v}")))
    };
    Ok(Rgba::new(
        channel(r)?,
        channel(g)?,
        channel(b)?,
        channel(a)?,
    ))
}

/// `.lerp(o, t)`, each channel rounded and kept in range.
pub fn color_lerp(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let mix = |a: u8, b: u8| {
        let v = crate::math::funcs::lerp(f64::from(a), f64::from(b), t);
        // `as` saturates, and takes a value that is not a number to 0.
        v.round() as u8
    };
    Rgba::new(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), mix(a.a, b.a))
}

/// `repr(c)`: `color(16, 20, 24, 255)`.
pub fn color_repr(c: Rgba) -> String {
    format!("color({}, {}, {}, {})", c.r, c.g, c.b, c.a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_hex_and_components() {
        assert!(CSS.is_sorted_by_key(|&(name, _)| name));
        assert_eq!(color_from_name("tomato"), Ok(Rgba::rgb(255, 99, 71)));
        assert_eq!(color_from_name("Gold"), Ok(Rgba::rgb(255, 215, 0)));
        assert_eq!(color_from_name("#101418"), Ok(Rgba::rgb(16, 20, 24)));
        assert_eq!(color_from_name("#10141880"), Ok(Rgba::new(16, 20, 24, 128)));
        assert_eq!(color_from_name("transparent"), Ok(Rgba::TRANSPARENT));
        for wrong in ["", "#fff", "101418", "#gggggg", "tomatoes"] {
            assert!(color_from_name(wrong).is_err(), "{wrong}");
        }
        assert_eq!(color_from_components(1, 2, 3, 255), Ok(Rgba::rgb(1, 2, 3)));
        assert!(color_from_components(256, 0, 0, 0).is_err());
        assert!(color_from_components(0, -1, 0, 0).is_err());
        assert_eq!(color_repr(Rgba::rgb(16, 20, 24)), "color(16, 20, 24, 255)");
        // The constants are the CSS colors of their names.
        for (name, value) in CONSTANTS {
            assert_eq!(color_from_name(&name.to_lowercase()), Ok(value), "{name}");
        }
    }

    #[test]
    fn colors_blend_by_channel() {
        let (black, white) = (Rgba::BLACK, Rgba::WHITE);
        assert_eq!(color_lerp(black, white, 0.5), Rgba::rgb(128, 128, 128));
        assert_eq!(color_lerp(black, white, 2.0), white);
        assert_eq!(color_lerp(white, black, 1.0), black);
    }
}
