//! How each widget looks.

use std::sync::PoisonError;

use te_core::cell::{Attrs, CONTINUATION, CellGrid, Color, Style};
use te_gfx::encode::{EncodeOptions, Encoder, Mode};
use te_gfx::resample::{Filter, resize};
use unicode_segmentation::UnicodeSegmentation;

use crate::canvas::{Canvas, Rect};
use crate::editor::Editor;
use crate::layout::column_widths;
use crate::text::{cluster_width, text_width, truncate, wrap};
use crate::theme::Border;
use crate::tree::{Node, Ui, WidgetId};
use crate::web::WebSurface;
use crate::widget::{Align, Kind, Picture, Range};

/// Cells of the track of a slider laid out in `width` cells.
pub(crate) fn track_width(width: i32, range: &Range) -> i32 {
    let value = range.show(range.min).len().max(range.show(range.max).len()) as i32;
    if width > value + 2 {
        width - value - 1
    } else {
        width.max(1)
    }
}

/// The row of titles of tabs, as it fits in the width it has.
pub(crate) struct TabRow {
    /// The tabs shown: (index, first column, width).
    pub tabs: Vec<(usize, i32, i32)>,
    /// The column of the mark for more tabs on the left, if there are some.
    pub before: Option<i32>,
    /// The same on the right.
    pub after: Option<i32>,
}

/// Places the titles from column `x`. When they do not all fit in `width`, the row starts where the
/// selected one can be seen, and marks at the ends say that there are more.
pub(crate) fn tab_row(titles: &[String], selected: usize, x: i32, width: i32) -> TabRow {
    let wide: Vec<i32> = titles
        .iter()
        .map(|title| text_width(title).min(1024) as i32 + 2)
        .collect();
    let total: i32 = wide.iter().map(|w| w + 1).sum::<i32>() - 1;
    let marks = total > width;
    let (left, right) = (x + i32::from(marks), x + width - i32::from(marks));
    let mut first = 0;
    if marks {
        let room = right - left;
        let mut used = 0;
        first = selected.min(titles.len().saturating_sub(1));
        for i in (0..=first).rev() {
            used += wide.get(i).map_or(0, |w| w + 1);
            if used - 1 > room {
                break;
            }
            first = i;
        }
    }
    let mut tabs = Vec::new();
    let mut at = left;
    for (i, &w) in wide.iter().enumerate().skip(first) {
        // One that does not fit whole is shown cut if it is the only one.
        if at + w > right && !tabs.is_empty() {
            break;
        }
        tabs.push((i, at, w.min(right - at).max(0)));
        at += w + 1;
    }
    let end = tabs.last().map_or(0, |t| t.0 + 1);
    TabRow {
        tabs,
        before: (marks && first > 0).then_some(x),
        after: (marks && end < titles.len()).then_some(x + width - 1),
    }
}

/// Draws a vertical scroll bar in column `x`: `height` rows showing `shown` of `total` from `offset`.
fn scrollbar(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    height: i32,
    (offset, total): (usize, usize),
    theme: (Style, Style),
) {
    if height <= 0 || total <= height as usize {
        return;
    }
    let height_f = height as f64;
    let thumb = ((height_f * height_f / total as f64).round() as i32).clamp(1, height);
    let room = (total - height as usize) as f64;
    let top = (offset as f64 / room * f64::from(height - thumb)).round() as i32;
    let first = (canvas.clip.y - y).clamp(0, height);
    let last = (canvas.clip.bottom() - y).clamp(0, height);
    for row in first..last {
        let inside = row >= top && row < top + thumb;
        let (ch, style) = if inside {
            ('█', theme.1)
        } else {
            ('│', theme.0)
        };
        canvas.put(x, y + row, ch, style);
    }
}

impl Ui {
    /// Draws the interface over `grid`, laying it out first if it or the size of the grid changed. Where
    /// no widget paints, the grid keeps what it had, so a game shows behind.
    pub fn draw(&mut self, grid: &mut CellGrid) {
        self.layout(grid.cols(), grid.rows());
        let screen = Rect::new(0, 0, i32::from(grid.cols()), i32::from(grid.rows()));
        let mut canvas = Canvas { grid, clip: screen };
        for &id in &self.order {
            if let Some(node) = self.node(id) {
                // A widget stays inside its box. Only frames go beyond it, with their shadow.
                let clip = match node.props.kind {
                    Kind::Panel | Kind::Dialog { .. } | Kind::Menu { .. } => node.clip,
                    _ => node.clip.intersect(node.rect),
                };
                self.draw_widget(&mut canvas.clipped(clip), id, node);
            }
        }
        self.follow_web_views();
    }

