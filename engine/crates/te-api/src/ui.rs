//! `te.ui` (`docs/API.md` §10, ADR 014) over `te_ui`.
//!
//! A widget is a node: `add`, `find`, `visible`, `queue_free` and the rest of [`crate::node`] work on it.
//! What it is set to lives in a [`te_ui::Ui`], also while it is loose, and this module keeps the widgets
//! of that interface arranged as their nodes are: a widget is inside the nearest widget above its node,
//! and one with none is on the screen while its node is in the running tree.
//!
//! What the user did is read in the logic step, and the script's functions are called from it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;

use te_gfx::color::Palette;
use te_gfx::encode::{ColorDepth, Mode};
use te_gfx::{Framebuffer, Rgba};
use te_scene::{NodeKind, Tree};
use te_term::{CellGrid, Color, Event};
use te_ui::{Align, Border, Edges, MenuItem, Shortcut, Size, Theme, Ui, UiEvent, Widget, WidgetId};

use crate::engine::{Engine, Setup, Shared};
use crate::error::{ApiError, ApiResult, Result};
use crate::host::{Arg, Obj, ScriptError, ScriptHost, WeakObj};
use crate::image::Image;
use crate::node::{self, NodeHandle, NodeId};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.ui", Group::Ui),
    ("te.ui.Panel", Group::Ui),
    ("te.ui.VBox", Group::Ui),
    ("te.ui.HBox", Group::Ui),
    ("te.ui.Grid", Group::Ui),
    ("te.ui.Label", Group::Ui),
    ("te.ui.Button", Group::Ui),
    ("te.ui.TextInput", Group::Ui),
    ("te.ui.TextArea", Group::Ui),
    ("te.ui.Checkbox", Group::Ui),
    ("te.ui.Slider", Group::Ui),
    ("te.ui.List", Group::Ui),
    ("te.ui.Table", Group::Ui),
    ("te.ui.Tabs", Group::Ui),
    ("te.ui.ScrollView", Group::Ui),
    ("te.ui.ImageView", Group::Ui),
    ("te.ui.ProgressBar", Group::Ui),
    ("te.ui.Dialog", Group::Ui),
    ("te.ui.Menu", Group::Ui),
    ("te.ui.WebView", Group::Ui),
    ("te.ui.theme", Group::Ui),
    ("te.ui.auto_focus", Group::Ui),
    ("te.ui.shortcut", Group::Ui),
    ("te.ui.remove_shortcut", Group::Ui),
    ("ui.Widget.enabled", Group::Ui),
    ("ui.Widget.focus", Group::Ui),
    ("ui.Widget.focused", Group::Ui),
    ("ui.Widget.grow", Group::Ui),
    ("ui.Widget.width", Group::Ui),
    ("ui.Widget.height", Group::Ui),
    ("ui.Widget.min_width", Group::Ui),
    ("ui.Widget.min_height", Group::Ui),
    ("ui.Widget.max_width", Group::Ui),
    ("ui.Widget.max_height", Group::Ui),
    ("ui.Widget.padding", Group::Ui),
    ("ui.Widget.margin", Group::Ui),
    ("ui.Widget.gap", Group::Ui),
    ("ui.Widget.align", Group::Ui),
    ("ui.Widget.justify", Group::Ui),
    ("ui.Widget.align_self", Group::Ui),
    ("ui.Widget.color", Group::Ui),
    ("ui.Widget.background", Group::Ui),
    ("ui.Widget.border", Group::Ui),
    ("ui.Widget.shadow", Group::Ui),
    ("ui.Panel.title", Group::Ui),
    ("ui.Dialog.title", Group::Ui),
    ("ui.Dialog.on_close", Group::Ui),
    ("ui.Grid.columns", Group::Ui),
    ("ui.Label.text", Group::Ui),
    ("ui.Label.wrap", Group::Ui),
    ("ui.Label.text_align", Group::Ui),
    ("ui.Button.text", Group::Ui),
    ("ui.Button.on_click", Group::Ui),
    ("ui.Button.shortcut", Group::Ui),
    ("ui.TextInput.value", Group::Ui),
    ("ui.TextInput.placeholder", Group::Ui),
    ("ui.TextInput.password", Group::Ui),
    ("ui.TextInput.on_change", Group::Ui),
    ("ui.TextInput.on_submit", Group::Ui),
    ("ui.TextArea.value", Group::Ui),
    ("ui.TextArea.placeholder", Group::Ui),
    ("ui.TextArea.wrap", Group::Ui),
    ("ui.TextArea.tab_indents", Group::Ui),
    ("ui.TextArea.on_change", Group::Ui),
    ("ui.Checkbox.text", Group::Ui),
    ("ui.Checkbox.checked", Group::Ui),
    ("ui.Checkbox.shortcut", Group::Ui),
    ("ui.Checkbox.on_change", Group::Ui),
    ("ui.Slider.value", Group::Ui),
    ("ui.Slider.min", Group::Ui),
    ("ui.Slider.max", Group::Ui),
    ("ui.Slider.step", Group::Ui),
    ("ui.Slider.on_change", Group::Ui),
    ("ui.ProgressBar.value", Group::Ui),
    ("ui.List.items", Group::Ui),
    ("ui.List.selected", Group::Ui),
    ("ui.List.on_select", Group::Ui),
    ("ui.List.on_activate", Group::Ui),
    ("ui.Table.columns", Group::Ui),
    ("ui.Table.rows", Group::Ui),
    ("ui.Table.selected", Group::Ui),
    ("ui.Table.on_select", Group::Ui),
    ("ui.Table.on_activate", Group::Ui),
    ("ui.Tabs.add_tab", Group::Ui),
    ("ui.Tabs.selected", Group::Ui),
    ("ui.Tabs.on_change", Group::Ui),
    ("ui.Menu.items", Group::Ui),
    ("ui.Menu.selected", Group::Ui),
    ("ui.Menu.on_activate", Group::Ui),
    ("ui.Menu.on_close", Group::Ui),
    ("ui.ImageView.image", Group::Ui),
    ("ui.WebView.url", Group::Ui),
    ("ui.WebView.loading", Group::Ui),
    ("ui.WebView.on_change", Group::Ui),
];

/// Most cells of a size, a margin or a gap.
const MOST_CELLS: i64 = 10_000;
/// Most items of a list or menu, and most rows of a table.
const MOST_ITEMS: usize = 100_000;
/// Most columns of a table.
const MOST_COLUMNS: usize = 1000;
/// Most shortcuts of a program.
const MOST_SHORTCUTS: usize = 1024;
/// Most things the user did that wait for the next step.
const MOST_EVENTS: usize = 10_000;
/// Most widgets inside one another that the interface is given: deeper ones would not be laid out
/// anyway, and walking up from each of thousands of them would make every frame quadratic.
const MOST_DEEP: usize = 64;

/// The widgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetClass {
    /// `ui.Panel`.
    Panel,
    /// `ui.VBox`.
    VBox,
    /// `ui.HBox`.
    HBox,
    /// `ui.Grid`.
    Grid,
    /// `ui.Label`.
    Label,
    /// `ui.Button`.
    Button,
    /// `ui.TextInput`.
    TextInput,
    /// `ui.TextArea`.
    TextArea,
    /// `ui.Checkbox`.
    Checkbox,
    /// `ui.Slider`.
    Slider,
    /// `ui.List`.
    List,
    /// `ui.Table`.
    Table,
    /// `ui.Tabs`.
    Tabs,
    /// `ui.ScrollView`.
    ScrollView,
    /// `ui.ImageView`.
    ImageView,
    /// `ui.ProgressBar`.
    ProgressBar,
    /// `ui.Dialog`.
    Dialog,
    /// `ui.Menu`.
    Menu,
    /// `ui.WebView`.
    WebView,
}

