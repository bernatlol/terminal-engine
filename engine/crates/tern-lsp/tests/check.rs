//! What `tern check` reports, and what it must not report.

use std::path::Path;

use tern_lsp::{check, check_in, format_source};

fn found(source: &str) -> Vec<String> {
    check(source, "t.tern")
        .into_iter()
        .map(|p| format!("{} {}", p.span.line, p.message))
        .collect()
}

#[test]
fn undefined_names_are_reported_where_they_are_read() {
    assert_eq!(found("x = y\n"), ["1 name 'y' is not defined"]);
    assert_eq!(
        found("def f():\n    return missing\n"),
        ["2 name 'missing' is not defined"]
    );
    // Once per scope and name.
    assert_eq!(
        found("print(a, a)\nprint(a)\n"),
        ["1 name 'a' is not defined"]
    );
    assert_eq!(found("del gone\n"), ["1 name 'gone' is not defined"]);
    assert_eq!(found("total += 1\n"), ["1 name 'total' is not defined"]);
    // A class body is not visible from its methods.
    assert_eq!(
        found("class A:\n    k = 1\n    def f(self):\n        return k\n"),
        ["4 name 'k' is not defined"]
    );
    // What a comprehension or a lambda binds stays inside.
    assert_eq!(
        found("a = [i for i in range(3)]\nb = lambda p: p\nprint(i, p)\n"),
        ["3 name 'i' is not defined", "3 name 'p' is not defined"]
    );
}

#[test]
fn an_augmented_global_without_declaration_is_reported() {
    let problems = check("n = 0\ndef f():\n    n += 1\n", "t.tern");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].kind, "UnboundLocalError");
    assert_eq!(
        found("n = 0\ndef f():\n    global n\n    n += 1\n"),
        [""; 0]
    );
    assert_eq!(
        found("def f():\n    n = 0\n    def g():\n        nonlocal n\n        n += 1\n"),
        [""; 0]
    );
}

#[test]
fn every_way_of_binding_a_name_counts() {
    let source = "\
import te
import a.b
import c as d
from e import f, g as h
for i, (j, *k) in []:
    pass
with open('x') as l:
    pass
try:
    pass
except ValueError as m:
    print(m)
n: int = 0
o = [q for q in range(3) if (p := q)]
def r(s, /, t=1, *u, v, **w):
    global x
    x = 1
    return s, t, u, v, w, later, z
class y:
    z2 = 1
    z3 = z2
later = z = 2
print(te, a, d, f, h, i, j, k, l, n, o, p, r, x, y, __name__)
";
    assert_eq!(found(source), [""; 0]);
}

#[test]
fn annotations_are_not_evaluated() {
    assert_eq!(
        found("def f(a: Vector) -> Vector:\n    b: Other = a\n    return b\n"),
        [""; 0]
    );
}

#[test]
fn syntax_and_compile_errors_are_reported() {
    let syntax = check("x = (1 +\n", "t.tern");
    assert_eq!(syntax[0].kind, "SyntaxError");
    let outside = check("return 1\n", "t.tern");
    assert_eq!(outside[0].message, "'return' outside function");
    let declared = check("def f():\n    x = 1\n    global x\n", "t.tern");
    assert_eq!(declared[0].kind, "SyntaxError");
}

#[test]
fn what_the_compiler_does_not_run_yet_is_not_an_error_of_the_file() {
    let source = "import te\nclass A:\n    pass\n\nasync def f():\n    await te.wait(1)\n";
    assert_eq!(found(source), [""; 0]);
}

#[test]
fn a_report_points_at_the_name() {
    let source = "a = 1\n\tb = 2\nprint(é, prnt)\n";
    let source = source.replace("\tb = 2\n", "b = 2\n");
    let problems = check(&source, "t.tern");
    let report = problems[1].render("t.tern", &source);
    assert!(report.contains("t.tern:3:10"), "{report}");
    assert!(report.contains("  |          ^^^^\n"), "{report}");
    assert!(report.contains("did you mean 'print'?"), "{report}");
}

