//! Whether what was typed at a prompt is a whole entry, or more lines of it are to come.

/// The first words of the statements that have a body.
const COMPOUND: &[&str] = &["if", "for", "while", "def", "class", "try", "with", "async"];

/// What a scan of the source found.
struct Scan {
    /// A bracket or a string is still open, or the last line ends in `\`.
    open: bool,
    /// A statement with a body starts somewhere.
    compound: bool,
}

fn scan(source: &str) -> Scan {
    let mut chars = source.chars().peekable();
    let mut depth = 0i32;
    let mut compound = false;
    // Whether only blanks have been seen on the line, outside brackets.
    let mut line_start = true;
    let mut continued = false;
    while let Some(c) = chars.next() {
        if line_start && depth == 0 && !c.is_whitespace() {
            let mut word = String::from(c);
            let mut ahead = chars.clone();
            while let Some(next) = ahead.next_if(|c| c.is_alphanumeric() || *c == '_') {
                word.push(next);
            }
            compound |= c == '@' || COMPOUND.contains(&word.as_str());
            line_start = false;
        }
        continued = false;
        match c {
            '#' => while chars.next_if(|&c| c != '\n').is_some() {},
            '\n' => line_start = depth == 0,
            '\\' => {
                // What follows is taken as it is; alone at the end it asks for another line.
                if chars.peek().is_none_or(|&c| c == '\n') {
                    chars.next();
                    continued = true;
                }
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '"' | '\'' => {
                let mut ahead = chars.clone();
                let triple = ahead.next() == Some(c) && ahead.next() == Some(c);
                if triple {
                    chars = ahead;
                }
                let mut quotes = 0;
                let mut closed = false;
                while let Some(next) = chars.next() {
                    if next == '\\' {
                        chars.next();
                        quotes = 0;
                        continue;
                    }
                    if next == c {
                        quotes += 1;
                        if !triple || quotes == 3 {
                            closed = true;
                            break;
                        }
                    } else {
                        quotes = 0;
                        // A string of one quote ends with its line, with an error.
                        if next == '\n' && !triple {
                            closed = true;
                            break;
                        }
                    }
                }
                if !closed && triple {
                    return Scan {
                        open: true,
                        compound,
                    };
                }
            }
            _ => {}
        }
    }
    Scan {
        open: depth > 0 || continued,
        compound,
    }
}

/// Whether an entry of a prompt needs more lines, as in the prompt of Python: with a bracket or a
/// string open, or in a statement with a body, which an empty line ends. `source` holds the lines
/// typed so far, each with its newline.
pub fn needs_more(source: &str) -> bool {
    let found = scan(source);
    if found.open {
        return true;
    }
    let body = source.strip_suffix('\n').unwrap_or(source);
    let last = body.rsplit('\n').next().unwrap_or_default();
    found.compound && !(body.contains('\n') && last.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::needs_more;

    #[test]
    fn a_simple_statement_is_whole() {
        for source in [
            "1 + 1\n",
            "x = [1,\n2]\n",
            "print('(')\n",
            "s = \"\"\"a\nb\"\"\"\n",
            "# if this:\n",
            "x = ')' + 'if'\n",
            "iffy = 1\n",
            ")\n",
            "'abc\n",
        ] {
            assert!(!needs_more(source), "{source:?}");
        }
    }

    #[test]
    fn what_is_open_needs_more() {
        for source in [
            "x = [1,\n",
            "f(a, {\n",
            "s = '''abc\n",
            "x = 1 + \\\n",
            "if x:\n",
            "def f():\n    return 1\n",
            "for i in range(3): print(i)\n",
            "@dataclass\n",
            "x = 1; y = (\n",
        ] {
            assert!(needs_more(source), "{source:?}");
        }
    }

    #[test]
    fn an_empty_line_ends_a_block() {
        assert!(!needs_more("def f():\n    return 1\n\n"));
        assert!(!needs_more("if x:\n    pass\n    \n"));
        assert!(needs_more("def f():\n    x = [\n\n"));
    }
}
