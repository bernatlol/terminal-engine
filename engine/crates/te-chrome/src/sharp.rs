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
/// Most characters of the areas of several lines in view, all of them together.
const AREAS: usize = 100 * LONGEST;
/// Places looked at along each edge of a piece to know the color behind it.
const SAMPLES: u32 = 48;
/// Most things over a page that are remembered as hiding what is under them.
const COVERS: usize = 1000;
/// Most boxes in view that are looked at to know whether they are seen, of text and, apart, of fields
/// and of things that may cover others. A page can hold any number of hidden ones, and looking at each
/// takes time the screen waits for.
const EXAMINED: usize = 5 * MOST;
/// Elements looked at above one, to know whether it is seen.
const DEPTH: usize = 256;
/// The most the parts of a color may differ where nothing is drawn.
const FLAT: u8 = 6;

/// The styles of the elements that [`read`] looks at, in the order the browser is to give them.
pub(crate) const STYLES: [&str; 14] = [
    "color",
    "visibility",
    "opacity",
    "-webkit-text-fill-color",
    "background-color",
    "overflow-x",
    "overflow-y",
    "position",
    "clip-path",
    "clip",
    "-webkit-text-security",
    "line-height",
    "font-size",
    "display",
];
const COLOR: usize = 0;
const VISIBILITY: usize = 1;
const OPACITY: usize = 2;
const FILL: usize = 3;
const BACKGROUND: usize = 4;
const OVERFLOW_X: usize = 5;
const OVERFLOW_Y: usize = 6;
const POSITION: usize = 7;
const CLIP_PATH: usize = 8;
const CLIP: usize = 9;
const SECURITY: usize = 10;
const LINE_HEIGHT: usize = 11;
const FONT_SIZE: usize = 12;
const DISPLAY: usize = 13;

/// What a piece of text is of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    /// Words of the page.
    Text,
    /// The value of a field or the choice of a list.
    Field,
    /// The text of an area of several lines, which has this many lines scrolled out of sight above, or
    /// is scrolled to its end.
    Area { skip: usize, end: bool },
}

/// A line of text of the page, where it is on the screen, in page pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextBox {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) text: String,
    pub(crate) color: Rgba,
    pub(crate) kind: Kind,
}

/// The parts of `rgb(1, 2, 3)` or `rgba(1, 2, 3, 0.5)`.
fn parts(text: &str) -> Option<impl Iterator<Item = Option<f64>>> {
    let inside = text.split_once('(')?.1.strip_suffix(')')?;
    Some(inside.split(',').map(|p| p.trim().parse::<f64>().ok()))
}

fn color(text: &str) -> Option<Rgba> {
    let mut parts = parts(text)?;
    let mut next = || parts.next().flatten().map(|v| v.clamp(0.0, 255.0) as u8);
    let (r, g, b) = (next()?, next()?, next()?);
    Some(Rgba::rgb(r, g, b))
}

/// How much of what is behind a color hides, from 0 to 1. A color not understood hides all.
fn alpha(text: &str) -> f64 {
    if text == "transparent" {
        return 0.0;
    }
    parts(text)
        .and_then(|mut parts| parts.nth(3).flatten())
        .unwrap_or(1.0)
}

fn number(value: &Value, at: usize) -> f64 {
    value[at].as_f64().unwrap_or(0.0)
}

/// `12.5px` as 12.5.
fn pixels(text: &str) -> Option<f64> {
    text.strip_suffix("px")?.parse().ok()
}

/// Whether a `clip-path` leaves nothing of an element. Only the usual ways of hiding one are known.
fn cut_away(path: &str) -> bool {
    if path.starts_with("circle(0px") || path.starts_with("circle(0%") {
        return true;
    }
    let Some(inside) = path.strip_prefix("inset(") else {
        return path == "polygon(0px 0px, 0px 0px, 0px 0px)";
    };
    let inside = inside.split([')', 'r']).next().unwrap_or("");
    let sides: Vec<Option<f64>> = inside
        .split_whitespace()
        .map(|side| side.strip_suffix('%')?.parse().ok())
        .collect();
    let Some(&top) = sides.first() else {
        return false;
    };
    let right = sides.get(1).copied().unwrap_or(top);
    let bottom = sides.get(2).copied().unwrap_or(top);
    let left = sides.get(3).copied().unwrap_or(right);
    let all = |a: Option<f64>, b: Option<f64>| a.zip(b).is_some_and(|(a, b)| a + b >= 100.0);
    all(top, bottom) || all(left, right)
}

