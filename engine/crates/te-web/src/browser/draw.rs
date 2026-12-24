//! Drawing the browser: the bars around the page, the page, and what is shown over it.

use std::collections::BTreeMap;
use std::ops::Range;

use te_core::cell::{Attrs, CONTINUATION, Cell, CellGrid, Color, Style, char_width};
use te_ui::Rect;
use te_ui::editor::Editor;
use te_ui::text::{text_width, truncate};

use super::{Browser, Overlay};
use crate::layout::{Slot, Target};
use crate::paint::{self, CANVAS, Paint};

const BAR: Style = style(15, 8, Attrs::NONE);
const ACTIVE_TAB: Style = style(0, 15, Attrs::BOLD);
const NUMBER: Style = style(0, 11, Attrs::BOLD);
const POPUP: Style = style(0, 7, Attrs::NONE);
const CHOSEN: Style = style(15, 4, Attrs::NONE);
const UNAVAILABLE: Style = style(8, 7, Attrs::NONE);

/// The narrowest and the widest a tab gets.
const TAB_LEAST: usize = 8;
const TAB_MOST: usize = 24;
/// Where the address starts in its bar, after the buttons.
const ADDRESS_AT: u16 = 8;

const fn style(fg: u8, bg: u8, attrs: Attrs) -> Style {
    Style {
        fg: Color::Indexed(fg),
        bg: Color::Indexed(bg),
        attrs,
    }
}

/// A tab in the tab bar.
pub(super) struct TabPlace {
    pub(super) index: usize,
    /// Its first column and the one after its last.
    pub(super) start: usize,
    pub(super) end: usize,
    /// The column of its close mark.
    pub(super) close: Option<usize>,
}

/// The box of the options of a list, and the first option it shows.
struct Popup {
    area: Rect,
    first: usize,
}

/// Writes at most `width` columns of `text` at a place that may be outside the grid.
fn put(grid: &mut CellGrid, col: i32, row: i32, width: usize, text: &str, style: Style) {
    let mut at = col;
    for c in truncate(text, width).chars() {
        let wide = char_width(c) == 2;
        let size = if wide { 2 } else { 1 };
        if at >= 0 && row >= 0 && at + size <= i32::from(grid.cols()) {
            let (x, y) = (at as u16, row as u16);
            grid.set(x, y, Cell { ch: c, style });
            if wide {
                let ch = CONTINUATION;
                grid.set(x + 1, y, Cell { ch, style });
            }
        }
        at += size;
    }
}

/// Writes numbers before the columns they name, in the `part` of a row. Blank room before is taken
/// first, and the rest of the part moves on. Where that would push something off the screen, numbers cover
/// what is before them instead, the last ones first.
fn insert_numbers(grid: &mut CellGrid, row: u16, part: Range<usize>, numbers: &[(usize, String)]) {
    let old: Vec<Cell> = part
        .clone()
        .filter_map(|x| grid.get(x as u16, row).copied())
        .collect();
    let numbers: Vec<(usize, &str)> = numbers
        .iter()
        .filter(|(col, _)| part.contains(col))
        .map(|(col, number)| (col - part.start, number.as_str()))
        .collect();
    if numbers.is_empty() || old.is_empty() {
        return;
    }
    let mut new = Vec::new();
    for covering in 0..=numbers.len() {
        new = numbered(&old, &numbers, numbers.len() - covering);
        if new.iter().skip(old.len()).all(|c| c.ch == ' ') {
            break;
        }
    }
    // A wide character cut at the edge goes whole.
    if new.get(old.len()).is_some_and(|c| c.ch == CONTINUATION)
        && let Some(last) = new.get_mut(old.len() - 1)
    {
        last.ch = ' ';
    }
    for (x, cell) in part.zip(new) {
        grid.set(x as u16, row, cell);
    }
}

