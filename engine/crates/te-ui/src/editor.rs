//! The text being edited in a `TextInput` or `TextArea`: cursor, selection and scrolling.
//!
//! The cursor is a byte position that is always at a grapheme boundary, so an accented letter or a family
//! of emoji is moved over and deleted as one thing.

use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use te_core::input::{Key, KeyEvent, KeyKind};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::text::{cluster_width, text_width, wrap};

/// Longest text a field accepts, in bytes.
pub const MAX_TEXT: usize = 4 * 1024 * 1024;

/// A movement of the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// One cluster back.
    Left,
    /// One cluster forward.
    Right,
    /// To the start of the word.
    WordLeft,
    /// Past the end of the word.
    WordRight,
    /// To the start of the line on screen.
    Home,
    /// To the end of the line on screen.
    End,
    /// This many lines up (negative) or down.
    Lines(isize),
    /// To the start of the text.
    Start,
    /// To the end of the text.
    Finish,
}

/// What a key did to a field that used it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyUse {
    /// The text changed.
    pub changed: bool,
    /// Enter was pressed in a field of one line.
    pub submit: bool,
}

/// The character the key writes, if it writes one.
fn typed(event: &KeyEvent) -> Option<char> {
    // AltGr may arrive as Ctrl and Alt together; one of them alone is a shortcut.
    event
        .text
        .filter(|c| !c.is_control() && event.ctrl == event.alt)
}

/// An editable text.
#[derive(Debug, Clone, Default)]
pub struct Editor {
    text: String,
    cursor: usize,
    /// Where the selection started, if there is one.
    anchor: Option<usize>,
    /// The column that up and down try to keep.
    goal: Option<usize>,
    /// Whether it may hold several lines.
    pub(crate) multiline: bool,
    /// Most characters that writing may bring the text to, if it is bounded.
    max_chars: Option<usize>,
    /// Columns scrolled to the right.
    pub(crate) scroll_x: usize,
    /// Lines scrolled down.
    pub(crate) scroll_y: usize,
    /// The cursor moved: the view has to follow it.
    pub(crate) follow: bool,
    /// The lines of the text at one width, so that a long text is not wrapped on every frame.
    wrapped: Wrapped,
}

/// The lines of a text, as byte ranges.
pub type Lines = Arc<Vec<Range<usize>>>;

/// The lines of the text wrapped at a width, until the text changes.
#[derive(Debug, Default)]
struct Wrapped(Mutex<Option<(usize, Lines)>>);

impl Clone for Wrapped {
    fn clone(&self) -> Self {
        Wrapped::default()
    }
}

