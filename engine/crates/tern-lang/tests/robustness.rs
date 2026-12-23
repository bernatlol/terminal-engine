//! Broken, truncated, random and deeply nested input must give an error, never a panic, a stack
//! overflow or a hang. Whatever is accepted must also survive the formatter.

mod common;

use tern_lang::{MAX_NESTING, dump_module, format_module, parse};

/// A small deterministic generator (xorshift), so failures can be reproduced.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

/// Parses; if the program is valid, also checks that formatting keeps its meaning. Error reports
/// must render.
fn exercise(source: &str) {
    match parse(source, "fuzz.tern") {
        Ok(module) => {
            let text = format_module(&module);
            let again = parse(&text, "fuzz.tern").unwrap_or_else(|e| {
                panic!(
                    "formatted text of {source:?} does not parse: {}\n{text}",
                    e[0]
                )
            });
            assert_eq!(module, again, "formatting changed {source:?} into {text:?}");
            dump_module(&module, true);
        }
        Err(errors) => {
            assert!(!errors.is_empty());
            for error in errors {
                assert!(error.line >= 1 && error.column >= 1, "{source:?}: {error}");
                assert!(!error.render(source).is_empty());
            }
        }
    }
}

const TOKENS: &[&str] = &[
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    ":",
    ",",
    ".",
    ";",
    "=",
    "==",
    ":=",
    "*",
    "**",
    "+",
    "-",
    "/",
    "//",
    "%",
    "@",
    "&",
    "|",
    "^",
    "~",
    "<<",
    "<",
    "->",
    "+=",
    "**=",
    "!",
    "!=",
    "not",
    "and",
    "or",
    "in",
    "is",
    "if",
    "else",
    "elif",
    "for",
    "while",
    "def",
    "class",
    "lambda",
    "yield",
    "await",
    "async",
    "return",
    "with",
    "as",
    "try",
    "except",
    "finally",
    "import",
    "from",
    "del",
    "global",
    "nonlocal",
    "raise",
    "assert",
    "pass",
    "break",
    "continue",
    "None",
    "True",
    "x",
    "y",
    "f",
    "match",
    "case",
    "type",
    "print",
    "_",
    "año",
    "1",
    "0",
    "1.5",
    "0x1F",
    "1_0",
    "1j",
    "\"s\"",
    "'",
    "\"",
    "\"\"\"",
    "f\"",
    "f'",
    "f\"{a}\"",
    "rf'{",
    "b\"\"",
    "{a!r:>{b}}",
    "#",
    "\\",
    "\n",
    "\n    ",
    "\n        ",
    "\n\t",
    "    ",
    " ",
    " ",
    " ",
    " ",
    "\r\n",
    "\r",
    "\u{feff}",
    "\u{a0}",
    "€",
    "🎮",
    "...",
    "$",
    "?",
    "`",
    "}}",
    "{{",
    "!r",
];

#[test]
fn random_token_soup() {
    let mut random = Random(0x1234_5678_9abc_def1);
    for _ in 0..6000 {
        let mut source = String::new();
        for _ in 0..random.below(24) {
            source.push_str(random.pick(TOKENS));
            if random.below(3) == 0 {
                source.push(' ');
            }
        }
        exercise(&source);
    }
}

#[test]
fn random_characters() {
    let characters: Vec<char> =
        "abf01._ \n\t\r\\\"'{}()[]:;=!<>+-*/%@&|^~#,\u{0}\u{c}é中🎮\u{feff}\u{2028}jxeorb$?`"
            .chars()
            .collect();
    let mut random = Random(0x0bad_5eed_0bad_5eed);
    for _ in 0..6000 {
        let source: String = (0..random.below(48))
            .map(|_| characters[random.below(characters.len())])
            .collect();
        exercise(&source);
    }
}

/// Every prefix of real programs, which leaves every construct unfinished at some point.
#[test]
fn truncated_programs() {
    for file in common::corpus() {
        let source = std::fs::read_to_string(&file).expect("readable corpus file");
        let ends: Vec<usize> = source.char_indices().map(|(i, _)| i).collect();
        // All the short prefixes, then a sample of the long ones.
        for (number, &end) in ends.iter().enumerate() {
            if number < 300 || number % 17 == 0 {
                let prefix = &source[..end];
                if let Err(errors) = parse(prefix, "cut.tern") {
                    assert!(!errors[0].render(prefix).is_empty());
                }
            }
        }
    }
}

