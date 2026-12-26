//! What the user does: keys, mouse, focus and shortcuts.

use std::sync::Arc;
use std::time::{Duration, Instant};

use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};

use crate::canvas::Rect;
use crate::draw::{tab_row, track_width};
use crate::editor::KeyUse;
use crate::text::text_width;
use crate::tree::{Ui, WidgetId};
use crate::widget::{Kind, Rows};

/// Two clicks on the same row within this time activate it.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Rows or lines that one notch of the wheel scrolls.
const WHEEL: i32 = 3;

/// Where a scroll bar is and how much it hides.
struct Bar {
    column: i32,
    top: i32,
    height: i32,
    /// Rows that do not fit.
    hidden: usize,
}

/// Something the user did with a widget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    /// A button was pressed (`on_click`).
    Click(WidgetId),
    /// A check box, slider, text field or tab was changed (`on_change`).
    Change(WidgetId),
    /// Enter was pressed in a text input (`on_submit`).
    Submit(WidgetId),
    /// Another row of a list or table was selected (`on_select`).
    Select(WidgetId, usize),
    /// A row of a list, table or menu was chosen with Enter, a double click or, in a menu, one click.
    Activate(WidgetId, usize),
    /// Esc on a menu, or on a dialog, which also hides it.
    Close(WidgetId),
    /// The keys of a shortcut added with [`Ui::add_shortcut`] were pressed.
    Shortcut(String),
}

/// A key with its modifiers, such as Ctrl+S or F2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Shortcut {
    /// The key.
    pub key: Key,
    /// With Ctrl.
    pub ctrl: bool,
    /// With Alt.
    pub alt: bool,
    /// With Shift.
    pub shift: bool,
}

impl Shortcut {
    /// Reads `"ctrl+s"`, `"alt+enter"`, `"ctrl+shift+n"`, `"f2"` or `"q"`. Key names are those of the
    /// input functions.
    pub fn parse(text: &str) -> Option<Shortcut> {
        let mut shortcut = Shortcut {
            key: Key::Other,
            ctrl: false,
            alt: false,
            shift: false,
        };
        let mut rest = text;
        loop {
            let lower = rest.to_ascii_lowercase();
            if lower.starts_with("ctrl+") {
                shortcut.ctrl = true;
                rest = &rest[5..];
            } else if lower.starts_with("alt+") {
                shortcut.alt = true;
                rest = &rest[4..];
            } else if lower.starts_with("shift+") {
                shortcut.shift = true;
                rest = &rest[6..];
            } else {
                break;
            }
        }
        shortcut.key = Key::from_name(rest)?;
        Some(shortcut)
    }

    /// Whether the event is this shortcut. Shift only counts when the shortcut asks for it or the key is
    /// not a character.
    pub fn matches(self, event: &KeyEvent) -> bool {
        event.key == self.key
            && event.ctrl == self.ctrl
            && event.alt == self.alt
            && (event.shift == self.shift || (!self.shift && matches!(self.key, Key::Char(_))))
    }

    /// Whether it can be typed by accident while writing text.
    fn is_plain(self) -> bool {
        !self.ctrl && !self.alt && !matches!(self.key, Key::F(_))
    }
}

impl Ui {
    /// Takes in one input event. Returns `true` if the interface used it, so that a game behind it
    /// should not. The release of a key or button goes where its press went.
    pub fn handle(&mut self, event: &Event) -> bool {
        match event {
            Event::Key(key) => {
                let used = self.key(key);
                self.follow_key(key, used)
            }
            Event::Mouse(mouse) => {
                let used = self.mouse(*mouse);
                self.follow_button(mouse.kind, used)
            }
            Event::Resize { cols, rows } => {
                self.layout(*cols, *rows);
                false
            }
            Event::FocusLost => {
                self.pressed = None;
                self.hover = None;
                // Their releases may never come.
                self.keys.clear();
                (self.buttons_used, self.buttons_free) = (0, 0);
                false
            }
            Event::FocusGained => false,
            Event::Paste(text) => self.paste(text),
        }
    }

    /// Pasted text goes into the field that has the keyboard. It presses no keys: a Tab or a line
    /// break in it moves no focus, sends nothing and fires no shortcut.
    fn paste(&mut self, text: &Arc<str>) -> bool {
        self.update_layout();
        if let Some(focus) = self.focus
            && self.takes_focus(focus)
        {
            let used = match self.kind_mut(focus) {
                Some(Kind::Input { editor, .. } | Kind::Area { editor, .. }) => {
                    if editor.insert(text) {
                        self.events.push(UiEvent::Change(focus));
                    }
                    true
                }
                Some(Kind::Web(_)) => self.browse(focus, &Event::Paste(Arc::clone(text)), true),
                _ => false,
            };
            if used {
                self.after_input(focus);
                if self.in_scroll_view(focus) {
                    (self.reveal_line, self.dirty) = (true, true);
                }
                return true;
            }
        }
        self.modal.is_some()
    }

