//! Text as cells: grapheme clusters, their width, wrapping and cutting.
//!
//! A terminal cell of the grid holds one character, so a grapheme cluster is shown by its characters
//! that take room. Zero-width characters are not sent, and an emoji sequence (joined with U+200D, or with a
//! skin tone) is shown by its first emoji. What is measured is always what is drawn, so columns stay
//! aligned. See ADR 014.

use std::ops::Range;

use te_core::cell::char_width;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

/// Whether an emoji sequence can begin with `c`: the symbol blocks and the emoji planes.
fn is_pictograph(c: char) -> bool {
    matches!(
        c,
        '\u{a9}' | '\u{ae}' | '\u{2000}'..='\u{2bff}' | '\u{3030}' | '\u{303d}' | '\u{3297}' | '\u{3299}'
            | '\u{1f000}'..='\u{1faff}'
    )
}

/// The characters of a grapheme cluster that are shown, each in its own cell or pair of cells.
pub fn shown(cluster: &str) -> impl Iterator<Item = char> + '_ {
    // Other scripts use U+200D between letters, and they are all shown.
    let emoji_sequence = cluster.chars().next().is_some_and(is_pictograph)
        && cluster
            .chars()
            .any(|c| c == '\u{200d}' || ('\u{1f3fb}'..='\u{1f3ff}').contains(&c));
    // A tab is shown as one space.
    cluster
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| !c.is_control() && c.width().is_some_and(|w| w > 0))
        .take(if emoji_sequence { 1 } else { usize::MAX })
}

/// Width in cells of one grapheme cluster.
pub fn cluster_width(cluster: &str) -> usize {
    shown(cluster).map(|c| usize::from(char_width(c))).sum()
}

/// Width in cells of a line of text (`te.text_width`). Line breaks take no room.
pub fn text_width(text: &str) -> usize {
    text.graphemes(true).map(cluster_width).sum()
}

/// Width in cells of the widest line of `text`.
pub fn widest_line(text: &str) -> usize {
    text.split('\n').map(text_width).max().unwrap_or(0)
}

/// Splits `text` into the lines it takes on screen, as byte ranges. Lines end at `\n` (which is not part
/// of any range) and, if `width` is not 0, where the text would be wider than `width` cells: after the last
/// space if there is one, inside the word if there is none. There is always at least one line.
pub fn wrap(text: &str, width: usize) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut base = 0;
    for paragraph in text.split('\n') {
        let mut start = 0;
        let mut used = 0;
        // Where the current line could be cut: after its last space, and the width up to there.
        let mut space: Option<(usize, usize)> = None;
        if width > 0 {
            for (i, cluster) in paragraph.grapheme_indices(true) {
                let w = cluster_width(cluster);
                if used + w > width && i > start && cluster != " " {
                    match space.take() {
                        Some((cut, before)) => {
                            lines.push(base + start..base + cut);
                            start = cut;
                            used -= before;
                        }
                        None => {
                            lines.push(base + start..base + i);
                            start = i;
                            used = 0;
                        }
                    }
                    // What moved down may still be too wide.
                    if used + w > width && i > start {
                        lines.push(base + start..base + i);
                        start = i;
                        used = 0;
                    }
                }
                used += w;
                if cluster == " " {
                    space = Some((i + 1, used));
                }
            }
        }
        lines.push(base + start..base + paragraph.len());
        base += paragraph.len() + 1;
    }
    lines
}

/// `text` cut to `width` cells, with `…` at the end if something was left out.
pub fn truncate(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_string();
    }
    let Some(room) = width.checked_sub(1) else {
        return String::new();
    };
    let mut out = String::new();
    let mut used = 0;
    for cluster in text.graphemes(true) {
        used += cluster_width(cluster);
        if used > room {
            break;
        }
        out.push_str(cluster);
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, width: usize) -> Vec<&str> {
        wrap(text, width).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn widths_of_cjk_emoji_and_marks() {
        assert_eq!(text_width("abc"), 3);
        assert_eq!(text_width("漢字"), 4);
        assert_eq!(text_width("한글"), 4);
        assert_eq!(text_width("🎮"), 2);
        // A combining accent takes no room.
        assert_eq!(text_width("e\u{301}"), 1);
        // Family and skin tone sequences are shown by their first emoji.
        assert_eq!(text_width("👨\u{200d}👩\u{200d}👧"), 2);
        assert_eq!(text_width("👍\u{1f3fd}"), 2);
        assert_eq!(shown("👍\u{1f3fd}").collect::<String>(), "👍");
        // U+200D joins letters in other scripts: none of them is lost.
        assert!(shown("\u{915}\u{94d}\u{200d}\u{937}").any(|c| c == '\u{937}'));
        // A keycap is shown as its digit, which is what is measured.
        assert_eq!(text_width("1\u{fe0f}\u{20e3}"), 1);
        assert_eq!(text_width("a\nb\u{7}"), 2);
    }

    #[test]
    fn wrapping_prefers_spaces_and_never_splits_a_character() {
        assert_eq!(lines("one two three", 8), ["one two ", "three"]);
        assert_eq!(lines("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(lines("漢字漢字", 5), ["漢字", "漢字"]);
        assert_eq!(lines("a\n\nb", 4), ["a", "", "b"]);
        assert_eq!(lines("", 4), [""]);
        assert_eq!(lines("long line", 0), ["long line"]);
        // A wide character in a column too narrow for it gets a line of its own.
        assert_eq!(lines("漢字", 1), ["漢", "字"]);
        for width in 1..12 {
            let text = "ab 漢字漢字漢 cd  efghijklmnop 🎮🎮 q";
            let parts = lines(text, width);
            assert_eq!(parts.concat(), text, "width {width}");
            for part in parts {
                let trimmed = part.trim_end();
                assert!(
                    text_width(trimmed) <= width.max(2),
                    "{part:?} at width {width}"
                );
            }
        }
    }

    #[test]
    fn truncation_counts_cells() {
        assert_eq!(truncate("hello", 5), "hello");
        assert_eq!(truncate("hello", 4), "hel…");
        assert_eq!(truncate("漢字漢", 5), "漢字…");
        assert_eq!(truncate("漢字漢", 4), "漢…");
        assert_eq!(truncate("x", 0), "");
    }
}
