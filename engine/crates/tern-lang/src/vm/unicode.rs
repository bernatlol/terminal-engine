//! Character properties and case mappings exactly as CPython has them: the data is in
//! [`unicode_tables`](super::unicode_tables), the rules are those of `Objects/unicodeobject.c`.

use std::cmp::Ordering;

use super::unicode_tables as tables;

fn in_ranges(table: &[(u32, u32)], c: char) -> bool {
    let code = u32::from(c);
    table
        .binary_search_by(|&(first, last)| {
            if last < code {
                Ordering::Less
            } else if first > code {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
        .is_ok()
}

pub fn is_alpha(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphabetic()
    } else {
        in_ranges(tables::ALPHA, c)
    }
}

pub fn is_decimal(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_digit()
    } else {
        in_ranges(tables::DECIMAL, c)
    }
}

/// The value of a decimal digit of any script, as `int()` and `float()` read it.
pub fn decimal_value(c: char) -> Option<u32> {
    let code = u32::from(c);
    if c.is_ascii() {
        return c.to_digit(10);
    }
    let at = tables::DECIMAL.partition_point(|&(_, last)| last < code);
    let &(first, _) = tables::DECIMAL.get(at)?;
    // Every script has its ten digits in a row, so a run is one or more groups of ten.
    (first <= code).then(|| (code - first) % 10)
}

pub fn is_digit(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_digit()
    } else {
        in_ranges(tables::DIGIT, c)
    }
}

pub fn is_numeric(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_digit()
    } else {
        in_ranges(tables::NUMERIC, c)
    }
}

pub fn is_alnum(c: char) -> bool {
    is_alpha(c) || is_decimal(c) || is_digit(c) || is_numeric(c)
}

pub fn is_upper(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_uppercase()
    } else {
        in_ranges(tables::UPPER, c)
    }
}

pub fn is_lower(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_lowercase()
    } else {
        in_ranges(tables::LOWER, c)
    }
}

/// A titlecase letter such as `ǅ`, which is neither upper nor lower case.
pub fn is_titlecase(c: char) -> bool {
    !c.is_ascii() && in_ranges(tables::TITLECASE, c)
}

pub fn is_cased(c: char) -> bool {
    is_upper(c) || is_lower(c) || is_titlecase(c)
}

pub fn is_printable(c: char) -> bool {
    if c.is_ascii() {
        !c.is_ascii_control()
    } else {
        in_ranges(tables::PRINTABLE, c)
    }
}

pub fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| in_ranges(tables::ID_START, first))
        && chars.all(|c| in_ranges(tables::ID_CONTINUE, c))
}

fn push_mapped(out: &mut String, table: &[(u32, &str)], c: char) {
    match table.binary_search_by_key(&u32::from(c), |&(code, _)| code) {
        Ok(at) => out.push_str(table[at].1),
        Err(_) => out.push(c),
    }
}

pub fn push_upper(out: &mut String, c: char) {
    if c.is_ascii() {
        out.push(c.to_ascii_uppercase());
    } else {
        push_mapped(out, tables::TO_UPPER, c);
    }
}

pub fn push_title(out: &mut String, c: char) {
    if c.is_ascii() {
        out.push(c.to_ascii_uppercase());
    } else {
        push_mapped(out, tables::TO_TITLE, c);
    }
}

pub fn push_fold(out: &mut String, c: char) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
    } else {
        push_mapped(out, tables::TO_FOLD, c);
    }
}

/// Whether the capital sigma at byte `at` ends a word: a cased letter before it and none after,
/// not counting the characters that the rule skips.
fn final_sigma(text: &str, at: usize) -> bool {
    let counts = |c: &char| !in_ranges(tables::CASE_IGNORABLE, *c);
    let before = text[..at].chars().rev().find(counts);
    let after = text[at + 'Σ'.len_utf8()..].chars().find(counts);
    before.is_some_and(is_cased) && !after.is_some_and(is_cased)
}

/// Appends the lower case of the character found at byte `at` of `text`.
pub fn push_lower(out: &mut String, text: &str, at: usize, c: char) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
    } else if c == 'Σ' {
        out.push(if final_sigma(text, at) { 'ς' } else { 'σ' });
    } else {
        push_mapped(out, tables::TO_LOWER, c);
    }
}
