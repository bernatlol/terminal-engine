//! Frame-to-frame diff: only the cells that changed are written.

use crate::cell::{Attrs, CONTINUATION, CellGrid, Color, Style, char_width};

/// Start marker of a synchronized frame: the terminal shows it all at once.
pub const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
/// End marker of a synchronized frame.
pub const SYNC_END: &[u8] = b"\x1b[?2026l";

/// Result of encoding a diff.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DiffStats {
    /// Cells written.
    pub cells: usize,
    /// Bytes appended to the buffer.
    pub bytes: usize,
}

/// Appends to `out` the sequences that take the screen from `prev` to `next`.
///
/// With `prev = None` the terminal knows nothing, so the whole grid is written.
/// Adds no sync markers and nothing at all if there are no changes.
pub fn encode(prev: Option<&CellGrid>, next: &CellGrid, out: &mut Vec<u8>) -> DiffStats {
    if let Some(p) = prev {
        debug_assert_eq!(
            p.cells().len(),
            next.cells().len(),
            "the grids must have the same size"
        );
    }
    let cells = next.cells();
    // The cells that changed.
    encode_where(next, |i| prev.is_none_or(|p| p.cells()[i] != cells[i]), out)
}

/// Appends to `out` the sequences that write the cells of `next` for which `write` gives `true`, by
/// their index row by row.
pub(crate) fn encode_where(
    next: &CellGrid,
    write: impl Fn(usize) -> bool,
    out: &mut Vec<u8>,
) -> DiffStats {
    let start = out.len();
    let cols = usize::from(next.cols());
    let rows = usize::from(next.rows());
    let cells = next.cells();

    // 1. Which cells to write.
    let mut dirty: Vec<bool> = (0..cells.len()).map(write).collect();
    // 2. A wide character is written whole: if its second half changes, rewrite the first half too.
    for i in 0..cells.len() {
        let x = i % cols.max(1);
        if dirty[i] && cells[i].ch == CONTINUATION && x > 0 && char_width(cells[i - 1].ch) == 2 {
            dirty[i - 1] = true;
        }
    }

    // 3. Write the marked cells, grouped into runs.
    let mut st = State {
        cursor: None,
        style: None,
        cols,
    };
    let mut changed = 0;
    for y in 0..rows {
        let mut x = 0;
        while x < cols {
            let i = y * cols + x;
            let cell = cells[i];
            if !dirty[i] || cell.ch == CONTINUATION {
                x += 1;
                continue;
            }
            let width = usize::from(char_width(cell.ch));
            let (ch, width) = if x + width > cols {
                (' ', 1)
            } else {
                (cell.ch, width)
            };
            st.goto(out, x, y);
            st.style(out, cell.style);
            st.put(out, x, y, ch, width);
            changed += 1;
            x += width;
        }
    }

    DiffStats {
        cells: changed,
        bytes: out.len() - start,
    }
}

/// What we know about the terminal's state while we write.
struct State {
    /// Cursor position, or `None` if we do not know it (e.g. after writing in the last column).
    cursor: Option<(usize, usize)>,
    /// Active style, or `None` if we do not know it.
    style: Option<Style>,
    cols: usize,
}

impl State {
    fn goto(&mut self, out: &mut Vec<u8>, x: usize, y: usize) {
        if self.cursor == Some((x, y)) {
            return;
        }
        out.extend_from_slice(b"\x1b[");
        push_num(out, y + 1);
        out.push(b';');
        push_num(out, x + 1);
        out.push(b'H');
        self.cursor = Some((x, y));
    }

    fn style(&mut self, out: &mut Vec<u8>, next: Style) {
        if self.style == Some(next) {
            return;
        }
        match self.style {
            Some(cur) if cur.attrs == next.attrs => {
                // Only the colors change: the color sequences are enough.
                out.extend_from_slice(b"\x1b[");
                let mut first = true;
                if cur.fg != next.fg {
                    push_color(out, &mut first, 38, 39, next.fg);
                }
                if cur.bg != next.bg {
                    push_color(out, &mut first, 48, 49, next.bg);
                }
                out.push(b'm');
            }
            _ => {
                // Unknown style, or the attributes change: reset and apply everything.
                out.extend_from_slice(b"\x1b[0");
                push_attrs(out, next.attrs);
                let mut first = false;
                if next.fg != Color::Default {
                    push_color(out, &mut first, 38, 39, next.fg);
                }
                if next.bg != Color::Default {
                    push_color(out, &mut first, 48, 49, next.bg);
                }
                out.push(b'm');
            }
        }
        self.style = Some(next);
    }

