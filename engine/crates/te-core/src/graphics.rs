//! What a terminal that shows real pictures is like, shared by the terminal layer (which finds out and
//! places them) and the graphics layer (which encodes them).

/// A protocol for real pictures in a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// DEC Sixel: Windows Terminal, xterm, foot, VS Code...
    Sixel,
    /// The Kitty graphics protocol: Kitty, Ghostty...
    Kitty,
    /// The iTerm2 inline images (OSC 1337): iTerm2, WezTerm.
    Iterm2,
}

impl Protocol {
    /// All the protocols.
    pub const ALL: [Protocol; 3] = [Protocol::Sixel, Protocol::Kitty, Protocol::Iterm2];

    /// Name shown to the user.
    pub fn name(self) -> &'static str {
        match self {
            Protocol::Sixel => "sixel",
            Protocol::Kitty => "kitty",
            Protocol::Iterm2 => "iterm2",
        }
    }

    /// The protocol with that name.
    pub fn from_name(name: &str) -> Option<Protocol> {
        Protocol::ALL.into_iter().find(|p| p.name() == name)
    }

    /// `true` if writing text on a cell of a picture wipes the picture from that cell, so that the text
    /// has to be written after the picture and the picture sent again when the text goes away. With
    /// `false` the picture is a layer of its own, under the text.
    pub fn text_erases(self) -> bool {
        self != Protocol::Kitty
    }
}

/// Number of the image in the Kitty protocol. Every picture reuses it, which replaces the previous one.
pub const KITTY_IMAGE_ID: u32 = 1_952_790_001;

/// Removes the Kitty image and frees its data. The number is [`KITTY_IMAGE_ID`].
pub const KITTY_REMOVE: &[u8] = b"\x1b_Ga=d,d=I,i=1952790001,q=2\x1b\\";

/// Largest side, in pixels, of a picture that covers the screen. A bigger screen is not covered whole.
const MAX_PICTURE_SIDE: u32 = 4096;

/// Real pictures in the terminal the program is running in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Graphics {
    /// How pictures are sent.
    pub protocol: Protocol,
    /// Size of one cell in pixels: (width, height).
    pub cell: (u16, u16),
    /// Colors a Sixel picture may use (2 to 256).
    pub colors: u16,
    /// Largest Sixel picture the terminal accepts, if it said so.
    pub max_size: Option<(u32, u32)>,
}

/// Where a picture that covers an area of cells goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PictureSize {
    /// Columns the picture covers.
    pub cols: u16,
    /// Rows the picture covers.
    pub rows: u16,
    /// Width of the picture in pixels.
    pub width: u32,
    /// Height of the picture in pixels.
    pub height: u32,
}

impl Graphics {
    /// The picture for a screen of `cols` × `rows` cells used whole. A Sixel or iTerm2 picture that
    /// reaches the last row can scroll the screen up by one (xterm does), so it stops a row short.
    pub fn screen_picture(&self, cols: u16, rows: u16) -> PictureSize {
        let rows = if self.protocol.text_erases() {
            rows.saturating_sub(1)
        } else {
            rows
        };
        self.picture(cols, rows)
    }

    /// The picture that covers an area of `cols` × `rows` cells, from its top left corner. It can be
    /// smaller than the area if the terminal limits the size of pictures.
    ///
    /// Sixel draws in bands of 6 pixels, and some terminals scroll the screen if a band goes past the
    /// last row, so the height of a Sixel picture is cut down to whole bands.
    pub fn picture(&self, cols: u16, rows: u16) -> PictureSize {
        let (cw, ch) = (u32::from(self.cell.0.max(1)), u32::from(self.cell.1.max(1)));
        let (mut max_w, mut max_h) = (MAX_PICTURE_SIDE, MAX_PICTURE_SIDE);
        if self.protocol == Protocol::Sixel
            && let Some((w, h)) = self.max_size
        {
            (max_w, max_h) = (max_w.min(w), max_h.min(h));
        }
        let fit = |cells: u16, side: u32, max: u32| (u32::from(cells).min(max / side)) as u16;
        let (cols, rows) = (fit(cols, cw, max_w), fit(rows, ch, max_h));
        let width = u32::from(cols) * cw;
        let mut height = u32::from(rows) * ch;
        if self.protocol == Protocol::Sixel {
            height -= height % 6;
        }
        if width == 0 || height == 0 {
            return PictureSize::default();
        }
        PictureSize {
            cols,
            rows,
            width,
            height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graphics(protocol: Protocol) -> Graphics {
        Graphics {
            protocol,
            cell: (10, 20),
            colors: 256,
            max_size: None,
        }
    }

    #[test]
    fn pictures_cover_whole_cells_and_sixel_whole_bands() {
        let size = |protocol, cols, rows| graphics(protocol).picture(cols, rows);
        let s = size(Protocol::Kitty, 80, 25);
        assert_eq!((s.cols, s.rows, s.width, s.height), (80, 25, 800, 500));
        let s = size(Protocol::Sixel, 80, 25);
        assert_eq!((s.cols, s.rows, s.width, s.height), (80, 25, 800, 498));
        assert_eq!(size(Protocol::Sixel, 0, 25), PictureSize::default());
        assert_eq!(size(Protocol::Iterm2, 80, 0), PictureSize::default());
        // A screen too big for one picture is covered in part.
        let s = size(Protocol::Kitty, 1000, 500);
        assert_eq!((s.width, s.height), (4090, 4080));
    }

    #[test]
    fn a_picture_over_the_whole_screen_leaves_the_last_row_alone_if_it_could_scroll() {
        for (protocol, rows) in [
            (Protocol::Sixel, 24),
            (Protocol::Iterm2, 24),
            (Protocol::Kitty, 25),
        ] {
            let size = graphics(protocol).screen_picture(80, 25);
            assert_eq!(size.rows, rows, "{}", protocol.name());
            assert!(size.height <= u32::from(rows) * 20);
        }
        assert_eq!(
            graphics(Protocol::Sixel).screen_picture(80, 1),
            PictureSize::default()
        );
    }

    #[test]
    fn a_terminal_limit_shrinks_sixel_pictures_only() {
        let mut g = graphics(Protocol::Sixel);
        g.max_size = Some((1000, 1000));
        let s = g.picture(200, 60);
        assert_eq!((s.cols, s.rows, s.width, s.height), (100, 50, 1000, 996));
        g.protocol = Protocol::Kitty;
        assert_eq!(g.picture(200, 60).width, 2000);
    }

    #[test]
    fn the_removal_names_the_image() {
        let id = format!("i={KITTY_IMAGE_ID},");
        assert!(KITTY_REMOVE.windows(id.len()).any(|w| w == id.as_bytes()));
        for p in Protocol::ALL {
            assert_eq!(Protocol::from_name(p.name()), Some(p));
        }
    }
}
