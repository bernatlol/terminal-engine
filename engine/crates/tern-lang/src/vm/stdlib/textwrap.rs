//! The half of `textwrap` that is native: cutting a text into the words and spaces that lines are
//! made of, as the regular expression of CPython does (which needs lookaround).

use super::super::Vm;
use super::super::error::{VmResult, type_error};
use super::super::value::{Args, Native, Value};
use super::Attributes;

fn is_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ')
}

/// `\w`.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `[^\d\W]`: a word character that is not a digit.
fn is_letter(c: char) -> bool {
    is_word(c) && !c.is_numeric()
}

/// A word character or the punctuation that may end a word.
fn is_word_punctuation(c: char) -> bool {
    is_word(c) || "!\"'&.,?".contains(c)
}

/// Whether a dash of two hyphens or more, followed by a word, starts at `at`; and where the dash
/// ends.
fn dash(text: &[char], at: usize) -> Option<usize> {
    let end = at + text[at..].iter().take_while(|&&c| c == '-').count();
    (end - at >= 2 && text.get(end).is_some_and(|&c| is_word(c))).then_some(end)
}

/// Where the chunk that starts at `from` ends.
fn chunk_end(text: &[char], from: usize, hyphens: bool) -> usize {
    let letter = |at: usize| text.get(at).is_some_and(|&c| is_letter(c));
    if is_space(text[from]) {
        return from + text[from..].iter().take_while(|&&c| is_space(c)).count();
    }
    if !hyphens {
        return from + text[from..].iter().take_while(|&&c| !is_space(c)).count();
    }
    if from > 0
        && is_word_punctuation(text[from - 1])
        && let Some(end) = dash(text, from)
    {
        return end;
    }
    let mut end = from + 1;
    loop {
        let Some(&next) = text.get(end) else {
            return end;
        };
        // A hyphenated word breaks after the hyphen, between letters.
        if next == '-' {
            let two_before = end >= 2 && letter(end - 2) && letter(end - 1);
            let around = end >= 3 && letter(end - 3) && text[end - 2] == '-' && letter(end - 1);
            let after = letter(end + 1)
                && (letter(end + 2) || text.get(end + 2) == Some(&'-') && letter(end + 3));
            if (two_before || around) && after {
                return end + 1;
            }
        }
        if is_space(next) || is_word_punctuation(text[end - 1]) && dash(text, end).is_some() {
            return end;
        }
        end += 1;
    }
}

fn chunks(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let &[text, hyphens] = &args.positional[..] else {
        return Err(type_error("_chunks() takes 2 arguments"));
    };
    let Some(text) = vm.text(text) else {
        return Err(type_error("expected string or bytes-like object"));
    };
    vm.check_memory(text.len().saturating_mul(32))?;
    vm.work_bytes(text.len())?;
    let hyphens = vm.truthy(hyphens)?;
    let chars: Vec<char> = text.chars().collect();
    let mut result = Vec::new();
    let mut from = 0;
    while from < chars.len() {
        let end = chunk_end(&chars, from, hyphens);
        let chunk: String = chars[from..end].iter().collect();
        result.push(vm.string(chunk));
        from = end;
        vm.work(1)?;
    }
    Ok(vm.list(result))
}

static FUNCTIONS: &[Native] = &[Native {
    name: "_chunks",
    func: chunks,
}];

pub(super) fn setup(_vm: &mut Vm) -> Attributes {
    super::natives(FUNCTIONS)
}
