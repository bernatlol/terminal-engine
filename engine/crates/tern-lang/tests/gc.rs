//! The garbage collector: nothing that a program drops stays allocated, the heap does not grow with
//! the work done, and a program means the same with a collection after every allocation.

use tern_lang::{SharedBuffer, Vm};

/// Makes one of every kind of object, several of them in cycles, `ROUNDS` times over, and drops them
/// all. Attribute names, strings and keys are different in every round.
const CHURN: &str = r#"
def classes(i):
    class Base:
        def __init__(self, n):
            self.n = n
            self.me = self

        def __hash__(self):
            return self.n % 3

        def __eq__(self, other):
            return self is other

        @property
        def double(self):
            return self.n * 2

        def __len__(self):
            return 2

        def __getitem__(self, at):
            if at > 1:
                raise IndexError
            return self.n + at

    class Child(Base):
        instances = []

        def __add__(self, other):
            return NotImplemented

        def __radd__(self, other):
            return super().double

        def get(self):
            return super()

    first, second = Child(i), Child(i + 3)
    Child.instances.append(first)
    keys = {first: 1, second: 2, (first, 1): 3}
    members = {first, second, Base(i)}
    total = (Base(i) + first) + first.get().double
    total += sum(first) + sum(reversed(second))
    bound = [first.get, first.__eq__, Child.double, staticmethod(first.get), Child.__init__]
    try:
        first + 1
    except TypeError as error:
        first.error = error
    return keys[second] + len(members) + total + len(bound)

class Manager:
    def __init__(self, seen):
        self.seen = seen
        self.me = self

    def __enter__(self):
        return self

    def __exit__(self, kind, value, traceback):
        self.seen.append(value)
        return True

    async def __aenter__(self):
        return self

    async def __aexit__(self, kind, value, traceback):
        return self.__exit__(kind, value, traceback)

class Pause:
    def __init__(self, value):
        self.value = value

    def __await__(self):
        got = yield self.value
        return got

def suspended(i):
    """Generators and coroutines, finished, abandoned half way and never started, holding
    cycles through their own frames."""
    seen = []

    def numbers(n):
        keep = [n, "text %d" % n]
        try:
            with Manager(seen) as manager:
                while True:
                    sent = yield keep[0] + len(keep)
                    keep.append((sent, manager))
                    if len(keep) > 4:
                        raise ValueError(keep)
        except GeneratorExit:
            seen.append(keep)
            raise

    def chain(n):
        yield from numbers(n)
        return n

    async def task(n):
        local = [Pause(n)]
        async with Manager(seen) as manager:
            local.append(await local[0])
            local.append(manager)
            await Pause(local)
            raise KeyError(local)
        return n

    half = chain(i)
    next(half)
    half.send(half)
    closed = chain(i)
    next(closed)
    closed.close()
    done = chain(i)
    total = sum(x for _, x in zip(range(9), done))
    coroutine = task(i)
    coroutine.send(None)
    coroutine.send(coroutine)
    try:
        coroutine.send(None)
    except StopIteration as stop:
        total += stop.value
    left = task(i)
    left.send(None)
    never = task(i)
    unused = (x + len(seen) for x in seen)
    seen.append((half, never, unused, left))
    wrapper = never.__await__()
    seen.append(wrapper)
    never.close()
    left.close()
    return total % 7

def churn(i):
    cycle = [i]
    cycle.append(cycle)
    knot = {"self": None, "name": "item %d" % i}
    knot["self"] = knot
    knot[i] = (cycle, knot)
    members = {(i, "a"), frozenset([i, i + 1]), "text" + str(i)}

    def recurse(n):
        return recurse(n - 1) if n else cycle

    setattr(recurse, "attribute_%d" % i, recurse)
    method = cycle.append
    cycle.append(method)
    lazy = [zip(cycle, members), enumerate(members), map(str, cycle), filter(None, members),
            reversed(cycle), iter(knot), knot.items(), knot.keys(), knot.values()]
    cycle.append(lazy)
    next(lazy[1])
    text = f"{i:08d}".upper().split("0")
    part = slice(i, None)
    numbers = range(i)
    total = sum([x * 2 for x in range(20)])
    ordered = sorted([str(x) for x in range(5)], key=lambda s: -int(s))
    try:
        try:
            raise ValueError(cycle, "round %d" % i)
        except ValueError as error:
            cycle.append(error)
            raise KeyError(error) from error
    except KeyError as other:
        cycle.append(other)
        other.seen = [other]
    finally:
        cycle.append(ArithmeticError)
    try:
        cycle[i + 100]
    except (IndexError, TypeError):
        pass
    made = classes(i) + suspended(i)
    return recurse(3)[0] + total + len(text) + len(ordered) + len(numbers[part]) + made