impl WidgetClass {
    /// All of them.
    pub const ALL: [WidgetClass; 19] = [
        WidgetClass::Panel,
        WidgetClass::VBox,
        WidgetClass::HBox,
        WidgetClass::Grid,
        WidgetClass::Label,
        WidgetClass::Button,
        WidgetClass::TextInput,
        WidgetClass::TextArea,
        WidgetClass::Checkbox,
        WidgetClass::Slider,
        WidgetClass::List,
        WidgetClass::Table,
        WidgetClass::Tabs,
        WidgetClass::ScrollView,
        WidgetClass::ImageView,
        WidgetClass::ProgressBar,
        WidgetClass::Dialog,
        WidgetClass::Menu,
        WidgetClass::WebView,
    ];

    /// The name of the class.
    pub fn name(self) -> &'static str {
        match self {
            WidgetClass::Panel => "Panel",
            WidgetClass::VBox => "VBox",
            WidgetClass::HBox => "HBox",
            WidgetClass::Grid => "Grid",
            WidgetClass::Label => "Label",
            WidgetClass::Button => "Button",
            WidgetClass::TextInput => "TextInput",
            WidgetClass::TextArea => "TextArea",
            WidgetClass::Checkbox => "Checkbox",
            WidgetClass::Slider => "Slider",
            WidgetClass::List => "List",
            WidgetClass::Table => "Table",
            WidgetClass::Tabs => "Tabs",
            WidgetClass::ScrollView => "ScrollView",
            WidgetClass::ImageView => "ImageView",
            WidgetClass::ProgressBar => "ProgressBar",
            WidgetClass::Dialog => "Dialog",
            WidgetClass::Menu => "Menu",
            WidgetClass::WebView => "WebView",
        }
    }

    fn widget(self) -> Widget {
        let none: [&str; 0] = [];
        match self {
            WidgetClass::Panel => Widget::panel(""),
            WidgetClass::VBox => Widget::vbox(),
            WidgetClass::HBox => Widget::hbox(),
            WidgetClass::Grid => Widget::grid(2),
            WidgetClass::Label => Widget::label(""),
            WidgetClass::Button => Widget::button(""),
            WidgetClass::TextInput => Widget::text_input(""),
            WidgetClass::TextArea => Widget::text_area(""),
            WidgetClass::Checkbox => Widget::checkbox("", false),
            WidgetClass::Slider => Widget::slider(0.0, 100.0, 0.0),
            WidgetClass::List => Widget::list(none),
            WidgetClass::Table => Widget::table(none, Vec::new()),
            WidgetClass::Tabs => Widget::tabs(),
            WidgetClass::ScrollView => Widget::scroll_view(),
            WidgetClass::ImageView => Widget::image_view(Framebuffer::new(0, 0)),
            WidgetClass::ProgressBar => Widget::progress_bar(0.0),
            WidgetClass::Dialog => Widget::dialog(""),
            WidgetClass::Menu => Widget::menu(none),
            WidgetClass::WebView => Widget::web_view(""),
        }
    }
}

/// The node of a widget.
#[derive(Debug)]
struct WidgetNode {
    class: WidgetClass,
}

impl NodeKind for WidgetNode {
    fn type_name(&self) -> &'static str {
        self.class.name()
    }
}

/// An attribute of a widget, other than its callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Property {
    /// `enabled`.
    Enabled,
    /// `focused`, which is read only.
    Focused,
    /// `grow`.
    Grow,
    /// `width`: `None`, cells or a percentage such as `"50%"`.
    Width,
    /// `height`.
    Height,
    /// `min_width`.
    MinWidth,
    /// `min_height`.
    MinHeight,
    /// `max_width`.
    MaxWidth,
    /// `max_height`.
    MaxHeight,
    /// `padding`: cells, `(vertical, horizontal)` or `(top, right, bottom, left)`.
    Padding,
    /// `margin`.
    Margin,
    /// `gap`.
    Gap,
    /// `align`: `"start"`, `"center"`, `"end"` or `"stretch"`.
    Align,
    /// `justify`.
    Justify,
    /// `align_self`.
    AlignSelf,
    /// `color` of the text.
    Color,
    /// `background`.
    Background,
    /// `border`: `"none"`, `"single"`, `"double"`, `"round"` or `"heavy"`.
    Border,
    /// `shadow`.
    Shadow,
    /// `title` of a panel or dialog.
    Title,
    /// `text` of a label, button, check box or field.
    Text,
    /// `value` of a control.
    Value,
    /// `checked`.
    Checked,
    /// `selected` row or page.
    Selected,
    /// `min` of a slider.
    Min,
    /// `max`.
    Max,
    /// `step`.
    Step,
    /// `placeholder`.
    Placeholder,
    /// `password`.
    Password,
    /// `wrap`.
    Wrap,
    /// `tab_indents` of a text area.
    TabIndents,
    /// `text_align` of a label: `"left"`, `"center"` or `"right"`.
    TextAlign,
    /// `items` of a list or menu.
    Items,
    /// `columns`: the number of a grid, the names of a table.
    Columns,
    /// `rows` of a table.
    Rows,
    /// `url` of a web view.
    Url,
    /// `loading`, which is read only.
    Loading,
    /// `shortcut` of a button or check box.
    Shortcut,
}

impl Property {
    /// All of them.
    pub const ALL: [Property; 38] = [
        Property::Enabled,
        Property::Focused,
        Property::Grow,
        Property::Width,
        Property::Height,
        Property::MinWidth,
        Property::MinHeight,
        Property::MaxWidth,
        Property::MaxHeight,
        Property::Padding,
        Property::Margin,
        Property::Gap,
        Property::Align,
        Property::Justify,
        Property::AlignSelf,
        Property::Color,
        Property::Background,
        Property::Border,
        Property::Shadow,
        Property::Title,
        Property::Text,
        Property::Value,
        Property::Checked,
        Property::Selected,
        Property::Min,
        Property::Max,
        Property::Step,
        Property::Placeholder,
        Property::Password,
        Property::Wrap,
        Property::TabIndents,
        Property::TextAlign,
        Property::Items,
        Property::Columns,
        Property::Rows,
        Property::Url,
        Property::Loading,
        Property::Shortcut,
    ];

    /// The name of the attribute.
    pub fn name(self) -> &'static str {
        match self {
            Property::Enabled => "enabled",
            Property::Focused => "focused",
            Property::Grow => "grow",
            Property::Width => "width",
            Property::Height => "height",
            Property::MinWidth => "min_width",
            Property::MinHeight => "min_height",
            Property::MaxWidth => "max_width",
            Property::MaxHeight => "max_height",
            Property::Padding => "padding",
            Property::Margin => "margin",
            Property::Gap => "gap",
            Property::Align => "align",
            Property::Justify => "justify",
            Property::AlignSelf => "align_self",
            Property::Color => "color",
            Property::Background => "background",
            Property::Border => "border",
            Property::Shadow => "shadow",
            Property::Title => "title",
            Property::Text => "text",
            Property::Value => "value",
            Property::Checked => "checked",
            Property::Selected => "selected",
            Property::Min => "min",
            Property::Max => "max",
            Property::Step => "step",
            Property::Placeholder => "placeholder",
            Property::Password => "password",
            Property::Wrap => "wrap",
            Property::TabIndents => "tab_indents",
            Property::TextAlign => "text_align",
            Property::Items => "items",
            Property::Columns => "columns",
            Property::Rows => "rows",
            Property::Url => "url",
            Property::Loading => "loading",
            Property::Shortcut => "shortcut",
        }
    }

    /// The property of an attribute name.
    pub fn from_name(name: &str) -> Option<Property> {
        Property::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Whether widgets of `class` have it.
    pub fn belongs(self, class: WidgetClass) -> bool {
        use Property as P;
        use WidgetClass as C;
        match self {
            P::Title => matches!(class, C::Panel | C::Dialog),
            P::Text => matches!(
                class,
                C::Label | C::Button | C::Checkbox | C::TextInput | C::TextArea
            ),
            P::Value => matches!(
                class,
                C::Checkbox
                    | C::Slider
                    | C::ProgressBar
                    | C::TextInput
                    | C::TextArea
                    | C::List
                    | C::Table
                    | C::Menu
                    | C::Tabs
            ),
            P::Checked => class == C::Checkbox,
            P::Selected => matches!(class, C::List | C::Table | C::Menu | C::Tabs),
            P::Min | P::Max | P::Step => class == C::Slider,
            P::Placeholder => matches!(class, C::TextInput | C::TextArea),
            P::Password => class == C::TextInput,
            P::Wrap => matches!(class, C::Label | C::TextArea),
            P::TabIndents => class == C::TextArea,
            P::TextAlign => class == C::Label,
            P::Items => matches!(class, C::List | C::Menu),
            P::Columns => matches!(class, C::Grid | C::Table),
            P::Rows => class == C::Table,
            P::Url | P::Loading => class == C::WebView,
            P::Shortcut => matches!(class, C::Button | C::Checkbox),
            _ => true,
        }
    }
}