    /// Whether a widget or one that holds it was disabled.
    pub(crate) fn is_disabled(&self, id: WidgetId) -> bool {
        let mut at = Some(id);
        while let Some(id) = at {
            let Some(node) = self.node(id) else { break };
            if !node.props.enabled {
                return true;
            }
            at = node.parent;
        }
        false
    }

    fn draw_widget(&self, canvas: &mut Canvas, id: WidgetId, node: &Node) {
        let theme = self.theme;
        let props = &node.props;
        let rect = node.rect;
        if rect.is_empty() {
            return;
        }
        let disabled = self.is_disabled(id);
        let focused = self.focus == Some(id);
        let hovered = self.hover == Some(id) && !disabled;
        // Text that takes the panel's color but lets what is behind show.
        let plain = |base: Style| {
            let base = if disabled { theme.disabled } else { base };
            props.paint(Style {
                bg: Color::Default,
                ..base
            })
        };
        let field = props.paint(if disabled {
            Style {
                bg: theme.field.bg,
                ..theme.disabled
            }
        } else {
            theme.field
        });

        // Containers paint a background only when one was chosen.
        if props.background.is_some()
            && !matches!(
                props.kind,
                Kind::Panel | Kind::Dialog { .. } | Kind::Menu { .. }
            )
        {
            canvas.fill(rect, props.paint(theme.panel));
        }

        match &props.kind {
            Kind::Panel | Kind::Dialog { .. } | Kind::Menu { .. } => {
                let paint = props.paint(theme.panel);
                if theme.shadow && props.shadow {
                    canvas.shadow(rect);
                }
                canvas.fill(rect, paint);
                let border = node.border(theme.border_style);
                draw_border(
                    canvas,
                    rect,
                    border,
                    Style {
                        bg: paint.bg,
                        ..theme.border
                    },
                );
                if !props.title.is_empty() && rect.w > 4 {
                    let title = truncate(&props.title, (rect.w - 4) as usize);
                    let style = Style {
                        bg: paint.bg,
                        ..theme.title
                    };
                    canvas.text(rect.x + 1, rect.y, &format!(" {title} "), style);
                }
                if let (Kind::Dialog { offset, content }, Some(view)) =
                    (&props.kind, self.scroll_area(id))
                {
                    let style = |base| Style {
                        bg: paint.bg,
                        ..base
                    };
                    scrollbar(
                        canvas,
                        rect.right() - 1,
                        view.y,
                        view.h,
                        ((*offset).max(0) as usize, (*content).max(0) as usize),
                        (style(theme.border), style(theme.accent)),
                    );
                }
                if let Kind::Menu { items, rows } = &props.kind {
                    let edge = i32::from(border != Border::None);
                    let inner = Rect::new(
                        rect.x + edge,
                        rect.y + edge,
                        rect.w - 2 * edge,
                        rect.h - 2 * edge,
                    );
                    let mut canvas = canvas.clipped(inner);
                    for (row, (index, item)) in
                        (0..inner.h).zip(items.iter().enumerate().skip(rows.offset))
                    {
                        let y = inner.y + row;
                        let chosen = rows.selected == Some(index);
                        let style = if disabled {
                            theme.disabled
                        } else if chosen && focused {
                            theme.focus
                        } else if chosen {
                            theme.selected
                        } else {
                            paint
                        };
                        canvas.fill(Rect::new(inner.x, y, inner.w, 1), style);
                        let hint = text_width(&item.hint) as i32;
                        let room = inner.w - 2 - if hint > 0 { hint + 2 } else { 0 };
                        let label = truncate(&item.label, room.max(0) as usize);
                        canvas.text(inner.x + 1, y, &label, style);
                        if hint > 0 {
                            let faint = if chosen {
                                style
                            } else {
                                Style {
                                    bg: style.bg,
                                    ..theme.muted
                                }
                            };
                            canvas.text(inner.right() - 1 - hint, y, &item.hint, faint);
                        }
                    }
                }
            }
            Kind::Label { text, wrap: on } => {
                let lines = wrap(text, if *on { rect.w as usize } else { 0 });
                for (row, line) in (0..rect.h).zip(lines) {
                    let line = text[line].trim_end();
                    let line = truncate(line, rect.w as usize);
                    let free = rect.w - text_width(&line) as i32;
                    let x = rect.x
                        + match props.text_align {
                            Align::Center => free / 2,
                            Align::End => free,
                            Align::Start | Align::Stretch => 0,
                        };
                    canvas.text(x, rect.y + row, &line, plain(theme.panel));
                }
            }
            Kind::Button { label } => {
                let style = props.paint(if disabled {
                    Style {
                        bg: theme.control.bg,
                        ..theme.disabled
                    }
                } else if focused {
                    theme.focus
                } else if hovered {
                    theme.hover
                } else {
                    theme.control
                });
                canvas.fill(rect, style);
                let room = (rect.w - 4).max(0) as usize;
                let [open, close] = if disabled && theme.disabled_looks_enabled() {
                    ['(', ')']
                } else {
                    ['[', ']']
                };
                let text = format!("{open} {} {close}", truncate(label, room));
                let x = rect.x + (rect.w - text_width(&text) as i32).max(0) / 2;
                canvas.text(x, rect.y + (rect.h - 1) / 2, &text, style);
            }
            Kind::Checkbox { label, checked } => {
                let style = if focused && !disabled {
                    props.paint(theme.focus)
                } else if hovered {
                    props.paint(theme.hover)
                } else {
                    plain(theme.panel)
                };
                if focused || hovered {
                    let width = text_width(label) as i32 + 4;
                    canvas.fill(Rect::new(rect.x, rect.y, width.min(rect.w), 1), style);
                }
                let mark = match (*checked, disabled && theme.disabled_looks_enabled()) {
                    (true, false) => "[x]",
                    (false, false) => "[ ]",
                    (true, true) => "(x)",
                    (false, true) => "( )",
                };
                let mark_style = if focused || hovered || disabled {
                    style
                } else {
                    plain(theme.accent)
                };
                canvas.text(rect.x, rect.y, mark, mark_style);
                let label = truncate(label, (rect.w - 4).max(0) as usize);
                canvas.text(rect.x + 4, rect.y, &label, style);
            }
            Kind::Slider(range) => {
                let track = track_width(rect.w, range);
                // Inverting the block would make a hole of the knob: the number is inverted instead.
                // A colored focus lights the cell of the knob, with a line in it: a block in the
                // text color of the focus would hardly show on the panel.
                let inverting = theme.focus.attrs.contains(Attrs::REVERSE);
                let knob = (range.fraction() * f64::from(track - 1)).round() as i32;
                let last = (canvas.clip.right() - rect.x).clamp(0, track);
                for x in 0..last {
                    let (ch, style) = if x == knob {
                        if focused && !disabled && !inverting {
                            ('┃', theme.focus)
                        } else {
                            ('█', plain(theme.accent))
                        }
                    } else if x < knob {
                        ('━', plain(theme.accent))
                    } else {
                        ('─', plain(theme.muted))
                    };
                    canvas.put(rect.x + x, rect.y, ch, style);
                }
                if track < rect.w {
                    let value = range.show(range.value);
                    let x = rect.right() - value.len() as i32;
                    let style = if focused && !disabled && inverting {
                        theme.focus
                    } else {
                        plain(theme.panel)
                    };
                    canvas.text(x, rect.y, &value, style);
                }
            }
            Kind::Input {
                editor,
                placeholder,
                password,
            } => {
                canvas.fill(rect, field);
                draw_field(
                    canvas,
                    Field {
                        rect,
                        editor,
                        placeholder,
                        password: *password,
                        wrap: 0,
                        focused: focused && !disabled,
                        style: field,
                        muted: theme.muted,
                        selection: theme.selection,
                    },
                );
            }
            Kind::Area {
                editor,
                placeholder,
                wrap: on,
                ..
            } => {
                canvas.fill(rect, field);
                let width = (rect.w - 1).max(1);
                let wrap_width = if *on { width as usize } else { 0 };
                let area = Rect::new(rect.x, rect.y, width, rect.h);
                draw_field(
                    &mut canvas.clipped(area),
                    Field {
                        rect: area,
                        editor,
                        placeholder,
                        password: false,
                        wrap: wrap_width,
                        focused: focused && !disabled,
                        style: field,
                        muted: theme.muted,
                        selection: theme.selection,
                    },
                );
                let total = editor.lines(wrap_width).len();
                scrollbar(
                    canvas,
                    rect.right() - 1,
                    rect.y,
                    rect.h,
                    (editor.scroll_y, total),
                    (
                        Style {
                            bg: field.bg,
                            ..theme.muted
                        },
                        Style {
                            bg: field.bg,
                            ..theme.accent
                        },
                    ),
                );
            }
            Kind::List { items, rows } => {
                canvas.fill(rect, field);
                let bar = items.len() > rect.h as usize;
                let width = rect.w - i32::from(bar);
                for (row, (index, item)) in
                    (0..rect.h).zip(items.iter().enumerate().skip(rows.offset))
                {
                    let y = rect.y + row;
                    let style = self.row_style(id, rows.selected == Some(index), y, field);
                    canvas.fill(Rect::new(rect.x, y, width, 1), style);
                    let item = truncate(item, (width - 2).max(0) as usize);
                    canvas.text(rect.x + 1, y, &item, style);
                }
                if bar {
                    scrollbar(
                        canvas,
                        rect.right() - 1,
                        rect.y,
                        rect.h,
                        (rows.offset, items.len()),
                        (
                            Style {
                                bg: field.bg,
                                ..theme.muted
                            },
                            Style {
                                bg: field.bg,
                                ..theme.accent
                            },
                        ),
                    );
                }
            }
            Kind::Table {
                columns,
                cells,
                rows,
            } => {
                canvas.fill(rect, field);
                let height = (rect.h - 1).max(0);
                let bar = cells.len() > height as usize;
                let width = rect.w - i32::from(bar);
                let mut widths = column_widths(columns, cells);
                // Takes from the widest column until the row fits.
                let room = (width - 1).max(0) as usize;
                loop {
                    let gaps = widths.len().saturating_sub(1);
                    let used = widths.iter().sum::<usize>() + gaps;
                    let Some(widest) = widths.iter_mut().max() else {
                        break;
                    };
                    if used <= room || *widest <= 1 {
                        break;
                    }
                    *widest -= (used - room).min(*widest - 1).min((*widest / 4).max(1));
                }
                let line = |canvas: &mut Canvas, values: &[String], y: i32, style: Style| {
                    let mut x = rect.x + 1;
                    for (value, &w) in values.iter().zip(&widths) {
                        if x >= rect.x + width {
                            break;
                        }
                        canvas.text(x, y, &truncate(value, w), style);
                        x += w as i32 + 1;
                    }
                };
                let head = Style {
                    bg: field.bg,
                    attrs: theme.title.attrs.with(Attrs::UNDERLINE),
                    ..theme.title
                };
                line(canvas, columns, rect.y, head);
                for (row, (index, values)) in
                    (0..height).zip(cells.iter().enumerate().skip(rows.offset))
                {
                    let y = rect.y + 1 + row;
                    let style = self.row_style(id, rows.selected == Some(index), y, field);
                    canvas.fill(Rect::new(rect.x, y, width, 1), style);
                    line(canvas, values, y, style);
                }
                if bar {
                    scrollbar(
                        canvas,
                        rect.right() - 1,
                        rect.y + 1,
                        height,
                        (rows.offset, cells.len()),
                        (
                            Style {
                                bg: field.bg,
                                ..theme.muted
                            },
                            Style {
                                bg: field.bg,
                                ..theme.accent
                            },
                        ),
                    );
                }
            }
            Kind::Tabs { titles, selected } => {
                let row = tab_row(titles, *selected, rect.x, rect.w);
                for (i, x, width) in row.tabs {
                    let style = if disabled {
                        theme.disabled
                    } else if i == *selected && focused {
                        theme.focus
                    } else if i == *selected {
                        theme.selected
                    } else if hovered
                        && self.pointer.1 == rect.y
                        && (x..x + width).contains(&self.pointer.0)
                    {
                        theme.hover
                    } else {
                        plain(theme.muted)
                    };
                    let title = truncate(&titles[i], (width - 2).max(0) as usize);
                    canvas.text(x, rect.y, &format!(" {title} "), style);
                }
                for (at, mark) in [(row.before, '‹'), (row.after, '›')] {
                    if let Some(x) = at {
                        canvas.put(x, rect.y, mark, plain(theme.accent));
                    }
                }
            }
            Kind::Scroll { offset, content } => {
                scrollbar(
                    canvas,
                    rect.right() - 1,
                    rect.y,
                    rect.h,
                    ((*offset).max(0) as usize, (*content).max(0) as usize),
                    (
                        plain(theme.muted),
                        plain(if focused { theme.title } else { theme.accent }),
                    ),
                );
            }
            Kind::Progress { value, percent } => {
                let label = format!("{:>3.0}%", value * 100.0);
                let bar = if *percent && rect.w > 6 {
                    rect.w - 5
                } else {
                    rect.w
                };
                // Eighths of a cell.
                let filled = (value * f64::from(bar) * 8.0).round() as i32;
                for x in 0..(canvas.clip.right() - rect.x).clamp(0, bar.max(0)) {
                    let eighths = (filled - x * 8).clamp(0, 8);
                    let ch = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'][eighths as usize];
                    let style = Style {
                        bg: theme.field.bg,
                        ..plain(theme.accent)
                    };
                    canvas.put(rect.x + x, rect.y, ch, style);
                }
                if bar < rect.w {
                    canvas.text(rect.x + bar + 1, rect.y, &label, plain(theme.panel));
                }
            }
            Kind::Image(picture) => draw_image(canvas, rect, picture),
            Kind::Web(web) => match web.surface() {
                Some(mut surface) => {
                    let paint = props.paint(theme.panel);
                    let keys = focused && !disabled;
                    draw_web(canvas, rect, &mut *surface, paint, keys, self.size);
                }
                None => {
                    canvas.fill(rect, field);
                    let style = Style {
                        bg: field.bg,
                        ..theme.muted
                    };
                    canvas.text(rect.x + 1, rect.y, "no browser attached", style);
                    canvas.text(rect.x + 1, rect.y + 1, &web.url, field);
                }
            },
            Kind::Column | Kind::Row | Kind::Grid { .. } => {}
        }
    }

