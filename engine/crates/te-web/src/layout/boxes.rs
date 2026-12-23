//! From the styled document to a tree of boxes: blocks, tables, and runs of inline content.

use url::Url;

use super::{CELL_WIDTH, Look, Target};
use crate::address;
use crate::css::{Align, Display, Float, Len, ListStyle, Transform, WhiteSpace};
use crate::dom::{Data, Dom, NodeId, ROOT};
use crate::limits::Limits;
use crate::style::{Rgb, Style, Styles, dimension};

pub(super) type BoxId = u32;

#[derive(Debug)]
pub(super) enum Item {
    Text {
        text: String,
        look: Look,
        target: Option<u32>,
        space: WhiteSpace,
    },
    /// Text that is not broken, such as a form control.
    Atom {
        text: String,
        look: Look,
        target: Option<u32>,
    },
    /// Empty room on a line, from a spacer image or the margin of an inline element.
    Gap(u32),
    Break,
    Anchor(String),
}

#[derive(Debug)]
pub(super) struct Cell {
    pub(super) content: BoxId,
    pub(super) colspan: u32,
    pub(super) rowspan: u32,
}

#[derive(Debug)]
pub(super) struct Row {
    pub(super) cells: Vec<Cell>,
    pub(super) background: Option<Rgb>,
}

#[derive(Debug)]
pub(super) enum Content {
    Blocks(Vec<BoxId>),
    Inline(Vec<Item>),
    Table(Vec<Row>),
}

#[derive(Debug)]
pub(super) struct Block {
    /// `None` for a box around loose inline content.
    pub(super) node: Option<NodeId>,
    /// Top, right, bottom, left.
    pub(super) margin: [Len; 4],
    pub(super) padding: [Len; 4],
    pub(super) border: [bool; 4],
    pub(super) width: Len,
    pub(super) min_width: Len,
    pub(super) max_width: Len,
    pub(super) background: Option<Rgb>,
    /// Color of the lines around it.
    pub(super) color: Rgb,
    pub(super) align: Align,
    pub(super) indent: u32,
    /// Narrower than its place, it goes in the middle.
    pub(super) centered: bool,
    /// The bullet or number of a list item.
    pub(super) marker: Option<(String, Look)>,
    /// Names by which a link may point here.
    pub(super) anchors: Vec<String>,
    pub(super) content: Content,
}

