//! Sharp text: the words of a page written with the terminal's own characters over its picture, where
//! the picture is too coarse to read them.

use std::collections::HashMap;

use serde_json::Value;
use te_core::cell::{Attrs, CONTINUATION, Cell, CellGrid, Color, Style, char_width};
use te_gfx::color::Palette;
use te_gfx::encode::ColorDepth;
use te_gfx::{Framebuffer, Rgba};

use crate::view::Shape;

/// Most pieces of text taken from a page.
const MOST: usize = 4000;
/// Longest piece, in characters.
const LONGEST: usize = 1000;
/// Places looked at along each edge of a piece to know the color behind it.
const SAMPLES: u32 = 48;

/// A line of text of the page, where it is on the screen, in page pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextBox {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) text: String,
    pub(crate) color: Rgba,
}

/// `rgb(1, 2, 3)` or `rgba(1, 2, 3, 0.5)`.
fn color(text: &str) -> Option<Rgba> {
    let inside = text.split_once('(')?.1.strip_suffix(')')?;
    let mut parts = inside.split(',').map(|p| p.trim().parse::<f64>().ok());
    let mut next = || parts.next().flatten().map(|v| v.clamp(0.0, 255.0) as u8);
    let (r, g, b) = (next()?, next()?, next()?);
    Some(Rgba::rgb(r, g, b))
}

fn number(value: &Value, at: usize) -> f64 {
    value[at].as_f64().unwrap_or(0.0)
}

/// The pieces of text in the answer to `DOMSnapshot.captureSnapshot` that are in a view of this size.
/// Only the page itself is read, not its frames.
pub(crate) fn read(snapshot: &Value, view: (u32, u32)) -> Vec<TextBox> {
    let document = &snapshot["documents"][0];
    let strings = &snapshot["strings"];
    let string = |index: &Value| {
        index
            .as_u64()
            .and_then(|i| strings[i as usize].as_str())
            .unwrap_or("")
    };
    let scroll = (
        document["scrollOffsetX"].as_f64().unwrap_or(0.0),
        document["scrollOffsetY"].as_f64().unwrap_or(0.0),
    );
    let layout = &document["layout"];
    let boxes = &document["textBoxes"];
    let count = boxes["layoutIndex"].as_array().map_or(0, Vec::len);
    // The text of a box is given as a place in that of its element, counted in UTF-16.
    let mut element: (u64, Vec<u16>) = (u64::MAX, Vec::new());
    let mut found = Vec::new();
    for i in 0..count {
        let Some(at) = boxes["layoutIndex"][i].as_u64() else {
            continue;
        };
        let bounds = &boxes["bounds"][i];
        let (x, y) = (number(bounds, 0) - scroll.0, number(bounds, 1) - scroll.1);
        let (width, height) = (number(bounds, 2), number(bounds, 3));
        let seen =
            x + width > 0.0 && y + height > 0.0 && x < f64::from(view.0) && y < f64::from(view.1);
        if !seen {
            continue;
        }
        let styles = &layout["styles"][at as usize];
        if string(&styles[1]) != "visible" || string(&styles[2]) == "0" {
            continue;
        }
        if element.0 != at {
            element = (
                at,
                string(&layout["text"][at as usize])
                    .encode_utf16()
                    .collect(),
            );
        }
        let start = boxes["start"][i].as_u64().unwrap_or(0) as usize;
        let length = boxes["length"][i].as_u64().unwrap_or(0) as usize;
        let start = start.min(element.1.len());
        let end = start.saturating_add(length).min(element.1.len());
        let text: String = String::from_utf16_lossy(&element.1[start..end])
            .chars()
            .map(|c| if c.is_whitespace() { ' ' } else { c })
            .filter(|c| !c.is_control())
            .take(LONGEST)
            .collect();
        if text.trim().is_empty() {
            continue;
        }
        found.push(TextBox {
            x,
            y,
            width,
            height,
            text,
            color: color(string(&styles[0])).unwrap_or(Rgba::BLACK),
        });
        if found.len() == MOST {
            break;
        }
    }
    fields(document, &string, scroll, view, &mut found);
    found
}

