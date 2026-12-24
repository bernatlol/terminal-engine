//! Where every widget goes: the tree is given to `taffy`, with one unit for each cell.

use std::collections::HashMap;

use taffy::prelude::{
    AlignContent, AlignItems, AvailableSpace, Dimension, Display, FlexDirection, LengthPercentage,
    LengthPercentageAuto, NodeId, Size as TaffySize, Style, TaffyTree, fr,
};
use taffy::{Overflow, Point, Rect as TaffyRect};

use crate::canvas::Rect;
use crate::text::{text_width, widest_line, wrap};
use crate::theme::Border;
use crate::tree::{Node, Ui, WidgetId};
use crate::widget::{Align, Kind, Size};

/// Widest or tallest natural size a widget asks for.
const LIMIT: usize = 4096;
/// Widgets nested deeper than this are not shown: nothing sensible is, and it keeps the stack shallow.
const MAX_DEPTH: usize = 48;
/// A wrapped label is not squeezed narrower than this, or than its longest word if that is shorter.
const NARROWEST: usize = 8;
/// Largest share of its parent a widget may ask for, in percent.
const MAX_PERCENT: f32 = 10_000.0;
/// Furthest from the screen, in cells, that a widget can be or reach: far enough for any interface, and
/// small enough to add without overflow.
const FAR: f32 = 1_000_000.0;

/// A position or size from `taffy` as cells.
fn whole(n: f32) -> i32 {
    n.clamp(-FAR, FAR) as i32
}

fn percent(p: f32) -> f32 {
    p.clamp(0.0, MAX_PERCENT) / 100.0
}

fn cells(n: usize) -> f32 {
    n.min(LIMIT) as f32
}

fn length(n: u16) -> LengthPercentage {
    LengthPercentage::length(f32::from(n))
}

fn margin(n: u16) -> LengthPercentageAuto {
    LengthPercentageAuto::length(f32::from(n))
}

fn dimension(size: Size) -> Dimension {
    match size {
        Size::Auto => Dimension::auto(),
        Size::Cells(n) => Dimension::length(f32::from(n)),
        Size::Percent(p) if p.is_finite() => Dimension::percent(percent(p)),
        Size::Percent(_) => Dimension::auto(),
    }
}

fn limit(size: Size) -> LengthPercentageAuto {
    match size {
        Size::Auto => LengthPercentageAuto::auto(),
        Size::Cells(n) => LengthPercentageAuto::length(f32::from(n)),
        Size::Percent(p) if p.is_finite() => LengthPercentageAuto::percent(percent(p)),
        Size::Percent(_) => LengthPercentageAuto::auto(),
    }
}

/// Alignment that is "safe": what does not fit starts at the start, so that its beginning is seen.
fn items(align: Align) -> AlignItems {
    match align {
        Align::Start => AlignItems::FLEX_START,
        Align::Center => AlignItems::SAFE_CENTER,
        Align::End => AlignItems::SAFE_FLEX_END,
        Align::Stretch => AlignItems::STRETCH,
    }
}

fn content(align: Align) -> AlignContent {
    match align {
        Align::Start => AlignContent::FLEX_START,
        Align::Center => AlignContent::SAFE_CENTER,
        Align::End => AlignContent::SAFE_FLEX_END,
        Align::Stretch => AlignContent::SPACE_BETWEEN,
    }
}

impl Node {
    /// The border it is drawn with, given the theme's.
    pub(crate) fn border(&self, theme: Border) -> Border {
        match self.props.kind {
            Kind::Panel | Kind::Dialog { .. } | Kind::Menu { .. } => {
                self.props.border.unwrap_or(theme)
            }
            _ => Border::None,
        }
    }
}

/// The widths of the columns of a table: what each needs.
pub(crate) fn column_widths(columns: &[String], rows: &[Vec<String>]) -> Vec<usize> {
    let count = rows.iter().map(Vec::len).fold(columns.len(), usize::max);
    let mut widths = vec![0; count.min(256)];
    for row in std::iter::once(columns).chain(rows.iter().map(Vec::as_slice)) {
        for (width, value) in widths.iter_mut().zip(row) {
            *width = (*width).max(text_width(value)).min(LIMIT);
        }
    }
    widths
}

