//! The language tests: every script of `tests/lang/compat` must print the same, and fail the same way,
//! in Tern and in CPython; and must behave the same with the garbage collector running at every
//! allocation.

mod common;

use common::Outcome;

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
        .replace("\r\n", "\n")
}

fn describe(outcome: &Outcome) -> String {
    format!(
        "stdout:\n{}\nerror: {}",
        outcome.stdout,
        outcome.error.as_deref().unwrap_or("(none)")
    )
}

/// The scripts are not Rust: a fixed floor so that deleting them by mistake does not pass.
#[test]
fn there_are_enough_scripts() {
    let count = common::scripts("compat").len();
    assert!(count >= 150, "only {count} scripts in tests/lang/compat");
}

#[test]
fn scripts_print_what_cpython_prints() {
    let Some(python) = common::python() else {
        return;
    };
    let mut failures = Vec::new();
    let files = common::scripts("compat");
    for path in &files {
        let source = read(path);
        let name = path.file_name().expect("a file").to_string_lossy();
        let ours = common::run_tern(&source, &name, false);
        let theirs = common::run_python(python, path);
        if ours != theirs {
            failures.push(format!(
                "{name}\n--- tern\n{}\n--- cpython\n{}",
                describe(&ours),
                describe(&theirs)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} scripts differ:\n\n{}",
        failures.len(),
        files.len(),
        failures.join("\n\n")
    );
    println!("compared {} scripts with CPython", files.len());
}

/// One failing expression each: a script stops at its first error, so these cannot share one.
const ERRORS: &[&str] = &[
    "'a'.find(5)",
    "'a'.rindex(None)",
    "'a'.count()",
    "'a'.find('a', 1, 2, 3)",
    "'a'.index('a', 'x')",
    "'a'.startswith('a', None, 1.5)",
    "'a'.ljust()",
    "'a'.center(1, 2, 3)",
    "'a'.strip(1)",
    "'a'.lstrip('a', 1)",
    "'a'.removeprefix(None)",
    "'a'.removesuffix(5)",
    "'a'.partition(None)",
    "'a'.replace('a')",
    "'a'.replace('a', None)",
    "'a'.format_map(zz=1)",
    "[1].index(2)",
    "[1].index(None)",
    "[1].index(1, 0, None)",
    "(1,).index(1, None)",
    "[].pop(None)",
    "[].pop('a')",
    "[1].pop(zz=1)",
    "{}.get(zz=1)",
    "set().union(zz=1)",
    "frozenset().copy(1)",
    "{1}.issubset()",
    "frozenset().symmetric_difference(1, 2)",
    "{}.keys().isdisjoint()",
    "(5).conjugate(1)",
    "range(3).index('a')",
    "range(3).index(5)",
    "type()",
    "enumerate(1, 2, 3)",
    "format(1, None)",
    "'%5%' % ()",
    "'%5%' % (1,)",
    "'%-%' % ()",
    "'%(a)5%' % {'a': 1}",
    "'%*%' % (3,)",
    "round(1.7976931348623157e308, -308)",
    "list(map(max, [1], [1, 2], strict=True))",
    "list(map(max, [1, 2], [1], strict=True))",
    "list(map(max, [1, 2], [1, 2], [1], strict=True))",
    "map(max, [1], zz=1)",
    "(5.7e218) ** 2",
    "'abc'.startswith(1, 5)",
    "'abc'.endswith(100, 100, 100)",
    "'abc'.startswith((1, 'a'))",
    "'abc'.startswith(('z', 1), 5)",
    "{1: 2}.pop([1], 2)",
    "{}.pop([1])",
    "dict(a=1, **{'a': 2})",
    "list(a=1, **{'a': 2})",
    "str(object=1, **{'object': 2})",
    "int(base=1, **{'base': 2})",
    "int(base=2)",
    "int(base=None)",
    "print(*1)",
    "print(*1, a=1)",
    "print(1, *1)",
    "print(**1)",
    "[*1]",
    "len(*1)",
    "[].append(*1)",
    "{}.get(*1)",
    "dict(*1)",
    "(lambda *a: 0)(*1)",
    "(lambda **k: 0)(**1)",
    "(lambda **k: 0)(a=1, **{'a': 2})",
];

#[test]
fn errors_of_built_ins_are_those_of_cpython() {
    let Some(python) = common::python() else {
        return;
    };
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("one_error.py");
    let mut failures = Vec::new();
    for expression in ERRORS {
        let source = format!("print({expression})\n");
        std::fs::write(&path, &source).expect("the script is written");
        let ours = common::run_tern(&source, "one_error.tern", false);
        let theirs = common::run_python(python, &path);
        assert!(theirs.error.is_some(), "{expression} fails in CPython");
        if ours != theirs {
            failures.push(format!(
                "{expression}\n  tern:    {:?}\n  cpython: {:?}",
                ours.error, theirs.error
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Reading a name that has no value yet, in and around comprehensions. CPython puts a comprehension
/// inside the code of its function, so a local of that function is a local there too.
const UNSET: &[&str] = &[
    "def f():\n    print([x for _ in [1]])\n    x = 1\nf()\n",
    "def f():\n    print([[x for _ in [1]] for _ in [1]])\n    x = 1\nf()\n",
    "def f():\n    print([(x, (x := 1)) for _ in [1]])\nf()\n",
    "def f():\n    x = 1\n    del x\n    print({x: 1 for _ in [1]})\nf()\n",
    "def f():\n    g = lambda: x\n    print({x for _ in [1]})\n    x = 1\nf()\n",
    "def f():\n    print([(lambda: x)() for _ in [1]])\n    x = 1\nf()\n",
    "def f():\n    print((lambda: [x for _ in [1]])())\n    x = 1\nf()\n",
    "def f():\n    def g():\n        print([x for _ in [1]])\n    g()\n    x = 1\nf()\n",
    "print([x for _ in [1]])\nx = 1\n",
];

#[test]
fn unset_names_raise_what_cpython_raises() {
    let Some(python) = common::python() else {
        return;
    };
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("unset_name.py");
    let mut failures = Vec::new();
    for source in UNSET {
        std::fs::write(&path, source).expect("the script is written");
        let ours = common::run_tern(source, "unset_name.tern", false);
        let theirs = common::run_python(python, &path);
        assert!(theirs.error.is_some(), "{source} fails in CPython");
        if ours != theirs {
            failures.push(format!(
                "{source}\n  tern:    {:?}\n  cpython: {:?}",
                ours.error, theirs.error
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A collection after every allocation finds a value that native code forgot to root.
#[test]
fn scripts_behave_the_same_when_the_collector_runs_all_the_time() {
    let mut failures = Vec::new();
    for path in common::scripts("compat") {
        let source = read(&path);
        let name = path.file_name().expect("a file").to_string_lossy();
        let normal = common::run_tern(&source, &name, false);
        let stressed = common::run_tern(&source, &name, true);
        if normal != stressed {
            failures.push(format!(
                "{name}\n--- normal\n{}\n--- gc stress\n{}",
                describe(&normal),
                describe(&stressed)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The scripts of `tests/lang/traceback` fail, or exit, on purpose: everything they write to
/// standard error, and the exit status, must be CPython's.
#[test]
fn tracebacks_are_those_of_cpython() {
    let files = common::scripts("traceback");
    assert!(files.len() >= 40, "the traceback scripts are missing");
    let Some(python) = common::python() else {
        return;
    };
    let mut failures = Vec::new();
    for path in files {
        let source = read(&path);
        let name = path.file_name().expect("a file").to_string_lossy();
        let ours = common::report_of_tern(&source, &name, false);
        let theirs = common::report_of_python(python, &path);
        if ours != theirs {
            failures.push(format!(
                "{name}\n--- tern (status {})\n{}{}\n--- cpython (status {})\n{}{}",
                ours.status, ours.stdout, ours.stderr, theirs.status, theirs.stdout, theirs.stderr
            ));
        }
        if common::report_of_tern(&source, &name, true) != ours {
            failures.push(format!(
                "{name}: differs with the collector running all the time"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Tern-only behaviour: `NAME.tern` prints what `NAME.expected` holds. A script that fails has
/// `--- error: LAST LINE` as the last line of its expected file.
#[test]
fn tern_only_scripts_print_what_is_expected() {
    let mut failures = Vec::new();
    for path in common::scripts("tern_only") {
        let source = read(&path);
        let name = path.file_name().expect("a file").to_string_lossy();
        let expected = read(&path.with_extension("expected"));
        let ours = common::run_tern(&source, &name, false);
        let mut actual = ours.stdout.clone();
        if let Some(error) = &ours.error {
            actual.push_str(&format!("--- error: {error}\n"));
        }
        if actual != expected {
            failures.push(format!(
                "{name}\n--- expected\n{expected}\n--- actual\n{actual}"
            ));
        }
        let stressed = common::run_tern(&source, &name, true);
        if stressed != ours {
            failures.push(format!(
                "{name}: differs with the collector running all the time"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
