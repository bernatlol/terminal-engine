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
import collections, json, re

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
            let built = (vm.memory().live_bytes + vm.memory().allocated_bytes)
                .saturating_sub(allocated);
            assert!(built < 96 << 20, "{operation}: {built} bytes");
            vm.collect_garbage();
        }
    });
}
