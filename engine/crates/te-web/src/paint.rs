//! Drawing a layout on a grid of cells, through a window that scrolls.

use std::sync::Arc;

use te_core::cell::{Attrs, CONTINUATION, Cell, CellGrid, Color, Style};
use te_core::color::Rgba;
use te_gfx::color::Palette;
use te_gfx::encode::ColorDepth;
use te_ui::Rect;
use te_ui::text::{cluster_width, shown, truncate};
use unicode_segmentation::UnicodeSegmentation;

use crate::find::Mark;
use crate::forms::{Forms, State};
use crate::layout::{Layout, Slot, Target};
use crate::style::{Rgb, TEXT};

/// The background of a page that sets none.
pub(crate) const CANVAS: Rgb = (250, 250, 248);
/// What the matches of a search are marked with, and the one the search is at.
const FOUND: Rgb = (255, 229, 100);
const FOUND_HERE: Rgb = (255, 150, 50);
/// The color of the words that stand in an empty field.
const HINT: Rgb = (112, 112, 112);
/// The least contrast text may have with what is behind it (that of WCAG for normal text).
const CONTRAST: f32 = 4.5;

/// Which colors a page is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Colors {
    /// Those of the page: a light page unless it says otherwise.
    #[default]
    Page,
    /// Those of the terminal: the colors of the page are left out.
    Terminal,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Paint<'a> {
    pub(crate) colors: Colors,
    pub(crate) depth: ColorDepth,
    /// The target that has the keyboard.
    pub(crate) focus: Option<u32>,
    /// The controls of the page and what the user put in them.
    pub(crate) forms: &'a Forms,
    pub(crate) state: &'a State,
    /// The field being written in, and where in its text.
    pub(crate) cursor: Option<(u32, usize)>,
    pub(crate) marks: &'a [Mark],
}

/// The column of the area where the column 0 of the page is, before scrolling across: a page narrower than
/// the area goes in the middle.
pub(crate) fn margin(layout: &Layout, width: u32) -> u32 {
    width.saturating_sub(layout.content_width) / 2
}

fn luminance((r, g, b): Rgb) -> f32 {
    let channel = te_gfx::color::to_linear;
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Black or white, whichever reads better on `bg`.
fn readable(bg: Rgb) -> Rgb {
    let (black, white) = ((0, 0, 0), (255, 255, 255));
    if contrast(black, bg) >= contrast(white, bg) {
        black
    } else {
        white
    }
}

/// The nearest color the terminal has.
fn reduce((r, g, b): Rgb, depth: ColorDepth) -> Color {
    let nearest = |palette: &Palette| palette.code(palette.nearest(Rgba::rgb(r, g, b)));
    match depth {
        ColorDepth::TrueColor => Color::Rgb(r, g, b),
        ColorDepth::Palette256 => nearest(Palette::xterm256()),
        ColorDepth::Ansi16 => nearest(Palette::ansi16()),
        ColorDepth::Mono => Color::Default,
    }
}

impl Paint<'_> {
    /// The colors of text of color `fg` over `bg`.
    fn colors(&self, fg: Rgb, bg: Rgb) -> (Color, Color) {
        let fg = if contrast(fg, bg) < CONTRAST {
            readable(bg)
        } else {
            fg
        };
        let (mut text, back) = (reduce(fg, self.depth), reduce(bg, self.depth));
        // Two colors may meet in a small palette.
        if text == back && self.depth != ColorDepth::Mono {
            text = reduce(readable(bg), self.depth);
        }
        (text, back)
    }

    /// The style of the empty page.
    pub(crate) fn blank(&self, layout: &Layout) -> Style {
        match self.colors {
            Colors::Page => {
                let (fg, bg) = self.colors(TEXT, layout.canvas.unwrap_or(CANVAS));
                Style {
                    fg,
                    bg,
                    attrs: Attrs::NONE,
                }
            }
            Colors::Terminal => Style::default(),
        }
    }
}

