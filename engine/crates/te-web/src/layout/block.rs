//! Placing blocks one below another: margins that collapse, padding, borders and backgrounds.

use std::collections::HashMap;
use std::time::Instant;

use super::boxes::{Block, BoxId, Content, Image, Tree};
use super::float::{self, Floated};
use super::inline::{align, break_lines, measure};
use super::{Area, CELL_HEIGHT, CELL_WIDTH, Layout, Line, Look, Side, Slot, Span, flex, table};
use crate::css::{Align, Float, Len};
use crate::limits::Limits;

/// Most blank rows of the padding of one box.
const MAX_PADDING: u32 = 3;
/// Most rows a picture takes: about one screen.
const MAX_IMAGE_ROWS: u32 = 30;
/// The narrowest place where boxes float to a side instead of taking the whole width.
const FLOATING_WIDTH: u32 = 60;
/// Percent of its place a floating box may take.
const FLOAT_SHARE: u32 = 45;
/// Text beside a floating box needs at least this many columns.
const LEAST_BESIDE: u32 = 12;

pub(super) struct Painter<'a> {
    pub(super) tree: &'a Tree,
    pub(super) limits: &'a Limits,
    /// Tables are taken apart after this went past.
    deadline: Option<Instant>,
    /// Tables are shown as their cells, one after another, and no box floats: what takes long in either.
    pub(super) linear: bool,
    stop: &'a dyn Fn() -> bool,
    steps: u32,
    pub(super) failed: bool,
    pub(super) lines: Vec<Line>,
    pub(super) areas: Vec<Area>,
    sides: Vec<Side>,
    anchors: HashMap<String, u32>,
    places: Vec<(u32, u32)>,
    /// The next free row.
    pub(super) y: u32,
    /// Blank rows owed before the next content.
    pub(super) margin: u32,
    marker: Option<(u32, String, Look)>,
    pub(super) floats: Vec<Floated>,
    /// The cell to be laid out without padding at its sides.
    tight: Option<BoxId>,
    pictures: Vec<Slot>,
    content_width: u32,
    pub(super) measured: HashMap<BoxId, (u32, u32)>,
    truncated: bool,
}

/// A length in columns, for a containing block of `width` columns.
pub(super) fn columns(len: Len, width: u32) -> Option<u32> {
    let cells = match len {
        Len::Auto => return None,
        Len::Px(v) => v / CELL_WIDTH,
        Len::Percent(v) => v / 100.0 * width as f32,
        Len::Vw(v) => v / 100.0 * width as f32,
    };
    Some(cells.round().clamp(0.0, 10_000.0) as u32)
}

/// Rows of a vertical margin: one for a paragraph's, none for small ones.
fn margin_rows(len: Len) -> u32 {
    match len {
        Len::Px(v) if v >= 12.0 => 1,
        _ => 0,
    }
}

fn padding_rows(len: Len) -> u32 {
    match len {
        Len::Px(v) => ((v / CELL_HEIGHT).floor().max(0.0) as u32).min(MAX_PADDING),
        _ => 0,
    }
}

/// The left and right edges of a box: margin, border and padding in columns.
pub(super) fn edges(block: &Block, width: u32) -> [(u32, u32, u32); 2] {
    [3, 1].map(|side| {
        // Percentages and huge values never take more than a quarter of the place on each side.
        let most = (width / 4).max(1);
        let cells = |len| columns(len, width).unwrap_or(0).min(most);
        (
            cells(block.margin[side]),
            u32::from(block.border[side]),
            cells(block.padding[side]),
        )
    })
}

impl<'a> Painter<'a> {
    /// The row where the next content starts, after the blank rows owed.
    pub(super) fn place(&mut self) -> u32 {
        if self.y > 0 {
            self.y += self.margin.min(1);
        }
        self.margin = 0;
        self.y
    }

    pub(super) fn full(&mut self) -> bool {
        if self.y as usize >= self.limits.rows {
            self.truncated = true;
            return true;
        }
        false
    }

