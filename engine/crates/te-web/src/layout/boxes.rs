//! From the styled document to a tree of boxes: blocks, tables, and runs of inline content.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use url::Url;

use super::{CELL_WIDTH, Look, Options, Target};
use crate::address;
use crate::css::{Align, Display, Float, Justify, Len, ListStyle, Tracks, Transform, WhiteSpace};
use crate::dom::{Data, Dom, NodeId, ROOT};
use crate::forms::{ControlKind, State};
use crate::limits::Limits;
use crate::style::{Rgb, Style, Styles, dimension};

/// A menu with more links than this is folded into one line.
const MENU_LINKS: usize = 8;
/// The color of the line a folded menu is reduced to.
const MENU_COLOR: Rgb = (6, 69, 173);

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
    /// Columns that the words standing for a picture would like, as the picture would have: a box is
    /// not narrowed to them for want of it.
    Room(u32),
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

/// A picture that takes lines of its own.
#[derive(Debug)]
pub(super) struct Image {
    pub(super) url: Url,
    /// The width the page asks for.
    pub(super) width: Len,
    /// The height the page asks for, in pixels.
    pub(super) height: Option<f32>,
    /// The size of the picture itself, once it arrived.
    pub(super) natural: Option<(u32, u32)>,
    pub(super) alt: String,
    pub(super) target: Option<u32>,
    pub(super) look: Look,
}

/// A container of items placed side by side.
#[derive(Debug)]
pub(super) struct Flex {
    pub(super) items: Vec<BoxId>,
    pub(super) wrap: bool,
    pub(super) justify: Justify,
    pub(super) gap: Len,
}

#[derive(Debug)]
pub(super) struct Grid {
    pub(super) items: Vec<BoxId>,
    pub(super) tracks: Arc<Tracks>,
    pub(super) gap: Len,
}

#[derive(Debug)]
pub(super) enum Content {
    Blocks(Vec<BoxId>),
    Inline(Vec<Item>),
    Table(Vec<Row>),
    Image(Box<Image>),
    Flex(Flex),
    Grid(Grid),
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
    pub(super) float: Float,
    pub(super) clear: (bool, bool),
    /// How it grows as an item of a flex line, and the width it starts from.
    pub(super) grow: f32,
    pub(super) basis: Len,
    /// Columns of a grid it takes; 0 for all.
    pub(super) span: u32,
    /// It ends below what floats inside it, as one with `overflow: hidden` does.
    pub(super) contains: bool,
    /// The caption of a floating table, which wraps to the width of the table instead of setting it.
    pub(super) wraps: bool,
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
            float: Float::None,
            clear: (false, false),
            grow: 0.0,
            basis: Len::Auto,
            span: 1,
            contains: false,
            wraps: false,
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
            Content::Inline(items) => items.iter().all(|i| {
                matches!(
                    i,
                    Item::Gap(_) | Item::Anchor(_) | Item::Break | Item::Room(_)
                )
            }),
            Content::Blocks(children) => children.iter().all(|&c| self.blank(c)),
            Content::Table(rows) => rows
                .iter()
                .flat_map(|r| &r.cells)
                .all(|c| self.blank(c.content)),
            Content::Image(_) => false,
            Content::Flex(Flex { items, .. }) | Content::Grid(Grid { items, .. }) => {
                items.iter().all(|&c| self.blank(c))
            }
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
    /// Inside a `<sup>` (`true`) or `<sub>` written with raised or lowered digits.
    script: Option<bool>,
}

struct Builder<'a> {
    dom: &'a Dom,
    styles: &'a Styles,
    base: &'a Url,
    limits: &'a Limits,
    options: &'a Options<'a>,
    tree: Tree,
    cancel: &'a AtomicBool,
    /// Nodes visited, to look at `cancel` now and then.
    visited: u32,
    /// The number of each item of the lists counted so far.
    numbers: HashMap<NodeId, i64>,
    /// What goes before the contents of the next element: the mark of a summary.
    lead: Option<Item>,
}