/// Draws the part of the page that starts at row `top` and column `left` into `area` of the grid.
/// `picture` gives the cells of a picture that arrived.
pub(crate) fn paint(
    layout: &Layout,
    grid: &mut CellGrid,
    area: Rect,
    left: u32,
    top: u32,
    paint: Paint,
    picture: &mut dyn FnMut(&Slot) -> Option<Arc<CellGrid>>,
) {
    let width = area.w.max(0) as u32;
    let height = area.h.max(0) as u32;
    let margin = margin(layout, width);
    let canvas = layout.canvas.unwrap_or(CANVAS);
    let blank = paint.blank(layout);
    // The color behind each cell of the window.
    let mut backgrounds = vec![canvas; (width * height) as usize];
    for colored in &layout.areas {
        let rows = colored.y0.max(top)..colored.y1.min(top.saturating_add(height));
        for row in rows {
            let from = (colored.x0 + margin).saturating_sub(left).min(width);
            let to = (colored.x1 + margin).saturating_sub(left).min(width);
            let start = ((row - top) * width) as usize;
            backgrounds[start + from as usize..start + to as usize].fill(colored.color);
        }
    }
    let mut set = |col: u32, row: u32, ch: char, style: Style| {
        let x = area.x + col as i32;
        let y = area.y + row as i32;
        if x >= 0 && y >= 0 {
            grid.set(x as u16, y as u16, Cell { ch, style });
        }
    };
    for row in 0..height {
        for col in 0..width {
            let style = match paint.colors {
                Colors::Page => Style {
                    bg: reduce(backgrounds[(row * width + col) as usize], paint.depth),
                    ..blank
                },
                Colors::Terminal => blank,
            };
            set(col, row, ' ', style);
        }
    }
    for row in 0..height {
        let Some(line) = layout.lines.get((top + row) as usize) else {
            break;
        };
        for span in &line.spans {
            if span.x + margin + span.width <= left || span.x + margin >= left + width {
                continue;
            }
            let target = span.target.and_then(|t| layout.targets.get(t as usize));
            let link = matches!(target, Some(Target::Link(_) | Target::Expand(_)));
            let mut focused = span.target.is_some() && span.target == paint.focus;
            // Controls show what is in them now.
            let mut text = span.text.as_str();
            let field;
            let mut cursor = None;
            // Words that only say what to write in an empty field.
            let mut hint = false;
            if let Some(&Target::Field { control, line }) = target {
                let writing = paint.cursor.filter(|c| c.0 == control);
                hint = writing.is_none() && paint.forms.shows_placeholder(control, paint.state);
                let (shown, column) =
                    paint
                        .forms
                        .render(control, line, paint.state, writing.map(|c| c.1));
                field = shown;
                text = &field;
                cursor = column.map(|c| span.x + margin + c as u32);
                // A field being written in shows its cursor rather than being turned over.
                focused &= writing.is_none();
            }
            let mut attrs = Attrs::NONE;
            for (on, attr) in [
                (span.look.bold, Attrs::BOLD),
                (span.look.italic, Attrs::ITALIC),
                (span.look.underline, Attrs::UNDERLINE),
                (focused, Attrs::REVERSE),
            ] {
                if on {
                    attrs = attrs.with(attr);
                }
            }
            let mut at = span.x + margin;
            let end = at + span.width;
            for cluster in text.graphemes(true) {
                let size = cluster_width(cluster) as u32;
                // A wide character cut by either edge is left blank.
                if at >= left && at + size <= left + width && at + size <= end {
                    let col = at - left;
                    let mut style = match paint.colors {
                        Colors::Page => {
                            let behind = backgrounds[(row * width + col) as usize];
                            let (fg, bg) =
                                paint.colors(span.look.fg, span.look.bg.unwrap_or(behind));
                            Style { fg, bg, attrs }
                        }
                        Colors::Terminal => Style {
                            fg: if link && paint.depth != ColorDepth::Mono {
                                Color::Indexed(12)
                            } else {
                                Color::Default
                            },
                            bg: Color::Default,
                            attrs,
                        },
                    };
                    if hint && !matches!(cluster, "[" | "]" | "_") {
                        match paint.colors {
                            Colors::Page => {
                                let behind = backgrounds[(row * width + col) as usize];
                                let behind = span.look.bg.unwrap_or(behind);
                                style.fg = paint.colors(HINT, behind).0;
                            }
                            Colors::Terminal if paint.depth != ColorDepth::Mono => {
                                style.fg = Color::Indexed(8);
                            }
                            Colors::Terminal => {}
                        }
                        style.attrs = style.attrs.with(Attrs::ITALIC);
                    }
                    if cursor == Some(at) {
                        style.attrs = style.attrs.with(Attrs::REVERSE);
                    }
                    if let Some(mark) = paint
                        .marks
                        .iter()
                        .find(|m| m.row == top + row && at >= m.x0 + margin && at < m.x1 + margin)
                    {
                        match paint.colors {
                            Colors::Page => {
                                let color = if mark.current { FOUND_HERE } else { FOUND };
                                (style.fg, style.bg) = paint.colors((0, 0, 0), color);
                            }
                            Colors::Terminal => {
                                style.attrs = style.attrs.with(Attrs::REVERSE);
                            }
                        }
                        if mark.current || paint.depth == ColorDepth::Mono {
                            style.attrs = style.attrs.with(Attrs::REVERSE);
                        }
                    }
                    let mut offset = 0;
                    for ch in shown(cluster) {
                        set(col + offset, row, ch, style);
                        let wide = te_core::cell::char_width(ch) == 2;
                        if wide {
                            set(col + offset + 1, row, CONTINUATION, style);
                        }
                        offset += if wide { 2 } else { 1 };
                    }
                }
                at += size;
            }
        }
    }

    for side in &layout.sides {
        let at = side.x + margin;
        if at < left || at >= left + width {
            continue;
        }
        let col = at - left;
        for y in side.y0.max(top)..side.y1.min(top.saturating_add(height)) {
            let row = y - top;
            let style = match paint.colors {
                Colors::Page => {
                    let behind = backgrounds[(row * width + col) as usize];
                    let (fg, bg) = paint.colors(side.color, behind);
                    Style {
                        fg,
                        bg,
                        attrs: Attrs::NONE,
                    }
                }
                Colors::Terminal => Style::default(),
            };
            set(col, row, '│', style);
        }
    }

    for slot in &layout.pictures {
        if slot.y + slot.rows <= top || slot.y >= top.saturating_add(height) {
            continue;
        }
        let focused = slot.target.is_some() && slot.target == paint.focus;
        let start = slot.x + margin;
        if let Some(cells) = picture(slot) {
            for y in slot.y.max(top)..(slot.y + slot.rows).min(top + height) {
                for x in start.max(left)..(start + slot.cols).min(left + width) {
                    let at = ((x - start) as u16, (y - slot.y) as u16);
                    let Some(&cell) = cells.get(at.0, at.1) else {
                        continue;
                    };
                    let mut cell = cell;
                    if focused {
                        // A frame around it; where there is no room for one, it is turned over.
                        match frame(at, (slot.cols, slot.rows)) {
                            Some(ch) => (cell.ch, cell.style) = (ch, focus_frame(paint.depth)),
                            None if slot.cols < 3 || slot.rows < 2 => {
                                cell.style.attrs = cell.style.attrs.with(Attrs::REVERSE);
                            }
                            None => {}
                        }
                    }
                    set(x - left, y - top, cell.ch, cell.style);
                }
            }
            continue;
        }
        // Its words, until it arrives or instead of it.
        if slot.y < top {
            continue;
        }
        let row = slot.y - top;
        let mut at = start;
        for ch in truncate(&slot.alt, slot.cols as usize)
            .chars()
            .flat_map(|c| {
                let wide = te_core::cell::char_width(c) == 2;
                [Some(c), wide.then_some(CONTINUATION)]
            })
        {
            let Some(ch) = ch else { continue };
            if at >= left && at < left + width {
                let mut style = match paint.colors {
                    Colors::Page => {
                        let behind = backgrounds[(row * width + at - left) as usize];
                        let (fg, bg) = paint.colors(slot.look.fg, behind);
                        Style {
                            fg,
                            bg,
                            attrs: Attrs::NONE,
                        }
                    }
                    Colors::Terminal => Style::default(),
                };
                if focused {
                    style.attrs = style.attrs.with(Attrs::REVERSE);
                }
                set(at - left, row, ch, style);
            }
            at += 1;
        }
    }
}

