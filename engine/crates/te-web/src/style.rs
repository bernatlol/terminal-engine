//! The cascade: which declarations reach each element, and what they come to.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use crate::css::{
    Align, CssColor, Declaration, Display, Float, Generated, Justify, Len, ListStyle, Matcher,
    Position, Prop, Rule, Rules, Screen, Tracks, Transform, Val, What, WhiteSpace, color, declare,
    name_hash, parse_inline, parse_sheet, parts,
};
use crate::dom::{Dom, Element, NodeId, ROOT};

pub(crate) type Rgb = (u8, u8, u8);

/// The text color of a page that sets none.
pub(crate) const TEXT: Rgb = (28, 28, 30);

/// Longest result of expanding `var()`.
const MAX_EXPANSION: usize = 4096;
/// Deepest chain of variables that use variables.
const MAX_VAR_DEPTH: usize = 16;
/// Most variables expanded for one value.
const MAX_VAR_USES: usize = 256;
/// Bytes of a value looked through or copied that count as one unit of styling work.
const VAR_BYTES: u64 = 16;
/// Most custom properties one rule or element may set.
const MAX_OWN_VARIABLES: usize = 2000;
/// Longest chain of scopes to look a variable up in before they are merged into one.
const MAX_SCOPES: u16 = 32;
/// Most custom properties kept for all the elements of a document together.
const MAX_VARIABLES: usize = 500_000;
/// Most generated text of a document, in bytes. `::before` and `::after` past it are left out.
const MAX_GENERATED: usize = 512 * 1024;

/// The custom properties set by an element, over those of its ancestors. An element that changes none
/// shares its parent's: a page may set hundreds on its root and have many thousands of elements.
#[derive(Debug)]
pub(crate) struct Scope {
    own: HashMap<Arc<str>, Arc<str>>,
    outer: Variables,
    /// Scopes in the chain, this one included.
    length: u16,
}

type Variables = Option<Arc<Scope>>;

/// The value of the custom property `name`.
fn variable<'a>(variables: &'a Variables, name: &str) -> Option<&'a Arc<str>> {
    std::iter::successors(variables.as_deref(), |s| s.outer.as_deref())
        .find_map(|scope| scope.own.get(name))
}

/// The scope of an element that declares `own` under `outer`. `room` is how many more properties the
/// document may keep; what does not fit is not set.
fn scope(mut own: HashMap<Arc<str>, Arc<str>>, outer: &Variables, room: &mut usize) -> Variables {
    // What is as inherited needs no copy: style sheets set defaults on every element.
    own.retain(|name, value| variable(outer, name) != Some(value));
    if own.is_empty() || own.len() > *room {
        return outer.clone();
    }
    let mut length = outer.as_ref().map_or(1, |s| s.length.saturating_add(1));
    let mut under = outer.clone();
    if length > MAX_SCOPES {
        let mut merged = own.clone();
        for scope in std::iter::successors(outer.as_deref(), |s| s.outer.as_deref()) {
            for (name, value) in &scope.own {
                merged.entry(name.clone()).or_insert_with(|| value.clone());
            }
        }
        if merged.len() <= *room {
            (own, under, length) = (merged, None, 1);
        }
    }
    *room -= own.len();
    Some(Arc::new(Scope {
        own,
        outer: under,
        length,
    }))
}

/// The style of one element.
#[derive(Debug, Clone)]
pub(crate) struct Style {
    // Inherited.
    pub(crate) color: Rgb,
    pub(crate) visible: bool,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) align: Align,
    pub(crate) transform: Transform,
    pub(crate) white_space: WhiteSpace,
    pub(crate) list_style: ListStyle,
    pub(crate) text_indent: f32,
    /// Text of size zero is not shown.
    pub(crate) sized: bool,
    pub(crate) caption_bottom: bool,
    /// Inside `<center>`: blocks narrower than their place go in the middle.
    pub(crate) center_blocks: bool,
    pub(crate) variables: Variables,
    /// Lines drawn by this element or an ancestor.
    pub(crate) underline: bool,
    pub(crate) strike: bool,

    // Not inherited.
    pub(crate) display: Display,
    pub(crate) background: Option<Rgb>,
    opaque: bool,
    pub(crate) margin: [Len; 4],
    pub(crate) padding: [Len; 4],
    pub(crate) border: [bool; 4],
    pub(crate) width: Len,
    pub(crate) height: Len,
    pub(crate) min_width: Len,
    pub(crate) max_width: Len,
    max_height: Len,
    pub(crate) float: Float,
    pub(crate) clear: (bool, bool),
    pub(crate) position: Position,
    left: Len,
    top: Len,
    pub(crate) overflow_hidden: bool,
    clipped: bool,
    /// Only kept for `::before` and `::after`.
    pub(crate) content: Option<Arc<str>>,
    pub(crate) flex_column: bool,
    pub(crate) flex_wrap: bool,
    pub(crate) flex_grow: f32,
    pub(crate) flex_basis: Len,
    pub(crate) column_gap: Len,
    pub(crate) row_gap: Len,
    pub(crate) justify: Justify,
    pub(crate) tracks: Option<Arc<Tracks>>,
    pub(crate) grid_areas: bool,
    /// Columns of a grid it takes; 0 for all of them.
    pub(crate) span: u32,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            color: TEXT,
            visible: true,
            bold: false,
            italic: false,
            align: Align::Left,
            transform: Transform::None,
            white_space: WhiteSpace::Normal,
            list_style: ListStyle::Disc,
            text_indent: 0.0,
            sized: true,
            caption_bottom: false,
            center_blocks: false,
            variables: None,
            underline: false,
            strike: false,
            display: Display::Inline,
            background: None,
            opaque: true,
            margin: [Len::Px(0.0); 4],
            padding: [Len::Px(0.0); 4],
            border: [false; 4],
            width: Len::Auto,
            height: Len::Auto,
            min_width: Len::Auto,
            max_width: Len::Auto,
            max_height: Len::Auto,
            float: Float::None,
            clear: (false, false),
            position: Position::Static,
            left: Len::Auto,
            top: Len::Auto,
            overflow_hidden: false,
            clipped: false,
            content: None,
            flex_column: false,
            flex_wrap: false,
            flex_grow: 0.0,
            flex_basis: Len::Auto,
            column_gap: Len::Px(0.0),
            row_gap: Len::Px(0.0),
            justify: Justify::Start,
            tracks: None,
            grid_areas: false,
            span: 1,
        }
    }
}