/// The value of a [`Property`].
#[derive(Debug, Clone, PartialEq)]
pub enum UiValue {
    /// `None`.
    None,
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// Text.
    Str(String),
    /// A color.
    Color(Rgba),
    /// A tuple of integers: a `padding` or `margin`.
    Ints(Vec<i64>),
    /// A list of texts.
    Strs(Vec<String>),
    /// The items of a menu that have hints: `(label, hint)`.
    Pairs(Vec<(String, String)>),
    /// The rows of a table.
    Rows(Vec<Vec<String>>),
}

/// A function a widget calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Callback {
    /// `on_click()`.
    Click,
    /// `on_change(value)`.
    Change,
    /// `on_submit(text)`.
    Submit,
    /// `on_select(index)`.
    Select,
    /// `on_activate(index)`.
    Activate,
    /// `on_close()`.
    Close,
}

impl Callback {
    /// All of them.
    pub const ALL: [Callback; 6] = [
        Callback::Click,
        Callback::Change,
        Callback::Submit,
        Callback::Select,
        Callback::Activate,
        Callback::Close,
    ];

    /// The name of the attribute.
    pub fn name(self) -> &'static str {
        match self {
            Callback::Click => "on_click",
            Callback::Change => "on_change",
            Callback::Submit => "on_submit",
            Callback::Select => "on_select",
            Callback::Activate => "on_activate",
            Callback::Close => "on_close",
        }
    }

    /// The callback of an attribute name.
    pub fn from_name(name: &str) -> Option<Callback> {
        Callback::ALL.into_iter().find(|c| c.name() == name)
    }

    /// Whether widgets of `class` call it.
    pub fn belongs(self, class: WidgetClass) -> bool {
        use WidgetClass as C;
        match self {
            Callback::Click => class == C::Button,
            Callback::Change => matches!(
                class,
                C::Checkbox | C::Slider | C::TextInput | C::TextArea | C::Tabs | C::WebView
            ),
            Callback::Submit => class == C::TextInput,
            Callback::Select => matches!(class, C::List | C::Table),
            Callback::Activate => matches!(class, C::List | C::Table | C::Menu),
            Callback::Close => matches!(class, C::Dialog | C::Menu),
        }
    }
}

/// What the module keeps of one widget.
struct Entry {
    widget: WidgetId,
    class: WidgetClass,
    /// What the interface was last told.
    visible: bool,
    enabled: bool,
    /// The `enabled` of the script.
    usable: bool,
    /// What was set and the interface is not asked for.
    set: HashMap<Property, UiValue>,
    /// The title given with `add_tab`.
    title: Option<String>,
    callbacks: HashMap<Callback, WeakObj>,
    /// The picture of an image view, and the version of it that is shown.
    image: Option<(Image, u64)>,
    pending: Option<Pending>,
}

/// What a script asked for that the widget cannot show yet, such as a value past the end of its range
/// or a row that is not there, with what it shows instead. It is asked for again when what holds it
/// changes, unless the user has chosen something since.
#[derive(Debug, Clone, Copy)]
enum Pending {
    Number { asked: f64, shown: Option<f64> },
    Row { asked: usize, shown: Option<usize> },
}

/// Selects a row or a page, and keeps the wish if it cannot be had.
fn choose(ui: &mut Ui, entry: &mut Entry, index: Option<usize>) {
    ui.set_selected(entry.widget, index);
    let shown = ui.selected(entry.widget);
    entry.pending = index
        .filter(|&asked| shown != Some(asked))
        .map(|asked| Pending::Row { asked, shown });
}

/// The row that was asked for, if the widget still shows what it showed then.
fn waiting_row(ui: &Ui, entry: &Entry) -> Option<usize> {
    match entry.pending {
        Some(Pending::Row { asked, shown }) if ui.selected(entry.widget) == shown => Some(asked),
        _ => None,
    }
}

/// A shortcut of the program.
struct Keys {
    shortcut: Shortcut,
    name: String,
    function: Obj,
}

/// The interface of a run, if the program made one.
#[derive(Default)]
pub(crate) struct State {
    ui: Option<Ui>,
    widgets: BTreeMap<NodeId, Entry>,
    nodes: HashMap<WidgetId, NodeId>,
    /// The tree's revision when the widgets were last arranged.
    arranged: Option<u64>,
    /// What the user did and no function has been called for.
    events: VecDeque<UiEvent>,
    shortcuts: Vec<Keys>,
    theme: Option<&'static str>,
    keeps_focus_off: bool,
    /// A widget that asked for the focus and is not on screen yet.
    wanted: Option<NodeId>,
    /// The clipboard of the program as the interface last saw it.
    clipboard: String,
    /// Whether it has been said that widgets are nested too deeply.
    cut: bool,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State::default()
    }

    fn ui(&mut self) -> &mut Ui {
        let off = self.keeps_focus_off;
        let theme = self.theme;
        self.ui.get_or_insert_with(|| {
            let mut ui = Ui::new();
            ui.set_auto_focus(!off);
            if let Some(theme) = theme {
                ui.set_theme(theme_named(theme));
            }
            ui
        })
    }
}

fn theme_named(name: &str) -> Theme {
    match name {
        "light" => Theme::light(),
        "mono" => Theme::mono(),
        _ => Theme::dark(),
    }
}

/// The widgets whose nearest widget above is `node` (or that have none, for the root), in order, each
/// with whether the nodes between them are visible.
fn inside(tree: &Tree, widgets: &BTreeMap<NodeId, Entry>, node: NodeId) -> Vec<(NodeId, bool)> {
    let mut found = Vec::new();
    let mut pending: Vec<(NodeId, bool)> = tree
        .children(node)
        .iter()
        .rev()
        .map(|&c| (c, true))
        .collect();
    while let Some((id, seen)) = pending.pop() {
        if widgets.contains_key(&id) {
            found.push((id, seen));
        } else {
            let seen = seen && tree.visible(id);
            pending.extend(tree.children(id).iter().rev().map(|&c| (c, seen)));
        }
    }
    found
}

