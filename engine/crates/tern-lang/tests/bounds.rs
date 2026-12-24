//! What a host relies on to keep a script in bounds: the interrupt hook is asked in proportion to
//! the work of native code, and the memory limit holds against scripts that catch its error and
//! against native code that builds much at once.

use tern_lang::{ModuleId, SharedBuffer, Vm};

fn on_a_big_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(test)
        .expect("a thread")
        .join()
        .expect("the test passes")
}

fn load(vm: &mut Vm, source: &str) -> ModuleId {
    let module = tern_lang::parse(source, "game.tern").expect("the script parses");
    let program = tern_lang::compile(&module).expect("the script compiles");
    vm.load_module(&program, "__main__", "game.tern", source)
}

/// Runs one entry in the module, and gives the error as it prints and the code it was stopped with.
fn entry(vm: &mut Vm, main: ModuleId, source: &str) -> Result<(), (String, Option<u32>)> {
    let parsed = tern_lang::parse(source, "<stdin>").expect("it parses");
    let program = vm.compile_entry(main, &parsed).expect("it compiles");
    vm.run_entry(main, &program, "<stdin>", source)
        .map_err(|e| (e.to_string(), e.interrupt_code()))
}

const SETUP: &str = "\
import collections, json, os, re

def shared(leaf):
    t = (leaf,)
    for i in range(60):
        t = (t, t)
    return t

x = [0] * 200_000
y = list(x)
t = tuple(x)
s = 'ab ' * 1_500_000
d = {i: i for i in range(200_000)}
d2 = dict(d)
keys = set(d)
q = collections.deque(x)
j = json.dumps(x)
words = ['a'] * 200_000
deep, other = shared(1), shared(1)
classes = shared(str)
hash(deep), hash(other)
table = {deep: 1}
slices = 1
for i in range(60):
    slices = slice(slices, slices)
prefixes = ('b',) * 100_000
kinds = (ValueError,) * 100_000
";

/// Each is one operation that runs no loop or call of the script, so that only native code can ask
/// the hook.
const OPERATIONS: &[&str] = &[
    "1 in x",
    "1 in t",
    "x.count(1)",
    "t.count(1)",
    "x.index(1)",
    "t.index(1)",
    "x.remove(1)",
    "x == y",
    "x < y",
    "x.sort()",
    "sorted(x)",
    "sorted(x, key=str)",
    "x.copy()",
    "x[1:]",
    "t[1:]",
    "x + y",
    "x * 2",
    "x.reverse()\nx.reverse()\nx.reverse()\nx.reverse()\nx.reverse()",
    "list(t)",
    "repr(x)",
    "d == d2",
    "d.copy()",
    "keys | keys",
    "keys == set()\nkeys <= keys",
    "q.count(1)",
    "1 in q",
    "s.count('z')",
    "s.find('z')",
    "'z' in s",
    "s.upper()",
    "s.title()",
    "s.split()",
    "s.split('a')",
    "s.splitlines()",
    "s.replace('a', 'c')",
    "s.strip()",
    "s.isascii()",
    "s + s",
    "s * 2",
    "s[1:]",
    "f'{s}{s}'",
    "s.encode if False else repr(s)",
    "''.join(words)",
    "json.dumps(x)",
    "json.loads(j)",
    "re.search('z', s)",
    "re.findall('a', s)",
    "re.sub('a', 'c', s)",
    "re.split(' ', s)",
    // Containers that hold the same one twice, many levels deep: there is no end to walking them.
    "deep == other",
    "deep < other",
    "other in table",
    "table.get(other)",
    "repr(deep)",
    "json.dumps(deep)",
    "isinstance(1, classes)",
    "hash(slices)",
    "{slices: 1}",
    "(slices,) in keys",
    "s.startswith(prefixes)",
    "s.endswith(prefixes)",
    "'x'.strip(s)",
    "'%s' % s",
    "'{}'.format(s)",
    "format(s, '>1')",
    "os.path.basename(s)",
    "os.path.join(s, s)",
    "try:\n    raise KeyError\nexcept kinds:\n    pass\nexcept KeyError:\n    pass",
];