/// The size a widget without children would like. `available` is the width it may take, if it is known.
fn natural(
    node: &Node,
    width: Option<usize>,
    height: Option<f32>,
    screen: u16,
    theme: Border,
) -> (f32, f32) {
    // A long list asks for no more rows than the screen has.
    let rows_of = |n: usize| cells(n.min(usize::from(screen)));
    match &node.props.kind {
        Kind::Label { text, wrap: on } => {
            let lines = wrap(text, width.filter(|_| *on).map_or(0, |w| w.max(1)));
            let widest = lines
                .iter()
                .map(|l| text_width(text[l.clone()].trim_end()))
                .max()
                .unwrap_or(0);
            (cells(widest), cells(lines.len()))
        }
        Kind::Button { label } => (cells(widest_line(label) + 4), 1.0),
        Kind::Checkbox { label, .. } => (cells(widest_line(label) + 4), 1.0),
        Kind::Slider(range) => {
            let value = range.show(range.min).len().max(range.show(range.max).len());
            (cells(16 + value), 1.0)
        }
        Kind::Input { placeholder, .. } => (cells(text_width(placeholder).max(12) + 1), 1.0),
        Kind::Area { .. } => (24.0, 4.0),
        Kind::List { items, .. } => {
            let widest = items.iter().map(|i| text_width(i)).max().unwrap_or(0);
            (cells(widest + 3), rows_of(items.len().max(1)))
        }
        Kind::Menu { items, .. } => {
            let widest = items
                .iter()
                .map(|i| {
                    let hint = text_width(&i.hint);
                    text_width(&i.label) + if hint > 0 { hint + 2 } else { 0 }
                })
                .max()
                .unwrap_or(0);
            // Its border, if it has one, takes two rows of the screen.
            let frame = if node.border(theme) == Border::None {
                0
            } else {
                2
            };
            let most = usize::from(screen.saturating_sub(frame)).max(1);
            (cells(widest + 2), cells(items.len().min(most)))
        }
        Kind::Table {
            columns,
            cells: rows,
            ..
        } => {
            let widths = column_widths(columns, rows);
            let gaps = widths.len().saturating_sub(1);
            (
                cells(widths.iter().sum::<usize>() + gaps + 1),
                rows_of(rows.len() + 1),
            )
        }
        Kind::Progress { percent, .. } => (if *percent { 15.0 } else { 10.0 }, 1.0),
        Kind::Image(picture) => {
            let image = &picture.image;
            // Half blocks: one column for a pixel across, one row for two down.
            let (w, h) = (image.width() as f32, image.height() as f32);
            let w_cells = w.min(width.map_or(f32::MAX, |a| a as f32));
            let w_cells = height.map_or(w_cells, |rows| w_cells.min(rows * 2.0 * w / h.max(1.0)));
            (
                w_cells.min(LIMIT as f32),
                (h * w_cells / w.max(1.0) / 2.0).ceil().min(LIMIT as f32),
            )
        }
        // A page takes what it is given; its address says nothing about its size.
        Kind::Web(web) if web.has_surface() => (40.0, 10.0),
        Kind::Web(web) => (cells(text_width(&web.url).max(20)), 3.0),
        _ => (0.0, 0.0),
    }
}

/// The width of the longest word, the narrowest a wrapped label should be.
fn longest_word(text: &str) -> usize {
    text.split(char::is_whitespace)
        .map(text_width)
        .max()
        .unwrap_or(0)
}

/// How far a widget can be squeezed in height.
#[derive(Clone, Copy, Default)]
struct Floor {
    /// The fewest rows it is left with, margins included.
    rows: f32,
    /// Something in it scrolls (or shrinks, like a picture), so it may be lower than what it holds.
    shrinks: bool,
}