/// A row with each of `numbers` before its column: the first `inserted` move what follows, the others
/// cover as many cells as they take.
fn numbered(old: &[Cell], numbers: &[(usize, &str)], inserted: usize) -> Vec<Cell> {
    let blank = |c: &Cell| c.ch == ' ';
    let mut new: Vec<Cell> = Vec::with_capacity(old.len());
    let mut taken = 0;
    for (i, &(col, number)) in numbers.iter().enumerate() {
        let col = col.clamp(taken, old.len());
        new.extend_from_slice(&old[taken..col]);
        taken = col;
        // The mark after the number keeps it from reading as part of what follows, a figure say.
        let size = number.len() + 1;
        let room = if i < inserted {
            // One blank stays between the number and the word before.
            let blanks = new.iter().rev().take_while(|c| blank(c)).count();
            let spare = if blanks == new.len() {
                blanks
            } else {
                blanks.saturating_sub(1)
            };
            spare.min(size)
        } else {
            new.iter()
                .rev()
                .take(size)
                .take_while(|c| c.style != NUMBER)
                .count()
        };
        new.truncate(new.len() - room);
        if room > 0
            && new.last().is_some_and(|c| char_width(c.ch) == 2)
            && let Some(last) = new.last_mut()
        {
            last.ch = ' ';
        }
        new.extend(
            number
                .chars()
                .chain(['›'])
                .map(|ch| Cell { ch, style: NUMBER }),
        );
        if i >= inserted {
            // What did not fit before the column covers what follows it.
            taken = (taken + size - room).min(old.len());
        }
        // Nor is half a wide character left after it.
        if old.get(taken).is_some_and(|c| c.ch == CONTINUATION) {
            new.push(Cell {
                ch: ' ',
                ..old[taken]
            });
            taken += 1;
        }
    }
    new.extend_from_slice(&old[taken..]);
    // What no longer fits is first made up from wider gaps, the last ones first.
    let mut at = new.len().saturating_sub(1);
    while new.len() > old.len() && at > 0 {
        if blank(&new[at]) && blank(&new[at - 1]) {
            new.remove(at);
        }
        at -= 1;
    }
    new
}

/// A whole row in one style with `text` at its start.
fn bar(grid: &mut CellGrid, row: u16, text: &str, style: Style) {
    let cols = usize::from(grid.cols());
    put(grid, 0, i32::from(row), cols, &" ".repeat(cols), style);
    put(grid, 0, i32::from(row), cols, text, style);
}

/// A field of `width` columns at (`col`, `row`), scrolled so that its cursor shows.
fn field(grid: &mut CellGrid, col: u16, row: u16, width: usize, editor: &Editor, style: Style) {
    if width == 0 {
        return;
    }
    let text = editor.text();
    let cursor = text_width(&text[..editor.cursor()]);
    let skip = (cursor + 1).saturating_sub(width);
    let selection = editor.selection();
    let mut at = 0;
    let mut drawn = 0;
    for (byte, c) in text.char_indices() {
        let size = usize::from(char_width(c));
        if at >= skip && drawn + size <= width && size > 0 {
            let mut style = style;
            if selection.as_ref().is_some_and(|s| s.contains(&byte)) {
                style.attrs = style.attrs.with(Attrs::REVERSE);
            }
            put(
                grid,
                i32::from(col) + drawn as i32,
                i32::from(row),
                size,
                &c.to_string(),
                style,
            );
            drawn += size;
        }
        at += size;
    }
    let x = col.saturating_add((cursor - skip) as u16);
    if let Some(&cell) = grid.get(x, row) {
        let mut style = cell.style;
        style.attrs = style.attrs.with(Attrs::REVERSE);
        grid.set(x, row, Cell { ch: cell.ch, style });
    }
}