impl Style {
    /// The style a child starts from.
    pub(crate) fn inherit(&self) -> Style {
        Style {
            color: self.color,
            visible: self.visible,
            bold: self.bold,
            italic: self.italic,
            align: self.align,
            transform: self.transform,
            white_space: self.white_space,
            list_style: self.list_style,
            text_indent: self.text_indent,
            sized: self.sized,
            caption_bottom: self.caption_bottom,
            center_blocks: self.center_blocks,
            variables: self.variables.clone(),
            underline: self.underline,
            strike: self.strike,
            ..Style::default()
        }
    }

    /// Whether the element and all it holds are out of sight: not only `display: none`, also the usual
    /// tricks that keep text for screen readers.
    pub(crate) fn hidden(&self) -> bool {
        let offscreen = |len: Len| matches!(len, Len::Px(v) if v <= -999.0);
        let tiny = |len: Len| matches!(len, Len::Px(v) if v <= 1.0);
        let zero = |len: Len| matches!(len, Len::Px(v) | Len::Percent(v) if v == 0.0);
        let out_of_flow = matches!(self.position, Position::Absolute | Position::Fixed);
        self.display == Display::None
            || !self.opaque
            || self.clipped && out_of_flow
            || out_of_flow && (offscreen(self.left) || offscreen(self.top))
            || self.text_indent <= -999.0
            || self.overflow_hidden
                && (zero(self.width)
                    || zero(self.height)
                    || zero(self.max_height)
                    || tiny(self.width) && tiny(self.height))
    }
}

/// The styles of a document.
#[derive(Debug, Default)]
pub(crate) struct Styles {
    /// By node; `None` for what is not an element or is not displayed.
    elements: Vec<Option<Box<Style>>>,
    before: HashMap<NodeId, Box<Style>>,
    after: HashMap<NodeId, Box<Style>>,
    /// Matching the style sheets of the page took too long: the elements from there on have none of
    /// their rules.
    pub(crate) gave_up: bool,
}

impl Styles {
    pub(crate) fn of(&self, node: NodeId) -> Option<&Style> {
        self.elements.get(node as usize)?.as_deref()
    }

    pub(crate) fn before(&self, node: NodeId) -> Option<&Style> {
        self.before.get(&node).map(Box::as_ref)
    }

    pub(crate) fn after(&self, node: NodeId) -> Option<&Style> {
        self.after.get(&node).map(Box::as_ref)
    }
}

fn default_rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut rules = Rules {
            rules: Vec::new(),
            limit: usize::MAX,
        };
        parse_sheet(include_str!("css/ua.css"), &[], &mut rules);
        rules
    })
}

/// Rules filed by what their subject must have, so that each element is tested against few of them.
#[derive(Default)]
struct Index<'a> {
    rules: Vec<(&'a Rule, Weight)>,
    ids: HashMap<&'a str, Vec<u32>>,
    classes: HashMap<&'a str, Vec<u32>>,
    tags: HashMap<&'a str, Vec<u32>>,
    rest: Vec<u32>,
}

impl<'a> Index<'a> {
    fn new(rules: &'a Rules, screen: Screen) -> Self {
        let mut index = Index::default();
        // The selectors of one list share their declarations: these are weighed once.
        let mut last: Option<(&Rule, Weight)> = None;
        for rule in &rules.rules {
            if !rule.media.iter().all(|m| m.matches(screen)) {
                continue;
            }
            let number = index.rules.len() as u32;
            let weight = match last {
                Some((other, weight)) if Arc::ptr_eq(&other.declarations, &rule.declarations) => {
                    weight
                }
                _ => weigh(&rule.declarations),
            };
            last = Some((rule, weight));
            index.rules.push((rule, weight));
            let subject = &rule.selector.compounds[0];
            if let Some(id) = &subject.id {
                index.ids.entry(id).or_default().push(number);
            } else if let Some(class) = subject.classes.first() {
                index.classes.entry(class).or_default().push(number);
            } else if let Some(tag) = &subject.tag {
                index.tags.entry(tag).or_default().push(number);
            } else {
                index.rest.push(number);
            }
        }
        index
    }