    /// Notes who took a key that went down, so that its release is for the same one.
    fn follow_key(&mut self, event: &KeyEvent, used: bool) -> bool {
        let held = self.keys.iter().position(|&(key, _)| key == event.key);
        match event.kind {
            KeyKind::Press => {
                if let Some(at) = held {
                    self.keys.swap_remove(at);
                }
                self.keys.push((event.key, used));
                used
            }
            KeyKind::Repeat => {
                // Once the game has seen it down, it has to see it released.
                if let Some(at) = held {
                    self.keys[at].1 &= used;
                }
                used
            }
            KeyKind::Release => held.is_some_and(|at| self.keys.swap_remove(at).1),
        }
    }

    /// The same for mouse buttons, and for the movement while one is down.
    fn follow_button(&mut self, kind: MouseKind, used: bool) -> bool {
        let bit = |button: MouseButton| 1u8 << button as u8;
        match kind {
            MouseKind::Down(button) => {
                let (yes, no) = if used {
                    (bit(button), 0)
                } else {
                    (0, bit(button))
                };
                self.buttons_used = self.buttons_used & !bit(button) | yes;
                self.buttons_free = self.buttons_free & !bit(button) | no;
                used
            }
            MouseKind::Up(button) => {
                let mine = self.buttons_used & bit(button) != 0;
                self.buttons_used &= !bit(button);
                self.buttons_free &= !bit(button);
                mine
            }
            // A drag that began on the game stays the game's over the interface.
            MouseKind::Moved
                if self.buttons_free != 0 && self.buttons_used == 0 && self.modal.is_none() =>
            {
                false
            }
            _ => used,
        }
    }

    /// Whether `id` is `ancestor` or inside it.
    pub(crate) fn is_inside(&self, id: WidgetId, ancestor: WidgetId) -> bool {
        let mut at = Some(id);
        while let Some(id) = at {
            if id == ancestor {
                return true;
            }
            at = self.parent(id);
        }
        false
    }

    fn in_scroll_view(&self, id: WidgetId) -> bool {
        let mut at = self.parent(id);
        while let Some(id) = at {
            if let Some(view) = self.scroll_area(id)
                && let Some(Kind::Scroll { content, .. } | Kind::Dialog { content, .. }) =
                    self.kind(id)
                && (matches!(self.kind(id), Some(Kind::Scroll { .. })) || *content > view.h)
            {
                return true;
            }
            at = self.parent(id);
        }
        false
    }

    /// Whether the user can reach the widget now: on screen, enabled and not behind a dialog.
    fn is_usable(&self, id: WidgetId) -> bool {
        self.node(id).is_some_and(|n| {
            n.rect.w > 0
                && n.rect.h > 0
                && (!n.rect.intersect(n.clip).is_empty() || self.in_scroll_view(id))
        }) && !self.is_disabled(id)
            && self.modal.is_none_or(|modal| self.is_inside(id, modal))
    }

    fn takes_focus(&self, id: WidgetId) -> bool {
        self.is_usable(id)
            && match self.kind(id) {
                Some(
                    Kind::Button { .. }
                    | Kind::Checkbox { .. }
                    | Kind::Slider(_)
                    | Kind::Input { .. }
                    | Kind::Area { .. }
                    | Kind::Tabs { .. },
                ) => true,
                Some(Kind::List { items, .. }) => !items.is_empty(),
                Some(Kind::Menu { items, .. }) => !items.is_empty(),
                Some(Kind::Table { cells, .. }) => !cells.is_empty(),
                Some(Kind::Web(web)) => web.has_surface(),
                // A scroll view with only text in it is scrolled with the arrows.
                Some(Kind::Scroll { content, .. } | Kind::Dialog { content, .. }) => {
                    *content > self.scroll_area(id).map_or(0, |view| view.h)
                        && !self
                            .order
                            .iter()
                            // Scroll views are left out, so that nested ones are not asked over and over.
                            .any(|&c| {
                                c != id
                                    && !matches!(
                                        self.kind(c),
                                        Some(Kind::Scroll { .. } | Kind::Dialog { .. })
                                    )
                                    && self.is_inside(c, id)
                                    && self.takes_focus(c)
                            })
                }
                _ => false,
            }
    }

    fn focusable(&self) -> Vec<WidgetId> {
        self.order
            .iter()
            .copied()
            .filter(|&id| self.takes_focus(id))
            .collect()
    }

