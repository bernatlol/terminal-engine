//! One line of text being written: the address bar and the answer to a page's question.

use te_core::cell::char_width;
use te_core::input::{Key, KeyEvent};

/// Longest text a line holds, in characters.
const LIMIT: usize = 8 * 1024;

#[derive(Debug, Default)]
pub(crate) struct Line {
    text: Vec<char>,
    /// Where the next character goes.
    at: usize,
    /// All of it is chosen: what is typed replaces it.
    all: bool,
}

impl Line {
    /// A line that starts with `text`, chosen.
    pub(crate) fn chosen(text: &str) -> Self {
        let text: Vec<char> = text
            .chars()
            .filter(|c| !c.is_control())
            .take(LIMIT)
            .collect();
        Self {
            at: text.len(),
            all: !text.is_empty(),
            text,
        }
    }

    pub(crate) fn text(&self) -> String {
        self.text.iter().collect()
    }

    pub(crate) fn chosen_whole(&self) -> bool {
        self.all
    }

    pub(crate) fn key(&mut self, key: &KeyEvent) {
        let typed = key.text.filter(|c| !c.is_control() && !key.ctrl);
        let all = std::mem::take(&mut self.all);
        match key.key {
            Key::Char('u') if key.ctrl => self.text.truncate(0),
            Key::Char('a') if key.ctrl => self.all = !self.text.is_empty(),
            Key::Backspace | Key::Delete if all => self.text.clear(),
            Key::Backspace if self.at > 0 => {
                self.at -= 1;
                self.text.remove(self.at);
            }
            Key::Delete if self.at < self.text.len() => {
                self.text.remove(self.at);
            }
            Key::Left => self.at = self.at.saturating_sub(1),
            Key::Right => self.at += 1,
            Key::Home => self.at = 0,
            Key::End => self.at = self.text.len(),
            _ => match typed {
                Some(c) => {
                    if all {
                        self.text.clear();
                        self.at = 0;
                    }
                    if self.text.len() < LIMIT {
                        self.text.insert(self.at.min(self.text.len()), c);
                        self.at += 1;
                    }
                }
                // Keys that do nothing here leave the choice as it was.
                None => self.all = all,
            },
        }
        self.at = self.at.min(self.text.len());
    }

    /// The part that fits in `width` columns with the cursor in sight, and the column of the cursor.
    pub(crate) fn view(&self, width: usize) -> (String, usize) {
        let columns =
            |text: &[char]| -> usize { text.iter().map(|&c| usize::from(char_width(c))).sum() };
        let mut first = 0;
        while first < self.at && columns(&self.text[first..self.at]) + 1 > width {
            first += 1;
        }
        let cursor = columns(&self.text[first..self.at]);
        let mut used = 0;
        let shown: String = self.text[first..]
            .iter()
            .take_while(|&&c| {
                used += usize::from(char_width(c));
                used <= width
            })
            .collect();
        (shown, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(line: &mut Line, key: Key) {
        line.key(&KeyEvent::press(key));
    }

    #[test]
    fn typing_replaces_what_is_chosen_and_edits_at_the_cursor() {
        let mut line = Line::chosen("old");
        press(&mut line, Key::Char('a'));
        press(&mut line, Key::Char('c'));
        press(&mut line, Key::Left);
        press(&mut line, Key::Char('b'));
        assert_eq!(line.text(), "abc");
        press(&mut line, Key::Backspace);
        press(&mut line, Key::Delete);
        assert_eq!(line.text(), "a");
        let mut kept = Line::chosen("page");
        press(&mut kept, Key::End);
        press(&mut kept, Key::Char('s'));
        assert_eq!(kept.text(), "pages");
    }

    #[test]
    fn the_cursor_stays_in_sight() {
        let line = Line::chosen("abcdefgh");
        assert_eq!(line.view(20), ("abcdefgh".to_string(), 8));
        assert_eq!(line.view(4), ("fgh".to_string(), 3));
        assert_eq!(line.view(0), (String::new(), 0));
    }
}
