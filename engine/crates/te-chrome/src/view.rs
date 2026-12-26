//! Drawing the browser: the tabs and the address above the page, the page, the line below, and what
//! is shown over the page.

use std::sync::Arc;

use te_core::cell::{Attrs, CONTINUATION, Cell, CellGrid, Color, Style, char_width};
use te_gfx::Framebuffer;
use te_gfx::encode::{EncodeOptions, Encoder, Mode};
use te_gfx::resample::{self, Filter};

use crate::browser::{Dialog, DialogKind, FullBrowser, Options, Overlay, Tab};
use crate::sharp::{self, Kind, TextBox};

const BAR: Style = style(15, 8, Attrs::NONE);
const ACTIVE_TAB: Style = style(0, 15, Attrs::BOLD);
const CHOSEN: Style = style(15, 4, Attrs::NONE);
const CURSOR: Style = style(15, 0, Attrs::NONE);
const POPUP: Style = style(0, 7, Attrs::NONE);
const QUESTION: Style = style(0, 11, Attrs::BOLD);

/// The narrowest and the widest a tab gets.
const TAB_LEAST: usize = 8;
const TAB_MOST: usize = 24;
/// Where the address starts in its bar, after the buttons.
const ADDRESS_AT: u16 = 8;

const HELP: [&str; 15] = [
    "Keys and the mouse go to the page. The browser's own:",
    "",
    "Ctrl+L, F6      write an address or words to search",
    "Alt+Left/Right  back and forward",
    "Ctrl+R, F5      load again      Esc  stop",
    "Ctrl+T, Ctrl+W  new tab, close the tab",
    "Ctrl+PageUp/Down, Alt+1..9      change tab",
    "Alt+=, Alt+-    larger, smaller   Alt+0  as at the start",
    "Alt+S           sharp text: write the page's words",
    "F1              these keys",
    "Ctrl+Q, Ctrl+C  quit",
    "",
    "Pages run their scripts and can reach your local network,",
    "as in any browser. Its history and cookies go when you quit.",
    "Press a key to go back.",
];

const fn style(fg: u8, bg: u8, attrs: Attrs) -> Style {
    Style {
        fg: Color::Indexed(fg),
        bg: Color::Indexed(bg),
        attrs,
    }
}

/// How the screen is shared out and what size the page is given.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shape {
    /// Rows of bars above the page.
    pub(crate) top: u16,
    /// Cells of the page.
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// Size of the page, in its own pixels.
    pub(crate) view: (u32, u32),
    /// Device pixels per page pixel.
    pub(crate) scale: f64,
    /// Largest picture of the page asked for.
    pub(crate) frame: (u32, u32),
}

impl Shape {
    pub(crate) fn of(
        (cols, rows): (u16, u16),
        cell: Option<(u16, u16)>,
        options: &Options,
    ) -> Self {
        let (top, bottom) = match rows {
            0..=2 => (0, 0),
            3..=5 => (1, 1),
            _ => (2, 1),
        };
        let cols = cols.clamp(1, 1000);
        let rows = rows.saturating_sub(top + bottom).clamp(1, 500);
        let zoom = options.zoom.clamp(2, 32);
        // A cell is twice as tall as wide, unless the terminal says how big it is.
        let (cw, ch) = cell.map_or((1, 2), |(w, h)| (u32::from(w.max(1)), u32::from(h.max(1))));
        let width = u32::from(cols) * zoom;
        let height = (u32::from(rows) * zoom * ch / cw).max(1);
        let (scale, frame) = match cell {
            Some(_) => {
                let frame = (u32::from(cols) * cw, u32::from(rows) * ch);
                (f64::from(cw) / f64::from(zoom), frame)
            }
            None => {
                // Twice the pixels the characters show, or as many as they show if they show more.
                let (pw, ph) = options.mode.cell_pixels();
                let across = pw.max(ph / 2).max(2);
                let frame = (u32::from(cols) * across, u32::from(rows) * across * 2);
                (1.0, frame)
            }
        };
        Self {
            top,
            cols,
            rows,
            view: (width, height),
            scale,
            frame,
        }
    }
}