    /// After a layout: keeps the focus on something that can have it, inside the dialog if there is one.
    pub(crate) fn settle_focus(&mut self) {
        let before = self.focus;
        self.give_focus_back();
        if let Some(modal) = self.modal
            && self.focus.is_some_and(|f| !self.is_inside(f, modal))
        {
            self.remember_focus(modal);
            self.focus = None;
        }
        if self.focus.is_some_and(|f| !self.takes_focus(f)) {
            self.focus = None;
        }
        // A dialog always has the keyboard.
        if self.focus.is_none() && (self.auto_focus || self.modal.is_some()) {
            self.focus = self.focusable().first().copied();
        }
        if self.focus != before {
            self.reveal_focus = true;
        }
    }

    /// Dialogs that closed give back the focus to what had it when they opened.
    fn give_focus_back(&mut self) {
        let (returns, closed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.returns)
            .into_iter()
            .partition(|(dialog, _)| self.order.contains(dialog));
        self.returns = returns;
        if closed.is_empty() {
            return;
        }
        // A dialog still open may have been opened from one that closed.
        for i in 0..self.returns.len() {
            for &(dialog, saved) in closed.iter().rev() {
                if self.is_inside(self.returns[i].1, dialog) {
                    self.returns[i].1 = saved;
                }
            }
        }
        if self.focus.is_none_or(|f| !self.takes_focus(f))
            && let Some(&(_, saved)) = closed.iter().rev().find(|r| self.takes_focus(r.1))
        {
            self.focus = Some(saved);
        }
    }

    /// Moves the focus to a widget the user chose.
    fn focus_on(&mut self, id: WidgetId) {
        if self.focus != Some(id) {
            self.focus = Some(id);
            self.reveal_focus = true;
            self.dirty = true;
        }
    }

    /// Tab and Shift+Tab: the next or previous widget, in tree order.
    fn focus_next(&mut self, back: bool) -> bool {
        let all = self.focusable();
        if all.is_empty() {
            return false;
        }
        let at = self.focus.and_then(|f| all.iter().position(|&id| id == f));
        let next = match at {
            Some(at) if back => (at + all.len() - 1) % all.len(),
            Some(at) => (at + 1) % all.len(),
            None if back => all.len() - 1,
            None => 0,
        };
        self.focus_on(all[next]);
        true
    }

    /// Arrows: the nearest widget in that direction.
    fn focus_toward(&mut self, key: Key) -> bool {
        let Some(from) = self.focus else {
            return self.focus_next(matches!(key, Key::Up | Key::Left));
        };
        // Tabs are their row of titles: their pages are below it.
        let area = |id: WidgetId| {
            let mut rect = self.rect(id);
            if matches!(self.kind(id), Some(Kind::Tabs { .. })) {
                rect.h = rect.h.min(1);
            }
            rect
        };
        let here = area(from);
        // Columns are about half as wide as rows are tall.
        let distance = |to: Rect| {
            let gap = |a: i32, a_end: i32, b: i32, b_end: i32| (b - a_end).max(a - b_end).max(0);
            let across_x = gap(here.x, here.right(), to.x, to.right());
            let across_y = gap(here.y, here.bottom(), to.y, to.bottom());
            let (along, across) = match key {
                Key::Up => (here.y - to.bottom(), across_x),
                Key::Down => (to.y - here.bottom(), across_x),
                Key::Left => (here.x - to.right(), across_y * 4),
                _ => (to.x - here.right(), across_y * 4),
            };
            (along >= 0).then(|| {
                let along = if matches!(key, Key::Up | Key::Down) {
                    along * 2
                } else {
                    along
                };
                (
                    along + across * 2,
                    (to.x - here.x).abs() + (to.y - here.y).abs(),
                )
            })
        };
        let best = self
            .focusable()
            .into_iter()
            .filter(|&id| id != from)
            .filter_map(|id| Some((distance(area(id))?, id)))
            .min_by_key(|&(d, _)| d);
        match best {
            Some((_, id)) => {
                self.focus_on(id);
                true
            }
            None => false,
        }
    }

    /// An arrow or page key that nothing else used scrolls the view the focus is in, so that text below
    /// the last control can be read.
    fn scroll_around_focus(&mut self, key: Key) -> bool {
        let mut at = self.focus.and_then(|f| self.parent(f));
        while let Some(id) = at {
            if let Some(view) = self.scroll_area(id) {
                let page = view.h.max(1);
                let by = match key {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -page,
                    Key::PageDown => page,
                    _ => return false,
                };
                if self.scroll(id, by) {
                    return true;
                }
            }
            at = self.parent(id);
        }
        false
    }

    fn close_dialog(&mut self, dialog: WidgetId) {
        self.set_visible(dialog, false);
        self.events.push(UiEvent::Close(dialog));
    }

    /// What pressing a widget does.
    fn press(&mut self, id: WidgetId) -> bool {
        match self.kind_mut(id) {
            Some(Kind::Button { .. }) => self.events.push(UiEvent::Click(id)),
            Some(Kind::Checkbox { checked, .. }) => {
                *checked = !*checked;
                self.events.push(UiEvent::Change(id));
            }
            _ => return false,
        }
        true
    }

