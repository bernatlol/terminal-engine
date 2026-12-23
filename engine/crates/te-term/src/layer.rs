//! Putting a real picture and the cells of text together on the terminal, sending only what changed.
//!
//! The cells of the area of a picture that are blank (a space with the default style) show it; any other
//! cell is text over it. How that is achieved depends on the protocol:
//!
//! - With Sixel and iTerm2, writing on a cell wipes the picture from it. So the picture goes first and the
//!   text after it, blank cells under the picture are never written, and when text goes away the picture
//!   is sent again.
//! - With Kitty the picture is a layer under the text, and both change on their own.

use std::sync::Arc;

use te_core::graphics::{KITTY_REMOVE, Protocol};

use crate::cell::{Cell, CellGrid, char_width};
use crate::diff::{self, SYNC_BEGIN, SYNC_END};
use crate::graphics;

/// A real picture over a rectangle of cells.
#[derive(Debug, Clone)]
pub struct Picture {
    /// Column of the left edge.
    pub col: u16,
    /// Row of the top edge.
    pub row: u16,
    /// Columns it covers.
    pub cols: u16,
    /// Rows it covers.
    pub rows: u16,
    /// The protocol its data is in.
    pub protocol: Protocol,
    /// The sequences that draw it from the cursor position. A picture counts as new when this is not the
    /// same allocation as before, so keep the `Arc` while the picture does not change.
    pub data: Arc<Vec<u8>>,
}

impl Picture {
    /// `true` if showing `other` needs nothing to be sent after having shown `self`.
    fn same(&self, other: &Picture) -> bool {
        (self.col, self.row, self.cols, self.rows) == (other.col, other.row, other.cols, other.rows)
            && self.protocol == other.protocol
            && Arc::ptr_eq(&self.data, &other.data)
    }

    /// `true` if the cell number `i`, row by row in a grid of `width` columns, is in the area.
    fn covers(&self, i: usize, width: usize) -> bool {
        let (x, y) = (i % width, i / width);
        let within = |v: usize, from: u16, size: u16| {
            v >= usize::from(from) && v < usize::from(from) + usize::from(size)
        };
        within(x, self.col, self.cols) && within(y, self.row, self.rows)
    }
}

/// Turns the grid and the picture of each frame into the bytes that bring the terminal up to date.
#[derive(Debug, Default)]
pub(crate) struct Renderer {
    /// Last grid sent. `None` = the terminal knows nothing (at start, or after a resize).
    prev: Option<CellGrid>,
    /// The picture on the screen. It is remembered through a reset, to be able to remove it.
    picture: Option<Picture>,
    /// Bytes of the last frame, used to reserve the next buffer.
    last_len: usize,
}

impl Renderer {
    /// Forgets what the screen shows: the next frame is sent whole.
    pub(crate) fn reset(&mut self) {
        self.prev = None;
    }

    /// The bytes that show `grid` and `picture`, or `None` if nothing changed. The caller must send them.
    pub(crate) fn encode(&mut self, grid: &CellGrid, picture: Option<&Picture>) -> Option<Vec<u8>> {
        let picture = picture.filter(|p| {
            p.cols > 0
                && p.rows > 0
                && p.col < grid.cols()
                && p.row < grid.rows()
                && !p.data.is_empty()
        });
        let mut out = Vec::with_capacity(self.last_len.max(64));
        out.extend_from_slice(SYNC_BEGIN);

        if self
            .prev
            .as_ref()
            .is_some_and(|p| (p.cols(), p.rows()) != (grid.cols(), grid.rows()))
        {
            self.reset();
        }
        let width = usize::from(grid.cols()).max(1);
        let cells = grid.cells();
        let prev = self.prev.as_ref().map(CellGrid::cells);
        let blank = Cell::default();
        let changed = |i: usize| prev.is_none_or(|p| p[i] != cells[i]);
        // A wide character counts as under a picture if either of its halves is.
        let under = |p: &Picture, i: usize| {
            p.covers(i, width)
                || (char_width(cells[i].ch) == 2 && i % width + 1 < width && p.covers(i + 1, width))
        };

        let old = self.picture.take();
        let same = match (&old, picture) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        };
        let erasing = picture.filter(|p| p.protocol.text_erases());
        // Text that was over a picture and is gone leaves a hole in it.
        let holed = erasing.is_some_and(|p| {
            same && prev.is_some_and(|q| {
                (0..cells.len()).any(|i| cells[i] == blank && q[i] != blank && p.covers(i, width))
            })
        });
        let redraw = picture.is_some() && (!same || prev.is_none() || holed);
        // The cells a picture leaves behind are written even if they did not change, which wipes it.
        let leaving = old.as_ref().filter(|p| !same && p.protocol.text_erases());
        let wiped = |i: usize| leaving.is_some_and(|p| p.covers(i, width));

        let removed = old.as_ref().is_some_and(|p| !p.protocol.text_erases())
            && picture.is_none_or(|p| p.protocol.text_erases());
        if removed {
            out.extend_from_slice(KITTY_REMOVE);
        }