/// The floor of a widget, given that of its visible children.
fn floor(node: &Node, style: &Style, children: &[Floor]) -> Floor {
    let layout = &node.props.layout;
    // What is set on the widget, or else the sum of what it holds. What scrolls gives way even when it
    // was given a height, as it does outside a box.
    let browses = matches!(&node.props.kind, Kind::Web(web) if web.has_surface());
    let scrolls = matches!(
        node.props.kind,
        Kind::Scroll { .. }
            | Kind::List { .. }
            | Kind::Area { .. }
            | Kind::Menu { .. }
            | Kind::Table { .. }
            | Kind::Image(_)
    ) || browses;
    let set = match (layout.min_height, layout.height) {
        (Size::Cells(n), _) => Some(f32::from(n)),
        (_, Size::Cells(n)) if !scrolls => Some(f32::from(n)),
        _ => None,
    };
    let frame: f32 = [
        style.padding.top,
        style.padding.bottom,
        style.border.top,
        style.border.bottom,
    ]
    .into_iter()
    .map(|l| l.into_raw().value())
    .sum();
    let gap = f32::from(layout.gap);
    let stacked = |rows: &mut dyn Iterator<Item = f32>| {
        rows.enumerate()
            .map(|(i, r)| if i == 0 { r } else { r + gap })
            .sum::<f32>()
    };
    let tallest = |rows: &[Floor]| rows.iter().fold(0.0, |a: f32, f| a.max(f.rows));
    let holds = children.iter().any(|f| f.shrinks);
    let (content, shrinks) = match &node.props.kind {
        Kind::Row | Kind::Tabs { .. } => (tallest(children), holds),
        Kind::Grid { columns } => (
            stacked(&mut children.chunks(usize::from(*columns).max(1)).map(tallest)),
            holds,
        ),
        Kind::Column | Kind::Panel | Kind::Dialog { .. } => {
            (stacked(&mut children.iter().map(|f| f.rows)), holds)
        }
        Kind::Scroll { .. } | Kind::List { .. } | Kind::Area { .. } | Kind::Menu { .. } => {
            (1.0, true)
        }
        Kind::Table { .. } => (2.0, true),
        Kind::Image(_) => (1.0, true),
        Kind::Label { text, .. } => (cells(text.lines().count().max(1)), false),
        Kind::Web(_) if browses => (1.0, true),
        Kind::Web(_) => (3.0, false),
        _ => (1.0, false),
    };
    let margins = f32::from(layout.margin.top) + f32::from(layout.margin.bottom);
    Floor {
        rows: set.unwrap_or(content + frame) + margins,
        shrinks,
    }
}

struct Builder<'a> {
    ui: &'a Ui,
    tree: TaffyTree<WidgetId>,
    built: HashMap<WidgetId, NodeId>,
    /// Dialogs, laid out on their own, in the order they are drawn.
    dialogs: Vec<WidgetId>,
}