    /// The style of a row of a list or table.
    fn row_style(&self, id: WidgetId, chosen: bool, y: i32, field: Style) -> Style {
        if self.is_disabled(id) {
            field
        } else if chosen && self.focus == Some(id) {
            self.theme.focus
        } else if chosen {
            self.theme.selected
        } else if self.hover == Some(id) && self.pointer.1 == y {
            self.theme.hover
        } else {
            field
        }
    }
}

fn draw_border(canvas: &mut Canvas, rect: Rect, border: Border, style: Style) {
    let Some([across, down, top_left, top_right, bottom_left, bottom_right]) = border.chars()
    else {
        return;
    };
    if rect.w < 2 || rect.h < 2 {
        return;
    }
    let (right, bottom) = (rect.right() - 1, rect.bottom() - 1);
    // Only what can be seen: a widget may be far larger than the screen.
    let seen = rect.intersect(canvas.clip);
    for x in seen.x.max(rect.x + 1)..seen.right().min(right) {
        canvas.put(x, rect.y, across, style);
        canvas.put(x, bottom, across, style);
    }
    for y in seen.y.max(rect.y + 1)..seen.bottom().min(bottom) {
        canvas.put(rect.x, y, down, style);
        canvas.put(right, y, down, style);
    }
    canvas.put(rect.x, rect.y, top_left, style);
    canvas.put(right, rect.y, top_right, style);
    canvas.put(rect.x, bottom, bottom_left, style);
    canvas.put(right, bottom, bottom_right, style);
}