    /// Looks at the clock now and then.
    fn tick(&mut self) -> bool {
        self.steps += 1;
        if self.steps.is_multiple_of(128)
            && ((self.stop)() || self.deadline.is_some_and(|d| Instant::now() > d))
        {
            self.failed = true;
        }
        self.failed
    }

    fn line(&mut self, y: u32) -> &mut Line {
        if self.lines.len() <= y as usize {
            self.lines.resize_with(y as usize + 1, Line::default);
        }
        &mut self.lines[y as usize]
    }

    fn put(&mut self, x: u32, y: u32, text: String, width: u32, look: Look) {
        self.content_width = self.content_width.max(x + width);
        self.line(y).spans.push(Span {
            x,
            text,
            width,
            look,
            target: None,
        });
    }

    /// Reserves an area, painted before what is added after it.
    pub(super) fn area(&mut self, x0: u32, x1: u32, color: (u8, u8, u8)) -> usize {
        self.areas.push(Area {
            x0,
            x1,
            y0: self.y,
            y1: self.y,
            color,
        });
        self.areas.len() - 1
    }

    /// The side of a box at column `x` from row `from` to row `to`, broken where a floating box is.
    fn side(&mut self, x: u32, from: u32, to: u32, color: (u8, u8, u8)) {
        let to = to.min(self.limits.rows as u32);
        let mut taken: Vec<(u32, u32)> = self
            .floats
            .iter()
            .filter(|f| f.x0 <= x && x < f.x1 && f.y0 < to && f.y1 > from)
            .map(|f| (f.y0, f.y1))
            .collect();
        taken.sort_unstable();
        // What is left between them, and after the last.
        taken.push((to, to));
        let mut at = from;
        for (start, end) in taken {
            if start > at {
                self.content_width = self.content_width.max(x + 1);
                self.sides.push(Side {
                    x,
                    y0: at,
                    y1: start,
                    color,
                });
            }
            at = at.max(end);
        }
    }

    /// Runs `what` in a place of its own: the floating boxes outside do not reach in, and those inside
    /// do not reach out.
    pub(super) fn isolated(&mut self, what: impl FnOnce(&mut Self)) {
        let outside = std::mem::take(&mut self.floats);
        what(self);
        self.y = self.y.max(float::bottom(&self.floats, true, true));
        self.floats = outside;
    }

    /// The row where the next content would start.
    fn next_row(&self) -> u32 {
        if self.y > 0 {
            self.y + self.margin.min(1)
        } else {
            0
        }
    }

    /// A horizontal line, with the corners where the box also has sides.
    fn rule(&mut self, x: u32, width: u32, color: (u8, u8, u8), corners: [Option<char>; 2]) {
        let y = self.place();
        let (x, width) = float::room(&self.floats, y, x, width);
        if width == 0 {
            self.y += 1;
            return;
        }
        let look = Look {
            fg: color,
            ..Look::default()
        };
        let mut line: Vec<char> = vec!['─'; width as usize];
        if let (Some(left), Some(first)) = (corners[0], line.first_mut()) {
            *first = left;
        }
        if let (Some(right), Some(last)) = (corners[1], line.last_mut()) {
            *last = right;
        }
        self.put(x, y, line.into_iter().collect(), width, look);
        self.y += 1;
    }

    /// Where a box of this block goes in a place of `width` columns at `x`: its left edge and width,
    /// borders and padding included.
    fn horizontal(&mut self, id: BoxId, x: u32, width: u32) -> (u32, u32) {
        let tree = self.tree;
        let block = &tree.boxes[id as usize];
        let [(ml, _, _), (mr, _, _)] = edges(block, width);
        let available = width.saturating_sub(ml + mr).max(1);
        let mut own = columns(block.width, width);
        let is_table = matches!(block.content, Content::Table(_));
        let max = columns(block.max_width, width);
        if let Some(max) = max {
            own = Some(own.unwrap_or(available).min(max));
        }
        if let Some(min) = columns(block.min_width, width) {
            own = Some(own.unwrap_or(available).max(min.min(available)));
        }
        // A table is as wide as its columns need, unless it says.
        if is_table && block.width == Len::Auto {
            let [(_, bl, pl), (_, br, pr)] = edges(block, width);
            let needed = self.measure(id).1 + bl + pl + br + pr;
            own = Some(own.unwrap_or(available).min(needed));
        }
        // Widths so small that nothing can be read are not honored.
        let least = available.min(8);
        let own = own.map_or(available, |w| w.clamp(least.min(w.max(1)), available));
        let free = available - own;
        let left = block.margin[3] == Len::Auto;
        let right = block.margin[1] == Len::Auto;
        let shift = if left && right || block.centered && !left && !right {
            free / 2
        } else if left {
            free
        } else {
            0
        };
        (x + ml + shift, own)
    }

