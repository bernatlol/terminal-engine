//! The text of a `str`, and what makes the usual operations on it cheap.
//!
//! - Building a string with `+=` appends to a buffer instead of copying the whole text each time. The
//!   strings made on the way share that buffer, each one seeing only its own beginning of it, so they
//!   stay as immutable as any other. Reading such a string does not copy it either: see [`Text`].
//! - Indexing counts code points, and the text is UTF-8: the byte offset of every 64th code point of a
//!   non-ASCII text is remembered, as far as it has been needed.

use std::cell::{Cell, OnceCell, RefCell};
use std::fmt;
use std::ops::Deref;
use std::rc::Rc;

/// Concatenations from this many bytes on are kept in a buffer that the next one can append to.
const BUFFERED_FROM: usize = 1024;
/// A byte offset is remembered every this many code points.
const STRIDE: usize = 64;

/// The byte offsets of the code points `STRIDE`, `2 * STRIDE`... of a text, as far as known. They
/// hold for every text that starts with it.
#[derive(Debug, Default)]
struct Marks(Vec<usize>);

impl Marks {
    /// Remembers one more offset, if `text` reaches that far.
    fn extend(&mut self, text: &str) -> bool {
        let last = self.0.last().copied().unwrap_or(0);
        match text.get(last..).and_then(|t| t.char_indices().nth(STRIDE)) {
            Some((at, _)) => {
                self.0.push(last + at);
                true
            }
            None => false,
        }
    }

    /// The byte where the code point `index` of `text` starts; `index` must be inside the text.
    fn byte_of(&mut self, text: &str, index: usize) -> usize {
        let block = index / STRIDE;
        while self.0.len() < block && self.extend(text) {}
        let start = if block == 0 { 0 } else { self.0[block - 1] };
        text[start..]
            .char_indices()
            .nth(index % STRIDE)
            .map_or(text.len(), |(at, _)| start + at)
    }

    /// How many code points of `text` come before the byte `at`, which starts one.
    fn index_of(&mut self, text: &str, at: usize) -> usize {
        while self.0.last().is_none_or(|&last| last < at) && self.extend(text) {}
        let block = self.0.partition_point(|&mark| mark <= at);
        let start = if block == 0 { 0 } else { self.0[block - 1] };
        block * STRIDE + text[start..at].chars().count()
    }
}

#[derive(Debug, Default)]
struct Buffer {
    /// Counted apart from the buffer, so that a [`Text`] can hold on to it while it grows.
    text: Rc<String>,
    marks: Marks,
}

/// The text of a string, held without copying it and without borrowing the heap. Appending to a
/// buffer while a `Text` of it is alive copies the buffer first, so keep it no longer than needed.
#[derive(Clone)]
pub enum Text {
    Whole(Rc<str>),
    /// The first bytes of a buffer.
    Start(Rc<String>, usize),
}

impl Text {
    /// The text as a shared `str`: a copy for a string that lives in a buffer.
    pub fn into_rc(self) -> Rc<str> {
        match self {
            Text::Whole(text) => text,
            Text::Start(..) => Rc::from(&*self),
        }
    }
}