/// Whether the old `clip: rect(...)` leaves a pixel at most.
fn clipped_away(clip: &str) -> bool {
    let Some(inside) = clip.strip_prefix("rect(").and_then(|c| c.strip_suffix(')')) else {
        return false;
    };
    let sides: Vec<f64> = inside
        .split([',', ' '])
        .filter(|s| !s.is_empty())
        .filter_map(pixels)
        .collect();
    matches!(sides[..], [top, right, bottom, left] if right - left <= 1.0 || bottom - top <= 1.0)
}

/// A part of the screen, in page pixels.
#[derive(Debug, Clone, Copy)]
struct Rect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

const EVERYWHERE: Rect = Rect {
    left: f64::NEG_INFINITY,
    top: f64::NEG_INFINITY,
    right: f64::INFINITY,
    bottom: f64::INFINITY,
};

/// An opaque thing drawn over the page.
struct Cover {
    area: Rect,
    order: i64,
    node: usize,
}

/// The answer to `DOMSnapshot.captureSnapshot`.
struct Snapshot<'a> {
    strings: &'a Value,
    nodes: &'a Value,
    layout: &'a Value,
    scroll: (f64, f64),
    /// Where the layout of each node is.
    places: HashMap<usize, usize>,
    /// From left to right.
    covers: Vec<Cover>,
}

impl<'a> Snapshot<'a> {
    fn new(snapshot: &'a Value, view: (u32, u32)) -> Self {
        let document = &snapshot["documents"][0];
        let layout = &document["layout"];
        let places = layout["nodeIndex"]
            .as_array()
            .map_or_else(HashMap::new, |all| {
                all.iter()
                    .enumerate()
                    .filter_map(|(place, node)| {
                        Some((usize::try_from(node.as_u64()?).ok()?, place))
                    })
                    .collect()
            });
        let mut page = Self {
            strings: &snapshot["strings"],
            nodes: &document["nodes"],
            layout,
            scroll: (
                document["scrollOffsetX"].as_f64().unwrap_or(0.0),
                document["scrollOffsetY"].as_f64().unwrap_or(0.0),
            ),
            places,
            covers: Vec::new(),
        };
        page.covers = page.covers(view);
        page
    }