impl Builder<'_> {
    fn style(&self, node: &Node) -> Style {
        let props = &node.props;
        let layout = &props.layout;
        let kind = &props.kind;
        let border = node.border(self.ui.theme.border_style) != Border::None;
        let mut style = Style {
            display: Display::Flex,
            flex_direction: if matches!(kind, Kind::Row) {
                FlexDirection::Row
            } else {
                FlexDirection::Column
            },
            size: TaffySize {
                width: dimension(layout.width),
                height: dimension(layout.height),
            },
            min_size: TaffySize {
                width: limit(layout.min_width),
                height: limit(layout.min_height),
            },
            max_size: TaffySize {
                width: limit(layout.max_width),
                height: limit(layout.max_height),
            },
            flex_grow: if layout.grow.is_finite() {
                layout.grow.max(0.0)
            } else {
                0.0
            },
            margin: TaffyRect {
                top: margin(layout.margin.top),
                right: margin(layout.margin.right),
                bottom: margin(layout.margin.bottom),
                left: margin(layout.margin.left),
            },
            gap: TaffySize {
                width: length(layout.gap),
                height: length(layout.gap),
            },
            align_self: layout.align_self.map(items),
            ..Style::default()
        };
        // A wrapped label squeezed to a letter or two for each line would be as tall as its text.
        let narrowest = match kind {
            Kind::Label { text, wrap: true } if layout.min_width == Size::Auto => {
                Some(cells(longest_word(text).min(NARROWEST)))
            }
            _ => None,
        };
        // What takes the free space may also be smaller than what it holds, so that a long list inside
        // does not push its neighbours off the screen.
        if layout.grow > 0.0 {
            if layout.min_width == Size::Auto {
                style.min_size.width = LengthPercentageAuto::length(0.0);
            }
            if layout.min_height == Size::Auto {
                style.min_size.height = LengthPercentageAuto::length(0.0);
            }
        }
        if let Some(width) = narrowest {
            style.min_size.width = LengthPercentageAuto::length(width);
        }
        if let Some(align) = layout.align {
            style.align_items = items(align);
        }
        if let Some(justify) = layout.justify {
            style.justify_content = content(justify);
        }
        let framed = matches!(kind, Kind::Panel | Kind::Dialog { .. } | Kind::Menu { .. });
        if border {
            let one = LengthPercentage::length(1.0);
            style.border = TaffyRect {
                top: one,
                right: one,
                bottom: one,
                left: one,
            };
        }
        let padding = layout.padding.map(|p| (p.top, p.right, p.bottom, p.left));
        let (mut top, right, bottom, left) =
            padding.unwrap_or(if framed { (0, 1, 0, 1) } else { (0, 0, 0, 0) });
        // Without a border the title needs a row of its own.
        if framed && !border && !props.title.is_empty() {
            top = top.saturating_add(1);
        }
        match kind {
            Kind::Tabs { .. } => top = top.saturating_add(1),
            Kind::Grid { columns } => {
                style.display = Display::Grid;
                style.grid_template_columns = vec![fr(1.0); usize::from(*columns)];
                if layout.gap == 0 {
                    style.gap.width = length(1);
                }
            }
            Kind::Scroll { .. } => {
                style.overflow = Point {
                    x: Overflow::Hidden,
                    y: Overflow::Scroll,
                };
                style.scrollbar_width = 1.0;
            }
            // These scroll by themselves, so they may be smaller than what they hold.
            Kind::List { .. }
            | Kind::Area { .. }
            | Kind::Table { .. }
            | Kind::Menu { .. }
            | Kind::Image(_) => {
                style.overflow = Point {
                    x: Overflow::Hidden,
                    y: Overflow::Hidden,
                };
            }
            Kind::Web(web) if web.has_surface() => {
                style.overflow = Point {
                    x: Overflow::Hidden,
                    y: Overflow::Hidden,
                };
            }
            _ => {}
        }
        style.padding = TaffyRect {
            top: length(top),
            right: length(right),
            bottom: length(bottom),
            left: length(left),
        };
        if matches!(kind, Kind::Dialog { .. }) {
            let (cols, rows) = self.ui.size;
            if layout.max_width == Size::Auto {
                style.max_size.width = LengthPercentageAuto::length(f32::from(cols));
            }
            if layout.max_height == Size::Auto {
                style.max_size.height = LengthPercentageAuto::length(f32::from(rows));
            }
        }
        // A frame is at least as wide as its title.
        if framed && !props.title.is_empty() && layout.min_width == Size::Auto {
            let wanted = cells(text_width(&props.title) + 4);
            style.min_size.width =
                LengthPercentageAuto::length(wanted.min(f32::from(self.ui.size.0)));
        }
        style
    }

    /// Adds a widget and its visible children to the tree.
    fn build(&mut self, id: WidgetId, in_scroll: bool, depth: usize) -> Option<(NodeId, Floor)> {
        if depth > MAX_DEPTH {
            return None;
        }
        let ui = self.ui;
        let node = ui.node(id)?;
        let mut children = Vec::new();
        let mut floors = Vec::new();
        let scroll = matches!(node.props.kind, Kind::Scroll { .. });
        for (i, &child) in node.children.iter().enumerate() {
            let Some(c) = ui.node(child) else { continue };
            let hidden_page =
                matches!(node.props.kind, Kind::Tabs { selected, .. } if selected != i);
            if !c.props.visible || hidden_page {
                continue;
            }
            if matches!(c.props.kind, Kind::Dialog { .. }) {
                self.dialogs.push(child);
                continue;
            }
            if let Some((built, floor)) = self.build(child, scroll, depth + 1) {
                children.push(built);
                floors.push(floor);
            }
        }
        let mut style = self.style(node);
        let floor = floor(node, &style, &floors);
        // What holds something that scrolls, at any depth, may be lower than all of it: it scrolls instead
        // of pushing what follows off the screen. It keeps the rows of what does not scroll, and one of
        // what does. A picture shrinks by itself, and what grows may shrink to nothing already.
        let layout = &node.props.layout;
        // The root and dialogs are bounded by the screen whatever they hold.
        if floor.shrinks
            && node.parent.is_some()
            && !matches!(node.props.kind, Kind::Dialog { .. })
            && layout.grow <= 0.0
            && layout.height == Size::Auto
            && layout.min_height == Size::Auto
            && !matches!(node.props.kind, Kind::Image(_))
        {
            let margins = f32::from(layout.margin.top) + f32::from(layout.margin.bottom);
            style.min_size.height = LengthPercentageAuto::length(floor.rows - margins);
        }
        // What is in a scroll view keeps its height: it scrolls instead of shrinking.
        if in_scroll {
            style.flex_shrink = 0.0;
        }
        // A menu keeps its own height beside other things, unless the row says how to align.
        if matches!(node.props.kind, Kind::Menu { .. })
            && style.align_self.is_none()
            && node.parent.and_then(|p| ui.node(p)).is_some_and(|p| {
                matches!(p.props.kind, Kind::Row) && p.props.layout.align.is_none()
            })
        {
            style.align_self = Some(AlignItems::FLEX_START);
            // But not one higher than the row's.
            if node.props.layout.max_height == Size::Auto {
                style.max_size.height = LengthPercentageAuto::percent(1.0);
            }
        }
        // A page of tabs fills them.
        if let Some(parent) = node.parent.and_then(|p| ui.node(p))
            && matches!(parent.props.kind, Kind::Tabs { .. })
        {
            style.flex_grow = style.flex_grow.max(1.0);
        }
        let leaf = !matches!(
            node.props.kind,
            Kind::Column
                | Kind::Row
                | Kind::Grid { .. }
                | Kind::Panel
                | Kind::Dialog { .. }
                | Kind::Scroll { .. }
                | Kind::Tabs { .. }
        );
        let built = if leaf {
            self.tree.new_leaf_with_context(style, id)
        } else {
            self.tree.new_with_children(style, &children)
        }
        .ok()?;
        self.built.insert(id, built);
        Some((built, floor))
    }

    /// Computes the tree under `root`, given the whole screen.
    fn compute(&mut self, root: NodeId, width: f32, height: f32) {
        let ui = self.ui;
        let available = TaffySize {
            width: AvailableSpace::Definite(width),
            height: AvailableSpace::Definite(height),
        };
        // It cannot fail: every node it is given is in the tree.
        let _ =
            self.tree
                .compute_layout_with_measure(root, available, |inputs, _, context, style| {
                    let node = context.and_then(|id| ui.node(*id));
                    taffy::compute_leaf_layout(
                        inputs,
                        style,
                        |_, _| 0.0,
                        |known, available| {
                            let Some(node) = node else {
                                return TaffySize {
                                    width: 0.0,
                                    height: 0.0,
                                };
                            };
                            let width = known.width.map(|w| w as usize).or(match available.width {
                                AvailableSpace::Definite(w) => Some(w as usize),
                                AvailableSpace::MaxContent => None,
                                AvailableSpace::MinContent => match &node.props.kind {
                                    Kind::Label { text, wrap: true } => Some(longest_word(text)),
                                    _ => None,
                                },
                            });
                            let theme = ui.theme.border_style;
                            let (w, h) = natural(node, width, known.height, ui.size.1, theme);
                            TaffySize {
                                width: known.width.unwrap_or(w),
                                height: known.height.unwrap_or(h),
                            }
                        },
                    )
                });
    }
}