result = 0
for i in range(ROUNDS):
    result += churn(i)
print(result > 0)
i = None
churn = None
"#;

/// Runs a program and returns the machine, after a last collection.
fn run(source: &str, stress: bool) -> (Vm, String) {
    let module = tern_lang::parse(source, "gc.tern").expect("a valid program");
    let program = tern_lang::compile(&module).expect("it compiles");
    let output = SharedBuffer::default();
    let mut vm = Vm::new(Box::new(output.clone()));
    vm.set_gc_stress(stress);
    vm.run(&program, "gc.tern", source).expect("it runs");
    vm.collect_garbage();
    (vm, output.text())
}

fn churn(rounds: u32, stress: bool) -> (Vm, String) {
    run(&CHURN.replace("ROUNDS", &rounds.to_string()), stress)
}

#[test]
fn what_is_dropped_is_freed_cycles_included() {
    let (few, _) = churn(10, false);
    let (many, output) = churn(5_000, false);
    assert_eq!(output, "True\n");
    assert!(many.collections() > 1, "the loop collects while it runs");
    assert_eq!(
        few.live_objects(),
        many.live_objects(),
        "objects stay behind"
    );
}

#[test]
fn the_heap_does_not_grow_with_the_work_done() {
    let (short, _) = churn(20_000, false);
    let (long, _) = churn(80_000, false);
    assert!(
        long.heap_slots() < short.heap_slots() * 3 / 2,
        "{} slots after 20,000 rounds, {} after 80,000",
        short.heap_slots(),
        long.heap_slots()
    );
}

/// With stress, a collection runs after every allocation and a freed slot is never used again, so a
/// value that lost its root is caught when it is touched.
#[test]
fn a_collection_after_every_allocation_changes_nothing() {
    let (_, normal) = churn(150, false);
    let (stressed_vm, stressed) = churn(150, true);
    assert_eq!(normal, stressed);
    assert!(stressed_vm.collections() > 1_000);
}

/// Values that only native code holds while it calls back into Tern, or while it builds a result.
#[test]
fn values_held_by_native_code_survive_calls_into_tern() {
    let source = r#"
words = ["pear", "fig", "banana", "kiwi"]
print(sorted([w.upper() for w in words], key=lambda w: [w[::-1]]))
print(max(map(lambda w: [w + "!"], words), key=lambda w: (len(w[0]), w)))
print(dict(zip(map(lambda w: w + "?", words), filter(lambda w: [w], words))))
d = {w: [w] for w in words}
print(d.keys() & map(lambda w: w + "", words[:2]), sorted({w: (w,) for w in words}.items() ^ {"fig": ("fig",), "x": (1,)}.items()))
s = set()
s.update(map(lambda w: (w, w * 2), words))
s.symmetric_difference_update(map(lambda w: (w, w * 2), words[1:]))
print(s, d.keys().isdisjoint(map(lambda w: w * 3, words)))
print("{}-{!r}-{w[0]}".format([1], "a" * 3, w=[words]), sum(map(lambda w: [w], words), []))
first, *rest = map(lambda w: w.title(), words)
print(first, rest)
"#;
    let (_, normal) = run(source, false);
    let (_, stressed) = run(source, true);
    assert_eq!(normal, stressed);
    assert!(
        normal.ends_with("Pear ['Fig', 'Banana', 'Kiwi']\n"),
        "{normal}"
    );
}

/// Containers grow after they are allocated. That memory must count towards the next collection, or
/// a program that fills and drops big ones keeps all of them.
#[test]
fn filling_containers_brings_the_next_collection() {
    for fill in [
        "xs.append(j)",
        "xs += [j]",
        "xs.insert(0, j)",
        "d[j] = j",
        "s.add(j)",
    ] {
        let source = format!(
            "for i in range(150):\n    xs = []\n    d = {{}}\n    s = set()\n    for j in range(3000):\n        {fill}\nprint(i)\n"
        );
        let (vm, _) = run(&source, false);
        // 150 times 3000 entries are several megabytes, past the collector's threshold.
        assert!(vm.collections() > 1, "`{fill}` never brought a collection");
    }
}