#[test]
fn native_loops_ask_the_interrupt_hook_in_proportion_to_their_work() {
    on_a_big_stack(|| {
        let mut missed = Vec::new();
        for operation in OPERATIONS {
            let mut vm = Vm::new(Box::new(SharedBuffer::default()));
            let main = load(&mut vm, SETUP);
            vm.execute(main).expect("the setup runs");
            vm.set_interrupt_hook(10_000, Box::new(|| Some(1)));
            match entry(&mut vm, main, operation) {
                Err((_, Some(1))) => {}
                other => missed.push(format!("{operation}: {other:?}")),
            }
        }
        assert!(missed.is_empty(), "not stopped:\n{}", missed.join("\n"));
    });
}

#[test]
fn a_memory_error_that_is_caught_again_and_again_ends_the_script() {
    on_a_big_stack(|| {
        for handler in [
            "except Exception:\n        pass",
            "except BaseException:\n        pass",
            "finally:\n        continue",
        ] {
            let mut vm = Vm::new(Box::new(SharedBuffer::default()));
            vm.set_memory_limit(Some(32 << 20));
            let main = load(
                &mut vm,
                &format!(
                    "x = []\nwhile len(x) < 200_000:\n    try:\n        \
                     x.append('a' * 1000 + str(len(x)))\n    {handler}\n"
                ),
            );
            let error = vm.execute(main).expect_err("it is ended");
            assert_eq!(error.type_name, "MemoryError", "{handler}: {error}");
            let held = vm.memory().live_bytes;
            assert!(held < 48 << 20, "{handler}: {held} bytes held");
            // The machine goes on, and what was kept can be let go.
            entry(&mut vm, main, "x = None\ny = [0] * 1000\n").expect("it goes on");
        }
    });
}

#[test]
fn native_code_that_builds_many_objects_stops_at_the_memory_limit() {
    on_a_big_stack(|| {
        let mut vm = Vm::new(Box::new(SharedBuffer::default()));
        vm.set_memory_limit(Some(64 << 20));
        let main = load(
            &mut vm,
            "import re, json, string\na = 'a' * 4_000_000\nn = '\\n' * 4_000_000\n\
             w = 'a ' * 2_000_000\nj = '[' + '[],' * 1_000_000 + '[]]'\n",
        );
        vm.execute(main).expect("the setup runs");
        for operation in [
            "a.split('a')",
            "w.split()",
            "n.splitlines()",
            "w.rsplit(' ')",
            "string.capwords(w)",
            "list(a * 2)",
            "re.split('a', a)",
            "re.findall('a', a)",
            "json.loads(j)",
            "repr([a] * 100)",
            "''.join([a] * 100)",
            "('{0}' * 100).format(a)",
            "('%s' * 100) % ((a,) * 100)",
            "a.replace('a', 'x' * 100)",
            "a.ljust(100_000_000)",
            "json.dumps([a] * 100)",
        ] {
            let allocated = vm.memory().live_bytes + vm.memory().allocated_bytes;
            let error = entry(&mut vm, main, operation).expect_err(operation).0;
            assert!(error.contains("MemoryError"), "{operation}: {error}");
            // What the operation had built when it was stopped: not all it was going to.
            let built =
                (vm.memory().live_bytes + vm.memory().allocated_bytes).saturating_sub(allocated);
            assert!(built < 96 << 20, "{operation}: {built} bytes");
            vm.collect_garbage();
        }
    });
}

#[test]
fn copying_an_iterator_keeps_what_it_walks_while_the_source_moves_on() {
    on_a_big_stack(|| {
        let source = "\
import copy

class A:
    def __deepcopy__(self, memo):
        list(it)
        [[i] for i in range(50)]
        return A()

for it in [iter([A(), A()]), iter((A(), A())), reversed([A(), A()]), map(str, [1, 2]),
           zip([A()], [A()]), iter({'a': A()}.values()), enumerate([A()])]:
    print(len(list(copy.deepcopy(it))))
";
        let output = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(output.clone()));
        vm.set_gc_stress(true);
        let main = load(&mut vm, source);
        vm.execute(main).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(output.text().lines().count(), 7);
    });
}