/// A text field to draw.
struct Field<'a> {
    rect: Rect,
    editor: &'a Editor,
    placeholder: &'a str,
    password: bool,
    wrap: usize,
    focused: bool,
    style: Style,
    muted: Style,
    selection: Style,
}

fn draw_field(canvas: &mut Canvas, field: Field) {
    let Field { rect, editor, .. } = field;
    let text = editor.text();
    if text.is_empty() {
        let style = Style {
            bg: field.style.bg,
            ..field.muted
        };
        canvas.text(rect.x, rect.y, field.placeholder, style);
    }
    let lines = editor.lines(field.wrap);
    let selection = editor.selection();
    let (cursor_line, cursor_column) = editor.position(&lines);
    let left = rect.x - editor.scroll_x as i32;
    for (row, (index, line)) in (0..rect.h).zip(lines.iter().enumerate().skip(editor.scroll_y)) {
        let y = rect.y + row;
        let mut x = left;
        for (at, cluster) in text[line.clone()].grapheme_indices(true) {
            if x >= rect.right() {
                break;
            }
            let width = cluster_width(cluster) as i32;
            let at = line.start + at;
            let style = if selection.as_ref().is_some_and(|s| s.contains(&at)) {
                field.selection
            } else {
                field.style
            };
            if x + width > rect.x {
                if field.password {
                    for i in 0..width {
                        canvas.put(x + i, y, '•', style);
                    }
                } else {
                    canvas.text(x, y, cluster, style);
                }
            }
            x += width;
        }
        // A selected line break shows as a selected space.
        if selection.as_ref().is_some_and(|s| s.contains(&line.end)) && line.end < text.len() {
            canvas.put(x, y, ' ', field.selection);
        }
        // The terminal's cursor is hidden: the cell under it is shown inverted.
        if field.focused && index == cursor_line {
            let x = left + cursor_column as i32;
            // At the right end of a wrapped line there is no cell after it.
            let mut x = x.min(rect.right() - 1);
            if let (Ok(col), Ok(line)) = (u16::try_from(x), u16::try_from(y))
                && x > rect.x
                && canvas
                    .grid
                    .get(col, line)
                    .is_some_and(|c| c.ch == CONTINUATION)
            {
                x -= 1;
            }
            let inverted = Style {
                attrs: field.style.attrs.with(Attrs::REVERSE),
                ..field.style
            };
            canvas.restyle(Rect::new(x, y, 1, 1), inverted);
        }
    }
}