/// Compatibility scripts that fail with a name error in CPython too, on purpose. Those named
/// `err_*` are not listed. Some arrive with classes and generators.
const ON_PURPOSE: &[&str] = &[
    "args_default_errors.tern",
    "class_body_comprehension_scope.tern",
    "class_body_scope.tern",
    "class_descriptor_edges.tern",
    "comp_class_body_scope.tern",
    "comp_loop_var_not_leaked.tern",
    "genexp_free_variable_errors.tern",
    "scope_augmented_unbound.tern",
];

#[test]
fn the_compatibility_scripts_have_no_false_name_errors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/lang");
    let mut checked = 0;
    for folder in ["compat", "tern_only"] {
        for entry in std::fs::read_dir(root.join(folder)).expect("the folder") {
            let path = entry.expect("an entry").path();
            if path.extension().is_none_or(|e| e != "tern") {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let source = std::fs::read_to_string(&path).expect("UTF-8");
            checked += 1;
            // Scripts about errors read missing names on purpose.
            if name.starts_with("err_") || ON_PURPOSE.contains(&name.as_str()) {
                continue;
            }
            let names: Vec<_> = check(&source, &name)
                .into_iter()
                .filter(|p| p.kind == "NameError" || p.kind == "UnboundLocalError")
                .map(|p| format!("{}: {}", p.span.line, p.message))
                .collect();
            assert!(names.is_empty(), "{name}: {names:?}");
        }
    }
    assert!(checked > 100, "only {checked} scripts");
}

#[test]
fn formatting_keeps_line_endings_and_refuses_broken_files() {
    assert_eq!(format_source("x=1\n").as_deref(), Some("x = 1\n"));
    assert_eq!(
        format_source("if x:\r\n  y=1 # why\r\n").as_deref(),
        Some("if x:\r\n    y = 1  # why\r\n")
    );
    assert_eq!(format_source("x = (\n"), None);
}

#[test]
fn literals_that_do_not_fit_their_annotation_are_reported() {
    let source = "x: int = 'a'\ndef f(a: int) -> str:\n    return 1\nf('s')\n";
    assert_eq!(
        found(source),
        [
            "1 'x' is annotated as int, but the value is str",
            "3 'f' is annotated to return str, but this returns int",
            "4 parameter 'a' of 'f' is annotated as int, but the argument is str",
        ]
    );
    assert_eq!(check(source, "t.tern")[0].kind, "TypeError");
    assert_eq!(
        found("def f(a: bool = 1, *, b: list[int] = {}):\n    pass\n"),
        [
            "1 parameter 'a' is annotated as bool, but its default is int",
            "1 parameter 'b' is annotated as list[int], but its default is dict",
        ]
    );
    assert_eq!(
        found("def f(*a: int, k: str = '', **kw: float):\n    pass\nf(1, 'x', k=2, z='y')\n").len(),
        3
    );
    assert_eq!(found("class A:\n    n: int | None = -1.5\n").len(), 1);
    assert_eq!(found("def f() -> None:\n    return []\n").len(), 1);
}

#[test]
fn annotations_that_are_not_certainly_wrong_are_left_alone() {
    let source = "\
from typing import List
a: float = 1
b: int = True
c: str = None
d: List = 1
e: 'int' = 'a'
f: int | Other = 'a'
g: list[str] = [1]
h: object = 1
i: int = len('a')
def j(x: int = None, *args: str) -> int:
    def inner():
        return 'its own'
    k = lambda: 'its own'
    return None
def gen() -> int:
    yield 1
    return 'done'
def twice(x: int):
    pass
def twice(x: str):
    pass
twice('a')
def shadowed(x: int):
    pass
def other(shadowed):
    shadowed('a')
def deco(fn):
    return fn
@deco
def wrapped(x: int):
    pass
wrapped('a')
j(*c, 'a', 'b')
";
    assert_eq!(found(source), [""; 0]);
    // A file that gives a built-in type name another meaning is not judged by it.
    assert_eq!(found("class str:\n    pass\nx: str = 1\n"), [""; 0]);
}

