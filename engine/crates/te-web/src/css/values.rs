//! The properties that change how a page looks in cells, and how their values are read. A value that is
//! not understood drops its declaration, as CSS asks.

use std::sync::Arc;

use cssparser::{Parser, Token};

/// A length. What depends on the width is resolved at layout.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) enum Len {
    #[default]
    Auto,
    Px(f32),
    Percent(f32),
    /// Hundredths of the width of the screen.
    Vw(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CssColor {
    Rgb(u8, u8, u8),
    Transparent,
    Current,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Display {
    None,
    #[default]
    Inline,
    Block,
    InlineBlock,
    ListItem,
    Table,
    InlineTable,
    /// `table-header-group`, `table-row-group` and `table-footer-group`.
    RowGroup,
    HeaderGroup,
    FooterGroup,
    Row,
    Cell,
    Caption,
    /// Columns and column groups take no room of their own.
    Column,
    Flex,
    InlineFlex,
    Grid,
    Contents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WhiteSpace {
    #[default]
    Normal,
    NoWrap,
    Pre,
    PreWrap,
    PreLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Transform {
    #[default]
    None,
    Upper,
    Lower,
    Capitalize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ListStyle {
    None,
    #[default]
    Disc,
    Circle,
    Square,
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Float {
    #[default]
    None,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prop {
    Display,
    Visibility,
    Opacity,
    Color,
    Background,
    FontWeight,
    FontStyle,
    FontSize,
    Underline,
    Strike,
    TextAlign,
    TextTransform,
    TextIndent,
    WhiteSpace,
    ListStyle,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    CaptionBottom,
    BorderTop,
    BorderRight,
    BorderBottom,
    BorderLeft,
    Width,
    Height,
    MinWidth,
    MaxWidth,
    MaxHeight,
    Float,
    Clear,
    Position,
    Left,
    Top,
    OverflowHidden,
    Clipped,
    Content,
    FlexColumn,
    FlexWrap,
    FlexGrow,
    FlexBasis,
    ColumnGap,
    RowGap,
    Justify,
    GridColumns,
    GridAreas,
    GridSpan,
}

/// Where the room left over on a flex line goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Justify {
    #[default]
    Start,
    Center,
    End,
    Between,
    Around,
}

/// One column of a grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Track {
    Fixed(Len),
    /// A share of the room left over.
    Fr(f32),
    /// As wide as its contents.
    Auto,
}

/// The columns of a grid.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tracks {
    List(Vec<Track>),
    /// As many equal columns of at least this many pixels as fit.
    Fill(f32),
}

/// Most columns of a grid.
const MAX_TRACKS: usize = 24;
/// Longest text of `content`, in bytes.
const MAX_CONTENT: usize = 1024;

/// The four sides in the order of the CSS shorthands: top, right, bottom, left.
const MARGINS: [Prop; 4] = [
    Prop::MarginTop,
    Prop::MarginRight,
    Prop::MarginBottom,
    Prop::MarginLeft,
];
const PADDINGS: [Prop; 4] = [
    Prop::PaddingTop,
    Prop::PaddingRight,
    Prop::PaddingBottom,
    Prop::PaddingLeft,
];
const BORDERS: [Prop; 4] = [
    Prop::BorderTop,
    Prop::BorderRight,
    Prop::BorderBottom,
    Prop::BorderLeft,
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Val {
    Inherit,
    Initial,
    /// `unset` and `revert`: inherited properties inherit, the rest start over.
    Unset,
    Len(Len),
    Color(CssColor),
    Flag(bool),
    Display(Display),
    Align(Align),
    Space(WhiteSpace),
    Transform(Transform),
    List(ListStyle),
    Float(Float),
    /// `clear`: left, right.
    Clear(bool, bool),
    Position(Position),
    /// The text of `content`; `None` for no box. Shared by the elements it is generated for.
    Content(Option<Arc<str>>),
    Number(f32),
    Justify(Justify),
    Tracks(Option<Arc<Tracks>>),
    /// Columns of a grid an item takes; 0 for all of them.
    Span(u32),
}

/// One piece of a property value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Part {
    /// Lower case.
    Ident(String),
    Number(f32),
    Percent(f32),
    Dim(f32, String),
    Hash(String),
    Str(String),
    Func(String, Vec<Part>),
    Comma,
    Slash,
    Other,
}

/// Longest property value read.
pub(crate) const MAX_VALUE: usize = 8 * 1024;

pub(crate) fn parts(value: &str) -> Vec<Part> {
    let mut parser = Parser::new(value);
    collect(&mut parser, 0)
}

fn collect(parser: &mut Parser, depth: usize) -> Vec<Part> {
    let mut out = Vec::new();
    while let Ok(token) = parser.next().cloned() {
        if out.len() >= 256 {
            break;
        }
        out.push(match token {
            Token::Ident(name) => Part::Ident(name.to_ascii_lowercase()),
            Token::Number { value, .. } => Part::Number(value),
            Token::Percentage { unit_value, .. } => Part::Percent(unit_value * 100.0),
            Token::Dimension { value, unit, .. } => Part::Dim(value, unit.to_ascii_lowercase()),
            Token::Hash(value) | Token::IDHash(value) => Part::Hash(value.to_string()),
            Token::QuotedString(value) => Part::Str(value.to_string()),
            Token::UnquotedUrl(value) => {
                Part::Func("url".into(), vec![Part::Str(value.to_string())])
            }
            Token::Comma => Part::Comma,
            Token::Delim('/') => Part::Slash,
            Token::Function(name) => {
                let name = name.to_ascii_lowercase();
                let inner = if depth < 8 {
                    parser
                        .parse_nested_block(|p| {
                            Ok::<_, cssparser::ParseError<()>>(collect(p, depth + 1))
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                Part::Func(name, inner)
            }
            _ => Part::Other,
        });
    }
    out
}

fn length(part: &Part) -> Option<Len> {
    let finite = |v: f32| v.is_finite().then(|| v.clamp(-100_000.0, 100_000.0));
    match part {
        Part::Number(0.0) => Some(Len::Px(0.0)),
        Part::Percent(v) => finite(*v).map(Len::Percent),
        Part::Dim(v, unit) => {
            let v = finite(*v)?;
            Some(match unit.as_str() {
                "px" => Len::Px(v),
                "em" | "rem" => Len::Px(v * 16.0),
                "ex" | "ch" => Len::Px(v * 8.0),
                "pt" => Len::Px(v * 4.0 / 3.0),
                "pc" => Len::Px(v * 16.0),
                "in" => Len::Px(v * 96.0),
                "cm" => Len::Px(v * 37.8),
                "mm" => Len::Px(v * 3.78),
                "vw" => Len::Vw(v),
                _ => return None,
            })
        }
        Part::Ident(name) if name == "auto" => Some(Len::Auto),
        _ => None,
    }
}

fn channel(part: &Part, scale: f32) -> Option<u8> {
    let v = match part {
        Part::Number(v) => *v,
        Part::Percent(v) => v * scale / 100.0,
        Part::Ident(name) if name == "none" => 0.0,
        _ => return None,
    };
    Some(v.round().clamp(0.0, 255.0) as u8)
}

fn hsl(h: f32, s: f32, l: f32) -> CssColor {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let byte = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    CssColor::Rgb(byte(r), byte(g), byte(b))
}

pub(crate) fn color(part: &Part) -> Option<CssColor> {
    match part {
        Part::Ident(name) => match name.as_str() {
            "transparent" => Some(CssColor::Transparent),
            "currentcolor" => Some(CssColor::Current),
            name => cssparser::color::parse_named_color(name)
                .ok()
                .map(|(r, g, b)| CssColor::Rgb(r, g, b)),
        },
        Part::Hash(hex) => {
            let (r, g, b, a) = cssparser::color::parse_hash_color(hex.as_bytes()).ok()?;
            Some(if a < 0.1 {
                CssColor::Transparent
            } else {
                CssColor::Rgb(r, g, b)
            })
        }
        Part::Func(name, args) => {
            let values: Vec<&Part> = args
                .iter()
                .filter(|p| !matches!(p, Part::Comma | Part::Slash))
                .collect();
            let (a, b, c) = (values.first()?, values.get(1)?, values.get(2)?);
            let alpha = match values.get(3) {
                Some(Part::Number(v)) => *v,
                Some(Part::Percent(v)) => v / 100.0,
                _ => 1.0,
            };
            let color = match name.as_str() {
                "rgb" | "rgba" => {
                    CssColor::Rgb(channel(a, 255.0)?, channel(b, 255.0)?, channel(c, 255.0)?)
                }
                "hsl" | "hsla" => {
                    let h = match a {
                        Part::Number(v) => *v,
                        Part::Dim(v, unit) if unit == "deg" => *v,
                        _ => return None,
                    };
                    let percent = |p: &Part| match p {
                        Part::Percent(v) | Part::Number(v) => Some((v / 100.0).clamp(0.0, 1.0)),
                        _ => None,
                    };
                    hsl(h, percent(b)?, percent(c)?)
                }
                _ => return None,
            };
            // Mostly see-through: what is behind shows.
            Some(if alpha < 0.4 {
                CssColor::Transparent
            } else {
                color
            })
        }
        _ => None,
    }
}

fn keyword(part: &Part) -> &str {
    match part {
        Part::Ident(name) => name,
        _ => "",
    }
}

fn display(parts: &[Part]) -> Option<Display> {
    let words: Vec<&str> = parts.iter().map(keyword).collect();
    Some(match words.as_slice() {
        ["none"] => Display::None,
        ["block"] | ["flow-root"] | ["block", "flow"] | ["block", "flow-root"] => Display::Block,
        ["inline"] | ["ruby"] | ["ruby-text"] | ["ruby-base"] => Display::Inline,
        ["inline-block"] => Display::InlineBlock,
        ["list-item"] => Display::ListItem,
        ["table"] => Display::Table,
        ["inline-table"] => Display::InlineTable,
        ["table-row-group"] => Display::RowGroup,
        ["table-header-group"] => Display::HeaderGroup,
        ["table-footer-group"] => Display::FooterGroup,
        ["table-row"] => Display::Row,
        ["table-cell"] => Display::Cell,
        ["table-caption"] => Display::Caption,
        ["table-column"] | ["table-column-group"] => Display::Column,
        ["flex"] | ["-webkit-box"] | ["-webkit-flex"] => Display::Flex,
        ["inline-flex"] => Display::InlineFlex,
        ["grid"] => Display::Grid,
        ["inline-grid"] => Display::Grid,
        ["contents"] => Display::Contents,
        _ => return None,
    })
}

fn list_style(name: &str) -> Option<ListStyle> {
    Some(match name {
        "none" => ListStyle::None,
        "disc" => ListStyle::Disc,
        "circle" => ListStyle::Circle,
        "square" => ListStyle::Square,
        "decimal" | "decimal-leading-zero" => ListStyle::Decimal,
        "lower-alpha" | "lower-latin" => ListStyle::LowerAlpha,
        "upper-alpha" | "upper-latin" => ListStyle::UpperAlpha,
        "lower-roman" => ListStyle::LowerRoman,
        "upper-roman" => ListStyle::UpperRoman,
        _ => return None,
    })
}

/// A color that does not show on a light page.
fn unseen(part: &Part) -> bool {
    match color(part) {
        Some(CssColor::Transparent) => true,
        Some(CssColor::Rgb(r, g, b)) => r.min(g).min(b) >= 250,
        _ => false,
    }
}

/// Whether a `border` value draws a line: it has a style other than none, a width other than zero and a
/// color that shows.
fn border(parts: &[Part]) -> Option<bool> {
    if parts.iter().any(unseen) {
        return Some(false);
    }
    let mut styled = false;
    for part in parts {
        match part {
            Part::Ident(name) => match name.as_str() {
                "none" | "hidden" => return Some(false),
                "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset"
                | "outset" => styled = true,
                _ => {}
            },
            Part::Number(0.0) | Part::Dim(0.0, _) => return Some(false),
            _ => {}
        }
    }
    // Without a style there is no line.
    (!parts.is_empty()).then_some(styled)
}

/// The values of a shorthand of one to four sides.
fn sides<T: Clone>(values: Vec<T>) -> Option<[T; 4]> {
    let [top, right, bottom, left] = match values.as_slice() {
        [a] => [a, a, a, a],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    }
    .map(Clone::clone);
    Some([top, right, bottom, left])
}

/// One entry of a track list: `100px`, `2fr`, `auto`, `minmax(a, b)`.
fn track(part: &Part) -> Track {
    match part {
        Part::Dim(v, unit) if unit == "fr" => Track::Fr(v.clamp(0.0, 100.0)),
        Part::Func(name, args) if name == "minmax" => args
            .iter()
            .rfind(|a| !matches!(a, Part::Comma))
            .map_or(Track::Auto, track),
        part => match length(part) {
            Some(Len::Auto) | None => Track::Auto,
            Some(len) => Track::Fixed(len),
        },
    }
}

fn tracks(parts: &[Part]) -> Option<Tracks> {
    let mut list = Vec::new();
    for part in parts {
        match part {
            Part::Func(name, args) if name == "repeat" => {
                let comma = args.iter().position(|a| matches!(a, Part::Comma))?;
                let (count, rest) = (args.first()?, &args[comma + 1..]);
                match count {
                    Part::Number(n) => {
                        for _ in 0..(*n as usize).min(MAX_TRACKS) {
                            list.extend(rest.iter().map(track).take(MAX_TRACKS));
                        }
                    }
                    // `auto-fill` and `auto-fit`: as many as fit.
                    _ => {
                        let least = match rest.first()? {
                            Part::Func(name, args) if name == "minmax" => args.first()?,
                            part => part,
                        };
                        return match length(least)? {
                            Len::Px(v) => Some(Tracks::Fill(v.max(8.0))),
                            _ => None,
                        };
                    }
                }
            }
            // Names of lines.
            Part::Other => {}
            part => list.push(track(part)),
        }
        if list.len() > MAX_TRACKS {
            list.truncate(MAX_TRACKS);
        }
    }
    (!list.is_empty()).then_some(Tracks::List(list))
}

/// The columns of `grid-column`: `1 / -1`, `span 2`, `2 / 4`.
fn column_span(parts: &[Part]) -> Option<u32> {
    let slash = parts.iter().position(|p| matches!(p, Part::Slash));
    let (from, to) = match slash {
        Some(at) => (&parts[..at], &parts[at + 1..]),
        None => (parts, &parts[..0]),
    };
    let span = |side: &[Part]| match side {
        [Part::Ident(word), Part::Number(n)] if word == "span" => Some(*n as u32),
        _ => None,
    };
    if let Some(n) = span(from).or_else(|| span(to)) {
        return Some(n.clamp(1, MAX_TRACKS as u32));
    }
    match (from, to) {
        ([Part::Number(_)], [Part::Number(end)]) if *end < 0.0 => Some(0),
        ([Part::Number(a)], [Part::Number(b)]) => {
            Some((b - a).clamp(1.0, MAX_TRACKS as f32) as u32)
        }
        _ => Some(1),
    }
}

/// The declarations that `name: value` stands for, shorthands spread out. Nothing for a property that is
/// not used or a value that is not understood.
pub(crate) fn declare(name: &str, value: &str, out: &mut Vec<(Prop, Val)>) {
    if value.len() > MAX_VALUE {
        return;
    }
    let parts = parts(value);
    let Some(first) = parts.first() else {
        return;
    };
    let global = match keyword(first) {
        "inherit" => Some(Val::Inherit),
        "initial" => Some(Val::Initial),
        "unset" | "revert" | "revert-layer" => Some(Val::Unset),
        _ => None,
    };
    if let Some(global) = global.filter(|_| parts.len() == 1) {
        for &prop in longhands(name) {
            out.push((prop, global.clone()));
        }
        return;
    }
    let word = keyword(first);
    let mut push = |prop: Prop, value: Option<Val>| {
        if let Some(value) = value {
            out.push((prop, value));
        }
    };
    let flag = |yes: &[&str], no: &[&str]| {
        if yes.contains(&word) {
            Some(Val::Flag(true))
        } else {
            no.contains(&word).then_some(Val::Flag(false))
        }
    };
    let len = || length(first).map(Val::Len);
    // `none` for a maximum is no maximum.
    let limit = || {
        if word == "none" {
            Some(Val::Len(Len::Auto))
        } else {
            len()
        }
    };
    match name {
        "display" => push(Prop::Display, display(&parts).map(Val::Display)),
        "visibility" => push(
            Prop::Visibility,
            flag(&["visible"], &["hidden", "collapse"]),
        ),
        // Only "cannot be seen at all" matters.
        "opacity" => {
            let v = match first {
                Part::Number(v) => Some(*v),
                Part::Percent(v) => Some(v / 100.0),
                _ => None,
            };
            push(Prop::Opacity, v.map(|v| Val::Flag(v > 0.01)));
        }
        "color" => push(Prop::Color, color(first).map(Val::Color)),
        "background-color" => push(Prop::Background, color(first).map(Val::Color)),
        "background" => {
            // The color may stand anywhere in the last layer. A shorthand without one clears it.
            let found = parts.iter().rev().find_map(color);
            let understood = found.is_some()
                || parts.iter().any(|p| {
                    matches!(p, Part::Func(n, _) if n == "url" || n.ends_with("gradient"))
                        || keyword(p) == "none"
                });
            if understood {
                push(
                    Prop::Background,
                    Some(Val::Color(found.unwrap_or(CssColor::Transparent))),
                );
            }
        }
        "font-weight" => {
            let bold = match first {
                Part::Number(v) => Some(Val::Flag(*v >= 600.0)),
                _ => flag(&["bold", "bolder"], &["normal", "lighter"]),
            };
            push(Prop::FontWeight, bold);
        }
        "font-style" => push(Prop::FontStyle, flag(&["italic", "oblique"], &["normal"])),
        // Only text made invisible by its size matters.
        "font-size" => {
            // Relative sizes such as 1em or 100% are only nothing when they are zero.
            let visible = match first {
                Part::Number(v) => Some(*v > 1.0),
                Part::Dim(v, unit) if matches!(&**unit, "px" | "pt") => Some(*v > 1.0),
                Part::Percent(v) | Part::Dim(v, _) => Some(*v > 0.0),
                Part::Ident(_) => Some(true),
                _ => None,
            };
            push(Prop::FontSize, visible.map(Val::Flag));
        }
        "font" => {
            let words: Vec<&str> = parts.iter().map(keyword).collect();
            let weight = parts
                .iter()
                .any(|p| matches!(p, Part::Number(v) if *v >= 600.0))
                || words.iter().any(|w| matches!(*w, "bold" | "bolder"));
            // A font shorthand names at least a size and a family.
            if parts.len() >= 2 {
                push(Prop::FontWeight, Some(Val::Flag(weight)));
                push(
                    Prop::FontStyle,
                    Some(Val::Flag(
                        words.iter().any(|w| matches!(*w, "italic" | "oblique")),
                    )),
                );
            }
        }
        "text-decoration" | "text-decoration-line" => {
            let words: Vec<&str> = parts.iter().map(keyword).collect();
            let known = ["none", "underline", "line-through", "overline"];
            if words.iter().any(|w| known.contains(w)) {
                push(
                    Prop::Underline,
                    Some(Val::Flag(words.contains(&"underline"))),
                );
                push(
                    Prop::Strike,
                    Some(Val::Flag(words.contains(&"line-through"))),
                );
            }
        }
        "text-align" => {
            let align = match word {
                "left" | "start" | "justify" => Some(Align::Left),
                "center" | "-webkit-center" | "-moz-center" => Some(Align::Center),
                "right" | "end" => Some(Align::Right),
                _ => None,
            };
            push(Prop::TextAlign, align.map(Val::Align));
        }
        "text-transform" => {
            let transform = match word {
                "none" => Some(Transform::None),
                "uppercase" => Some(Transform::Upper),
                "lowercase" => Some(Transform::Lower),
                "capitalize" => Some(Transform::Capitalize),
                _ => None,
            };
            push(Prop::TextTransform, transform.map(Val::Transform));
        }
        "text-indent" => push(Prop::TextIndent, len()),
        "white-space" => {
            let words: Vec<&str> = parts.iter().map(keyword).collect();
            let space = match words.as_slice() {
                ["normal"] => Some(WhiteSpace::Normal),
                ["nowrap"] => Some(WhiteSpace::NoWrap),
                ["pre"] => Some(WhiteSpace::Pre),
                ["pre-wrap"] | ["break-spaces"] => Some(WhiteSpace::PreWrap),
                ["pre-line"] => Some(WhiteSpace::PreLine),
                _ => None,
            };
            push(Prop::WhiteSpace, space.map(Val::Space));
        }
        "list-style-type" => push(Prop::ListStyle, list_style(word).map(Val::List)),
        "list-style" => push(
            Prop::ListStyle,
            parts
                .iter()
                .find_map(|p| list_style(keyword(p)))
                .map(Val::List),
        ),
        "margin" | "padding" => {
            let props = if name == "margin" { MARGINS } else { PADDINGS };
            let values: Option<Vec<Len>> = parts.iter().map(length).collect();
            if let Some(values) = values.and_then(sides) {
                for (prop, value) in props.into_iter().zip(values) {
                    push(prop, Some(Val::Len(value)));
                }
            }
        }
        "margin-top" => push(Prop::MarginTop, len()),
        "margin-right" | "margin-inline-end" => push(Prop::MarginRight, len()),
        "margin-bottom" => push(Prop::MarginBottom, len()),
        "margin-left" | "margin-inline-start" => push(Prop::MarginLeft, len()),
        "margin-block" | "margin-inline" | "padding-block" | "padding-inline" => {
            let values: Option<Vec<Len>> = parts.iter().map(length).collect();
            let props = match name {
                "margin-block" => (Prop::MarginTop, Prop::MarginBottom),
                "margin-inline" => (Prop::MarginLeft, Prop::MarginRight),
                "padding-block" => (Prop::PaddingTop, Prop::PaddingBottom),
                _ => (Prop::PaddingLeft, Prop::PaddingRight),
            };
            if let Some(values) = values.filter(|v| (1..=2).contains(&v.len())) {
                push(props.0, Some(Val::Len(values[0])));
                push(props.1, Some(Val::Len(values[values.len() - 1])));
            }
        }
        "padding-top" => push(Prop::PaddingTop, len()),
        "padding-right" | "padding-inline-end" => push(Prop::PaddingRight, len()),
        "padding-bottom" => push(Prop::PaddingBottom, len()),
        "padding-left" | "padding-inline-start" => push(Prop::PaddingLeft, len()),
        "border" => {
            let value = border(&parts);
            for prop in BORDERS {
                push(prop, value.map(Val::Flag));
            }
        }
        "border-top" => push(Prop::BorderTop, border(&parts).map(Val::Flag)),
        "border-right" => push(Prop::BorderRight, border(&parts).map(Val::Flag)),
        "border-bottom" => push(Prop::BorderBottom, border(&parts).map(Val::Flag)),
        "border-left" => push(Prop::BorderLeft, border(&parts).map(Val::Flag)),
        "border-color" => {
            if parts.len() == 1 && unseen(first) {
                for prop in BORDERS {
                    push(prop, Some(Val::Flag(false)));
                }
            }
        }
        "caption-side" => push(Prop::CaptionBottom, flag(&["bottom"], &["top"])),
        "border-style" => {
            let values: Vec<bool> = parts
                .iter()
                .map(|p| !matches!(keyword(p), "none" | "hidden"))
                .collect();
            if let Some(values) = sides(values) {
                for (prop, value) in BORDERS.into_iter().zip(values) {
                    push(prop, Some(Val::Flag(value)));
                }
            }
        }
        "width" => push(Prop::Width, len()),
        "height" => push(Prop::Height, len()),
        "min-width" => push(Prop::MinWidth, limit()),
        "max-width" => push(Prop::MaxWidth, limit()),
        "max-height" => push(Prop::MaxHeight, limit()),
        "float" => {
            let float = match word {
                "none" => Some(Float::None),
                "left" | "inline-start" => Some(Float::Left),
                "right" | "inline-end" => Some(Float::Right),
                _ => None,
            };
            push(Prop::Float, float.map(Val::Float));
        }
        "clear" => {
            let clear = match word {
                "none" => Some(Val::Clear(false, false)),
                "left" | "inline-start" => Some(Val::Clear(true, false)),
                "right" | "inline-end" => Some(Val::Clear(false, true)),
                "both" => Some(Val::Clear(true, true)),
                _ => None,
            };
            push(Prop::Clear, clear);
        }
        "position" => {
            let position = match word {
                "static" => Some(Position::Static),
                "relative" => Some(Position::Relative),
                "absolute" => Some(Position::Absolute),
                "fixed" => Some(Position::Fixed),
                "sticky" | "-webkit-sticky" => Some(Position::Sticky),
                _ => None,
            };
            push(Prop::Position, position.map(Val::Position));
        }
        "left" => push(Prop::Left, len()),
        "top" => push(Prop::Top, len()),
        "overflow" | "overflow-x" | "overflow-y" => push(
            Prop::OverflowHidden,
            flag(&["hidden", "clip"], &["visible", "auto", "scroll"]),
        ),
        // The usual ways of hiding text from the eye and not from screen readers.
        "clip" => {
            let tiny = matches!(first, Part::Func(n, args) if n == "rect"
                && args.iter().filter(|a| !matches!(a, Part::Comma))
                    .all(|a| matches!(a, Part::Number(v) | Part::Dim(v, _) if *v <= 1.0)));
            push(Prop::Clipped, Some(Val::Flag(tiny)));
        }
        "clip-path" => {
            let all = matches!(first, Part::Func(n, args) if n == "inset"
                && matches!(args.first(), Some(Part::Percent(v)) if *v >= 50.0));
            push(Prop::Clipped, Some(Val::Flag(all)));
        }
        "content" => {
            let content = if matches!(word, "none" | "normal") {
                Some(None)
            } else {
                // Strings only: counters, images and attributes are not shown.
                let mut text = String::new();
                let mut any = false;
                for part in &parts {
                    match part {
                        Part::Str(s) => {
                            text.push_str(s);
                            any = true;
                        }
                        // What follows the slash is for screen readers.
                        Part::Slash => break,
                        _ => {}
                    }
                }
                // Generated text stands for an icon or a short label: a long one is cut.
                let mut end = MAX_CONTENT.min(text.len());
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                any.then_some(Some(Arc::from(&text[..end])))
            };
            push(Prop::Content, content.map(Val::Content));
        }
        "flex-direction" => push(
            Prop::FlexColumn,
            flag(&["column", "column-reverse"], &["row", "row-reverse"]),
        ),
        "flex-wrap" => push(Prop::FlexWrap, flag(&["wrap", "wrap-reverse"], &["nowrap"])),
        "flex-flow" => {
            for part in &parts {
                match keyword(part) {
                    "column" | "column-reverse" => push(Prop::FlexColumn, Some(Val::Flag(true))),
                    "row" | "row-reverse" => push(Prop::FlexColumn, Some(Val::Flag(false))),
                    "wrap" | "wrap-reverse" => push(Prop::FlexWrap, Some(Val::Flag(true))),
                    "nowrap" => push(Prop::FlexWrap, Some(Val::Flag(false))),
                    _ => {}
                }
            }
        }
        "flex-grow" => {
            if let Part::Number(v) = first {
                push(Prop::FlexGrow, Some(Val::Number(v.clamp(0.0, 1000.0))));
            }
        }
        "flex-basis" => push(Prop::FlexBasis, len()),
        "flex" => {
            let (grow, basis) = match parts.as_slice() {
                [only] if keyword(only) == "none" => (0.0, Len::Auto),
                [only] if keyword(only) == "auto" => (1.0, Len::Auto),
                [Part::Number(grow)] => (*grow, Len::Px(0.0)),
                [Part::Number(grow), rest @ ..] => {
                    let basis = match rest.last() {
                        // A second number is how it shrinks.
                        Some(Part::Number(v)) if *v != 0.0 => Len::Px(0.0),
                        Some(part) => length(part).unwrap_or_default(),
                        None => Len::Px(0.0),
                    };
                    (*grow, basis)
                }
                [only] => match length(only) {
                    Some(basis) => (1.0, basis),
                    None => return,
                },
                _ => return,
            };
            push(Prop::FlexGrow, Some(Val::Number(grow.clamp(0.0, 1000.0))));
            push(Prop::FlexBasis, Some(Val::Len(basis)));
        }
        "column-gap" | "grid-column-gap" => push(Prop::ColumnGap, len()),
        "row-gap" | "grid-row-gap" => push(Prop::RowGap, len()),
        "gap" | "grid-gap" => {
            let values: Option<Vec<Len>> = parts.iter().map(length).collect();
            if let Some(values) = values.filter(|v| (1..=2).contains(&v.len())) {
                push(Prop::RowGap, Some(Val::Len(values[0])));
                push(Prop::ColumnGap, Some(Val::Len(values[values.len() - 1])));
            }
        }
        "justify-content" => {
            let justify = match word {
                "flex-start" | "start" | "left" | "normal" => Some(Justify::Start),
                "center" => Some(Justify::Center),
                "flex-end" | "end" | "right" => Some(Justify::End),
                "space-between" => Some(Justify::Between),
                "space-around" | "space-evenly" => Some(Justify::Around),
                _ => None,
            };
            push(Prop::Justify, justify.map(Val::Justify));
        }
        "grid-template-columns" => {
            let value = tracks(&parts).map(Arc::new);
            if value.is_some() || word == "none" {
                push(Prop::GridColumns, Some(Val::Tracks(value)));
            }
        }
        "grid-template-areas" => push(Prop::GridAreas, Some(Val::Flag(word != "none"))),
        "grid-template" => {
            if parts.iter().any(|p| matches!(p, Part::Str(_))) {
                push(Prop::GridAreas, Some(Val::Flag(true)));
            } else if let Some(at) = parts.iter().position(|p| matches!(p, Part::Slash)) {
                let value = tracks(&parts[at + 1..]).map(Arc::new);
                push(Prop::GridColumns, Some(Val::Tracks(value)));
            }
        }
        "grid-column" => push(Prop::GridSpan, column_span(&parts).map(Val::Span)),
        _ => {}
    }
}

/// The properties a name sets, for the keywords that apply to all of them.
fn longhands(name: &str) -> &'static [Prop] {
    match name {
        "display" => &[Prop::Display],
        "visibility" => &[Prop::Visibility],
        "color" => &[Prop::Color],
        "caption-side" => &[Prop::CaptionBottom],
        "background" | "background-color" => &[Prop::Background],
        "font" => &[Prop::FontWeight, Prop::FontStyle],
        "font-weight" => &[Prop::FontWeight],
        "font-style" => &[Prop::FontStyle],
        "text-decoration" | "text-decoration-line" => &[Prop::Underline, Prop::Strike],
        "text-align" => &[Prop::TextAlign],
        "text-transform" => &[Prop::TextTransform],
        "white-space" => &[Prop::WhiteSpace],
        "list-style" | "list-style-type" => &[Prop::ListStyle],
        "margin" => &MARGINS,
        "padding" => &PADDINGS,
        "border" | "border-style" => &BORDERS,
        "margin-top" => &[Prop::MarginTop],
        "margin-bottom" => &[Prop::MarginBottom],
        "margin-left" => &[Prop::MarginLeft],
        "margin-right" => &[Prop::MarginRight],
        "padding-left" => &[Prop::PaddingLeft],
        "width" => &[Prop::Width],
        "height" => &[Prop::Height],
        "max-width" => &[Prop::MaxWidth],
        "float" => &[Prop::Float],
        "position" => &[Prop::Position],
        "flex-direction" => &[Prop::FlexColumn],
        "flex-wrap" => &[Prop::FlexWrap],
        "justify-content" => &[Prop::Justify],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(name: &str, value: &str) -> Vec<(Prop, Val)> {
        let mut out = Vec::new();
        declare(name, value, &mut out);
        out
    }

    #[test]
    fn colors() {
        let rgb = |v: &str| color(&parts(v)[0]);
        assert_eq!(rgb("red"), Some(CssColor::Rgb(255, 0, 0)));
        assert_eq!(rgb("#f60"), Some(CssColor::Rgb(255, 102, 0)));
        assert_eq!(rgb("#f6f6ef"), Some(CssColor::Rgb(246, 246, 239)));
        assert_eq!(rgb("rgb(1, 2, 3)"), Some(CssColor::Rgb(1, 2, 3)));
        assert_eq!(rgb("rgb(100% 0% 0% / 50%)"), Some(CssColor::Rgb(255, 0, 0)));
        assert_eq!(rgb("rgba(0,0,0,0)"), Some(CssColor::Transparent));
        assert_eq!(rgb("hsl(120, 100%, 25%)"), Some(CssColor::Rgb(0, 128, 0)));
        assert_eq!(rgb("banana"), None);
    }

    #[test]
    fn shorthands() {
        let margin = of("margin", "0 auto 1em");
        assert_eq!(
            margin,
            [
                (Prop::MarginTop, Val::Len(Len::Px(0.0))),
                (Prop::MarginRight, Val::Len(Len::Auto)),
                (Prop::MarginBottom, Val::Len(Len::Px(16.0))),
                (Prop::MarginLeft, Val::Len(Len::Auto)),
            ]
        );
        assert_eq!(
            of("border-bottom", "1px solid #aaa"),
            [(Prop::BorderBottom, Val::Flag(true))]
        );
        assert_eq!(
            of("border-bottom", "0"),
            [(Prop::BorderBottom, Val::Flag(false))]
        );
        assert_eq!(of("border", "none").len(), 4);
        assert_eq!(
            of("background", "url(x.png) no-repeat #000"),
            [(Prop::Background, Val::Color(CssColor::Rgb(0, 0, 0)))]
        );
        assert_eq!(of("width", "calc(100% - 2px)"), []);
        assert_eq!(of("display", "sideways"), []);
        assert_eq!(of("color", "inherit"), [(Prop::Color, Val::Inherit)]);
        assert_eq!(
            of("content", "\"a\" \"b\" / 'c'"),
            [(Prop::Content, Val::Content(Some("ab".into())))]
        );
        assert_eq!(
            of("clip", "rect(0 0 0 0)"),
            [(Prop::Clipped, Val::Flag(true))]
        );
    }

    #[test]
    fn flex_and_grid_values() {
        assert_eq!(
            of("flex", "1"),
            [
                (Prop::FlexGrow, Val::Number(1.0)),
                (Prop::FlexBasis, Val::Len(Len::Px(0.0))),
            ]
        );
        assert_eq!(of("flex", "0 0 160px")[1].1, Val::Len(Len::Px(160.0)));
        assert_eq!(
            of("grid-column", "1 / -1"),
            [(Prop::GridSpan, Val::Span(0))]
        );
        assert_eq!(
            of("grid-column", "span 2"),
            [(Prop::GridSpan, Val::Span(2))]
        );
        assert_eq!(
            tracks(&parts("10em minmax(0, 1fr) repeat(2, auto)")),
            Some(Tracks::List(vec![
                Track::Fixed(Len::Px(160.0)),
                Track::Fr(1.0),
                Track::Auto,
                Track::Auto,
            ]))
        );
        assert_eq!(
            tracks(&parts("repeat(auto-fill, minmax(200px, 1fr))")),
            Some(Tracks::Fill(200.0))
        );
        // Huge repeats stay bounded.
        let Some(Tracks::List(list)) = tracks(&parts("repeat(1000000, 1px 2px)")) else {
            panic!("not a list");
        };
        assert_eq!(list.len(), MAX_TRACKS);
    }
}
