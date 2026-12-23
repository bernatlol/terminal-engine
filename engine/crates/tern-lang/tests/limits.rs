//! What is too big or too deep raises an exception: it never overflows the Rust stack, panics or
//! asks for more memory than the machine has.

use tern_lang::{ExcKind, SharedBuffer, Vm};

/// Runs a program on a thread with the stack `tern run` gives a script and returns how it failed.
fn failure(source: &str) -> ExcKind {
    let source = source.to_string();
    std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(move || {
            let module = tern_lang::parse(&source, "limits.tern").expect("a valid program");
            let program = tern_lang::compile(&module).expect("it compiles");
            let mut vm = Vm::new(Box::new(SharedBuffer::default()));
            vm.run(&program, "limits.tern", &source)
                .expect_err("it fails")
                .kind
        })
        .expect("a thread")
        .join()
        .expect("no panic")
}

#[test]
fn too_deep_is_a_recursion_error() {
    let tuples = "t = ()\nfor i in range(100000):\n    t = (t,)\n";
    let lists = "a = []\nfor i in range(100000):\n    a = [a]\n";
    let cases = [
        format!("{tuples}hash(t)\n"),
        format!("{tuples}print({{t}})\n"),
        format!("{tuples}print({{t: 1}})\n"),
        format!("{lists}print(a)\n"),
        format!("{lists}b = []\nfor i in range(100000):\n    b = [b]\nprint(a == b)\n"),
        format!("{lists}b = []\nfor i in range(100000):\n    b = [b]\nprint(a < b)\n"),
        "def f():\n    return f()\nf()\n".to_string(),
        "def f(x):\n    return list(map(f, [x]))\nf(1)\n".to_string(),
        "def f(x):\n    return sorted([1, 2], key=f)\nf(1)\n".to_string(),
        "m = iter([1])\nfor i in range(100000):\n    m = map(str, m)\nprint(list(m))\n".to_string(),
        "m = iter([1])\nfor i in range(100000):\n    m = enumerate(m)\nnext(m)\n".to_string(),
        "m = iter([1])\nfor i in range(100000):\n    m = zip(m)\nfor x in m:\n    pass\n"
            .to_string(),
        "m = iter([1])\nfor i in range(100000):\n    m = filter(None, m)\nprint(1 in m)\n"
            .to_string(),
    ];
    for source in cases {
        assert_eq!(failure(&source), ExcKind::RecursionError, "{source}");
    }
}

#[test]
fn too_big_is_a_memory_error() {
    for source in [
        "s = 'x' * 1000000\nfor i in range(40):\n    s = s + s\n",
        "s = 'x' * 1000000\nfor i in range(40):\n    s += s\n",
        "s = 'x' * 1000000\nfor i in range(40):\n    s = f'{s}{s}'\n",
        "s = 'x' * 1000000\nprint(s.replace('x', s))\n",
        "s = 'x' * 1000000\nprint(s.join(['a'] * 1000))\n",
        "s = ['x' * 1000000] * 1000\nprint(s)\n",
        "s = ['x' * 1000000] * 1000\nprint(*s)\n",
        "s = 'x' * 1000000\nprint(('{0}' * 1000).format(s))\n",
        "s = 'x' * 1000000\nprint(('%(a)s' * 1000) % {'a': s})\n",
        "print('%1000000000000d' % 1)\n",
        "print('%*d' % (10**15, 1))\n",
        "print('%.1000000000000f' % 1.0)\n",
        "print(format(1.5, '.1000000000f'))\n",
        "print(f'{1:>10000000000}')\n",
        "print('a'.ljust(10**12))\n",
        "print('a'.zfill(10**12))\n",
        "print('\\t'.expandtabs(10**12))\n",
        "a = [0] * 10**12\n",
        "a = list(range(10**12))\n",
        "a = []\na.extend(range(10**18))\n",
        "a = []\na += range(10**18)\n",
        "a = [*range(10**18)]\n",
        "a = [*iter(range(10**18))]\n",
        "a = [1]\na += reversed(range(10**18))\n",
        "def f(*a):\n    pass\nf(*range(10**18))\n",
        "a = set(range(10**18))\n",
        "a = frozenset(iter(range(10**18)))\n",
        "a = {*range(10**18)}\n",
        "a = {1} | {}.keys()\na.update(range(10**18))\n",
        "a = {}.keys() | range(10**18)\n",
        "a = dict.fromkeys(range(10**18))\n",
    ] {
        assert_eq!(failure(source), ExcKind::MemoryError, "{source}");
    }
}

#[test]
fn a_counter_past_the_largest_integer_is_an_overflow_error() {
    for source in [
        "round(9223372036854775807, -1)\n",
        "round(-9223372036854775807 - 1, -1)\n",
        "list(enumerate('ab', 9223372036854775807))\n",
    ] {
        assert_eq!(failure(source), ExcKind::OverflowError, "{source}");
    }
}