    fn candidates(&self, element: &Element, out: &mut Vec<u32>) {
        out.clear();
        if let Some(found) = element.attr("id").and_then(|id| self.ids.get(id)) {
            out.extend(found);
        }
        if let Some(classes) = element.attr("class") {
            // A class written twice brings its rules once: there may be tens of thousands.
            let mut taken: Vec<&str> = Vec::new();
            for class in classes.split_ascii_whitespace().take(64) {
                if let Some(found) = self.classes.get(class)
                    && !taken.contains(&class)
                {
                    taken.push(class);
                    out.extend(found);
                }
            }
        }
        if let Some(found) = self.tags.get(&*element.name) {
            out.extend(found);
        }
        out.extend(&self.rest);
        out.sort_unstable();
        out.dedup();
    }
}

/// Counts of the names of the ancestors, to skip selectors that cannot match.
struct Ancestors(Vec<u32>);

impl Ancestors {
    fn slot(hash: u32) -> usize {
        (hash & 4095) as usize
    }

    fn change(&mut self, element: &Element, add: bool) {
        let mut change = |hash: u32| {
            let slot = &mut self.0[Self::slot(hash)];
            *slot = if add {
                *slot + 1
            } else {
                slot.saturating_sub(1)
            };
        };
        change(name_hash(b'0', &element.name));
        if let Some(id) = element.attr("id") {
            change(name_hash(b'#', id));
        }
        if let Some(classes) = element.attr("class") {
            for class in classes.split_ascii_whitespace().take(64) {
                change(name_hash(b'.', class));
            }
        }
    }

    fn may_match(&self, hashes: &[u32]) -> bool {
        hashes.iter().all(|&h| self.0[Self::slot(h)] > 0)
    }
}

/// Where a declaration comes from, from weakest to strongest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Default,
    Attribute,
    Author,
    Inline,
    AuthorImportant,
    InlineImportant,
}

/// The declarations of a rule that reaches an element, either those marked important or the rest, with
/// what decides between two. One entry for a rule however many declarations it holds: a page may give
/// each of thousands of rules a thousand.
struct Matched<'a> {
    order: (Level, u32, u32),
    declarations: &'a [Declaration],
    important: bool,
    generated: Option<Generated>,
}

/// What applying the declarations of a rule costs, and which kinds they are.
#[derive(Debug, Clone, Copy, Default)]
struct Weight {
    work: u64,
    normal: bool,
    important: bool,
}

fn weigh(declarations: &[Declaration]) -> Weight {
    let mut weight = Weight::default();
    for declaration in declarations {
        // A variable is looked up, expanded and read again for every element.
        weight.work += match &declaration.what {
            What::Set(..) => 1,
            // A value is compared with the inherited one.
            What::Custom(_, value) => 4 + value.len() as u64 / 64,
            What::WithVar(..) => 16,
        };
        if declaration.important {
            weight.important = true;
        } else {
            weight.normal = true;
        }
    }
    weight
}

/// Adds what one kind of declaration of a rule says, if it has any.
fn matched<'a>(
    out: &mut Vec<Matched<'a>>,
    (level, specificity, number): (Level, u32, u32),
    declarations: &'a [Declaration],
    weight: Weight,
    generated: Option<Generated>,
) {
    let raised = if level == Level::Author {
        Level::AuthorImportant
    } else if level == Level::Inline {
        Level::InlineImportant
    } else {
        level
    };
    for (important, level, any) in [
        (false, level, weight.normal),
        (true, raised, weight.important),
    ] {
        if any {
            out.push(Matched {
                order: (level, specificity, number),
                declarations,
                important,
                generated,
            });
        }
    }
}

/// Adds the rules of `index` that reach `node`. `false` if that costs more work than `limit`.
#[allow(clippy::too_many_arguments)]
fn collect<'a>(
    index: &Index<'a>,
    level: Level,
    matcher: &mut Matcher,
    ancestors: &Ancestors,
    node: NodeId,
    candidates: &[u32],
    limit: u64,
    out: &mut Vec<Matched<'a>>,
) -> bool {
    // Passing over a rule is work too, though little: a page may have tens of thousands that no element
    // gets past.
    matcher.work += candidates.len() as u64 / 4;
    matcher.limit = limit;
    for &number in candidates {
        if matcher.stopped() {
            return false;
        }
        let (rule, weight) = index.rules[number as usize];
        if !ancestors.may_match(&rule.selector.ancestors) || !matcher.matches(&rule.selector, node)
        {
            continue;
        }
        matcher.work += weight.work;
        matched(
            out,
            (level, rule.selector.specificity, number),
            &rule.declarations,
            weight,
            rule.selector.generated,
        );
    }
    !matcher.stopped()
}