#[test]
fn damaged_programs() {
    let files: Vec<String> = common::corpus()
        .iter()
        .map(|f| std::fs::read_to_string(f).expect("readable corpus file"))
        .collect();
    let mut random = Random(0x5eed_0f0d_dba1_1001);
    for round in 0..600 {
        let mut chars: Vec<char> = files[round % files.len()].chars().collect();
        for _ in 0..1 + random.below(3) {
            let at = random.below(chars.len());
            match random.below(3) {
                0 => {
                    let end = (at + 1 + random.below(12)).min(chars.len());
                    chars.drain(at..end);
                }
                1 => {
                    let insert: Vec<char> = random.pick(TOKENS).chars().collect();
                    chars.splice(at..at, insert);
                }
                _ => {
                    chars[at] = *[':', '(', '"', '\n', ' ', '\\']
                        .get(random.below(6))
                        .unwrap_or(&' ')
                }
            }
        }
        exercise(&chars.into_iter().collect::<String>());
    }
}

#[track_caller]
fn too_deep(source: &str) {
    let errors = parse(source, "deep.tern").expect_err("too deep to be accepted");
    let message = &errors[0].message;
    assert!(
        message.contains("nested") || message.contains("too many"),
        "{message}"
    );
}

#[test]
fn deep_nesting_is_an_error_not_a_crash() {
    const N: usize = 100_000;
    for (open, close) in [("(", ")"), ("[", "]"), ("{", "}"), ("f(", ")"), ("a[", "]")] {
        too_deep(&format!("{}1{}", open.repeat(N), close.repeat(N)));
        too_deep(&open.repeat(N));
    }
    for prefix in ["-", "~", "not ", "lambda: ", "a if b else ", "a ** "] {
        too_deep(&format!("{}a", prefix.repeat(N)));
    }
    for operator in [" + a", " * a", ".a", "()", "[0]"] {
        too_deep(&format!("a{}", operator.repeat(N)));
    }
    too_deep(&format!(
        "if a:\n    pass\n{}",
        "elif a:\n    pass\n".repeat(N)
    ));
    too_deep(&"f'{".repeat(N));
    too_deep(&format!("x = {}", "f\"{".repeat(1000)));

    let mut blocks = String::new();
    for level in 0..2000 {
        blocks.push_str(&" ".repeat(level));
        blocks.push_str("if a:\n");
    }
    too_deep(&blocks);
}

/// The limits leave plenty of room for real programs.
#[test]
fn reasonable_nesting_is_accepted() {
    let accepted = |source: String| {
        exercise(&source);
        parse(&source, "ok.tern").unwrap_or_else(|e| panic!("{}", e[0].render(&source)));
    };
    accepted(format!("x = {}1{}\n", "(".repeat(150), ")".repeat(150)));
    accepted(format!("x = {}1{}\n", "[".repeat(150), "]".repeat(150)));
    accepted(format!(
        "x = a{}\n",
        " + a".repeat(MAX_NESTING as usize - 10)
    ));
    accepted(format!("x = {}a\n", "not ".repeat(400)));
    accepted(format!(
        "if a:\n    pass\n{}",
        "elif a:\n    pass\n".repeat(400)
    ));
    let mut blocks = String::new();
    for level in 0..90 {
        blocks.push_str(&" ".repeat(level));
        blocks.push_str("if a:\n");
    }
    blocks.push_str(&" ".repeat(90));
    blocks.push_str("pass\n");
    accepted(blocks);
}

/// The parser must not depend on the stack of the thread that calls it.
#[test]
fn works_on_a_thread_with_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let source = format!("x = {}1{}\n", "(".repeat(180), ")".repeat(180));
            let module = parse(&source, "deep.tern").expect("valid");
            assert_eq!(format_module(&module), "x = 1\n");
            let source = format!("x = a{}\n", " + a".repeat(400));
            let module = parse(&source, "long.tern").expect("valid");
            assert_eq!(format_module(&module), source);
        })
        .expect("thread starts")
        .join()
        .expect("no stack overflow");
}

/// Long inputs take time proportional to their length.
#[test]
fn large_inputs_finish_quickly() {
    let started = std::time::Instant::now();
    let many_lines = "value = compute(value, 1) + other[2]  # comment\n".repeat(20_000);
    let module = parse(&many_lines, "big.tern").expect("valid");
    assert_eq!(format_module(&module), many_lines);
    let long_line = format!("x = [{}]\n", "1, ".repeat(100_000));
    parse(&long_line, "long.tern").expect("valid");
    let long_string = format!("x = '{}'\ny = f'{{x}}'\n", "a".repeat(2_000_000));
    parse(&long_string, "string.tern").expect("valid");
    assert!(
        parse(&"(\n".repeat(100_000), "open.tern").is_err()
            && parse(&"a b\n".repeat(100_000), "errors.tern").is_err()
    );
    let elapsed = started.elapsed();
    assert!(elapsed.as_secs() < 30, "took {elapsed:?}");
}