/// The values of the fields of forms, which are not among the text of the page. A password is never
/// written: only how long it is.
fn fields<'a>(
    document: &'a Value,
    string: &impl Fn(&'a Value) -> &'a str,
    scroll: (f64, f64),
    view: (u32, u32),
    found: &mut Vec<TextBox>,
) {
    let nodes = &document["nodes"];
    let layout = &document["layout"];
    let (Some(filled), Some(places)) = (
        nodes["inputValue"]["index"].as_array(),
        layout["nodeIndex"].as_array(),
    ) else {
        return;
    };
    for (at, node) in filled.iter().enumerate() {
        let Some(node) = node.as_u64() else {
            continue;
        };
        let attributes = nodes["attributes"][node as usize]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let kind = attributes
            .chunks_exact(2)
            .find(|pair| string(&pair[0]).eq_ignore_ascii_case("type"))
            .map_or_else(String::new, |pair| string(&pair[1]).to_ascii_lowercase());
        let written = match kind.as_str() {
            "" | "text" | "search" | "email" | "url" | "tel" | "number" | "password" | "submit"
            | "button" | "reset" => string(&nodes["inputValue"]["value"][at]),
            _ => continue,
        };
        let Some(place) = places.iter().position(|n| n.as_u64() == Some(node)) else {
            continue;
        };
        let bounds = &layout["bounds"][place];
        let (x, y) = (number(bounds, 0) - scroll.0, number(bounds, 1) - scroll.1);
        let (width, height) = (number(bounds, 2), number(bounds, 3));
        let styles = &layout["styles"][place];
        let seen =
            x + width > 0.0 && y + height > 0.0 && x < f64::from(view.0) && y < f64::from(view.1);
        // The label of a button is often among the text already.
        let there = found
            .iter()
            .any(|t| t.x >= x && t.y >= y && t.x < x + width && t.y < y + height);
        if !seen || there || written.is_empty() || string(&styles[1]) != "visible" {
            continue;
        }
        let shown = written.chars().filter(|c| !c.is_control()).take(LONGEST);
        let text: String = if kind == "password" {
            shown.map(|_| '•').collect()
        } else {
            shown.collect()
        };
        // Inside the field's border, where the color behind its text is.
        found.push(TextBox {
            x: x + 4.0,
            y: y + 3.0,
            width: (width - 8.0).max(1.0),
            height: (height - 6.0).max(height.min(8.0)),
            text,
            color: color(string(&styles[0])).unwrap_or(Rgba::BLACK),
        });
    }
}

fn brightness(c: Rgba) -> u32 {
    (2126 * u32::from(c.r) + 7152 * u32::from(c.g) + 722 * u32::from(c.b)) / 10_000
}

fn cell_color(c: Rgba, depth: ColorDepth) -> Color {
    let palette = match depth {
        ColorDepth::TrueColor => return Color::Rgb(c.r, c.g, c.b),
        ColorDepth::Palette256 => Palette::xterm256(),
        ColorDepth::Ansi16 => Palette::ansi16(),
        ColorDepth::Mono => Palette::mono(),
    };
    palette.code(palette.nearest(c))
}

/// The most common color just above and below a piece's box, and along its top, which its letters and
/// underlines seldom reach: what is behind it.
fn behind(image: &Framebuffer, view: (u32, u32), piece: &TextBox) -> Rgba {
    let across = f64::from(image.width()) / f64::from(view.0.max(1));
    let down = f64::from(image.height()) / f64::from(view.1.max(1));
    let (left, right) = (piece.x * across, (piece.x + piece.width) * across);
    let bottom = (piece.y + piece.height) * down;
    let edges = [piece.y * down - 1.0, piece.y * down + 1.0, bottom];
    // Colors alike are counted together: in a group of 32 levels of each part.
    let mut counts: HashMap<[u8; 3], (u32, Rgba)> = HashMap::new();
    for y in edges {
        for i in 0..SAMPLES {
            let x = left + (right - left) * (f64::from(i) + 0.5) / f64::from(SAMPLES);
            if let Some(pixel) = image.get(x as i32, y.max(0.0) as i32) {
                let alike = [pixel.r / 32, pixel.g / 32, pixel.b / 32];
                counts.entry(alike).or_insert((0, pixel)).0 += 1;
            }
        }
    }
    counts
        .iter()
        .max_by_key(|(alike, (count, _))| (*count, **alike))
        .map_or(Rgba::BLACK, |(_, &(_, color))| color)
}

/// The place of the page, in its pixels, that the character written on a cell of the screen came from.
/// Cells that are not here show the place under them.
pub(crate) type Places = HashMap<(u16, u16), (f64, f64)>;