impl Block {
    fn anonymous(style: &Style, content: Content) -> Block {
        Block {
            node: None,
            margin: [Len::Px(0.0); 4],
            padding: [Len::Px(0.0); 4],
            border: [false; 4],
            width: Len::Auto,
            min_width: Len::Auto,
            max_width: Len::Auto,
            background: None,
            color: style.color,
            align: style.align,
            indent: 0,
            centered: false,
            marker: None,
            anchors: Vec::new(),
            content,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Tree {
    pub(super) boxes: Vec<Block>,
    pub(super) root: BoxId,
    pub(super) targets: Vec<Target>,
    pub(super) canvas: Option<Rgb>,
}

impl Tree {
    /// Whether a box shows nothing.
    pub(super) fn blank(&self, id: BoxId) -> bool {
        match &self.boxes[id as usize].content {
            Content::Inline(items) => items
                .iter()
                .all(|i| matches!(i, Item::Gap(_) | Item::Anchor(_) | Item::Break)),
            Content::Blocks(children) => children.iter().all(|&c| self.blank(c)),
            Content::Table(rows) => rows
                .iter()
                .flat_map(|r| &r.cells)
                .all(|c| self.blank(c.content)),
        }
    }
}

/// The children of a block being collected.
#[derive(Default)]
struct Flow {
    blocks: Vec<BoxId>,
    inline: Vec<Item>,
    /// Anchors waiting for something to carry them.
    anchors: Vec<String>,
}

/// What elements inherit on their way down besides style.
#[derive(Clone, Copy)]
struct Context<'a> {
    /// The style of the parent element.
    style: &'a Style,
    target: Option<u32>,
    /// The background of the inline elements around.
    inline_bg: Option<Rgb>,
}

struct Builder<'a> {
    dom: &'a Dom,
    styles: &'a Styles,
    base: &'a Url,
    limits: &'a Limits,
    tree: Tree,
}

pub(super) fn build(dom: &Dom, styles: &Styles, base: &Url, limits: &Limits) -> Tree {
    let mut builder = Builder {
        dom,
        styles,
        base,
        limits,
        tree: Tree::default(),
    };
    let default = Style::default();
    let root = dom.children(ROOT).find(|&c| dom.element(c).is_some());
    let body = root.and_then(|r| dom.children(r).find(|&c| dom.tag(c) == "body"));
    // The background of the page, or of its body, covers the whole screen.
    builder.tree.canvas = root
        .and_then(|r| styles.of(r)?.background)
        .or_else(|| body.and_then(|b| styles.of(b)?.background));
    let mut flow = Flow::default();
    let context = Context {
        style: &default,
        target: None,
        inline_bg: None,
    };
    if let Some(root) = root {
        builder.visit(root, context, &mut flow);
    }
    let block = builder.finish(
        Block::anonymous(&default, Content::Blocks(Vec::new())),
        flow,
        &default,
    );
    builder.tree.root = builder.push(block);
    builder.tree
}

fn transform(text: &str, how: Transform) -> String {
    match how {
        Transform::None => text.to_string(),
        Transform::Upper => text.to_uppercase(),
        Transform::Lower => text.to_lowercase(),
        Transform::Capitalize => {
            let mut start = true;
            text.chars()
                .flat_map(|c| {
                    let up = start && c.is_alphabetic();
                    start = c.is_whitespace() || (start && !c.is_alphanumeric());
                    let upper = up.then(|| c.to_uppercase());
                    let same = (!up).then_some(c);
                    upper.into_iter().flatten().chain(same)
                })
                .collect()
        }
    }
}

fn look(style: &Style, bg: Option<Rgb>) -> Look {
    Look {
        fg: style.color,
        bg,
        bold: style.bold,
        italic: style.italic,
        underline: style.underline,
    }
}

/// Columns of the margin or padding at the side of an inline element.
fn inline_gap(margin: Len, padding: Len) -> u32 {
    let px = |len| match len {
        Len::Px(v) => v,
        _ => 0.0,
    };
    ((px(margin) + px(padding)) / CELL_WIDTH)
        .round()
        .clamp(0.0, 4.0) as u32
}

fn roman(mut n: u32) -> String {
    const NUMERALS: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (value, text) in NUMERALS {
        while n >= value {
            out.push_str(text);
            n -= value;
        }
    }
    out
}

fn letters(mut n: u32) -> String {
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}

/// The marker of item number `n` of a list.
fn marker(style: ListStyle, n: i64) -> Option<String> {
    let counted = u32::try_from(n).ok().filter(|&n| (1..4000).contains(&n));
    let number = |text: Option<String>| format!("{}. ", text.unwrap_or_else(|| n.to_string()));
    Some(match style {
        ListStyle::None => return None,
        ListStyle::Disc => "• ".into(),
        ListStyle::Circle => "◦ ".into(),
        ListStyle::Square => "▪ ".into(),
        ListStyle::Decimal => number(None),
        ListStyle::LowerAlpha => number(counted.map(letters)),
        ListStyle::UpperAlpha => number(counted.map(|n| letters(n).to_uppercase())),
        ListStyle::LowerRoman => number(counted.map(roman)),
        ListStyle::UpperRoman => number(counted.map(|n| roman(n).to_uppercase())),
    })
}

/// Whether an element is laid out as a box of its own.
fn is_block(style: &Style) -> bool {
    style.float != Float::None
        || matches!(
            style.display,
            Display::Block
                | Display::ListItem
                | Display::Table
                | Display::Flex
                | Display::Grid
                | Display::RowGroup
                | Display::HeaderGroup
                | Display::FooterGroup
                | Display::Row
                | Display::Cell
                | Display::Caption
        )
}

fn number(dom: &Dom, node: NodeId, name: &str) -> Option<i64> {
    dom.attr(node, name)?.trim().parse().ok()
}

impl<'a> Builder<'a> {
    fn push(&mut self, block: Block) -> BoxId {
        self.tree.boxes.push(block);
        (self.tree.boxes.len() - 1) as BoxId
    }

