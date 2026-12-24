//! Tables: columns as wide as their contents ask for, within the place there is.

use te_ui::text::text_width;

use super::block::{Painter, columns, edges};
use super::boxes::{BoxId, Content, Item, Row, Tree};
use crate::css::{Len, WhiteSpace};

/// Most columns of a table.
const MAX_COLUMNS: usize = 200;
/// The narrowest a column of data is squeezed to, its words cut.
const NARROW_COLUMN: u32 = 6;
/// Words up to this wide are not cut to narrow a column, and figures up to [`MAX_FIGURE`].
const SHORT_WORD: u32 = 12;
const MAX_FIGURE: u32 = 30;
/// A table of data wider than this many windows is shown as its cells rather than scrolled sideways.
const MOST_WINDOWS: u32 = 3;

struct Placed {
    cell: BoxId,
    row: usize,
    column: usize,
    columns: usize,
    rows: usize,
}

/// Gives each cell its column, skipping those taken by a cell from a row above.
fn grid(rows: &[Row]) -> (Vec<Placed>, usize) {
    let mut placed = Vec::new();
    // The first row in which each column is free again.
    let mut free: Vec<usize> = Vec::new();
    let mut count = 0;
    for (r, row) in rows.iter().enumerate() {
        let mut column = 0;
        for cell in &row.cells {
            while free.get(column).is_some_and(|&until| until > r) {
                column += 1;
            }
            if column >= MAX_COLUMNS {
                column = MAX_COLUMNS - 1;
            }
            let span = (cell.colspan as usize).min(MAX_COLUMNS - column);
            let down = (cell.rowspan as usize).min(rows.len() - r);
            if free.len() < column + span {
                free.resize(column + span, 0);
            }
            for f in &mut free[column..column + span] {
                *f = r + down;
            }
            placed.push(Placed {
                cell: cell.content,
                row: r,
                column,
                columns: span,
                rows: down,
            });
            column += span;
            count = count.max(column);
        }
    }
    (placed, count)
}

#[derive(Clone, Copy, Default)]
struct Column {
    min: u32,
    max: u32,
    percent: Option<f32>,
    /// A width was asked for, so extra room does not go here.
    fixed: bool,
}

/// The gaps between columns: one column between two that have something.
fn gaps(columns: &[Column]) -> u32 {
    (columns.iter().filter(|c| c.max > 0).count() as u32).saturating_sub(1)
}

fn sizes(painter: &mut Painter, placed: &[Placed], count: usize) -> Vec<Column> {
    let mut sizes = vec![Column::default(); count];
    let mut spanning = Vec::new();
    for p in placed {
        let (mut min, mut max) = painter.measure(p.cell);
        let tree = painter.tree;
        let block = &tree.boxes[p.cell as usize];
        let [(_, _, left), (_, _, right)] = edges(block, 80);
        let padding = if max > 0 { left + right } else { 0 };
        min += padding;
        max += padding;
        let width = block.width;
        if p.columns > 1 {
            spanning.push((p, min, max));
            continue;
        }
        let column = &mut sizes[p.column];
        match width {
            Len::Percent(v) => column.percent = Some(column.percent.unwrap_or(0.0).max(v)),
            Len::Px(_) => {
                let asked = columns(width, 0).unwrap_or(0).min(200);
                max = asked.max(min);
                column.fixed = true;
            }
            _ => {}
        }
        column.min = column.min.max(min);
        column.max = column.max.max(max).max(column.min);
    }
    // A cell over several columns widens them if they do not hold it.
    spanning.sort_by_key(|(p, ..)| p.columns);
    for (p, min, max) in spanning {
        let range = &mut sizes[p.column..p.column + p.columns];
        let gap = gaps(range);
        for wide in [false, true] {
            let need = if wide { max } else { min };
            let have: u32 = range.iter().map(|c| if wide { c.max } else { c.min }).sum();
            let mut extra = need.saturating_sub(have + gap);
            if extra == 0 {
                continue;
            }
            let weight: u32 = range.iter().map(|c| c.max.max(1)).sum();
            let total = extra;
            let last = range.len() - 1;
            for (i, column) in range.iter_mut().enumerate() {
                let share = if i == last {
                    extra
                } else {
                    (total * column.max.max(1) / weight).min(extra)
                };
                extra -= share;
                if wide {
                    column.max += share;
                } else {
                    column.min += share;
                    column.max = column.max.max(column.min);
                }
            }
        }
    }
    sizes
}