/// Keeps what can be written: line breaks only if `multiline`, tabs as spaces, no other control characters.
fn clean(text: &str, multiline: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' if multiline => out.push('\n'),
            '\n' => out.push(' '),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// The longest prefix of `text` of whole clusters and at most `max` characters.
fn clusters(text: &str, max: usize) -> &str {
    let mut chars = 0;
    let end = text.grapheme_indices(true).find_map(|(at, cluster)| {
        chars += cluster.chars().count();
        (chars > max).then_some(at)
    });
    &text[..end.unwrap_or(text.len())]
}

/// The longest prefix of `text` of at most `max` bytes.
fn prefix(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl Editor {
    /// A field with `text` and the cursor at its end.
    pub fn new(text: &str, multiline: bool) -> Self {
        let mut editor = Editor {
            multiline,
            ..Editor::default()
        };
        editor.set_text(text);
        editor
    }

    /// Bounds what writing and pasting may bring the text to, in characters: what does not fit is left
    /// out. A text given whole with [`Editor::set_text`] is not cut.
    pub fn set_max_chars(&mut self, most: Option<usize>) {
        self.max_chars = most;
    }

    /// The text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The cursor, as a byte position in the text.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// To call after every change of the text.
    fn changed(&mut self) {
        *self
            .wrapped
            .0
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Replaces the whole text and puts the cursor at the end (at the start if it has several lines).
    pub fn set_text(&mut self, text: &str) {
        let cleaned = clean(text, self.multiline);
        self.text = prefix(&cleaned, MAX_TEXT).to_string();
        self.changed();
        self.cursor = if self.multiline { 0 } else { self.text.len() };
        self.anchor = None;
        self.goal = None;
        (self.scroll_x, self.scroll_y) = (0, 0);
        self.follow = true;
    }

    /// The selected part of the text.
    pub fn selection(&self) -> Option<Range<usize>> {
        let anchor = self.anchor?;
        (anchor != self.cursor).then(|| anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    /// The selected text, or `""`.
    pub fn selected_text(&self) -> &str {
        self.selection().map_or("", |r| &self.text[r])
    }

    /// Selects everything.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
        self.follow = true;
    }

    /// Deletes the selection. Returns `true` if there was one.
    pub fn delete_selection(&mut self) -> bool {
        let selection = self.selection();
        self.anchor = None;
        let Some(range) = selection else {
            return false;
        };
        self.follow = true;
        self.cursor = range.start;
        self.text.replace_range(range, "");
        self.changed();
        self.snap();
        true
    }

    /// Writes `text` at the cursor, over the selection. Returns `true` if the text changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let cleaned = clean(text, self.multiline);
        if cleaned.is_empty() {
            return false;
        }
        let removed = self.delete_selection();
        let mut added = prefix(&cleaned, MAX_TEXT.saturating_sub(self.text.len()));
        if let Some(most) = self.max_chars {
            added = clusters(added, most.saturating_sub(self.text.chars().count()));
        }
        self.text.insert_str(self.cursor, added);
        self.changed();
        self.cursor += added.len();
        self.goal = None;
        self.follow = true;
        self.snap();
        removed || !added.is_empty()
    }

    /// Indents, as Tab does in a code editor. With a selection, four spaces go before every line it
    /// touches, and the text stays selected; without one, spaces are written up to the next column that is
    /// a multiple of four. Returns `true` if the text changed.
    pub fn indent(&mut self) -> bool {
        let Some(range) = self.selection() else {
            let start = self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1);
            let column = text_width(&self.text[start..self.cursor]);
            return self.insert(&"    "[column % 4..]);
        };
        let first = self.text[..range.start].rfind('\n').map_or(0, |at| at + 1);
        // A selection that ends at the start of a line does not reach into it.
        let starts: Vec<usize> = std::iter::once(first)
            .chain(
                self.text[first..range.end]
                    .match_indices('\n')
                    .map(|(at, _)| first + at + 1),
            )
            .filter(|&at| {
                at < range.end && !matches!(self.text[at..].bytes().next(), None | Some(b'\n'))
            })
            .collect();
        if starts.is_empty() || self.text.len() + starts.len() * 4 > MAX_TEXT {
            return false;
        }
        // Where a position ends up: the selection keeps covering the same characters, and one that
        // starts at the start of a line takes the new spaces in.
        let moved =
            |position: usize| position + 4 * starts.iter().filter(|&&at| at < position).count();
        let anchor = self.anchor.map(moved);
        let cursor = moved(self.cursor);
        for &at in starts.iter().rev() {
            self.text.insert_str(at, "    ");
        }
        (self.anchor, self.cursor) = (anchor, cursor);
        self.changed();
        self.goal = None;
        self.follow = true;
        true
    }

    /// Deletes the cluster (or word) before the cursor, or the selection.
    pub fn backspace(&mut self, word: bool) -> bool {
        self.erase(if word { Motion::WordLeft } else { Motion::Left })
    }

    /// Deletes the cluster (or word) after the cursor, or the selection.
    pub fn delete(&mut self, word: bool) -> bool {
        self.erase(if word {
            Motion::WordRight
        } else {
            Motion::Right
        })
    }

    fn erase(&mut self, motion: Motion) -> bool {
        self.goal = None;
        if self.delete_selection() {
            return true;
        }
        let from = self.cursor;
        let to = self.target(motion, 0);
        if from == to {
            return false;
        }
        self.follow = true;
        self.cursor = from.min(to);
        self.text.replace_range(from.min(to)..from.max(to), "");
        self.changed();
        self.snap();
        true
    }

    /// Moves the cursor past the cluster it ended up inside of, if an edit joined two.
    fn snap(&mut self) {
        let mut boundary = GraphemeCursor::new(self.cursor, self.text.len(), true);
        if !boundary.is_boundary(&self.text, 0).unwrap_or(true) {
            self.cursor = self.next(self.cursor);
        }
    }

    fn previous(&self, at: usize) -> usize {
        GraphemeCursor::new(at, self.text.len(), true)
            .prev_boundary(&self.text, 0)
            .ok()
            .flatten()
            .unwrap_or(0)
    }

    fn next(&self, at: usize) -> usize {
        GraphemeCursor::new(at, self.text.len(), true)
            .next_boundary(&self.text, 0)
            .ok()
            .flatten()
            .unwrap_or(self.text.len())
    }

    /// The lines on screen for a field `width` cells wide (0 = lines are not wrapped).
    pub fn lines(&self, width: usize) -> Lines {
        let mut wrapped = self
            .wrapped
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &*wrapped {
            Some((of, lines)) if *of == width => Arc::clone(lines),
            _ => {
                let lines = Arc::new(wrap(&self.text, width));
                *wrapped = Some((width, Arc::clone(&lines)));
                lines
            }
        }
    }

    /// The line and column of the cursor among [`Editor::lines`].
    pub fn position(&self, lines: &[Range<usize>]) -> (usize, usize) {
        let line = lines
            .iter()
            .rposition(|l| l.start <= self.cursor)
            .unwrap_or(0);
        let start = lines.get(line).map_or(0, |l| l.start);
        (line, text_width(&self.text[start..self.cursor]))
    }

    /// The position at a column of a line.
    fn at(&self, lines: &[Range<usize>], line: usize, column: usize) -> usize {
        let Some(range) = lines.get(line) else {
            return self.text.len();
        };
        // In a wrapped line, the position after its last cluster belongs to the next line.
        let soft = lines.get(line + 1).is_some_and(|n| n.start == range.end);
        let mut used = 0;
        let mut at = range.start;
        for cluster in self.text[range.clone()].graphemes(true) {
            let width = cluster_width(cluster);
            let last = soft && at + cluster.len() == range.end;
            if used + width > column || last {
                break;
            }
            used += width;
            at += cluster.len();
        }
        at
    }

    fn target(&self, motion: Motion, width: usize) -> usize {
        match motion {
            Motion::Left => self.previous(self.cursor),
            Motion::Right => self.next(self.cursor),
            Motion::WordLeft => self.text[..self.cursor]
                .split_word_bound_indices()
                .rfind(|(_, word)| !word.trim().is_empty())
                .map_or(0, |(i, _)| i),
            Motion::WordRight => self.text[self.cursor..]
                .split_word_bound_indices()
                .find(|(_, word)| !word.trim().is_empty())
                .map_or(self.text.len(), |(i, word)| self.cursor + i + word.len()),
            Motion::Start => 0,
            Motion::Finish => self.text.len(),
            Motion::Home | Motion::End | Motion::Lines(_) => {
                let lines = self.lines(width);
                let (line, column) = self.position(&lines);
                match motion {
                    Motion::Home => lines[line].start,
                    Motion::End => self.at(&lines, line, usize::MAX),
                    Motion::Lines(delta) => {
                        let column = self.goal.unwrap_or(column);
                        match line.checked_add_signed(delta) {
                            None => 0,
                            Some(to) if to >= lines.len() => self.text.len(),
                            Some(to) => self.at(&lines, to, column),
                        }
                    }
                    _ => self.cursor,
                }
            }
        }
    }

    /// Moves the cursor. `select` keeps or starts a selection; `width` is that of [`Editor::lines`].
    pub fn motion(&mut self, motion: Motion, select: bool, width: usize) {
        let goal = match motion {
            Motion::Lines(_) => Some(
                self.goal
                    .unwrap_or_else(|| self.position(&self.lines(width)).1),
            ),
            _ => None,
        };
        self.goal = goal;
        self.follow = true;
        // Without Shift, left and right leave a selection at its matching end.
        if !select && let Some(range) = self.selection() {
            match motion {
                Motion::Left => {
                    (self.cursor, self.anchor) = (range.start, None);
                    return;
                }
                Motion::Right => {
                    (self.cursor, self.anchor) = (range.end, None);
                    return;
                }
                _ => {}
            }
        }
        let to = self.target(motion, width);
        self.anchor = select.then(|| self.anchor.unwrap_or(self.cursor));
        self.cursor = to;
    }

    /// Takes in a key press the way every text field of the engine does: writing, moving, selecting with
    /// Shift, deleting, Ctrl+A, Ctrl+X and Ctrl+V. `width` is that of [`Editor::lines`], `page` the rows
    /// PageUp and PageDown move, and a `secret` text is never put in the clipboard. `None` if the key is
    /// not for a field.
    pub fn key(
        &mut self,
        event: &KeyEvent,
        width: usize,
        page: usize,
        secret: bool,
        clipboard: &mut String,
    ) -> Option<KeyUse> {
        let multiline = self.multiline;
        let page = page.max(1) as isize;
        let (ctrl, shift) = (event.ctrl, event.shift);
        let motion = match event.key {
            Key::Left if ctrl => Some(Motion::WordLeft),
            Key::Right if ctrl => Some(Motion::WordRight),
            Key::Left => Some(Motion::Left),
            Key::Right => Some(Motion::Right),
            Key::Home if ctrl => Some(Motion::Start),
            Key::End if ctrl => Some(Motion::Finish),
            Key::Home => Some(Motion::Home),
            Key::End => Some(Motion::End),
            Key::Up if multiline => Some(Motion::Lines(-1)),
            Key::Down if multiline => Some(Motion::Lines(1)),
            Key::PageUp if multiline => Some(Motion::Lines(-page)),
            Key::PageDown if multiline => Some(Motion::Lines(page)),
            _ => None,
        };
        let mut used = KeyUse::default();
        if let Some(c) = typed(event) {
            used.changed = self.insert(c.encode_utf8(&mut [0; 4]));
            return Some(used);
        }
        if let Some(motion) = motion.filter(|_| !event.alt) {
            self.motion(motion, shift, width);
            return Some(used);
        }
        match event.key {
            Key::Backspace => used.changed = self.backspace(ctrl),
            Key::Delete => used.changed = self.delete(ctrl),
            Key::Enter if multiline && !ctrl && !event.alt => used.changed = self.insert("\n"),
            Key::Enter if !ctrl && !event.alt => used.submit = event.kind == KeyKind::Press,
            Key::Char('a') if ctrl && !event.alt => self.select_all(),
            Key::Char('x') if ctrl && !event.alt => {
                if !secret && self.selection().is_some() {
                    *clipboard = self.selected_text().to_string();
                    used.changed = self.delete_selection();
                }
            }
            Key::Char('v') if ctrl && !event.alt => used.changed = self.insert(clipboard),
            _ => return None,
        }
        Some(used)
    }

    /// Puts the cursor where the mouse points: a line and a column of the text. `select` extends.
    pub fn click(&mut self, line: usize, column: usize, select: bool, width: usize) {
        let lines = self.lines(width);
        let to = self.at(&lines, line.min(lines.len().saturating_sub(1)), column);
        if select {
            self.anchor = Some(self.anchor.unwrap_or(self.cursor));
        } else {
            self.anchor = Some(to);
        }
        self.cursor = to;
        self.goal = None;
        self.follow = true;
    }

    /// Scrolls so that the cursor is inside a view of `width` × `height` cells.
    pub(crate) fn reveal(&mut self, width: usize, height: usize, wrap_width: usize) {
        self.follow = false;
        let lines = self.lines(wrap_width);
        let (line, column) = self.position(&lines);
        let height = height.max(1);
        if line < self.scroll_y {
            self.scroll_y = line;
        } else if line >= self.scroll_y + height {
            self.scroll_y = line + 1 - height;
        }
        self.scroll_y = self.scroll_y.min(lines.len().saturating_sub(height));
        if wrap_width > 0 || column < self.scroll_x {
            self.scroll_x = if wrap_width > 0 { 0 } else { column };
        } else if column >= self.scroll_x + width.max(1) {
            self.scroll_x = column + 1 - width.max(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_are_one_step() {
        let family = "👨\u{200d}👩\u{200d}👧";
        let mut e = Editor::new(&format!("a{family}é漢"), false);
        e.backspace(false);
        e.backspace(false);
        assert_eq!(e.text(), format!("a{family}"));
        e.motion(Motion::Left, false, 0);
        assert_eq!(e.cursor(), 1);
        assert!(e.delete(false));
        assert_eq!(e.text(), "a");
        assert!(!e.delete(false));
    }

    #[test]
    fn selection_is_replaced_by_typing() {
        let mut e = Editor::new("hello world", false);
        e.motion(Motion::WordLeft, true, 0);
        assert_eq!(e.selected_text(), "world");
        assert!(e.insert("there"));
        assert_eq!(e.text(), "hello there");
        e.select_all();
        assert!(e.backspace(false));
        assert_eq!(e.text(), "");
        assert!(!e.backspace(false));
    }

    #[test]
    fn indenting_goes_to_the_next_stop_or_moves_the_selected_lines() {
        let mut e = Editor::new("ab\n漢x\n\nc", true);
        e.motion(Motion::End, false, 0);
        assert!(e.indent());
        assert_eq!(e.text(), "ab  \n漢x\n\nc");
        assert!(e.indent());
        assert_eq!(e.text(), "ab      \n漢x\n\nc");
        // Columns are cells: an ideograph takes two.
        let mut e = Editor::new("漢x", true);
        e.motion(Motion::Finish, false, 0);
        e.indent();
        assert_eq!(e.text(), "漢x ");
        // Every line the selection touches, blank ones left alone, and nothing is lost.
        let mut e = Editor::new("one\ntwo\n\nthree\nfour", true);
        e.motion(Motion::Right, false, 0);
        e.motion(Motion::Lines(3), true, 0);
        assert_eq!(e.selected_text(), "ne\ntwo\n\nt");
        assert!(e.indent());
        assert_eq!(e.text(), "    one\n    two\n\n    three\nfour");
        assert_eq!(e.selected_text(), "ne\n    two\n\n    t");
        // One that ends where a line starts leaves that line.
        let mut e = Editor::new("one\ntwo", true);
        e.motion(Motion::Lines(1), true, 0);
        assert!(e.indent());
        assert_eq!(e.text(), "    one\ntwo");
        assert_eq!(e.selected_text(), "    one\n");
    }

    #[test]
    fn single_line_fields_take_no_line_breaks_or_controls() {
        let mut e = Editor::new("", false);
        e.insert("a\r\nb\u{1b}\tc");
        assert_eq!(e.text(), "a b    c");
        let mut m = Editor::new("x", true);
        m.motion(Motion::Finish, false, 0);
        m.insert("a\r\nb");
        assert_eq!(m.text(), "xa\nb");
    }

    #[test]
    fn a_bounded_field_takes_what_fits() {
        let mut e = Editor::new("abc", false);
        e.set_max_chars(Some(5));
        assert!(e.insert("defgh"));
        assert_eq!(e.text(), "abcde");
        assert!(!e.insert("x"));
        // What is selected makes room.
        e.motion(Motion::Left, true, 0);
        e.motion(Motion::Left, true, 0);
        assert!(e.insert("123"));
        assert_eq!(e.text(), "abc12");
        // A cluster is not cut in two.
        e.set_text("abc");
        assert!(e.insert("de\u{301}"));
        assert_eq!(e.text(), "abcd");
        // A text that is already too long stays, and only loses.
        e.set_text("abcdefgh");
        assert!(!e.insert("x"));
        e.select_all();
        assert!(e.insert("123456789"));
        assert_eq!(e.text(), "12345");
    }

    #[test]
    fn up_and_down_keep_the_column() {
        let mut e = Editor::new("abcdef\nx\n漢字漢字", true);
        e.motion(Motion::Right, false, 0);
        e.motion(Motion::Right, false, 0);
        e.motion(Motion::Right, false, 0);
        e.motion(Motion::Lines(1), false, 0);
        assert_eq!(e.position(&e.lines(0)), (1, 1));
        e.motion(Motion::Lines(1), false, 0);
        // Column 3 falls inside the second ideograph: the cursor goes before it.
        assert_eq!(e.position(&e.lines(0)), (2, 2));
        e.motion(Motion::Lines(-2), false, 0);
        assert_eq!(e.cursor(), 3);
        e.motion(Motion::Lines(-1), false, 0);
        assert_eq!(e.cursor(), 0);
    }

    #[test]
    fn wrapped_lines_move_and_scroll() {
        let mut e = Editor::new("one two three four", true);
        e.motion(Motion::End, false, 8);
        // The end of a wrapped line is before the space that broke it.
        assert_eq!(e.cursor(), 7);
        e.motion(Motion::Lines(1), false, 8);
        assert_eq!(e.position(&e.lines(8)).0, 1);
        e.motion(Motion::Finish, false, 8);
        e.reveal(8, 2, 8);
        assert_eq!(e.scroll_y, 1);
    }

    #[test]
    fn random_edits_keep_the_cursor_on_a_boundary() {
        let pieces = ["a", " ", "\n", "漢", "e", "\u{301}", "🇪", "\u{200d}", "👩"];
        let mut e = Editor::new("", true);
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..20_000 {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let width = (s >> 40) as usize % 6;
            let select = s & (1 << 30) != 0;
            match s % 8 {
                0 | 1 => {
                    e.insert(pieces[(s >> 8) as usize % pieces.len()]);
                }
                2 => {
                    e.backspace(select);
                }
                3 => {
                    e.delete(select);
                }
                4 => e.motion(Motion::Left, select, width),
                5 => e.motion(Motion::Lines((s >> 16) as isize % 3), select, width),
                6 => e.click(
                    (s >> 16) as usize % 5,
                    (s >> 24) as usize % 9,
                    select,
                    width,
                ),
                _ => e.motion(Motion::WordRight, select, width),
            }
            assert!(e.text().is_char_boundary(e.cursor()), "step {i}");
            e.reveal(5, 2, width);
            if e.text().len() > 200 {
                e.set_text("");
            }
        }
    }
}