    /// Fires the shortcut that the event is, if any. `plain`: shortcuts without Ctrl or Alt.
    fn shortcut(&mut self, event: &KeyEvent, plain: bool) -> bool {
        if event.kind != KeyKind::Press {
            return false;
        }
        let widget = self.order.iter().copied().find(|&id| {
            self.node(id)
                .and_then(|n| n.props.shortcut.as_deref())
                .and_then(Shortcut::parse)
                .is_some_and(|s| s.is_plain() == plain && s.matches(event))
                && self.is_usable(id)
        });
        if let Some(id) = widget
            && self.press(id)
        {
            return true;
        }
        if self.modal.is_some() {
            return false;
        }
        let named = self
            .shortcuts
            .iter()
            .find(|(s, _)| s.is_plain() == plain && s.matches(event));
        match named {
            Some((_, name)) => {
                self.events.push(UiEvent::Shortcut(name.clone()));
                true
            }
            None => false,
        }
    }

    fn key(&mut self, event: &KeyEvent) -> bool {
        if event.kind == KeyKind::Release {
            return false;
        }
        self.update_layout();
        if self.shortcut(event, false) {
            return true;
        }
        if let Some(focus) = self.focus
            && self.takes_focus(focus)
            && self.widget_key(focus, event)
        {
            self.after_input(focus);
            if self.in_scroll_view(focus) {
                (self.reveal_line, self.dirty) = (true, true);
            }
            return true;
        }
        let used = match event.key {
            _ if event.ctrl || event.alt => false,
            Key::Tab => self.focus_next(event.shift),
            Key::Up | Key::Down | Key::Left | Key::Right if !event.shift => {
                // A game whose interface does not hold the keyboard keeps its arrows.
                (self.focus.is_some() || self.auto_focus)
                    && (self.focus_toward(event.key) || self.scroll_around_focus(event.key))
            }
            Key::PageUp | Key::PageDown => self.scroll_around_focus(event.key),
            Key::Esc => match self.modal {
                Some(dialog) => {
                    self.close_dialog(dialog);
                    true
                }
                None => false,
            },
            _ => false,
        };
        used || self.shortcut(event, true) || self.modal.is_some() || self.let_go(event.key)
    }

    /// Esc gives the keyboard back to a game whose interface does not keep it.
    fn let_go(&mut self, key: Key) -> bool {
        key == Key::Esc && !self.auto_focus && self.focus.take().is_some()
    }

    /// After a widget took a key or the mouse: its scrolling follows.
    fn after_input(&mut self, id: WidgetId) {
        self.fit_contents(id);
    }

    /// Gives a key to the widget with the focus. Returns `true` if it did something with it.
    fn widget_key(&mut self, id: WidgetId, event: &KeyEvent) -> bool {
        let rect = self.rect(id);
        let activate = event.kind == KeyKind::Press
            && !event.ctrl
            && !event.alt
            && matches!(event.key, Key::Enter | Key::Char(' '));
        match self.kind(id) {
            Some(Kind::Button { .. } | Kind::Checkbox { .. }) => activate && self.press(id),
            Some(Kind::Slider(range)) => {
                if event.ctrl || event.alt {
                    return false;
                }
                let step = if range.step > 0.0 {
                    range.step
                } else {
                    (range.max - range.min) / 100.0
                };
                let to = match event.key {
                    Key::Left => range.value - step,
                    Key::Right => range.value + step,
                    Key::PageDown => range.value - step * 10.0,
                    Key::PageUp => range.value + step * 10.0,
                    Key::Home => range.min,
                    Key::End => range.max,
                    _ => return false,
                };
                self.slide(id, to);
                true
            }
            Some(Kind::Input { .. } | Kind::Area { .. }) => self.edit(id, event, rect),
            Some(Kind::List { .. } | Kind::Table { .. } | Kind::Menu { .. }) => {
                self.rows_key(id, event, activate)
            }
            Some(Kind::Tabs { titles, selected }) => {
                let to = match event.key {
                    Key::Left => selected.checked_sub(1),
                    Key::Right => Some(selected + 1).filter(|&to| to < titles.len()),
                    _ => None,
                };
                let Some(to) = to.filter(|_| !event.ctrl && !event.alt) else {
                    return false;
                };
                self.open_tab(id, to);
                true
            }
            Some(Kind::Scroll { .. } | Kind::Dialog { .. }) => {
                let by = match event.key {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -rect.h,
                    Key::PageDown => rect.h,
                    Key::Home => -i32::MAX / 2,
                    Key::End => i32::MAX / 2,
                    _ => return false,
                };
                self.scroll(id, by)
            }
            Some(Kind::Web(_)) => self.browse(id, &Event::Key(*event), true),
            _ => false,
        }
    }

