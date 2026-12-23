//! Flex lines and grids in cells: items side by side where they fit, one below another where they do not.

use super::block::{Painter, columns, edges};
use super::boxes::{BoxId, Flex, Grid};
use crate::css::{Justify, Len, Track, Tracks};

/// Most columns of a grid.
const MAX_COLUMNS: usize = 24;
/// A column of a grid narrower than what it holds, and than this, is not worth having.
const LEAST_COLUMN: u32 = 8;

struct Item {
    id: BoxId,
    min: u32,
    basis: u32,
    grow: f32,
}

/// Lays out boxes side by side from the current row: each at its column with its width, margins included.
fn side_by_side(painter: &mut Painter, placed: &[(BoxId, u32, u32)], width: u32) {
    let top = painter.place();
    let mut bottom = top;
    for &(id, x, own) in placed {
        painter.y = top;
        painter.margin = 0;
        let tree = painter.tree;
        let block = &tree.boxes[id as usize];
        let [(left, ..), (right, ..)] = edges(block, width);
        painter.cell(id, x + left, own.saturating_sub(left + right).max(1));
        bottom = bottom.max(painter.y);
    }
    painter.y = bottom;
    painter.margin = 0;
}

/// The items one below another.
fn stack(painter: &mut Painter, items: &[BoxId], x: u32, width: u32) {
    for &item in items {
        painter.block(item, x, width);
    }
}

fn gap_columns(gap: Len, width: u32) -> u32 {
    // Things side by side always have a column between them, or their words would run together.
    columns(gap, width).unwrap_or(0).clamp(1, 8)
}