/// Replaces each `var()` by the value of its variable or by its fallback. What it looks through is work
/// of `matcher`, which also says when to stop.
fn expand(
    value: &str,
    variables: &Variables,
    depth: usize,
    uses: &mut usize,
    matcher: &mut Matcher,
) -> Option<String> {
    if depth > MAX_VAR_DEPTH {
        return None;
    }
    let mut out = String::new();
    let mut rest = value;
    loop {
        let Some(start) = find_var(rest) else {
            if !matcher.spend(rest.len() as u64 / VAR_BYTES) {
                return None;
            }
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let inside = &rest[start + 4..];
        // The closing parenthesis of this `var(`, and the first comma outside any other.
        let (mut level, mut comma, mut end) = (0usize, None, None);
        for (i, c) in inside.char_indices() {
            match c {
                '(' => level += 1,
                ')' if level == 0 => {
                    end = Some(i);
                    break;
                }
                ')' => level -= 1,
                ',' if level == 0 => {
                    comma.get_or_insert(i);
                }
                _ => {}
            }
        }
        let end = end?;
        // The name is looked up in the scope of each ancestor that has one.
        let scopes = variables.as_ref().map_or(0, |s| u64::from(s.length));
        if !matcher.spend(1 + scopes + (start + end) as u64 / VAR_BYTES) {
            return None;
        }
        let name = inside[..comma.unwrap_or(end)].trim();
        *uses += 1;
        if *uses > MAX_VAR_USES {
            return None;
        }
        let found =
            variable(variables, name).and_then(|v| expand(v, variables, depth + 1, uses, matcher));
        let replacement = match found {
            Some(found) => found,
            None => expand(
                &inside[comma? + 1..end],
                variables,
                depth + 1,
                uses,
                matcher,
            )?,
        };
        out.push_str(&replacement);
        if out.len() > MAX_EXPANSION {
            return None;
        }
        rest = &inside[end + 1..];
    }
    (out.len() <= MAX_EXPANSION).then_some(out)
}

fn find_var(text: &str) -> Option<usize> {
    text.as_bytes()
        .windows(4)
        .position(|w| w.eq_ignore_ascii_case(b"var("))
}

fn apply(style: &mut Style, parent: &Style, prop: Prop, value: &Val) {
    let initial = Style::default();
    // What `inherit`, `initial` and `unset` take the value from.
    let source = match value {
        Val::Inherit => Some(parent),
        Val::Initial => Some(&initial),
        Val::Unset => {
            let inherited = matches!(
                prop,
                Prop::Visibility
                    | Prop::Color
                    | Prop::FontWeight
                    | Prop::FontStyle
                    | Prop::FontSize
                    | Prop::TextAlign
                    | Prop::TextTransform
                    | Prop::TextIndent
                    | Prop::WhiteSpace
                    | Prop::ListStyle
            );
            Some(if inherited { parent } else { &initial })
        }
        _ => None,
    };
    macro_rules! set {
        ($($field:tt)+) => {
            if let Some(source) = source {
                style.$($field)+ = source.$($field)+.clone();
            }
        };
    }
    macro_rules! assign {
        ($pattern:pat => $new:expr, $($field:tt)+) => {
            match value {
                $pattern => style.$($field)+ = $new,
                _ => set!($($field)+),
            }
        };
    }
    match prop {
        Prop::Display => assign!(&Val::Display(v) => v, display),
        Prop::Visibility => assign!(&Val::Flag(v) => v, visible),
        Prop::Opacity => assign!(&Val::Flag(v) => v, opaque),
        Prop::Color => match value {
            &Val::Color(CssColor::Rgb(r, g, b)) => style.color = (r, g, b),
            Val::Color(CssColor::Current) => style.color = parent.color,
            _ => set!(color),
        },
        Prop::Background => match value {
            &Val::Color(CssColor::Rgb(r, g, b)) => style.background = Some((r, g, b)),
            Val::Color(CssColor::Current) => style.background = Some(style.color),
            Val::Color(CssColor::Transparent) => style.background = None,
            _ => set!(background),
        },
        Prop::FontWeight => assign!(&Val::Flag(v) => v, bold),
        Prop::FontStyle => assign!(&Val::Flag(v) => v, italic),
        Prop::FontSize => assign!(&Val::Flag(v) => v, sized),
        Prop::CaptionBottom => assign!(&Val::Flag(v) => v, caption_bottom),
        // Lines of an ancestor cannot be removed by a descendant.
        Prop::Underline => {
            if let &Val::Flag(v) = value {
                style.underline = parent.underline || v;
            }
        }
        Prop::Strike => {
            if let &Val::Flag(v) = value {
                style.strike = parent.strike || v;
            }
        }
        Prop::TextAlign => assign!(&Val::Align(v) => v, align),
        Prop::TextTransform => assign!(&Val::Transform(v) => v, transform),
        Prop::TextIndent => match value {
            &Val::Len(Len::Px(v)) => style.text_indent = v,
            Val::Len(_) => style.text_indent = 0.0,
            _ => set!(text_indent),
        },
        Prop::WhiteSpace => assign!(&Val::Space(v) => v, white_space),
        Prop::ListStyle => assign!(&Val::List(v) => v, list_style),
        Prop::MarginTop => assign!(&Val::Len(v) => v, margin[0]),
        Prop::MarginRight => assign!(&Val::Len(v) => v, margin[1]),
        Prop::MarginBottom => assign!(&Val::Len(v) => v, margin[2]),
        Prop::MarginLeft => assign!(&Val::Len(v) => v, margin[3]),
        Prop::PaddingTop => assign!(&Val::Len(v) => v, padding[0]),
        Prop::PaddingRight => assign!(&Val::Len(v) => v, padding[1]),
        Prop::PaddingBottom => assign!(&Val::Len(v) => v, padding[2]),
        Prop::PaddingLeft => assign!(&Val::Len(v) => v, padding[3]),
        Prop::BorderTop => assign!(&Val::Flag(v) => v, border[0]),
        Prop::BorderRight => assign!(&Val::Flag(v) => v, border[1]),
        Prop::BorderBottom => assign!(&Val::Flag(v) => v, border[2]),
        Prop::BorderLeft => assign!(&Val::Flag(v) => v, border[3]),
        Prop::Width => assign!(&Val::Len(v) => v, width),
        Prop::Height => assign!(&Val::Len(v) => v, height),
        Prop::MinWidth => assign!(&Val::Len(v) => v, min_width),
        Prop::MaxWidth => assign!(&Val::Len(v) => v, max_width),
        Prop::MaxHeight => assign!(&Val::Len(v) => v, max_height),
        Prop::Float => assign!(&Val::Float(v) => v, float),
        Prop::Clear => assign!(&Val::Clear(l, r) => (l, r), clear),
        Prop::Position => assign!(&Val::Position(v) => v, position),
        Prop::Left => assign!(&Val::Len(v) => v, left),
        Prop::Top => assign!(&Val::Len(v) => v, top),
        Prop::OverflowHidden => assign!(&Val::Flag(v) => v, overflow_hidden),
        Prop::Clipped => assign!(&Val::Flag(v) => v, clipped),
        Prop::Content => match value {
            Val::Content(text) => style.content.clone_from(text),
            _ => style.content = None,
        },
        Prop::FlexColumn => assign!(&Val::Flag(v) => v, flex_column),
        Prop::FlexWrap => assign!(&Val::Flag(v) => v, flex_wrap),
        Prop::FlexGrow => assign!(&Val::Number(v) => v, flex_grow),
        Prop::FlexBasis => assign!(&Val::Len(v) => v, flex_basis),
        Prop::ColumnGap => assign!(&Val::Len(v) => v, column_gap),
        Prop::RowGap => assign!(&Val::Len(v) => v, row_gap),
        Prop::Justify => assign!(&Val::Justify(v) => v, justify),
        Prop::GridAreas => assign!(&Val::Flag(v) => v, grid_areas),
        Prop::GridSpan => assign!(&Val::Span(v) => v, span),
        Prop::GridColumns => match value {
            Val::Tracks(tracks) => style.tracks.clone_from(tracks),
            _ => set!(tracks),
        },
    }
}

/// The value of a `width` or `height` attribute: pixels or a percentage.
pub(crate) fn dimension(value: &str) -> Option<Len> {
    let value = value.trim();
    let digits = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(value.len());
    let number: f32 = value[..digits].parse().ok()?;
    let number = number.min(100_000.0);
    Some(match value[digits..].trim_start().chars().next() {
        Some('%') => Len::Percent(number),
        _ => Len::Px(number),
    })
}

/// A color as old attributes write it: a name or hexadecimal digits, with or without `#`.
fn attribute_color(value: &str) -> Option<CssColor> {
    let value = value.trim();
    let hex = |v: &str| matches!(v.len(), 3 | 6) && v.bytes().all(|b| b.is_ascii_hexdigit());
    let first = parts(value).into_iter().next();
    first.as_ref().and_then(color).or_else(|| {
        let digits = value.strip_prefix('#').unwrap_or(value);
        hex(digits)
            .then(|| parts(&format!("#{digits}")).into_iter().next())
            .flatten()
            .as_ref()
            .and_then(color)
    })
}

/// What the attributes of HTML say about the look of an element.
fn attributes(element: &Element, style: &mut Style) {
    let name = &*element.name;
    for (attribute, value) in &element.attrs {
        match &**attribute {
            "bgcolor" => {
                if let Some(CssColor::Rgb(r, g, b)) = attribute_color(value) {
                    style.background = Some((r, g, b));
                }
            }
            "color" if name == "font" => {
                if let Some(CssColor::Rgb(r, g, b)) = attribute_color(value) {
                    style.color = (r, g, b);
                }
            }
            "text" if name == "body" => {
                if let Some(CssColor::Rgb(r, g, b)) = attribute_color(value) {
                    style.color = (r, g, b);
                }
            }
            "width" if matches!(name, "table" | "td" | "th" | "hr" | "col") => {
                if let Some(width) = dimension(value) {
                    style.width = width;
                }
            }
            "height" if matches!(name, "div" | "td" | "th") => {
                if let Some(height) = dimension(value) {
                    style.height = height;
                }
            }
            "align" => {
                let align = match value.to_ascii_lowercase().as_str() {
                    "left" => Align::Left,
                    "center" | "middle" => Align::Center,
                    "right" => Align::Right,
                    _ => continue,
                };
                match name {
                    "table" if align == Align::Center => {
                        style.margin[1] = Len::Auto;
                        style.margin[3] = Len::Auto;
                    }
                    "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "td" | "th" | "tr"
                    | "tbody" | "thead" | "tfoot" => {
                        style.align = align;
                        style.center_blocks = align == Align::Center;
                    }
                    _ => {}
                }
            }
            "nowrap" if matches!(name, "td" | "th") => style.white_space = WhiteSpace::NoWrap,
            "type" if matches!(name, "ol" | "ul" | "li") => {
                // Among the letters the case says which: `a` and `A`, `i` and `I`.
                style.list_style = match value.as_str() {
                    "1" => ListStyle::Decimal,
                    "a" => ListStyle::LowerAlpha,
                    "A" => ListStyle::UpperAlpha,
                    "i" => ListStyle::LowerRoman,
                    "I" => ListStyle::UpperRoman,
                    other => match other.to_ascii_lowercase().as_str() {
                        "disc" => ListStyle::Disc,
                        "circle" => ListStyle::Circle,
                        "square" => ListStyle::Square,
                        "none" => ListStyle::None,
                        _ => continue,
                    },
                };
            }
            _ => {}
        }
    }
    if name == "center" {
        style.center_blocks = true;
    }
}

/// Computes the style of every element. `rules` are those of the sheets of the page. Once `cancel` is
/// set the rest of the elements are left without a style.
pub(crate) fn cascade(
    dom: &Dom,
    rules: &Rules,
    screen: Screen,
    work_limit: u64,
    cancel: &AtomicBool,
) -> Styles {
    let defaults = Index::new(default_rules(), screen);
    let author = Index::new(rules, screen);
    let mut matcher = Matcher::new(dom);
    matcher.cancel = Some(cancel);
    let mut ancestors = Ancestors(vec![0; 4096]);
    let mut styles = Styles {
        elements: (0..dom.len()).map(|_| None).collect(),
        ..Styles::default()
    };
    let root = Style::default();
    let mut gave_up = false;
    let mut candidates = Vec::new();
    let mut variables_left = MAX_VARIABLES;
    let mut generated_left = MAX_GENERATED;
    // Each element is visited, then left once its children are done.
    let mut stack: Vec<(NodeId, bool)> = dom.children(ROOT).map(|c| (c, false)).collect();
    stack.reverse();
    while let Some((node, leaving)) = stack.pop() {
        let Some(element) = dom.element(node) else {
            continue;
        };
        if leaving {
            ancestors.change(element, false);
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let parent = dom
            .node(node)
            .parent
            .and_then(|p| styles.of(p))
            .unwrap_or(&root);

        let mut matched = Vec::new();
        defaults.candidates(element, &mut candidates);
        collect(
            &defaults,
            Level::Default,
            &mut matcher,
            &ancestors,
            node,
            &candidates,
            u64::MAX,
            &mut matched,
        );
        gave_up |= matcher.work > work_limit;
        if !gave_up {
            author.candidates(element, &mut candidates);
            let own = matched.len();
            if !collect(
                &author,
                Level::Author,
                &mut matcher,
                &ancestors,
                node,
                &candidates,
                work_limit,
                &mut matched,
            ) {
                // Not some of the rules of an element: none.
                matched.truncate(own);
                gave_up = true;
            }
        }
        let inline = element.attr("style").map(parse_inline).unwrap_or_default();
        self::matched(
            &mut matched,
            (Level::Inline, 0, 0),
            &inline,
            weigh(&inline),
            None,
        );
        // Stable: declarations of one rule keep their order.
        matched.sort_by_key(|m| m.order);

        matcher.limit = work_limit;
        let mut style = resolve(
            &matched,
            parent,
            None,
            Some(element),
            &mut variables_left,
            &mut matcher,
        );
        // Cells have one size of letter: a large heading stays apart from the text by its weight,
        // even where the page gives it a normal one.
        if element.html && matches!(&*element.name, "h1" | "h2" | "h3") {
            style.bold = true;
        }
        for generated in [Generated::Before, Generated::After] {
            if matched.iter().any(|m| m.generated == Some(generated)) {
                let own = resolve(
                    &matched,
                    &style,
                    Some(generated),
                    None,
                    &mut variables_left,
                    &mut matcher,
                );
                let Some(size) = own.content.as_ref().map(|c| c.len()) else {
                    continue;
                };
                // An empty or unseen box still matters if it goes below what floats.
                let clears = own.display != Display::None
                    && own.display != Display::Inline
                    && (own.clear.0 || own.clear.1);
                if size <= generated_left && (size > 0 && !own.hidden() || clears) {
                    generated_left -= size;
                    let map = match generated {
                        Generated::Before => &mut styles.before,
                        Generated::After => &mut styles.after,
                    };
                    map.insert(node, Box::new(own));
                }
            }
        }
        let shown = style.display != Display::None;
        styles.elements[node as usize] = Some(Box::new(style));
        if shown {
            ancestors.change(element, true);
            stack.push((node, true));
            let from = stack.len();
            stack.extend(dom.children(node).map(|c| (c, false)));
            stack[from..].reverse();
        }
    }
    styles.gave_up = gave_up || matcher.work > work_limit;
    styles
}

/// Applies the declarations for an element, or for one of its pseudo elements.
fn resolve(
    matched: &[Matched],
    parent: &Style,
    generated: Option<Generated>,
    element: Option<&Element>,
    room: &mut usize,
    matcher: &mut Matcher,
) -> Style {
    // Each declaration that is meant, with the level it applies at.
    let mine = || {
        matched
            .iter()
            .filter(|m| m.generated == generated)
            .flat_map(|m| {
                m.declarations
                    .iter()
                    .filter(|d| d.important == m.important)
                    .map(|d| (m.order.0, d))
            })
    };
    let mut style = parent.inherit();
    // Variables first: any declaration may use them.
    let mut own: HashMap<Arc<str>, Arc<str>> = HashMap::new();
    for (_, declaration) in mine() {
        if let What::Custom(name, value) = &declaration.what
            && (own.len() < MAX_OWN_VARIABLES || own.contains_key(name))
        {
            own.insert(name.clone(), value.clone());
        }
    }
    if !own.is_empty() {
        style.variables = scope(own, &style.variables, room);
    }
    let mut hinted = false;
    let mut set = Vec::new();
    for (level, declaration) in mine() {
        // The attributes of the element apply over the default sheet and under the page's.
        if !hinted && level > Level::Attribute {
            hinted = true;
            if let Some(element) = element {
                attributes(element, &mut style);
            }
        }
        match &declaration.what {
            What::Set(prop, value) => apply(&mut style, parent, *prop, value),
            What::WithVar(name, value) => {
                let value = expand(value, &style.variables, 0, &mut 0, matcher);
                // Reading what came of it is work too.
                if let Some(value) = value
                    && matcher.spend(value.len() as u64 / 4)
                {
                    set.clear();
                    declare(name, &value, &mut set);
                    for (prop, value) in &set {
                        apply(&mut style, parent, *prop, value);
                    }
                }
            }
            What::Custom(..) => {}
        }
    }
    if !hinted && let Some(element) = element {
        attributes(element, &mut style);
    }
    if generated.is_none() {
        style.content = None;
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;

    fn styled(html: &str, css: &str) -> (Dom, Styles) {
        styled_within(html, css, 1_000_000)
    }

    fn styled_within(html: &str, css: &str, work: u64) -> (Dom, Styles) {
        let dom = crate::dom::parse(html, &Limits::default(), || false);
        let mut rules = Rules {
            rules: Vec::new(),
            limit: 50_000,
        };
        parse_sheet(css, &[], &mut rules);
        let screen = Screen {
            width: 640.0,
            dark: false,
        };
        let styles = cascade(&dom, &rules, screen, work, &AtomicBool::new(false));
        (dom, styles)
    }

    fn of<'a>(dom: &Dom, styles: &'a Styles, id: &str) -> &'a Style {
        let node = dom
            .descendants(ROOT)
            .find(|&n| dom.attr(n, "id") == Some(id))
            .unwrap();
        styles.of(node).unwrap()
    }

    #[test]
    fn specificity_importance_and_inheritance() {
        let (dom, styles) = styled(
            "<div id=a class=c><p id=b style='color: blue'><a id=l href=x>k</a></p></div>\
             <font id=f color=ff0000>x</font><table><tr><td id=t bgcolor='#f60' width=40%>y</td></tr></table>",
            "#a { color: red } .c { color: green; font-weight: bold } div.c { color: lime !important }\
             p { color: black } #b { margin-left: 8px } a { text-decoration: none }",
        );
        assert_eq!(of(&dom, &styles, "a").color, (0, 255, 0));
        let b = of(&dom, &styles, "b");
        assert_eq!(b.color, (0, 0, 255));
        assert!(b.bold);
        assert_eq!(b.margin[3], Len::Px(8.0));
        let link = of(&dom, &styles, "l");
        assert!(!link.underline);
        assert_eq!(link.color, (6, 69, 173));
        assert_eq!(of(&dom, &styles, "f").color, (255, 0, 0));
        let cell = of(&dom, &styles, "t");
        assert_eq!(cell.background, Some((255, 102, 0)));
        assert_eq!(cell.width, Len::Percent(40.0));
        assert_eq!(cell.display, Display::Cell);
    }

    #[test]
    fn variables() {
        let (dom, styles) = styled(
            "<p id=a>x<span id=b>y</span></p>",
            ":root { --main: #010203; --a: var(--b); --b: var(--a); --pad: 8px 16px }\
             p { color: var(--main); margin: var(--pad) } span { color: var(--missing, rgb(4, 5, 6));\
             background: var(--a) }",
        );
        let a = of(&dom, &styles, "a");
        assert_eq!(a.color, (1, 2, 3));
        assert_eq!(a.margin[1], Len::Px(16.0));
        let b = of(&dom, &styles, "b");
        assert_eq!(b.color, (4, 5, 6));
        assert_eq!(b.background, None);
        // Doubling variables stop at the limit of the result.
        let mut css = String::from(":root{--v0:aaaaaaaaaaaaaaaa;");
        for i in 1..16 {
            css.push_str(&format!("--v{i}:var(--v{}) var(--v{});", i - 1, i - 1));
        }
        css.push_str("} p{color:var(--v15)}");
        styled("<p id=a>x</p>", &css);
    }

    #[test]
    fn variables_are_shared_and_bounded() {
        let root: String = (0..500).map(|i| format!("--r{i}:{i:0>200};")).collect();
        let (dom, styles) = styled(
            &format!(
                "<div id=a><p id=b>x</p></div>{}",
                "<div>y</div>".repeat(100)
            ),
            &format!(":root{{{root}}} * {{--tw: 0}} div {{ --own: 1 }} p {{ color: var(--r1) }}"),
        );
        let scope = |id| of(&dom, &styles, id).variables.clone().unwrap();
        // Setting nothing new shares the scope of the parent.
        assert!(Arc::ptr_eq(&scope("a"), &scope("b")));
        assert_eq!(scope("a").own.len(), 1);

        // Deep chains of scopes are merged, and every variable is still found.
        let html: String = (0..100).map(|i| format!("<div class=c{i}>")).collect();
        let css: String = (0..100).map(|i| format!(".c{i}{{--v{i}:{i}px}}")).collect();
        let css = format!("{css} b {{ text-indent: var(--v0); margin-left: var(--v99) }}");
        let (dom, styles) = styled(&format!("{html}<b id=b>x</b>"), &css);
        let b = of(&dom, &styles, "b");
        assert!(b.variables.as_ref().unwrap().length <= MAX_SCOPES);
        assert_eq!(b.margin[3], Len::Px(99.0));

        // The properties kept for a document are bounded.
        let many: String = (0..1000).map(|i| format!("--a{i}:1;")).collect();
        let (dom, styles) = styled(&"<p>x</p>".repeat(2000), &format!("p{{{many}}}"));
        let kept: usize = dom
            .descendants(ROOT)
            .filter_map(|n| styles.of(n)?.variables.as_ref())
            .map(|s| s.own.len())
            .sum();
        assert!(kept <= MAX_VARIABLES, "{kept}");
    }

    #[test]
    fn generated_text_is_shared_and_bounded() {
        let css = format!("i::before {{ content: '{}' }}", "x".repeat(8000));
        let (dom, styles) = styled(&"<i>a</i>".repeat(2000), &css);
        let generated: usize = dom
            .descendants(ROOT)
            .filter_map(|n| styles.before(n)?.content.as_ref())
            .map(|c| c.len())
            .sum();
        assert!(generated > 0 && generated <= MAX_GENERATED, "{generated}");
    }

    #[test]
    fn a_cancelled_cascade_stops() {
        let dom = crate::dom::parse("<p>x", &Limits::default(), || false);
        let screen = Screen {
            width: 640.0,
            dark: false,
        };
        let none = Rules {
            rules: Vec::new(),
            limit: 0,
        };
        let styles = cascade(&dom, &none, screen, 1000, &AtomicBool::new(true));
        assert!(dom.descendants(ROOT).all(|n| styles.of(n).is_none()));
    }

    #[test]
    fn a_class_written_many_times_brings_its_rules_once() {
        let mut rules = Rules {
            rules: Vec::new(),
            limit: 50_000,
        };
        parse_sheet(&".k{color:red}".repeat(1000), &[], &mut rules);
        let screen = Screen {
            width: 640.0,
            dark: false,
        };
        let index = Index::new(&rules, screen);
        let html = format!("<p class='{}'>x", "k ".repeat(64));
        let dom = crate::dom::parse(&html, &Limits::default(), || false);
        let p = dom
            .descendants(ROOT)
            .find_map(|n| dom.element(n).filter(|e| &*e.name == "p"))
            .unwrap();
        let mut candidates = Vec::new();
        index.candidates(p, &mut candidates);
        assert_eq!(candidates.len(), 1000);
        assert!(candidates.capacity() < 4000, "{}", candidates.capacity());
    }

    #[test]
    fn expanding_variables_counts_what_is_looked_through_and_stops() {
        let dom = crate::dom::parse("<p>x", &Limits::default(), || false);
        // A value that leads to a long fallback which is walked over and not used.
        let mut own: HashMap<Arc<str>, Arc<str>> = HashMap::new();
        own.insert("--n".into(), "".into());
        own.insert(
            "--x".into(),
            format!("var(--n,{})", "a".repeat(8000)).into(),
        );
        let variables = scope(own, &None, &mut 10);
        let value = "var(--x)".repeat(100);
        let mut matcher = Matcher::new(&dom);
        assert!(expand(&value, &variables, 0, &mut 0, &mut matcher).is_some());
        assert!(matcher.work > 40_000, "{}", matcher.work);

        let mut matcher = Matcher::new(&dom);
        matcher.limit = 1000;
        assert!(expand(&value, &variables, 0, &mut 0, &mut matcher).is_none());
        assert!(matcher.work < 3000, "{}", matcher.work);

        let cancel = AtomicBool::new(true);
        let mut matcher = Matcher::new(&dom);
        matcher.cancel = Some(&cancel);
        assert!(expand(&value, &variables, 0, &mut 0, &mut matcher).is_none());
        assert!(matcher.work < 1000, "{}", matcher.work);
    }

    #[test]
    fn large_headings_are_always_bold() {
        let (dom, styles) = styled(
            "<h1 id=a>x</h1><h4 id=b>y</h4>",
            "h1, h4 { font-weight: normal; font-size: 2em }",
        );
        assert!(of(&dom, &styles, "a").bold);
        assert!(!of(&dom, &styles, "b").bold);
    }

    #[test]
    fn hidden_text() {
        let (dom, styles) = styled(
            "<p id=a>x</p><p id=b>x</p><p id=c>x</p><p id=d>x</p><p id=e>x</p>",
            "#a { position: absolute; left: -9999px } #b { opacity: 0 } \
             #c { position: absolute; width: 1px; height: 1px; overflow: hidden }\
             #d { visibility: hidden }",
        );
        for id in ["a", "b", "c"] {
            assert!(of(&dom, &styles, id).hidden(), "{id}");
        }
        assert!(!of(&dom, &styles, "d").visible);
        assert!(!of(&dom, &styles, "e").hidden());
    }

    #[test]
    fn matching_too_much_drops_the_sheets_of_the_page() {
        let html = "<div>".repeat(200);
        let css: String = (0..2000)
            .map(|i| format!("div p{i}, div div {{ color: red }}"))
            .collect();
        let (dom, styles) = styled_within(&html, &css, 50_000);
        assert!(styles.gave_up);
        assert!(dom.len() > 200);
    }
}