    /// Gives an event to the surface of a web view. Returns `true` if it used it. `by_user`: whether it
    /// can have sent the view somewhere else.
    fn browse(&mut self, id: WidgetId, event: &Event, by_user: bool) -> bool {
        let used = match self.kind(id) {
            Some(Kind::Web(web)) => web.surface().is_some_and(|mut s| s.handle(event)),
            _ => return false,
        };
        self.follow_web(id, by_user);
        used
    }

    /// The same for the mouse, which the surface measures from its own corner.
    fn browse_at(&mut self, id: WidgetId, (x, y): (i32, i32), kind: MouseKind) -> bool {
        let rect = self.rect(id);
        // Outside the view, as when a drag leaves it or the pointer moves away.
        let inside = |at: i32, size: i32| {
            u16::try_from(at)
                .ok()
                .filter(|&at| i32::from(at) < size)
                .unwrap_or(u16::MAX)
        };
        let event = Event::Mouse(MouseEvent {
            col: inside(x.saturating_sub(rect.x), rect.w),
            row: inside(y.saturating_sub(rect.y), rect.h),
            kind,
        });
        self.browse(id, &event, kind != MouseKind::Moved)
    }

    fn is_web_view(&self, id: WidgetId) -> bool {
        matches!(self.kind(id), Some(Kind::Web(web)) if web.has_surface())
    }

    /// Reads the address of a web view again, and says so if it is another one.
    fn follow_web(&mut self, id: WidgetId, by_user: bool) {
        let changed = match self.kind_mut(id) {
            Some(Kind::Web(web)) => web.follow(by_user),
            _ => false,
        };
        if changed {
            self.events.push(UiEvent::Change(id));
        }
    }

    /// The same for all the views on screen, after they took in what finished loading.
    pub(crate) fn follow_web_views(&mut self) {
        let views: Vec<WidgetId> = self
            .order
            .iter()
            .copied()
            .filter(|&id| self.is_web_view(id))
            .collect();
        for id in views {
            self.follow_web(id, false);
        }
    }

    fn slide(&mut self, id: WidgetId, to: f64) {
        if let Some(Kind::Slider(range)) = self.kind_mut(id)
            && range.set(to)
        {
            self.events.push(UiEvent::Change(id));
        }
    }

    fn open_tab(&mut self, id: WidgetId, to: usize) {
        if let Some(Kind::Tabs { selected, .. }) = self.kind_mut(id)
            && *selected != to
        {
            *selected = to;
            self.dirty = true;
            self.events.push(UiEvent::Change(id));
        }
    }

    /// Scrolls a scroll view or dialog by `by` rows. Returns `true` if it moved.
    fn scroll(&mut self, id: WidgetId, by: i32) -> bool {
        let height = self.scroll_area(id).map_or(0, |view| view.h);
        let Some(Kind::Scroll { offset, content } | Kind::Dialog { offset, content }) =
            self.kind_mut(id)
        else {
            return false;
        };
        let to = offset
            .saturating_add(by)
            .clamp(0, (*content - height).max(0));
        let moved = to != *offset;
        *offset = to;
        self.dirty |= moved;
        moved
    }

    fn edit(&mut self, id: WidgetId, event: &KeyEvent, rect: Rect) -> bool {
        let mut clipboard = std::mem::take(&mut self.clipboard);
        let used = match self.kind_mut(id) {
            Some(kind @ (Kind::Input { .. } | Kind::Area { .. })) => {
                let (editor, width, hidden, indents) = match kind {
                    Kind::Input {
                        editor, password, ..
                    } => (editor, 0, *password, false),
                    Kind::Area {
                        editor,
                        wrap,
                        tab_indents,
                        ..
                    } => {
                        let width = if *wrap { (rect.w - 1).max(1) } else { 0 };
                        (editor, width as usize, false, *tab_indents)
                    }
                    _ => unreachable!("matched just above"),
                };
                let page = (rect.h - 1).max(1) as usize;
                let plain = !(event.ctrl || event.alt || event.shift);
                if indents && plain && event.key == Key::Tab {
                    Some(KeyUse {
                        changed: editor.indent(),
                        submit: false,
                    })
                } else {
                    editor.key(event, width, page, hidden, &mut clipboard)
                }
            }
            _ => None,
        };
        self.clipboard = clipboard;
        let Some(used) = used else {
            return false;
        };
        if used.changed {
            self.events.push(UiEvent::Change(id));
        }
        if used.submit {
            self.events.push(UiEvent::Submit(id));
        }
        true
    }

    /// The selection of a list, table or menu and how many rows it has.
    fn rows_of(&mut self, id: WidgetId) -> Option<(&mut Rows, usize, bool)> {
        match self.kind_mut(id)? {
            Kind::List { items, rows } => Some((rows, items.len(), false)),
            Kind::Table { cells, rows, .. } => Some((rows, cells.len(), false)),
            Kind::Menu { items, rows } => Some((rows, items.len(), true)),
            _ => None,
        }
    }