    /// Lays out a box in a place of `width` columns at column `x`.
    pub(super) fn block(&mut self, id: BoxId, x: u32, width: u32) {
        if self.tick() || self.full() {
            return;
        }
        let tree = self.tree;
        let block = &tree.boxes[id as usize];
        // A floating box that clears goes further down by itself: what follows still starts here.
        let clearance = float::bottom(&self.floats, block.clear.0, block.clear.1);
        if block.float != Float::None && self.float_box(id, x, width, clearance) {
            return;
        }
        if clearance > self.y {
            (self.y, self.margin) = (clearance, 0);
        }
        let (x, width) = self.beside(id, x, width);
        let place = self.horizontal(id, x, width);
        self.boxed(id, place, width);
    }

    /// What cannot wrap around a floating box goes beside it if there is room, or below.
    fn beside(&mut self, id: BoxId, x: u32, width: u32) -> (u32, u32) {
        let block = &self.tree.boxes[id as usize];
        if self.floats.is_empty()
            || matches!(block.content, Content::Blocks(_) | Content::Inline(_))
        {
            return (x, width);
        }
        let (free_x, free) = float::room_from(&self.floats, self.next_row(), x, width);
        if free >= width {
            return (x, width);
        }
        if free >= width / 2 && self.measure(id).0 <= free {
            return (free_x, free);
        }
        self.y = self.y.max(float::bottom(&self.floats, true, true));
        (x, width)
    }

    /// Puts a box to one side, at row `lowest` or further down, so that what follows goes around it.
    /// `false` if there is no room for that.
    fn float_box(&mut self, id: BoxId, x: u32, width: u32, lowest: u32) -> bool {
        if width < FLOATING_WIDTH || self.linear {
            return false;
        }
        let block = &self.tree.boxes[id as usize];
        let most = width * FLOAT_SHARE / 100;
        let (min, max) = self.outer(id);
        if min > most || max == 0 {
            return false;
        }
        // Its margins keep what goes around it away; the box itself is what is left between them.
        let [(margin_left, ..), (margin_right, ..)] = edges(block, width);
        let margins = margin_left + margin_right;
        let least = min.saturating_sub(margins).max(1);
        let most = most.saturating_sub(margins).max(least);
        let wanted = columns(block.width, width).unwrap_or_else(|| max.saturating_sub(margins));
        let inner = wanted.clamp(least, most);
        let own = inner + margins;
        let left = block.float == Float::Left;
        // Nor higher than the box that floated before it.
        let before = self.floats.last().map_or(0, |f| f.y0);
        let mut top = self.next_row().max(lowest).max(before);
        // Down until the boxes already floating leave room for it.
        while !self.tick() {
            let (_, free) = float::room(&self.floats, top, x, width);
            let next = self.floats.iter().map(|f| f.y1).filter(|&y| y > top).min();
            match next {
                Some(next) if free < own => top = next,
                _ => break,
            }
        }
        let (free_x, free) = float::room(&self.floats, top, x, width);
        let at = if left {
            free_x
        } else {
            (free_x + free).saturating_sub(own)
        };
        let (y, margin, marker) = (self.y, self.margin, self.marker.take());
        (self.y, self.margin) = (top, 0);
        let mut bottom = top;
        self.isolated(|painter| {
            painter.boxed(id, (at + margin_left, inner), width);
            bottom = painter.y;
        });
        bottom = bottom.max(self.y);
        (self.y, self.margin, self.marker) = (y, margin, marker);
        self.floats.push(Floated {
            x0: at,
            x1: at + own,
            y0: top,
            y1: bottom,
            left,
        });
        true
    }

