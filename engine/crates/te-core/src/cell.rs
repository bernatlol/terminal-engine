//! Cells and grids: what the terminal shows, cell by cell.
//!
//! A [`CellGrid`] is always consistent with what a terminal can display: a wide character is followed by
//! its [`CONTINUATION`] cell, and no cell holds a control character or a zero-width character (either one
//! would move the terminal cursor differently from the grid).

use unicode_width::UnicodeWidthChar;

/// Marker for the second half of a wide character (it takes 2 cells).
///
/// The continuation cell takes the style of the wide character that precedes it.
pub const CONTINUATION: char = '\0';

/// Color of a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Color {
    /// The terminal's default color.
    #[default]
    Default,
    /// Palette color: 0-15 are the ANSI colors, 16-255 the xterm-256 ones.
    Indexed(u8),
    /// 24-bit color.
    Rgb(u8, u8, u8),
}

/// Text attributes, stored as bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Attrs(u8);

impl Attrs {
    /// No attributes.
    pub const NONE: Attrs = Attrs(0);
    /// Bold.
    pub const BOLD: Attrs = Attrs(1);
    /// Italic.
    pub const ITALIC: Attrs = Attrs(2);
    /// Underline.
    pub const UNDERLINE: Attrs = Attrs(4);
    /// Inverted colors.
    pub const REVERSE: Attrs = Attrs(8);
    /// Blinking text.
    pub const BLINK: Attrs = Attrs(16);

    /// `true` if all the bits of `other` are set.
    pub fn contains(self, other: Attrs) -> bool {
        self.0 & other.0 == other.0
    }

    /// The attributes of `self` plus those of `other`.
    pub fn with(self, other: Attrs) -> Attrs {
        Attrs(self.0 | other.0)
    }

    /// The attributes of `self` without those of `other`.
    pub fn without(self, other: Attrs) -> Attrs {
        Attrs(self.0 & !other.0)
    }
}

/// Style of a cell: colors and attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    /// Text color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    /// Text attributes.
    pub attrs: Attrs,
}

/// One cell: a character with its style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// The character shown, or [`CONTINUATION`].
    pub ch: char,
    /// Style of the cell.
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            ch: ' ',
            style: Style::default(),
        }
    }
}

/// Width in cells of a character: 1 or 2. Characters a grid never stores (see [`CellGrid::set`]) count
/// as 1.
pub fn char_width(ch: char) -> u16 {
    // Fast path: printable ASCII is by far the most common case.
    if (' '..='~').contains(&ch) {
        return 1;
    }
    if ch.width() == Some(2) { 2 } else { 1 }
}

/// Replaces characters that would break the screen layout with a space: control characters, zero-width
/// ones and the odd ones wider than two cells (U+17D8 is three).
fn printable(ch: char) -> char {
    if (' '..='~').contains(&ch) {
        return ch;
    }
    match ch.width() {
        Some(1 | 2) if !ch.is_control() => ch,
        _ => ' ',
    }
}

/// A grid of `cols` × `rows` cells, stored row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellGrid {
    cols: u16,
    rows: u16,
    cells: Vec<Cell>,
}