impl Ui {
    /// Lays the widgets out on a screen of `cols` × `rows` cells. [`Ui::draw`] and [`Ui::handle`] do it
    /// when needed; call it to know [`Ui::rect`] before the first frame.
    pub fn layout(&mut self, cols: u16, rows: u16) {
        if self.size != (cols, rows) {
            self.follow_what_is_seen();
            self.size = (cols, rows);
            self.dirty = true;
            self.reveal_focus = true;
        }
        if !self.dirty {
            return;
        }
        self.arrange();
        self.settle_focus();
        // Scrolling views move to show the focus, which needs their sizes first: all of the widget when
        // the focus moves to it, then the row in use.
        if let Some(focus) = self.focus {
            if self.reveal_focus && self.scroll_to(self.rect(focus)) {
                self.arrange();
            }
            if (self.reveal_focus || self.reveal_line) && self.scroll_to(self.current_line(focus)) {
                self.arrange();
            }
        }
        (self.reveal_focus, self.reveal_line) = (false, false);
    }

    /// Lays the widgets out again if something changed.
    pub(crate) fn update_layout(&mut self) {
        if self.dirty {
            self.layout(self.size.0, self.size.1);
        }
    }

    /// Before the screen changes size: the selected rows and cursors that can be seen have to stay so.
    fn follow_what_is_seen(&mut self) {
        for id in self.order.clone() {
            let rect = self.rect(id);
            let edge = self.edge(id);
            match self.kind_mut(id) {
                Some(Kind::List { rows, .. }) => rows.follow |= rows.shows(rect.h),
                Some(Kind::Table { rows, .. }) => rows.follow |= rows.shows(rect.h - 1),
                Some(Kind::Menu { rows, .. }) => rows.follow |= rows.shows(rect.h - 2 * edge),
                Some(Kind::Area { editor, wrap, .. }) => {
                    let width = if *wrap { (rect.w - 1).max(1) } else { 0 };
                    let (line, _) = editor.position(&editor.lines(width as usize));
                    let height = rect.h.max(0) as usize;
                    editor.follow |= (editor.scroll_y..editor.scroll_y + height).contains(&line);
                }
                // Only typing scrolls a line of input.
                Some(Kind::Input { editor, .. }) => editor.follow = true,
                _ => {}
            }
        }
    }