    /// Closes the run of inline content collected so far into a box of its own.
    fn flush(&mut self, flow: &mut Flow, style: &Style) {
        let items = std::mem::take(&mut flow.inline);
        let visible = items.iter().any(|item| match item {
            Item::Text { text, space, .. } => {
                matches!(space, WhiteSpace::Pre | WhiteSpace::PreWrap)
                    || text.contains(|c: char| !c.is_ascii_whitespace())
            }
            Item::Atom { .. } | Item::Break => true,
            Item::Gap(_) | Item::Anchor(_) => false,
        });
        if visible {
            let mut block = Block::anonymous(style, Content::Inline(items));
            block.anchors = std::mem::take(&mut flow.anchors);
            let id = self.push(block);
            flow.blocks.push(id);
        } else {
            flow.anchors
                .extend(items.into_iter().filter_map(|i| match i {
                    Item::Anchor(name) => Some(name),
                    _ => None,
                }));
        }
    }

    /// Gives `block` the content collected in `flow`.
    fn finish(&mut self, mut block: Block, mut flow: Flow, style: &Style) -> Block {
        if flow.blocks.is_empty() {
            block.anchors.append(&mut flow.anchors);
            block.content = Content::Inline(flow.inline);
        } else {
            self.flush(&mut flow, style);
            block.anchors.append(&mut flow.anchors);
            block.content = Content::Blocks(flow.blocks);
        }
        block
    }

    fn text(&self, text: &str, context: Context, flow: &mut Flow) {
        let style = context.style;
        if !style.visible || !style.sized {
            return;
        }
        flow.inline.push(Item::Text {
            text: transform(text, style.transform),
            look: look(style, context.inline_bg),
            target: context.target,
            space: style.white_space,
        });
    }

    fn atom(
        &self,
        text: String,
        style: &Style,
        context: Context,
        target: Option<u32>,
        flow: &mut Flow,
    ) {
        if style.visible {
            flow.inline.push(Item::Atom {
                text,
                look: look(style, context.inline_bg.or(style.background)),
                target,
            });
        }
    }

    fn children(&mut self, node: NodeId, context: Context, flow: &mut Flow) {
        let dom = self.dom;
        if let Some(before) = self.styles.before(node) {
            self.generated(before, context, flow);
        }
        for child in dom.children(node) {
            self.visit(child, context, flow);
        }
        if let Some(after) = self.styles.after(node) {
            self.generated(after, context, flow);
        }
    }

    /// The box of a `::before` or `::after`.
    fn generated(&mut self, style: &Style, context: Context, flow: &mut Flow) {
        let Some(content) = &style.content else {
            return;
        };
        if content.is_empty() {
            return;
        }
        let inner = Context {
            style,
            inline_bg: style.background.or(context.inline_bg),
            ..context
        };
        if is_block(style) {
            self.flush(flow, context.style);
            let mut own = Flow::default();
            self.text(content, inner, &mut own);
            let block = self.styled_block(None, style, context);
            let block = self.finish(block, own, style);
            let id = self.push(block);
            flow.blocks.push(id);
        } else {
            self.text(content, inner, flow);
        }
    }

