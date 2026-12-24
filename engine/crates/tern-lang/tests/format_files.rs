//! `format_source`, the formatter that writes over files: over every Tern file of the repository, and
//! what it keeps or refuses.

mod common;

use std::path::{Path, PathBuf};

use tern_lang::{FormatError, Module, format_source, parse};

fn tern_files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("a folder") {
        let entry = entry.expect("an entry");
        let path = entry.path();
        if entry.file_type().expect("its type").is_dir() {
            let name = entry.file_name();
            if name != "target" && !name.to_string_lossy().starts_with('.') {
                tern_files(&path, found);
            }
        } else if path.extension().is_some_and(|e| e == "tern") {
            found.push(path);
        }
    }
}

fn module(source: &str) -> Module {
    parse(source, "t.tern").unwrap_or_else(|e| panic!("{}", e[0].render(source)))
}

fn comments(module: &Module) -> Vec<&str> {
    module.comments.iter().map(|c| c.text.as_str()).collect()
}

/// The files that are not formatted, and why. A name with compatibility letters such as `ﬁ` means
/// the same as the plain name, and the formatter would write the plain one.
const REFUSED: &[&str] = &["tests/lang/parse/layout.tern"];

#[test]
fn every_tern_file_of_the_repository_formats_to_the_same_program() {
    let mut files = Vec::new();
    for folder in ["tests", "examples", "scripts", "engine/crates"] {
        tern_files(&common::repository().join(folder), &mut files);
    }
    assert!(files.len() > 1000, "only {} files", files.len());
    let mut refused = Vec::new();
    for file in files {
        let name = file.display().to_string();
        // Some files are wrong on purpose, down to not being UTF-8.
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        let formatted = match format_source(&source, &name) {
            Ok(formatted) => formatted,
            Err(FormatError::Syntax(_)) => {
                assert!(parse(&source, &name).is_err(), "{name}");
                continue;
            }
            Err(FormatError::Unsafe(reason)) => {
                let path = file.strip_prefix(common::repository()).expect("in it");
                refused.push((path.to_string_lossy().replace('\\', "/"), reason));
                continue;
            }
        };
        let (before, after) = (module(&source), module(&formatted));
        assert_eq!(after, before, "{name}: the program changed\n{formatted}");
        assert_eq!(comments(&after), comments(&before), "{name}");
        let again = format_source(&formatted, &name);
        assert_eq!(again.ok(), Some(formatted), "{name}: not stable");
    }
    let names: Vec<&str> = refused.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, REFUSED, "{refused:?}");
}

#[test]
fn the_examples_and_the_templates_are_formatted() {
    let mut files = Vec::new();
    for folder in ["examples", "engine/crates/tern-cli/templates"] {
        tern_files(&common::repository().join(folder), &mut files);
    }
    for file in files {
        let source = std::fs::read_to_string(&file)
            .expect("readable")
            .replace("\r\n", "\n");
        let formatted = format_source(&source, "t.tern").expect("it formats");
        assert_eq!(formatted, source, "{}", file.display());
    }
}

#[track_caller]
fn formats(source: &str, expected: &str) {
    let formatted = format_source(source, "t.tern").expect("it formats");
    assert_eq!(formatted, expected);
    assert_eq!(module(&formatted), module(source));
    assert_eq!(
        format_source(&formatted, "t.tern").expect("it formats again"),
        expected
    );
}

#[track_caller]
fn unchanged(source: &str) {
    formats(source, source);
}

#[test]
fn headers_of_several_lines_keep_their_comments_where_they_are() {
    unchanged("def f(a,  # the first\n      b=2,  # the second\n      ):  # done\n    pass\n");
    unchanged("if (a and  # why a\n        b):\n    pass\nelif (c or\n      d):\n    pass\n");
    unchanged("class A(  # its base\n    B):\n    pass\n");
    unchanged("for x in [1,\n          2]:\n    pass\n");
    unchanged("@dec(\n    \"a\",  # why\n)\ndef f():\n    pass\n");
    unchanged("@(app.route\n  )\ndef f():\n    pass\n");
    unchanged("with open(  # the file\n    \"f\") as h:\n    pass\n");
    // At another indentation the whole header moves.
    formats(
        "class A:\n  def f(self,\n        a):  # one\n    pass\n",
        "class A:\n    def f(self,\n          a):  # one\n        pass\n",
    );
    formats(
        "while (x and\n       y): x -= 1\n",
        "while (x and\n       y):\n    x -= 1\n",
    );
}

#[test]
fn an_else_with_an_if_stays() {
    unchanged("if x:\n    pass\nelse:\n    # why\n    if y:\n        pass\n");
    unchanged("if x:\n    pass\nelif y:\n    pass\nz = 1\n");
    unchanged("if a:\n    if b:\n        pass\nelif c:\n    pass\n");
}

#[test]
fn what_the_author_wrote_is_not_turned_around() {
    unchanged("f(a=1, *rest, b=2, **more)\n");
    unchanged("x = (1, 2)\ny = 3, 4\n");
    unchanged("return_me = (a * b) + c\n");
    unchanged("def f():\n    return (8, 6, 20)\n");
    unchanged("if (a or b) and c:\n    pass\n");
    unchanged("from te import (color, vec2)\n");
    unchanged("print((1, 2))\nprint(f(x), (x))\nx = a[(1, 2)]\ny = f(x)(y)\n");
    formats("x = ((a))\n", "x = (a)\n");
    formats("print (x)\n", "print(x)\n");
}

#[test]
fn aligned_comments_stay_aligned() {
    unchanged("A = 1       # one\nBB = 22     # two\n");
    // Code that reaches the column pushes its comment to two blanks.
    formats("x=1+2+3   # sum\n", "x = 1 + 2 + 3  # sum\n");
    formats("if a:\n  b = 1      # one\n", "if a:\n    b = 1    # one\n");
}

#[test]
fn line_endings_and_the_byte_order_mark_are_kept() {
    formats("x=1\r\n# two\r\ny = 2\r\n", "x = 1\r\n# two\r\ny = 2\r\n");
    formats("\u{feff}x=1\n", "\u{feff}x = 1\n");
    unchanged("s = \"\"\"a\r\nb  \r\n\"\"\"\r\n");
    formats("", "");
    unchanged("# only a comment\n");
}

#[test]
fn it_refuses_what_it_would_damage() {
    let refused = |source: &str| match format_source(source, "t.tern") {
        Err(FormatError::Unsafe(reason)) => reason,
        other => panic!("{source:?}: {other:?}"),
    };
    assert_eq!(refused("ﬁle = 1\n"), "rewrite or reorder names or literals");
    assert!(matches!(
        format_source("x = (\n", "t.tern"),
        Err(FormatError::Syntax(_))
    ));
}