    fn string(&self, index: &Value) -> &'a str {
        index
            .as_u64()
            .and_then(|i| self.strings[i as usize].as_str())
            .unwrap_or("")
    }

    fn style(&self, place: usize, which: usize) -> &'a str {
        self.string(&self.layout["styles"][place][which])
    }

    fn bounds(&self, place: usize) -> (f64, f64, f64, f64) {
        let bounds = &self.layout["bounds"][place];
        (
            number(bounds, 0) - self.scroll.0,
            number(bounds, 1) - self.scroll.1,
            number(bounds, 2),
            number(bounds, 3),
        )
    }

    fn parent(&self, node: usize) -> Option<usize> {
        usize::try_from(self.nodes["parentIndex"][node].as_i64()?).ok()
    }

    fn name(&self, node: usize) -> &'a str {
        self.string(&self.nodes["nodeName"][node])
    }

    fn attribute(&self, node: usize, name: &str) -> Option<&'a str> {
        self.nodes["attributes"][node]
            .as_array()?
            .chunks_exact(2)
            .find(|pair| self.string(&pair[0]).eq_ignore_ascii_case(name))
            .map(|pair| self.string(&pair[1]))
    }

    /// `node` and what it is inside of, from the inside out.
    fn up(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(node), |&n| self.parent(n)).take(DEPTH)
    }

    /// The part of the screen where what the element `node` holds can be seen, or `None` if it cannot
    /// be seen anywhere: it is transparent or cut away. With `own`, what the element itself cuts off of
    /// its content counts.
    fn window(&self, node: usize, own: bool) -> Option<Rect> {
        let mut window = EVERYWHERE;
        let mut opacity = 1.0;
        // A box placed on its own is not cut by those that are not what it is placed in.
        let (mut free, mut fixed) = (false, false);
        for element in self.up(node) {
            let Some(&place) = self.places.get(&element) else {
                continue;
            };
            opacity *= self.style(place, OPACITY).parse().unwrap_or(1.0);
            let position = self.style(place, POSITION);
            let placed = matches!(position, "absolute" | "fixed");
            if cut_away(self.style(place, CLIP_PATH))
                || placed && clipped_away(self.style(place, CLIP))
            {
                return None;
            }
            if (element != node || own) && !fixed {
                free &= matches!(position, "" | "static");
                // What these two cut off is the screen, which is seen to anyway.
                let root = matches!(self.name(element), "HTML" | "BODY");
                if !free && !root {
                    let (x, y, width, height) = self.bounds(place);
                    let cuts = |which| !matches!(self.style(place, which), "" | "visible");
                    if cuts(OVERFLOW_X) {
                        window.left = window.left.max(x);
                        window.right = window.right.min(x + width);
                    }
                    if cuts(OVERFLOW_Y) {
                        window.top = window.top.max(y);
                        window.bottom = window.bottom.min(y + height);
                    }
                }
            }
            fixed |= position == "fixed";
            free |= position == "absolute";
        }
        (opacity >= 0.1).then_some(window)
    }

    /// The boxes with a background of their own that are placed over the page, in view. If there are
    /// too many, the ones painted last are kept, which are over the most.
    fn covers(&self, view: (u32, u32)) -> Vec<Cover> {
        let orders = &self.layout["paintOrders"];
        // The cheap questions first, of every box.
        let mut boxes: Vec<(i64, usize, usize)> = self
            .places
            .iter()
            .filter_map(|(&node, &place)| {
                let order = orders[place].as_i64()?;
                let background = self.style(place, BACKGROUND);
                let (x, y, width, height) = self.bounds(place);
                let opaque = !background.is_empty()
                    && alpha(background) >= 0.9
                    && self.style(place, VISIBILITY) == "visible"
                    // The bounds of one that goes over several lines hold more than it covers.
                    && self.style(place, DISPLAY) != "inline"
                    && !matches!(self.name(node), "HTML" | "BODY" | "#document");
                (opaque && in_view(view, x, y, width, height)).then_some((order, node, place))
            })
            .collect();
        boxes.sort_unstable_by(|a, b| b.cmp(a));
        let mut found: Vec<Cover> = boxes
            .into_iter()
            .take(EXAMINED)
            .filter_map(|(order, node, place)| {
                // Only what is taken out of the flow of the page, or is inside of something that is.
                let lifted = self.up(node).any(|n| {
                    self.places
                        .get(&n)
                        .is_some_and(|&p| !matches!(self.style(p, POSITION), "" | "static"))
                });
                if !lifted {
                    return None;
                }
                let window = self.window(node, false)?;
                let (x, y, width, height) = self.bounds(place);
                let area = Rect {
                    left: x.max(window.left),
                    top: y.max(window.top),
                    right: (x + width).min(window.right),
                    bottom: (y + height).min(window.bottom),
                };
                (area.left < area.right && area.top < area.bottom).then_some(Cover {
                    area,
                    order,
                    node,
                })
            })
            .take(COVERS)
            .collect();
        found.sort_by(|a, b| a.area.left.total_cmp(&b.area.left));
        found
    }

    /// Adds to `found` what is seen of a piece that is written by the node `node`, laid out at `place`.
    fn seen(&self, piece: TextBox, node: usize, place: usize, found: &mut Vec<TextBox>) {
        // A text takes its looks from the element it is in.
        let text = self.name(node) == "#text";
        let element = match self.parent(node) {
            Some(parent) if text => parent,
            _ => node,
        };
        let Some(window) = self.window(element, piece.kind == Kind::Text) else {
            return;
        };
        let middle = piece.y + piece.height / 2.0;
        if let Kind::Area { .. } = piece.kind {
            // Its lines are not known yet: what is over its middle hides all of it.
            let center = piece.x + piece.width / 2.0;
            if center < window.left
                || center >= window.right
                || middle < window.top
                || middle >= window.bottom
                || self
                    .holes(node, place, (center, center), middle)
                    .iter()
                    .any(|&(left, right)| center >= left && center < right)
            {
                return;
            }
            found.push(piece);
            return;
        }
        if middle < window.top || middle >= window.bottom {
            return;
        }
        let across = (piece.x, piece.x + piece.width);
        let holes = self.holes(node, place, across, middle);
        // The first hole that does not end before the character looked at: they only go right.
        let mut next = 0;
        let total: u32 = piece.text.chars().map(|c| u32::from(char_width(c))).sum();
        let part = |columns: u32| f64::from(columns) / f64::from(total.max(1)) * piece.width;
        // Runs of characters that are seen: where each starts, in columns, and its text.
        let mut runs: Vec<(u32, u32, String)> = Vec::new();
        let (mut before, mut open, mut hidden) = (0, false, false);
        for c in piece.text.chars() {
            let size = u32::from(char_width(c));
            let at = piece.x + part(before) + part(size) / 2.0;
            while holes.get(next).is_some_and(|&(_, right)| right <= at) {
                next += 1;
            }
            let shown = at >= window.left
                && at < window.right
                && holes.get(next).is_none_or(|&(left, _)| at < left);
            if !shown {
                (open, hidden) = (false, true);
            } else if let Some((_, end, run)) = runs.last_mut().filter(|_| open) {
                *end += size;
                run.push(c);
            } else {
                runs.push((before, before + size, c.to_string()));
                open = true;
            }
            before += size;
        }
        if !hidden {
            found.push(piece);
            return;
        }
        found.extend(
            runs.into_iter()
                .filter(|(_, _, run)| !run.trim().is_empty())
                .map(|(start, end, text)| TextBox {
                    x: piece.x + part(start),
                    width: part(end - start),
                    text,
                    ..piece
                }),
        );
    }

    /// The stretches of the row at height `y` that something covers, over what `node` writes between
    /// `from` and `to`: from left to right, and apart from one another.
    fn holes(&self, node: usize, place: usize, (from, to): (f64, f64), y: f64) -> Vec<(f64, f64)> {
        let mut holes: Vec<(f64, f64)> = Vec::new();
        let Some(order) = self.layout["paintOrders"][place].as_i64() else {
            return holes;
        };
        // What the node is inside of, found once and only if something is where it is.
        let mut around: Option<Vec<usize>> = None;
        for cover in &self.covers {
            let area = cover.area;
            if area.left > to {
                break;
            }
            if area.right <= from || cover.order <= order || y < area.top || y >= area.bottom {
                continue;
            }
            let around = around.get_or_insert_with(|| {
                let mut all: Vec<usize> = self.up(node).collect();
                all.sort_unstable();
                all
            });
            if around.binary_search(&cover.node).is_ok() {
                continue;
            }
            match holes.last_mut() {
                Some(last) if area.left <= last.1 => last.1 = last.1.max(area.right),
                _ => holes.push((area.left, area.right)),
            }
            // Nothing of it is left to see.
            if holes
                .last()
                .is_some_and(|&(left, right)| left <= from && right > to)
            {
                break;
            }
        }
        holes
    }

    /// Whether the characters of what is at `place` are to be hidden, as those of a password are.
    fn secret(&self, place: usize) -> bool {
        !matches!(self.style(place, SECURITY), "" | "none")
    }

    /// The color of the text at `place`, or `None` if it cannot be seen.
    fn ink(&self, place: usize) -> Option<Rgba> {
        if self.style(place, VISIBILITY) != "visible" {
            return None;
        }
        let fill = self.style(place, FILL);
        let written = if fill.is_empty() {
            self.style(place, COLOR)
        } else {
            fill
        };
        (alpha(written) >= 0.1).then(|| color(written).unwrap_or(Rgba::BLACK))
    }
}