/// Arranges the widgets of the interface as their nodes are, if the tree changed.
fn arrange(e: &mut Engine) {
    let tree = &e.node.tree;
    let state = &mut e.ui;
    let Some(ui) = &mut state.ui else {
        return;
    };
    if state.arranged == Some(tree.revision()) {
        return;
    }
    state.arranged = Some(tree.revision());

    let gone: Vec<NodeId> = state
        .widgets
        .keys()
        .copied()
        .filter(|&id| !tree.contains(id))
        .collect();
    let gone: Vec<Entry> = gone
        .iter()
        .filter_map(|id| state.widgets.remove(id))
        .collect();

    let widgets = &state.widgets;
    // What each widget, and the screen, holds now.
    let mut shown = HashMap::new();
    let mut wanted: Vec<(WidgetId, Vec<WidgetId>)> = Vec::new();
    let root = ui.root();
    let holders = std::iter::once((root, tree.root()))
        .chain(widgets.iter().map(|(&node, entry)| (entry.widget, node)));
    let too_deep = |node: NodeId| {
        std::iter::successors(tree.parent(node), |&above| tree.parent(above))
            .filter(|above| widgets.contains_key(above))
            .nth(MOST_DEEP - 2)
            .is_some()
    };
    let mut cut = false;
    for (widget, node) in holders {
        let mut children = inside(tree, widgets, node);
        if !children.is_empty() && widgets.contains_key(&node) && too_deep(node) {
            cut = true;
            children.clear();
        }
        wanted.push((
            widget,
            children.iter().map(|(id, _)| widgets[id].widget).collect(),
        ));
        shown.extend(children);
    }
    if cut && !state.cut {
        state.cut = true;
        tracing::warn!("widgets nested more than {MOST_DEEP} deep are not shown");
    }
    // Before anything moves, so that a hidden dialog does not open where it is put.
    for (&node, entry) in &mut state.widgets {
        let visible = tree.visible(node) && shown.get(&node).copied().unwrap_or(true);
        if entry.visible != visible {
            entry.visible = visible;
            ui.set_visible(entry.widget, visible);
        }
        let enabled = entry.usable && !tree.is_paused(node);
        if entry.enabled != enabled {
            entry.enabled = enabled;
            ui.set_enabled(entry.widget, enabled);
        }
    }
    // The pages asked for that were not there, to be asked for again once they are.
    let waiting: Vec<(NodeId, usize)> = state
        .widgets
        .iter()
        .filter(|(_, entry)| entry.class == WidgetClass::Tabs)
        .filter_map(|(&node, entry)| Some((node, waiting_row(ui, entry)?)))
        .collect();
    for entry in &gone {
        ui.set_children(entry.widget, &[]);
    }
    // First what leaves, so that nothing is refused for being above its new holder.
    for (widget, children) in &wanted {
        let children: HashSet<&WidgetId> = children.iter().collect();
        let kept: Vec<WidgetId> = ui
            .children(*widget)
            .into_iter()
            .filter(|c| children.contains(c))
            .collect();
        ui.set_children(*widget, &kept);
    }
    for (widget, children) in &wanted {
        ui.set_children(*widget, children);
    }
    for entry in &gone {
        ui.remove(entry.widget);
        state.nodes.remove(&entry.widget);
    }

    for (&node, entry) in &state.widgets {
        let title = entry.title.as_deref().unwrap_or_else(|| tree.name(node));
        ui.set_tab_title(entry.widget, title);
    }
    for (node, asked) in waiting {
        if let Some(entry) = state.widgets.get_mut(&node) {
            choose(ui, entry, Some(asked));
        }
    }
}

/// The page of tabs that is selected depends on the pages being in them: before it is read or
/// written they are put there. Nothing else waits for that, so that making many widgets stays cheap.
fn arrange_pages(e: &mut Engine, node: NodeId, property: Property) {
    let tabs =
        e.ui.widgets
            .get(&node)
            .is_some_and(|entry| entry.class == WidgetClass::Tabs);
    if tabs && matches!(property, Property::Selected | Property::Value) {
        arrange(e);
    }
}

/// Arranges the widgets, lays them out on the screen and gives the focus to what asked for it.
fn lay_out(e: &mut Engine) {
    arrange(e);
    let size = (e.screen.screen.cols(), e.screen.screen.rows());
    let tree = &e.node.tree;
    let state = &mut e.ui;
    let Some(ui) = &mut state.ui else {
        return;
    };
    if let Some(node) = state.wanted
        && tree.is_inside_tree(node)
        && let Some(entry) = state.widgets.get(&node)
    {
        ui.set_focus(Some(entry.widget));
        state.wanted = None;
    }
    if size.0 > 0 && size.1 > 0 {
        ui.layout(size.0, size.1);
    }
}

/// Takes what the interface saw the user do; a dialog that closed hides its node.
fn collect_events(e: &mut Engine) {
    let state = &mut e.ui;
    let Some(ui) = &mut state.ui else {
        return;
    };
    for event in ui.take_events() {
        // What the user chooses is what stays.
        if let UiEvent::Change(widget) | UiEvent::Select(widget, _) = event
            && let Some(node) = state.nodes.get(&widget)
            && let Some(entry) = state.widgets.get_mut(node)
        {
            entry.pending = None;
        }
        if let UiEvent::Close(widget) = event
            && let Some(&node) = state.nodes.get(&widget)
            && let Some(entry) = state.widgets.get_mut(&node)
            && entry.class == WidgetClass::Dialog
        {
            entry.visible = false;
            e.node.tree.set_visible(node, false);
        }
        // A call for a change says what is there now: one is enough for several in a row.
        let again = matches!(event, UiEvent::Change(_)) && state.events.back() == Some(&event);
        if !again && state.events.len() < MOST_EVENTS {
            state.events.push_back(event);
        }
    }
}

/// Gives an event to the interface; true if it used it, and then the game does not see it.
pub(crate) fn handle(shared: &Shared, event: &Event) -> bool {
    if shared.with(|e| e.ui.ui.is_none()) {
        return false;
    }
    let clipboard = crate::input::clipboard_get(shared);
    let (used, cut) = shared.with(|e| {
        lay_out(e);
        let state = &mut e.ui;
        let Some(ui) = &mut state.ui else {
            return (false, None);
        };
        // What the program put in the clipboard can be pasted, and what a field cuts goes to it.
        if state.clipboard != clipboard {
            ui.set_clipboard(clipboard.clone());
            state.clipboard = clipboard;
        }
        let used = ui.handle(event);
        let cut = (ui.clipboard() != state.clipboard).then(|| ui.clipboard().to_string());
        if let Some(cut) = &cut {
            state.clipboard.clone_from(cut);
        }
        collect_events(e);
        (used, cut)
    });
    if let Some(cut) = cut {
        crate::input::clipboard_set(shared, &cut);
    }
    used
}

/// The function of an event: a shortcut's, which the engine holds, or a widget's, which its object
/// does.
enum Function {
    Held(Obj),
    Kept(WeakObj),
}

/// What to call for something the user did.
fn call_for(e: &mut Engine, event: &UiEvent) -> Option<(Function, Vec<Arg>)> {
    let state = &e.ui;
    let index = |n: usize| vec![Arg::Int(i64::try_from(n).unwrap_or(i64::MAX))];
    let (widget, callback, args) = match event {
        UiEvent::Click(w) => (*w, Callback::Click, Vec::new()),
        UiEvent::Change(w) => (*w, Callback::Change, Vec::new()),
        UiEvent::Submit(w) => (*w, Callback::Submit, Vec::new()),
        UiEvent::Select(w, n) => (*w, Callback::Select, index(*n)),
        UiEvent::Activate(w, n) => (*w, Callback::Activate, index(*n)),
        UiEvent::Close(w) => (*w, Callback::Close, Vec::new()),
        UiEvent::Shortcut(name) => {
            let keys = state.shortcuts.iter().find(|k| k.name == *name)?;
            return Some((Function::Held(keys.function.clone()), Vec::new()));
        }
    };
    let node = *state.nodes.get(&widget)?;
    let entry = state.widgets.get(&node)?;
    // What happened to a widget that has been taken away since calls nothing, and nothing can be
    // done any more with one that has been hidden or turned off.
    let tree = &e.node.tree;
    let action = matches!(
        callback,
        Callback::Click | Callback::Submit | Callback::Activate
    );
    let usable = entry.usable && tree.is_visible(node) && !tree.is_paused(node);
    // Queued to be freed, by itself or with what holds it.
    let leaving = std::iter::successors(Some(node), |&n| tree.parent(n)).any(|n| tree.is_queued(n));
    if !tree.is_inside_tree(node) || leaving || action && !usable {
        return None;
    }
    let weak = entry.callbacks.get(&callback)?.clone();
    // What it is set to now goes with the change.
    let args = match (callback, &state.ui) {
        (Callback::Change | Callback::Submit, Some(ui)) => {
            let property = match entry.class {
                WidgetClass::WebView => Property::Url,
                _ => Property::Value,
            };
            match read(ui, entry, property) {
                UiValue::Bool(v) => vec![Arg::Bool(v)],
                UiValue::Int(v) => vec![Arg::Int(v)],
                UiValue::Float(v) => vec![Arg::Float(v)],
                UiValue::Str(v) => vec![Arg::Str(v)],
                _ => vec![Arg::None],
            }
        }
        _ => args,
    };
    Some((Function::Kept(weak), args))
}

