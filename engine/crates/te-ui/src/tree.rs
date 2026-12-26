//! [`Ui`]: the widgets on screen, and how a program reads and changes them.

use std::collections::HashSet;
use std::time::Instant;

use te_core::cell::Color;
use te_core::input::Key;
use te_gfx::Framebuffer;

use crate::canvas::Rect;
use crate::events::{Shortcut, UiEvent};
use crate::theme::{Border, Theme};
use crate::web::{Web, WebSurface};
use crate::widget::{Align, Kind, Layout, MenuItem, Picture, Props, Range, Rows, Widget};

/// A widget of a [`Ui`]. It stays valid until the widget is removed, and is never given to another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId {
    index: u32,
    generation: u32,
}

/// What a widget is set to, for [`Ui::value`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A check box.
    Bool(bool),
    /// A slider or progress bar.
    Number(f64),
    /// A label, button, text field or web view.
    Text(String),
    /// The selected row of a list, menu or table, or the selected page of tabs.
    Index(Option<usize>),
}

/// A widget in the tree.
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub props: Props,
    pub parent: Option<WidgetId>,
    pub children: Vec<WidgetId>,
    /// Where it was laid out, on screen.
    pub rect: Rect,
    /// The part of the screen it may draw on.
    pub clip: Rect,
}

#[derive(Debug, Clone, Default)]
struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// The interface: a tree of widgets, the focus, and what the user did with them.
#[derive(Debug)]
pub struct Ui {
    slots: Vec<Slot>,
    free: Vec<u32>,
    root: WidgetId,
    pub(crate) theme: Theme,
    /// Screen size in cells of the last layout.
    pub(crate) size: (u16, u16),
    /// The widgets changed since the last layout.
    pub(crate) dirty: bool,
    pub(crate) focus: Option<WidgetId>,
    /// The focus changed: scroll views have to show it.
    pub(crate) reveal_focus: bool,
    /// The keyboard moved inside the focused widget: scroll views have to show its current row.
    pub(crate) reveal_line: bool,
    pub(crate) auto_focus: bool,
    pub(crate) hover: Option<WidgetId>,
    /// Keys that are down, and whether the interface used them.
    pub(crate) keys: Vec<(Key, bool)>,
    /// Mouse buttons that are down with a press the interface used, one bit each.
    pub(crate) buttons_used: u8,
    /// The same for presses left to the game.
    pub(crate) buttons_free: u8,
    /// The widget on which the left button went down.
    pub(crate) pressed: Option<WidgetId>,
    /// It went down on that widget's scroll bar.
    pub(crate) on_bar: bool,
    pub(crate) pointer: (i32, i32),
    /// The visible dialog on top, which takes all the input.
    pub(crate) modal: Option<WidgetId>,
    /// Shown dialogs, the one opened last at the end: it is on top.
    pub(crate) stack: Vec<WidgetId>,
    /// For each open dialog, what had the focus when it opened.
    pub(crate) returns: Vec<(WidgetId, WidgetId)>,
    /// Visible widgets in drawing order.
    pub(crate) order: Vec<WidgetId>,
    pub(crate) events: Vec<UiEvent>,
    pub(crate) shortcuts: Vec<(Shortcut, String)>,
    pub(crate) clipboard: String,
    /// The last click on a row, to tell a double click.
    pub(crate) last_click: Option<(WidgetId, usize, Instant)>,
}

impl Default for Ui {
    fn default() -> Self {
        Ui::new()
    }
}