    fn visit(&mut self, node: NodeId, context: Context, flow: &mut Flow) {
        let dom = self.dom;
        let element = match &dom.node(node).data {
            Data::Text(text) => return self.text(text, context, flow),
            Data::Element(element) => element,
            _ => return,
        };
        let styles = self.styles;
        let Some(style) = styles.of(node) else {
            return;
        };
        if style.hidden() {
            return;
        }
        let name = if element.html { &*element.name } else { "" };
        let mut context = context;
        let anchor = element
            .attr("id")
            .or_else(|| (name == "a").then(|| element.attr("name")).flatten())
            .filter(|a| !a.is_empty() && a.len() < 512);
        if name == "a"
            && let Some(href) = element.attr("href")
            && let Some(url) = address::resolve(self.base, href)
            // Scripts are never run.
            && url.scheme() != "javascript"
        {
            self.tree.targets.push(Target::Link(url));
            context.target = Some(self.tree.targets.len() as u32 - 1);
        }
        let block = is_block(style);
        // The inline content before a block ends here, without the block's anchor.
        if block {
            self.flush(flow, context.style);
        }
        if let Some(anchor) = anchor {
            if block {
                flow.anchors.push(anchor.to_string());
            } else {
                flow.inline.push(Item::Anchor(anchor.to_string()));
            }
        }

        match name {
            "br" => {
                flow.inline.push(Item::Break);
                return;
            }
            "img" => return self.image(node, style, context, flow),
            "input" | "select" | "textarea" | "button" => {
                if block {
                    self.flush(flow, context.style);
                }
                self.control(node, style, context, flow);
                if block {
                    self.flush(flow, context.style);
                }
                return;
            }
            "iframe" => {
                // Frames are offered as links.
                if let Some(url) = element
                    .attr("src")
                    .and_then(|src| address::resolve(self.base, src))
                    .filter(|u| matches!(u.scheme(), "http" | "https" | "file"))
                {
                    self.tree.targets.push(Target::Link(url));
                    let target = Some(self.tree.targets.len() as u32 - 1);
                    self.atom("[frame]".into(), style, context, target, flow);
                }
                return;
            }
            _ => {}
        }

        let inner = Context { style, ..context };
        if block {
            let mut block = self.styled_block(Some(node), style, context);
            block.anchors = std::mem::take(&mut flow.anchors);
            let inner = Context {
                inline_bg: None,
                ..inner
            };
            let table = matches!(style.display, Display::Table);
            if table {
                block.content = Content::Table(self.rows(node, inner));
                self.captions(node, inner, flow, false);
            } else {
                if style.display == Display::ListItem {
                    block.marker = self.list_marker(node, style);
                }
                if name == "hr" {
                    block.border = [true, false, false, false];
                }
                let mut own = Flow::default();
                if name == "details" && element.attr("open").is_none() {
                    // Closed: only its summary.
                    if let Some(summary) = dom.children(node).find(|&c| dom.tag(c) == "summary") {
                        self.visit(summary, inner, &mut own);
                    }
                } else {
                    self.children(node, inner, &mut own);
                }
                block = self.finish(block, own, style);
            }
            let id = self.push(block);
            flow.blocks.push(id);
            if table {
                self.captions(node, inner, flow, true);
            }
            return;
        }

        if style.display == Display::InlineTable {
            // Kept in the flow of its place, as a block.
            self.flush(flow, context.style);
            let mut block = self.styled_block(Some(node), style, context);
            block.content = Content::Table(self.rows(node, inner));
            let id = self.push(block);
            flow.blocks.push(id);
            return;
        }

        let inner = Context {
            inline_bg: style.background.or(context.inline_bg),
            ..inner
        };
        let contents = style.display == Display::Contents;
        let left = if contents {
            0
        } else {
            inline_gap(style.margin[3], style.padding[3])
        };
        if left > 0 {
            flow.inline.push(Item::Gap(left));
        }
        self.children(node, inner, flow);
        let right = if contents {
            0
        } else {
            inline_gap(style.margin[1], style.padding[1])
        };
        if right > 0 {
            flow.inline.push(Item::Gap(right));
        }
    }

    /// An empty box with the style of an element.
    fn styled_block(&self, node: Option<NodeId>, style: &Style, context: Context) -> Block {
        let canvas = node.is_some_and(|n| matches!(self.dom.tag(n), "html" | "body"));
        Block {
            node,
            margin: style.margin,
            padding: style.padding,
            border: style.border,
            width: style.width,
            min_width: style.min_width,
            max_width: style.max_width,
            // The page background already covers these.
            background: style
                .background
                .filter(|&b| !canvas || Some(b) != self.tree.canvas),
            color: style.color,
            align: style.align,
            indent: (style.text_indent / CELL_WIDTH).round().clamp(0.0, 16.0) as u32,
            centered: context.style.center_blocks,
            ..Block::anonymous(style, Content::Blocks(Vec::new()))
        }
    }