/// A real picture to put over the page's cells.
#[derive(Debug, Clone)]
pub struct PictureArea {
    /// The picture of the page.
    pub image: Arc<Framebuffer>,
    /// Where it goes on the screen, in cells.
    pub col: u16,
    /// See `col`.
    pub row: u16,
    /// See `col`.
    pub cols: u16,
    /// See `col`.
    pub rows: u16,
}

/// What of the last page drawn with characters is kept, to draw it once.
#[derive(Default)]
pub(crate) struct Drawn {
    encoder: Encoder,
    of: Option<(Arc<Framebuffer>, u16, u16, Mode)>,
    cells: Option<CellGrid>,
    shown: Option<Shown>,
}

/// The words of a page that its picture shows, and what that was found from: looking at the picture
/// behind each of them again is too much to do on every draw.
struct Shown {
    frame: Arc<Framebuffer>,
    texts: Arc<Vec<TextBox>>,
    view: (u32, u32),
    seen: Vec<TextBox>,
}

/// A tab in the tab bar.
pub(crate) struct TabPlace {
    pub(crate) index: usize,
    /// Its first column and the one after its last.
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// The column of its close mark.
    pub(crate) close: Option<usize>,
}

/// Writes at most `width` columns of `text` at a place, inside the grid.
pub(crate) fn put(grid: &mut CellGrid, col: u16, row: u16, width: usize, text: &str, style: Style) {
    if row >= grid.rows() {
        return;
    }
    let end = usize::from(col)
        .saturating_add(width)
        .min(usize::from(grid.cols()));
    let mut at = usize::from(col);
    for c in text.chars() {
        let size = usize::from(char_width(c));
        if c.is_control() || size == 0 {
            continue;
        }
        if at + size > end {
            break;
        }
        grid.set(at as u16, row, Cell { ch: c, style });
        if size == 2 {
            let ch = CONTINUATION;
            grid.set(at as u16 + 1, row, Cell { ch, style });
        }
        at += size;
    }
}

/// A whole row in one style, with `text` at its start.
fn bar(grid: &mut CellGrid, row: u16, text: &str, style: Style) {
    let cols = usize::from(grid.cols());
    put(grid, 0, row, cols, &" ".repeat(cols), style);
    put(grid, 0, row, cols, text, style);
}

impl FullBrowser {
    pub(crate) fn tab_places(&self) -> Vec<TabPlace> {
        let cols = usize::from(self.size.0);
        let count = self.tabs.len();
        let width = (cols / count.max(1)).clamp(TAB_LEAST, TAB_MOST).min(cols);
        if width == 0 {
            return Vec::new();
        }
        // With too many, those around the current one.
        let fit = (cols / width).max(1);
        let first = (self.active + 1).saturating_sub(fit);
        (first..count.min(first + fit))
            .enumerate()
            .map(|(place, index)| {
                let start = place * width;
                TabPlace {
                    index,
                    start,
                    end: start + width,
                    close: (width >= TAB_LEAST).then(|| start + width - 2),
                }
            })
            .collect()
    }

    /// Draws the browser on `grid`, taking its size as the screen's. With real pictures it gives back
    /// the picture to put over the page's cells.
    pub fn draw(&mut self, grid: &mut CellGrid) -> Option<PictureArea> {
        self.set_size(grid.cols(), grid.rows());
        self.update();
        self.places.clear();
        grid.clear();
        let shape = self.shape();
        if shape.top == 2 {
            self.draw_tabs(grid);
        }
        if shape.top > 0 {
            self.draw_address(grid, shape.top - 1);
        }
        let asking = self.tab().is_some_and(|t| t.dialog.is_some());
        let covered = asking || matches!(self.overlay, Overlay::Help);
        let picture = if covered {
            None
        } else {
            self.draw_page(grid, shape)
        };
        if let Some(dialog) = self.tab().and_then(|t| t.dialog.as_ref()) {
            draw_dialog(grid, shape, dialog);
        } else if matches!(self.overlay, Overlay::Help) {
            draw_help(grid, shape);
        }
        if grid.rows() >= 3 {
            self.draw_status(grid, grid.rows() - 1);
        }
        picture
    }