/// The text to write for `written`, on one line or keeping its lines, with dots for a secret, and
/// cut after `longest` characters.
fn shown(written: impl Iterator<Item = char>, secret: bool, lines: bool, longest: usize) -> String {
    written
        .map(|c| match c {
            '\n' if lines => c,
            c if c.is_whitespace() => ' ',
            c => c,
        })
        .filter(|&c| c == '\n' || !c.is_control())
        .take(longest)
        .map(|c| if secret && c != '\n' { '•' } else { c })
        .collect()
}

/// Whether any of a box is in a view of this size.
fn in_view(view: (u32, u32), x: f64, y: f64, width: f64, height: f64) -> bool {
    x + width > 0.0 && y + height > 0.0 && x < f64::from(view.0) && y < f64::from(view.1)
}

/// The pieces of text in the answer to `DOMSnapshot.captureSnapshot` that are seen in a view of this
/// size. Only the page itself is read, not its frames.
pub(crate) fn read(snapshot: &Value, view: (u32, u32)) -> Vec<TextBox> {
    let page = Snapshot::new(snapshot, view);
    let boxes = &snapshot["documents"][0]["textBoxes"];
    let count = boxes["layoutIndex"].as_array().map_or(0, Vec::len);
    // The text of a box is given as a place in that of its element, counted in UTF-16.
    let mut element: (u64, Vec<u16>) = (u64::MAX, Vec::new());
    let mut found = Vec::new();
    let mut examined = 0;
    for i in 0..count {
        let Some(at) = boxes["layoutIndex"][i].as_u64() else {
            continue;
        };
        let bounds = &boxes["bounds"][i];
        let (x, y) = (
            number(bounds, 0) - page.scroll.0,
            number(bounds, 1) - page.scroll.1,
        );
        let (width, height) = (number(bounds, 2), number(bounds, 3));
        if !in_view(view, x, y, width, height) {
            continue;
        }
        let place = at as usize;
        let Some(color) = page.ink(place) else {
            continue;
        };
        if element.0 != at {
            element = (
                at,
                page.string(&page.layout["text"][place])
                    .encode_utf16()
                    .collect(),
            );
        }
        let start = boxes["start"][i].as_u64().unwrap_or(0) as usize;
        let length = boxes["length"][i].as_u64().unwrap_or(0) as usize;
        let start = start.min(element.1.len());
        let end = start.saturating_add(length).min(element.1.len());
        let written = String::from_utf16_lossy(&element.1[start..end]);
        let text = shown(written.chars(), page.secret(place), false, LONGEST);
        if text.trim().is_empty() {
            continue;
        }
        let piece = TextBox {
            x,
            y,
            width,
            height,
            text,
            color,
            kind: Kind::Text,
        };
        let node = page.layout["nodeIndex"][place]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok());
        match node {
            Some(node) => page.seen(piece, node, place, &mut found),
            None => found.push(piece),
        }
        examined += 1;
        if found.len() >= MOST || examined >= EXAMINED {
            break;
        }
    }
    fields(&page, view, &mut found);
    found
}