impl CellGrid {
    /// A grid filled with spaces and the default style.
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); usize::from(cols) * usize::from(rows)],
        }
    }

    /// Number of columns.
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Number of rows.
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// All cells, row by row.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// Cell at (x, y), or `None` if it is outside the grid.
    pub fn get(&self, x: u16, y: u16) -> Option<&Cell> {
        if x < self.cols && y < self.rows {
            self.cells.get(self.index(x, y))
        } else {
            None
        }
    }

    /// Writes one cell. Positions outside the grid are ignored.
    ///
    /// The grid stays consistent: overwriting half of a wide character blanks the other half, a wide
    /// character also claims the cell to its right (and becomes a space in the last column), and control or
    /// zero-width characters are stored as spaces.
    pub fn set(&mut self, x: u16, y: u16, cell: Cell) {
        if x >= self.cols || y >= self.rows {
            return;
        }
        let i = self.index(x, y);
        let old = self.cells[i].ch;
        let mut cell = cell;

        if cell.ch == CONTINUATION {
            // Only valid right after its wide character.
            if x > 0 && char_width(self.cells[i - 1].ch) == 2 {
                self.cells[i] = cell;
                return;
            }
            cell.ch = ' ';
        } else {
            cell.ch = printable(cell.ch);
        }

        // This cell was the second half of a wide character: the first half cannot stay.
        if old == CONTINUATION && x > 0 {
            self.cells[i - 1].ch = ' ';
        }
        let wide = char_width(cell.ch) == 2;
        if wide && x + 1 >= self.cols {
            cell.ch = ' ';
        }
        let wide = char_width(cell.ch) == 2;
        // This cell was the first half of a wide character: its second half cannot stay.
        if !wide && old != CONTINUATION && char_width(old) == 2 && x + 1 < self.cols {
            self.cells[i + 1].ch = ' ';
        }
        self.cells[i] = cell;

        if wide {
            // The cell to the right may start another wide character: blank its second half.
            let next = self.cells[i + 1].ch;
            if next != CONTINUATION && char_width(next) == 2 && x + 2 < self.cols {
                self.cells[i + 2].ch = ' ';
            }
            self.cells[i + 1] = Cell {
                ch: CONTINUATION,
                style: cell.style,
            };
        }
    }

    /// Resets every cell to a space with the default style.
    pub fn clear(&mut self) {
        self.cells.fill(Cell::default());
    }

    /// Changes the size and clears the grid.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        *self = CellGrid::new(cols, rows);
    }

    /// Copies the contents of `other`. If the sizes differ, rebuilds the grid as a copy of `other`.
    pub fn copy_from(&mut self, other: &CellGrid) {
        if self.cols == other.cols && self.rows == other.rows {
            self.cells.copy_from_slice(&other.cells);
        } else {
            *self = other.clone();
        }
    }

    /// Writes `text` from (x, y) with `style`. Stops at the right edge; zero-width and control
    /// characters are skipped. Returns the column right after the written text.
    pub fn put_text(&mut self, x: u16, y: u16, text: &str, style: Style) -> u16 {
        let mut cx = x;
        if y >= self.rows {
            return x;
        }
        for ch in text.chars() {
            if ch.width().unwrap_or(0) == 0 {
                continue;
            }
            let width = char_width(ch);
            if cx.saturating_add(width) > self.cols {
                break;
            }
            self.set(cx, y, Cell { ch, style });
            cx += width;
        }
        cx
    }

    fn index(&self, x: u16, y: u16) -> usize {
        usize::from(y) * usize::from(self.cols) + usize::from(x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(ch: char) -> Cell {
        Cell {
            ch,
            style: Style::default(),
        }
    }

    fn text(g: &CellGrid) -> String {
        g.cells().iter().map(|c| c.ch).collect()
    }

    /// Every wide character is followed by its continuation, and there is no other continuation.
    fn assert_consistent(g: &CellGrid) {
        for y in 0..g.rows() {
            let mut x = 0;
            while x < g.cols() {
                let ch = g.get(x, y).unwrap().ch;
                assert_ne!(ch, CONTINUATION, "stray continuation at {x},{y}");
                assert_eq!(printable(ch), ch, "unprintable {ch:?} at {x},{y}");
                if char_width(ch) == 2 {
                    assert_eq!(g.get(x + 1, y).map(|c| c.ch), Some(CONTINUATION));
                    x += 1;
                }
                x += 1;
            }
        }
    }

    #[test]
    fn wide_text_takes_two_cells() {
        let mut g = CellGrid::new(6, 1);
        let end = g.put_text(0, 0, "a漢b", Style::default());
        assert_eq!(end, 4);
        assert_eq!(g.get(1, 0).map(|c| c.ch), Some('漢'));
        assert_eq!(g.get(2, 0).map(|c| c.ch), Some(CONTINUATION));
        assert_eq!(g.get(3, 0).map(|c| c.ch), Some('b'));
    }

    #[test]
    fn text_is_cut_at_the_edge() {
        let mut g = CellGrid::new(3, 1);
        // The wide character does not fit in the last cell, so the text stops before it.
        let end = g.put_text(0, 0, "ab漢", Style::default());
        assert_eq!(end, 2);
        assert_eq!(g.get(2, 0).map(|c| c.ch), Some(' '));
    }

    #[test]
    fn writes_outside_the_grid_are_ignored() {
        let mut g = CellGrid::new(2, 2);
        g.set(5, 5, cell('x'));
        assert!(g.get(5, 5).is_none());
        assert_eq!(g.cells().len(), 4);
    }

    #[test]
    fn overwriting_half_of_a_wide_character_blanks_the_other_half() {
        let mut g = CellGrid::new(4, 1);
        g.put_text(0, 0, "漢字", Style::default());
        g.set(1, 0, cell('x'));
        assert_eq!(text(&g), " x字\0");
        g.set(2, 0, cell('y'));
        assert_eq!(text(&g), " xy ");
        assert_consistent(&g);
    }

    #[test]
    fn wide_character_over_wide_pair() {
        let mut g = CellGrid::new(4, 1);
        g.put_text(1, 0, "漢", Style::default());
        g.set(0, 0, cell('字'));
        assert_eq!(text(&g), "字\0  ");
        assert_consistent(&g);
    }

    #[test]
    fn wide_character_in_the_last_column_becomes_a_space() {
        let mut g = CellGrid::new(2, 1);
        g.set(1, 0, cell('漢'));
        assert_eq!(text(&g), "  ");
        assert_consistent(&g);
    }

    #[test]
    fn control_and_zero_width_characters_never_reach_the_grid() {
        let mut g = CellGrid::new(4, 1);
        g.set(0, 0, cell('\x1b'));
        g.set(1, 0, cell('\n'));
        g.set(2, 0, cell('\u{301}'));
        assert_eq!(text(&g), "    ");
        // In text, a combining accent is dropped instead of taking a cell.
        let end = g.put_text(0, 0, "e\u{301}\tz", Style::default());
        assert_eq!(end, 2);
        assert_eq!(text(&g), "ez  ");
        assert_consistent(&g);
    }

    #[test]
    fn characters_wider_than_two_cells_become_a_space() {
        // KHMER SIGN BEYYAL is three cells wide.
        assert_eq!(char_width('\u{17d8}'), 1);
        let mut g = CellGrid::new(4, 1);
        let end = g.put_text(0, 0, "a\u{17d8}b", Style::default());
        assert_eq!(end, 3);
        assert_eq!(text(&g), "a b ");
        assert_consistent(&g);
    }

    #[test]
    fn random_writes_keep_the_grid_consistent() {
        const CHARS: [char; 6] = [' ', 'a', '漢', '字', CONTINUATION, '\x07'];
        let mut g = CellGrid::new(5, 2);
        let mut s = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..5000 {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let ch = CHARS[(s % 6) as usize];
            g.set(((s >> 8) % 6) as u16, ((s >> 16) % 3) as u16, cell(ch));
            assert_consistent(&g);
        }
    }
}
