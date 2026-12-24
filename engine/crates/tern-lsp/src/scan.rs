//! Reading a file as it is being typed, when it rarely parses: its logical lines with strings and
//! comments blanked, the names they bind and the dotted chains in them.

/// The source with the contents of strings and comments turned into blanks, byte for byte, so that
/// positions stay. The fields of f-strings stay, as they are code.
pub(crate) fn blank(source: &str) -> String {
    /// The string being read.
    struct Open {
        quote: char,
        triple: bool,
        formatted: bool,
        braces: u32,
    }
    let mut out = source.as_bytes().to_vec();
    let mut string: Option<Open> = None;
    let mut comment = false;
    let mut escaped = false;
    let mut previous = [' ', ' '];
    let mut chars = source.char_indices();
    while let Some((at, c)) = chars.next() {
        let newline = matches!(c, '\n' | '\r');
        let is_triple = |quote| {
            let mut ahead = chars.clone().map(|(_, c)| c);
            ahead.next() == Some(quote) && ahead.next() == Some(quote)
        };
        let mut hide = false;
        if comment {
            comment = !newline;
            hide = comment;
        } else if let Some(open) = &mut string {
            hide = open.braces == 0 && !newline;
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if open.formatted && c == '{' {
                open.braces += 1;
                hide = false;
            } else if open.formatted && c == '}' {
                open.braces = open.braces.saturating_sub(1);
                hide = false;
            } else if c == open.quote && open.braces == 0 && (!open.triple || is_triple(c)) {
                hide = false;
                if open.triple {
                    chars.nth(1);
                }
                string = None;
            } else if !open.triple && newline {
                // Left unterminated: the next line is code again.
                string = None;
            }
        } else if c == '#' {
            comment = true;
            hide = true;
        } else if c == '"' || c == '\'' {
            let triple = is_triple(c);
            if triple {
                chars.nth(1);
            }
            let formatted = previous.iter().any(|p| matches!(p, 'f' | 'F'));
            string = Some(Open {
                quote: c,
                triple,
                formatted,
                braces: 0,
            });
        }
        if hide {
            out[at..at + c.len_utf8()].fill(b' ');
        }
        previous = [previous[1], c];
    }
    // Whole characters were replaced.
    String::from_utf8(out).unwrap_or_default()
}

/// One statement, on however many lines it is written.
#[derive(Debug)]
pub(crate) struct Logical {
    /// The byte offset of its first character.
    pub start: usize,
    /// The blanks before the line it starts on.
    pub indent: usize,
    /// Blanked, with line breaks as blanks: a position in it is `start` plus the same position.
    pub text: String,
}

/// Words that no line inside brackets starts with: one of them ends a bracket left open.
const STATEMENTS: &[&str] = &[
    "def ", "class ", "import ", "from ", "while ", "try:", "return",
];

pub(crate) fn logical_lines(blanked: &str) -> Vec<Logical> {
    let mut found: Vec<Logical> = Vec::new();
    let mut depth = 0usize;
    let mut goes_on = false;
    let mut offset = 0;
    let mut after_return = false;
    for piece in blanked.split_inclusive(['\n', '\r']) {
        // `\r\n` is one line break.
        if piece == "\n" && after_return {
            (after_return, offset) = (false, offset + 1);
            continue;
        }
        after_return = piece.ends_with('\r');
        let line = piece.trim_end_matches(['\n', '\r']);
        let code = line.trim_start();
        let indent = line.len() - code.len();
        if depth > 0 && STATEMENTS.iter().any(|word| code.starts_with(word)) {
            (depth, goes_on) = (0, false);
        }
        if goes_on && let Some(last) = found.last_mut() {
            // Up to this line, with what was between as blanks.
            let gap = offset - (last.start + last.text.len());
            last.text.extend(std::iter::repeat_n(' ', gap));
            last.text.push_str(line);
        } else if !code.is_empty() {
            found.push(Logical {
                start: offset + indent,
                indent,
                text: code.to_string(),
            });
        }
        for c in code.chars() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        let continued = code.ends_with('\\');
        goes_on = (depth > 0 || continued) && !found.is_empty();
        offset += piece.len();
    }
    for line in &mut found {
        // The backslash of a continued line is only layout.
        line.text = line.text.replace('\\', " ");
    }
    found.into_iter().flat_map(split_statements).collect()
}