    fn put(&mut self, out: &mut Vec<u8>, x: usize, y: usize, ch: char, width: usize) {
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        let nx = x + width;
        self.cursor = if nx < self.cols { Some((nx, y)) } else { None };
    }
}

fn push_color(out: &mut Vec<u8>, first: &mut bool, set: u8, reset: u8, color: Color) {
    if !*first {
        out.push(b';');
    }
    *first = false;
    match color {
        Color::Default => push_num(out, usize::from(reset)),
        // The 16 ANSI colors have short forms: 30-37 and 90-97 (foreground), 40-47 and 100-107 (background).
        Color::Indexed(n @ 0..=7) => push_num(out, usize::from(set - 8 + n)),
        Color::Indexed(n @ 8..=15) => push_num(out, usize::from(set + 52 + (n - 8))),
        Color::Indexed(n) => {
            push_num(out, usize::from(set));
            out.extend_from_slice(b";5;");
            push_num(out, usize::from(n));
        }
        Color::Rgb(r, g, b) => {
            push_num(out, usize::from(set));
            out.extend_from_slice(b";2;");
            push_num(out, usize::from(r));
            out.push(b';');
            push_num(out, usize::from(g));
            out.push(b';');
            push_num(out, usize::from(b));
        }
    }
}

fn push_attrs(out: &mut Vec<u8>, attrs: Attrs) {
    if attrs.contains(Attrs::BOLD) {
        out.extend_from_slice(b";1");
    }
    if attrs.contains(Attrs::ITALIC) {
        out.extend_from_slice(b";3");
    }
    if attrs.contains(Attrs::UNDERLINE) {
        out.extend_from_slice(b";4");
    }
    if attrs.contains(Attrs::BLINK) {
        out.extend_from_slice(b";5");
    }
    if attrs.contains(Attrs::REVERSE) {
        out.extend_from_slice(b";7");
    }
}