/// The narrowest and widest a table would like to be.
pub(super) fn measure(painter: &mut Painter, rows: &[Row]) -> (u32, u32) {
    let (placed, count) = grid(rows);
    if painter.linear {
        let mut widest = (0, 0);
        for p in &placed {
            let (min, max) = painter.outer(p.cell);
            widest = (widest.0.max(min), widest.1.max(max));
        }
        return widest;
    }
    let sizes = sizes(painter, &placed, count);
    let gap = gaps(&sizes);
    let min: u32 = sizes.iter().map(|c| c.min).sum();
    let max: u32 = sizes.iter().map(|c| c.max).sum();
    (min + gap, max + gap)
}

/// Adds `extra` columns to `widths` in proportion to `weights`.
fn share(widths: &mut [u32], weights: &[u32], extra: u32) {
    let total: u64 = weights.iter().map(|&w| u64::from(w)).sum();
    if total == 0 {
        return;
    }
    let mut left = extra;
    for (width, &weight) in widths.iter_mut().zip(weights) {
        let part = (u64::from(extra) * u64::from(weight) / total) as u32;
        *width += part;
        left -= part;
    }
    // What rounding left goes one by one.
    for (width, &weight) in widths.iter_mut().zip(weights) {
        if left == 0 {
            break;
        }
        if weight > 0 {
            *width += 1;
            left -= 1;
        }
    }
}

/// The width of each column when the table takes `target` columns, gaps not counted.
fn distribute(sizes: &[Column], target: u32, stretch: bool) -> Vec<u32> {
    let mut widths: Vec<u32> = sizes.iter().map(|c| c.min).collect();
    let mut spare = target.saturating_sub(widths.iter().sum());
    // Percentages first.
    for (width, column) in widths.iter_mut().zip(sizes) {
        if let Some(percent) = column.percent {
            let asked = (percent / 100.0 * target as f32)
                .round()
                .clamp(0.0, target as f32) as u32;
            let more = asked.saturating_sub(*width).min(spare);
            *width += more;
            spare -= more;
        }
    }
    // Then what the contents would like.
    let wishes: Vec<u32> = sizes
        .iter()
        .zip(&widths)
        .map(|(c, &w)| c.max.saturating_sub(w))
        .collect();
    let wanted: u32 = wishes.iter().sum();
    if wanted > spare {
        // Short columns get all they would like before the long ones share the rest: a date on one
        // line is worth more than a paragraph one column wider.
        let mut wishes = wishes;
        loop {
            let open = wishes.iter().filter(|&&w| w > 0).count() as u32;
            let fair = spare / open.max(1);
            let mut gave = false;
            for (width, wish) in widths.iter_mut().zip(&mut wishes) {
                if *wish > 0 && *wish <= fair {
                    *width += *wish;
                    spare -= *wish;
                    *wish = 0;
                    gave = true;
                }
            }
            if !gave {
                break;
            }
        }
        share(&mut widths, &wishes, spare);
        return widths;
    }
    share(&mut widths, &wishes, wanted);
    spare -= wanted;
    if stretch && spare > 0 {
        // The room left over goes to the columns that had to wrap, or to all.
        let free = |c: &Column| !c.fixed && c.percent.is_none() && c.max > 0;
        let mut weights: Vec<u32> = sizes
            .iter()
            .map(|c| if free(c) { c.max - c.min } else { 0 })
            .collect();
        if weights.iter().all(|&w| w == 0) {
            weights = sizes
                .iter()
                .map(|c| if free(c) { c.max } else { 0 })
                .collect();
        }
        if weights.iter().all(|&w| w == 0) {
            weights = sizes.iter().map(|c| c.max).collect();
        }
        share(&mut widths, &weights, spare);
    }
    widths
}

