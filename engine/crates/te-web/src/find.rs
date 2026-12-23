//! Finding words in a laid out page. A match may run from the end of a line into the next.

use te_ui::text::cluster_width;
use unicode_segmentation::UnicodeSegmentation;

use crate::layout::Layout;

/// Most matches kept.
const MAX_MATCHES: usize = 5000;

/// Cells of one row that belong to a match; the end is not included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) row: u32,
    pub(crate) x0: u32,
    pub(crate) x1: u32,
    /// The match the search is at.
    pub(crate) current: bool,
}

/// The matches of a search in a page.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// The pieces of each match, one per row it touches.
    matches: Vec<Vec<Mark>>,
    /// The match the search is at.
    pub(crate) current: usize,
}

/// One character of the page as searched, and the cells it is drawn in.
#[derive(Clone, Copy)]
struct At {
    ch: char,
    row: u32,
    x0: u32,
    x1: u32,
}

fn fold(c: char) -> char {
    te_core::input::lower(c)
}

/// The text of the page as one run: the gaps between pieces and the ends of lines count as a space.
fn text(layout: &Layout) -> Vec<At> {
    let mut out: Vec<At> = Vec::new();
    let space = |out: &mut Vec<At>, row: u32, x0: u32, x1: u32| {
        if out.last().is_some_and(|a| a.ch != ' ') {
            out.push(At {
                ch: ' ',
                row,
                x0,
                x1,
            });
        }
    };
    for (row, line) in layout.lines.iter().enumerate() {
        let row = row as u32;
        let mut spans: Vec<_> = line.spans.iter().collect();
        spans.sort_by_key(|s| s.x);
        let mut end = None;
        for span in spans {
            if end.is_some_and(|end| span.x > end) {
                space(&mut out, row, span.x, span.x);
            }
            let mut x = span.x;
            for cluster in span.text.graphemes(true) {
                let size = cluster_width(cluster) as u32;
                for ch in cluster.chars() {
                    if ch.is_whitespace() {
                        space(&mut out, row, x, x + size);
                    } else {
                        out.push(At {
                            ch: fold(ch),
                            row,
                            x0: x,
                            x1: x + size,
                        });
                    }
                }
                x += size;
            }
            end = Some(x);
        }
        space(&mut out, row, u32::MAX, u32::MAX);
    }
    out
}

impl Found {
    /// Every place of `words` in the page, without minding capitals. The current one is the first at or
    /// after row `from`.
    pub(crate) fn search(layout: &Layout, words: &str, from: u32) -> Found {
        let wanted: Vec<char> = words
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .map(fold)
            .collect();
        let mut found = Found::default();
        if wanted.is_empty() {
            return found;
        }
        let page = text(layout);
        // Knuth, Morris and Pratt: the page is walked once however the words repeat.
        let mut back = vec![0; wanted.len()];
        let mut k = 0;
        for i in 1..wanted.len() {
            while k > 0 && wanted[i] != wanted[k] {
                k = back[k - 1];
            }
            if wanted[i] == wanted[k] {
                k += 1;
            }
            back[i] = k;
        }
        let mut k = 0;
        for (i, at) in page.iter().enumerate() {
            while k > 0 && at.ch != wanted[k] {
                k = back[k - 1];
            }
            if at.ch == wanted[k] {
                k += 1;
            }
            if k == wanted.len() {
                found.add(&page[i + 1 - k..=i]);
                k = 0;
                if found.matches.len() >= MAX_MATCHES {
                    break;
                }
            }
        }
        found.current = found
            .matches
            .iter()
            .position(|m| m.first().is_some_and(|m| m.row >= from))
            .unwrap_or(0);
        found
    }

    fn add(&mut self, run: &[At]) {
        let mut pieces: Vec<Mark> = Vec::new();
        for at in run {
            // The space that stands for the end of a line is nowhere.
            if at.x0 == u32::MAX || at.x1 == at.x0 {
                continue;
            }
            match pieces.last_mut() {
                Some(last) if last.row == at.row => last.x1 = last.x1.max(at.x1),
                _ => pieces.push(Mark {
                    row: at.row,
                    x0: at.x0,
                    x1: at.x1,
                    current: false,
                }),
            }
        }
        if !pieces.is_empty() {
            self.matches.push(pieces);
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.matches.len()
    }

    /// Moves to the next match, or to the one before, going round.
    pub(crate) fn step(&mut self, forward: bool) {
        let count = self.matches.len();
        if count > 0 {
            let by = if forward { 1 } else { count - 1 };
            self.current = (self.current + by) % count;
        }
    }

    /// The row of the current match.
    pub(crate) fn row(&self) -> Option<u32> {
        Some(self.matches.get(self.current)?.first()?.row)
    }

    /// The column where the current match ends.
    pub(crate) fn end_column(&self) -> u32 {
        self.matches
            .get(self.current)
            .map_or(0, |m| m.iter().map(|m| m.x1).max().unwrap_or(0))
    }

    /// The cells to mark in the rows from `top`, `rows` of them.
    pub(crate) fn marks(&self, top: u32, rows: u32) -> Vec<Mark> {
        self.matches
            .iter()
            .enumerate()
            .flat_map(|(i, pieces)| {
                pieces.iter().map(move |&m| Mark {
                    current: i == self.current,
                    ..m
                })
            })
            .filter(|m| m.row >= top && m.row < top.saturating_add(rows))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Line, Look, Span};

    fn page(lines: &[&[(u32, &str)]]) -> Layout {
        Layout {
            lines: lines
                .iter()
                .map(|spans| Line {
                    spans: spans
                        .iter()
                        .map(|&(x, text)| Span {
                            x,
                            text: text.into(),
                            width: te_ui::text::text_width(text) as u32,
                            look: Look::default(),
                            target: None,
                        })
                        .collect(),
                })
                .collect(),
            ..Layout::default()
        }
    }

    #[test]
    fn words_are_found_across_pieces_and_lines() {
        let layout = page(&[
            &[(0, "The terminal "), (13, "Emulator")],
            &[(2, "an terminal"), (20, "x")],
            &[(0, "emulator, aaaa")],
        ]);
        let mut found = Found::search(&layout, "Terminal  Emulator", 1);
        assert_eq!(found.len(), 1);
        let marks = found.marks(0, 10);
        assert_eq!(marks.len(), 1);
        assert_eq!((marks[0].x0, marks[0].x1), (4, 21));
        let mut across = Found::search(&layout, "x emulator", 0);
        assert_eq!(across.len(), 1);
        assert_eq!(across.marks(0, 10).len(), 2);
        assert_eq!(across.row(), Some(1));
        across.step(true);
        assert_eq!(across.row(), Some(1));
        found = Found::search(&layout, "terminal", 1);
        assert_eq!((found.len(), found.current, found.row()), (2, 1, Some(1)));
        found.step(true);
        assert_eq!(found.row(), Some(0));
        found.step(false);
        assert_eq!(found.row(), Some(1));
        assert_eq!(Found::search(&layout, "aa", 0).len(), 2);
        assert_eq!(Found::search(&layout, "  ", 0).len(), 0);
        assert_eq!(Found::search(&layout, "absent", 0).len(), 0);
    }
}