    /// Lays out a table cell or an item placed beside others, which takes the whole of the columns it
    /// was given.
    pub(super) fn cell(&mut self, id: BoxId, x: u32, width: u32) {
        if self.tick() || self.full() {
            return;
        }
        self.isolated(|painter| painter.boxed(id, (x, width), width));
    }

    /// The same for a cell whose column has no room for its padding at the sides.
    pub(super) fn tight_cell(&mut self, id: BoxId, x: u32, width: u32) {
        self.tight = Some(id);
        self.cell(id, x, width);
    }

    /// Lays out a box that goes at `x` and is `own` columns wide, borders and padding included, inside a
    /// place of `width` columns.
    fn boxed(&mut self, id: BoxId, (x, own): (u32, u32), width: u32) {
        let tree = self.tree;
        let block = &tree.boxes[id as usize];
        let [
            (_, border_left, mut pad_left),
            (_, border_right, mut pad_right),
        ] = edges(block, width);
        if self.tight == Some(id) {
            self.tight = None;
            (pad_left, pad_right) = (0, 0);
        }
        let inner_x = x + border_left + pad_left;
        let inner = own
            .saturating_sub(border_left + border_right + pad_left + pad_right)
            .max(1);
        self.margin = self.margin.max(margin_rows(block.margin[0]));
        let top = padding_rows(block.padding[0]);
        let bottom = padding_rows(block.padding[2]);
        let framed = block.background.is_some() || border_left + border_right > 0 || top > 0;
        let mut area = None;
        let start = if framed || block.border[0] {
            self.place()
        } else {
            self.y
        };
        if let Some(color) = block.background {
            area = Some(self.area(x, x + own, color));
        }
        // A box with nothing inside is not worth two lines.
        let border = if block.border[0] && block.border[2] && tree.blank(id) {
            [false; 4]
        } else {
            block.border
        };
        let corners = |left: char, right: char| {
            [
                (border_left > 0).then_some(left),
                (border_right > 0).then_some(right),
            ]
        };
        if border[0] {
            self.rule(x, own, block.color, corners('┌', '┐'));
        }
        let sides_from = self.y;
        self.y += top;
        let before = self.y + u32::from(self.y > 0 && self.margin > 0);
        if let Some(node) = block.node {
            self.places.push((node, before));
        }
        for anchor in &block.anchors {
            self.anchors.entry(anchor.clone()).or_insert(before);
        }
        if let Some((text, look)) = &block.marker {
            let size = te_ui::text::text_width(text) as u32;
            self.marker = Some((inner_x.saturating_sub(size), text.clone(), *look));
        }

        let outer_floats = self.floats.len();
        match &block.content {
            Content::Blocks(children) => {
                for &child in children {
                    self.block(child, inner_x, inner);
                }
            }
            Content::Inline(items) => {
                let first = self.next_row();
                let floats = &self.floats;
                let room = |line: usize| {
                    if floats.is_empty() {
                        return (0, inner);
                    }
                    let (x, free) = float::room(floats, first + line as u32, inner_x, inner);
                    if free < inner.min(LEAST_BESIDE) {
                        (0, 0)
                    } else {
                        (x - inner_x, free)
                    }
                };
                let mut lines = break_lines(items, &room, block.indent);
                align(&mut lines.lines, &lines.places, block.align);
                if !lines.lines.is_empty() {
                    let y = self.place();
                    for (name, line) in lines.anchors.drain(..) {
                        self.anchors.entry(name).or_insert(y + line as u32);
                    }
                    if let Some((x, text, look)) = self.marker.take() {
                        let width = te_ui::text::text_width(&text) as u32;
                        self.put(x, y, text, width, look);
                    }
                    for mut spans in lines.lines {
                        if self.full() {
                            break;
                        }
                        let y = self.y;
                        for span in &mut spans {
                            span.x += inner_x;
                            self.content_width = self.content_width.max(span.x + span.width);
                        }
                        self.line(y).spans.append(&mut spans);
                        self.y += 1;
                    }
                } else {
                    for (name, _) in lines.anchors {
                        self.anchors.entry(name).or_insert(before);
                    }
                }
            }
            Content::Table(rows) => table::layout(self, id, rows, inner_x, inner),
            Content::Image(image) => self.picture(image, block.align, inner_x, inner),
            Content::Flex(container) => flex::row(self, container, inner_x, inner),
            Content::Grid(container) => flex::grid(self, container, inner_x, inner),
        }
        if block.marker.is_some() {
            self.marker = None;
        }
        if block.contains
            && let Some(inside) = self.floats.get(outer_floats..)
        {
            self.y = self.y.max(float::bottom(inside, true, true));
        }

        if bottom > 0 || border[2] || block.background.is_some() {
            // Margins inside do not reach past the edge.
            self.margin = 0;
        }
        self.y += bottom;
        let sides_to = self.y;
        if border[2] {
            self.margin = 0;
            self.rule(x, own, block.color, corners('└', '┘'));
        }
        let end = self.y;
        if let Some(area) = area {
            self.areas[area].y0 = start;
            self.areas[area].y1 = end;
        }
        for (there, column) in [(border_left, x), (border_right, x + own.saturating_sub(1))] {
            if there > 0 {
                self.side(column, sides_from, sides_to, block.color);
            }
        }
        self.margin = self.margin.max(margin_rows(block.margin[2]));
    }