    fn arrange(&mut self) {
        let (cols, rows) = (f32::from(self.size.0), f32::from(self.size.1));
        let screen = Rect::new(0, 0, i32::from(self.size.0), i32::from(self.size.1));
        let full = TaffySize {
            width: Dimension::length(cols),
            height: Dimension::length(rows),
        };

        let mut builder = Builder {
            ui: self,
            tree: TaffyTree::new(),
            built: HashMap::new(),
            dialogs: Vec::new(),
        };
        let mut roots = Vec::new();
        let root = self.root();
        if self.is_visible(root)
            && let Some((node, _)) = builder.build(root, false, 0)
        {
            if let Ok(style) = builder.tree.style(node) {
                let style = Style {
                    size: full,
                    ..style.clone()
                };
                let _ = builder.tree.set_style(node, style);
            }
            builder.compute(node, cols, rows);
            roots.push(root);
        }
        // Each dialog sits in the middle of a box as large as the screen. A dialog may open another.
        let mut next = 0;
        while let Some(&dialog) = builder.dialogs.get(next) {
            next += 1;
            let Some((node, _)) = builder.build(dialog, false, 0) else {
                continue;
            };
            let holder = Style {
                display: Display::Flex,
                size: full,
                align_items: AlignItems::CENTER,
                justify_content: AlignContent::CENTER,
                ..Style::default()
            };
            if let Ok(holder) = builder.tree.new_with_children(holder, &[node]) {
                builder.compute(holder, cols, rows);
                roots.push(dialog);
            }
        }

        let Builder {
            tree,
            built,
            dialogs: _,
            ..
        } = builder;
        for slot_id in std::mem::take(&mut self.order) {
            if let Some(node) = self.node_mut(slot_id) {
                (node.rect, node.clip) = (Rect::default(), Rect::default());
            }
        }
        self.stack_dialogs(&mut roots, root);
        for id in roots {
            // A dialog is placed inside its holder.
            let offset = if id == root {
                (0, 0)
            } else {
                built
                    .get(&id)
                    .and_then(|&n| tree.layout(n).ok())
                    .map_or((0, 0), |l| (whole(l.location.x), whole(l.location.y)))
            };
            self.place(id, &tree, &built, offset, screen);
        }
        self.modal = self
            .order
            .iter()
            .copied()
            .rfind(|&id| matches!(self.kind(id), Some(Kind::Dialog { .. })));
        self.dirty = false;
    }

