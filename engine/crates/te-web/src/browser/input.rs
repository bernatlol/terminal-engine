//! What the keys and the mouse do.

use std::sync::Arc;

use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};
use te_ui::editor::{Editor, KeyUse, Motion};
use url::Url;

use super::{Browser, Entry, Held, Outcome, Overlay, Step, field_target};
use crate::address::How;
use crate::find::Found;
use crate::forms::{ControlKind, Sender, Value};
use crate::layout::Target;
use crate::net::{Kind, Origin, Post, Request};
use crate::paint::{self, Colors};

/// Columns a sideways step moves.
const ACROSS: i64 = 8;

/// The character a key types, also for terminals that report none.
fn typed(key: &KeyEvent) -> char {
    key.text.unwrap_or(match key.key {
        Key::Char(c) if key.shift => c.to_ascii_uppercase(),
        Key::Char(c) => c,
        _ => '\0',
    })
}

/// A link without the part that names a place in the page.
fn without_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

impl Browser {
    /// Acts on an input event.
    pub fn handle(&mut self, event: &Event) -> Outcome {
        let outcome = match event {
            Event::Key(key) if key.kind != KeyKind::Release => self.key(key),
            Event::Mouse(mouse) => self.mouse(mouse),
            Event::Paste(text) => self.paste(text),
            Event::Resize { cols, rows } => {
                self.set_size(*cols, *rows);
                Outcome::Used
            }
            _ => Outcome::Ignored,
        };
        if outcome == Outcome::Used {
            self.changed = true;
        }
        outcome
    }

    /// Pasted text goes into what is being written in, as Ctrl+V puts there what was cut. With
    /// nothing to write in it does nothing: none of it is a command.
    fn paste(&mut self, text: &str) -> Outcome {
        let writing = match &self.overlay {
            Overlay::Address(_) | Overlay::Find { .. } => true,
            Overlay::None => self
                .tab()
                .shown
                .as_ref()
                .is_some_and(|shown| shown.editor.is_some()),
            _ => false,
        };
        if !writing {
            return Outcome::Ignored;
        }
        let mut paste = KeyEvent::press(Key::Char('v'));
        (paste.ctrl, paste.text) = (true, None);
        let cut = std::mem::replace(&mut self.clipboard, text.to_string());
        let outcome = self.key(&paste);
        self.clipboard = cut;
        outcome
    }

