//! Drawing on a grid of cells, inside a clipping rectangle.

use te_core::cell::{Attrs, CONTINUATION, Cell, CellGrid, Color, Style, char_width};
use unicode_segmentation::UnicodeSegmentation;

use crate::text::shown;

/// A rectangle of cells. It may lie partly outside the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    /// Left column.
    pub x: i32,
    /// Top row.
    pub y: i32,
    /// Width in cells.
    pub w: i32,
    /// Height in cells.
    pub h: i32,
}

impl Rect {
    /// A rectangle; negative sizes become 0.
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            x,
            y,
            w: w.max(0),
            h: h.max(0),
        }
    }

    /// The column after the last one.
    pub fn right(self) -> i32 {
        self.x + self.w
    }

    /// The row after the last one.
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    /// `true` if the cell at (`x`, `y`) is inside.
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The cells that are in both.
    pub fn intersect(self, other: Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Rect::new(
            x,
            y,
            self.right().min(other.right()) - x,
            self.bottom().min(other.bottom()) - y,
        )
    }

    /// `true` if it holds no cell.
    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// Where widgets draw: a grid and the rectangle they may touch.
pub(crate) struct Canvas<'a> {
    pub grid: &'a mut CellGrid,
    pub clip: Rect,
}

/// The color a cell of the picture shows behind a letter written over it.
fn behind(cell: &Cell) -> Color {
    // A full block is all foreground; in every other case the background is the better guess.
    if cell.ch == '█' {
        cell.style.fg
    } else {
        cell.style.bg
    }
}

impl Canvas<'_> {
    /// A canvas for the part of this one inside `clip`.
    pub fn clipped(&mut self, clip: Rect) -> Canvas<'_> {
        Canvas {
            clip: self.clip.intersect(clip),
            grid: self.grid,
        }
    }

    /// Writes one character. A default background keeps the color that was there.
    pub fn put(&mut self, x: i32, y: i32, ch: char, style: Style) {
        let mut style = style;
        if style.bg == Color::Default
            && !style.attrs.contains(Attrs::REVERSE)
            && let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y))
            && let Some(under) = self.grid.get(cx, cy)
        {
            style.bg = behind(under);
        }
        self.set(x, y, ch, style);
    }

    /// Writes one character with exactly this style.
    fn set(&mut self, x: i32, y: i32, ch: char, style: Style) {
        if !self.clip.contains(x, y) {
            return;
        }
        let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y)) else {
            return;
        };
        // A wide character cut by the edge of the clip rectangle shows as a space.
        let ch = if char_width(ch) == 2 && !self.clip.contains(x + 1, y) {
            ' '
        } else {
            ch
        };
        if ch == CONTINUATION {
            return;
        }
        self.grid.set(cx, cy, Cell { ch, style });
    }

    /// Writes a line of text from (`x`, `y`) and returns the column after it. Clusters that do not fit in
    /// the clip rectangle are not drawn.
    pub fn text(&mut self, x: i32, y: i32, text: &str, style: Style) -> i32 {
        let mut cx = x;
        for cluster in text.graphemes(true) {
            for ch in shown(cluster) {
                if cx >= self.clip.right() {
                    return cx;
                }
                let width = i32::from(char_width(ch));
                if width == 2 && cx == self.clip.x - 1 {
                    // Half of it is inside on the left.
                    self.put(cx + 1, y, ' ', style);
                } else {
                    self.put(cx, y, ch, style);
                }
                cx += width;
            }
        }
        cx
    }

    /// Fills a rectangle with spaces of `style`, covering what was there.
    pub fn fill(&mut self, rect: Rect, style: Style) {
        let area = rect.intersect(self.clip);
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                self.set(x, y, ' ', style);
            }
        }
    }

    /// Gives the cells of `rect` the style `style`, keeping their characters.
    pub fn restyle(&mut self, rect: Rect, style: Style) {
        let area = rect.intersect(self.clip);
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y)) else {
                    continue;
                };
                if let Some(&cell) = self.grid.get(cx, cy)
                    && cell.ch != CONTINUATION
                {
                    self.grid.set(cx, cy, Cell { style, ..cell });
                }
            }
        }
    }

    /// A simulated shadow: darkens the cell strip to the right of and below `rect`.
    pub fn shadow(&mut self, rect: Rect) {
        let below = Rect::new(rect.x + 1, rect.bottom(), rect.w, 1);
        let right = Rect::new(rect.right(), rect.y + 1, 1, rect.h - 1);
        for strip in [below, right] {
            let area = strip.intersect(self.clip);
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    self.darken(x, y);
                }
            }
        }
    }

    /// Makes a cell darker.
    pub fn darken(&mut self, x: i32, y: i32) {
        let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y)) else {
            return;
        };
        let Some(&cell) = self.grid.get(cx, cy) else {
            return;
        };
        if cell.ch == CONTINUATION {
            return;
        }
        let dim = |color, fallback| match color {
            Color::Rgb(r, g, b) => Color::Rgb(r / 2, g / 2, b / 2),
            _ => fallback,
        };
        let style = Style {
            fg: dim(cell.style.fg, Color::Indexed(8)),
            bg: dim(cell.style.bg, Color::Rgb(0, 0, 0)),
            ..cell.style
        };
        self.grid.set(cx, cy, Cell { style, ..cell });
    }
}