/// Calls the script's functions for what the user did in the interface, once per step. After one that
/// fails, the rest wait for the next step.
pub(crate) fn step(
    shared: &Shared,
    host: &mut dyn ScriptHost,
) -> std::result::Result<(), ScriptError> {
    shared.with(collect_events);
    // Only what had happened by now: what the functions themselves cause waits for the next step.
    let waiting = shared.with(|e| e.ui.events.len());
    for _ in 0..waiting {
        if crate::app::quitting(shared) {
            break;
        }
        let call = shared.with(|e| {
            let event = e.ui.events.pop_front()?;
            call_for(e, &event)
        });
        let Some((function, args)) = call else {
            continue;
        };
        let function = match function {
            Function::Held(function) => Some(function),
            Function::Kept(weak) => host.upgrade(&weak),
        };
        if let Some(function) = function {
            host.call(&function, &args)?;
        }
    }
    Ok(())
}

/// Lays the interface out before drawing, with the pictures as they are now.
pub(crate) fn layout(shared: &Shared) {
    shared.with(|e| {
        let state = &mut e.ui;
        if let Some(ui) = &mut state.ui {
            for entry in state.widgets.values_mut() {
                if let Some((image, shown)) = &mut entry.image
                    && image.version() != *shown
                {
                    *shown = image.version();
                    ui.set_image(entry.widget, (*image.pixels()).clone());
                }
            }
        }
        lay_out(e);
    });
}

/// Draws the interface over the composed grid: on the screen, which may be smaller than the
/// terminal, and with the terminal's colors.
pub(crate) fn draw(shared: &Shared, grid: &mut CellGrid) {
    shared.with(|e| {
        lay_out(e);
        let depth = e.screen.depth();
        let (left, top) = e.screen.offset();
        let (cols, rows) = (e.screen.screen.cols(), e.screen.screen.rows());
        let state = &mut e.ui;
        let Some(ui) = &mut state.ui else {
            return;
        };
        if depth == ColorDepth::Mono && state.theme.is_none() && *ui.theme() != Theme::mono() {
            ui.set_theme(Theme::mono());
        }
        if (cols, rows) == (grid.cols(), grid.rows()) {
            ui.draw(grid);
        } else {
            let mut screen = CellGrid::new(cols, rows);
            let cells = || (0..rows).flat_map(|row| (0..cols).map(move |col| (col, row)));
            for (col, row) in cells() {
                if let Some(&cell) = grid.get(col.saturating_add(left), row.saturating_add(top)) {
                    screen.set(col, row, cell);
                }
            }
            ui.draw(&mut screen);
            for (col, row) in cells() {
                if let Some(&cell) = screen.get(col, row) {
                    grid.set(col.saturating_add(left), row.saturating_add(top), cell);
                }
            }
        }
        reduce(grid, depth);
        collect_events(e);
    });
}

/// Turns exact colors, which only the interface has left, into those of the terminal.
fn reduce(grid: &mut CellGrid, depth: ColorDepth) {
    let palette = match depth {
        ColorDepth::TrueColor => return,
        ColorDepth::Palette256 => Palette::xterm256(),
        ColorDepth::Ansi16 => Palette::ansi16(),
        ColorDepth::Mono => Palette::mono(),
    };
    let near = |color: Color| match color {
        Color::Rgb(r, g, b) => palette.code(palette.nearest(Rgba::rgb(r, g, b))),
        other => other,
    };
    for row in 0..grid.rows() {
        for col in 0..grid.cols() {
            if let Some(&cell) = grid.get(col, row) {
                let mut reduced = cell;
                reduced.style.fg = near(cell.style.fg);
                reduced.style.bg = near(cell.style.bg);
                if reduced != cell {
                    grid.set(col, row, reduced);
                }
            }
        }
    }
}

/// The window closed: keys and buttons that were down are forgotten, and the shortcuts with them.
pub(crate) fn window_closed(shared: &Shared) {
    let shortcuts = shared.with(|e| {
        if let Some(ui) = &mut e.ui.ui {
            ui.handle(&Event::FocusLost);
            for keys in &e.ui.shortcuts {
                ui.remove_shortcut(&keys.name);
            }
            drop(ui.take_events());
        }
        e.ui.events.clear();
        std::mem::take(&mut e.ui.shortcuts)
    });
    drop(shortcuts);
}

/// Makes a detached widget for a script class called `class`; without a `name`, it is called like its
/// class. It is a node: [`crate::node::add`] puts it in others and on the screen.
pub fn create(
    shared: &Shared,
    kind: WidgetClass,
    class: &str,
    name: Option<&str>,
) -> Rc<NodeHandle> {
    let handle = node::create(shared, class, name, WidgetNode { class: kind });
    let id = handle.id();
    shared.with(|e| {
        let widget = e.ui.ui().create(kind.widget());
        let entry = Entry {
            widget,
            class: kind,
            visible: true,
            enabled: true,
            usable: true,
            set: HashMap::new(),
            title: None,
            callbacks: HashMap::new(),
            image: None,
            pending: None,
        };
        e.ui.widgets.insert(id, entry);
        e.ui.nodes.insert(widget, id);
        e.ui.arranged = None;
    });
    handle
}

/// The class of a node, if it is a widget.
pub fn class(shared: &Shared, node: NodeId) -> Option<WidgetClass> {
    shared.with(|e| e.node.tree.get::<WidgetNode>(node).map(|w| w.class))
}

fn missing(tree: &Tree, node: NodeId, name: &str) -> ApiError {
    ApiError::type_error(format!("a {} has no {name}", tree.type_name(node)))
}

fn entry_of<'a>(
    state: &'a mut State,
    tree: &Tree,
    node: NodeId,
    name: &str,
    has: impl FnOnce(WidgetClass) -> bool,
) -> ApiResult<(&'a mut Ui, &'a mut Entry)> {
    match (&mut state.ui, state.widgets.get_mut(&node)) {
        (Some(ui), Some(entry)) if tree.contains(node) && has(entry.class) => Ok((ui, entry)),
        _ => Err(missing(tree, node, name)),
    }
}