    /// Keeps the rows for a picture.
    fn picture(&mut self, image: &Image, align: Align, x: u32, width: u32) {
        let (cols, rows) = image_size(image, width);
        let top = self.place();
        let room = width.saturating_sub(cols);
        let shift = match align {
            Align::Left => 0,
            Align::Center => room / 2,
            Align::Right => room,
        };
        let asked = matches!(image.width, Len::Px(_)) && image.height.is_some();
        self.pictures.push(Slot {
            url: image.url.clone(),
            x: x + shift,
            y: top,
            cols,
            rows,
            target: image.target,
            alt: image.alt.clone(),
            look: image.look,
            unsized_until_loaded: image.natural.is_none() && !asked,
        });
        self.content_width = self.content_width.max(x + shift + cols);
        self.y += rows;
        self.line(self.y.saturating_sub(1));
    }

    /// The narrowest and the widest the contents of a box would like to be, without its own margins and
    /// padding.
    pub(super) fn measure(&mut self, id: BoxId) -> (u32, u32) {
        if let Some(&found) = self.measured.get(&id) {
            return found;
        }
        if self.tick() {
            return (1, 1);
        }
        let tree = self.tree;
        let block = &tree.boxes[id as usize];
        let (mut min, mut max) = match &block.content {
            Content::Inline(items) => measure(items, block.indent),
            Content::Blocks(children) => {
                let mut widest = (0, 0);
                for &child in children {
                    let (min, mut max) = self.outer(child);
                    if self.tree.boxes[child as usize].wraps {
                        max = min;
                    }
                    widest = (widest.0.max(min), widest.1.max(max));
                }
                widest
            }
            Content::Table(rows) => table::measure(self, rows),
            Content::Image(image) => {
                let cols = image_size(image, 200).0;
                (cols.min(10), cols)
            }
            Content::Flex(flex) => {
                let (mut widest, mut total) = (0, 0);
                for &item in &flex.items {
                    let (min, max) = self.outer(item);
                    widest = widest.max(min);
                    total += max + u32::from(max > 0);
                }
                (widest, total.max(widest))
            }
            Content::Grid(grid) => {
                let (mut least, mut widest) = (0, 0);
                for &item in &grid.items {
                    let (min, max) = self.outer(item);
                    (least, widest) = (least.max(min), widest.max(max));
                }
                (least, widest)
            }
        };
        if let Some((text, _)) = &block.marker {
            // The marker sits in the padding of the list, not in the item.
            min = min.max(te_ui::text::text_width(text) as u32);
        }
        max = max.max(min);
        self.measured.insert(id, (min, max));
        (min, max)
    }