#[test]
fn modules_that_nothing_reaches_are_freed() {
    on_a_big_stack(|| {
        let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("bounds_modules");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(
            folder.join("big.tern"),
            "data = list(range(20_000))\ndef first():\n    return data[0]\n",
        )
        .expect("a file");
        let source = "\
import dataclasses, sys

def make(data):
    @dataclasses.dataclass(order=True)
    class P:
        x: object = dataclasses.field(default_factory=lambda: data)
    class Q:
        y: list = data
    Q.__annotations__
    return P

kept = make([1])
for i in range(200):
    make(list(range(20_000)))
    import big
    f = big.first
    del sys.modules['big']
    del big
    assert f() == 0
assert kept().x == [1] and kept() == kept()
";
        let mut vm = Vm::new(Box::new(SharedBuffer::default()));
        vm.set_import_roots(Some(&folder), None);
        vm.set_memory_limit(Some(64 << 20));
        let main = load(&mut vm, source);
        vm.execute(main).unwrap_or_else(|e| panic!("{e}"));
        vm.collect_garbage();
        let held = vm.memory().live_bytes;
        assert!(held < 4 << 20, "{held} bytes held");
    });
}

#[test]
fn functions_keep_their_modules_when_the_collector_runs_all_the_time() {
    on_a_big_stack(|| {
        let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("bounds_stress");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(
            folder.join("mod.tern"),
            "import sys\nsize = 3\ndef count():\n    for i in range(size):\n        yield i\n\
             def show():\n    return [size, __name__]\n",
        )
        .expect("a file");
        std::fs::write(
            folder.join("gone.tern"),
            "import sys\ndel sys.modules[__name__]\nword = 'still ' + 'here'\n",
        )
        .expect("a file");
        let source = "\
import dataclasses, sys

def take():
    import mod
    pair = (mod.count(), mod.show)
    del sys.modules['mod']
    return pair

@dataclasses.dataclass
class P:
    x: int = 1

for i in range(3):
    numbers, show = take()
    print(list(numbers), show())
    @dataclasses.dataclass
    class Q:
        y: 'int' = i
    print(Q(), Q.__annotations__ == {'y': 'int'})
    import gone
    print(gone.word)
print(P(), P.__init__.__name__)
";
        let output = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(output.clone()));
        vm.set_import_roots(Some(&folder), None);
        vm.set_gc_stress(true);
        let main = load(&mut vm, source);
        vm.execute(main).unwrap_or_else(|e| panic!("{e}"));
        let expected: String = (0..3)
            .map(|i| {
                format!("[0, 1, 2] [3, 'mod']\ntake.<locals>.Q(y={i}) True\nstill here\n")
                    .replace("take.<locals>.", "")
            })
            .collect::<String>()
            + "P(x=1) __init__\n";
        assert_eq!(output.text(), expected);
    });
}

#[test]
fn what_a_script_dropped_does_not_count_against_the_next_allocation() {
    on_a_big_stack(|| {
        for source in [
            "x = 'a' * 15_000_000\nx = None\ny = 'b' * 10_000_000\n",
            "def work():\n    s = 'a' * 11_000_000\n    return len(s)\n\
             for i in range(5):\n    work()\n",
            "x = 'a' * 15_000_000\nfor i in range(3):\n    del x\n    x = 'a' * 15_000_000\n",
            "x = [0] * 800_000\ndel x\ny = [0] * 500_000\n",
            "x = 'a' * 15_000_000\ntry:\n    y = 'b' * 10_000_000\nexcept MemoryError:\n    \
             x = None\n    y = 'b' * 10_000_000\n",
            "x = 'a' * 15_000_000\nx = None\ny = 'b' * 5_000_000\nz = f'{y}{y}'\n",
            "x = 'a' * 15_000_000\nx = None\ny = ['b' * 1000] * 10_000\nz = ''.join(y)\n",
            // Native code that makes many strings, after what there was before was dropped.
            "y = 'b ' * 220_000\nx = 'a' * 18_000_000\nx = None\nz = y.split()\n",
        ] {
            for stress in [false, true] {
                let mut vm = Vm::new(Box::new(SharedBuffer::default()));
                vm.set_memory_limit(Some(20 << 20));
                vm.set_gc_stress(stress);
                let main = load(&mut vm, source);
                vm.execute(main)
                    .unwrap_or_else(|e| panic!("{source}stress {stress}: {e}"));
            }
        }
        // What is still held does count, however it is asked for.
        for source in [
            "x = 'a' * 15_000_000\ny = 'b' * 10_000_000\n",
            "x = ['a' * 15_000_000]\ny = x\nx = None\nz = 'b' * 10_000_000\n",
            "def work():\n    s = 'a' * 15_000_000\n    return 'b' * 10_000_000\nwork()\n",
        ] {
            let mut vm = Vm::new(Box::new(SharedBuffer::default()));
            vm.set_memory_limit(Some(20 << 20));
            let main = load(&mut vm, source);
            let error = vm.execute(main).expect_err(source);
            assert_eq!(error.type_name, "MemoryError", "{source}{error}");
        }
    });
}