/// Writes the pieces over the page, each on the row of its middle. Those much taller than a row are
/// left to the picture, which shows very large letters well enough. The cells a piece covers are
/// cleared first, so that no parts of its drawn letters are left around the written ones.
///
/// Letters of a page are not all as wide as a cell, so a piece may need more room than it has on the
/// page: what follows it on the row then moves right. Only the edge of the screen cuts a line. So that
/// a click lands on what is under the pointer on the screen, the place of the page that each written
/// cell came from is given back.
pub(crate) fn draw(
    grid: &mut CellGrid,
    shape: Shape,
    texts: &[TextBox],
    depth: ColorDepth,
    image: &Framebuffer,
) -> Places {
    let mut places = Places::new();
    // A place inside the page.
    let inside = |x: f64, y: f64| {
        (
            x.clamp(0.0, f64::from(shape.view.0.max(1) - 1)),
            y.clamp(0.0, f64::from(shape.view.1.max(1) - 1)),
        )
    };
    let across = f64::from(shape.view.0) / f64::from(shape.cols.max(1));
    let down = f64::from(shape.view.1) / f64::from(shape.rows.max(1));
    let mut rows: Vec<Vec<(&TextBox, Rgba)>> = vec![Vec::new(); usize::from(shape.rows)];
    for piece in texts {
        if piece.height < down * 0.45 || piece.height > down * 3.5 {
            continue;
        }
        let row = ((piece.y + piece.height / 2.0) / down).floor();
        if row < 0.0 || row >= f64::from(shape.rows) {
            continue;
        }
        let back = behind(image, shape.view, piece);
        rows[row as usize].push((piece, back));
        // The cells whose middle is in the box.
        let cells = |from: f64, length: f64, size: f64, most: u16| {
            let first = (from / size - 0.5).ceil().max(0.0) as u16;
            let end = ((from + length) / size + 0.5).floor().max(0.0) as u16;
            first..end.min(most)
        };
        for row in cells(piece.y, piece.height, down, shape.rows) {
            for col in cells(piece.x, piece.width, across, shape.cols) {
                write(grid, (col, shape.top + row), ' ', piece.color, back, depth);
            }
        }
    }
    for (row, mut pieces) in (0u16..).zip(rows) {
        pieces.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        // The first column free, and where the piece before ends on the page.
        let mut free = i64::MIN;
        let mut ended = f64::MIN;
        let mut spaced = true;
        for (piece, back) in pieces {
            let mut col = (piece.x / across).round() as i64;
            let middle = piece.y + piece.height / 2.0;
            if col <= free {
                // A gap on the page stays one, unless a space of the text already keeps them apart.
                let apart = piece.x - ended > across / 4.0;
                col = free + i64::from(apart && !spaced && !piece.text.starts_with(' '));
                // The cell left empty stands for the gap, wherever it was pushed to.
                if col > free && free >= 0 && free < i64::from(shape.cols) {
                    let gap = inside((ended + piece.x) / 2.0, middle);
                    places.insert((free as u16, shape.top + row), gap);
                }
            }
            let total: u32 = piece.text.chars().map(|c| u32::from(char_width(c))).sum();
            let mut before = 0;
            for c in piece.text.chars() {
                let size = i64::from(char_width(c));
                if col + size > i64::from(shape.cols) {
                    break;
                }
                if col >= 0 && size > 0 {
                    // The character's own middle on the page.
                    let part = (f64::from(before) + size as f64 / 2.0) / f64::from(total.max(1));
                    let at = inside(piece.x + part * piece.width, middle);
                    for cell in col..col + size {
                        places.insert((cell as u16, shape.top + row), at);
                    }
                    write(
                        grid,
                        (col as u16, shape.top + row),
                        c,
                        piece.color,
                        back,
                        depth,
                    );
                }
                col += size;
                before += size as u32;
            }
            free = col;
            ended = piece.x + piece.width;
            spaced = piece.text.ends_with(' ');
        }
    }
    places
}