#[test]
fn the_scripts_of_the_repository_have_no_type_errors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut checked = 0;
    for folder in ["tests/lang/compat", "tests/lang/tern_only", "examples"] {
        for entry in std::fs::read_dir(root.join(folder)).expect("the folder") {
            let path = entry.expect("an entry").path();
            // It passes an int to `x: None` to show that annotations are not checked when it runs.
            if path.extension().is_none_or(|e| e != "tern")
                || path.ends_with("func_annotations.tern")
            {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("UTF-8");
            checked += 1;
            let types: Vec<_> = check(&source, "t.tern")
                .into_iter()
                .filter(|p| p.kind == "TypeError")
                .map(|p| format!("{}: {}", p.span.line, p.message))
                .collect();
            assert!(types.is_empty(), "{}: {types:?}", path.display());
        }
    }
    assert!(checked > 100, "only {checked} scripts");
}

/// A folder with these files, made anew.
fn project(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("check-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    for (file, text) in files {
        let path = folder.join(file);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, text).expect("a file");
    }
    folder
}

fn found_in(folder: &Path, source: &str) -> Vec<String> {
    check_in(source, "main.tern", Some(folder))
        .into_iter()
        .map(|p| p.message)
        .collect()
}

#[test]
fn a_name_that_a_module_binds_inside_any_statement_can_be_imported() {
    let module = "\
import sys
if len(sys.argv) > 5:
    A = 1
else:
    B = 2
try:
    import math as C
except ImportError:
    C = None
else:
    D = 1
finally:
    E = 1
for F in range(2):
    G = F
while True:
    H = 1
    break
with open(__file__) as I:
    J = 1
if (K := 5) > 1:
    pass
L, (M, *N) = 1, (2, 3, 4)
if True: O = 1; P = 2
try:
    raise ValueError()
except ValueError as Q:
    R = 1
def f():
    global S
    S = 1
f()
[y for y in [1] if (T := y)]
if True: from math import pi as U
if True:
    import os.path
    from math import (
        tau as V,
    )
X: int = 1
for Y in [1]: Z = Y
class W:
    inner = 1
def g(p=(AA := 1)):
    local = lambda: (BB := 1)
    other = 1
later: int
";
    let folder = project("bound", &[("m.tern", module)]);
    let names = "A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, \
                 AA, f, g, os, sys";
    assert_eq!(
        found_in(&folder, &format!("from m import {names}\n")),
        [""; 0]
    );
    // What only exists inside a function, a class, a lambda or a comprehension does not.
    for name in ["inner", "local", "BB", "other", "later", "y", "p"] {
        assert_eq!(
            found_in(&folder, &format!("from m import {name}\n")),
            [format!("cannot import name '{name}' from 'm'")]
        );
    }
}

#[test]
fn what_the_project_gives_to_te_is_not_reported() {
    let folder = project(
        "attributes",
        &[
            (
                "setup.tern",
                "import te as engine\nengine.score, engine.lives = 0, 3\n",
            ),
            ("parts/__init__.tern", ""),
            (
                "parts/deep.tern",
                "import te\nfor te.level in [1]:\n    pass\n",
            ),
            (
                "other.tern",
                "class A:\n    def f(self):\n        self.widht = 1\n",
            ),
        ],
    );
    let source = "import te\nte.a, (te.b, *te.c) = 1, (2, 3)\nprint(te.a, te.b, te.c)\n\
                  print(te.score, te.lives, te.level)\nfrom te import score\n";
    assert_eq!(found_in(&folder, source), [""; 0]);
    // What no file gives it is still found.
    assert_eq!(
        found_in(&folder, "import te\nprint(te.widht)\n"),
        ["module 'te' has no attribute 'widht'"]
    );
}

#[test]
fn a_method_can_read_the_name_of_its_class() {
    let source = "class K:\n    def f(self):\n        def g():\n            return __class__\n        \
                  return g()\n";
    assert_eq!(found(source), [""; 0]);
    assert_eq!(
        found("def f():\n    return __class__\n"),
        ["2 name '__class__' is not defined"]
    );
}