/// Recursion through a `key` or the function of `map` goes well past the depth of a tree of a game.
#[test]
fn recursion_through_native_functions_reaches_a_useful_depth() {
    let source = "def depth(n):\n    return 0 if n == 0 else 1 + max(map(depth, [n - 1]))\ndef keyed(n):\n    return n if n == 0 else sorted([0], key=lambda v: keyed(n - 1))[0]\nprint(depth(450), keyed(450))\n";
    let output = std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(move || {
            let module = tern_lang::parse(source, "limits.tern").expect("a valid program");
            let program = tern_lang::compile(&module).expect("it compiles");
            let output = SharedBuffer::default();
            let mut vm = Vm::new(Box::new(output.clone()));
            vm.run(&program, "limits.tern", source).expect("it runs");
            output.text()
        })
        .expect("a thread")
        .join()
        .expect("no panic");
    assert_eq!(output, "450 0\n");
}

/// Comparing frozensets walks them as deep as they are nested. Beyond the limit it must fail at
/// once: an answer of "unequal" made every level above probe and compare again.
#[test]
fn comparing_frozensets_nested_too_deep_is_a_recursion_error() {
    let nested = "x = frozenset()\ny = frozenset()\nfor i in range(3000):\n    x = frozenset([x])\n    y = frozenset([y])\n";
    for last in [
        "print(x == y)",
        "print(x != y)",
        "print(y in {x})",
        "print({x: 1}[y])",
        "print({x: 1} == {y: 1})",
        "print({x} <= {y})",
        "print([x].count(y))",
        "d = {x: 1}\nd[y] = 2",
        "print(len({x, y}))",
        "def f():\n    return x == y\nprint(sorted([1], key=lambda v: f()))",
    ] {
        assert_eq!(
            failure(&format!("{nested}{last}\n")),
            ExcKind::RecursionError,
            "{last}"
        );
    }
}

/// Looking for a member of a set or of a view compares values, which can walk into views again. The
/// depth must be counted across that, or it overflows the Rust stack.
#[test]
fn comparisons_that_go_through_views_of_dicts_are_a_recursion_error() {
    // Two dictionaries that hold their own views, and two chains of views without any cycle.
    let cyclic = "d = {}\nd[1] = d.items()\ne = {}\ne[1] = e.items()\n";
    let in_lists = "d = {}\nd[1] = [d.items()]\ne = {}\ne[1] = [e.items()]\n";
    let chains = "a = {1: 0}.items()\nb = {1: 0}.items()\nfor i in range(20000):\n    a = {1: a}.items()\n    b = {1: b}.items()\n";
    let cases = [
        format!("{cyclic}print(d.items() == e.items())\n"),
        format!("{cyclic}print(d.items() != e.items())\n"),
        format!("{cyclic}print(d == e)\n"),
        format!("{cyclic}print(d.items() <= e.items())\n"),
        format!("{cyclic}print(d.items() ^ e.items())\n"),
        format!("{cyclic}print([d.items()] == [e.items()])\n"),
        format!("{cyclic}print((1, e.items()) in d.items())\n"),
        format!("{cyclic}print(e.items() in [d.items()])\n"),
        format!("{cyclic}[d.items()].remove(e.items())\n"),
        format!("{cyclic}print([d.items()] < [e.items()])\n"),
        format!("{cyclic}print(e.items() in d.values())\n"),
        format!("{in_lists}print(d == e)\n"),
        format!("{chains}print(a == b)\n"),
        // On top of the deepest recursion through built-ins.
        format!(
            "{cyclic}def f(n):\n    return d == e if n == 0 else max(map(f, [n - 1]))\nf(450)\n"
        ),
    ];
    for source in cases {
        assert_eq!(failure(&source), ExcKind::RecursionError, "{source}");
    }
}

#[test]
fn hashing_tuples_around_objects_that_hash_again_is_a_recursion_error() {
    let endless = "class A:\n    def __hash__(self):\n        x = A()\n        \
                   for i in range(900):\n            x = (x,)\n        return hash(x)\n";
    for last in ["hash(A())\n", "print({A(): 1})\n", "print({A()})\n"] {
        let source = format!("{endless}{last}");
        assert_eq!(failure(&source), ExcKind::RecursionError, "{source}");
    }
}

/// `levels` of `try` with `finally`, each with more of them in both clauses and a `return` at the
/// bottom. The compiler copies `2 ** levels - 1` clauses one inside another.
fn returns_inside_finally(levels: usize, indent: usize, source: &mut String) {
    let pad = " ".repeat(indent);
    if levels == 0 {
        source.push_str(&format!("{pad}return 1\n"));
        return;
    }
    for clause in ["try", "finally"] {
        source.push_str(&format!("{pad}{clause}:\n"));
        returns_inside_finally(levels - 1, indent + 1, source);
    }
}

#[test]
fn copies_of_finally_clauses_inside_one_another_are_limited() {
    let compile = |levels| {
        let mut source = "def f():\n".to_string();
        returns_inside_finally(levels, 1, &mut source);
        let module = tern_lang::parse(&source, "limits.tern").expect("a valid program");
        tern_lang::compile(&module).map(drop)
    };
    compile(3).expect("a few copies are compiled");
    // 16 levels would take 65535 copies one inside another, more than the stack holds.
    let error = compile(16).expect_err("too many copies");
    assert!(
        error
            .to_string()
            .contains("too many statically nested blocks"),
        "{error}"
    );
}
