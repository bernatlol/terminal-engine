//! Text on the cell layer (`docs/API.md` §4): sharp characters over the pixels.
//!
//! Text is kept until the frame is composed, then goes over the encoded picture. A cell without a
//! background of its own shows the picture behind it. What is measured is what is drawn, as in the
//! widgets (ADR 014).

use te_core::cell::{Attrs, Color, Style};
use te_gfx::Rgba;
use te_gfx::color::Palette;
use te_gfx::encode::ColorDepth;
use te_scene::Screen;
use te_ui::text::{cluster_width, shown};
use unicode_segmentation::UnicodeSegmentation;

use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.text", Group::Base),
    ("te.box", Group::Base),
    ("te.fill_cells", Group::Base),
    ("te.text_width", Group::Base),
];

/// Most pieces of text kept for one frame; more than any screen can show.
const MOST_PIECES: usize = 200_000;

/// The keyword arguments of `te.text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextStyle {
    /// `fg`.
    pub fg: Rgba,
    /// `bg`; `None` keeps the picture behind.
    pub bg: Option<Rgba>,
    /// `bold`.
    pub bold: bool,
    /// `italic`.
    pub italic: bool,
    /// `underline`.
    pub underline: bool,
    /// `blink`.
    pub blink: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle {
            fg: Rgba::WHITE,
            bg: None,
            bold: false,
            italic: false,
            underline: false,
            blink: false,
        }
    }
}

/// The `style` of `te.box`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Border {
    /// `"single"`.
    #[default]
    Single,
    /// `"double"`.
    Double,
    /// `"round"`.
    Round,
    /// `"heavy"`.
    Heavy,
}

impl Border {
    /// Reads the name of a style.
    pub fn parse(name: &str) -> ApiResult<Border> {
        match name {
            "single" => Ok(Border::Single),
            "double" => Ok(Border::Double),
            "round" => Ok(Border::Round),
            "heavy" => Ok(Border::Heavy),
            _ => Err(ApiError::value(format!(
                "te.box: style is \"single\", \"double\", \"round\" or \"heavy\", not {name:?}"
            ))),
        }
    }

    /// Top left, top right, bottom left, bottom right, across, down.
    fn chars(self) -> [char; 6] {
        match self {
            Border::Single => ['┌', '┐', '└', '┘', '─', '│'],
            Border::Double => ['╔', '╗', '╚', '╝', '═', '║'],
            Border::Round => ['╭', '╮', '╰', '╯', '─', '│'],
            Border::Heavy => ['┏', '┓', '┗', '┛', '━', '┃'],
        }
    }
}

#[derive(Debug, Clone)]
struct Piece {
    col: u16,
    row: u16,
    text: String,
    style: TextStyle,
}

/// The text of the frame being made.
#[derive(Clone, Default)]
pub(crate) struct State {
    pieces: Vec<Piece>,
}

impl State {
    pub(crate) fn clear(&mut self) {
        self.pieces.clear();
    }

    /// Puts one line at a cell that may be off the screen, cutting what does not show.
    pub(crate) fn line(
        &mut self,
        col: i64,
        row: i64,
        text: &str,
        style: TextStyle,
        screen: (u16, u16),
    ) {
        let (cols, rows) = (i64::from(screen.0), i64::from(screen.1));
        if !(0..rows).contains(&row) || col >= cols || self.pieces.len() >= MOST_PIECES {
            return;
        }
        let mut at = col;
        let mut start = None;
        let mut visible = String::new();
        for cluster in text.graphemes(true) {
            let width = cluster_width(cluster) as i64;
            if width == 0 {
                continue;
            }
            if at >= 0 {
                start.get_or_insert(at);
                visible.extend(shown(cluster));
            } else if at.saturating_add(width) > 0 {
                // Cut through by the left edge: what is left of it is blank.
                start = Some(0);
                (0..at + width).for_each(|_| visible.push(' '));
            }
            at = at.saturating_add(width);
            if at >= cols {
                break;
            }
        }
        if let Some(start) = start {
            self.pieces.push(Piece {
                col: start as u16,
                row: row as u16,
                text: visible,
                style,
            });
        }
    }

    /// Writes the kept text on the screen, with the colors of the terminal's depth, and forgets it.
    pub(crate) fn flush(&mut self, screen: &mut Screen, depth: ColorDepth) {
        let palette = match depth {
            ColorDepth::TrueColor => None,
            ColorDepth::Palette256 => Some(Palette::xterm256()),
            ColorDepth::Ansi16 => Some(Palette::ansi16()),
            ColorDepth::Mono => Some(Palette::mono()),
        };
        let cell_color = |c: Rgba| match (c.a, palette) {
            (0, _) => Color::Default,
            (_, None) => Color::Rgb(c.r, c.g, c.b),
            (_, Some(palette)) => palette.code(palette.nearest(c)),
        };
        for piece in self.pieces.drain(..) {
            let s = piece.style;
            let attrs = [
                (s.bold, Attrs::BOLD),
                (s.italic, Attrs::ITALIC),
                (s.underline, Attrs::UNDERLINE),
                (s.blink, Attrs::BLINK),
            ]
            .into_iter()
            .filter(|(on, _)| *on)
            .fold(Attrs::NONE, |all, (_, attr)| all.with(attr));
            let style = Style {
                fg: cell_color(s.fg),
                bg: s.bg.map_or(Color::Default, cell_color),
                attrs,
            };
            screen.text(piece.col, piece.row, piece.text, style);
        }
    }
}