impl Ui {
    /// An interface with an empty root that fills the screen and stacks its children downwards.
    pub fn new() -> Ui {
        let mut ui = Ui {
            slots: Vec::new(),
            free: Vec::new(),
            root: WidgetId {
                index: 0,
                generation: 0,
            },
            theme: Theme::default(),
            // Keys can arrive before the first frame: until the screen is known, a common size is assumed.
            size: (80, 24),
            dirty: true,
            focus: None,
            reveal_focus: false,
            reveal_line: false,
            auto_focus: true,
            hover: None,
            keys: Vec::new(),
            buttons_used: 0,
            buttons_free: 0,
            pressed: None,
            on_bar: false,
            pointer: (-1, -1),
            modal: None,
            stack: Vec::new(),
            returns: Vec::new(),
            order: Vec::new(),
            events: Vec::new(),
            shortcuts: Vec::new(),
            clipboard: String::new(),
            last_click: None,
        };
        ui.root = ui.insert(Widget::vbox().props, None);
        ui
    }

    /// The widget that holds all the others (`app.root`).
    pub fn root(&self) -> WidgetId {
        self.root
    }

    fn insert(&mut self, props: Props, parent: Option<WidgetId>) -> WidgetId {
        let node = Node {
            props,
            parent,
            children: Vec::new(),
            rect: Rect::default(),
            clip: Rect::default(),
        };
        let index = match self.free.pop() {
            Some(index) => index,
            None => {
                self.slots.push(Slot::default());
                (self.slots.len() - 1) as u32
            }
        };
        let slot = &mut self.slots[index as usize];
        slot.node = Some(node);
        WidgetId {
            index,
            generation: slot.generation,
        }
    }

    pub(crate) fn node(&self, id: WidgetId) -> Option<&Node> {
        let slot = self.slots.get(id.index as usize)?;
        slot.node
            .as_ref()
            .filter(|_| slot.generation == id.generation)
    }

    pub(crate) fn node_mut(&mut self, id: WidgetId) -> Option<&mut Node> {
        let slot = self.slots.get_mut(id.index as usize)?;
        slot.node
            .as_mut()
            .filter(|_| slot.generation == id.generation)
    }

    pub(crate) fn kind(&self, id: WidgetId) -> Option<&Kind> {
        self.node(id).map(|n| &n.props.kind)
    }

    pub(crate) fn kind_mut(&mut self, id: WidgetId) -> Option<&mut Kind> {
        self.node_mut(id).map(|n| &mut n.props.kind)
    }

    /// Changes a widget and marks the layout as old.
    fn change<T>(&mut self, id: WidgetId, f: impl FnOnce(&mut Node) -> T) -> Option<T> {
        let out = self.node_mut(id).map(f);
        self.dirty |= out.is_some();
        out
    }

    /// Adds `widget` and its children under `parent`, and returns its id. If `parent` is no longer there,
    /// it goes under the root.
    pub fn add(&mut self, parent: WidgetId, widget: Widget) -> WidgetId {
        let parent = if self.node(parent).is_some() {
            parent
        } else {
            self.root
        };
        let added = self.build(Some(parent), widget);
        self.shown_within(added);
        added
    }

    /// Makes `widget` and its children without putting them anywhere: they keep what they are set to and
    /// are not seen until [`Ui::set_children`] puts them under something that is on screen.
    pub fn create(&mut self, widget: Widget) -> WidgetId {
        self.build(None, widget)
    }

    fn build(&mut self, parent: Option<WidgetId>, widget: Widget) -> WidgetId {
        let added = self.insert(widget.props, parent);
        if let Some(node) = parent.and_then(|parent| self.node_mut(parent)) {
            node.children.push(added);
        }
        // Without recursion, so that no depth of nesting overflows the stack.
        let mut todo: Vec<(WidgetId, Widget)> = widget
            .children
            .into_iter()
            .rev()
            .map(|child| (added, child))
            .collect();
        while let Some((parent, widget)) = todo.pop() {
            let id = self.insert(widget.props, Some(parent));
            if let Some(node) = self.node_mut(parent) {
                node.children.push(id);
            }
            todo.extend(widget.children.into_iter().rev().map(|child| (id, child)));
        }
        self.dirty = true;
        added
    }