    fn key(&mut self, key: &KeyEvent) -> Outcome {
        if key.is_ctrl_c() {
            // Inside another program, ending it is that program's business.
            return if self.embedded {
                Outcome::Ignored
            } else {
                Outcome::Quit
            };
        }
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::None => {}
            Overlay::Address(editor) => return self.address_key(editor, key),
            Overlay::Find { editor, from } => return self.find_key(editor, from, key),
            Overlay::Numbers {
                typed,
                new_tab,
                labels,
            } => return self.number_key(typed, new_tab, labels, key),
            Overlay::Choose { control, at, top } => return self.choose_key(control, at, top, key),
            Overlay::Confirm { question, held } => {
                match typed(key) {
                    'y' | 'Y' => {
                        // A page of the history comes back where it was.
                        let fresh = held.step == Step::New;
                        self.fetch(held.request, held.step, held.entry, fresh);
                    }
                    'n' | 'N' => self.not_sent(*held),
                    _ if key.key == Key::Esc => self.not_sent(*held),
                    _ => self.overlay = Overlay::Confirm { question, held },
                }
                return Outcome::Used;
            }
            Overlay::Picture { at } => return self.picture_key(at, key),
        }
        if self.field_key(key) {
            return Outcome::Used;
        }
        self.page_key(key)
    }

    /// Opens the address bar, with the address on screen ready to be written over.
    fn edit_address(&mut self) {
        let url = self.url();
        // An address that a page was refused is not left one Enter away.
        let refused = self.tab().entry().is_some_and(Entry::refused);
        let url = if refused || url.starts_with("about:") {
            ""
        } else {
            url
        };
        let mut editor = Editor::new(url, false);
        editor.select_all();
        self.overlay = Overlay::Address(editor);
    }

    fn address_key(&mut self, mut editor: Editor, key: &KeyEvent) -> Outcome {
        match key.key {
            Key::Esc => {}
            Key::Enter => {
                let text = editor.text().trim().to_string();
                if !text.is_empty() {
                    self.open(&text);
                }
            }
            _ => {
                editor.key(key, 0, 1, false, &mut self.clipboard);
                self.overlay = Overlay::Address(editor);
            }
        }
        Outcome::Used
    }

    /// Looks for `words` and shows the first match from row `from`.
    fn search(&mut self, words: &str, from: u32) {
        let Some(shown) = &mut self.tabs[self.active].shown else {
            return;
        };
        let found = Found::search(&shown.layout, words, from);
        let place = found.row().map(|row| (row, found.end_column()));
        shown.found = (!words.is_empty()).then(|| (words.to_string(), found));
        match place {
            Some((row, column)) => self.reveal(row, column),
            None => self.scroll_to(from),
        }
    }

    fn step_found(&mut self, forward: bool) {
        let place = self.tabs[self.active]
            .shown
            .as_mut()
            .and_then(|s| s.found.as_mut())
            .and_then(|(_, found)| {
                found.step(forward);
                Some((found.row()?, found.end_column()))
            });
        match place {
            Some((row, column)) => {
                self.message = None;
                self.reveal(row, column);
            }
            None => self.message = Some("nothing to find: press / and write".into()),
        }
    }

    fn drop_found(&mut self) -> bool {
        self.tabs[self.active]
            .shown
            .as_mut()
            .is_some_and(|s| s.found.take().is_some())
    }

    fn find_key(&mut self, mut editor: Editor, from: u32, key: &KeyEvent) -> Outcome {
        match key.key {
            Key::Esc => {
                self.drop_found();
                self.scroll_to(from);
            }
            Key::Enter => {
                if editor.text().is_empty() {
                    self.drop_found();
                }
            }
            _ => {
                let used = editor.key(key, 0, 1, false, &mut self.clipboard);
                if matches!(used, Some(KeyUse { changed: true, .. })) {
                    self.search(editor.text(), from);
                }
                self.overlay = Overlay::Find { editor, from };
            }
        }
        Outcome::Used
    }

    /// The targets on screen that can be chosen, each with the row and column of the page where it is
    /// first seen, in reading order.
    fn visible_targets(&self) -> Vec<(u32, u32, u32)> {
        let Some(shown) = &self.tab().shown else {
            return Vec::new();
        };
        let layout = &shown.layout;
        let top = self.scroll();
        let end = top.saturating_add(self.view_rows());
        let choosable = |t: u32| {
            !matches!(
                layout.targets.get(t as usize),
                Some(Target::Label(_) | Target::Field { line: 1.., .. }) | None
            )
        };
        let mut out = Vec::new();
        for row in top..end.min(layout.lines.len() as u32) {
            for span in &layout.lines[row as usize].spans {
                if let Some(t) = span.target.filter(|&t| choosable(t)) {
                    out.push((row, span.x, t));
                }
            }
        }
        for slot in &layout.pictures {
            if let Some(t) = slot.target.filter(|&t| choosable(t))
                && slot.y < end
                && slot.y + slot.rows > top
            {
                out.push((slot.y.max(top), slot.x, t));
            }
        }
        out.sort_unstable();
        let mut seen = std::collections::HashSet::new();
        out.retain(|&(_, _, t)| seen.insert(t));
        out
    }

    fn number(&mut self, new_tab: bool, typed: String) {
        let labels = self.visible_targets();
        if labels.is_empty() {
            self.message = Some("there is nothing to choose here".into());
            return;
        }
        self.overlay = Overlay::Numbers {
            typed: String::new(),
            new_tab,
            labels,
        };
        for digit in typed.chars() {
            if let Overlay::Numbers {
                typed,
                new_tab,
                labels,
            } = std::mem::replace(&mut self.overlay, Overlay::None)
            {
                self.number_digit(typed, new_tab, labels, digit);
            }
        }
    }

    fn number_digit(
        &mut self,
        mut typed: String,
        new_tab: bool,
        labels: Vec<(u32, u32, u32)>,
        digit: char,
    ) {
        typed.push(digit);
        let mut number: usize = typed.parse().unwrap_or(0);
        if number == 0 || number > labels.len() {
            // Not one of them: start over from this digit.
            typed = digit.to_string();
            number = typed.parse().unwrap_or(0);
            if number == 0 || number > labels.len() {
                typed.clear();
                number = 0;
            }
        }
        // No longer number starts with these digits: it is this one.
        if number > 0 && number * 10 > labels.len() {
            self.chosen_number(labels[number - 1].2, new_tab);
            return;
        }
        self.overlay = Overlay::Numbers {
            typed,
            new_tab,
            labels,
        };
    }

    fn chosen_number(&mut self, target: u32, new_tab: bool) {
        if let Some(shown) = &mut self.tabs[self.active].shown {
            shown.focus = Some(target);
            shown.editor = None;
        }
        self.activate(target, new_tab);
    }

    fn number_key(
        &mut self,
        mut digits: String,
        new_tab: bool,
        labels: Vec<(u32, u32, u32)>,
        key: &KeyEvent,
    ) -> Outcome {
        match typed(key) {
            digit @ '0'..='9' => self.number_digit(digits, new_tab, labels, digit),
            _ => match key.key {
                Key::Enter => {
                    let number: usize = digits.parse().unwrap_or(0);
                    if let Some(&(_, _, target)) = number.checked_sub(1).and_then(|i| labels.get(i))
                    {
                        self.chosen_number(target, new_tab);
                    }
                }
                Key::Backspace => {
                    digits.pop();
                    self.overlay = Overlay::Numbers {
                        typed: digits,
                        new_tab,
                        labels,
                    };
                }
                // Anything else puts the numbers away.
                _ => {}
            },
        }
        Outcome::Used
    }

    fn choose_key(&mut self, control: u32, at: usize, top: usize, key: &KeyEvent) -> Outcome {
        let Some(found) = self.tab().page().and_then(|p| p.forms.control(control)) else {
            return Outcome::Used;
        };
        let multiple = found.multiple;
        let count = found.choices.len();
        let free = |i: usize| found.choices.get(i).is_some_and(|c| !c.disabled);
        let page = (self.view_rows() as usize).saturating_sub(2).max(1) as isize;
        // The next option that can be chosen, this many further on.
        let step = |by: isize| {
            let to = at.saturating_add_signed(by).min(count.saturating_sub(1));
            let mut i = to;
            while !free(i) && i != at {
                i = if by > 0 { i - 1 } else { i + 1 };
            }
            i
        };
        let letter = typed(key);
        let mut to = at;
        match key.key {
            Key::Esc => return Outcome::Used,
            Key::Up => to = step(-1),
            Key::Down => to = step(1),
            Key::PageUp => to = step(-page),
            Key::PageDown => to = step(page),
            Key::Home => to = (0..count).find(|&i| free(i)).unwrap_or(at),
            Key::End => to = (0..count).rfind(|&i| free(i)).unwrap_or(at),
            Key::Enter if multiple => return Outcome::Used,
            Key::Enter => {
                self.choose(control, at);
                return Outcome::Used;
            }
            _ if letter == ' ' => {
                self.choose(control, at);
                if !multiple {
                    return Outcome::Used;
                }
            }
            _ => {
                let letter = te_core::input::lower(letter);
                let starts = |i: &usize| {
                    free(*i)
                        && found.choices[*i]
                            .label
                            .chars()
                            .next()
                            .is_some_and(|c| te_core::input::lower(c) == letter)
                };
                let mut after = (at + 1..count).chain(0..at.min(count));
                to = after.find(starts).unwrap_or(at);
            }
        }
        self.overlay = Overlay::Choose {
            control,
            at: to,
            top,
        };
        Outcome::Used
    }

    /// Takes the option `at` of a list: it replaces the choice, or in a list of several it is added or
    /// taken away.
    fn choose(&mut self, control: u32, at: usize) {
        let tab = &mut self.tabs[self.active];
        let Some(entry) = tab.entries.get_mut(tab.at) else {
            return;
        };
        let Some(page) = &entry.page else {
            return;
        };
        let Some(found) = page.forms.control(control) else {
            return;
        };
        if found.choices.get(at).is_none_or(|c| c.disabled) {
            return;
        }
        let chosen = if found.multiple {
            let mut chosen = page.forms.chosen(control, &entry.state);
            match chosen.iter().position(|&i| i == at) {
                Some(there) => {
                    chosen.remove(there);
                }
                None => chosen.push(at),
            }
            chosen.sort_unstable();
            chosen
        } else {
            vec![at]
        };
        entry.state.insert(control, Value::Chosen(chosen));
    }

    fn picture_key(&mut self, at: usize, key: &KeyEvent) -> Outcome {
        let count = self
            .tab()
            .shown
            .as_ref()
            .map_or(0, |s| s.layout.pictures.len());
        let to = match key.key {
            Key::Esc | Key::Enter | Key::Backspace => return Outcome::Used,
            Key::Left | Key::Up => at + count.saturating_sub(1),
            Key::Right | Key::Down => at + 1,
            _ => match typed(key) {
                'q' | 'i' => return Outcome::Used,
                'k' => at + count.saturating_sub(1),
                'j' | ' ' => at + 1,
                _ => at,
            },
        };
        if count > 0 {
            self.show_picture(to % count);
        }
        Outcome::Used
    }

    /// Puts one picture of the page on the whole screen.
    fn show_picture(&mut self, at: usize) {
        let tab = &self.tabs[self.active];
        let (Some(shown), Some(page)) = (&tab.shown, tab.page()) else {
            return;
        };
        let Some(slot) = shown.layout.pictures.get(at) else {
            return;
        };
        let from = Origin {
            url: page.url.clone(),
            space: page.space,
        };
        self.images.want(&slot.url, &from, false);
        self.overlay = Overlay::Picture { at };
    }

    /// Shows the first picture that is on screen, or the next one further down.
    fn view_picture(&mut self) {
        let top = self.scroll();
        let at = self.tab().shown.as_ref().and_then(|shown| {
            let pictures = &shown.layout.pictures;
            let focused = shown
                .focus
                .and_then(|f| pictures.iter().position(|p| p.target == Some(f)));
            focused.or_else(|| {
                pictures
                    .iter()
                    .position(|p| p.y + p.rows > top && p.cols * p.rows > 4)
                    .or_else(|| (!pictures.is_empty()).then_some(0))
            })
        });
        match at {
            Some(at) => self.show_picture(at),
            None => self.message = Some("there are no pictures here".into()),
        }
    }

    /// A key for the field being written in. `false` if it is not for the field.
    fn field_key(&mut self, key: &KeyEvent) -> bool {
        let tab = &mut self.tabs[self.active];
        let (Some(shown), Some(entry)) = (&mut tab.shown, tab.entries.get_mut(tab.at)) else {
            return false;
        };
        let Some((control, editor)) = &mut shown.editor else {
            return false;
        };
        let control = *control;
        let Some(found) = entry.page.as_ref().and_then(|p| p.forms.control(control)) else {
            return false;
        };
        let (maxlength, readonly) = (found.maxlength, found.readonly);
        let secret = found.kind == ControlKind::Password;
        if key.key == Key::Esc {
            shown.editor = None;
            shown.focus = None;
            return true;
        }
        let before = editor.clone();
        let Some(used) = editor.key(key, 0, usize::from(found.rows), secret, &mut self.clipboard)
        else {
            // Letters that write nothing are not commands while a field has the keyboard.
            return matches!(key.key, Key::Char(_)) && !key.ctrl && !key.alt;
        };
        if used.changed {
            let length = editor.text().chars().count();
            let too_long = maxlength
                .is_some_and(|most| length > most && length > before.text().chars().count());
            if readonly || too_long {
                *editor = before;
            } else {
                let value = Value::Text(editor.text().to_string());
                entry.state.insert(control, value);
            }
        }
        let target = shown.focus;
        if used.submit {
            let submitter = entry
                .page
                .as_ref()
                .and_then(|p| p.forms.implicit_submitter(control));
            match submitter {
                Some(submitter) => self.submit(control, submitter),
                None => self.message = Some("this field is sent with a button".into()),
            }
        } else if let Some(target) = target {
            self.reveal_target(target);
        }
        true
    }

    /// Scrolls to a target if it is not on screen.
    fn reveal_target(&mut self, target: u32) {
        if let Some((row, x)) = self.place_of(target) {
            self.reveal(row, x);
        }
    }

    /// The first row and column where a target is.
    fn place_of(&self, target: u32) -> Option<(u32, u32)> {
        let layout = &self.tab().shown.as_ref()?.layout;
        let text = layout.lines.iter().enumerate().find_map(|(row, line)| {
            let span = line.spans.iter().find(|s| s.target == Some(target))?;
            Some((row as u32, span.x))
        });
        text.or_else(|| {
            let slot = layout.pictures.iter().find(|p| p.target == Some(target))?;
            Some((slot.y, slot.x))
        })
    }

    /// Whether an embedded browser leaves a key to the program around it: the keys of what only a whole
    /// browser has, and those that would do nothing here, so that the focus can move on.
    fn passed_on(&self, key: &KeyEvent) -> bool {
        if key.ctrl {
            return matches!(key.key, Key::Char('l' | 't' | 'w'));
        }
        let tab = self.tab();
        let shown = tab.shown.as_ref();
        let first = tab.at == 0;
        match key.key {
            Key::Left if key.alt => first,
            Key::Right if key.alt => tab.at + 1 >= tab.entries.len(),
            Key::Up | Key::PageUp => self.scroll() == 0,
            Key::Down | Key::PageDown => self.scroll() >= self.last_scroll(),
            Key::Left => shown.is_none_or(|s| s.left == 0),
            Key::Right => {
                shown.is_none_or(|s| s.left + u32::from(self.size.0) >= s.layout.content_width)
            }
            Key::Backspace => first,
            Key::Enter => shown.is_none_or(|s| s.focus.is_none()),
            Key::Esc => {
                tab.loading.is_none()
                    && shown.is_none_or(|s| s.focus.is_none() && s.found.is_none())
            }
            _ => matches!(
                typed(key),
                'q' | 'Q' | 't' | 'x' | 'u' | 'J' | 'K' | '[' | ']' | 'o' | 'd' | 'b' | 'v' | '?'
            ),
        }
    }

    fn page_key(&mut self, key: &KeyEvent) -> Outcome {
        if self.embedded && self.passed_on(key) {
            return Outcome::Ignored;
        }
        let page = i64::from(self.view_rows().saturating_sub(1).max(1));
        if key.ctrl && !key.alt {
            match key.key {
                Key::Char('l') => self.edit_address(),
                Key::Char('t') => self.new_tab(),
                Key::Char('w') => self.close_tab(self.active),
                Key::Home => self.show_from(0),
                Key::End => self.show_from(u32::MAX),
                _ => return Outcome::Ignored,
            }
            return Outcome::Used;
        }
        if key.alt && !key.ctrl {
            match key.key {
                Key::Left => self.back(),
                Key::Right => self.forward(),
                _ => return Outcome::Ignored,
            }
            return Outcome::Used;
        }
        match key.key {
            Key::Up => self.scroll_by(-1, 0),
            Key::Down => self.scroll_by(1, 0),
            Key::Left => self.scroll_by(0, -ACROSS),
            Key::Right => self.scroll_by(0, ACROSS),
            Key::PageUp => self.scroll_by(-page, 0),
            Key::PageDown => self.scroll_by(page, 0),
            Key::Home => self.show_from(0),
            Key::End => self.show_from(u32::MAX),
            Key::Tab => {
                if !self.cycle(!key.shift) && self.embedded {
                    return Outcome::Ignored;
                }
            }
            Key::Enter => {
                if let Some(focus) = self.tab().shown.as_ref().and_then(|s| s.focus) {
                    self.activate(focus, false);
                }
            }
            Key::Backspace => self.back(),
            Key::F(5) => self.reload(),
            Key::Esc => {
                let tab = &mut self.tabs[self.active];
                if tab.loading.take().is_some() {
                    self.message = Some("stopped".into());
                } else if !self.drop_found() {
                    if let Some(shown) = &mut self.tabs[self.active].shown {
                        shown.focus = None;
                    }
                    self.message = None;
                }
            }
            _ => match typed(key) {
                'q' | 'Q' => return Outcome::Quit,
                'k' => self.scroll_by(-1, 0),
                'j' => self.scroll_by(1, 0),
                // On a control the space bar presses it.
                ' ' => match self.focused_control() {
                    Some(control) => self.press(control),
                    None => self.scroll_by(page, 0),
                },
                'g' => self.show_from(0),
                'G' => self.show_from(u32::MAX),
                'H' => self.back(),
                'L' => self.forward(),
                'r' => self.reload(),
                'o' => self.edit_address(),
                't' => self.new_tab(),
                'x' => self.close_tab(self.active),
                'u' => self.reopen_tab(),
                'J' | ']' => self.select_tab((self.active + 1) % self.tabs.len()),
                'K' | '[' => {
                    let count = self.tabs.len();
                    self.select_tab((self.active + count - 1) % count);
                }
                'f' => self.number(false, String::new()),
                'F' => self.number(!self.embedded, String::new()),
                digit @ '1'..='9' => self.number(false, digit.to_string()),
                'd' => self.bookmark(),
                'b' => self.open("about:bookmarks"),
                'v' => self.open("about:history"),
                '?' => self.open("about:help"),
                '/' => {
                    self.drop_found();
                    self.overlay = Overlay::Find {
                        editor: Editor::new("", false),
                        from: self.scroll(),
                    };
                }
                'n' => self.step_found(true),
                'N' => self.step_found(false),
                'R' => self.toggle_reader(),
                'm' => self.jump_to_main(),
                'i' => self.view_picture(),
                'c' => {
                    self.colors = match self.colors {
                        Colors::Page => Colors::Terminal,
                        Colors::Terminal => Colors::Page,
                    };
                }
                _ => return Outcome::Ignored,
            },
        }
        Outcome::Used
    }

    /// The control that has the keyboard.
    fn focused_control(&self) -> Option<u32> {
        let shown = self.tab().shown.as_ref()?;
        match shown.layout.targets.get(shown.focus? as usize)? {
            &Target::Field { control, .. } => Some(control),
            _ => None,
        }
    }

    fn new_tab(&mut self) {
        let tabs = self.tabs.len();
        let home = Url::parse("about:home").ok();
        if let Some(home) = home {
            self.open_tab(home, How::Typed, None, false);
        }
        if self.tabs.len() > tabs {
            self.overlay = Overlay::Address(Editor::new("", false));
        }
    }

    fn bookmark(&mut self) {
        let url = self.url().to_string();
        let entry = self.tab().entry();
        if url.is_empty() || url.starts_with("about:") || entry.is_some_and(Entry::refused) {
            self.message = Some("this page cannot be bookmarked".into());
            return;
        }
        if entry.is_some_and(|e| self.secrets.holds(&e.url)) {
            self.message = Some("not bookmarked: the address holds a password".into());
            return;
        }
        let title = self.title().to_string();
        self.message = Some(if self.store.toggle_bookmark(&url, &title) {
            "bookmarked".into()
        } else {
            "bookmark removed".into()
        });
    }

    fn toggle_reader(&mut self) {
        let has_main = self.tab().page().is_some_and(|p| p.main.is_some());
        let tab = &mut self.tabs[self.active];
        let Some(entry) = tab.entries.get_mut(tab.at) else {
            return;
        };
        if !entry.reader && !has_main {
            self.message = Some("no main text was found on this page".into());
            return;
        }
        entry.reader = !entry.reader;
        entry.scroll = 0;
        self.message = None;
        if let Some(shown) = &mut tab.shown {
            shown.focus = None;
            shown.editor = None;
        }
    }

    /// Scrolls to where the main text starts.
    fn jump_to_main(&mut self) {
        let tab = self.tab();
        let row = tab
            .shown
            .as_ref()
            .zip(tab.page())
            .and_then(|(shown, page)| {
                let main = page.main?;
                // The first of it that has a place of its own.
                page.dom.descendants(main).find_map(|node| {
                    let place = shown.layout.places.iter().find(|p| p.0 == node);
                    place.map(|p| p.1)
                })
            });
        match row {
            Some(row) => self.scroll_to(row),
            None => self.message = Some("no main text was found on this page".into()),
        }
    }

    /// Goes to an end of the page: row `row`, from its left edge.
    fn show_from(&mut self, row: u32) {
        if let Some(shown) = &mut self.tabs[self.active].shown {
            shown.left = 0;
        }
        self.scroll_to(row);
    }

    /// Moves the keyboard to the next or previous link or field, scrolling to it. Returns `false` if
    /// there is none, or if an embedded browser is left by going past the last.
    fn cycle(&mut self, forward: bool) -> bool {
        let rows = self.view_rows();
        let scroll = self.scroll();
        let Some(shown) = &mut self.tabs[self.active].shown else {
            return false;
        };
        shown.editor = None;
        let layout = shown.layout.clone();
        // What can be chosen, with its first row.
        let mut all: Vec<(u32, u32)> = Vec::new();
        for (row, line) in layout.lines.iter().enumerate() {
            for span in &line.spans {
                if let Some(t) = span.target {
                    all.push((t, row as u32));
                }
            }
        }
        for slot in &layout.pictures {
            if let Some(t) = slot.target {
                all.push((t, slot.y));
            }
        }
        all.retain(|&(t, _)| {
            !matches!(
                layout.targets.get(t as usize),
                Some(Target::Label(_) | Target::Field { line: 1.., .. }) | None
            )
        });
        all.sort_unstable();
        all.dedup_by_key(|l| l.0);
        if all.is_empty() {
            return false;
        }
        let visible = |row: u32| row >= scroll && row < scroll + rows;
        let at = shown
            .focus
            .and_then(|f| all.iter().position(|l| l.0 == f))
            .filter(|&i| visible(all[i].1));
        if self.embedded && at == Some(if forward { all.len() - 1 } else { 0 }) {
            shown.focus = None;
            return false;
        }
        let next = match at {
            Some(i) if forward => (i + 1) % all.len(),
            Some(i) => (i + all.len() - 1) % all.len(),
            // Start from what is on screen.
            None if forward => all.iter().position(|l| l.1 >= scroll).unwrap_or(0),
            None => all
                .iter()
                .rposition(|l| l.1 < scroll + rows)
                .unwrap_or(all.len() - 1),
        };
        let target = all[next].0;
        shown.focus = Some(target);
        self.message = None;
        if let Some(&Target::Field { control, .. }) = layout.targets.get(target as usize) {
            self.write_in(control);
        }
        self.reveal_target(target);
        true
    }

    /// Gives the keyboard to a field, if it is one that is written in.
    fn write_in(&mut self, control: u32) {
        let tab = &mut self.tabs[self.active];
        let (Some(shown), Some(entry)) = (&mut tab.shown, tab.entries.get(tab.at)) else {
            return;
        };
        let Some(page) = &entry.page else {
            return;
        };
        let Some(found) = page.forms.control(control) else {
            return;
        };
        if !found.kind.writes() || found.disabled {
            return;
        }
        let area = found.kind == ControlKind::Area;
        let mut editor = Editor::new("", area);
        editor.set_text(page.forms.text(control, &entry.state));
        // Writing goes on where the text ends.
        editor.motion(Motion::Finish, false, 0);
        shown.focus = field_target(&shown.layout, control);
        shown.editor = Some((control, editor));
    }

    /// Does what choosing a target does.
    pub(super) fn activate(&mut self, target: u32, new_tab: bool) {
        let Some(shown) = &self.tab().shown else {
            return;
        };
        let Some(found) = shown.layout.targets.get(target as usize).cloned() else {
            return;
        };
        self.message = None;
        match found {
            // An embedded browser has one tab.
            Target::Link(url) => self.follow(url, new_tab && !self.embedded),
            Target::Field { control, .. } | Target::Label(control) => self.press(control),
            Target::Expand(node) | Target::Collapse(node) => {
                let tab = &mut self.tabs[self.active];
                if let Some(entry) = tab.entries.get_mut(tab.at) {
                    if !entry.expanded.remove(&node) {
                        entry.expanded.insert(node);
                    }
                    entry.menus += 1;
                }
            }
        }
    }

    fn follow(&mut self, url: Url, new_tab: bool) {
        let Some(page) = self.tab().page() else {
            return;
        };
        let from = Origin {
            url: page.url.clone(),
            space: page.space,
        };
        if url.scheme() == "javascript" {
            self.message = Some("this link needs JavaScript".into());
            return;
        }
        if url.scheme() == "mailto" {
            self.message = Some(format!("mail address: {}", url.path()));
            return;
        }
        if new_tab {
            self.open_tab(url, How::Link, Some(from), true);
            self.message = Some("opened in a new tab: J and K change tabs".into());
            return;
        }
        // A link to another place of this page only scrolls.
        let same = without_fragment(&url) == without_fragment(&page.url);
        if let Some(fragment) = url.fragment().filter(|_| same) {
            let Some(shown) = &self.tab().shown else {
                return;
            };
            let top = fragment.is_empty() || fragment == "top";
            let row = shown.layout.anchors.get(fragment).copied();
            let Some(row) = row.or_else(|| top.then_some(0)) else {
                return;
            };
            let tab = &mut self.tabs[self.active];
            if let Some(mut entry) = tab.entry().cloned() {
                entry.url = url;
                entry.scroll = row;
                tab.entries.truncate(tab.at + 1);
                tab.entries.push(entry);
                if tab.entries.len() > self.client.limits.tab_history.max(1) {
                    tab.entries.remove(0);
                }
                tab.at = tab.entries.len() - 1;
            }
            self.clamp();
            return;
        }
        self.navigate(url, How::Link, Some(from), None);
    }

    /// Does what pressing a control does.
    fn press(&mut self, control: u32) {
        let tab = &mut self.tabs[self.active];
        let (Some(shown), Some(entry)) = (&mut tab.shown, tab.entries.get_mut(tab.at)) else {
            return;
        };
        let Some(page) = entry.page.clone() else {
            return;
        };
        let Some(found) = page.forms.control(control) else {
            return;
        };
        if found.disabled {
            self.message = Some("this is disabled".into());
            return;
        }
        shown.focus = field_target(&shown.layout, control);
        shown.editor = None;
        match found.kind {
            ControlKind::Text | ControlKind::Password | ControlKind::Area => {
                self.write_in(control);
                if let Some(target) = self.tab().shown.as_ref().and_then(|s| s.focus) {
                    self.reveal_target(target);
                }
            }
            ControlKind::Checkbox => {
                let on = !page.forms.checked(control, &entry.state);
                page.forms.check(control, on, &mut entry.state);
            }
            ControlKind::Radio => page.forms.check(control, true, &mut entry.state),
            ControlKind::Select => {
                let chosen = page.forms.chosen(control, &entry.state);
                let at = chosen.first().copied().unwrap_or(0);
                if !found.choices.is_empty() {
                    self.overlay = Overlay::Choose {
                        control,
                        at,
                        top: 0,
                    };
                }
            }
            ControlKind::Submit | ControlKind::Image => {
                if page.forms.submits(control) {
                    self.submit(control, Some(control));
                } else {
                    self.message = Some("this button needs JavaScript".into());
                }
            }
            ControlKind::Reset => page.forms.reset(control, &mut entry.state),
            ControlKind::Button => self.message = Some("this button needs JavaScript".into()),
            ControlKind::File => self.message = Some("files cannot be sent".into()),
            ControlKind::Hidden => {}
        }
    }

    /// Sends the form of `control`, asking first if a password would travel unprotected.
    fn submit(&mut self, control: u32, submitter: Option<u32>) {
        let Some(entry) = self.tab().entry() else {
            return;
        };
        let Some(page) = entry.page.clone() else {
            return;
        };
        let from = Sender {
            url: &page.url,
            base: &page.base,
            encoding: page.encoding,
            limit: self.client.limits.form_bytes,
        };
        let sent = page.forms.submit(control, submitter, &entry.state, &from);
        let sent = match sent {
            Ok(sent) => sent,
            Err(why) => {
                self.message = Some(why.into());
                return;
            }
        };
        let plain = sent.url.scheme() == "http";
        let question = if plain && sent.password {
            Some("Send the password without encryption? (y/n)")
        } else if plain && sent.post.is_some() && page.url.scheme() == "https" {
            Some("Send this form without encryption? (y/n)")
        } else {
            None
        };
        // Kept from now on, also if the answer puts it in an address again.
        for password in &sent.passwords {
            self.secrets.password(password);
        }
        if sent.password && sent.post.is_none() {
            self.secrets.address(&sent.url);
        }
        let from = Origin {
            url: page.url.clone(),
            space: page.space,
        };
        let post = sent
            .post
            .map(|(content_type, body)| Arc::new(Post { content_type, body }));
        match question {
            Some(question) => {
                let request = Request {
                    url: sent.url,
                    how: How::Form,
                    kind: Kind::Page,
                    from: Some(from),
                    reload: false,
                    post,
                    restricted: false,
                    cross_site: false,
                };
                let mut entry = Entry::new(request.clone());
                entry.reader = self.reader;
                self.overlay = Overlay::Confirm {
                    question,
                    held: Box::new(Held {
                        request,
                        step: Step::New,
                        entry,
                    }),
                };
            }
            None => self.navigate(sent.url, How::Form, Some(from), post),
        }
    }

    /// The target drawn at a cell of the screen.
    fn target_at(&self, col: u16, row: u16) -> Option<u32> {
        let (at_row, x) = self.page_cell(col, row)?;
        let layout = &self.tab().shown.as_ref()?.layout;
        let line = layout.lines.get(at_row as usize);
        line.and_then(|line| {
            line.spans
                .iter()
                .find(|s| x >= s.x && x < s.x + s.width)?
                .target
        })
        .or_else(|| {
            let slot = self.picture_at(col, row)?;
            layout.pictures[slot].target
        })
    }

    /// The row and column of the page at a cell of the screen.
    fn page_cell(&self, col: u16, row: u16) -> Option<(u32, u32)> {
        let shown = self.tab().shown.as_ref()?;
        let row = u32::from(row.checked_sub(self.chrome().0)?);
        if row >= self.view_rows() {
            return None;
        }
        let margin = paint::margin(&shown.layout, u32::from(self.size.0));
        let x = (u32::from(col) + shown.left).checked_sub(margin)?;
        Some((self.scroll() + row, x))
    }

    fn picture_at(&self, col: u16, row: u16) -> Option<usize> {
        let (row, x) = self.page_cell(col, row)?;
        self.tab()
            .shown
            .as_ref()?
            .layout
            .pictures
            .iter()
            .position(|p| x >= p.x && x < p.x + p.cols && row >= p.y && row < p.y + p.rows)
    }

    fn mouse(&mut self, mouse: &MouseEvent) -> Outcome {
        let left = mouse.kind == MouseKind::Down(MouseButton::Left);
        let pressed = matches!(mouse.kind, MouseKind::Down(_));
        match &self.overlay {
            Overlay::None => {}
            Overlay::Choose { control, top, .. } => {
                let (control, top) = (*control, *top);
                if left {
                    self.overlay = Overlay::None;
                    if let Some(at) = self.option_at(control, top, mouse.col, mouse.row) {
                        let multiple = self
                            .tab()
                            .page()
                            .and_then(|p| p.forms.control(control))
                            .is_some_and(|c| c.multiple);
                        self.choose(control, at);
                        if multiple {
                            self.overlay = Overlay::Choose { control, at, top };
                        }
                    }
                    return Outcome::Used;
                }
                return Outcome::Ignored;
            }
            // A question waits for its answer.
            Overlay::Confirm { .. } => return Outcome::Ignored,
            Overlay::Address(_) | Overlay::Find { .. } => {
                if !pressed {
                    return Outcome::Ignored;
                }
                self.overlay = Overlay::None;
            }
            Overlay::Numbers { .. } | Overlay::Picture { .. } => {
                if !pressed {
                    return Outcome::Ignored;
                }
                self.overlay = Overlay::None;
                return Outcome::Used;
            }
        }
        match mouse.kind {
            MouseKind::WheelUp => self.scroll_by(-3, 0),
            MouseKind::WheelDown => self.scroll_by(3, 0),
            MouseKind::WheelLeft => self.scroll_by(0, -ACROSS),
            MouseKind::WheelRight => self.scroll_by(0, ACROSS),
            MouseKind::Down(button) => return self.click(button, mouse.col, mouse.row),
            MouseKind::Moved => {
                let hover = self.target_at(mouse.col, mouse.row);
                if hover == self.hover {
                    return Outcome::Ignored;
                }
                self.hover = hover;
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Used
    }

    fn click(&mut self, button: MouseButton, col: u16, row: u16) -> Outcome {
        let left = button == MouseButton::Left;
        let middle = button == MouseButton::Middle;
        if !left && !middle {
            return Outcome::Ignored;
        }
        let (top, _) = self.chrome();
        // The tab bar.
        if top == 2 && row == 0 {
            let width = usize::from(col);
            for tab in self.tab_places() {
                if width >= tab.start && width < tab.end {
                    if middle || tab.close == Some(width) {
                        self.close_tab(tab.index);
                    } else {
                        self.select_tab(tab.index);
                    }
                    return Outcome::Used;
                }
            }
            if left {
                self.new_tab();
            }
            return Outcome::Used;
        }
        // The address bar.
        if top > 0 && row == top - 1 {
            if left {
                match col {
                    0..=2 => self.back(),
                    3..=4 => self.forward(),
                    5..=6 => self.reload(),
                    _ => self.edit_address(),
                }
            }
            return Outcome::Used;
        }
        if let Some(target) = self.target_at(col, row) {
            if let Some(shown) = &mut self.tabs[self.active].shown {
                shown.focus = Some(target);
                shown.editor = None;
            }
            self.activate(target, middle);
        } else if let Some(at) = self.picture_at(col, row).filter(|_| left) {
            self.show_picture(at);
        } else if let Some(shown) = &mut self.tabs[self.active].shown {
            // A click elsewhere takes the keyboard away from a field.
            shown.editor = None;
            shown.focus = None;
        }
        Outcome::Used
    }
}