/// The character of the frame at cell `(x, y)` of a box of `cols` by `rows`, if it is on its edge and the
/// box is large enough to have one.
fn frame((x, y): (u16, u16), (cols, rows): (u32, u32)) -> Option<char> {
    if cols < 3 || rows < 2 {
        return None;
    }
    let (x, y) = (u32::from(x), u32::from(y));
    Some(match (x == 0, x + 1 == cols, y == 0, y + 1 == rows) {
        (true, _, true, _) => '┏',
        (_, true, true, _) => '┓',
        (true, _, _, true) => '┗',
        (_, true, _, true) => '┛',
        (true, ..) | (_, true, ..) => '┃',
        (_, _, true, _) | (.., true) => '━',
        _ => return None,
    })
}

/// How the frame of a chosen picture is drawn: it must show over any picture.
fn focus_frame(depth: ColorDepth) -> Style {
    if depth == ColorDepth::Mono {
        return Style {
            fg: Color::Default,
            bg: Color::Default,
            attrs: Attrs::REVERSE,
        };
    }
    Style {
        fg: Color::Indexed(0),
        bg: Color::Indexed(11),
        attrs: Attrs::BOLD,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use url::Url;

    use super::*;
    use crate::css::{Rules, Screen};
    use crate::layout::{Options, layout};
    use crate::limits::Limits;
    use crate::style::cascade;

    #[test]
    fn unreadable_colors_are_replaced() {
        let (forms, state) = (Forms::default(), State::new());
        let paint = Paint {
            colors: Colors::Page,
            depth: ColorDepth::TrueColor,
            focus: None,
            forms: &forms,
            state: &state,
            cursor: None,
            marks: &[],
        };
        let (fg, _) = paint.colors((200, 200, 200), (255, 255, 255));
        assert_eq!(fg, Color::Rgb(0, 0, 0));
        let (fg, _) = paint.colors(TEXT, (10, 10, 40));
        assert_eq!(fg, Color::Rgb(255, 255, 255));
        let (fg, _) = paint.colors((0, 0, 0), (255, 255, 255));
        assert_eq!(fg, Color::Rgb(0, 0, 0));
        let few = Paint {
            depth: ColorDepth::Ansi16,
            ..paint
        };
        let (fg, bg) = few.colors((118, 118, 118), (0, 0, 0));
        assert_ne!(fg, bg);
    }

    /// A generator of pseudorandom numbers with a fixed seed.
    struct Random(u64);

    impl Random {
        fn next(&mut self, below: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % below as u64) as usize
        }

        fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
            of[self.next(of.len())]
        }
    }

    fn document(random: &mut Random) -> String {
        const TAGS: [&str; 27] = [
            "form",
            "textarea",
            "nav",
            "div",
            "p",
            "span",
            "a",
            "b",
            "ul",
            "li",
            "ol",
            "table",
            "tr",
            "td",
            "th",
            "h1",
            "pre",
            "br",
            "img",
            "input",
            "select",
            "option",
            "center",
            "caption",
            "blockquote",
            "hr",
            "button",
        ];
        const ATTRIBUTES: [&str; 14] = [
            "type=checkbox",
            "type=password",
            "src=a.png",
            "width=400",
            "height=200",
            "role=navigation",
            "href=/x",
            "colspan=3",
            "rowspan=2",
            "alt=picture",
            "width=50%",
            "id=a",
            "hidden",
            "value=abc",
        ];
        const STYLES: [&str; 28] = [
            "display:flex",
            "display:grid;grid-template-columns:1fr 2fr auto",
            "flex-wrap:wrap;justify-content:center",
            "flex:1 0 100px",
            "float:left;width:200px",
            "clear:both",
            "grid-column:1/-1",
            "gap:40px",
            "display:inline",
            "display:table",
            "display:none",
            "display:list-item",
            "display:contents",
            "display:table-cell",
            "white-space:nowrap",
            "white-space:pre",
            "text-align:center",
            "text-align:right",
            "margin:0 auto",
            "padding:40px",
            "width:1000px",
            "max-width:3px",
            "border:1px solid",
            "text-indent:200px",
            "background:#123",
            "color:#fff",
            "float:right",
            "text-transform:uppercase",
        ];
        const WORDS: [&str; 8] = [
            "word",
            "a",
            "incomprehensibilities",
            "\u{6f22}\u{5b57}",
            "\u{1f468}\u{200d}\u{1f469}",
            "e\u{301}",
            "&nbsp;",
            "http://example.org/a/b/c",
        ];
        let mut html = String::new();
        for _ in 0..random.next(120) {
            match random.next(8) {
                0..=2 => {
                    html.push('<');
                    html.push_str(random.pick(&TAGS));
                    if random.next(3) == 0 {
                        html.push(' ');
                        html.push_str(random.pick(&ATTRIBUTES));
                    }
                    if random.next(2) == 0 {
                        html.push_str(&format!(
                            " style='{};{}'",
                            random.pick(&STYLES),
                            random.pick(&STYLES)
                        ));
                    }
                    html.push('>');
                }
                3 => html.push_str(&format!("</{}>", random.pick(&TAGS))),
                _ => {
                    html.push_str(random.pick(&WORDS));
                    html.push_str(random.pick(&[" ", "", "\n", "  "]));
                }
            }
        }
        html
    }

    #[test]
    fn any_document_at_any_width_can_be_drawn() {
        let limits = Limits::default();
        let base = Url::parse("http://example.org/").unwrap();
        let mut random = Random(0x2545_f491_4f6c_dd1d);
        for round in 0..600 {
            let html = document(&mut random);
            let cols = if round % 4 == 0 {
                1 + random.next(6) as u16
            } else {
                1 + random.next(140) as u16
            };
            let dom = crate::dom::parse(&html, &limits, || false);
            let rules = Rules {
                rules: Vec::new(),
                limit: limits.css_rules,
            };
            let screen = Screen {
                width: f32::from(cols) * 8.0,
                dark: false,
            };
            let cancel = AtomicBool::new(false);
            let styles = cascade(&dom, &rules, screen, limits.style_work, &cancel);
            let forms = Forms::read(&dom);
            let expanded = std::collections::HashSet::new();
            let options = Options {
                forms: &forms,
                sizes: Default::default(),
                images: true,
                expanded: &expanded,
                root: None,
                heading: None,
                hidden: None,
            };
            let layout = layout(
                &dom,
                &styles,
                &base,
                cols,
                &limits,
                &AtomicBool::new(false),
                &options,
            );
            let rows = 1 + random.next(30) as u16;
            let mut grid = CellGrid::new(cols, rows);
            let area = Rect {
                x: 0,
                y: 0,
                w: i32::from(cols),
                h: i32::from(rows),
            };
            let state = State::new();
            let marks = [Mark {
                row: random.next(5) as u32,
                x0: 1,
                x1: 9,
                current: round % 3 == 0,
            }];
            let paint = Paint {
                colors: if round % 2 == 0 {
                    Colors::Page
                } else {
                    Colors::Terminal
                },
                depth: ColorDepth::ALL[round % ColorDepth::ALL.len()],
                focus: Some(random.next(3) as u32),
                forms: &forms,
                state: &state,
                cursor: (round % 5 == 0).then_some((0, 0)),
                marks: &marks,
            };
            let top = random.next(layout.lines.len() + 2) as u32;
            let left = random.next(4) as u32;
            super::paint(&layout, &mut grid, area, left, top, paint, &mut |_| None);
            // Nothing the terminal would obey reaches the grid.
            for cell in grid.cells() {
                assert!(cell.ch == CONTINUATION || !cell.ch.is_control(), "{html}");
            }
        }
    }
}