/// Splits `extra` columns over `widths` in proportion to `weights`.
fn share(widths: &mut [u32], weights: &[u64], extra: u32) {
    let total: u64 = weights.iter().sum();
    if total == 0 {
        return;
    }
    let mut left = extra;
    for (width, &weight) in widths.iter_mut().zip(weights) {
        let part = (u64::from(extra) * weight / total) as u32;
        *width += part;
        left -= part.min(left);
    }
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

/// The widths of one line of items and the columns left before and between them.
fn line_widths(line: &[Item], width: u32, gap: u32, justify: Justify) -> (Vec<u32>, u32, u32) {
    let count = line.len() as u32;
    let room = width.saturating_sub(gap * count.saturating_sub(1));
    let mut widths: Vec<u32> = line.iter().map(|i| i.basis).collect();
    let total: u32 = widths.iter().sum();
    if total > room {
        // Shrink from the least each can be, in proportion to what each asked beyond that.
        let least: Vec<u32> = line.iter().map(|i| i.min.min(i.basis)).collect();
        let weights: Vec<u64> = line
            .iter()
            .zip(&least)
            .map(|(i, &min)| u64::from(i.basis - min))
            .collect();
        widths.clone_from(&least);
        let spare = room.saturating_sub(least.iter().sum());
        share(&mut widths, &weights, spare);
        return (widths, 0, gap);
    }
    let free = room - total;
    if line.iter().any(|i| i.grow > 0.0) {
        let weights: Vec<u64> = line.iter().map(|i| (i.grow * 100.0) as u64).collect();
        share(&mut widths, &weights, free);
        return (widths, 0, gap);
    }
    match justify {
        Justify::Start => (widths, 0, gap),
        Justify::Center => (widths, free / 2, gap),
        Justify::End => (widths, free, gap),
        Justify::Between if count > 1 => (widths, 0, gap + free / (count - 1)),
        Justify::Between => (widths, 0, gap),
        Justify::Around => {
            let each = free / count;
            (widths, each / 2, gap + each)
        }
    }
}

/// Lays out a flex container that runs across.
pub(super) fn row(painter: &mut Painter, flex: &Flex, x: u32, width: u32) {
    let gap = gap_columns(flex.gap, width);
    let mut items = Vec::with_capacity(flex.items.len());
    for &id in &flex.items {
        let (min, max) = painter.outer(id);
        let tree = painter.tree;
        let block = &tree.boxes[id as usize];
        let [(left, ..), (right, ..)] = edges(block, width);
        let asked = columns(block.basis, width)
            .or_else(|| columns(block.width, width))
            .map(|w| w + left + right);
        let basis = asked.unwrap_or(max).max(min).min(width);
        if basis == 0 && tree.blank(id) {
            continue;
        }
        items.push(Item {
            id,
            min: min.min(width),
            basis,
            grow: block.grow,
        });
    }
    if items.is_empty() {
        return;
    }
    let fits = |line: &[Item], size: &dyn Fn(&Item) -> u32| {
        let gaps = gap * (line.len() as u32).saturating_sub(1);
        line.iter().map(size).sum::<u32>() + gaps <= width
    };
    if painter.linear || (!flex.wrap && !fits(&items, &|i| i.min)) {
        return stack(painter, &flex.items, x, width);
    }
    let mut start = 0;
    while start < items.len() && !painter.full() {
        let mut end = start + 1;
        while end < items.len() && (!flex.wrap || fits(&items[start..=end], &|i| i.basis)) {
            end += 1;
        }
        let line = &items[start..end];
        let (widths, before, between) = line_widths(line, width, gap, flex.justify);
        let mut at = x + before;
        let placed: Vec<(BoxId, u32, u32)> = line
            .iter()
            .zip(widths)
            .map(|(item, w)| {
                let placed = (item.id, at, w);
                at += w + between;
                placed
            })
            .collect();
        side_by_side(painter, &placed, width);
        start = end;
    }
}

/// Lays out a grid: its items fill the columns in order.
pub(super) fn grid(painter: &mut Painter, grid: &Grid, x: u32, width: u32) {
    let gap = gap_columns(grid.gap, width);
    let tracks: Vec<Track> = match &*grid.tracks {
        Tracks::List(list) => list.clone(),
        &Tracks::Fill(least) => {
            let least = columns(Len::Px(least), width)
                .unwrap_or(1)
                .max(LEAST_COLUMN);
            let count = ((width + gap) / (least + gap)).clamp(1, MAX_COLUMNS as u32);
            vec![Track::Fr(1.0); count as usize]
        }
    };
    let count = tracks.len().min(MAX_COLUMNS);
    if painter.linear || count < 2 {
        return stack(painter, &grid.items, x, width);
    }

    // The row and column of each item.
    let mut rows: Vec<Vec<(BoxId, usize, usize)>> = Vec::new();
    let mut column = count;
    for &id in &grid.items {
        let span = match painter.tree.boxes[id as usize].span {
            0 => count,
            span => (span as usize).min(count),
        };
        if column + span > count {
            rows.push(Vec::new());
            column = 0;
        }
        if let Some(row) = rows.last_mut() {
            row.push((id, column, span));
        }
        column += span;
    }

    let mut least = vec![0; count];
    let mut most = vec![0; count];
    for &(id, column, span) in rows.iter().flatten() {
        if span == 1 {
            let (min, max) = painter.outer(id);
            least[column] = least[column].max(min);
            most[column] = most[column].max(max);
        }
    }
    let room = width.saturating_sub(gap * (count as u32 - 1));
    let mut widths = vec![0u32; count];
    for (i, track) in tracks.iter().take(count).enumerate() {
        if let Track::Fixed(len) = *track {
            widths[i] = columns(len, width).unwrap_or(0).min(room);
        }
    }
    // Columns as wide as their contents, then the shares of what is left.
    let spare = room.saturating_sub(widths.iter().sum());
    let auto: Vec<usize> = (0..count).filter(|&i| tracks[i] == Track::Auto).collect();
    let wanted: u32 = auto.iter().map(|&i| most[i]).sum();
    for &i in &auto {
        widths[i] = if wanted <= spare {
            most[i]
        } else {
            let share = u64::from(spare) * u64::from(most[i]) / u64::from(wanted.max(1));
            (share as u32).max(least[i])
        };
    }
    let weights: Vec<u64> = tracks
        .iter()
        .take(count)
        .map(|t| match t {
            Track::Fr(share) => (share * 100.0) as u64,
            _ => 0,
        })
        .collect();
    let spare = room.saturating_sub(widths.iter().sum());
    share(&mut widths, &weights, spare);
    let too_narrow = widths
        .iter()
        .zip(&least)
        .any(|(&w, &min)| w < min.clamp(1, LEAST_COLUMN) || w < min.min(width / 2));
    if too_narrow || widths.iter().sum::<u32>() > room {
        return stack(painter, &grid.items, x, width);
    }
    let mut starts = Vec::with_capacity(count);
    let mut at = x;
    for &w in &widths {
        starts.push(at);
        at += w + gap;
    }
    for row in rows {
        if painter.full() {
            break;
        }
        let placed: Vec<(BoxId, u32, u32)> = row
            .iter()
            .map(|&(id, column, span)| {
                let last = column + span - 1;
                let own = starts[last] + widths[last] - starts[column];
                (id, starts[column], own)
            })
            .collect();
        side_by_side(painter, &placed, width);
    }
}