    fn list_marker(&self, node: NodeId, style: &Style) -> Option<(String, Look)> {
        let dom = self.dom;
        let parent = dom.node(node).parent?;
        let items = || dom.children(parent).filter(|&c| dom.tag(c) == "li");
        let reversed = dom.attr(parent, "reversed").is_some();
        let step = if reversed { -1 } else { 1 };
        let mut n = number(dom, parent, "start")
            .unwrap_or_else(|| if reversed { items().count() as i64 } else { 1 });
        // Only numbered lists need counting, which is bounded.
        if !matches!(
            style.list_style,
            ListStyle::Disc | ListStyle::Circle | ListStyle::Square | ListStyle::None
        ) {
            for item in items().take(100_000) {
                n = number(dom, item, "value").unwrap_or(n);
                if item == node {
                    break;
                }
                n = n.saturating_add(step);
            }
        }
        Some((marker(style.list_style, n)?, look(style, None)))
    }

    fn image(&mut self, node: NodeId, style: &Style, context: Context, flow: &mut Flow) {
        let dom = self.dom;
        let size = |name: &str, css: Len| match css {
            Len::Px(v) => Some(v),
            _ => match dom.attr(node, name).and_then(dimension) {
                Some(Len::Px(v)) => Some(v),
                _ => None,
            },
        };
        let width = size("width", style.width);
        let height = size("height", style.height);
        // Spacers, used to indent and to separate.
        if height.is_some_and(|h| h <= 2.0) || width.is_some_and(|w| w <= 2.0) {
            let cells = (width.unwrap_or(0.0) / CELL_WIDTH)
                .round()
                .clamp(0.0, 100.0) as u32;
            if cells > 0 {
                flow.inline.push(Item::Gap(cells));
            }
            return;
        }
        let alt = dom.attr(node, "alt").map(str::trim);
        let label = match alt {
            Some(alt) if !alt.is_empty() => {
                let short: String = alt.chars().take(200).collect();
                format!("[{short}]")
            }
            // A picture that is the whole of a link must still show; a small icon takes little room.
            _ if context.target.is_some() && width.is_some_and(|w| w <= 32.0) => "▫".to_string(),
            _ if context.target.is_some() => "[image]".to_string(),
            None if width.is_some_and(|w| w >= 100.0) => "[image]".to_string(),
            _ => return,
        };
        let inner = Context {
            style,
            inline_bg: style.background.or(context.inline_bg),
            ..context
        };
        self.text(&label, inner, flow);
    }