    /// Puts the dialogs of a subtree that has just come on screen on top of the others, in tree order.
    fn shown_within(&mut self, id: WidgetId) {
        let mut todo = vec![id];
        while let Some(id) = todo.pop() {
            self.opened(id);
            if let Some(node) = self.node(id) {
                todo.extend(node.children.iter().rev());
            }
        }
    }

    /// Makes `children`, in that order, what `parent` contains. Those that it contained and are not among
    /// them stay, loose, with what they are set to; those that were elsewhere are moved. The root, a
    /// widget that holds `parent` and one that is gone are left out.
    pub fn set_children(&mut self, parent: WidgetId, children: &[WidgetId]) {
        let Some(node) = self.node(parent) else {
            return;
        };
        let old = node.children.clone();
        let above: HashSet<WidgetId> =
            std::iter::successors(Some(parent), |&id| self.parent(id)).collect();
        let mut seen = HashSet::new();
        let new: Vec<WidgetId> = children
            .iter()
            .copied()
            .filter(|&c| c != self.root && self.exists(c) && !above.contains(&c) && seen.insert(c))
            .collect();
        if old == new {
            return;
        }
        let shown = match self.kind(parent) {
            Some(Kind::Tabs { selected, .. }) => old.get(*selected).copied(),
            _ => None,
        };
        let before: HashSet<WidgetId> = old.iter().copied().collect();
        for &child in &old {
            if !seen.contains(&child)
                && let Some(node) = self.node_mut(child)
            {
                node.parent = None;
            }
        }
        for &child in &new {
            if let Some(other) = self.parent(child).filter(|&p| p != parent) {
                let kept: Vec<WidgetId> = self
                    .children(other)
                    .into_iter()
                    .filter(|&c| c != child)
                    .collect();
                self.set_children(other, &kept);
            }
            if let Some(node) = self.node_mut(child) {
                node.parent = Some(parent);
            }
        }
        if let Some(node) = self.node_mut(parent) {
            node.children.clone_from(&new);
        }
        self.retitle(parent, shown);
        for &child in new.iter().filter(|c| !before.contains(c)) {
            self.shown_within(child);
        }
        self.dirty = true;
    }

    /// Gives tabs the titles of their pages, keeping `shown` as the page on screen if it is one.
    fn retitle(&mut self, tabs: WidgetId, shown: Option<WidgetId>) {
        if !matches!(self.kind(tabs), Some(Kind::Tabs { .. })) {
            return;
        }
        let pages = self.children(tabs);
        let new: Vec<String> = pages
            .iter()
            .map(|&page| {
                self.node(page)
                    .map_or_else(String::new, |n| n.props.tab_title.clone())
            })
            .collect();
        let position = shown.and_then(|shown| pages.iter().position(|&p| p == shown));
        if let Some(Kind::Tabs { titles, selected }) = self.kind_mut(tabs) {
            *selected = position.unwrap_or((*selected).min(new.len().saturating_sub(1)));
            *titles = new;
        }
        self.dirty = true;
    }

    /// The title of a page of tabs.
    pub fn set_tab_title(&mut self, page: WidgetId, title: impl Into<String>) {
        let title = title.into();
        let Some(node) = self.node_mut(page) else {
            return;
        };
        if node.props.tab_title == title {
            return;
        }
        node.props.tab_title = title;
        if let Some(tabs) = self.parent(page) {
            let shown = match self.kind(tabs) {
                Some(Kind::Tabs { selected, .. }) => self.children(tabs).get(*selected).copied(),
                _ => None,
            };
            self.retitle(tabs, shown);
        }
    }

    /// Puts a dialog that was just shown on top of the others.
    fn opened(&mut self, id: WidgetId) {
        // A loose dialog opens when it is put on screen.
        if !std::iter::successors(Some(id), |&id| self.parent(id)).any(|id| id == self.root) {
            return;
        }
        if self
            .node(id)
            .is_some_and(|n| n.props.visible && matches!(n.props.kind, Kind::Dialog { .. }))
        {
            self.stack.retain(|&d| d != id);
            self.stack.push(id);
            self.remember_focus(id);
            if let Some(Kind::Dialog { offset, .. }) = self.kind_mut(id) {
                *offset = 0;
            }
        }
    }