    fn draw_page(&mut self, grid: &mut CellGrid, shape: Shape) -> Option<PictureArea> {
        let tab: &Tab = self.tabs.get(self.active)?;
        let middle = shape.top + shape.rows / 2;
        let centered = |grid: &mut CellGrid, text: &str| {
            let col = (usize::from(shape.cols).saturating_sub(text.chars().count()) / 2) as u16;
            put(
                grid,
                col,
                middle,
                usize::from(shape.cols),
                text,
                Style::default(),
            );
        };
        if tab.crashed {
            centered(grid, "The page crashed. Ctrl+R loads it again.");
            return None;
        }
        let Some(frame) = tab.frame.clone() else {
            if tab.loading {
                centered(grid, "Loading…");
            }
            return None;
        };
        if self.cell.is_some() {
            return Some(PictureArea {
                image: frame,
                col: 0,
                row: shape.top,
                cols: shape.cols,
                rows: shape.rows,
            });
        }
        let mode = match self.options.mode {
            Mode::Pixel => Mode::Mosaic,
            mode => mode,
        };
        let drawn = &mut self.drawn;
        let same = drawn.of.as_ref().is_some_and(|(of, cols, rows, was)| {
            Arc::ptr_eq(of, &frame) && (*cols, *rows, *was) == (shape.cols, shape.rows, mode)
        });
        if !same {
            let (pw, ph) = mode.cell_pixels();
            let (width, height) = (u32::from(shape.cols) * pw, u32::from(shape.rows) * ph);
            let image = resample::resize(&frame, width, height, Filter::Smooth);
            let options = EncodeOptions {
                colors: self.options.colors,
                mosaic_sextants: self.options.sextants,
                mosaic_octants: self.options.octants,
                ..EncodeOptions::default()
            };
            let mut cells = CellGrid::new(shape.cols, shape.rows);
            drawn.encoder.encode(&image, mode, &options, &mut cells);
            drawn.cells = Some(cells);
            drawn.of = Some((frame, shape.cols, shape.rows, mode));
        }
        let (cells, (frame_of, ..)) = (drawn.cells.as_ref()?, drawn.of.as_ref()?);
        for row in 0..cells.rows() {
            for col in 0..cells.cols() {
                if let Some(&cell) = cells.get(col, row) {
                    grid.set(col, shape.top + row, cell);
                }
            }
        }
        if self.options.sharp_text {
            let known = drawn.shown.as_ref().is_some_and(|s| {
                Arc::ptr_eq(&s.frame, frame_of)
                    && Arc::ptr_eq(&s.texts, &tab.texts)
                    && s.view == shape.view
            });
            if !known {
                // Words the page has but does not show, in ways its styles do not tell.
                let seen = tab
                    .texts
                    .iter()
                    .filter(|t| t.kind != Kind::Text || !sharp::blank(frame_of, shape.view, t))
                    .cloned()
                    .collect();
                drawn.shown = Some(Shown {
                    frame: frame_of.clone(),
                    texts: tab.texts.clone(),
                    view: shape.view,
                    seen,
                });
            }
            let seen = &drawn.shown.as_ref()?.seen;
            self.places = sharp::draw(grid, shape, seen, self.options.colors, frame_of);
        }
        None
    }

    fn draw_tabs(&self, grid: &mut CellGrid) {
        bar(grid, 0, "", BAR);
        for place in self.tab_places() {
            let Some(tab) = self.tabs.get(place.index) else {
                continue;
            };
            let style = if place.index == self.active {
                ACTIVE_TAB
            } else {
                BAR
            };
            let (start, width) = (place.start as u16, place.end - place.start);
            put(grid, start, 0, width, &" ".repeat(width), style);
            let name = match (tab.title.trim(), tab.url.as_str()) {
                ("", "" | "about:blank") => "New tab",
                ("", url) => url,
                (title, _) => title,
            };
            put(grid, start + 1, 0, width.saturating_sub(4), name, style);
            if let Some(close) = place.close {
                put(grid, close as u16, 0, 1, "×", style);
            }
        }
    }

