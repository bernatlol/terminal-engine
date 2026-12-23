//! Layout in terminal cells: a styled document becomes rows of text, colored areas and places that can
//! be activated, for one width of the screen.

mod block;
mod boxes;
mod inline;
mod table;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use url::Url;

use crate::dom::{Dom, NodeId};
use crate::limits::Limits;
use crate::style::{Rgb, Styles};

/// CSS pixels of a cell.
pub(crate) const CELL_WIDTH: f32 = 8.0;
pub(crate) const CELL_HEIGHT: f32 = 16.0;

/// Widest page: longer lines are hard to read, and wider "screens" get desktop layouts with columns.
pub(crate) const MAX_WIDTH: u16 = 125;

/// The width of the page on a screen of `cols` columns.
pub(crate) fn page_width(cols: u16) -> u16 {
    cols.clamp(1, MAX_WIDTH)
}

/// How a run of text looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Look {
    pub(crate) fg: Rgb,
    /// Over the areas behind it; `None` shows them.
    pub(crate) bg: Option<Rgb>,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Span {
    /// Column in the page.
    pub(crate) x: u32,
    pub(crate) text: String,
    /// Cells the text takes.
    pub(crate) width: u32,
    pub(crate) look: Look,
    /// The entry of [`Layout::targets`] this belongs to.
    pub(crate) target: Option<u32>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Line {
    pub(crate) spans: Vec<Span>,
}

/// A colored area, in cells; the ends are not included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Area {
    pub(crate) x0: u32,
    pub(crate) x1: u32,
    pub(crate) y0: u32,
    pub(crate) y1: u32,
    pub(crate) color: Rgb,
}

/// Something on the page that can be activated.
#[derive(Debug, Clone)]
pub(crate) enum Target {
    Link(Url),
    /// A form control. It is shown but cannot be used yet.
    Control,
}

#[derive(Debug, Default)]
pub(crate) struct Layout {
    /// The width it was made for.
    pub(crate) width: u16,
    /// Columns used: more than the width when preformatted text is wider.
    pub(crate) content_width: u32,
    /// One entry per row.
    pub(crate) lines: Vec<Line>,
    /// In the order they are painted.
    pub(crate) areas: Vec<Area>,
    /// In document order.
    pub(crate) targets: Vec<Target>,
    /// The row of each element with an `id` (or an `a` with a `name`).
    pub(crate) anchors: HashMap<String, u32>,
    /// The first row of each element that starts a row, to keep the place when the width changes.
    pub(crate) places: Vec<(NodeId, u32)>,
    /// The background of the whole page.
    pub(crate) canvas: Option<Rgb>,
    /// The page was cut at the row limit.
    pub(crate) truncated: bool,
}

/// Lays out the document for a screen of `cols` columns. A layout that takes too long is made again with
/// tables taken apart, which is quick.
pub(crate) fn layout(
    dom: &Dom,
    styles: &Styles,
    base: &Url,
    cols: u16,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Layout {
    let width = page_width(cols);
    let tree = boxes::build(dom, styles, base, limits);
    let deadline = Instant::now() + limits.layout_time;
    let stop = || cancel.load(Ordering::Relaxed);
    let result = block::run(&tree, width, limits, Some(deadline), &stop).unwrap_or_else(|| {
        tracing::warn!("layout took too long, tables are not arranged");
        block::run(&tree, width, limits, None, &stop).unwrap_or_default()
    });
    Layout {
        width,
        targets: tree.targets,
        canvas: tree.canvas,
        ..result
    }
}

#[cfg(test)]
mod tests;