/// The values of the fields of forms and the choices of lists, which are not among the text of the
/// page. A password is never written: only how long it is.
fn fields(page: &Snapshot, view: (u32, u32), found: &mut Vec<TextBox>) {
    let text_pieces = found.len();
    // The nodes of one kind of value and the values, as indexes of the strings.
    let values = |name: &str| {
        let data = &page.nodes[name];
        data["index"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(move |(at, node)| {
                Some((usize::try_from(node.as_u64()?).ok()?, &data["value"][at]))
            })
    };
    let mut examined = 0;
    let mut add = |node: usize, written: String, kind: Kind| {
        let Some(&place) = page.places.get(&node) else {
            return;
        };
        let (x, y, width, height) = page.bounds(place);
        if !in_view(view, x, y, width, height)
            || written.is_empty()
            || found.len() >= text_pieces + MOST
            || examined >= EXAMINED
        {
            return;
        }
        examined += 1;
        // The label of a button is often among the text already.
        let there = found[..text_pieces]
            .iter()
            .any(|t| t.x >= x && t.y >= y && t.x < x + width && t.y < y + height);
        let Some(color) = page.ink(place) else {
            return;
        };
        if there {
            return;
        }
        // A list has its arrow at the right.
        let edge = if page.name(node) == "SELECT" {
            20.0
        } else {
            8.0
        };
        // Inside the field's border, where the color behind its text is.
        let piece = TextBox {
            x: x + 4.0,
            y: y + 3.0,
            width: (width - edge).max(1.0),
            height: (height - 6.0).max(height.min(8.0)),
            text: written,
            color,
            kind,
        };
        page.seen(piece, node, place, found);
    };
    let secret = |node: usize| page.places.get(&node).is_some_and(|&p| page.secret(p));
    for (node, value) in values("inputValue") {
        let kind = page
            .attribute(node, "type")
            .map_or_else(String::new, str::to_ascii_lowercase);
        if !matches!(
            kind.as_str(),
            "" | "text"
                | "search"
                | "email"
                | "url"
                | "tel"
                | "number"
                | "password"
                | "submit"
                | "button"
                | "reset"
        ) {
            continue;
        }
        let hidden = kind == "password" || secret(node);
        let written = shown(page.string(value).chars(), hidden, false, LONGEST);
        add(node, written, Kind::Field);
    }
    let mut room = AREAS;
    for (node, value) in values("textValue") {
        let Some(&place) = page.places.get(&node) else {
            continue;
        };
        let (x, y, width, height) = page.bounds(place);
        if !in_view(view, x, y, width, height) {
            continue;
        }
        // An area is written whole or not at all: a part of it would be shown in the place of what
        // it is scrolled to.
        let value = page.string(value);
        let length = value.chars().take(room + 1).count();
        if length > room {
            continue;
        }
        room -= length;
        let written = shown(value.chars(), secret(node), true, length);
        // How far it is scrolled, and how much there is to scroll over.
        let scroll = &page.layout["scrollRects"][place];
        let (top, whole) = (number(scroll, 1), number(scroll, 3));
        let visible = number(&page.layout["clientRects"][place], 3);
        let line = pixels(page.style(place, LINE_HEIGHT))
            .or_else(|| pixels(page.style(place, FONT_SIZE)).map(|size| size * 1.15))
            .unwrap_or(15.0);
        let skip = (top / line.max(1.0)).round() as usize;
        let end = top > 0.0 && top + visible >= whole - 2.0;
        add(node, written, Kind::Area { skip, end });
    }
    // The choice of each list that shows one.
    let chosen: Vec<usize> = page.nodes["optionSelected"]["index"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| usize::try_from(n.as_u64()?).ok())
        .collect();
    if chosen.is_empty() {
        return;
    }
    let mut labels: HashMap<usize, String> = chosen.iter().map(|&n| (n, String::new())).collect();
    let parents = page.nodes["parentIndex"].as_array();
    for node in 0..parents.map_or(0, Vec::len) {
        let parent = page.parent(node).and_then(|p| labels.get_mut(&p));
        if let Some(label) = parent
            && page.name(node) == "#text"
            && label.len() < LONGEST
        {
            label.push_str(page.string(&page.nodes["nodeValue"][node]));
        }
    }
    for option in chosen.into_iter().take(EXAMINED) {
        let Some(list) = page.up(option).find(|&n| page.name(n) == "SELECT") else {
            continue;
        };
        let size = page.attribute(list, "size").and_then(|s| s.parse().ok());
        if page.attribute(list, "multiple").is_some() || size.unwrap_or(1) > 1 {
            continue;
        }
        let label = page
            .attribute(option, "label")
            .or_else(|| labels.get(&option).map(String::as_str))
            .unwrap_or("");
        let written = shown(label.trim().chars(), secret(list), false, LONGEST);
        add(list, written, Kind::Field);
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`blank`] has been asked, to test that it is not on every draw.
    pub(crate) static LOOKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether the picture shows nothing where a piece of text is: then the text is not to be seen there,
/// whatever the page says of it.
pub(crate) fn blank(image: &Framebuffer, view: (u32, u32), piece: &TextBox) -> bool {
    #[cfg(test)]
    LOOKS.with(|looks| looks.set(looks.get() + 1));
    let across = f64::from(image.width()) / f64::from(view.0.max(1));
    let down = f64::from(image.height()) / f64::from(view.1.max(1));
    let left = (piece.x * across).floor().max(0.0) as i32;
    let right = (((piece.x + piece.width) * across).ceil() as i32).min(image.width() as i32);
    let top = (piece.y * down).floor().max(0.0) as i32;
    let bottom = (((piece.y + piece.height) * down).ceil() as i32).min(image.height() as i32);
    let mut range: Option<([u8; 3], [u8; 3])> = None;
    for y in top..bottom {
        for x in left..right {
            let Some(pixel) = image.get(x, y) else {
                continue;
            };
            let parts = [pixel.r, pixel.g, pixel.b];
            let (low, high) = range.get_or_insert((parts, parts));
            for i in 0..3 {
                low[i] = low[i].min(parts[i]);
                high[i] = high[i].max(parts[i]);
                if high[i] - low[i] > FLAT {
                    return false;
                }
            }
        }
    }
    range.is_some()
}

/// The lines of an area of several lines that are on a screen of `cols` by `rows` cells, one piece for
/// each row it takes there, as wide as the area so that nothing of the small letters of the picture is
/// left. An area may be any size: only what is on the screen is made.
fn area_lines(
    area: &TextBox,
    (skip, end): (usize, bool),
    (across, down): (f64, f64),
    (cols, rows): (u16, u16),
) -> Vec<TextBox> {
    // Its width and height in cells, how many of them are left of and above the screen, and how many
    // are on it.
    let wide = (area.width / across).floor().max(1.0);
    let off = (-area.x / across).floor().clamp(0.0, wide);
    let width = (wide - off).min(f64::from(cols) + 1.0) as usize;
    let tall = (area.height / down).floor().max(1.0);
    let above = (-area.y / down).floor().clamp(0.0, tall);
    let here = (tall - above).min(f64::from(rows) + 1.0) as usize;
    if width == 0 || here == 0 {
        return Vec::new();
    }
    let (wide, off_columns) = (wide as usize, off as usize);
    let mut lines = Vec::new();
    for written in area.text.split('\n') {
        let mut line = String::new();
        let mut used = 0;
        for c in written.chars() {
            let size = usize::from(char_width(c));
            if used + size > wide && used > 0 {
                // At the last space, if there is one.
                let kept = line.rfind(' ').map(|space| line.split_off(space + 1));
                lines.push(std::mem::replace(&mut line, kept.unwrap_or_default()));
                used = line.chars().map(|c| usize::from(char_width(c))).sum();
            }
            line.push(c);
            used += size;
        }
        lines.push(line);
    }
    let most = lines.len().saturating_sub(tall as usize);
    let first = if end { most } else { skip.min(most) };
    let mut lines = lines.into_iter().skip(first.saturating_add(above as usize));
    (0..here)
        .map(|row| {
            let line = lines.next().unwrap_or_default();
            // The part of the line that is on the screen, filled with spaces to the area's edge.
            let mut text = String::new();
            let (mut at, mut used) = (0, 0);
            for c in line.chars() {
                let size = usize::from(char_width(c));
                if at >= off_columns {
                    if used + size > width {
                        break;
                    }
                    text.push(c);
                    used += size;
                } else if at + size > off_columns {
                    // A wide character half off the screen.
                    text.push(' ');
                    used += 1;
                }
                at += size;
            }
            text.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
            TextBox {
                x: area.x + off * across,
                y: area.y + (above + row as f64) * down,
                width: width as f64 * across,
                height: down,
                text,
                color: area.color,
                kind: Kind::Field,
            }
        })
        .collect()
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
    let areas: Vec<TextBox> = texts
        .iter()
        .filter_map(|t| match t.kind {
            Kind::Area { skip, end } => {
                let screen = (shape.cols, shape.rows);
                Some(area_lines(t, (skip, end), (across, down), screen))
            }
            _ => None,
        })
        .flatten()
        .take(MOST)
        .collect();
    let lines = texts
        .iter()
        .filter(|t| !matches!(t.kind, Kind::Area { .. }));
    for piece in lines.chain(&areas) {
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
        let style = style(piece.color, back, depth);
        for row in cells(piece.y, piece.height, down, shape.rows) {
            for col in cells(piece.x, piece.width, across, shape.cols) {
                write(grid, (col, shape.top + row), ' ', style);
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
            let style = style(piece.color, back, depth);
            let mut before = 0;
            for c in piece.text.chars() {
                let size = i64::from(char_width(c));
                if col + size > i64::from(shape.cols) {
                    break;
                }
                if col >= 0 && size > 0 {
                    // The character's own middle on the page. That of a field is taken as one cell
                    // after another from its start, and never past its end.
                    let columns = f64::from(before) + size as f64 / 2.0;
                    let from_start = match piece.kind {
                        Kind::Text => columns / f64::from(total.max(1)) * piece.width,
                        _ => (columns * across).min(piece.width - 1.0),
                    };
                    let at = inside(piece.x + from_start, middle);
                    for cell in col..col + size {
                        places.insert((cell as u16, shape.top + row), at);
                    }
                    write(grid, (col as u16, shape.top + row), c, style);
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

/// How the characters of a page are written, in their color over what is behind.
fn style(color: Rgba, behind: Rgba, depth: ColorDepth) -> Style {
    let mut ink = color;
    // Ink too close to what is behind would not be read.
    if brightness(ink).abs_diff(brightness(behind)) < 90 {
        ink = if brightness(behind) > 127 {
            Rgba::BLACK
        } else {
            Rgba::WHITE
        };
    }
    Style {
        fg: cell_color(ink, depth),
        bg: cell_color(behind, depth),
        attrs: Attrs::NONE,
    }
}

/// One character of a page.
fn write(grid: &mut CellGrid, (col, row): (u16, u16), c: char, style: Style) {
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
            kind: Kind::Text,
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
            kind: Kind::Text,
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
            kind: Kind::Text,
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
                kind: Kind::Text,
            }]
        );
        assert!(read(&json!({}), (800, 600)).is_empty());
        assert_eq!(color("rgba(4, 5, 6, 0.5)"), Some(Rgba::rgb(4, 5, 6)));
        assert_eq!(color("red"), None);
    }

    #[test]
    fn a_huge_area_makes_only_what_is_on_the_screen() {
        let area = |x, y, width, height, text: &str| TextBox {
            x,
            y,
            width,
            height,
            text: text.into(),
            color: Rgba::BLACK,
            kind: Kind::Area {
                skip: 0,
                end: false,
            },
        };
        // Cells of 7 by 14 pixels on a screen of 20 by 4.
        let lines = |a: &TextBox| area_lines(a, (0, false), (7.0, 14.0), (20, 4));
        let huge = lines(&area(0.0, 0.0, 70_000.0, 7_000.0, "hello"));
        assert_eq!(huge.len(), 5);
        assert_eq!(huge[0].text, format!("{:21}", "hello"));
        assert!(huge.iter().all(|l| l.text.len() == 21));
        // Scrolled far left and up: the rows and columns that are on the screen are still right.
        let text = "0\n1\n2\n3\n4\nabcdefgh";
        let moved = lines(&area(-21.0, -70.0, 70_000.0, 140_000.0, text));
        assert_eq!(moved[0].text.trim_end(), "defgh");
        assert_eq!((moved[0].x, moved[0].y), (0.0, 0.0));
        // And one wholly off it makes nothing.
        assert!(lines(&area(-700.0, 0.0, 70.0, 14.0, "gone")).is_empty());
    }

    /// A page of positioned boxes, each given as its bounds and its place in the order of painting,
    /// and of lines of text under them.
    fn covered(covers: &[([u32; 4], i64)], texts: &[[u32; 4]]) -> Value {
        // One text node for all the lines, then a box for each cover.
        let mut styles = vec![json!([1, 2, 3, 3, 4, 3, 3, 5])];
        let mut bounds = vec![json!([0, 0, 700, 420])];
        let mut orders = vec![json!(1)];
        for (area, order) in covers {
            styles.push(json!([1, 2, 3, 3, 6, 3, 3, 7]));
            bounds.push(json!(area));
            orders.push(json!(order));
        }
        let nodes: Vec<usize> = (0..styles.len()).collect();
        let text = vec![0; styles.len()];
        let all = vec![0; texts.len()];
        let length = vec![4; texts.len()];
        json!({
            "strings": [
                "word", "rgb(0, 0, 0)", "visible", "", "rgba(0, 0, 0, 0)", "static",
                "rgb(255, 255, 255)", "absolute"
            ],
            "documents": [{
                "layout": {
                    "nodeIndex": nodes, "text": text, "styles": styles, "bounds": bounds,
                    "paintOrders": orders,
                },
                "textBoxes": {
                    "layoutIndex": all.clone(), "bounds": texts, "start": all, "length": length,
                },
            }],
        })
    }

    #[test]
    fn only_so_many_boxes_are_looked_at() {
        // As many lines under a cover as are looked at, then one that would be seen.
        let mut texts = vec![[0, 0, 28, 14]; EXAMINED];
        texts.push([0, 100, 28, 14]);
        let page = covered(&[([0, 0, 100, 20], 2)], &texts);
        assert!(read(&page, (700, 420)).is_empty());
        texts.remove(0);
        let page = covered(&[([0, 0, 100, 20], 2)], &texts);
        assert_eq!(read(&page, (700, 420)).len(), 1);
    }

    #[test]
    fn of_too_many_covers_those_painted_last_are_kept() {
        // Far more than are kept: the one over the text is painted after all the others.
        let mut covers = vec![([300, 300, 10, 10], 2); 3 * COVERS];
        // Out of view, so not counted, though painted later still.
        covers.extend(vec![([0, 5000, 10, 10], 9); COVERS]);
        covers.insert(COVERS, ([0, 0, 100, 20], 3));
        let page = covered(&covers, &[[0, 0, 28, 14], [0, 100, 28, 14]]);
        let seen = read(&page, (700, 420));
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].y, 100.0);
    }

    #[test]
    fn covers_that_overlap_hide_all_that_is_under_any_of_them() {
        // "word" in 40 pixels, with a middle for each letter at 5, 15, 25 and 35.
        let covers = [
            ([20, 0, 8, 20], 2),
            ([0, 0, 2, 20], 2),
            ([22, 0, 15, 20], 2),
        ];
        let page = covered(&covers, &[[0, 0, 40, 14]]);
        let seen: Vec<String> = read(&page, (700, 420))
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(seen, ["wo"]);
    }

    /// A page of areas of several lines, each given its value and scrolled to its end.
    fn areas(values: &[&str]) -> Value {
        let mut strings = vec![json!("rgb(0, 0, 0)"), json!("visible"), json!("TEXTAREA")];
        let style = json!([0, 1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1]);
        let all: Vec<usize> = (0..values.len()).collect();
        let written: Vec<usize> = all.iter().map(|i| strings.len() + i).collect();
        strings.extend(values.iter().map(|v| json!(v)));
        let each = |value: Value| vec![value; values.len()];
        json!({
            "strings": strings,
            "documents": [{
                "nodes": {
                    "parentIndex": each(json!(-1)), "nodeName": each(json!(2)),
                    "textValue": { "index": all.clone(), "value": written },
                },
                "layout": {
                    "nodeIndex": all, "styles": each(style), "paintOrders": each(json!(1)),
                    "bounds": each(json!([0, 0, 350, 140])),
                    "scrollRects": each(json!([0, 0, 350, 100_000])),
                    "clientRects": each(json!([0, 0, 350, 140])),
                },
            }],
        })
    }

    #[test]
    fn a_long_area_scrolled_to_its_end_shows_its_last_words() {
        let value: String = (0..500).map(|i| format!("row-{i}\n")).collect();
        let found = read(&areas(&[&value]), (700, 420));
        let lines = area_lines(&found[0], (0, true), (7.0, 14.0), (100, 30));
        assert_eq!(lines[lines.len() - 2].text.trim_end(), "row-499");
    }

    #[test]
    fn an_area_with_too_much_text_is_left_to_the_picture_not_written_in_part() {
        let huge = "x".repeat(AREAS + 1);
        let found = read(&areas(&[&huge, "after it"]), (700, 420));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "after it");
    }
}