    /// A form control, drawn as it starts.
    fn control(&mut self, node: NodeId, style: &Style, context: Context, flow: &mut Flow) {
        let dom = self.dom;
        let attr = |name: &str| dom.attr(node, name);
        let cut = |text: &str| -> String {
            text.chars()
                .map(|c| if c.is_ascii_whitespace() { ' ' } else { c })
                .take(60)
                .collect()
        };
        let field = |value: &str, width: usize| {
            let shown = te_ui::text::truncate(&cut(value), width);
            let room = width.saturating_sub(te_ui::text::text_width(&shown));
            format!("[{shown}{}]", "_".repeat(room))
        };
        let kind = attr("type").unwrap_or("").to_ascii_lowercase();
        let text = match dom.tag(node) {
            "textarea" => {
                let columns = number(dom, node, "cols").unwrap_or(30).clamp(4, 60) as usize;
                field(&dom.text(node, 200), columns)
            }
            "select" => {
                let options = || dom.descendants(node).filter(|&n| dom.tag(n) == "option");
                let chosen = options()
                    .find(|&n| dom.attr(n, "selected").is_some())
                    .or_else(|| options().next());
                let label = chosen.map_or_else(String::new, |n| dom.text(n, 200));
                format!("[{} ▾]", cut(label.trim()))
            }
            "button" => {
                let mut label = dom.text(node, 200);
                if label.trim().is_empty() {
                    label = attr("aria-label")
                        .or_else(|| attr("title"))
                        .or_else(|| {
                            dom.descendants(node)
                                .find(|&n| dom.tag(n) == "img")
                                .and_then(|n| dom.attr(n, "alt"))
                        })
                        .unwrap_or("button")
                        .to_string();
                }
                let words: Vec<&str> = label.split_ascii_whitespace().collect();
                format!("[ {} ]", cut(&words.join(" ")))
            }
            _ => match kind.as_str() {
                "hidden" => return,
                "checkbox" => if attr("checked").is_some() {
                    "[x]"
                } else {
                    "[ ]"
                }
                .to_string(),
                "radio" => if attr("checked").is_some() {
                    "(•)"
                } else {
                    "( )"
                }
                .to_string(),
                "submit" | "button" | "reset" => {
                    let fallback = match kind.as_str() {
                        "reset" => "Reset",
                        "button" => "button",
                        _ => "Submit",
                    };
                    // Icon fonts leave labels of characters no terminal has.
                    let value = attr("value").filter(|v| {
                        v.chars()
                            .any(|c| !c.is_whitespace() && !matches!(c, '\u{e000}'..='\u{f8ff}'))
                    });
                    format!("[ {} ]", cut(value.unwrap_or(fallback)))
                }
                "image" => format!("[ {} ]", cut(attr("alt").unwrap_or("Submit"))),
                "file" => "[file: not supported]".to_string(),
                _ => {
                    let width = number(dom, node, "size").unwrap_or(20).clamp(1, 40) as usize;
                    let value = attr("value").unwrap_or("");
                    if value.is_empty() {
                        field(attr("placeholder").unwrap_or(""), width)
                    } else if kind == "password" {
                        field(&"•".repeat(value.chars().take(width).count()), width)
                    } else {
                        field(value, width)
                    }
                }
            },
        };
        self.tree.targets.push(Target::Control);
        let target = Some(self.tree.targets.len() as u32 - 1);
        self.atom(text, style, context, target, flow);
    }

    /// The captions of a table that go above it, or below it.
    fn captions(&mut self, table: NodeId, context: Context, flow: &mut Flow, below: bool) {
        let dom = self.dom;
        for child in dom.children(table) {
            if self
                .styles
                .of(child)
                .is_some_and(|s| s.display == Display::Caption && s.caption_bottom == below)
            {
                self.visit(child, context, flow);
            }
        }
    }

    /// The rows of a table: headers first, footers last.
    fn rows(&mut self, table: NodeId, context: Context) -> Vec<Row> {
        let mut head = Vec::new();
        let mut body = Vec::new();
        let mut foot = Vec::new();
        let mut cells = self.limits.table_cells;
        let mut loose = Vec::new();
        let dom = self.dom;
        for child in dom.children(table) {
            let display = self.styles.of(child).map(|s| s.display);
            let group = match display {
                Some(Display::Caption | Display::Column | Display::None) => continue,
                Some(Display::HeaderGroup) => &mut head,
                Some(Display::FooterGroup) => &mut foot,
                Some(Display::RowGroup) => &mut body,
                Some(Display::Row) => {
                    self.loose_row(&mut loose, context, &mut body, &mut cells);
                    let row = self.row(child, context, &mut cells);
                    body.push(row);
                    continue;
                }
                _ => {
                    // Text between rows that is only space does not make a cell.
                    let blank =
                        matches!(&dom.node(child).data, Data::Text(t) if t.trim().is_empty());
                    if !blank {
                        loose.push(child);
                    }
                    continue;
                }
            };
            let Some(style) = self.styles.of(child) else {
                continue;
            };
            if style.hidden() {
                continue;
            }
            let inner = Context { style, ..context };
            let mut inside = Vec::new();
            for row in dom.children(child) {
                if self
                    .styles
                    .of(row)
                    .is_some_and(|s| s.display == Display::Row)
                {
                    self.loose_row(&mut inside, inner, group, &mut cells);
                    let row = self.row(row, inner, &mut cells);
                    group.push(row);
                } else if !matches!(&dom.node(row).data, Data::Text(t) if t.trim().is_empty()) {
                    inside.push(row);
                }
            }
            self.loose_row(&mut inside, inner, group, &mut cells);
        }
        self.loose_row(&mut loose, context, &mut body, &mut cells);
        head.append(&mut body);
        head.append(&mut foot);
        head.retain(|r| !r.cells.is_empty());
        head
    }