/// Whether a cell only holds text and pictures that may be made narrower.
fn plain(tree: &Tree, id: BoxId) -> bool {
    match &tree.boxes[id as usize].content {
        // A block of code has lines of its own; a few words that keep their shape are only text.
        Content::Inline(items) => !items.iter().any(|item| {
            matches!(
                item,
                Item::Text {
                    text,
                    space: WhiteSpace::Pre,
                    ..
                } if text.contains('\n')
            )
        }),
        Content::Blocks(children) => children.iter().all(|&c| plain(tree, c)),
        Content::Image(_) => true,
        Content::Table(_) | Content::Flex(_) | Content::Grid(_) => false,
    }
}

/// Whether this is a table of data, to be read as columns, and not one that arranges a page.
fn holds_data(tree: &Tree, rows: &[Row], count: usize) -> bool {
    count >= 3
        && rows.iter().filter(|r| r.cells.len() >= 3).take(2).count() == 2
        && rows
            .iter()
            .flat_map(|r| &r.cells)
            .all(|c| plain(tree, c.content))
}

/// Whether a word is a number, which reads as another one if it is cut.
fn is_figure(word: &str) -> bool {
    // A unit or an ordinal may stay with it: `10px`, `3rd`, `1.5M`.
    word.chars().any(|c| c.is_ascii_digit())
        && word.chars().filter(|c| c.is_alphabetic()).count() <= 3
}

/// The widest thing in a box that narrowing its column must not cut: a figure, a short word, or text
/// that keeps its shape.
fn unbreakable(tree: &Tree, id: BoxId) -> u32 {
    match &tree.boxes[id as usize].content {
        Content::Inline(items) => {
            let mut all = String::new();
            let mut most = 0;
            for item in items {
                match item {
                    Item::Text { text, space, .. } => {
                        if *space == WhiteSpace::Pre {
                            most = most.max(text_width(text.trim()) as u32);
                        }
                        all.push_str(text);
                    }
                    Item::Break => all.push(' '),
                    _ => {}
                }
            }
            all.split_ascii_whitespace()
                .map(|word| {
                    let limit = if is_figure(word) {
                        MAX_FIGURE
                    } else {
                        SHORT_WORD
                    };
                    (text_width(word) as u32).min(limit)
                })
                .fold(most, u32::max)
        }
        Content::Blocks(children) => children
            .iter()
            .map(|&c| unbreakable(tree, c))
            .fold(0, u32::max),
        _ => 0,
    }
}

/// Narrows the widest columns until the table fits `room`, or as much as it may be: down to `floors`.
fn squeeze(sizes: &mut [Column], floors: &[u32], room: u32) {
    let narrowed = |c: &Column, floor: u32, most: u32| c.min.min(most.max(floor));
    let total = |most: u32| {
        sizes
            .iter()
            .zip(floors)
            .map(|(c, &floor)| narrowed(c, floor, most))
            .sum::<u32>()
    };
    // The widest that all the columns may be, by halves.
    let (mut fits, mut over) = (NARROW_COLUMN, room.max(NARROW_COLUMN) + 1);
    while fits + 1 < over {
        let middle = fits.midpoint(over);
        if total(middle) <= room {
            fits = middle;
        } else {
            over = middle;
        }
    }
    for (column, &floor) in sizes.iter_mut().zip(floors) {
        column.min = narrowed(column, floor, fits);
    }
}

/// Narrows the columns of a table of data towards `room` without cutting what reads as another thing
/// when cut. Returns `true` if the padding of the cells had to be given up for that.
fn narrow(tree: &Tree, placed: &[Placed], sizes: &mut [Column], room: u32) -> bool {
    let mut contents = vec![0; sizes.len()];
    let mut paddings = vec![0; sizes.len()];
    for p in placed.iter().filter(|p| p.columns == 1) {
        let [(_, _, left), (_, _, right)] = edges(&tree.boxes[p.cell as usize], 80);
        let content = unbreakable(tree, p.cell);
        contents[p.column] = contents[p.column].max(content);
        if content > 0 {
            paddings[p.column] = paddings[p.column].max(left + right);
        }
    }
    let padded: Vec<u32> = contents.iter().zip(&paddings).map(|(c, p)| c + p).collect();
    let least: u32 = sizes
        .iter()
        .zip(&padded)
        .map(|(c, &floor)| c.min.min(floor.max(NARROW_COLUMN)))
        .sum();
    let tight = least > room && paddings.iter().any(|&p| p > 0);
    if tight {
        for (column, &padding) in sizes.iter_mut().zip(&paddings) {
            column.min = column.min.saturating_sub(padding);
            column.max = column.max.saturating_sub(padding);
        }
    }
    squeeze(sizes, if tight { &contents } else { &padded }, room);
    tight
}