impl Browser {
    /// The tabs shown in the tab bar and where.
    pub(super) fn tab_places(&self) -> Vec<TabPlace> {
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

    fn popup(&self, control: u32, at: usize, top: usize) -> Option<Popup> {
        let found = self.tab().page()?.forms.control(control)?;
        let widest = found.choices.iter().map(|c| text_width(&c.label)).max()?;
        let (above, _) = self.chrome();
        let cols = i32::from(self.size.0);
        let view = self.view_rows() as i32;
        let w = (widest as i32 + 8).clamp(12, 64).min(cols);
        let h = (found.choices.len() as i32 + 2).min(view);
        let shown = (h - 2).max(1) as usize;
        let mut first = top.min(found.choices.len().saturating_sub(shown));
        first = first.clamp((at + 1).saturating_sub(shown), at);
        Some(Popup {
            area: Rect {
                x: (cols - w) / 2,
                y: i32::from(above) + (view - h) / 2,
                w,
                h,
            },
            first,
        })
    }

    /// The option of a list drawn at a cell of the screen.
    pub(super) fn option_at(&self, control: u32, top: usize, col: u16, row: u16) -> Option<usize> {
        let popup = self.popup(control, top, top)?;
        let (x, y) = (i32::from(col), i32::from(row));
        let inside = x > popup.area.x
            && x < popup.area.x + popup.area.w - 1
            && y > popup.area.y
            && y < popup.area.y + popup.area.h - 1;
        let option = popup.first + (y - popup.area.y - 1).max(0) as usize;
        let count = self.tab().page()?.forms.control(control)?.choices.len();
        (inside && option < count).then_some(option)
    }

    /// Draws the whole browser on the grid.
    pub fn draw(&mut self, grid: &mut CellGrid) {
        self.set_size(grid.cols(), grid.rows());
        self.update();
        let (cols, rows) = (grid.cols(), grid.rows());
        let (above, below) = self.chrome();
        let area = Rect {
            x: 0,
            y: i32::from(above),
            w: i32::from(cols),
            h: self.view_rows() as i32,
        };
        grid.clear();
        self.draw_page(grid, area);
        match self.overlay {
            Overlay::Picture { at } => self.draw_picture(grid, area, at),
            Overlay::Numbers { .. } => self.draw_numbers(grid, area),
            Overlay::Choose { control, at, top } => self.draw_popup(grid, control, at, top),
            _ => {}
        }
        if above == 2 {
            self.draw_tabs(grid);
        }
        if above > 0 {
            self.draw_address(grid, above - 1);
        }
        if below > 0 {
            self.draw_status(grid, rows.saturating_sub(1));
        }
    }

    fn draw_page(&mut self, grid: &mut CellGrid, area: Rect) {
        let rows = self.view_rows();
        let scroll = self.scroll();
        let (colors, depth, drawing, show) =
            (self.colors, self.depth, self.drawing, self.show_images);
        let tab = &self.tabs[self.active];
        let (Some(shown), Some(entry), Some(page)) = (&tab.shown, tab.entry(), tab.page()) else {
            if tab.loading.is_some() {
                let row = area.y + area.h / 2;
                let x = (area.w - 8).max(0) / 2;
                put(grid, x, row, 8, "Loading…", Style::default());
            }
            return;
        };
        let marks = match &shown.found {
            Some((_, found)) => found.marks(scroll, rows),
            None => Vec::new(),
        };
        let paint = Paint {
            colors,
            depth,
            focus: shown.focus.filter(|_| self.focused),
            forms: &page.forms,
            state: &entry.state,
            cursor: shown
                .editor
                .as_ref()
                .filter(|_| self.focused)
                .map(|(c, e)| (*c, e.cursor())),
            marks: &marks,
        };
        let background = shown.layout.canvas.unwrap_or(CANVAS);
        let images = &mut self.images;
        let mut picture = |slot: &Slot| {
            let size = (
                slot.cols.min(u32::from(u16::MAX)) as u16,
                slot.rows.min(u32::from(u16::MAX)) as u16,
            );
            show.then(|| images.cells(&slot.url, size, drawing, background))
                .flatten()
        };
        paint::paint(
            &shown.layout,
            grid,
            area,
            shown.left,
            scroll,
            paint,
            &mut picture,
        );
    }

    fn draw_numbers(&self, grid: &mut CellGrid, area: Rect) {
        let Overlay::Numbers { typed, labels, .. } = &self.overlay else {
            return;
        };
        let Some(shown) = &self.tab().shown else {
            return;
        };
        let margin = paint::margin(&shown.layout, u32::from(self.size.0));
        let scroll = self.scroll();
        let left = i64::from(margin) - i64::from(shown.left);
        let pictures = &shown.layout.pictures;
        // The numbers that go into each row of the screen, each at its column.
        let mut rows: BTreeMap<u16, Vec<(usize, String)>> = BTreeMap::new();
        for (i, &(row, x, _)) in labels.iter().enumerate() {
            let number = (i + 1).to_string();
            if !number.starts_with(typed.as_str()) {
                continue;
            }
            let col = (i64::from(x) + left).clamp(0, i64::from(area.w - 1).max(0)) as usize;
            let y = area.y + row.saturating_sub(scroll) as i32;
            // Over a picture, the number covers its corner.
            if pictures.iter().any(|p| p.x == x && p.y.max(scroll) == row) {
                put(grid, col as i32, y, number.len(), &number, NUMBER);
            } else {
                rows.entry(y as u16).or_default().push((col, number));
            }
        }
        for (y, numbers) in rows {
            // Pictures stay where they are: text only moves between their edges.
            let row = scroll + u32::from(y) - area.y as u32;
            let mut edges = vec![0, usize::from(grid.cols())];
            for slot in pictures
                .iter()
                .filter(|p| (p.y..p.y + p.rows).contains(&row))
            {
                for x in [slot.x, slot.x + slot.cols] {
                    edges.push((i64::from(x) + left).clamp(0, i64::from(area.w)) as usize);
                }
            }
            edges.sort_unstable();
            for part in edges.windows(2) {
                insert_numbers(grid, y, part[0]..part[1], &numbers);
            }
        }
    }

    fn draw_popup(&mut self, grid: &mut CellGrid, control: u32, at: usize, top: usize) {
        let Some(popup) = self.popup(control, at, top) else {
            return;
        };
        self.overlay = Overlay::Choose {
            control,
            at,
            top: popup.first,
        };
        let tab = &self.tabs[self.active];
        let (Some(entry), Some(page)) = (tab.entry(), tab.page()) else {
            return;
        };
        let Some(found) = page.forms.control(control) else {
            return;
        };
        let chosen = page.forms.chosen(control, &entry.state);
        let Rect { x, y, w, h } = popup.area;
        let line = "─".repeat((w - 2).max(0) as usize);
        put(grid, x, y, w as usize, &format!("┌{line}┐"), POPUP);
        put(grid, x, y + h - 1, w as usize, &format!("└{line}┘"), POPUP);
        let inner = (w - 2).max(0) as usize;
        for row in 0..h - 2 {
            let i = popup.first + row as usize;
            let y = y + 1 + row;
            put(
                grid,
                x,
                y,
                w as usize,
                &format!("│{}│", " ".repeat(inner)),
                POPUP,
            );
            let Some(choice) = found.choices.get(i) else {
                continue;
            };
            let mark = match (found.multiple, chosen.contains(&i)) {
                (true, true) => "[x] ",
                (true, false) => "[ ] ",
                (false, true) => "• ",
                (false, false) => "  ",
            };
            let style = if i == at {
                CHOSEN
            } else if choice.disabled {
                UNAVAILABLE
            } else {
                POPUP
            };
            let text = format!(" {mark}{}", choice.label);
            put(grid, x + 1, y, inner, &" ".repeat(inner), style);
            put(grid, x + 1, y, inner, &text, style);
        }
    }

    fn draw_picture(&mut self, grid: &mut CellGrid, area: Rect, at: usize) {
        let blank = " ".repeat(area.w.max(0) as usize);
        for row in area.y..area.y + area.h {
            put(grid, 0, row, blank.len(), &blank, style(7, 0, Attrs::NONE));
        }
        let Some(slot) = self
            .tab()
            .shown
            .as_ref()
            .and_then(|s| s.layout.pictures.get(at))
        else {
            return;
        };
        let (url, alt) = (slot.url.clone(), slot.alt.clone());
        let (cols, rows) = (area.w.max(0) as u32, area.h.max(0) as u32);
        let Some(image) = self.images.get(&url) else {
            let failed = self.images.sizes().get(&url) == Some(&(0, 0));
            let text = if failed {
                format!("This picture cannot be shown: {alt}")
            } else {
                "Loading the picture…".to_string()
            };
            let x = (area.w - text_width(&text) as i32).max(0) / 2;
            let y = area.y + area.h / 2;
            put(grid, x, y, cols as usize, &text, style(7, 0, Attrs::NONE));
            return;
        };
        // As large as the area allows without changing its shape; a cell is twice as tall as wide.
        let (w, h) = (image.width().max(1) as f64, image.height().max(1) as f64);
        let scale = (f64::from(cols) / w).min(f64::from(rows) * 2.0 / h);
        let size = |v: f64, most: u32| (v.round() as u32).clamp(1, most.max(1)) as u16;
        let fit = (size(w * scale, cols), size(h * scale / 2.0, rows));
        let Some(cells) = self.images.cells(&url, fit, self.drawing, (0, 0, 0)) else {
            return;
        };
        let left = (area.w - i32::from(fit.0)).max(0) / 2;
        let top = area.y + (area.h - i32::from(fit.1)).max(0) / 2;
        for y in 0..fit.1 {
            for x in 0..fit.0 {
                let (col, row) = (left + i32::from(x), top + i32::from(y));
                if let Some(cell) = cells.get(x, y)
                    && row < area.y + area.h
                    && col < area.w
                {
                    grid.set(col as u16, row as u16, *cell);
                }
            }
        }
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
            let width = place.end - place.start;
            put(
                grid,
                place.start as i32,
                0,
                width,
                &" ".repeat(width),
                style,
            );
            let name = format!(" {}", tab.name());
            put(
                grid,
                place.start as i32,
                0,
                width.saturating_sub(3),
                &name,
                style,
            );
            if let Some(close) = place.close {
                put(grid, close as i32, 0, 1, "×", style);
            }
        }
    }