    /// [`measure`](Self::measure) with the margins, borders and padding of the box, and its width if it
    /// has one in pixels.
    pub(super) fn outer(&mut self, id: BoxId) -> (u32, u32) {
        let (mut min, mut max) = self.measure(id);
        let block = &self.tree.boxes[id as usize];
        let fixed = |len| match len {
            Len::Px(_) => columns(len, 0),
            _ => None,
        };
        if let Some(width) = fixed(block.width) {
            let width = width.min(200);
            max = width.max(min);
        }
        if let Some(limit) = fixed(block.max_width) {
            max = max.min(limit.max(min));
        }
        let sides: u32 = [1, 3]
            .into_iter()
            .map(|side| {
                let cells = |len| fixed(len).unwrap_or(0).min(10);
                cells(block.margin[side])
                    + cells(block.padding[side])
                    + u32::from(block.border[side])
            })
            .sum();
        min += sides;
        max += sides;
        (min, max)
    }
}

/// The columns and rows of a picture in a place of `width` columns.
fn image_size(image: &Image, width: u32) -> (u32, u32) {
    let natural = image
        .natural
        .filter(|&(w, h)| w > 0 && h > 0)
        .map(|(w, h)| (w as f32, h as f32));
    let asked = match image.width {
        Len::Auto => None,
        Len::Px(v) => Some(v),
        Len::Percent(v) | Len::Vw(v) => Some(v / 100.0 * width as f32 * CELL_WIDTH),
    };
    // Without any size, room for its words until it arrives.
    let words = (te_ui::text::text_width(&image.alt).max(8) as f32) * CELL_WIDTH;
    let (mut w, mut h) = match (asked, image.height, natural) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some((nw, nh))) => (w, w * nh / nw),
        (None, Some(h), Some((nw, nh))) => (h * nw / nh, h),
        (None, None, Some(natural)) => natural,
        (Some(w), None, None) => (w, CELL_HEIGHT),
        (None, Some(h), None) => (words, h),
        (None, None, None) => (words, CELL_HEIGHT),
    };
    let widest = width.max(1) as f32 * CELL_WIDTH;
    if w > widest {
        h *= widest / w;
        w = widest;
    }
    let tallest = MAX_IMAGE_ROWS as f32 * CELL_HEIGHT;
    if h > tallest {
        w *= tallest / h;
        h = tallest;
    }
    let cells = |v: f32, cell: f32, most: u32| ((v / cell).round().max(1.0) as u32).min(most);
    (
        cells(w, CELL_WIDTH, width.max(1)),
        cells(h, CELL_HEIGHT, MAX_IMAGE_ROWS),
    )
}

/// Lays out the whole tree. `None` if it took past the deadline.
pub(super) fn run(
    tree: &Tree,
    width: u16,
    limits: &Limits,
    deadline: Option<Instant>,
    stop: &dyn Fn() -> bool,
) -> Option<Layout> {
    let mut painter = Painter {
        tree,
        limits,
        deadline,
        linear: deadline.is_none(),
        stop,
        steps: 0,
        failed: false,
        lines: Vec::new(),
        areas: Vec::new(),
        sides: Vec::new(),
        anchors: HashMap::new(),
        places: Vec::new(),
        y: 0,
        margin: 0,
        marker: None,
        floats: Vec::new(),
        tight: None,
        pictures: Vec::new(),
        content_width: 0,
        measured: HashMap::new(),
        truncated: false,
    };
    painter.block(tree.root, 0, u32::from(width.max(1)));
    if painter.failed && deadline.is_some() && !stop() {
        return None;
    }
    painter.y = painter.y.max(float::bottom(&painter.floats, true, true));
    let rows = (painter.y as usize).min(limits.rows);
    painter.lines.resize_with(rows, Line::default);
    Some(Layout {
        width,
        content_width: painter.content_width.max(u32::from(width)),
        lines: painter.lines,
        areas: painter.areas,
        sides: painter.sides,
        pictures: painter.pictures,
        targets: Vec::new(),
        anchors: painter.anchors,
        places: painter.places,
        canvas: None,
        truncated: painter.truncated,
    })
}