        let mut written = 0;
        match erasing.filter(|_| redraw) {
            Some(p) => {
                // First the cells around the picture, and blanks where text is to give way to it.
                let first = |i: usize| {
                    if under(p, i) {
                        cells[i] == blank && prev.is_none_or(|q| q[i] != blank)
                    } else {
                        changed(i) || wiped(i)
                    }
                };
                written += diff::encode_where(grid, first, &mut out).cells;
                draw(p, &mut out);
                // Then the text over it.
                let over = |i: usize| under(p, i) && cells[i] != blank;
                written += diff::encode_where(grid, over, &mut out).cells;
            }
            None => {
                let write = |i: usize| changed(i) || wiped(i);
                written += diff::encode_where(grid, write, &mut out).cells;
                if let Some(p) = picture.filter(|_| redraw) {
                    draw(p, &mut out);
                }
            }
        }

        self.picture = picture.cloned();
        if written == 0 && !redraw && !removed && self.prev.is_some() {
            return None;
        }
        out.extend_from_slice(SYNC_END);
        self.last_len = out.len();
        if let Some(prev) = self.prev.as_mut() {
            prev.copy_from(grid);
        } else {
            self.prev = Some(grid.clone());
        }
        Some(out)
    }
}

/// Appends the picture, with the cursor in its corner.
fn draw(picture: &Picture, out: &mut Vec<u8>) {
    graphics::sending(picture.protocol);
    let at = format!("\x1b[0m\x1b[{};{}H", picture.row + 1, picture.col + 1);
    out.extend_from_slice(at.as_bytes());
    out.extend_from_slice(&picture.data);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::{Color, Style};
    use crate::vt::VtScreen;

    const COLS: u16 = 9;
    const ROWS: u16 = 5;

    fn random(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 8) as usize
    }

    /// A picture that can be told apart from any other on the virtual screen.
    fn picture(protocol: Protocol, version: usize, area: (u16, u16, u16, u16)) -> Picture {
        let data = match protocol {
            Protocol::Sixel => format!("\x1bPq{version}\x1b\\"),
            Protocol::Kitty => format!("\x1b_Ga=T,v={version};x\x1b\\"),
            Protocol::Iterm2 => format!("\x1b]1337;File=v={version}:x\x07"),
        };
        let (col, row, cols, rows) = area;
        Picture {
            col,
            row,
            cols,
            rows,
            protocol,
            data: Arc::new(data.into_bytes()),
        }
    }

    /// Mostly blank, with some text, some of it wide or colored.
    fn text(grid: &mut CellGrid, state: &mut u64) {
        for _ in 0..random(state) % 5 {
            let col = (random(state) % usize::from(COLS)) as u16;
            let row = (random(state) % usize::from(ROWS)) as u16;
            let style = Style {
                bg: [Color::Default, Color::Indexed(4)][random(state) % 2],
                ..Style::default()
            };
            grid.put_text(col, row, ["a", "漢", " ", "xy"][random(state) % 4], style);
        }
    }

    /// What marks a cell of the test screen that shows a picture.
    fn mark(version: usize) -> Cell {
        Cell {
            ch: char::from_u32(0xE000 + version as u32).unwrap(),
            style: Style::default(),
        }
    }

    /// A terminal where text wipes the picture of its cell, as with Sixel: every frame must leave it
    /// showing the text, and the current picture in every other cell of its area, and no trace of others.
    #[test]
    fn text_and_a_picture_that_text_wipes_stay_right_frame_after_frame() {
        let mut state = 0x1234_5678_9ABC_DEF1u64;
        for protocol in [Protocol::Sixel, Protocol::Iterm2] {
            let mut renderer = Renderer::default();
            let mut screen = VtScreen::new(COLS, ROWS);
            let mut grid = CellGrid::new(COLS, ROWS);
            let mut shown: Option<(Picture, usize)> = None;
            let mut version = 0;
            for frame in 0..3000 {
                match random(&mut state) % 6 {
                    0 => shown = None,
                    1 => {
                        // Another picture, perhaps somewhere else.
                        version += 1;
                        let area = (
                            (random(&mut state) % 5) as u16,
                            (random(&mut state) % 3) as u16,
                            1 + (random(&mut state) % 6) as u16,
                            1 + (random(&mut state) % 4) as u16,
                        );
                        shown = Some((picture(protocol, version % 256, area), version % 256));
                    }
                    _ => {}
                }
                if random(&mut state).is_multiple_of(3) {
                    grid.clear();
                }
                if random(&mut state).is_multiple_of(2) {
                    text(&mut grid, &mut state);
                }
                if random(&mut state).is_multiple_of(40) {
                    // A resize: the terminal keeps whatever it had and the renderer starts over.
                    renderer.reset();
                }
                let current = shown.as_ref().map(|s| &s.0);
                if let Some(out) = renderer.encode(&grid, current) {
                    feed(&mut screen, &out, current);
                }
                let mut expected = VtScreen::new(COLS, ROWS).grid().clone();
                for row in 0..ROWS {
                    for col in 0..COLS {
                        let cell = *grid.get(col, row).unwrap();
                        let i = usize::from(row) * usize::from(COLS) + usize::from(col);
                        let cell = match &shown {
                            Some((p, v)) if cell == Cell::default() && p.covers(i, COLS.into()) => {
                                mark(*v)
                            }
                            _ => cell,
                        };
                        // A wide character whose right half shows the picture cannot exist.
                        expected.set(col, row, cell);
                    }
                }
                assert_eq!(
                    screen.grid(),
                    &expected,
                    "frame {frame}, {}",
                    protocol.name()
                );
            }
        }
    }

    /// Applies the output, marking the cells the picture covers at the point where it arrives.
    fn feed(screen: &mut VtScreen, out: &[u8], picture: Option<&Picture>) {
        let found = picture.and_then(|p| {
            out.windows(p.data.len())
                .position(|w| w == p.data.as_slice())
                .map(|at| (p, at))
        });
        let Some((p, at)) = found else {
            screen.feed(out);
            return;
        };
        screen.feed(&out[..at]);
        let version: usize = String::from_utf8_lossy(&p.data)
            .chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .trim_start_matches("1337")
            .parse()
            .unwrap();
        let mut grid = screen.grid().clone();
        for row in p.row..(p.row + p.rows).min(ROWS) {
            for col in p.col..(p.col + p.cols).min(COLS) {
                grid.set(col, row, mark(version));
            }
        }
        *screen = VtScreen::with_grid(grid);
        screen.feed(&out[at + p.data.len()..]);
    }

    #[test]
    fn an_unchanged_picture_is_not_sent_again() {
        let mut renderer = Renderer::default();
        let mut grid = CellGrid::new(COLS, ROWS);
        let p = picture(Protocol::Sixel, 1, (0, 0, COLS, ROWS));
        let sends = |out: &Option<Vec<u8>>| {
            out.as_ref()
                .is_some_and(|o| o.windows(p.data.len()).any(|w| w == p.data.as_slice()))
        };
        assert!(sends(&renderer.encode(&grid, Some(&p))));
        assert_eq!(renderer.encode(&grid, Some(&p)), None);
        assert_eq!(renderer.encode(&grid, Some(&p.clone())), None);
        // New text is written alone; text that goes away brings the picture back.
        grid.put_text(1, 1, "hi", Style::default());
        let out = renderer.encode(&grid, Some(&p));
        assert!(out.is_some() && !sends(&out));
        grid.clear();
        assert!(sends(&renderer.encode(&grid, Some(&p))));
        // After a resize everything goes again.
        renderer.reset();
        assert!(sends(&renderer.encode(&grid, Some(&p))));
    }

    #[test]
    fn a_kitty_picture_is_left_alone_by_text_and_removed_when_it_goes() {
        let mut renderer = Renderer::default();
        let mut screen = VtScreen::new(COLS, ROWS);
        let mut grid = CellGrid::new(COLS, ROWS);
        let p = picture(Protocol::Kitty, 1, (2, 1, 4, 3));
        screen.feed(&renderer.encode(&grid, Some(&p)).unwrap());
        let drawn = screen.picture().unwrap();
        assert_eq!((drawn.col, drawn.row, screen.pictures()), (2, 1, 1));
        grid.put_text(3, 2, "hi", Style::default());
        screen.feed(&renderer.encode(&grid, Some(&p)).unwrap());
        grid.clear();
        screen.feed(&renderer.encode(&grid, Some(&p)).unwrap());
        // Text came and went: the picture was sent once.
        assert_eq!(screen.pictures(), 1);
        assert_eq!(screen.grid(), &grid);
        renderer.reset();
        screen.feed(&renderer.encode(&grid, Some(&p)).unwrap());
        assert_eq!(screen.pictures(), 2);
        // Gone, even right after a reset.
        renderer.reset();
        screen.feed(&renderer.encode(&grid, None).unwrap());
        assert_eq!(screen.picture(), None);
        assert_eq!(renderer.encode(&grid, None), None);
    }

    #[test]
    fn pictures_with_nothing_to_show_are_ignored() {
        let mut renderer = Renderer::default();
        let grid = CellGrid::new(COLS, ROWS);
        for area in [(0, 0, 0, 3), (0, 0, 3, 0), (COLS, 0, 1, 1), (0, ROWS, 1, 1)] {
            let p = picture(Protocol::Sixel, 1, area);
            let out = renderer.encode(&grid, Some(&p));
            assert!(out.is_none_or(|o| !o.windows(3).any(|w| w == b"\x1bPq")));
        }
        // A grid of another size starts over, even without a reset.
        for (cols, rows) in [(0, 0), (COLS + 3, ROWS + 1)] {
            assert!(renderer.encode(&CellGrid::new(cols, rows), None).is_some());
        }
    }
}