/// Writes a number without going through `format!` (this path runs thousands of times per frame).
fn push_num(out: &mut Vec<u8>, mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::Cell;

    fn cell(ch: char) -> Cell {
        Cell {
            ch,
            style: Style::default(),
        }
    }

    #[test]
    fn no_changes_write_nothing() {
        let a = CellGrid::new(5, 3);
        let mut out = Vec::new();
        let stats = encode(Some(&a), &a, &mut out);
        assert_eq!(stats, DiffStats { cells: 0, bytes: 0 });
        assert!(out.is_empty());
    }

    #[test]
    fn one_change_produces_exact_sequence() {
        let a = CellGrid::new(5, 3);
        let mut b = a.clone();
        b.set(
            4,
            2,
            Cell {
                ch: 'X',
                style: Style {
                    fg: Color::Rgb(255, 0, 0),
                    ..Style::default()
                },
            },
        );
        let mut out = Vec::new();
        encode(Some(&a), &b, &mut out);
        assert_eq!(out, "\x1b[3;5H\x1b[0;38;2;255;0;0mX".as_bytes());
    }

    #[test]
    fn adjacent_cells_do_not_repeat_the_cursor() {
        let a = CellGrid::new(5, 1);
        let mut b = a.clone();
        b.set(0, 0, cell('A'));
        b.set(1, 0, cell('B'));
        let mut out = Vec::new();
        encode(Some(&a), &b, &mut out);
        assert_eq!(out, b"\x1b[1;1H\x1b[0mAB");
    }

    #[test]
    fn wide_char_is_written_once() {
        let a = CellGrid::new(4, 1);
        let mut b = a.clone();
        b.put_text(0, 0, "漢", Style::default());
        let mut out = Vec::new();
        let stats = encode(Some(&a), &b, &mut out);
        assert_eq!(out, "\x1b[1;1H\x1b[0m漢".as_bytes());
        assert_eq!(stats.cells, 1);
    }

    #[test]
    fn palette_colors_use_the_shortest_form() {
        let a = CellGrid::new(4, 1);
        let mut b = a.clone();
        for (x, (fg, bg)) in [(1, 4), (9, 15), (16, 255), (7, 8)].into_iter().enumerate() {
            b.set(
                x as u16,
                0,
                Cell {
                    ch: 'x',
                    style: Style {
                        fg: Color::Indexed(fg),
                        bg: Color::Indexed(bg),
                        ..Style::default()
                    },
                },
            );
        }
        let mut out = Vec::new();
        encode(Some(&a), &b, &mut out);
        assert_eq!(
            out,
            b"\x1b[1;1H\x1b[0;31;44mx\x1b[91;107mx\x1b[38;5;16;48;5;255mx\x1b[37;100mx"
        );
        let mut screen = crate::vt::VtScreen::new(4, 1);
        screen.feed(&out);
        assert_eq!(screen.grid(), &b);
    }

    #[test]
    fn first_frame_writes_everything() {
        let b = CellGrid::new(3, 2);
        let mut out = Vec::new();
        let stats = encode(None, &b, &mut out);
        assert_eq!(stats.cells, 6);
    }

    /// Xorshift generator: reproducible tests without dependencies.
    fn random(s: &mut u64) -> u64 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        *s
    }

    fn style_random(s: &mut u64) -> Style {
        const COLORS: [Color; 6] = [
            Color::Default,
            Color::Rgb(255, 0, 0),
            Color::Rgb(0, 255, 0),
            Color::Rgb(10, 20, 30),
            Color::Indexed(3),
            Color::Indexed(200),
        ];
        const ATTRS: [Attrs; 5] = [
            Attrs::NONE,
            Attrs::BOLD,
            Attrs::REVERSE,
            Attrs::ITALIC,
            Attrs::BLINK,
        ];
        Style {
            fg: COLORS[(random(s) % 6) as usize],
            bg: COLORS[(random(s) % 6) as usize],
            attrs: ATTRS[(random(s) % 5) as usize],
        }
    }

    /// Fills a row with wide and narrow characters, keeping them consistent.
    fn fill_row(g: &mut CellGrid, y: u16, s: &mut u64) {
        const CHARS: [char; 8] = [' ', 'a', 'é', '漢', '█', '#', 'Ω', '▀'];
        let cols = g.cols();
        let mut x = 0;
        while x < cols {
            let style = style_random(s);
            let ch = CHARS[(random(s) % CHARS.len() as u64) as usize];
            let w = char_width(ch);
            if x + w <= cols {
                g.set(x, y, Cell { ch, style });
                if w == 2 {
                    g.set(
                        x + 1,
                        y,
                        Cell {
                            ch: CONTINUATION,
                            style,
                        },
                    );
                }
                x += w;
            } else {
                g.set(x, y, Cell { ch: ' ', style });
                x += 1;
            }
        }
    }

    fn random_grid(s: &mut u64, cols: u16, rows: u16) -> CellGrid {
        let mut g = CellGrid::new(cols, rows);
        for y in 0..rows {
            fill_row(&mut g, y, s);
        }
        g
    }

    /// What the terminal shows after receiving `bytes`, according to our interpreter.
    fn apply(screen: &mut crate::vt::VtScreen, bytes: &[u8]) {
        screen.feed(bytes);
    }

    #[test]
    fn virtual_screen_matches_grid() {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..300 {
            let cols = (random(&mut s) % 24 + 1) as u16;
            let rows = (random(&mut s) % 6 + 1) as u16;
            let prev = random_grid(&mut s, cols, rows);
            let mut next = prev.clone();
            for y in 0..rows {
                if random(&mut s).is_multiple_of(3) {
                    fill_row(&mut next, y, &mut s);
                }
            }
            let mut screen = crate::vt::VtScreen::with_grid(prev.clone());
            let mut out = Vec::new();
            encode(Some(&prev), &next, &mut out);
            apply(&mut screen, &out);
            assert_eq!(screen.grid(), &next, "failed with {cols}x{rows}");
        }
    }

    #[test]
    fn several_frames_in_a_row_without_reset() {
        let mut s = 0xDEAD_BEEF_1234_5678u64;
        let (cols, rows) = (17u16, 5u16);
        let mut screen = crate::vt::VtScreen::new(cols, rows);
        let mut previous: Option<CellGrid> = None;
        for _ in 0..40 {
            let current = random_grid(&mut s, cols, rows);
            let mut out = Vec::new();
            encode(previous.as_ref(), &current, &mut out);
            apply(&mut screen, &out);
            assert_eq!(screen.grid(), &current);
            previous = Some(current);
        }
    }

    #[test]
    fn first_frame_full_on_empty_screen() {
        let mut s = 42u64;
        let g = random_grid(&mut s, 9, 4);
        let mut screen = crate::vt::VtScreen::new(9, 4);
        let mut out = Vec::new();
        encode(None, &g, &mut out);
        apply(&mut screen, &out);
        assert_eq!(screen.grid(), &g);
    }
}