#[test]
fn moving_a_key_that_is_stopped_leaves_the_dictionary_whole() {
    on_a_big_stack(|| {
        for operation in [
            "d.move_to_end(0)",
            "d.move_to_end(0, last=False)",
            "d.move_to_end(99_999, last=False)",
        ] {
            let output = SharedBuffer::default();
            let mut vm = Vm::new(Box::new(output.clone()));
            let main = load(
                &mut vm,
                "import collections\n\
                 d = collections.OrderedDict((i, i) for i in range(100_000))\n",
            );
            vm.execute(main).expect("the setup runs");
            vm.set_interrupt_hook(500, Box::new(|| Some(1)));
            let stopped = entry(&mut vm, main, operation);
            vm.clear_interrupt_hook();
            assert!(
                matches!(stopped, Err((_, Some(1)))),
                "{operation}: {stopped:?}"
            );
            entry(
                &mut vm,
                main,
                "print(len(d), 0 in d, 99_999 in d, sum(d) == sum(range(100_000)))\n",
            )
            .expect("it goes on");
            assert_eq!(output.text(), "100000 True True True\n", "{operation}");
        }
    });
}

#[test]
fn a_comparison_that_is_stopped_never_answers() {
    on_a_big_stack(|| {
        // `-1` and `-2` hash alike in CPython, so these keys do too, and only comparing their
        // nested items tells them apart.
        let setup = "\
def shared(leaf):
    t = (leaf,)
    for i in range(60):
        t = (t, t)
    return t

one, two = shared(-1), shared(-2)
table = {one: 'one'}
members = {one}
frozen = {frozenset([one]): 'one'}
other = frozenset([two])
assert hash(one) == hash(two)
";
        for operation in [
            "table[two] = 'two'",
            "del table[two]",
            "table.pop(two)",
            "table.setdefault(two, 'two')",
            "members.add(two)",
            "members.discard(two)",
            "members.remove(two)",
            "frozen[other] = 'two'",
        ] {
            let output = SharedBuffer::default();
            let mut vm = Vm::new(Box::new(output.clone()));
            let main = load(&mut vm, setup);
            vm.execute(main).expect("the setup runs");
            vm.set_interrupt_hook(1, Box::new(|| Some(1)));
            let stopped = entry(&mut vm, main, operation);
            vm.clear_interrupt_hook();
            assert!(
                matches!(stopped, Err((_, Some(1)))),
                "{operation}: {stopped:?}"
            );
            entry(
                &mut vm,
                main,
                "print(list(table.values()), len(members), one in members, two in members, \
                 list(frozen.values()))\n",
            )
            .expect("it goes on");
            assert_eq!(
                output.text(),
                "['one'] 1 True False ['one']\n",
                "{operation}"
            );
        }
    });
}

#[test]
fn the_names_of_attributes_count_against_the_memory_limit() {
    on_a_big_stack(|| {
        for target in ["c", "C", "sys"] {
            let source = format!(
                "import sys\nclass C:\n    pass\nc = C()\nfor i in range(40_000):\n    \
                 name = str(i) + 'x' * 1000\n    setattr({target}, name, 1)\n    \
                 delattr({target}, name)\n"
            );
            let mut vm = Vm::new(Box::new(SharedBuffer::default()));
            vm.set_memory_limit(Some(16 << 20));
            let main = load(&mut vm, &source);
            let error = vm.execute(main).expect_err(target);
            assert_eq!(error.type_name, "MemoryError", "{target}: {error}");
        }
    });
}