    /// Orders the dialogs of `roots` as they were opened, each over the one that contains it.
    fn stack_dialogs(&mut self, roots: &mut [WidgetId], root: WidgetId) {
        for &id in roots.iter() {
            if id != root && !self.stack.contains(&id) {
                self.stack.push(id);
            }
        }
        let key = |id: WidgetId| {
            let (mut top, mut depth, mut at) = (0, 0, Some(id));
            while let Some(id) = at {
                if let Some(position) = self.stack.iter().position(|&d| d == id) {
                    top = top.max(position + 1);
                    depth += 1;
                }
                at = self.parent(id);
            }
            (top, depth)
        };
        roots.sort_by_key(|&id| if id == root { (0, 0) } else { key(id) });
    }

    /// Gives a widget and what is in it their places on screen, at `origin`.
    fn place(
        &mut self,
        id: WidgetId,
        tree: &TaffyTree<WidgetId>,
        built: &HashMap<WidgetId, NodeId>,
        origin: (i32, i32),
        clip: Rect,
    ) {
        let Some(&taffy_node) = built.get(&id) else {
            return;
        };
        let Ok(layout) = tree.layout(taffy_node) else {
            return;
        };
        let rect = Rect::new(
            origin.0,
            origin.1,
            whole(layout.size.width),
            whole(layout.size.height),
        );
        let border = i32::from(layout.border.top > 0.0);
        let padding_bottom = layout.padding.bottom as i32;
        let children = self.children(id);
        // How far down the contents reach, before scrolling.
        let bottom = children
            .iter()
            .filter_map(|&c| self.reach(c, tree, built))
            .max();

        let mut inner = clip.intersect(rect);
        let mut scrolled = 0;
        if let Some(node) = self.node_mut(id) {
            node.rect = rect;
            node.clip = clip;
        }
        let view = self.scroll_area(id);
        let scroll_view = matches!(self.kind(id), Some(Kind::Scroll { .. }));
        if let (Some(view), Some(node)) = (view, self.node_mut(id))
            && let Kind::Scroll { offset, content } | Kind::Dialog { offset, content } =
                &mut node.props.kind
        {
            *content = bottom.map_or(0, |b| b + padding_bottom - (view.y - rect.y));
            *offset = (*offset).clamp(0, (*content - view.h).max(0));
            scrolled = *offset;
            // The last column is the scroll bar's: a dialog has it in its border, if it has one.
            let bar = if scroll_view {
                1
            } else {
                i32::from(border == 0 && *content > view.h)
            };
            inner = clip.intersect(Rect::new(
                view.x + border,
                view.y,
                view.w - 2 * border - bar,
                view.h,
            ));
        } else if matches!(self.kind(id), Some(Kind::Panel)) {
            inner = clip.intersect(Rect::new(
                rect.x + border,
                rect.y + border,
                rect.w - 2 * border,
                rect.h - 2 * border,
            ));
        }
        self.fit_contents(id);
        self.order.push(id);
        for child in children {
            if matches!(self.kind(child), Some(Kind::Dialog { .. })) {
                continue;
            }
            let Some(l) = built.get(&child).and_then(|&n| tree.layout(n).ok()) else {
                continue;
            };
            let origin = (
                (rect.x + whole(l.location.x)).clamp(-(FAR as i32), FAR as i32),
                (rect.y + whole(l.location.y) - scrolled).clamp(-(FAR as i32), FAR as i32),
            );
            self.place(child, tree, built, origin, inner);
        }
    }

    /// The lowest row, from the top of its parent, that a child and what overflows it reach.
    fn reach(
        &self,
        id: WidgetId,
        tree: &TaffyTree<WidgetId>,
        built: &HashMap<WidgetId, NodeId>,
    ) -> Option<i32> {
        if matches!(self.kind(id), Some(Kind::Dialog { .. })) {
            return None;
        }
        let layout = tree.layout(*built.get(&id)?).ok()?;
        let top = whole(layout.location.y);
        let mut bottom = whole(layout.location.y + layout.size.height + layout.margin.bottom);
        // A box that shrank does not clip what is in it.
        if matches!(
            self.kind(id),
            Some(Kind::Column | Kind::Row | Kind::Grid { .. } | Kind::Tabs { .. })
        ) {
            let inside = self.node(id).into_iter().flat_map(|n| &n.children);
            if let Some(deepest) = inside.filter_map(|&c| self.reach(c, tree, built)).max() {
                bottom = bottom.max(top.saturating_add(deepest));
            }
        }
        Some(bottom)
    }