    /// Selects a row the user chose.
    fn select_row(&mut self, id: WidgetId, to: usize) {
        let Some((rows, count, menu)) = self.rows_of(id) else {
            return;
        };
        if to < count && rows.selected != Some(to) {
            rows.selected = Some(to);
            rows.follow = true;
            if !menu {
                self.events.push(UiEvent::Select(id, to));
            }
        }
    }

    fn rows_key(&mut self, id: WidgetId, event: &KeyEvent, activate: bool) -> bool {
        if event.ctrl || event.alt {
            return false;
        }
        let border = if matches!(self.kind(id), Some(Kind::Menu { .. })) {
            self.edge(id)
        } else {
            0
        };
        let page = (self.rect(id).h - 1 - 2 * border).max(1) as usize;
        let Some((rows, count, menu)) = self.rows_of(id) else {
            return false;
        };
        let selected = rows.selected;
        if count == 0 {
            return false;
        }
        if activate {
            if let Some(row) = selected {
                self.events.push(UiEvent::Activate(id, row));
            }
            return true;
        }
        let at = selected.unwrap_or(0);
        let to = match event.key {
            // A menu goes round; a list lets the arrows leave it at its ends.
            Key::Up if menu => (at + count - 1) % count,
            Key::Down if menu => (at + 1) % count,
            Key::Up if at > 0 => at - 1,
            Key::Down if at + 1 < count => at + 1,
            Key::PageUp => at.saturating_sub(page),
            Key::PageDown => (at + page).min(count - 1),
            Key::Home => 0,
            Key::End => count - 1,
            Key::Esc if menu => {
                self.events.push(UiEvent::Close(id));
                if let Some(dialog) = self.modal {
                    self.close_dialog(dialog);
                }
                return true;
            }
            _ => return false,
        };
        self.select_row(id, to);
        true
    }

    /// The widget under a cell: the topmost one that paints there.
    fn hit(&self, x: i32, y: i32) -> Option<WidgetId> {
        self.order.iter().rev().copied().find(|&id| {
            let Some(node) = self.node(id) else {
                return false;
            };
            // Text without a background lets a game behind take the mouse.
            let see_through = matches!(
                node.props.kind,
                Kind::Column | Kind::Row | Kind::Grid { .. } | Kind::Label { .. }
            ) && node.props.background.is_none();
            // A check box is its mark and label, not the empty rest of its row.
            let width = match &node.props.kind {
                Kind::Checkbox { label, .. } => text_width(label).saturating_add(4),
                _ => usize::MAX,
            };
            !see_through
                && node.rect.intersect(node.clip).contains(x, y)
                && usize::try_from(x - node.rect.x).is_ok_and(|x| x < width)
                && self.modal.is_none_or(|modal| self.is_inside(id, modal))
        })
    }

    /// The row of a list, table or menu at screen row `y`.
    fn row_at(&mut self, id: WidgetId, y: i32) -> Option<usize> {
        let rect = self.rect(id);
        let border = if matches!(self.kind(id), Some(Kind::Menu { .. })) {
            self.edge(id)
        } else {
            0
        };
        let header = i32::from(matches!(self.kind(id), Some(Kind::Table { .. })));
        let line = y - rect.y - border - header;
        if line < 0 || y >= rect.bottom() - border {
            return None;
        }
        let (rows, count, _) = self.rows_of(id)?;
        let row = rows.offset + line as usize;
        (row < count).then_some(row)
    }

    /// The scroll bar of a widget, if it shows one.
    fn bar(&self, id: WidgetId) -> Option<Bar> {
        let rect = self.rect(id);
        let (top, height, total) = match self.kind(id)? {
            Kind::List { items, .. } => (rect.y, rect.h, items.len()),
            Kind::Table { cells, .. } => (rect.y + 1, rect.h - 1, cells.len()),
            Kind::Area { editor, wrap, .. } => {
                let width = if *wrap { (rect.w - 1).max(1) } else { 0 };
                (rect.y, rect.h, editor.lines(width as usize).len())
            }
            Kind::Scroll { content, .. } | Kind::Dialog { content, .. } => {
                let view = self.scroll_area(id)?;
                (view.y, view.h, (*content).max(0) as usize)
            }
            _ => return None,
        };
        (height > 0 && total > height as usize).then(|| Bar {
            column: rect.right() - 1,
            top,
            height,
            hidden: total - height as usize,
        })
    }