    /// Keeps what has the focus outside `dialog`, to give it back when the dialog closes.
    pub(crate) fn remember_focus(&mut self, dialog: WidgetId) {
        if let Some(focus) = self.focus
            && !self.is_inside(focus, dialog)
            && !self.returns.iter().any(|&(d, _)| d == dialog)
        {
            self.returns.push((dialog, focus));
        }
    }

    /// Adds a page with its title to tabs made with [`Widget::tabs`].
    pub fn add_tab(&mut self, tabs: WidgetId, title: impl Into<String>, page: Widget) -> WidgetId {
        let title = title.into();
        self.change(tabs, |node| {
            if let Kind::Tabs { titles, .. } = &mut node.props.kind {
                titles.resize(node.children.len(), String::new());
                titles.push(title.clone());
            }
        });
        let added = self.add(tabs, page);
        if let Some(node) = self.node_mut(added) {
            node.props.tab_title = title;
        }
        added
    }

    /// Removes a widget and everything in it. The root cannot be removed.
    pub fn remove(&mut self, id: WidgetId) {
        if id == self.root {
            return;
        }
        let Some(node) = self.node(id) else { return };
        let (parent, position) = match node.parent {
            Some(parent) => {
                let position = self
                    .node(parent)
                    .and_then(|p| p.children.iter().position(|&c| c == id));
                (Some(parent), position)
            }
            None => (None, None),
        };
        if let (Some(parent), Some(position)) = (parent, position)
            && let Some(node) = self.node_mut(parent)
        {
            node.children.remove(position);
            if let Kind::Tabs { titles, selected } = &mut node.props.kind
                && position < titles.len()
            {
                titles.remove(position);
                // The same page stays on screen.
                if position < *selected {
                    *selected -= 1;
                }
                *selected = (*selected).min(titles.len().saturating_sub(1));
            }
        }
        let mut gone = vec![id];
        while let Some(id) = gone.pop() {
            let Some(node) = self.node(id) else { continue };
            gone.extend_from_slice(&node.children);
            let slot = &mut self.slots[id.index as usize];
            slot.node = None;
            slot.generation = slot.generation.wrapping_add(1);
            self.free.push(id.index);
        }
        self.focus = self.focus.filter(|&f| self.exists(f));
        let mut stack = std::mem::take(&mut self.stack);
        stack.retain(|&d| self.exists(d));
        self.stack = stack;
        self.dirty = true;
    }

    /// Removes the children of a widget.
    pub fn clear_children(&mut self, id: WidgetId) {
        for child in self.children(id) {
            self.remove(child);
        }
    }

    /// `true` while the widget has not been removed.
    pub fn exists(&self, id: WidgetId) -> bool {
        self.node(id).is_some()
    }

    /// The widget that contains this one.
    pub fn parent(&self, id: WidgetId) -> Option<WidgetId> {
        self.node(id)?.parent
    }

    /// The widgets inside this one, in order.
    pub fn children(&self, id: WidgetId) -> Vec<WidgetId> {
        self.node(id).map_or_else(Vec::new, |n| n.children.clone())
    }

    /// The first widget called `name`, going down the tree.
    pub fn find(&self, name: &str) -> Option<WidgetId> {
        self.find_in(self.root, name)
    }

    /// The first widget called `name` in `from` or below it (`panel.find(name)`).
    pub fn find_in(&self, from: WidgetId, name: &str) -> Option<WidgetId> {
        let mut todo = vec![from];
        while let Some(id) = todo.pop() {
            let Some(node) = self.node(id) else { continue };
            if node.props.name.as_deref() == Some(name) {
                return Some(id);
            }
            todo.extend(node.children.iter().rev());
        }
        None
    }