/// A callback may exhaust the very iterator that is calling it. What that iterator is using must stay
/// alive, and it goes on as it does in CPython.
#[test]
fn an_iterator_exhausted_from_its_own_callback_keeps_what_it_uses() {
    // `{ITERATOR}` is built around `inner`, which drains it on its first call and then allocates.
    let template = r#"
state = [None, False]
def inner(x):
    if not state[1]:
        state[1] = True
        for _ in state[0]:
            pass
        junk = [str(i) + "!" for i in range(100)]
    return x

state[0] = {ITERATOR}
print(list(state[0]))
"#;
    let cases = [
        (
            "zip(map(inner, range(3)), 'abc', [1, 2, 3])",
            "[(0, 'c', 3)]\n",
        ),
        (
            "zip(map(inner, range(3)), map(str, range(10, 13)))",
            "[(0, '12')]\n",
        ),
        (
            "map(lambda a, b: (a, b), map(inner, range(3)), 'abc')",
            "[(0, 'c')]\n",
        ),
        ("map(inner, range(3))", "[0]\n"),
        ("filter(inner, range(1, 4))", "[1]\n"),
        ("filter(None, map(inner, range(1, 4)))", "[1]\n"),
        ("enumerate(map(inner, range(5)))", "[(4, 0)]\n"),
        (
            "enumerate(map(inner, map(str, range(5))), 7)",
            "[(11, '0')]\n",
        ),
    ];
    for (iterator, expected) in cases {
        let source = template.replace("{ITERATOR}", iterator);
        for stress in [false, true] {
            let (_, output) = run(&source, stress);
            assert_eq!(output, expected, "{iterator}, stress {stress}");
        }
    }
}

/// Loops of native functions run no instruction, but they must collect all the same.
#[test]
fn native_loops_free_what_they_are_done_with() {
    for program in [
        "all(map(str, range(1, N)))",
        "-1 in map(str, range(N))",
        "set(map(len, map(str, range(N))))",
        "max(map(str, range(N)))",
        "min(map(str, range(N)), key=len)",
        "sum(map(len, map(str, range(N))))",
        "sum(filter(str.isalpha, map(str, range(N))))",
        "list(filter(str.isalpha, map(str, range(N))))",
        "[].extend(filter(str.isalpha, map(str, range(N))))",
        "{1}.intersection(map(str, range(N)))",
        "{1}.isdisjoint(map(str, range(N)))",
        "{1}.difference_update(map(str, range(N)))",
        "dict.fromkeys(map(len, map(str, range(N))))",
        "{1: 2}.keys() & map(str, range(N))",
        "{1: 2}.keys().isdisjoint(map(str, range(N)))",
    ] {
        let source = program.replace('N', "300000") + "\n";
        let (vm, _) = run(&source, false);
        assert!(
            vm.heap_slots() < 150_000,
            "`{program}` took {} slots",
            vm.heap_slots()
        );
    }
}

/// What a loop keeps between two items does not grow with the number of items.
#[test]
fn native_loops_keep_a_constant_number_of_roots() {
    for program in [
        "sum(range(100000))",
        "sum(range(100000), 0.5)",
        "max(range(100000))",
        "min(range(100000), key=abs)",
        "{1: 2}.keys() & range(100000)",
        "{1: 2}.keys().isdisjoint(range(2, 100000))",
    ] {
        let (vm, _) = run(&format!("{program}\n"), false);
        assert!(
            vm.root_capacity() < 100,
            "`{program}` kept {} roots",
            vm.root_capacity()
        );
    }
    // Each partial total is garbage as soon as the next one exists.
    let (vm, output) = run("print(len(sum([[i] for i in range(3000)], [])))\n", false);
    assert_eq!(output, "3000\n");
    assert!(vm.heap_slots() < 4500, "{} slots", vm.heap_slots());
}

/// New values that only a native loop holds while it compares, prints or calls.
#[test]
fn values_of_native_loops_survive_the_collections_inside_them() {
    let source = r#"
def inner():
    return {1: {5: 0}.keys(), 2: {6: 0}.keys()}

print(inner().items() <= inner().items(), inner().items() == inner().items())
print({1: inner().items()}.items())
print([{5: 0}.keys()] in map(lambda x: [{x: 0}.keys()], [4, 5]))
print(sum([[1], [2], [3]], []), sum(map(lambda x: (x,), range(5)), ()))
print(max(map(lambda x: [x], range(5)), key=lambda v: [-v[0]]))
print(min(map(lambda x: str(x), range(5, 9))), sum(map(lambda x: x / 2, range(9)), 0.0))
print(inner().keys() & map(lambda x: x + 0, range(4)))
"#;
    let (_, normal) = run(source, false);
    let (_, stressed) = run(source, true);
    assert_eq!(normal, stressed);
}

