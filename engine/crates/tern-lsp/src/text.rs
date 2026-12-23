//! Conversion between byte offsets and the positions of the Language Server Protocol, which counts
//! lines from 0 and columns in UTF-16 units.

/// Where each line of a text starts. A line ends at `\n`, `\r\n` or a lone `\r`.
pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(source: &str) -> LineIndex {
        let bytes = source.as_bytes();
        let mut starts = vec![0];
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' || (b == b'\r' && bytes.get(i + 1) != Some(&b'\n')) {
                starts.push(i + 1);
            }
        }
        LineIndex { starts }
    }

    /// The nearest character boundary at or before `offset`.
    pub fn floor(&self, source: &str, offset: usize) -> usize {
        let mut at = offset.min(source.len());
        while !source.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    fn line_of(&self, offset: usize) -> usize {
        self.starts.partition_point(|&s| s <= offset) - 1
    }

    /// The text of a line (counted from 0), without its end.
    pub fn line_text<'a>(&self, source: &'a str, line: usize) -> &'a str {
        let Some(&start) = self.starts.get(line) else {
            return "";
        };
        let end = self.starts.get(line + 1).copied().unwrap_or(source.len());
        source[start..end].trim_end_matches(['\n', '\r'])
    }

    /// Line and column (in characters), both from 0.
    pub fn line_and_column(&self, source: &str, offset: usize) -> (usize, usize) {
        let at = self.floor(source, offset);
        let line = self.line_of(at);
        (line, source[self.starts[line]..at].chars().count())
    }

    /// Line and UTF-16 column of a byte offset.
    pub fn position(&self, source: &str, offset: usize) -> (usize, usize) {
        let at = self.floor(source, offset);
        let line = self.line_of(at);
        let column = source[self.starts[line]..at]
            .chars()
            .map(char::len_utf16)
            .sum();
        (line, column)
    }

    /// The byte offset of a line and UTF-16 column, clamped to the text.
    pub fn offset(&self, source: &str, line: usize, column: usize) -> usize {
        let Some(&start) = self.starts.get(line) else {
            return source.len();
        };
        let mut units = 0;
        for (i, c) in self.line_text(source, line).char_indices() {
            if units >= column {
                return start + i;
            }
            units += c.len_utf16();
        }
        start + self.line_text(source, line).len()
    }
}