impl Deref for Text {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        match self {
            Text::Whole(text) => text,
            Text::Start(buffer, length) => &buffer[..*length],
        }
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Text {
        Text::Whole(text.into())
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

#[derive(Debug)]
enum Store {
    Own {
        text: Rc<str>,
        marks: OnceCell<Box<RefCell<Marks>>>,
    },
    /// The text is the first `length` bytes of a buffer.
    Shared {
        buffer: Rc<RefCell<Buffer>>,
        length: usize,
    },
}

/// An immutable string. Indexes count code points.
#[derive(Debug)]
pub struct PyStr {
    /// Number of code points; equal to the length in bytes for ASCII text.
    pub chars: usize,
    /// The hash, once asked for, so that looking up a long key does not walk it again; 0 before.
    pub(crate) hash: Cell<u64>,
    store: Store,
}

impl PyStr {
    pub fn new(text: Rc<str>) -> PyStr {
        let chars = if text.is_ascii() {
            text.len()
        } else {
            text.chars().count()
        };
        PyStr::own(text, chars)
    }

    fn own(text: Rc<str>, chars: usize) -> PyStr {
        PyStr {
            chars,
            hash: Cell::new(0),
            store: Store::Own {
                text,
                marks: OnceCell::new(),
            },
        }
    }

    /// Calls `f` with the text, without making a copy of it.
    fn with<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        match &self.store {
            Store::Own { text, .. } => f(text),
            Store::Shared { buffer, length } => f(&buffer.borrow().text[..*length]),
        }
    }

    /// The text, to keep while the heap is used for something else.
    pub fn text(&self) -> Text {
        match &self.store {
            Store::Own { text, .. } => Text::Whole(text.clone()),
            Store::Shared { buffer, length } => Text::Start(buffer.borrow().text.clone(), *length),
        }
    }

    pub fn byte_len(&self) -> usize {
        match &self.store {
            Store::Own { text, .. } => text.len(),
            Store::Shared { length, .. } => *length,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.chars == 0
    }

    pub fn is_ascii(&self) -> bool {
        self.chars == self.byte_len()
    }

    /// Runs `f` with the text and its remembered offsets.
    fn with_marks<R>(&self, f: impl FnOnce(&str, &mut Marks) -> R) -> R {
        match &self.store {
            Store::Own { text, marks } => {
                let marks = marks.get_or_init(Box::default);
                f(text, &mut marks.borrow_mut())
            }
            Store::Shared { buffer, length } => {
                let Buffer { text, marks } = &mut *buffer.borrow_mut();
                f(&text[..*length], marks)
            }
        }
    }

    /// The byte where the code point `index` starts, or the length in bytes past the last one.
    pub fn byte_offset(&self, index: usize) -> usize {
        if index >= self.chars {
            self.byte_len()
        } else if self.is_ascii() {
            index
        } else {
            self.with_marks(|text, marks| marks.byte_of(text, index))
        }
    }

    /// The index of the code point that starts at the byte `at`.
    pub fn char_index(&self, at: usize) -> usize {
        if self.is_ascii() {
            at
        } else {
            self.with_marks(|text, marks| marks.index_of(text, at))
        }
    }

    /// The code point at a valid index.
    pub fn char_at(&self, index: usize) -> char {
        let at = self.byte_offset(index);
        self.with(|text| text[at..].chars().next().expect("index checked"))
    }

    /// The code points `start`, `start + step`..., `count` of them, all of them valid.
    pub fn slice(&self, start: i64, step: i64, count: usize) -> String {
        if count == 0 {
            return String::new();
        }
        if step == 1 {
            let from = self.byte_offset(start as usize);
            let to = self.byte_offset(start as usize + count);
            return self.with(|text| text[from..to].to_string());
        }
        (0..count)
            .map(|i| self.char_at((start + i as i64 * step) as usize))
            .collect()
    }

    /// `a + b`, and the bytes it took beyond those [`PyStr::new_bytes`] counts.
    pub fn concat(a: &PyStr, b: &PyStr) -> (PyStr, usize) {
        let length = a.byte_len() + b.byte_len();
        let chars = a.chars + b.chars;
        if length < BUFFERED_FROM {
            let mut text = String::with_capacity(length);
            a.with(|t| text.push_str(t));
            b.with(|t| text.push_str(t));
            return (PyStr::own(text.into(), chars), 0);
        }
        // `a` can take more at its end if nothing was appended after it yet.
        if let Store::Shared {
            buffer,
            length: own,
        } = &a.store
            && buffer.borrow().text.len() == *own
        {
            match &b.store {
                // `b` is read from the buffer that is about to be written: copy it first.
                Store::Shared { buffer: other, .. } if Rc::ptr_eq(buffer, other) => {
                    let suffix = b.with(str::to_string);
                    Rc::make_mut(&mut buffer.borrow_mut().text).push_str(&suffix);
                }
                _ => b.with(|t| Rc::make_mut(&mut buffer.borrow_mut().text).push_str(t)),
            }
            return (PyStr::shared(buffer.clone(), length, chars), b.byte_len());
        }
        let mut text = String::with_capacity(length);
        a.with(|t| text.push_str(t));
        b.with(|t| text.push_str(t));
        let buffer = Rc::new(RefCell::new(Buffer {
            text: Rc::new(text),
            marks: Marks::default(),
        }));
        (PyStr::shared(buffer, length, chars), length)
    }

    fn shared(buffer: Rc<RefCell<Buffer>>, length: usize, chars: usize) -> PyStr {
        PyStr {
            chars,
            hash: Cell::new(0),
            store: Store::Shared { buffer, length },
        }
    }

    /// The memory that a new string brings with it: what lives in a buffer is counted by the caller of
    /// [`PyStr::concat`], which knows how much of it is new.
    pub fn new_bytes(&self) -> usize {
        match self.store {
            Store::Own { .. } => self.byte_len(),
            Store::Shared { .. } => 0,
        }
    }

    /// The memory the string holds. A buffer counts for the string that reaches its end.
    pub fn held_bytes(&self) -> usize {
        match &self.store {
            Store::Own { text, .. } => text.len(),
            Store::Shared { buffer, length } if buffer.borrow().text.len() == *length => *length,
            Store::Shared { .. } => 0,
        }
    }

    /// Cuts off what was appended after this string, when no other string is left to see it.
    pub fn trim(&mut self) {
        if let Store::Shared { buffer, length } = &mut self.store
            && let Some(buffer) = Rc::get_mut(buffer)
        {
            let Buffer { text, marks } = buffer.get_mut();
            if let Some(text) = Rc::get_mut(text)
                && text.len() > *length
            {
                text.truncate(*length);
                text.shrink_to_fit();
                marks.0.retain(|&mark| mark < *length);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(string: &PyStr) -> Rc<str> {
        string.text().into_rc()
    }

    fn joined(parts: &[&str]) -> Vec<PyStr> {
        let mut all = vec![PyStr::new("".into())];
        for part in parts {
            let next = PyStr::concat(all.last().expect("one"), &PyStr::new((*part).into())).0;
            all.push(next);
        }
        all
    }

    #[test]
    fn strings_that_share_a_buffer_keep_their_own_text() {
        let a = "á".repeat(2000);
        let grown = joined(&[&a, "b", "ç"]);
        let fork = PyStr::concat(&grown[2], &PyStr::new("z".into())).0;
        let doubled = PyStr::concat(&grown[3], &grown[3]).0;
        assert_eq!(&*text(&grown[1]), a);
        assert_eq!(&*text(&grown[2]), format!("{a}b"));
        assert_eq!(&*text(&grown[3]), format!("{a}bç"));
        assert_eq!(&*text(&fork), format!("{a}bz"));
        assert_eq!(&*text(&doubled), format!("{a}bç{a}bç"));
    }

    #[test]
    fn offsets_and_indexes_agree_with_counting() {
        let pieces = ["añ€😀x".repeat(100), "y".into(), "€ñ".repeat(300)];
        let pieces: Vec<&str> = pieces.iter().map(String::as_str).collect();
        let grown = joined(&pieces);
        // The longest first: the offsets the others share are then already there.
        for string in grown.iter().rev() {
            let chars: Vec<(usize, char)> = text(string).char_indices().collect();
            assert_eq!(string.chars, chars.len());
            for (index, &(at, c)) in chars.iter().enumerate().rev().step_by(7) {
                assert_eq!(string.byte_offset(index), at);
                assert_eq!(string.char_index(at), index);
                assert_eq!(string.char_at(index), c);
            }
            assert_eq!(string.byte_offset(chars.len()), string.byte_len());
            assert_eq!(string.char_index(string.byte_len()), chars.len());
        }
    }

    #[test]
    fn a_text_stays_while_its_buffer_grows() {
        let a = "a".repeat(2000);
        let grown = joined(&[&a, "b"]);
        let held = grown[2].text();
        let longer = PyStr::concat(&grown[2], &PyStr::new("c".into())).0;
        assert_eq!(&*held, format!("{a}b"));
        assert_eq!(&*text(&longer), format!("{a}bc"));
        assert_eq!(&*text(&grown[2]), format!("{a}b"));
    }

    #[test]
    fn a_buffer_is_cut_when_only_a_short_string_is_left_of_it() {
        let a = "a".repeat(2000);
        let mut grown = joined(&[&a, &a]);
        let mut short = grown.swap_remove(1);
        short.trim();
        assert_eq!(
            short.held_bytes(),
            0,
            "the longer string still sees the buffer"
        );
        drop(grown);
        short.trim();
        assert_eq!(short.held_bytes(), 2000);
        assert_eq!(&*text(&short), a);
    }
}
