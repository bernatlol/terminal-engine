//! Minimal interpreter for the sequences the engine emits.
//!
//! Applies output bytes to a virtual screen. That lets us check, without a real terminal, that the output
//! leaves the screen identical to the grid. It understands: cursor position (CUP), SGR (24-bit colors and
//! attributes, palette colors), full clear, and UTF-8 text. Everything else is ignored, including whole
//! strings (DCS, APC, OSC): the pictures among them are kept aside, with where they were drawn.

use crate::cell::{Attrs, CONTINUATION, Cell, CellGrid, Color, Style, char_width};

/// A picture that reached the virtual screen: the cell it was drawn from and its sequences, as they came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    /// Column of the cursor.
    pub col: u16,
    /// Row of the cursor.
    pub row: u16,
    /// The sequences of the picture.
    pub data: Vec<u8>,
}

/// Virtual screen of a simple terminal.
#[derive(Debug, Clone)]
pub struct VtScreen {
    grid: CellGrid,
    x: u16,
    y: u16,
    style: Style,
    /// The last column is full: the next character jumps to the next line.
    pending_wrap: bool,
    /// The last picture, and how many have arrived.
    picture: Option<Drawn>,
    pictures: u64,
}

impl VtScreen {
    /// An empty screen of `cols` × `rows`.
    pub fn new(cols: u16, rows: u16) -> Self {
        Self::with_grid(CellGrid::new(cols, rows))
    }

    /// A screen that starts with the contents of `grid`.
    pub fn with_grid(grid: CellGrid) -> Self {
        Self {
            grid,
            x: 0,
            y: 0,
            style: Style::default(),
            pending_wrap: false,
            picture: None,
            pictures: 0,
        }
    }

    /// The last picture drawn on the screen.
    pub fn picture(&self) -> Option<&Drawn> {
        self.picture.as_ref()
    }

    /// Pictures drawn so far.
    pub fn pictures(&self) -> u64 {
        self.pictures
    }

    /// Current contents of the screen.
    pub fn grid(&self) -> &CellGrid {
        &self.grid
    }