    /// The name given to a widget.
    pub fn name(&self, id: WidgetId) -> Option<&str> {
        self.node(id)?.props.name.as_deref()
    }

    /// Where a widget was at the last layout: empty if it has not been laid out or is hidden.
    pub fn rect(&self, id: WidgetId) -> Rect {
        self.node(id).map_or_else(Rect::default, |n| n.rect)
    }

    /// The theme (`ui.theme`).
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Changes the theme.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.dirty = true;
    }

    /// The flexbox-like properties of a widget, to change them.
    pub fn layout_mut(&mut self, id: WidgetId) -> Option<&mut Layout> {
        self.dirty = true;
        self.node_mut(id).map(|n| &mut n.props.layout)
    }

    /// The text of a label, button, check box, text field, web view, panel or dialog.
    pub fn text(&self, id: WidgetId) -> Option<&str> {
        let node = self.node(id)?;
        Some(match &node.props.kind {
            Kind::Label { text, .. } => text,
            Kind::Button { label } | Kind::Checkbox { label, .. } => label,
            Kind::Input { editor, .. } | Kind::Area { editor, .. } => editor.text(),
            Kind::Web(web) => &web.url,
            Kind::Panel | Kind::Dialog { .. } => &node.props.title,
            _ => return None,
        })
    }

    /// Changes what [`Ui::text`] reads. It emits no event. A web view goes to that address.
    pub fn set_text(&mut self, id: WidgetId, value: &str) {
        // Going to a page changes nothing in the layout.
        if let Some(Kind::Web(web)) = self.kind_mut(id) {
            // Without a browser the address is the contents, and may need more room.
            let resized = !web.has_surface() && web.url != value;
            web.open(value);
            self.dirty |= resized;
            return;
        }
        // A program that writes the same text every frame neither lays out again nor moves a cursor.
        if self.text(id) == Some(value) {
            return;
        }
        self.change(id, |node| match &mut node.props.kind {
            Kind::Label { text, .. } => *text = value.to_string(),
            Kind::Button { label } | Kind::Checkbox { label, .. } => *label = value.to_string(),
            Kind::Input { editor, .. } | Kind::Area { editor, .. } => editor.set_text(value),
            Kind::Panel | Kind::Dialog { .. } => node.props.title = value.to_string(),
            _ => {}
        });
    }

    /// Whether the page of a web view, or something it needs, is still on its way.
    pub fn is_loading(&self, id: WidgetId) -> bool {
        match self.kind(id) {
            Some(Kind::Web(web)) => web.surface().is_some_and(|s| s.busy()),
            _ => false,
        }
    }

    /// Whether a check box is ticked.
    pub fn checked(&self, id: WidgetId) -> Option<bool> {
        match self.kind(id)? {
            Kind::Checkbox { checked, .. } => Some(*checked),
            _ => None,
        }
    }

    /// Ticks or unticks a check box.
    pub fn set_checked(&mut self, id: WidgetId, on: bool) {
        self.change(id, |node| {
            if let Kind::Checkbox { checked, .. } = &mut node.props.kind {
                *checked = on;
            }
        });
    }

    /// The value of a slider or progress bar.
    pub fn number(&self, id: WidgetId) -> Option<f64> {
        match self.kind(id)? {
            Kind::Slider(range) => Some(range.value),
            Kind::Progress { value, .. } => Some(*value),
            _ => None,
        }
    }

    /// Sets a slider (to its nearest step) or a progress bar (from 0 to 1).
    pub fn set_number(&mut self, id: WidgetId, number: f64) {
        self.change(id, |node| match &mut node.props.kind {
            Kind::Slider(range) => {
                range.set(number);
            }
            Kind::Progress { value, .. } if !number.is_nan() => *value = number.clamp(0.0, 1.0),
            _ => {}
        });
    }

    /// The selected row of a list, menu or table, or the selected page of tabs.
    pub fn selected(&self, id: WidgetId) -> Option<usize> {
        match self.kind(id)? {
            Kind::List { rows, .. } | Kind::Menu { rows, .. } | Kind::Table { rows, .. } => {
                rows.selected
            }
            Kind::Tabs { titles, selected } => (!titles.is_empty()).then_some(*selected),
            _ => None,
        }
    }

    /// Selects a row or a page. A number past the end selects the last one.
    pub fn set_selected(&mut self, id: WidgetId, index: Option<usize>) {
        self.change(id, |node| {
            let (rows, count) = match &mut node.props.kind {
                Kind::List { items, rows } => (rows, items.len()),
                Kind::Menu { items, rows } => (rows, items.len()),
                Kind::Table { cells, rows, .. } => (rows, cells.len()),
                Kind::Tabs { titles, selected } => {
                    if let Some(index) = index {
                        *selected = index.min(titles.len().saturating_sub(1));
                    }
                    return;
                }
                _ => return,
            };
            let before = rows.selected;
            rows.selected = index.filter(|_| count > 0).map(|i| i.min(count - 1));
            // The same selection again leaves what the wheel scrolled to.
            rows.follow |= rows.selected != before;
        });
    }

    /// The items of a list.
    pub fn items(&self, id: WidgetId) -> &[String] {
        match self.kind(id) {
            Some(Kind::List { items, .. }) => items,
            _ => &[],
        }
    }

    /// Replaces the items of a list. The selection stays on the same row number.
    pub fn set_items<S: Into<String>>(&mut self, id: WidgetId, new: impl IntoIterator<Item = S>) {
        self.change(id, |node| {
            if let Kind::List { items, rows } = &mut node.props.kind {
                *items = new.into_iter().map(Into::into).collect();
                keep_selection(rows, items.len());
            }
        });
    }

    /// Replaces the entries of a menu.
    pub fn set_menu_items<S: Into<MenuItem>>(
        &mut self,
        id: WidgetId,
        new: impl IntoIterator<Item = S>,
    ) {
        self.change(id, |node| {
            if let Kind::Menu { items, rows } = &mut node.props.kind {
                *items = new.into_iter().map(Into::into).collect();
                keep_selection(rows, items.len());
            }
        });
    }

    /// Replaces the rows of a table.
    pub fn set_table_rows(&mut self, id: WidgetId, new: Vec<Vec<String>>) {
        self.change(id, |node| {
            if let Kind::Table { cells, rows, .. } = &mut node.props.kind {
                *cells = new;
                keep_selection(rows, cells.len());
            }
        });
    }

    /// Replaces the picture of an image view.
    pub fn set_image(&mut self, id: WidgetId, picture: Framebuffer) {
        self.change(id, |node| {
            if let Kind::Image(shown) = &mut node.props.kind {
                *shown = Picture::new(picture);
            }
        });
    }

    /// The lines around a panel, dialog or menu; `None` leaves them to the theme.
    pub fn set_border(&mut self, id: WidgetId, border: Option<Border>) {
        self.change(id, |node| node.props.border = border);
    }

    /// Whether a panel, dialog or menu casts a shadow (when the theme has them).
    pub fn set_shadow(&mut self, id: WidgetId, shadow: bool) {
        self.change(id, |node| node.props.shadow = shadow);
    }

    /// The color of its text; `None` is the theme's.
    pub fn set_color(&mut self, id: WidgetId, color: Option<Color>) {
        self.change(id, |node| node.props.color = color);
    }

    /// The color behind it; `None` is the theme's.
    pub fn set_background(&mut self, id: WidgetId, color: Option<Color>) {
        self.change(id, |node| node.props.background = color);
    }

    /// Where the text of a label goes in its width.
    pub fn set_text_align(&mut self, id: WidgetId, align: Align) {
        self.change(id, |node| node.props.text_align = align);
    }

    /// Keys that press this button or tick this box from anywhere.
    pub fn set_shortcut(&mut self, id: WidgetId, keys: Option<String>) {
        self.change(id, |node| node.props.shortcut = keys);
    }

    /// The grey text of an empty field.
    pub fn set_placeholder(&mut self, id: WidgetId, text: &str) {
        self.change(id, |node| {
            if let Kind::Input { placeholder, .. } | Kind::Area { placeholder, .. } =
                &mut node.props.kind
            {
                text.clone_into(placeholder);
            }
        });
    }

    /// Whether a line of input shows dots instead of what is written.
    pub fn set_password(&mut self, id: WidgetId, on: bool) {
        self.change(id, |node| {
            if let Kind::Input { password, .. } = &mut node.props.kind {
                *password = on;
            }
        });
    }

    /// Whether a label or text area continues long lines below.
    pub fn set_wrap(&mut self, id: WidgetId, on: bool) {
        self.change(id, |node| {
            if let Kind::Label { wrap, .. } | Kind::Area { wrap, .. } = &mut node.props.kind {
                *wrap = on;
            }
        });
    }

    /// Whether Tab indents in a text area instead of moving the focus.
    pub fn set_tab_indents(&mut self, id: WidgetId, on: bool) {
        self.change(id, |node| {
            if let Kind::Area { tab_indents, .. } = &mut node.props.kind {
                *tab_indents = on;
            }
        });
    }

    /// The ends of a slider and how much a key moves it (`None`: a step that suits them). The value stays
    /// as near as it can.
    pub fn set_range(&mut self, id: WidgetId, min: f64, max: f64, value: f64, step: Option<f64>) {
        self.change(id, |node| {
            if let Kind::Slider(range) = &mut node.props.kind {
                *range = Range::new(min, max, value);
                if let Some(step) = step.filter(|s| s.is_finite() && *s >= 0.0) {
                    range.step = step;
                    range.set(value);
                }
            }
        });
    }

    /// The number of columns of a grid.
    pub fn set_grid_columns(&mut self, id: WidgetId, number: u16) {
        self.change(id, |node| {
            if let Kind::Grid { columns } = &mut node.props.kind {
                *columns = number.clamp(1, 256);
            }
        });
    }

    /// Replaces the names of the columns of a table.
    pub fn set_table_columns(&mut self, id: WidgetId, names: Vec<String>) {
        self.change(id, |node| {
            if let Kind::Table { columns, .. } = &mut node.props.kind {
                *columns = names;
            }
        });
    }

    /// Puts a browser in a web view and takes it to `url`. From then on [`Ui::set_text`] takes it
    /// elsewhere.
    pub fn set_web_surface(&mut self, id: WidgetId, url: &str, surface: Box<dyn WebSurface>) {
        self.change(id, |node| {
            if let Kind::Web(web) = &mut node.props.kind {
                *web = Web::with(url.to_string(), surface);
            }
        });
    }

    /// Whether a web view has a browser in it.
    pub fn has_web_surface(&self, id: WidgetId) -> bool {
        matches!(self.kind(id), Some(Kind::Web(web)) if web.has_surface())
    }

    /// What the widget is set to.
    pub fn value(&self, id: WidgetId) -> Option<Value> {
        match self.kind(id)? {
            Kind::Checkbox { checked, .. } => Some(Value::Bool(*checked)),
            Kind::Slider(_) | Kind::Progress { .. } => self.number(id).map(Value::Number),
            Kind::List { .. } | Kind::Menu { .. } | Kind::Table { .. } | Kind::Tabs { .. } => {
                Some(Value::Index(self.selected(id)))
            }
            _ => self.text(id).map(|t| Value::Text(t.to_string())),
        }
    }

    /// Sets the widget. A value of the wrong kind changes nothing.
    pub fn set_value(&mut self, id: WidgetId, value: Value) {
        match value {
            Value::Bool(on) => self.set_checked(id, on),
            Value::Number(number) => self.set_number(id, number),
            Value::Text(text) => self.set_text(id, &text),
            Value::Index(index) => self.set_selected(id, index),
        }
    }

    /// Shows or hides a widget (and what it contains).
    pub fn set_visible(&mut self, id: WidgetId, visible: bool) {
        if self.node(id).is_some_and(|n| n.props.visible == visible) {
            return;
        }
        self.change(id, |node| node.props.visible = visible);
        if visible {
            self.opened(id);
        } else {
            self.stack.retain(|&d| d != id);
        }
    }

    /// `true` unless the widget was hidden. A shown widget inside a hidden one is not on screen.
    pub fn is_visible(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| n.props.visible)
    }

    /// Lets a widget (and what it contains) be used, or not.
    pub fn set_enabled(&mut self, id: WidgetId, enabled: bool) {
        self.change(id, |node| node.props.enabled = enabled);
    }

    /// The widget the keyboard writes to.
    pub fn focus(&self) -> Option<WidgetId> {
        self.focus
    }

    /// The dialog a widget is in, or is.
    fn dialog_of(&self, id: WidgetId) -> Option<WidgetId> {
        let mut at = Some(id);
        while let Some(id) = at {
            if matches!(self.kind(id), Some(Kind::Dialog { .. })) {
                return Some(id);
            }
            at = self.parent(id);
        }
        None
    }

    /// Gives a widget the keyboard focus, or takes it away. A widget that cannot have it is ignored at
    /// the next layout.
    pub fn set_focus(&mut self, id: Option<WidgetId>) {
        let id = id.filter(|&id| self.exists(id));
        match id.map(|id| (id, self.dialog_of(id))) {
            Some((_, Some(dialog))) => self.remember_focus(dialog),
            // The program chose what is behind the dialogs: that is what they give back.
            Some((id, None)) => self.returns.iter_mut().for_each(|r| r.1 = id),
            None => self.returns.clear(),
        }
        self.focus = id;
        self.reveal_focus = true;
        self.dirty = true;
    }

    /// Whether the first widget that can takes the focus when nothing has it (yes, unless told not to,
    /// which suits a game whose interface only takes the keyboard after Tab or a click).
    pub fn set_auto_focus(&mut self, on: bool) {
        self.auto_focus = on;
        self.dirty = true;
    }

    /// The widget under the mouse pointer.
    pub fn hovered(&self) -> Option<WidgetId> {
        self.hover.filter(|&id| self.exists(id))
    }

    /// Makes [`UiEvent::Shortcut`] with `name` whenever `keys` are pressed, such as `"ctrl+s"`. Returns
    /// `false` if the keys are not understood.
    pub fn add_shortcut(&mut self, keys: &str, name: impl Into<String>) -> bool {
        let Some(shortcut) = Shortcut::parse(keys) else {
            return false;
        };
        self.shortcuts.retain(|(s, _)| *s != shortcut);
        self.shortcuts.push((shortcut, name.into()));
        true
    }

    /// Forgets a shortcut.
    pub fn remove_shortcut(&mut self, keys: &str) {
        let shortcut = Shortcut::parse(keys);
        self.shortcuts.retain(|(s, _)| Some(*s) != shortcut);
    }

    /// What the user did since the last call, in order.
    pub fn take_events(&mut self) -> Vec<UiEvent> {
        std::mem::take(&mut self.events)
    }

    /// The text last cut or copied in a field.
    pub fn clipboard(&self) -> &str {
        &self.clipboard
    }

    /// Sets what Ctrl+V writes.
    pub fn set_clipboard(&mut self, text: impl Into<String>) {
        self.clipboard = text.into();
    }
}

/// After the rows changed, keeps the selected row number if there still is one.
fn keep_selection(rows: &mut Rows, count: usize) {
    let before = rows.selected;
    rows.selected = match rows.selected {
        _ if count == 0 => None,
        Some(selected) => Some(selected.min(count - 1)),
        None => Some(0),
    };
    rows.follow |= rows.selected != before;
}