/// Lays out a table of `width` columns at column `x`.
pub(super) fn layout(painter: &mut Painter, table: BoxId, rows: &[Row], x: u32, width: u32) {
    let (placed, count) = grid(rows);
    if placed.is_empty() {
        return;
    }
    let mut sizes = if painter.linear {
        Vec::new()
    } else {
        sizes(painter, &placed, count)
    };
    let gap = gaps(&sizes);
    let mut narrowest: u32 = sizes.iter().map(|c| c.min).sum::<u32>() + gap;
    // A little too wide: long words are cut, and what still does not fit is reached sideways.
    let data = narrowest > width && holds_data(painter.tree, rows, count);
    let mut tight = false;
    if data {
        tight = narrow(painter.tree, &placed, &mut sizes, width.saturating_sub(gap));
        narrowest = sizes.iter().map(|c| c.min).sum::<u32>() + gap;
    }
    // Too narrow for columns: the cells one after another.
    let most = if data { width * MOST_WINDOWS } else { width };
    if painter.linear || narrowest > most {
        // A blank row between the rows of data tells them apart.
        let apart = holds_data(painter.tree, rows, count);
        let mut row = 0;
        for p in &placed {
            if apart && p.row != row {
                painter.margin = 1;
            }
            row = p.row;
            painter.block(p.cell, x, width);
        }
        return;
    }
    let width = width.max(narrowest);
    let block = &painter.tree.boxes[table as usize];
    let stretch = block.width != Len::Auto || block.min_width != Len::Auto;
    let widths = distribute(&sizes, width - gap, stretch);
    let mut starts = Vec::with_capacity(count);
    let mut at = x;
    for (i, &w) in widths.iter().enumerate() {
        starts.push(at);
        at += w;
        // A gap only between columns that have something.
        if sizes[i].max > 0 {
            at += 1;
        }
    }

    // The row where each row of the table ends, at least, from cells above it.
    let mut spans_end = vec![0u32; rows.len()];
    // Areas of cells that go over several rows, finished with their last row.
    let mut tall: Vec<(usize, usize)> = Vec::new();
    let mut next = 0;
    for (r, row) in rows.iter().enumerate() {
        if painter.full() {
            break;
        }
        let top = painter.place();
        let row_area = row
            .background
            .map(|color| painter.area(x, x + width, color));
        let mut bottom = top.max(spans_end[r]);
        let mut areas = Vec::new();
        while next < placed.len() && placed[next].row == r {
            let p = &placed[next];
            next += 1;
            let last = p.column + p.columns - 1;
            let cell_x = starts[p.column];
            let cell_width = starts[last] + widths[last] - cell_x;
            painter.y = top;
            painter.margin = 0;
            let tree = painter.tree;
            let cell = &tree.boxes[p.cell as usize];
            let area = cell
                .background
                .map(|color| painter.area(cell_x, cell_x + cell_width, color));
            if cell_width == 0 {
                continue;
            }
            // The place already has the width of the cell: its own width was used for the columns.
            if tight {
                painter.tight_cell(p.cell, cell_x, cell_width);
            } else {
                painter.cell(p.cell, cell_x, cell_width);
            }
            let end = painter.y;
            if p.rows > 1 {
                let until = r + p.rows - 1;
                spans_end[until] = spans_end[until].max(end);
                if let Some(area) = area {
                    tall.push((area, until));
                }
            } else {
                bottom = bottom.max(end);
                areas.extend(area);
            }
        }
        painter.y = bottom;
        painter.margin = 0;
        for area in areas.into_iter().chain(row_area) {
            painter.areas[area].y1 = bottom;
        }
        for &(area, until) in &tall {
            if until == r {
                painter.areas[area].y1 = bottom;
            }
        }
    }
}