/// `a = 1; b = 2` is two statements.
fn split_statements(line: Logical) -> Vec<Logical> {
    if !line.text.contains(';') {
        return vec![line];
    }
    let mut parts = Vec::new();
    let mut from = 0;
    for at in top_level(&line.text, |c| c == ';').chain([line.text.len()]) {
        let part = &line.text[from..at];
        let code = part.trim_start();
        if !code.is_empty() {
            parts.push(Logical {
                start: line.start + from + (part.len() - code.len()),
                indent: line.indent,
                text: code.to_string(),
            });
        }
        from = at + 1;
    }
    parts
}

/// The positions outside all brackets of the characters that match.
pub(crate) fn top_level<'a>(
    text: &'a str,
    wanted: impl Fn(char) -> bool + 'a,
) -> impl Iterator<Item = usize> + 'a {
    let mut depth = 0usize;
    text.char_indices().filter_map(move |(at, c)| match c {
        '(' | '[' | '{' => {
            depth += 1;
            None
        }
        ')' | ']' | '}' => {
            depth = depth.saturating_sub(1);
            None
        }
        c => (depth == 0 && wanted(c)).then_some(at),
    })
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A part of a dotted chain such as `te.Image.load(x).width`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Segment<'a> {
    pub name: &'a str,
    pub called: bool,
}

/// Blanks within a line.
const BLANKS: [char; 2] = [' ', '\t'];

/// The dotted chain that the text ends with, and where it starts. `None` when it does not end with
/// one, or with one that has subscripts, which are not followed. A chain does not go back over a
/// line break outside parentheses.
pub(crate) fn chain_before(text: &str) -> Option<(Vec<Segment<'_>>, usize)> {
    let mut chain = Vec::new();
    let mut rest = text.trim_end();
    loop {
        let mut called = false;
        // `f(a)(b)` calls what the first call gives: only the last one counts.
        while rest.ends_with(')') {
            let mut depth = 0usize;
            let (open, _) = rest.char_indices().rev().find(|&(_, c)| {
                match c {
                    ')' => depth += 1,
                    '(' => depth -= 1,
                    _ => {}
                }
                depth == 0
            })?;
            rest = rest[..open].trim_end_matches(BLANKS);
            called = true;
        }
        let head = rest.trim_end_matches(is_word);
        let name = &rest[head.len()..];
        if name.is_empty() {
            return None;
        }
        chain.push(Segment { name, called });
        match head.trim_end_matches(BLANKS).strip_suffix('.') {
            Some(before) => rest = before.trim_end_matches(BLANKS),
            None => {
                chain.reverse();
                return Some((chain, head.len()));
            }
        }
    }
}

/// A text that is a chain and nothing else, but for an `await` before it.
pub(crate) fn whole_chain(text: &str) -> Option<Vec<Segment<'_>>> {
    let (chain, start) = chain_before(text)?;
    matches!(text[..start].trim(), "" | "await").then_some(chain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_and_comments_are_blanked_and_fields_stay() {
        let source = "a = 'te.x' # no\nb = f'é {te.dt} ü'\n\"\"\"\ndoc\n\"\"\"\n";
        let blanked = blank(source);
        assert_eq!(blanked.len(), source.len());
        assert!(!blanked.contains("te.x") && !blanked.contains("no"));
        assert!(!blanked.contains("doc"), "{blanked}");
        assert!(blanked.contains("{te.dt}"), "{blanked}");
    }

    #[test]
    fn statements_of_several_lines_are_one() {
        let source = "x = f(1,\n      2); y = 3\n\nz = (\nimport te\n";
        let lines: Vec<String> = logical_lines(source)
            .into_iter()
            .map(|l| l.text.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(lines, ["x = f(1, 2)", "y = 3", "z = (", "import te"]);
        let windows = logical_lines("a = 1 + \\\r\n    2\r\nb = 3\r\n");
        assert_eq!(windows.len(), 2);
        assert!(windows[0].text.ends_with('2'), "{:?}", windows[0].text);
        assert_eq!(windows[1].start, 18);
    }

    #[test]
    fn chains_are_read_backwards() {
        let names = |text| {
            chain_before(text).map(|(chain, _)| {
                chain
                    .iter()
                    .map(|s| format!("{}{}", s.name, if s.called { "()" } else { "" }))
                    .collect::<Vec<_>>()
                    .join(".")
            })
        };
        assert_eq!(names("x = a . b(c, (d)) .e").as_deref(), Some("a.b().e"));
        assert_eq!(names("a[0].b"), None);
        assert_eq!(names("x.y.\nz").as_deref(), Some("z"));
        assert_eq!(names("(a + b).c"), None);
        assert!(whole_chain("await te.wait(1)").is_some());
        assert!(whole_chain("a + te.dt").is_none());
    }
}