    /// Applies output bytes to the screen.
    pub fn feed(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' {
                if let Some(&kind @ ('P' | '_' | ']')) = chars.peek() {
                    // A string: it ends at ESC \, and an OSC also at BEL.
                    chars.next();
                    let mut sequence = String::from('\x1b');
                    sequence.push(kind);
                    while let Some(c) = chars.next() {
                        sequence.push(c);
                        if c == '\x07' && kind == ']' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            sequence.extend(chars.next());
                            break;
                        }
                    }
                    self.string(sequence);
                } else if chars.peek() == Some(&'[') {
                    chars.next();
                    let mut params = String::new();
                    let mut final_byte = None;
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            final_byte = Some(c);
                            break;
                        }
                        params.push(c);
                    }
                    if let Some(f) = final_byte {
                        self.csi(&params, f);
                    }
                }
                continue;
            }
            if ch.is_control() {
                continue;
            }
            self.print(ch);
        }
    }

    /// Keeps the strings that carry pictures.
    fn string(&mut self, sequence: String) {
        let first = sequence.starts_with("\x1bP") && sequence.contains('q')
            || sequence.starts_with("\x1b]1337;File=")
            || sequence.starts_with("\x1b_Ga=T");
        if first {
            self.pictures += 1;
            self.picture = Some(Drawn {
                col: self.x,
                row: self.y,
                data: sequence.into_bytes(),
            });
        } else if sequence.starts_with("\x1b_Gm=")
            && let Some(picture) = &mut self.picture
        {
            picture.data.extend_from_slice(sequence.as_bytes());
        } else if sequence.starts_with("\x1b_Ga=d") {
            self.picture = None;
        }
    }

    fn print(&mut self, ch: char) {
        let cols = self.grid.cols();
        let rows = self.grid.rows();
        if cols == 0 || rows == 0 {
            return;
        }
        if self.pending_wrap {
            self.pending_wrap = false;
            self.newline();
        }
        let width = char_width(ch);
        if self.x.saturating_add(width) > cols {
            self.newline();
        }
        self.grid.set(
            self.x,
            self.y,
            Cell {
                ch,
                style: self.style,
            },
        );
        if width == 2 {
            self.grid.set(
                self.x + 1,
                self.y,
                Cell {
                    ch: CONTINUATION,
                    style: self.style,
                },
            );
        }
        self.x += width;
        if self.x >= cols {
            self.x = cols - 1;
            self.pending_wrap = true;
        }
    }

    fn newline(&mut self) {
        self.x = 0;
        self.y = (self.y + 1).min(self.grid.rows() - 1);
    }

    fn csi(&mut self, params: &str, final_byte: char) {
        if params.starts_with('?') {
            // Private modes (sync, cursor, alternate screen): not modeled.
            return;
        }
        match final_byte {
            'H' => {
                let mut it = params.split(';').map(|p| p.parse::<u16>().unwrap_or(1));
                let row = it.next().unwrap_or(1).max(1);
                let col = it.next().unwrap_or(1).max(1);
                self.y = (row - 1).min(self.grid.rows().saturating_sub(1));
                self.x = (col - 1).min(self.grid.cols().saturating_sub(1));
                self.pending_wrap = false;
            }
            'm' => self.sgr(params),
            'J' if params == "2" => self.grid.clear(),
            _ => {}
        }
    }

    fn sgr(&mut self, params: &str) {
        if params.is_empty() {
            self.style = Style::default();
            return;
        }
        let parts: Vec<u16> = params.split(';').map(|p| p.parse().unwrap_or(0)).collect();
        let mut i = 0;
        while i < parts.len() {
            match parts[i] {
                0 => self.style = Style::default(),
                1 => self.style.attrs = self.style.attrs.with(Attrs::BOLD),
                3 => self.style.attrs = self.style.attrs.with(Attrs::ITALIC),
                4 => self.style.attrs = self.style.attrs.with(Attrs::UNDERLINE),
                5 => self.style.attrs = self.style.attrs.with(Attrs::BLINK),
                7 => self.style.attrs = self.style.attrs.with(Attrs::REVERSE),
                22 => self.style.attrs = self.style.attrs.without(Attrs::BOLD),
                23 => self.style.attrs = self.style.attrs.without(Attrs::ITALIC),
                24 => self.style.attrs = self.style.attrs.without(Attrs::UNDERLINE),
                25 => self.style.attrs = self.style.attrs.without(Attrs::BLINK),
                27 => self.style.attrs = self.style.attrs.without(Attrs::REVERSE),
                39 => self.style.fg = Color::Default,
                49 => self.style.bg = Color::Default,
                code @ 30..=37 => self.style.fg = Color::Indexed(byte(code - 30)),
                code @ 40..=47 => self.style.bg = Color::Indexed(byte(code - 40)),
                code @ 90..=97 => self.style.fg = Color::Indexed(byte(code - 90 + 8)),
                code @ 100..=107 => self.style.bg = Color::Indexed(byte(code - 100 + 8)),
                code @ (38 | 48) => {
                    if parts.get(i + 1) == Some(&2) && i + 4 < parts.len() {
                        let color =
                            Color::Rgb(byte(parts[i + 2]), byte(parts[i + 3]), byte(parts[i + 4]));
                        if code == 38 {
                            self.style.fg = color;
                        } else {
                            self.style.bg = color;
                        }
                        i += 4;
                    } else if parts.get(i + 1) == Some(&5) && i + 2 < parts.len() {
                        let color = Color::Indexed(byte(parts[i + 2]));
                        if code == 38 {
                            self.style.fg = color;
                        } else {
                            self.style.bg = color;
                        }
                        i += 2;
                    } else {
                        // Truncated color: the rest of the parameters cannot be understood.
                        i = parts.len();
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

fn byte(v: u16) -> u8 {
    u8::try_from(v).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cup_and_text() {
        let mut p = VtScreen::new(4, 2);
        p.feed(b"\x1b[2;3Hab");
        assert_eq!(p.grid().get(2, 1).map(|c| c.ch), Some('a'));
        assert_eq!(p.grid().get(3, 1).map(|c| c.ch), Some('b'));
    }

    #[test]
    fn sgr_color_and_reset() {
        let mut p = VtScreen::new(3, 1);
        p.feed(b"\x1b[38;2;1;2;3;48;2;4;5;6mx\x1b[0my");
        let x = p.grid().get(0, 0).unwrap().style;
        let y = p.grid().get(1, 0).unwrap().style;
        assert_eq!(x.fg, Color::Rgb(1, 2, 3));
        assert_eq!(x.bg, Color::Rgb(4, 5, 6));
        assert_eq!(y, Style::default());
    }

    #[test]
    fn wrap_with_pending_column() {
        let mut p = VtScreen::new(2, 2);
        p.feed(b"abc");
        assert_eq!(p.grid().get(1, 0).map(|c| c.ch), Some('b'));
        assert_eq!(p.grid().get(0, 1).map(|c| c.ch), Some('c'));
    }

    #[test]
    fn strings_are_not_printed_and_pictures_are_kept() {
        let mut p = VtScreen::new(8, 3);
        p.feed(b"\x1b]0;title\x07a\x1bP>|x\x1b\\b\x1b[2;3H\x1bP0;1;0q#0~\x1b\\c");
        assert_eq!(p.grid().get(1, 0).map(|c| c.ch), Some('b'));
        assert_eq!(p.grid().get(2, 1).map(|c| c.ch), Some('c'));
        let picture = p.picture().unwrap();
        assert_eq!((picture.col, picture.row, p.pictures()), (2, 1, 1));
        p.feed(b"\x1b_Ga=T,m=1;AA\x1b\\\x1b_Gm=0;BB\x1b\\");
        let data = &p.picture().unwrap().data;
        assert_eq!(data, b"\x1b_Ga=T,m=1;AA\x1b\\\x1b_Gm=0;BB\x1b\\");
        p.feed(b"\x1b_Ga=d,d=I,i=1\x1b\\");
        assert_eq!((p.picture(), p.pictures()), (None, 2));
    }

    #[test]
    fn ignores_private_modes() {
        let mut p = VtScreen::new(2, 1);
        p.feed(b"\x1b[?2026hz\x1b[?2026l");
        assert_eq!(p.grid().get(0, 0).map(|c| c.ch), Some('z'));
    }
}