/// Reading a string that was built by appending must not copy it: a copy for each of the
/// intermediate strings would add up to the square of the length, in time and in memory. (Reading used
/// to make such copies and count them, so that they brought collections.)
#[test]
fn reading_a_string_being_appended_to_copies_nothing() {
    let source = "s = ''\nkeep = []\nfor i in range(3000):\n    s += 'abcdefgh'\n    s.endswith('q')\n    s == 'q'\n    'q' in s\n    keep.append(s)\nprint(len(s), len(keep))\n";
    let (vm, output) = run(source, false);
    assert_eq!(output, "24000 3000\n");
    // Only the collection that `run` ends with: nothing came near the 4 MB that bring one, let alone
    // the 36 MB the copies would take.
    assert_eq!(vm.collections(), 1);
}

/// A set copied or built from another container gets its whole table at once, before any member is
/// put in it. That memory must count too.
#[test]
fn building_sets_from_sets_and_dicts_brings_collections() {
    for copy in [
        "set(d)",
        "s.copy()",
        "s | e",
        "e | s",
        "d.keys() | [1]",
        "s.union([1])",
    ] {
        let source = format!(
            "d = {{i: i for i in range(1000)}}\ns = set(d)\ne = {{1}}\nfor i in range(1000):\n    x = {copy}\nprint(len(x) > 999)\n"
        );
        let (vm, output) = run(&source, false);
        assert_eq!(output, "True\n", "{copy}");
        // 1000 tables of about 48 KB, and a collection comes every few megabytes.
        assert!(
            vm.collections() > 5,
            "`{copy}`: {} collections",
            vm.collections()
        );
    }
}

/// A comparison of views that answers `False` keeps nothing of what it looked at.
#[test]
fn comparing_views_keeps_no_roots() {
    for comparison in [
        "d.keys() == other.keys()",
        "d.keys() != other.keys()",
        "d.keys() == s",
        "d.items() <= other.items()",
        "d.keys() < s",
        "s >= d.keys()",
    ] {
        let source = format!(
            "d = {{i: i for i in range(100)}}\nother = {{i + 1: i for i in range(100)}}\ns = set(other)\nfor i in range(1000):\n    x = {comparison}\nprint(x)\n"
        );
        let (vm, _) = run(&source, false);
        assert!(
            vm.root_capacity() < 1000,
            "`{comparison}` kept {} roots",
            vm.root_capacity()
        );
    }
}

/// What a script printed, the report of its error included, without the addresses of objects:
/// those depend on when the collector ran.
fn outcome(path: &std::path::Path, stress: bool) -> Option<String> {
    let source = std::fs::read_to_string(path).expect("a readable script");
    let name = path.file_name()?.to_str()?;
    let module = tern_lang::parse(&source, name).ok()?;
    let program = tern_lang::compile(&module).ok()?;
    let output = SharedBuffer::default();
    let mut vm = Vm::new(Box::new(output.clone()));
    vm.set_gc_stress(stress);
    let failure = vm.run(&program, name, &source).err();
    let mut text = output.text();
    if let Some(e) = failure {
        text.push_str(&e.to_string());
    }
    let mut parts = text.split("0x");
    let mut plain = parts.next().unwrap_or_default().to_string();
    for part in parts {
        plain.push_str(part.trim_start_matches(|c: char| c.is_ascii_hexdigit()));
    }
    Some(plain)
}

#[test]
fn every_script_means_the_same_with_a_collection_after_every_allocation() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/lang");
    let mut scripts = Vec::new();
    for folder in ["compat", "traceback", "tern_only"] {
        for entry in std::fs::read_dir(format!("{root}/{folder}")).expect("the folder of scripts") {
            let path = entry.expect("an entry").path();
            if path.extension().is_some_and(|e| e == "tern") {
                scripts.push(path);
            }
        }
    }
    scripts.sort();
    assert!(scripts.len() > 400, "found only {} scripts", scripts.len());
    let all = move || {
        let differ: Vec<String> = scripts
            .iter()
            .filter(|path| outcome(path, false) != outcome(path, true))
            .map(|path| path.display().to_string())
            .collect();
        assert!(differ.is_empty(), "different under stress: {differ:#?}");
    };
    std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(all)
        .expect("a thread")
        .join()
        .expect("every script agrees");
}