    fn draw_address(&self, grid: &mut CellGrid, row: u16) {
        let cols = usize::from(grid.cols());
        bar(grid, row, " ← → ↻", BAR);
        let room = cols.saturating_sub(usize::from(ADDRESS_AT));
        if let Overlay::Address(editor) = &self.overlay {
            bar(grid, row, " Go to:", BAR);
            field(grid, ADDRESS_AT, row, room, editor, ACTIVE_TAB);
            return;
        }
        let tab = self.tab();
        let url = match (&tab.loading, tab.entry()) {
            (Some(loading), _) => loading.entry.url.as_str(),
            (None, Some(entry)) => entry.url.as_str(),
            (None, None) => "",
        };
        let reader = if tab.entry().is_some_and(|e| e.reader) {
            "[reader] "
        } else {
            ""
        };
        let text = format!("{reader}{url}");
        put(
            grid,
            i32::from(ADDRESS_AT),
            i32::from(row),
            room,
            &text,
            BAR,
        );
    }

    fn draw_status(&self, grid: &mut CellGrid, row: u16) {
        let cols = usize::from(grid.cols());
        match &self.overlay {
            Overlay::Find { editor, .. } => {
                let found = self
                    .tab()
                    .shown
                    .as_ref()
                    .and_then(|s| s.found.as_ref())
                    .map(|(_, f)| match f.len() {
                        0 => "nothing found".to_string(),
                        count => format!("{} of {count}", f.current + 1),
                    })
                    .unwrap_or_default();
                bar(grid, row, " Find:", BAR);
                let count = text_width(&found) + 1;
                let room = cols.saturating_sub(8 + count);
                field(grid, 7, row, room, editor, ACTIVE_TAB);
                let at = cols.saturating_sub(count) as i32;
                put(grid, at, i32::from(row), count, &found, BAR);
            }
            Overlay::Confirm { question, .. } => bar(grid, row, &format!(" {question}"), NUMBER),
            Overlay::Numbers { typed, new_tab, .. } => {
                let how = if *new_tab { " in a new tab" } else { "" };
                let text = format!(" Type a number to open{how}: {typed}");
                bar(grid, row, &text, BAR);
            }
            Overlay::Choose { control, .. } => {
                let multiple = self
                    .tab()
                    .page()
                    .and_then(|p| p.forms.control(*control))
                    .is_some_and(|c| c.multiple);
                let text = if multiple {
                    " Space ticks · Enter done"
                } else {
                    " Arrows move · Enter chooses · Esc cancels"
                };
                bar(grid, row, text, BAR);
            }
            Overlay::Picture { at } => {
                let count = self
                    .tab()
                    .shown
                    .as_ref()
                    .map_or(0, |s| s.layout.pictures.len());
                let alt = self
                    .tab()
                    .shown
                    .as_ref()
                    .and_then(|s| s.layout.pictures.get(*at))
                    .map_or("", |p| p.alt.as_str());
                let number = at + 1;
                let text =
                    format!(" Picture {number} of {count} · arrows change · Esc closes · {alt}");
                bar(grid, row, &text, BAR);
            }
            _ => bar(grid, row, &format!(" {}", self.status()), BAR),
        }
    }