pub(super) fn build(
    dom: &Dom,
    styles: &Styles,
    base: &Url,
    limits: &Limits,
    options: &Options,
    cancel: &AtomicBool,
) -> Tree {
    let mut builder = Builder {
        dom,
        styles,
        base,
        limits,
        options,
        tree: Tree::default(),
        cancel,
        visited: 0,
        numbers: HashMap::new(),
        lead: None,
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
        script: None,
    };
    // Reader mode starts from the main part, and takes a page that sets no background.
    if options.root.is_some() {
        builder.tree.canvas = None;
    }
    if let Some(heading) = options.heading {
        builder.visit(heading, context, &mut flow);
    }
    if let Some(root) = options.root.or(root) {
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

/// The raised (`up`) or lowered form of a character, among those terminal fonts commonly have.
fn script_char(c: char, up: bool) -> Option<char> {
    const SIGNS: &str = "0123456789+-=()";
    const RAISED: [char; 15] = [
        '⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹', '⁺', '⁻', '⁼', '⁽', '⁾',
    ];
    const LOWERED: [char; 15] = [
        '₀', '₁', '₂', '₃', '₄', '₅', '₆', '₇', '₈', '₉', '₊', '₋', '₌', '₍', '₎',
    ];
    // The minus sign of mathematics is written like the hyphen.
    let c = if c == '\u{2212}' { '-' } else { c };
    match (c, up) {
        ('n', true) => Some('ⁿ'),
        ('i', true) => Some('ⁱ'),
        _ => {
            let at = SIGNS.find(c)?;
            Some(if up { RAISED[at] } else { LOWERED[at] })
        }
    }
}

/// How the text of a `<sup>` or `<sub>` is written, as a row of cells has no half rows.
enum Script {
    /// With raised or lowered characters: `10⁻⁹`, `H₂O`.
    Raised,
    /// After `^` or `_`, so that an exponent does not read as part of the number: `e^x`.
    Marked,
    /// As it is: notes in brackets, ordinals and marks.
    Plain,
}

fn script(text: &str, up: bool) -> Script {
    let text = text.trim();
    if text.is_empty() {
        Script::Plain
    } else if text.chars().all(|c| script_char(c, up).is_some()) {
        Script::Raised
    } else {
        let short = text.chars().count() <= 8 && !text.contains(char::is_whitespace);
        let formula = text.chars().count() == 1 && text.chars().all(char::is_alphabetic)
            || text
                .chars()
                .any(|c| c.is_ascii_digit() || "+-*/=\u{2212}".contains(c));
        // `1er`, `2e` or `n.º` are words.
        let ordinal = matches!(text, "a" | "e" | "o" | "º" | "ª");
        if short && formula && !ordinal && !text.starts_with('[') {
            Script::Marked
        } else {
            Script::Plain
        }
    }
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
            Item::Gap(_) | Item::Anchor(_) | Item::Room(_) => false,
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
        let mut text = transform(text, style.transform);
        if let Some(up) = context.script {
            text = text
                .chars()
                .map(|c| script_char(c, up).unwrap_or(c))
                .collect();
        }
        flow.inline.push(Item::Text {
            text,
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
        // The usual way for a box to hold what floats in it: an empty one after it, below them all.
        let clears = is_block(style) && (style.clear.0 || style.clear.1);
        if clears && (content.is_empty() || style.hidden() || !style.visible) {
            self.flush(flow, context.style);
            let mut block = Block::anonymous(context.style, Content::Blocks(Vec::new()));
            block.clear = style.clear;
            let id = self.push(block);
            flow.blocks.push(id);
            return;
        }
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
        self.visit_as(node, context, flow, false);
    }

    /// Adds a new target and gives its number.
    fn target(&mut self, target: Target) -> u32 {
        self.tree.targets.push(target);
        self.tree.targets.len() as u32 - 1
    }

    /// Whether reader mode leaves an element out.
    fn left_out(&self, node: NodeId) -> bool {
        let Some(full) = self.options.hidden else {
            return false;
        };
        if Some(node) == self.options.root {
            return false;
        }
        // What the styles of the page hide stays hidden, and so does what surrounds the text.
        matches!(self.dom.tag(node), "nav" | "aside" | "footer" | "form")
            || matches!(
                self.dom.attr(node, "role"),
                Some("navigation" | "complementary" | "banner" | "contentinfo" | "search" | "menu")
            )
            || full.of(node).is_some_and(Style::hidden)
    }

    /// The links a menu shows, if it is one that may be folded.
    fn menu(&self, node: NodeId) -> Option<usize> {
        let dom = self.dom;
        let menu = dom.tag(node) == "nav"
            || matches!(
                dom.attr(node, "role"),
                Some("navigation" | "menu" | "menubar")
            );
        if !menu {
            return None;
        }
        let links = dom
            .descendants(node)
            .filter(|&n| {
                dom.tag(n) == "a"
                    && dom.attr(n, "href").is_some()
                    && self.styles.of(n).is_some_and(|s| !s.hidden())
            })
            .count();
        (links > MENU_LINKS).then_some(links)
    }

    /// The line a menu is folded into, or that folds it again.
    fn menu_line(&mut self, node: NodeId, style: &Style, links: Option<usize>, flow: &mut Flow) {
        let (text, target) = match links {
            Some(links) => (format!("[+ menu: {links} links]"), Target::Expand(node)),
            None => ("[- menu]".to_string(), Target::Collapse(node)),
        };
        let target = self.target(target);
        let look = Look {
            fg: MENU_COLOR,
            underline: false,
            bold: false,
            italic: false,
            bg: None,
        };
        let item = Item::Atom {
            text,
            look,
            target: Some(target),
        };
        let mut block = Block::anonymous(style, Content::Inline(vec![item]));
        block.node = Some(node);
        block.align = Align::Left;
        block.anchors = std::mem::take(&mut flow.anchors);
        let id = self.push(block);
        flow.blocks.push(id);
    }

    /// `block` forces a box of its own, as the items of flex and grid containers get.
    fn visit_as(&mut self, node: NodeId, context: Context, flow: &mut Flow, block: bool) {
        // The page is no longer wanted: what is left is not looked at.
        if self.visited.is_multiple_of(1024) && self.cancel.load(Ordering::Relaxed) {
            return;
        }
        self.visited += 1;
        let lead = self.lead.take();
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
        if style.hidden() || self.left_out(node) {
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
        {
            context.target = Some(self.target(Target::Link(url)));
        }
        if name == "label"
            && context.target.is_none()
            && let Some(control) = self.options.forms.label(node)
        {
            context.target = Some(self.target(Target::Label(control)));
        }
        let block = block || is_block(style);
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

        if block && let Some(links) = self.menu(node) {
            if !self.options.expanded.contains(&node) {
                self.menu_line(node, style, Some(links), flow);
                return;
            }
            self.menu_line(node, style, None, flow);
        }

        // What folds is opened and closed like a menu.
        if name == "details" {
            let inner = Context { style, ..context };
            if block {
                let mut folded = self.styled_block(Some(node), style, context);
                folded.anchors = std::mem::take(&mut flow.anchors);
                let mut own = Flow::default();
                let inner = Context {
                    inline_bg: None,
                    ..inner
                };
                self.details(node, element.attr("open").is_some(), inner, &mut own);
                let folded = self.finish(folded, own, style);
                let id = self.push(folded);
                flow.blocks.push(id);
            } else {
                self.details(node, element.attr("open").is_some(), inner, flow);
            }
            return;
        }

        match name {
            "br" => {
                flow.inline.push(Item::Break);
                return;
            }
            "img" => return self.image(node, style, context, flow, block),
            "input" | "select" | "textarea" | "button" => {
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
                    let target = Some(self.target(Target::Link(url)));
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
            let table = matches!(style.display, Display::Table | Display::InlineTable);
            let flex =
                matches!(style.display, Display::Flex | Display::InlineFlex) && !style.flex_column;
            let grid = style
                .tracks
                .clone()
                .filter(|_| style.display == Display::Grid && !style.grid_areas)
                .filter(|t| !matches!(&**t, Tracks::List(list) if list.len() < 2));
            if flex {
                let items = self.items(node, inner, lead);
                block.content = Content::Flex(Flex {
                    items,
                    wrap: style.flex_wrap,
                    justify: style.justify,
                    gap: style.column_gap,
                });
            } else if let Some(tracks) = grid {
                let items = self.items(node, inner, lead);
                block.content = Content::Grid(Grid {
                    items,
                    tracks,
                    gap: style.column_gap,
                });
            } else if table && style.float != Float::None {
                block.content = self.floating_table(node, inner);
                // The lines of the table go around its rows, not around its caption.
                block.border = [false; 4];
                block.padding = [Len::Px(0.0); 4];
                block.background = None;
            } else if table {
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
                own.inline.extend(lead);
                self.children(node, inner, &mut own);
                block = self.finish(block, own, style);
            }
            let id = self.push(block);
            flow.blocks.push(id);
            if table && style.float == Float::None {
                self.captions(node, inner, flow, true);
            }
            return;
        }

        if matches!(style.display, Display::InlineTable) {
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
        flow.inline.extend(lead);
        let mut inner = inner;
        if matches!(name, "sup" | "sub") {
            let up = name == "sup";
            match script(&dom.text(node, 32), up) {
                Script::Raised => inner.script = Some(up),
                Script::Marked => self.text(if up { "^" } else { "_" }, inner, flow),
                Script::Plain => {}
            }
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

    /// What a `<details>` shows: its summary, which opens and closes it, and the rest while it is open.
    /// `open` is how the page has it; the user may have turned it over.
    fn details(&mut self, node: NodeId, open: bool, context: Context, flow: &mut Flow) {
        let dom = self.dom;
        let open = open != self.options.expanded.contains(&node);
        let target = self.target(if open {
            Target::Collapse(node)
        } else {
            Target::Expand(node)
        });
        let mark = Item::Atom {
            text: if open { "▾ " } else { "▸ " }.into(),
            look: look(context.style, context.inline_bg),
            target: Some(target),
        };
        let summary = dom
            .children(node)
            .find(|&c| dom.tag(c) == "summary")
            .filter(|&c| self.styles.of(c).is_some_and(|s| !s.hidden()));
        if let Some(summary) = summary {
            let clickable = Context {
                target: Some(target),
                ..context
            };
            self.lead = Some(mark);
            self.visit(summary, clickable, flow);
        } else {
            self.flush(flow, context.style);
            flow.inline.push(mark);
            flow.inline.push(Item::Atom {
                text: "Details".into(),
                look: look(context.style, context.inline_bg),
                target: Some(target),
            });
            self.flush(flow, context.style);
        }
        if !open {
            return;
        }
        if let Some(before) = self.styles.before(node) {
            self.generated(before, context, flow);
        }
        for child in dom.children(node).filter(|&c| Some(c) != summary) {
            self.visit(child, context, flow);
        }
        if let Some(after) = self.styles.after(node) {
            self.generated(after, context, flow);
        }
    }

    /// The items of a flex or grid container: a box for each element, and one for each run of text.
    fn items(&mut self, node: NodeId, context: Context, lead: Option<Item>) -> Vec<BoxId> {
        let dom = self.dom;
        let styles = self.styles;
        let mut items = Vec::new();
        let mut text = Flow::default();
        text.inline.extend(lead);
        let before = styles.before(node);
        if let Some(before) = before {
            self.generated(before, context, &mut text);
        }
        for child in dom.children(node) {
            if dom.element(child).is_none() {
                self.visit(child, context, &mut text);
                continue;
            }
            self.item(&mut items, std::mem::take(&mut text), context.style);
            let mut own = Flow::default();
            self.visit_as(child, context, &mut own, true);
            // The properties of the item go to the box that stands for it.
            if let Some(id) = self.item(&mut items, own, context.style)
                && let Some(style) = styles.of(child)
            {
                let block = &mut self.tree.boxes[id as usize];
                block.grow = style.flex_grow;
                block.basis = style.flex_basis;
                block.span = style.span;
                block.float = Float::None;
            }
        }
        if let Some(after) = styles.after(node) {
            self.generated(after, context, &mut text);
        }
        self.item(&mut items, text, context.style);
        items
    }

    /// Makes one item of what was collected, if it shows anything.
    fn item(&mut self, items: &mut Vec<BoxId>, flow: Flow, style: &Style) -> Option<BoxId> {
        let shows = !flow.blocks.is_empty()
            || flow.inline.iter().any(|item| match item {
                Item::Text { text, .. } => text.contains(|c: char| !c.is_ascii_whitespace()),
                Item::Atom { .. } => true,
                _ => false,
            });
        if !shows {
            return None;
        }
        let id = if flow.blocks.len() == 1 && flow.inline.is_empty() {
            flow.blocks[0]
        } else {
            let block = Block::anonymous(style, Content::Blocks(Vec::new()));
            let block = self.finish(block, flow, style);
            self.push(block)
        };
        items.push(id);
        Some(id)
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
            float: style.float,
            clear: style.clear,
            contains: style.overflow_hidden,
            ..Block::anonymous(style, Content::Blocks(Vec::new()))
        }
    }

    fn list_marker(&mut self, node: NodeId, style: &Style) -> Option<(String, Look)> {
        // Only numbered lists need counting.
        let n = if matches!(
            style.list_style,
            ListStyle::Disc | ListStyle::Circle | ListStyle::Square | ListStyle::None
        ) {
            0
        } else {
            self.item_number(node)?
        };
        Some((marker(style.list_style, n)?, look(style, None)))
    }

    /// The number of an item of a list. All the items of a list are counted at once.
    fn item_number(&mut self, node: NodeId) -> Option<i64> {
        if let Some(&n) = self.numbers.get(&node) {
            return Some(n);
        }
        let dom = self.dom;
        let parent = dom.node(node).parent?;
        // Everything shown as an item counts, whatever its element.
        let styles = self.styles;
        let items = || {
            dom.children(parent).filter(|&c| {
                dom.tag(c) == "li" || styles.of(c).is_some_and(|s| s.display == Display::ListItem)
            })
        };
        let reversed = dom.attr(parent, "reversed").is_some();
        let step = if reversed { -1 } else { 1 };
        let mut n = number(dom, parent, "start")
            .unwrap_or_else(|| if reversed { items().count() as i64 } else { 1 });
        for item in items() {
            n = number(dom, item, "value").unwrap_or(n);
            self.numbers.insert(item, n);
            n = n.saturating_add(step);
        }
        // A marker on what is not among them, a `::before` say, takes the number after the last.
        Some(*self.numbers.entry(node).or_insert(n))
    }

    /// The address of the picture of an `img`.
    fn source(&self, node: NodeId) -> Option<Url> {
        let attr = |name: &str| self.dom.attr(node, name).map(str::trim);
        let src = attr("src").filter(|s| !s.is_empty());
        // A blank picture that stands in until a script puts the real one.
        let lazy = attr("data-src")
            .filter(|_| src.is_none_or(|s| s.starts_with("data:")))
            .filter(|s| !s.is_empty());
        let listed = || {
            attr("srcset")?
                .split(", ")
                .next()?
                .split_ascii_whitespace()
                .next()
        };
        let url = address::resolve(self.base, lazy.or(src).or_else(listed)?)?;
        matches!(url.scheme(), "http" | "https" | "file" | "data").then_some(url)
    }

    fn image(
        &mut self,
        node: NodeId,
        style: &Style,
        context: Context,
        flow: &mut Flow,
        boxed: bool,
    ) {
        let dom = self.dom;
        let width = match style.width {
            Len::Auto => dom
                .attr(node, "width")
                .and_then(dimension)
                .unwrap_or(Len::Auto),
            asked => asked,
        };
        let pixels = |len| match len {
            Len::Px(v) => Some(v),
            _ => None,
        };
        let height = pixels(style.height).or_else(|| {
            dom.attr(node, "height")
                .and_then(dimension)
                .and_then(pixels)
        });
        // Spacers, used to indent and to separate.
        if height.is_some_and(|h| h <= 2.0) || pixels(width).is_some_and(|w| w <= 2.0) {
            let drawn = pixels(width).unwrap_or(0.0);
            // A sheet for a narrow screen may shrink them to steps too small for cells to tell apart,
            // as the depths of a thread of replies: then two fifths of their own width stay.
            let own = dom
                .attr(node, "width")
                .and_then(dimension)
                .and_then(pixels)
                .filter(|_| drawn > 2.0);
            let shrunk = own.map_or(0.0, |own| (own * 0.4 / CELL_WIDTH).round());
            let cells = (drawn / CELL_WIDTH).round().max(shrunk).clamp(0.0, 100.0) as u32;
            if cells > 0 {
                flow.inline.push(Item::Gap(cells));
            }
            return;
        }
        let alt = dom.attr(node, "alt").map(str::trim);
        let label = match alt {
            Some(alt) if !alt.is_empty() => {
                let short: String = alt.chars().take(200).collect();
                Some(format!("[{short}]"))
            }
            // A picture that is the whole of a link must still show; a small icon takes little room.
            _ if context.target.is_some() && pixels(width).is_some_and(|w| w <= 32.0) => {
                Some("▫".to_string())
            }
            _ if context.target.is_some() => Some("[image]".to_string()),
            None if pixels(width).is_some_and(|w| w >= 100.0) => Some("[image]".to_string()),
            _ => None,
        };
        let url = self
            .source(node)
            .filter(|_| self.options.images && style.visible);
        if let Some(url) = url {
            let natural = self.options.sizes.get(&url).copied();
            // What would be drawn: what the page asks for, or else what the picture measures.
            let drawn_width = pixels(width).or(natural.map(|n| n.0 as f32));
            let drawn_height = height.or(natural.map(|n| n.1 as f32));
            // Too small to make anything out: its words say more.
            let small =
                drawn_width.is_some_and(|w| w < 48.0) || drawn_height.is_some_and(|h| h < 32.0);
            if natural != Some((0, 0)) && !small {
                self.flush(flow, context.style);
                let mut block = self.styled_block(Some(node), style, context);
                block.background = None;
                // A frame around a picture only takes cells from it.
                block.border = [false; 4];
                block.padding = [Len::Px(0.0); 4];
                block.width = Len::Auto;
                block.anchors = std::mem::take(&mut flow.anchors);
                block.content = Content::Image(Box::new(Image {
                    url,
                    width,
                    height,
                    natural,
                    alt: label.unwrap_or_default(),
                    target: context.target,
                    look: look(style, context.inline_bg),
                }));
                let id = self.push(block);
                flow.blocks.push(id);
                return;
            }
        }
        if let Some(label) = label {
            let inner = Context {
                style,
                inline_bg: style.background.or(context.inline_bg),
                ..context
            };
            if boxed {
                self.flush(flow, context.style);
            }
            self.text(&label, inner, flow);
            if let Some(room) = pixels(width).filter(|&w| w >= 100.0) {
                let cells = (room / CELL_WIDTH).round().clamp(0.0, 1000.0) as u32;
                flow.inline.push(Item::Room(cells));
            }
        }
    }

    /// A form control. What the user puts in it is drawn over it when painting, so that writing does not
    /// lay the page out again.
    fn control(&mut self, node: NodeId, style: &Style, context: Context, flow: &mut Flow) {
        let forms = self.options.forms;
        let Some(index) = forms.of(node) else {
            return;
        };
        let Some(control) = forms.control(index) else {
            return;
        };
        if control.kind == ControlKind::Hidden {
            return;
        }
        let rows = if control.kind == ControlKind::Area {
            control.rows
        } else {
            1
        };
        let block = is_block(style);
        if block || rows > 1 {
            self.flush(flow, context.style);
        }
        for line in 0..rows {
            if line > 0 {
                flow.inline.push(Item::Break);
            }
            let target = self.target(Target::Field {
                control: index,
                line,
            });
            let (text, _) = forms.render(index, line, &State::new(), None);
            self.atom(text, style, context, Some(target), flow);
        }
        if block || rows > 1 {
            self.flush(flow, context.style);
        }
    }

    /// A table floating at a side takes its captions with it.
    fn floating_table(&mut self, table: NodeId, context: Context) -> Content {
        let mut around = Flow::default();
        self.captions(table, context, &mut around, false);
        self.flush(&mut around, context.style);
        let above = around.blocks.len();
        let mut rows = self.styled_block(Some(table), context.style, context);
        rows.margin = [Len::Px(0.0); 4];
        rows.width = Len::Auto;
        rows.float = Float::None;
        rows.clear = (false, false);
        rows.content = Content::Table(self.rows(table, context));
        let rows = self.push(rows);
        around.blocks.push(rows);
        self.captions(table, context, &mut around, true);
        self.flush(&mut around, context.style);
        for (i, &id) in around.blocks.iter().enumerate() {
            if i != above {
                self.wraps(id);
            }
        }
        Content::Blocks(around.blocks)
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

    fn wraps(&mut self, id: BoxId) {
        if let Some(block) = self.tree.boxes.get_mut(id as usize) {
            block.wraps = true;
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
                Item::Gap(_) | Item::Anchor(_) | Item::Room(_) => true,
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
