//! Text that is built and read piece by piece, as a script that draws a frame does. Each program here
//! takes minutes when every step copies or walks the whole text, and well under a second otherwise,
//! even in a debug build: the limit is far from both, so that a busy machine does not fail it.

use std::time::{Duration, Instant};

use tern_lang::{SharedBuffer, Vm};

const LIMIT: Duration = Duration::from_secs(20);

fn check(source: &str, expected: &str) {
    let module = tern_lang::parse(source, "speed.tern").expect("a valid program");
    let program = tern_lang::compile(&module).expect("it compiles");
    let output = SharedBuffer::default();
    let mut vm = Vm::new(Box::new(output.clone()));
    let start = Instant::now();
    vm.run(&program, "speed.tern", source).expect("it runs");
    let elapsed = start.elapsed();
    assert_eq!(output.text(), expected, "{source}");
    assert!(elapsed < LIMIT, "{elapsed:?} for:\n{source}");
}

#[test]
fn appending_to_a_string_does_not_copy_it() {
    check(
        "s = ''\nfor i in range(400000):\n    s += 'abcdefgh'\nprint(len(s))\n",
        "3200000\n",
    );
    // Reading what was just appended, ASCII or not, must not either.
    check(
        "s = ''\nn = 0\nfor i in range(100000):\n    s += '█·'\n    n += (s[-1] == '·') + (s[i] in '█·') + len(s[i:i + 3])\nprint(len(s), n)\n",
        "200000 499999\n",
    );
}

#[test]
fn indexing_and_searching_do_not_walk_the_whole_string() {
    check(
        "s = 'é' * 400000\nn = 0\nfor i in range(100000):\n    n += len(s[i:i + 2]) + len(s[i]) + len(s[-1])\nprint(n)\n",
        "400000\n",
    );
    check(
        "s = 'é' * 400000\na = 'a' * 400000\nn = 0\nfor i in range(20000):\n    n += s.find('é', i) + s.startswith('é', i) + a.startswith('é', i) + s.endswith('é', 0, i + 1) + s.index('é', i) + s.count('é', i, i + 3)\nprint(n)\n",
        "400080000\n",
    );
}

#[test]
fn padding_with_zeros_builds_the_text_once() {
    check(
        "print(len(f'{1:0300000}'), len(f'{1.5:0300000,}'), len(f'{-1:0300000_x}'), len('%.1000000d' % 1), len(f'{1:0300000,d}'))\n",
        "300000 300000 300000 1000000 300001\n",
    );
}

#[test]
fn the_hash_of_a_big_key_is_computed_once() {
    check(
        "s = 'a' * 1000000\nf = frozenset(range(100000))\nd = {s: 0, f: 0}\nfor i in range(20000):\n    d[s] += 1\n    d[f] += 1\nprint(d[s], d[f], s in {s}, len(d))\n",
        "20000 20000 True 2\n",
    );
}

/// What a parser or a log does after each piece it adds: each of these reads must look only at what
/// it needs, not copy the whole text first. The copies would add up to hundreds of gigabytes.
#[test]
fn comparing_and_searching_an_appended_string_do_not_copy_it() {
    let reads = "
        k += s == '' or s != s or s < 'a' or 'x' not in s or s.find('x') != 0 or s.index('x') != 0
        k += s.startswith('y') or s.endswith('y') or s.startswith(('y', 'z')) or s.count('x', 0, 2) != 2
        k += len(s.removeprefix('y')) + len(s.removesuffix('y')) + len(s.replace('y', 'z', 0)) != 3 * len(s)
        k += len(s.strip('y')) != len(s) or len(s.ljust(1)) != len(s) or s[:3] == 'y'
        k += not s.isupper() and s[0] == 'y'
        for c in s:
            break
";
    for piece in ["x", "é"] {
        let source = format!(
            "def f():\n    s = ''\n    k = 0\n    for i in range(50000):\n        s += 'x' * 100 + '{piece}'{reads}    print(len(s), k)\nf()\n"
        );
        check(&source, "5050000 0\n");
    }
}