    fn status(&self) -> String {
        let tab = self.tab();
        if let Some(loading) = &tab.loading {
            return format!("Loading {}…  (Esc stops)", loading.entry.url);
        }
        if let Some(message) = &self.message {
            return message.clone();
        }
        let Some(shown) = &tab.shown else {
            return if self.embedded {
                String::new()
            } else {
                "o address · ? help · q quit".into()
            };
        };
        if shown.editor.is_some() {
            return "Writing · Enter sends · Tab next · Esc leaves the field".into();
        }
        let target = self.hover.or(shown.focus);
        match target.and_then(|t| shown.layout.targets.get(t as usize)) {
            Some(Target::Link(url)) => return url.to_string(),
            Some(Target::Field { .. }) => return "Enter or Space presses it".into(),
            Some(Target::Expand(_)) => return "Enter shows what is folded here".into(),
            Some(Target::Collapse(_)) => return "Enter folds it away".into(),
            _ => {}
        }
        if let Some((words, found)) = &shown.found {
            return match found.len() {
                0 => format!("\"{words}\" is not on this page"),
                count => format!(
                    "\"{words}\": {} of {count} · n next · N previous · Esc clears",
                    found.current + 1
                ),
            };
        }
        let scroll = self.scroll();
        let last = self.last_scroll();
        let place = match (scroll * 100).checked_div(last) {
            None => "All".to_string(),
            Some(0) if scroll == 0 => "Top".to_string(),
            Some(100) => "Bottom".to_string(),
            Some(percent) => format!("{percent}%"),
        };
        // A page that goes on to a side, which the arrows reach.
        let width = u32::from(self.size.0);
        let right = shown.left + width < shown.layout.content_width;
        let place = match (shown.left > 0, right) {
            (false, false) => place,
            (false, true) => format!("{place} · wider →"),
            (true, false) => format!("{place} · ← wider"),
            (true, true) => format!("{place} · ← wider →"),
        };
        if self.embedded {
            format!("{place} · f links · / find")
        } else {
            format!("{place} · f links · o address · / find · ? help · q quit")
        }
    }
}