/// What a property reads as. The entry has the property.
fn read(ui: &Ui, entry: &Entry, property: Property) -> UiValue {
    use Property as P;
    use WidgetClass as C;
    let id = entry.widget;
    let text = || UiValue::Str(ui.text(id).unwrap_or_default().to_string());
    let selected = || {
        ui.selected(id)
            .and_then(|n| i64::try_from(n).ok())
            .map_or(UiValue::None, UiValue::Int)
    };
    let number = || UiValue::Float(ui.number(id).unwrap_or_default());
    let stored = |otherwise: UiValue| entry.set.get(&property).cloned().unwrap_or(otherwise);
    match property {
        P::Enabled => UiValue::Bool(entry.usable),
        P::Focused => UiValue::Bool(ui.focus() == Some(id)),
        P::Title | P::Text | P::Url => text(),
        P::Loading => UiValue::Bool(ui.is_loading(id)),
        P::Checked => UiValue::Bool(ui.checked(id).unwrap_or_default()),
        P::Value => match entry.class {
            C::Checkbox => UiValue::Bool(ui.checked(id).unwrap_or_default()),
            C::Slider | C::ProgressBar => number(),
            C::TextInput | C::TextArea => text(),
            _ => selected(),
        },
        P::Selected => selected(),
        P::Grow => stored(UiValue::Float(0.0)),
        P::Margin | P::Gap => stored(UiValue::Int(0)),
        P::Shadow => stored(UiValue::Bool(matches!(entry.class, C::Dialog | C::Menu))),
        P::Min => stored(UiValue::Float(0.0)),
        P::Max => stored(UiValue::Float(100.0)),
        P::Password | P::TabIndents => stored(UiValue::Bool(false)),
        P::Wrap => stored(UiValue::Bool(true)),
        P::TextAlign => stored(UiValue::Str("left".into())),
        P::Placeholder => stored(UiValue::Str(String::new())),
        P::Items | P::Rows => stored(UiValue::Strs(Vec::new())),
        P::Columns => stored(match entry.class {
            C::Grid => UiValue::Int(2),
            _ => UiValue::Strs(Vec::new()),
        }),
        _ => stored(UiValue::None),
    }
}

/// Reads a property of a widget.
pub fn get(shared: &Shared, node: NodeId, property: Property) -> ApiResult<UiValue> {
    shared.with(|e| {
        // Only the focus depends on where things are on the screen.
        if property == Property::Focused {
            lay_out(e);
        }
        arrange_pages(e, node, property);
        let (ui, entry) = entry_of(&mut e.ui, &e.node.tree, node, property.name(), |c| {
            property.belongs(c)
        })?;
        Ok(read(ui, entry, property))
    })
}

fn wrong(property: Property, wanted: &str) -> ApiError {
    ApiError::type_error(format!("{} must be {wanted}", property.name()))
}

fn boolean(property: Property, value: &UiValue) -> ApiResult<bool> {
    match value {
        UiValue::Bool(v) => Ok(*v),
        _ => Err(wrong(property, "a bool")),
    }
}

fn number(property: Property, value: &UiValue) -> ApiResult<f64> {
    let v = match value {
        UiValue::Int(v) => *v as f64,
        UiValue::Float(v) => *v,
        _ => return Err(wrong(property, "a number")),
    };
    if v.is_finite() {
        Ok(v)
    } else {
        Err(ApiError::value(format!(
            "{} must be a finite number",
            property.name()
        )))
    }
}

fn text_of(property: Property, value: &UiValue) -> ApiResult<&str> {
    match value {
        UiValue::Str(v) => Ok(v),
        _ => Err(wrong(property, "a str")),
    }
}

/// A count of cells.
fn cells(property: Property, value: i64) -> ApiResult<u16> {
    if value < 0 {
        return Err(ApiError::value(format!(
            "{} cannot be negative",
            property.name()
        )));
    }
    Ok(value.min(MOST_CELLS) as u16)
}

fn size(property: Property, value: &UiValue) -> ApiResult<Size> {
    let bad = || {
        wrong(
            property,
            "None, a number of cells or a percentage such as \"50%\"",
        )
    };
    match value {
        UiValue::None => Ok(Size::Auto),
        UiValue::Int(v) => Ok(Size::Cells(cells(property, *v)?)),
        UiValue::Str(text) => text
            .strip_suffix('%')
            .and_then(|n| n.trim().parse::<f32>().ok())
            .filter(|p| p.is_finite() && *p >= 0.0)
            .map(Size::Percent)
            .ok_or_else(|| {
                ApiError::value(format!(
                    "{}: {text:?} is not a percentage such as \"50%\"",
                    property.name()
                ))
            }),
        _ => Err(bad()),
    }
}

fn edges(property: Property, value: &UiValue) -> ApiResult<Edges> {
    let bad = || {
        wrong(
            property,
            "cells, (vertical, horizontal) or (top, right, bottom, left)",
        )
    };
    match value {
        UiValue::Int(v) => Ok(Edges::from(cells(property, *v)?)),
        UiValue::Ints(sides) => match *sides.as_slice() {
            [v, h] => Ok(Edges::from((cells(property, v)?, cells(property, h)?))),
            [top, right, bottom, left] => Ok(Edges {
                top: cells(property, top)?,
                right: cells(property, right)?,
                bottom: cells(property, bottom)?,
                left: cells(property, left)?,
            }),
            _ => Err(bad()),
        },
        _ => Err(bad()),
    }
}

fn align(property: Property, value: &UiValue) -> ApiResult<Option<Align>> {
    if *value == UiValue::None {
        return Ok(None);
    }
    match text_of(property, value)? {
        "start" => Ok(Some(Align::Start)),
        "center" => Ok(Some(Align::Center)),
        "end" => Ok(Some(Align::End)),
        "stretch" => Ok(Some(Align::Stretch)),
        other => Err(ApiError::value(format!(
            "{} must be \"start\", \"center\", \"end\" or \"stretch\", not {other:?}",
            property.name()
        ))),
    }
}

fn color(property: Property, value: &UiValue) -> ApiResult<Option<Color>> {
    match value {
        UiValue::None => Ok(None),
        UiValue::Color(c) => Ok(Some(Color::Rgb(c.r, c.g, c.b))),
        _ => Err(wrong(property, "a color or None")),
    }
}

fn index(property: Property, value: &UiValue) -> ApiResult<Option<usize>> {
    match value {
        UiValue::None => Ok(None),
        UiValue::Int(v) => usize::try_from(*v)
            .map(Some)
            .map_err(|_| ApiError::index(format!("{}: {v} is out of range", property.name()))),
        _ => Err(wrong(property, "an index or None")),
    }
}

fn few(property: Property, count: usize, most: usize) -> ApiResult<()> {
    if count > most {
        return Err(ApiError::value(format!(
            "{}: at most {most} of them",
            property.name()
        )));
    }
    Ok(())
}

fn texts(property: Property, value: &UiValue, most: usize) -> ApiResult<Vec<String>> {
    match value {
        UiValue::Strs(v) => {
            few(property, v.len(), most)?;
            Ok(v.clone())
        }
        _ => Err(wrong(property, "a list of str")),
    }
}

/// Changes a slider's ends, step or value.
fn slide(ui: &mut Ui, entry: &mut Entry, property: Property, value: f64) {
    let kept = |p: Property, otherwise: f64| match entry.set.get(&p) {
        Some(UiValue::Float(v)) => *v,
        _ => otherwise,
    };
    let (mut min, mut max) = (kept(Property::Min, 0.0), kept(Property::Max, 100.0));
    let mut step = match entry.set.get(&Property::Step) {
        Some(UiValue::Float(v)) => Some(*v),
        _ => None,
    };
    let shown = ui.number(entry.widget);
    // The value asked for before, if it could not be had and the slider was not moved since.
    let asked = match entry.pending {
        Some(Pending::Number { asked, shown: then }) if then == shown => Some(asked),
        _ => None,
    };
    let mut current = asked.or(shown).unwrap_or(min);
    match property {
        // The other end gives way.
        Property::Min => (min, max) = (value, max.max(value)),
        Property::Max => (min, max) = (min.min(value), value),
        Property::Step => step = Some(value.max(0.0)),
        _ => current = value,
    }
    entry.set.insert(Property::Min, UiValue::Float(min));
    entry.set.insert(Property::Max, UiValue::Float(max));
    if let Some(step) = step {
        entry.set.insert(Property::Step, UiValue::Float(step));
    }
    if property == Property::Value {
        ui.set_number(entry.widget, current);
    } else {
        ui.set_range(entry.widget, min, max, current, step);
    }
    let shown = ui.number(entry.widget);
    let wished = property == Property::Value || asked.is_some();
    entry.pending = (wished && shown != Some(current)).then_some(Pending::Number {
        asked: current,
        shown,
    });
}