/// Has a surface draw on a grid as large as its view, and copies what shows of it.
fn draw_web(
    canvas: &mut Canvas,
    rect: Rect,
    surface: &mut dyn WebSurface,
    behind: Style,
    focused: bool,
    screen: (u16, u16),
) {
    // A widget may be far larger than the screen: what it draws on is bounded.
    let side = |wanted: i32, screen: u16| wanted.clamp(0, i32::from(screen.max(256))) as u16;
    let mut grid = CellGrid::new(side(rect.w, screen.0), side(rect.h, screen.1));
    surface.draw(&mut grid, focused);
    // What the surface leaves in the colors of the terminal takes those of the interface.
    canvas.fill(rect, behind);
    let seen = rect.intersect(canvas.clip);
    for y in seen.y..seen.bottom() {
        for x in seen.x..seen.right() {
            let (col, row) = (x - rect.x, y - rect.y);
            let (Ok(col), Ok(row)) = (u16::try_from(col), u16::try_from(row)) else {
                continue;
            };
            if let Some(cell) = grid.get(col, row)
                && cell.ch != CONTINUATION
            {
                canvas.put(x, y, cell.ch, cell.style);
            }
        }
    }
}

/// A picture scaled to fit `rect`, keeping its shape, drawn with half blocks.
fn draw_image(canvas: &mut Canvas, rect: Rect, picture: &Picture) {
    let image = &picture.image;
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 || rect.is_empty() {
        return;
    }
    // Half blocks give pixels about as wide as tall: one by column, two by row.
    let (room_w, room_h) = (rect.w.min(1024) as u32, rect.h.min(512) as u32 * 2);
    let scale = (f64::from(room_w) / f64::from(w)).min(f64::from(room_h) / f64::from(h));
    let cols = ((f64::from(w) * scale).round() as u32).clamp(1, room_w);
    let rows = ((f64::from(h) * scale / 2.0).round() as u32).clamp(1, room_h / 2);
    let size = (cols as u16, rows as u16);
    let mut kept = picture.cells.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.as_ref().is_some_and(|c| (c.cols(), c.rows()) != size) {
        *kept = None;
    }
    let cells = kept.get_or_insert_with(|| {
        let scaled = resize(image, cols, rows * 2, Filter::Smooth);
        let mut cells = CellGrid::new(size.0, size.1);
        Encoder::new().encode(&scaled, Mode::Half, &EncodeOptions::default(), &mut cells);
        cells
    });
    let left = rect.x + (rect.w - cols as i32) / 2;
    let top = rect.y + (rect.h - rows as i32) / 2;
    for y in 0..rows as u16 {
        for x in 0..cols as u16 {
            if let Some(cell) = cells.get(x, y) {
                let mut style = cell.style;
                if style.bg == Color::Default {
                    style.bg = style.fg;
                }
                canvas.put(left + i32::from(x), top + i32::from(y), cell.ch, style);
            }
        }
    }
}
