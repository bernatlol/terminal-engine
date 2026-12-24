//! The formatter: round trip over the corpus, stability and what it keeps.

mod common;

use tern_lang::{Module, format_module, parse};

fn module(source: &str) -> Module {
    parse(source, "test.tern").unwrap_or_else(|e| panic!("{}", e[0].render(source)))
}

fn comments(module: &Module) -> Vec<String> {
    let mut all: Vec<String> = module.comments.iter().map(|c| c.text.clone()).collect();
    all.sort();
    all
}

fn assert_round_trip(original: &Module, name: &str) -> String {
    let text = format_module(original);
    let again =
        parse(&text, name).unwrap_or_else(|e| panic!("{name}: {}\n{text}", e[0].render(&text)));
    assert_eq!(&again, original, "{name}: the tree changed\n{text}");
    assert_eq!(
        comments(&again),
        comments(original),
        "{name}: comments\n{text}"
    );
    assert_eq!(
        format_module(&again),
        text,
        "{name}: formatting is not stable"
    );
    text
}

#[test]
fn corpus_round_trip() {
    for file in common::corpus() {
        let source = std::fs::read_to_string(&file).expect("readable corpus file");
        let name = file.display().to_string();
        let original = module(&source);
        assert_round_trip(&original, &name);

        // Without the source every node is generated from the tree alone.
        let mut generated = original.clone();
        generated.source.clear();
        generated.comments.clear();
        assert_round_trip(&generated, &name);
    }
}

#[track_caller]
fn formats(source: &str, expected: &str) {
    let original = module(source);
    assert_eq!(assert_round_trip(&original, "test.tern"), expected);
}

#[test]
fn normalizes_spacing_and_indentation() {
    formats(
        "if x :\n  y=f ( a,b = 2 )\n  print(y);z=1\n",
        "if x:\n    y = f(a, b=2)\n    print(y)\n    z = 1\n",
    );
}

#[test]
fn keeps_only_the_needed_parentheses() {
    formats("x = ((a * b) + (c))\n", "x = a * b + c\n");
    formats("x = (a + b) * c\n", "x = (a + b) * c\n");
    formats(
        "x = -(a ** 2)\ny = (-a) ** 2\n",
        "x = -a ** 2\ny = (-a) ** 2\n",
    );
    formats("x = (a ** b) ** c\n", "x = (a ** b) ** c\n");
    formats("x = a - (b - c)\n", "x = a - (b - c)\n");
}

#[test]
fn keeps_comments() {
    let source = "# top\n\nimport te  # engine\n\n\ndef f():  # header\n    # inside\n    pass\n    # at the end\n\nif a:\n    pass\n# before else\nelse:  # else\n    pass\n# last\n";
    formats(
        source,
        "# top\n\nimport te  # engine\n\n\ndef f():  # header\n    # inside\n    pass\n    # at the end\n\nif a:\n    pass\n# before else\nelse:  # else\n    pass\n# last\n",
    );
}

#[test]
fn keeps_comments_of_collapsed_headers() {
    formats(
        "def f(a,  # one\n      b):  # two\n    pass\n",
        "def f(a, b):  # one\n    # two\n    pass\n",
    );
}

#[test]
fn keeps_blank_lines_up_to_a_limit() {
    formats("a = 1\n\n\n\n\nb = 2\n", "a = 1\n\n\nb = 2\n");
    formats(
        "if a:\n\n    b = 1\n\n\n\n    c = 2\n",
        "if a:\n    b = 1\n\n    c = 2\n",
    );
    formats("a = 1\n\nb = 2; c = 3\n", "a = 1\n\nb = 2\nc = 3\n");
}

#[test]
fn keeps_the_spelling_of_literals() {
    formats(
        "x = 0x_FF + 1_000 + 1e3 + .5\ny = 'a\\x41' + r'\\d' + \"\"\"doc\n  text\"\"\"\n",
        "x = 0x_FF + 1_000 + 1e3 + .5\ny = 'a\\x41' + r'\\d' + \"\"\"doc\n  text\"\"\"\n",
    );
    formats("x = f'{a!r:>{w}} {b=}'\n", "x = f'{a!r:>{w}} {b=}'\n");
}

#[test]
fn keeps_the_layout_of_long_statements() {
    let source = "if a:\n  level = [\n      \"###\",  # wall\n      \"#.#\",\n  ]\n";
    formats(
        source,
        "if a:\n    level = [\n        \"###\",  # wall\n        \"#.#\",\n    ]\n",
    );
}

#[test]
fn never_moves_the_contents_of_a_string() {
    formats(
        "class A:\n  \"\"\"First\n  second.\"\"\"\n  x = f(\"\"\"a\nb\"\"\",\n        2)\n",
        "class A:\n    \"\"\"First\n  second.\"\"\"\n    x = f(\"\"\"a\nb\"\"\",\n          2)\n",
    );
}

#[test]
fn keeps_adjacent_strings_on_their_lines() {
    formats(
        "def f():\n    return g(\"a\"\n             \"b\")\n",
        "def f():\n    return g(\"a\"\n             \"b\")\n",
    );
    formats(
        "if x == (\"a\"\n         \"b\"):\n    pass\n",
        "if x == (\"a\"\n         \"b\"):\n    pass\n",
    );
}

#[test]
fn writes_elif_for_a_lone_if_in_else() {
    formats(
        "if a:\n    b\nelse:\n    if c:\n        d\n",
        "if a:\n    b\nelif c:\n    d\n",
    );
}

#[test]
fn disambiguates_with_items() {
    formats("with ((a, b)):\n    pass\n", "with ((a, b)):\n    pass\n");
    formats("with (a, b):\n    pass\n", "with a, b:\n    pass\n");
    formats(
        "with (a) as b, c:\n    pass\n",
        "with a as b, c:\n    pass\n",
    );
}

#[test]
fn formats_an_empty_module() {
    assert_eq!(format_module(&module("")), "");
    formats("# only a comment\n", "# only a comment\n");
}

/// A tab is one level of indentation, on the lines a statement goes on as on its first.
#[test]
fn statements_of_several_lines_keep_their_layout_in_tab_indented_files() {
    let tabs = "if x:\n\ty = f(\n\t\t1,\n\t\t2,\n\t)\n\tif y:\n\t\tz = [1,\n\t\t     2]\n\t\tw = (1 +\n\t\t\t\t2)\n";
    let spaces = "if x:\n    y = f(\n        1,\n        2,\n    )\n    if y:\n        z = [1,\n             2]\n        w = (1 +\n                2)\n";
    formats(tabs, spaces);
    formats(spaces, spaces);
    // A line that goes back past the statement's own.
    formats("if x:\n\ty = (1,\n2)\n", "if x:\n    y = (1,\n2)\n");
}