    /// Makes a row of the children of a table that are not in one.
    fn loose_row(
        &mut self,
        nodes: &mut Vec<NodeId>,
        context: Context,
        rows: &mut Vec<Row>,
        left: &mut usize,
    ) {
        if nodes.is_empty() {
            return;
        }
        let row = self.cells(&std::mem::take(nodes), context, left);
        rows.push(Row {
            cells: row,
            background: None,
        });
    }

    fn row(&mut self, node: NodeId, context: Context, left: &mut usize) -> Row {
        let dom = self.dom;
        let styles = self.styles;
        let none = Row {
            cells: Vec::new(),
            background: None,
        };
        let Some(style) = styles.of(node) else {
            return none;
        };
        if style.hidden() {
            return none;
        }
        let nodes: Vec<NodeId> = dom.children(node).collect();
        let inner = Context { style, ..context };
        Row {
            cells: self.cells(&nodes, inner, left),
            background: style.background,
        }
    }

    fn cells(&mut self, nodes: &[NodeId], context: Context, left: &mut usize) -> Vec<Cell> {
        let dom = self.dom;
        let styles = self.styles;
        let mut cells = Vec::new();
        let mut loose = Flow::default();
        // Attributes of the table that reach its cells.
        for &node in nodes {
            if *left == 0 {
                break;
            }
            let style = styles.of(node).filter(|s| s.display == Display::Cell);
            let Some(style) = style else {
                self.visit(node, context, &mut loose);
                continue;
            };
            self.anonymous_cell(&mut loose, context, &mut cells, left);
            if style.hidden() || *left == 0 {
                continue;
            }
            *left -= 1;
            let mut block = self.styled_block(Some(node), style, context);
            block.margin = [Len::Px(0.0); 4];
            block.border = [false; 4];
            block.centered = false;
            // `cellpadding` says the padding of the cells.
            if let Some(padding) = dom
                .closest(node, "table")
                .and_then(|t| dom.attr(t, "cellpadding"))
                .and_then(dimension)
            {
                block.padding = [padding; 4];
            }
            if let Some(id) = dom.attr(node, "id") {
                block.anchors.push(id.to_string());
            }
            let mut own = Flow::default();
            let inner = Context { style, ..context };
            self.children(node, inner, &mut own);
            let block = self.finish(block, own, style);
            let span =
                |name: &str, most: i64| number(dom, node, name).unwrap_or(1).clamp(1, most) as u32;
            cells.push(Cell {
                content: self.push(block),
                colspan: span("colspan", 100),
                rowspan: span("rowspan", 1000),
            });
        }
        self.anonymous_cell(&mut loose, context, &mut cells, left);
        cells
    }

    fn anonymous_cell(
        &mut self,
        flow: &mut Flow,
        context: Context,
        cells: &mut Vec<Cell>,
        left: &mut usize,
    ) {
        let flow = std::mem::take(flow);
        let empty = flow.blocks.is_empty()
            && flow.inline.iter().all(|i| match i {
                Item::Text { text, .. } => text.trim().is_empty(),
                Item::Gap(_) | Item::Anchor(_) => true,
                _ => false,
            });
        if empty || *left == 0 {
            return;
        }
        *left -= 1;
        let block = Block::anonymous(context.style, Content::Blocks(Vec::new()));
        let block = self.finish(block, flow, context.style);
        cells.push(Cell {
            content: self.push(block),
            colspan: 1,
            rowspan: 1,
        });
    }
}