/// One character of a page, in its color over what is behind.
fn write(
    grid: &mut CellGrid,
    (col, row): (u16, u16),
    c: char,
    color: Rgba,
    behind: Rgba,
    depth: ColorDepth,
) {
    let mut ink = color;
    // Ink too close to what is behind would not be read.
    if brightness(ink).abs_diff(brightness(behind)) < 90 {
        ink = if brightness(behind) > 127 {
            Rgba::BLACK
        } else {
            Rgba::WHITE
        };
    }
    let style = Style {
        fg: cell_color(ink, depth),
        bg: cell_color(behind, depth),
        attrs: Attrs::NONE,
    };
    grid.set(col, row, Cell { ch: c, style });
    if char_width(c) == 2 {
        let ch = CONTINUATION;
        grid.set(col + 1, row, Cell { ch, style });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pieces_that_need_more_room_push_what_follows() {
        let shape = Shape {
            top: 1,
            cols: 20,
            rows: 2,
            view: (140, 28),
            scale: 1.0,
            frame: (40, 8),
        };
        let piece = |x, width, text: &str| TextBox {
            x,
            y: 0.0,
            width,
            height: 14.0,
            text: text.into(),
            color: Rgba::BLACK,
        };
        let mut grid = CellGrid::new(20, 3);
        let texts = [
            piece(70.0, 28.0, "tail 界 and more than fits"),
            piece(0.0, 56.0, "narrow letters "),
            piece(57.0, 10.0, "x"),
        ];
        let white = Framebuffer::filled(140, 28, Rgba::WHITE);
        draw(&mut grid, shape, &texts, ColorDepth::TrueColor, &white);
        let row: String = (0..20)
            .filter_map(|col| grid.get(col, 1))
            .filter(|c| c.ch != CONTINUATION)
            .map(|c| c.ch)
            .collect();
        assert_eq!(row, "narrow letters x tai");
    }

    #[test]
    fn a_word_that_is_pushed_keeps_its_place_on_the_page() {
        let shape = Shape {
            top: 1,
            cols: 40,
            rows: 2,
            view: (280, 28),
            scale: 1.0,
            frame: (80, 8),
        };
        let piece = |x, width, text: &str| TextBox {
            x,
            y: 0.0,
            width,
            height: 14.0,
            text: text.into(),
            color: Rgba::BLACK,
        };
        let mut grid = CellGrid::new(40, 3);
        // Ten letters in the room of five cells, then a word after a gap: it moves five cells right.
        let texts = [piece(0.0, 35.0, "narrowness"), piece(49.0, 28.0, "next")];
        let white = Framebuffer::filled(280, 28, Rgba::WHITE);
        let places = draw(&mut grid, shape, &texts, ColorDepth::TrueColor, &white);
        // The last letter of the first word is over the middle of its own end.
        assert_eq!(places[&(9, 1)], (33.25, 7.0));
        // The gap, and the first letter of the second word.
        assert_eq!(places[&(10, 1)], (42.0, 7.0));
        assert_eq!(places[&(11, 1)], (52.5, 7.0));
        assert_eq!(places.get(&(20, 1)), None);
    }

    #[test]
    fn what_is_behind_a_piece_is_its_most_common_color() {
        let mut image = Framebuffer::filled(100, 20, Rgba::rgb(10, 20, 30));
        image.rectfill(10, 5, 20, 5, Rgba::rgb(200, 200, 200));
        let piece = TextBox {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 20.0,
            text: "x".into(),
            color: Rgba::BLACK,
        };
        assert_eq!(behind(&image, (100, 20), &piece), Rgba::rgb(10, 20, 30));
    }

    #[test]
    fn fields_are_read_and_passwords_are_not_shown() {
        let snapshot = json!({
            "strings": ["type", "password", "secret", "rgb(0, 0, 0)", "visible", "name"],
            "documents": [{
                "nodes": {
                    "attributes": [[0, 1], []],
                    "inputValue": { "index": [0, 1], "value": [2, 5] },
                },
                "layout": {
                    "nodeIndex": [0, 1],
                    "bounds": [[0, 0, 100, 20], [0, 30, 100, 20]],
                    "styles": [[3, 4], [3, 4]],
                },
            }],
        });
        let texts: Vec<String> = read(&snapshot, (800, 600))
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(texts, ["••••••", "name"]);
    }

    #[test]
    fn the_text_in_view_is_read_with_its_color() {
        let snapshot = json!({
            "strings": ["héllo wörld", "rgb(1, 2, 3)", "visible", "hidden"],
            "documents": [{
                "scrollOffsetX": 0.0, "scrollOffsetY": 100.0,
                "layout": { "text": [0, 0], "styles": [[1, 2], [1, 3]] },
                "textBoxes": {
                    "layoutIndex": [0, 0, 1],
                    "bounds": [[8, 104, 40, 16], [8, 900, 40, 16], [8, 104, 40, 16]],
                    "start": [6, 0, 0],
                    "length": [50, 5, 5],
                },
            }],
        });
        let texts = read(&snapshot, (800, 600));
        assert_eq!(
            texts,
            [TextBox {
                x: 8.0,
                y: 4.0,
                width: 40.0,
                height: 16.0,
                text: "wörld".into(),
                color: Rgba::rgb(1, 2, 3),
            }]
        );
        assert!(read(&json!({}), (800, 600)).is_empty());
        assert_eq!(color("rgba(4, 5, 6, 0.5)"), Some(Rgba::rgb(4, 5, 6)));
        assert_eq!(color("red"), None);
    }
}