/// Writes a property of a widget. A web view's `url` needs `network = true` under `[permissions]`, and
/// reaches this computer and the local network only with `local_network = true` there too.
pub fn set(shared: &Shared, node: NodeId, property: Property, value: UiValue) -> ApiResult<()> {
    use Property as P;
    use WidgetClass as C;
    if matches!(property, P::Focused | P::Loading) {
        return Err(ApiError::type_error(format!(
            "{} is read only",
            property.name()
        )));
    }
    let value = &value;
    shared.with(|e| {
        arrange_pages(e, node, property);
        let network = e.project.manifest.permissions.network;
        let local_network = e.project.manifest.permissions.local_network;
        let depth = e.screen.depth();
        let sextants = e.screen.caps_of_mosaic();
        let (ui, entry) = entry_of(&mut e.ui, &e.node.tree, node, property.name(), |c| {
            property.belongs(c)
        })?;
        let id = entry.widget;
        // What is kept to be read back, if the interface is not asked for it.
        let mut keep = Some(value.clone());
        // Whether the widgets have to be arranged again.
        let mut rearrange = false;
        match property {
            P::Enabled => {
                entry.usable = boolean(property, value)?;
                rearrange = true;
                keep = None;
            }
            P::Focused | P::Loading => {}
            P::Grow => {
                let grow = number(property, value)?.clamp(0.0, 1.0e6) as f32;
                if let Some(layout) = ui.layout_mut(id) {
                    layout.grow = grow;
                }
            }
            P::Width | P::Height | P::MinWidth | P::MinHeight | P::MaxWidth | P::MaxHeight => {
                let size = size(property, value)?;
                if let Some(layout) = ui.layout_mut(id) {
                    *match property {
                        P::Width => &mut layout.width,
                        P::Height => &mut layout.height,
                        P::MinWidth => &mut layout.min_width,
                        P::MinHeight => &mut layout.min_height,
                        P::MaxWidth => &mut layout.max_width,
                        _ => &mut layout.max_height,
                    } = size;
                }
            }
            P::Padding => {
                let padding = match value {
                    UiValue::None => None,
                    _ => Some(edges(property, value)?),
                };
                if let Some(layout) = ui.layout_mut(id) {
                    layout.padding = padding;
                }
            }
            P::Margin => {
                let margin = edges(property, value)?;
                if let Some(layout) = ui.layout_mut(id) {
                    layout.margin = margin;
                }
            }
            P::Gap => {
                let UiValue::Int(gap) = *value else {
                    return Err(wrong(property, "a number of cells"));
                };
                let gap = cells(property, gap)?;
                if let Some(layout) = ui.layout_mut(id) {
                    layout.gap = gap;
                }
            }
            P::Align | P::Justify | P::AlignSelf => {
                let align = align(property, value)?;
                if let Some(layout) = ui.layout_mut(id) {
                    *match property {
                        P::Align => &mut layout.align,
                        P::Justify => &mut layout.justify,
                        _ => &mut layout.align_self,
                    } = align;
                }
            }
            P::Color => ui.set_color(id, color(property, value)?),
            P::Background => ui.set_background(id, color(property, value)?),
            P::Border => {
                let border = match value {
                    UiValue::None => None,
                    _ => {
                        let name = text_of(property, value)?;
                        Some(Border::from_name(name).ok_or_else(|| {
                            ApiError::value(format!(
                                "border must be \"none\", \"single\", \"double\", \"round\" or \
                                 \"heavy\", not {name:?}"
                            ))
                        })?)
                    }
                };
                ui.set_border(id, border);
            }
            P::Shadow => ui.set_shadow(id, boolean(property, value)?),
            P::Title | P::Text => {
                ui.set_text(id, text_of(property, value)?);
                keep = None;
            }
            P::Value => {
                keep = None;
                match entry.class {
                    C::Checkbox => ui.set_checked(id, boolean(property, value)?),
                    C::Slider => slide(ui, entry, property, number(property, value)?),
                    C::ProgressBar => ui.set_number(id, number(property, value)?),
                    C::TextInput | C::TextArea => ui.set_text(id, text_of(property, value)?),
                    _ => choose(ui, entry, index(property, value)?),
                }
            }
            P::Checked => {
                keep = None;
                ui.set_checked(id, boolean(property, value)?);
            }
            P::Selected => {
                keep = None;
                choose(ui, entry, index(property, value)?);
            }
            P::Min | P::Max | P::Step => {
                keep = None;
                slide(ui, entry, property, number(property, value)?);
            }
            P::Placeholder => ui.set_placeholder(id, text_of(property, value)?),
            P::Password => ui.set_password(id, boolean(property, value)?),
            P::Wrap => ui.set_wrap(id, boolean(property, value)?),
            P::TabIndents => ui.set_tab_indents(id, boolean(property, value)?),
            P::TextAlign => {
                let align = match text_of(property, value)? {
                    "left" => Align::Start,
                    "center" => Align::Center,
                    "right" => Align::End,
                    other => {
                        return Err(ApiError::value(format!(
                            "text_align must be \"left\", \"center\" or \"right\", not {other:?}"
                        )));
                    }
                };
                ui.set_text_align(id, align);
            }
            P::Items => {
                let waiting = waiting_row(ui, entry);
                match (entry.class, value) {
                    (C::Menu, UiValue::Pairs(pairs)) => {
                        few(property, pairs.len(), MOST_ITEMS)?;
                        ui.set_menu_items(
                            id,
                            pairs.iter().map(|(label, hint)| MenuItem {
                                label: label.clone(),
                                hint: hint.clone(),
                            }),
                        );
                    }
                    (C::Menu, _) => {
                        ui.set_menu_items(id, texts(property, value, MOST_ITEMS)?);
                    }
                    _ => ui.set_items(id, texts(property, value, MOST_ITEMS)?),
                }
                if let Some(asked) = waiting {
                    choose(ui, entry, Some(asked));
                }
            }
            P::Columns => match (entry.class, value) {
                (C::Grid, UiValue::Int(n)) => {
                    let columns = (*n).clamp(1, 256) as u16;
                    ui.set_grid_columns(id, columns);
                    keep = Some(UiValue::Int(i64::from(columns)));
                }
                (C::Grid, _) => return Err(wrong(property, "a number")),
                _ => ui.set_table_columns(id, texts(property, value, MOST_COLUMNS)?),
            },
            P::Rows => {
                let rows = match value {
                    UiValue::Rows(rows) => rows.clone(),
                    // An empty list says nothing of what its items would be.
                    UiValue::Strs(v) if v.is_empty() => Vec::new(),
                    _ => return Err(wrong(property, "a list of rows of str")),
                };
                few(property, rows.len(), MOST_ITEMS)?;
                if rows.iter().any(|row| row.len() > MOST_COLUMNS) {
                    return Err(ApiError::value("rows: too many columns"));
                }
                let waiting = waiting_row(ui, entry);
                ui.set_table_rows(id, rows);
                if let Some(asked) = waiting {
                    choose(ui, entry, Some(asked));
                }
            }
            P::Url => {
                keep = None;
                let url = text_of(property, value)?;
                if !url.is_empty() && !network {
                    return Err(ApiError::permission(
                        "ui.WebView: a program that shows web pages must say `network = true` \
                         under [permissions] in its tern.toml",
                    ));
                }
                if ui.has_web_surface(id) {
                    ui.set_text(id, url);
                } else if url.is_empty() {
                    ui.set_text(id, "");
                } else {
                    let config = te_web::Config {
                        depth,
                        mode: Mode::Half,
                        sextants: sextants.0,
                        octants: sextants.1,
                        // The program chose the address, not the user.
                        public_only: !local_network,
                        ..te_web::Config::embedded()
                    };
                    let browser = te_web::Browser::new(config);
                    ui.set_web_surface(id, url, Box::new(browser));
                }
            }
            P::Shortcut => {
                let keys = match value {
                    UiValue::None => None,
                    _ => {
                        let keys = text_of(property, value)?;
                        known(keys)?;
                        Some(keys.to_string())
                    }
                };
                ui.set_shortcut(id, keys);
            }
        }
        if let Some(value) = keep {
            entry.set.insert(property, value);
        }
        if rearrange {
            e.ui.arranged = None;
        }
        Ok(())
    })
}