    /// Scrolls to where the pointer is on the scroll bar.
    fn drag_bar(&mut self, id: WidgetId, y: i32) {
        let Some(bar) = self.bar(id) else {
            return;
        };
        let last = (bar.height - 1).max(1);
        let fraction = f64::from((y - bar.top).clamp(0, last)) / f64::from(last);
        let to = (fraction * bar.hidden as f64).round() as usize;
        match self.kind_mut(id) {
            Some(Kind::List { rows, .. } | Kind::Table { rows, .. }) => rows.offset = to,
            Some(Kind::Area { editor, .. }) => editor.scroll_y = to,
            Some(Kind::Scroll { offset, .. } | Kind::Dialog { offset, .. }) => {
                let to = i32::try_from(to).unwrap_or(i32::MAX);
                let by = to - *offset;
                self.scroll(id, by);
            }
            _ => {}
        }
    }

    /// Acts on a widget that the left button went down on, or is dragging over.
    fn point(&mut self, id: WidgetId, x: i32, y: i32, drag: bool) {
        let rect = self.rect(id);
        match self.kind_mut(id) {
            Some(Kind::Slider(range)) => {
                let track = track_width(rect.w, range);
                // A press on the number beside the track is not a press on its end.
                if !drag && x >= rect.x + track {
                    return;
                }
                let fraction =
                    f64::from((x - rect.x).clamp(0, track - 1)) / f64::from((track - 1).max(1));
                let to = range.min + fraction * (range.max - range.min);
                self.slide(id, to);
            }
            Some(Kind::Input { editor, .. }) => {
                let column = editor.scroll_x as i32 + x - rect.x;
                editor.click(0, column.max(0) as usize, drag, 0);
            }
            Some(Kind::Area { editor, wrap, .. }) => {
                let width = if *wrap { (rect.w - 1).max(1) } else { 0 };
                let line = editor.scroll_y as i32 + y - rect.y;
                let column = editor.scroll_x as i32 + x - rect.x;
                editor.click(
                    line.max(0) as usize,
                    column.max(0) as usize,
                    drag,
                    width as usize,
                );
            }
            Some(Kind::Tabs { titles, selected }) => {
                let row = tab_row(titles, *selected, rect.x, rect.w);
                // A mark leads to the tab next to the selected one, on its side.
                let tab = if row.before == Some(x) {
                    selected.checked_sub(1)
                } else if row.after == Some(x) {
                    Some(*selected + 1).filter(|&next| next < titles.len())
                } else {
                    row.tabs
                        .iter()
                        .find(|&&(_, start, width)| (start..start + width).contains(&x))
                        .map(|t| t.0)
                };
                if let Some(tab) = tab.filter(|_| y == rect.y) {
                    self.open_tab(id, tab);
                }
            }
            Some(Kind::List { .. } | Kind::Table { .. } | Kind::Menu { .. }) => {
                if let Some(row) = self.row_at(id, y) {
                    self.select_row(id, row);
                }
            }
            Some(Kind::Web(_)) => {
                let kind = if drag {
                    MouseKind::Moved
                } else {
                    MouseKind::Down(MouseButton::Left)
                };
                self.browse_at(id, (x, y), kind);
            }
            _ => {}
        }
        self.after_input(id);
    }

    fn mouse(&mut self, mouse: MouseEvent) -> bool {
        self.update_layout();
        let (x, y) = (i32::from(mouse.col), i32::from(mouse.row));
        self.pointer = (x, y);
        let hit = self.hit(x, y);
        // A web view the pointer leaves has to forget what was under it.
        if let Some(left) = self.hover.filter(|&was| Some(was) != hit)
            && self.is_web_view(left)
        {
            self.browse_at(left, (-1, -1), MouseKind::Moved);
        }
        self.hover = hit;
        let blocked = self.modal.is_some();
        match mouse.kind {
            MouseKind::Moved => {
                if let Some(held) = self.pressed {
                    if self.is_usable(held) && !matches!(self.kind(held), Some(Kind::Tabs { .. })) {
                        if self.on_bar {
                            self.drag_bar(held, y);
                        } else {
                            self.point(held, x, y, true);
                        }
                    }
                    return true;
                }
                // The entry of a menu under the pointer is the selected one.
                if let Some(id) = hit
                    && self.is_usable(id)
                    && matches!(self.kind(id), Some(Kind::Menu { .. }))
                    && let Some(row) = self.row_at(id, y)
                {
                    self.select_row(id, row);
                }
                if let Some(id) = hit.filter(|&id| self.is_usable(id) && self.is_web_view(id)) {
                    self.browse_at(id, (x, y), MouseKind::Moved);
                }
                hit.is_some() || blocked
            }
            MouseKind::Down(MouseButton::Left) => {
                let Some(id) = hit else {
                    // A click on the game gives it the keyboard back.
                    if !blocked && !self.auto_focus {
                        self.focus = None;
                    }
                    return blocked;
                };
                if self.is_usable(id) {
                    self.pressed = Some(id);
                    if self.takes_focus(id) {
                        self.focus_on(id);
                    }
                    self.on_bar = self.bar(id).is_some_and(|bar| x == bar.column);
                    if self.on_bar {
                        self.drag_bar(id, y);
                    } else {
                        self.point(id, x, y, false);
                        self.double_click(id, y);
                    }
                }
                true
            }
            MouseKind::Up(MouseButton::Left) => {
                let Some(held) = self.pressed.take() else {
                    return hit.is_some() || blocked;
                };
                if hit == Some(held) && self.is_usable(held) && !std::mem::take(&mut self.on_bar) {
                    if matches!(self.kind(held), Some(Kind::Menu { .. })) {
                        if let Some(row) = self.row_at(held, y) {
                            self.events.push(UiEvent::Activate(held, row));
                        }
                    } else if self.is_web_view(held) {
                        self.browse_at(held, (x, y), mouse.kind);
                    } else {
                        self.press(held);
                    }
                }
                true
            }
            MouseKind::WheelUp => self.wheel(hit, -1) || blocked,
            MouseKind::WheelDown => self.wheel(hit, 1) || blocked,
            // The other buttons and the sideways wheel only mean something to a web page.
            kind => {
                if let Some(id) = hit.filter(|&id| self.is_usable(id) && self.is_web_view(id)) {
                    self.browse_at(id, (x, y), kind);
                }
                hit.is_some() || blocked
            }
        }
    }