    fn draw_address(&self, grid: &mut CellGrid, row: u16) {
        let room = usize::from(grid.cols().saturating_sub(ADDRESS_AT));
        if let Overlay::Address(line) = &self.overlay {
            bar(grid, row, " Go to:", BAR);
            put(grid, ADDRESS_AT, row, room, &" ".repeat(room), ACTIVE_TAB);
            let (text, cursor) = line.view(room);
            let style = if line.chosen_whole() {
                CHOSEN
            } else {
                ACTIVE_TAB
            };
            put(grid, ADDRESS_AT, row, room, &text, style);
            if cursor < room && !line.chosen_whole() {
                let col = ADDRESS_AT + cursor as u16;
                if let Some(&cell) = grid.get(col, row) {
                    let style = CURSOR;
                    grid.set(col, row, Cell { ch: cell.ch, style });
                }
            }
            return;
        }
        bar(grid, row, " ← → ↻", BAR);
        let url = self.url();
        let url = if url == "about:blank" { "" } else { url };
        put(grid, ADDRESS_AT, row, room, url, BAR);
    }

    fn draw_status(&self, grid: &mut CellGrid, row: u16) {
        let asking = self.tab().and_then(|t| t.dialog.as_ref());
        let text = match (asking, &self.message) {
            (Some(dialog), _) => match dialog.kind {
                DialogKind::Alert => "Enter closes the message · Ctrl+W closes the tab".to_string(),
                DialogKind::Confirm => "y accepts · n or Esc refuses".to_string(),
                DialogKind::Prompt => "Write the answer · Enter sends · Esc cancels".to_string(),
                DialogKind::Leave => "Leave the page? y or n".to_string(),
            },
            (None, Some(message)) => message.clone(),
            (None, None) if self.is_loading() => format!("Loading {}  (Esc stops)", self.url()),
            (None, None) => "Ctrl+L address · Alt+←/→ back, forward · F1 keys · Ctrl+Q quit".into(),
        };
        bar(grid, row, &format!(" {text}"), BAR);
    }
}

/// Lines of at most `width` characters.
fn wrap(text: &str, width: usize, most: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        if c == '\n' {
            if lines.len() == most {
                break;
            }
            lines.push(String::new());
            used = 0;
            continue;
        }
        let size = usize::from(char_width(c));
        if used + size > width {
            if lines.len() == most {
                break;
            }
            lines.push(String::new());
            used = 0;
        }
        used += size;
        if let Some(line) = lines.last_mut() {
            line.push(c);
        }
    }
    lines
}

/// A box in the middle of the page with these lines.
fn draw_box(grid: &mut CellGrid, shape: Shape, lines: &[(String, Style)]) {
    let width = usize::from(shape.cols.saturating_sub(4)).min(64);
    let left = (usize::from(shape.cols).saturating_sub(width) / 2) as u16;
    let top = shape.top + shape.rows.saturating_sub(lines.len() as u16) / 2;
    for (i, (line, style)) in lines.iter().enumerate().take(usize::from(shape.rows)) {
        let row = top + i as u16;
        put(grid, left, row, width, &" ".repeat(width), *style);
        put(grid, left + 1, row, width.saturating_sub(2), line, *style);
    }
}

/// What a page asks. It is marked as the page's, so that it cannot pass for the browser's.
fn draw_dialog(grid: &mut CellGrid, shape: Shape, dialog: &Dialog) {
    let width = usize::from(shape.cols.saturating_sub(6)).clamp(1, 62);
    let mut lines = vec![(String::from("The page says:"), QUESTION)];
    let room = usize::from(shape.rows.saturating_sub(3)).max(1);
    lines.extend(
        wrap(&dialog.message, width, room)
            .into_iter()
            .map(|l| (l, POPUP)),
    );
    if dialog.kind == DialogKind::Prompt {
        let (text, _) = dialog.answer.view(width.saturating_sub(2));
        lines.push((format!("> {text}"), ACTIVE_TAB));
    }
    draw_box(grid, shape, &lines);
}

fn draw_help(grid: &mut CellGrid, shape: Shape) {
    let lines: Vec<(String, Style)> = HELP.iter().map(|l| (l.to_string(), POPUP)).collect();
    draw_box(grid, shape, &lines);
}