/// `ImageView.image`.
pub fn image(shared: &Shared, node: NodeId) -> ApiResult<Option<Image>> {
    shared.with(|e| {
        let (_, entry) = entry_of(&mut e.ui, &e.node.tree, node, "image", |c| {
            c == WidgetClass::ImageView
        })?;
        Ok(entry.image.as_ref().map(|(image, _)| image.clone()))
    })
}

/// `ImageView.image = img`, shown scaled to fit, with half blocks.
pub fn set_image(shared: &Shared, node: NodeId, image: Option<Image>) -> ApiResult<()> {
    let old = shared.with(|e| {
        let (ui, entry) = entry_of(&mut e.ui, &e.node.tree, node, "image", |c| {
            c == WidgetClass::ImageView
        })?;
        let pixels = image
            .as_ref()
            .map_or_else(|| Framebuffer::new(0, 0), |i| (*i.pixels()).clone());
        ui.set_image(entry.widget, pixels);
        let shown = image.map(|image| {
            let version = image.version();
            (image, version)
        });
        Ok::<_, ApiError>(std::mem::replace(&mut entry.image, shown))
    })?;
    drop(old);
    Ok(())
}

/// The function a widget calls for `callback`, if one was given and its object is alive.
pub fn callback(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    node: NodeId,
    callback: Callback,
) -> ApiResult<Option<Obj>> {
    let weak = shared.with(|e| {
        let (_, entry) = entry_of(&mut e.ui, &e.node.tree, node, callback.name(), |c| {
            callback.belongs(c)
        })?;
        Ok::<_, ApiError>(entry.callbacks.get(&callback).cloned())
    })?;
    Ok(weak.and_then(|weak| host.upgrade(&weak)))
}

/// `widget.on_click = fn` and the others, with the widget's script object, which keeps the function
/// alive. `None` removes it.
pub fn set_callback(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    (node, object): (NodeId, &Obj),
    callback: Callback,
    function: Option<Obj>,
) -> ApiResult<()> {
    shared.with(|e| {
        entry_of(&mut e.ui, &e.node.tree, node, callback.name(), |c| {
            callback.belongs(c)
        })
        .map(|_| ())
    })?;
    let weak = function.as_ref().map(|f| host.downgrade(f));
    if let Some(function) = &function {
        host.keep(object, function);
    }
    let old = shared.with(|e| {
        let entry = e.ui.widgets.get_mut(&node)?;
        match weak {
            Some(weak) => entry.callbacks.insert(callback, weak),
            None => entry.callbacks.remove(&callback),
        }
    });
    if let Some(old) = old.and_then(|weak| host.upgrade(&weak)) {
        host.unkeep(object, &old);
    }
    Ok(())
}

/// `tabs.add_tab(title, page)`: [`crate::node::add`] with the title of the page.
pub fn add_tab(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    (tabs, tabs_object): (NodeId, &Obj),
    title: &str,
    (page, page_object): (NodeId, &Obj),
) -> Result<()> {
    shared.with(|e| {
        entry_of(&mut e.ui, &e.node.tree, tabs, "add_tab", |c| {
            c == WidgetClass::Tabs
        })?;
        let (ui, entry) = entry_of(&mut e.ui, &e.node.tree, page, "add_tab", |_| true)
            .map_err(|_| ApiError::type_error("Tabs.add_tab: the page must be a widget"))?;
        entry.title = Some(title.to_string());
        ui.set_tab_title(entry.widget, title);
        Ok::<_, ApiError>(())
    })?;
    node::add(shared, host, (tabs, tabs_object), (page, page_object))
}

/// `widget.focus()`: it takes the keyboard, now or when it comes on screen.
pub fn focus(shared: &Shared, node: NodeId) -> ApiResult<()> {
    shared.with(|e| {
        entry_of(&mut e.ui, &e.node.tree, node, "focus", |_| true)?;
        e.ui.wanted = Some(node);
        lay_out(e);
        Ok(())
    })
}

fn known(keys: &str) -> ApiResult<Shortcut> {
    Shortcut::parse(keys)
        .ok_or_else(|| ApiError::value(format!("unknown keys for a shortcut: {keys:?}")))
}

/// `te.ui.shortcut(keys, fn)`: calls `fn` when the keys, such as `"ctrl+s"`, are pressed and no widget
/// used them. It replaces the one of the same keys; the shortcuts are forgotten when the window closes.
pub fn shortcut(shared: &Shared, keys: &str, function: Obj) -> ApiResult<()> {
    let shortcut = known(keys)?;
    // Asked first: a function that is not kept must not be dropped inside the borrow.
    let full = shared.with(|e| {
        e.ui.shortcuts.len() >= MOST_SHORTCUTS
            && e.ui.shortcuts.iter().all(|k| k.shortcut != shortcut)
    });
    if full {
        return Err(ApiError::value("te.ui.shortcut: too many shortcuts"));
    }
    let old = shared.with(|e| {
        let state = &mut e.ui;
        let old = state
            .shortcuts
            .iter()
            .position(|k| k.shortcut == shortcut)
            .map(|at| state.shortcuts.remove(at));
        state.ui().add_shortcut(keys, keys);
        state.shortcuts.push(Keys {
            shortcut,
            name: keys.to_string(),
            function,
        });
        old
    });
    drop(old);
    Ok(())
}

/// `te.ui.remove_shortcut(keys)`.
pub fn remove_shortcut(shared: &Shared, keys: &str) -> ApiResult<()> {
    let shortcut = known(keys)?;
    let old = shared.with(|e| {
        let state = &mut e.ui;
        if let Some(ui) = &mut state.ui {
            ui.remove_shortcut(keys);
        }
        state
            .shortcuts
            .iter()
            .position(|k| k.shortcut == shortcut)
            .map(|at| state.shortcuts.remove(at))
    });
    drop(old);
    Ok(())
}

/// `te.ui.theme`: `"dark"`, `"light"` or `"mono"`.
pub fn theme(shared: &Shared) -> &'static str {
    shared.with(|e| {
        e.ui.theme.unwrap_or_else(|| {
            if e.screen.depth() == ColorDepth::Mono {
                "mono"
            } else {
                "dark"
            }
        })
    })
}

/// `te.ui.theme = name`.
pub fn set_theme(shared: &Shared, name: &str) -> ApiResult<()> {
    let name = ["dark", "light", "mono"]
        .into_iter()
        .find(|&known| known == name)
        .ok_or_else(|| {
            ApiError::value(format!(
                "te.ui.theme must be \"dark\", \"light\" or \"mono\", not {name:?}"
            ))
        })?;
    shared.with(|e| {
        e.ui.theme = Some(name);
        if let Some(ui) = &mut e.ui.ui {
            ui.set_theme(theme_named(name));
        }
    });
    Ok(())
}

/// `te.ui.auto_focus`: whether the first control takes the keyboard by itself (yes, unless a game turns
/// it off to keep its arrows).
pub fn auto_focus(shared: &Shared) -> bool {
    shared.with(|e| !e.ui.keeps_focus_off)
}

/// `te.ui.auto_focus = on`.
pub fn set_auto_focus(shared: &Shared, on: bool) {
    shared.with(|e| {
        e.ui.keeps_focus_off = !on;
        if let Some(ui) = &mut e.ui.ui {
            ui.set_auto_focus(on);
        }
    });
}