    fn double_click(&mut self, id: WidgetId, y: i32) {
        if !matches!(self.kind(id), Some(Kind::List { .. } | Kind::Table { .. })) {
            return;
        }
        let Some(row) = self.row_at(id, y) else {
            return;
        };
        let now = Instant::now();
        let again = self.last_click.is_some_and(|(last, at, when)| {
            (last, at) == (id, row) && now.duration_since(when) <= DOUBLE_CLICK
        });
        if again {
            self.events.push(UiEvent::Activate(id, row));
            self.last_click = None;
        } else {
            self.last_click = Some((id, row, now));
        }
    }

    /// Whether a scroll view or dialog around the widget holds more than it shows.
    fn in_long_view(&self, id: WidgetId) -> bool {
        let mut at = self.parent(id);
        while let Some(id) = at {
            if let Some(view) = self.scroll_area(id)
                && let Some(Kind::Scroll { content, .. } | Kind::Dialog { content, .. }) =
                    self.kind(id)
                && *content > view.h
            {
                return true;
            }
            at = self.parent(id);
        }
        false
    }

    /// The wheel scrolls the nearest thing under the pointer that can. `direction`: 1 is down.
    fn wheel(&mut self, hit: Option<WidgetId>, direction: i32) -> bool {
        let mut at = hit;
        while let Some(id) = at {
            at = self.parent(id);
            if !self.is_usable(id) {
                continue;
            }
            let rect = self.rect(id);
            let by = direction * WHEEL;
            let on_a_page = self.in_long_view(id);
            let done = match self.kind_mut(id) {
                // On a page that scrolls, the wheel is the page's: going down it must not change settings.
                Some(Kind::Slider(range)) if !on_a_page => {
                    let to = range.value - f64::from(direction) * range.step;
                    self.slide(id, to);
                    true
                }
                Some(Kind::Scroll { .. } | Kind::Dialog { .. }) => self.scroll(id, by),
                // At the end of its page it lets what holds it scroll.
                Some(Kind::Web(_)) => {
                    let kind = if direction > 0 {
                        MouseKind::WheelDown
                    } else {
                        MouseKind::WheelUp
                    };
                    let pointer = self.pointer;
                    self.browse_at(id, pointer, kind)
                }
                Some(Kind::Area { editor, wrap, .. }) => {
                    let width = if *wrap { (rect.w - 1).max(1) } else { 0 };
                    let lines = editor.lines(width as usize).len();
                    let last = lines.saturating_sub(rect.h.max(1) as usize);
                    let to = editor.scroll_y.saturating_add_signed(by as isize).min(last);
                    let moved = to != editor.scroll_y;
                    editor.scroll_y = to;
                    moved
                }
                Some(Kind::List { .. } | Kind::Table { .. } | Kind::Menu { .. }) => {
                    let inner = match self.kind(id) {
                        Some(Kind::Menu { .. }) => rect.h - 2 * self.edge(id),
                        Some(Kind::Table { .. }) => rect.h - 1,
                        _ => rect.h,
                    };
                    self.rows_of(id).is_some_and(|(rows, count, _)| {
                        let last = count.saturating_sub(inner.max(1) as usize);
                        let to = rows.offset.saturating_add_signed(by as isize).min(last);
                        let moved = to != rows.offset;
                        rows.offset = to;
                        moved
                    })
                }
                _ => false,
            };
            if done {
                return true;
            }
        }
        // Over the interface, the wheel is not the game's even when nothing moves.
        hit.is_some()
    }
}