/// The cell a coordinate falls in.
fn cell(v: f64) -> Option<i64> {
    v.is_finite().then(|| v.floor().clamp(-1.0e9, 1.0e9) as i64)
}

fn screen_size(screen: &Screen) -> (u16, u16) {
    (screen.cols(), screen.rows())
}

/// `te.text(col, row, s, ...)`. Line breaks start the next row, under the same column.
pub fn text(shared: &Shared, col: f64, row: f64, text: &str, style: TextStyle) {
    let (Some(col), Some(row)) = (cell(col), cell(row)) else {
        return;
    };
    shared.with(|e| {
        let size = screen_size(&e.screen.screen);
        for (down, line) in (0i64..).zip(text.split('\n')) {
            if row.saturating_add(down) >= i64::from(size.1) {
                break;
            }
            e.text
                .line(col, row.saturating_add(down), line, style, size);
        }
    });
}

/// The cells of an area, and the screen's size. `None` if there is nothing to do.
fn area(col: f64, row: f64, w: f64, h: f64) -> Option<(i64, i64, i64, i64)> {
    let (col, row) = (cell(col)?, cell(row)?);
    let size = |v: f64| (v >= 0.0).then(|| v.floor().min(1.0e9) as i64);
    Some((col, row, size(w)?, size(h)?))
}

/// Fills the columns `from..from + w` of a row with a character, within the screen.
fn run(
    state: &mut State,
    from: i64,
    row: i64,
    w: i64,
    ch: char,
    style: TextStyle,
    screen: (u16, u16),
) {
    let step = i64::from(te_core::cell::char_width(ch));
    let left = from.max(0);
    let right = from.saturating_add(w).min(i64::from(screen.0));
    // Where the first whole character inside the screen starts.
    let start = left + (step - (left - from) % step) % step;
    let count = (right - start).max(0) / step;
    if count > 0 {
        let line: String = std::iter::repeat_n(ch, count as usize).collect();
        state.line(start, row, &line, style, screen);
    }
}

/// `te.box(col, row, w, h, style="single", fg=WHITE, bg=None, title=None)`: a frame of line
/// characters, filled only if it has a background. Nothing is drawn under 2 x 2.
#[allow(clippy::too_many_arguments)]
pub fn boxed(
    shared: &Shared,
    col: f64,
    row: f64,
    w: f64,
    h: f64,
    border: Border,
    fg: Rgba,
    bg: Option<Rgba>,
    title: Option<&str>,
) {
    let Some((col, row, w, h)) = area(col, row, w, h) else {
        return;
    };
    if w < 2 || h < 2 {
        return;
    }
    let [top_left, top_right, bottom_left, bottom_right, across, down] = border.chars();
    let style = TextStyle {
        fg,
        bg,
        ..TextStyle::default()
    };
    shared.with(|e| {
        let screen = screen_size(&e.screen.screen);
        let state = &mut e.text;
        let right = col.saturating_add(w - 1);
        let bottom = row.saturating_add(h - 1);
        for (at, left, right_corner) in [
            (row, top_left, top_right),
            (bottom, bottom_left, bottom_right),
        ] {
            state.line(col, at, &left.to_string(), style, screen);
            run(state, col + 1, at, w - 2, across, style, screen);
            state.line(right, at, &right_corner.to_string(), style, screen);
        }
        let side = down.to_string();
        for at in (row + 1).max(0)..bottom.min(i64::from(screen.1)) {
            state.line(col, at, &side, style, screen);
            if bg.is_some() {
                run(state, col + 1, at, w - 2, ' ', style, screen);
            }
            state.line(right, at, &side, style, screen);
        }
        // The title sits in the top side, between a space on each side.
        if let Some(title) = title.filter(|t| !t.is_empty() && w > 4) {
            let title = te_ui::text::truncate(title, usize::try_from(w - 4).unwrap_or(0));
            state.line(col + 1, row, &format!(" {title} "), style, screen);
        }
    });
}

/// `te.fill_cells(col, row, w, h, ch=" ", fg, bg)`: fills an area with one character.
#[allow(clippy::too_many_arguments)]
pub fn fill_cells(
    shared: &Shared,
    col: f64,
    row: f64,
    w: f64,
    h: f64,
    ch: &str,
    style: TextStyle,
) -> ApiResult<()> {
    let mut clusters = ch.graphemes(true);
    let one = clusters
        .next()
        .filter(|_| clusters.next().is_none())
        .and_then(|cluster| shown(cluster).next())
        .ok_or_else(|| ApiError::value("te.fill_cells: ch must be one visible character"))?;
    let Some((col, row, w, h)) = area(col, row, w, h) else {
        return Ok(());
    };
    shared.with(|e| {
        let screen = screen_size(&e.screen.screen);
        let rows = row.max(0)..row.saturating_add(h).min(i64::from(screen.1));
        for at in rows {
            run(&mut e.text, col, at, w, one, style, screen);
        }
    });
    Ok(())
}

/// `te.text_width(s)`: the cells a text takes; of its widest line, if it has several.
pub fn text_width(text: &str) -> usize {
    text.split('\n')
        .map(|line| line.graphemes(true).map(cluster_width).sum())
        .max()
        .unwrap_or(0)
}