    /// The cells that the border of a widget takes on each side: 1 or 0.
    pub(crate) fn edge(&self, id: WidgetId) -> i32 {
        self.node(id).map_or(0, |n| {
            i32::from(n.border(self.theme.border_style) != Border::None)
        })
    }

    /// The part of a scroll view or dialog that its contents scroll in.
    pub(crate) fn scroll_area(&self, id: WidgetId) -> Option<Rect> {
        let node = self.node(id)?;
        let rect = node.rect;
        match node.props.kind {
            Kind::Scroll { .. } => Some(rect),
            Kind::Dialog { .. } => {
                let border = node.border(self.theme.border_style) != Border::None;
                let top = i32::from(border || !node.props.title.is_empty());
                let height = rect.h - top - i32::from(border);
                Some(Rect::new(rect.x, rect.y + top, rect.w, height))
            }
            _ => None,
        }
    }

    /// Keeps the scrolling and selection of a widget inside its new size.
    pub(crate) fn fit_contents(&mut self, id: WidgetId) {
        let theme_border = self.theme.border_style;
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let (width, height) = (node.rect.w.max(0) as usize, node.rect.h.max(0) as usize);
        let border = usize::from(node.border(theme_border) != Border::None);
        match &mut node.props.kind {
            Kind::Input { editor, .. } => {
                if editor.follow {
                    editor.reveal(width, 1, 0);
                }
                let end = text_width(editor.text()) + 1;
                editor.scroll_x = editor.scroll_x.min(end.saturating_sub(width));
            }
            Kind::Area { editor, wrap, .. } => {
                if editor.follow && width > 0 {
                    let text = width.saturating_sub(1).max(1);
                    editor.reveal(text, height, if *wrap { text } else { 0 });
                }
            }
            Kind::List { items, rows } => rows.fit(items.len(), height),
            Kind::Menu { items, rows } => rows.fit(items.len(), height.saturating_sub(2 * border)),
            Kind::Table { cells, rows, .. } => rows.fit(cells.len(), height.saturating_sub(1)),
            _ => {}
        }
    }

    /// The row of the focused widget that the user is working on: the selected one or the cursor's.
    /// For a widget without such a row, all of it.
    fn current_line(&self, id: WidgetId) -> Rect {
        let rect = self.rect(id);
        let line = match self.kind(id) {
            Some(Kind::List { rows, .. }) => rows.selected.map(|s| s as i64 - rows.offset as i64),
            Some(Kind::Table { rows, .. }) => {
                rows.selected.map(|s| s as i64 - rows.offset as i64 + 1)
            }
            Some(Kind::Menu { rows, .. }) => rows
                .selected
                .map(|s| s as i64 - rows.offset as i64 + i64::from(self.edge(id))),
            Some(Kind::Area { editor, wrap, .. }) => {
                let width = if *wrap { (rect.w - 1).max(1) } else { 0 };
                let (line, _) = editor.position(&editor.lines(width as usize));
                Some(line as i64 - editor.scroll_y as i64)
            }
            _ => None,
        };
        match line {
            Some(line) if line >= 0 && line < i64::from(rect.h) => {
                Rect::new(rect.x, rect.y + line as i32, rect.w, 1)
            }
            _ => rect,
        }
    }

    /// Moves the scroll views and dialogs around the focus so that `target`, a part of it, can be seen.
    /// Returns `true` if one moved.
    fn scroll_to(&mut self, mut target: Rect) -> bool {
        let Some(focus) = self.focus else {
            return false;
        };
        let mut moved = false;
        let mut at = self.parent(focus);
        while let Some(id) = at {
            if let Some(view) = self.scroll_area(id)
                && let Some(Kind::Scroll { offset, content } | Kind::Dialog { offset, content }) =
                    self.kind_mut(id)
            {
                let mut shift = 0;
                if target.y < view.y {
                    shift = target.y - view.y;
                } else if target.bottom() > view.bottom() {
                    shift = (target.bottom() - view.bottom()).min(target.y - view.y);
                }
                let next = (*offset + shift).clamp(0, (*content - view.h).max(0));
                if next != *offset {
                    target.y -= next - *offset;
                    *offset = next;
                    moved = true;
                }
            }
            at = self.parent(id);
        }
        moved
    }
}
