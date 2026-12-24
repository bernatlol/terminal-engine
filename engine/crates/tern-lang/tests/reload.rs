//! What a host needs to run an edited module again while the program goes on, used as an engine
//! would: from outside the crate, through the embedding interface.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use tern_lang::{
    Args, ClassSpec, Construct, ErrorClass, ExcKind, Fingerprints, HostValue, ModuleId, ModuleSpec,
    Native, Permission, PyError, Resume, SharedBuffer, Value, Vm, VmResult, fingerprints,
};

fn on_a_big_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(test)
        .expect("a thread")
        .join()
        .expect("the test passes")
}

/// A program that is running, and can be given a new source.
struct Program {
    vm: Vm,
    output: SharedBuffer,
    main: ModuleId,
    source: String,
}

impl Program {
    fn start(source: &str, stress: bool) -> Program {
        let output = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(output.clone()));
        vm.set_gc_stress(stress);
        let module = tern_lang::parse(source, "game.tern").expect("the script parses");
        let program = tern_lang::compile(&module).expect("the script compiles");
        let main = vm.load_module(&program, "__main__", "game.tern", source);
        vm.execute(main).unwrap_or_else(|e| panic!("{e}"));
        Program {
            vm,
            output,
            main,
            source: source.to_string(),
        }
    }

    /// Runs one entry in the module and gives what it printed.
    fn run(&mut self, source: &str) -> String {
        let before = self.output.text().len();
        let parsed = tern_lang::parse(source, "<stdin>").expect("it parses");
        let program = self
            .vm
            .compile_entry(self.main, &parsed)
            .expect("it compiles");
        self.vm
            .run_entry(self.main, &program, "<stdin>", source)
            .unwrap_or_else(|e| panic!("{source}{e}"));
        self.output.text()[before..].to_string()
    }

    /// Runs the module with its new source and keeps what was not edited.
    fn reload(&mut self, source: &str) -> Result<(), String> {
        let before = parsed_fingerprints(&self.source);
        let parsed = tern_lang::parse(source, "game.tern").expect("the new script parses");
        let after = fingerprints(&parsed);
        let program = self
            .vm
            .compile_body(self.main, &parsed)
            .expect("the new script compiles");
        let globals = self.vm.snapshot_globals(self.main);
        let random = self.vm.random_state().expect("random has a state");
        if let Err(error) = self.vm.run_body(self.main, &program, "game.tern", source) {
            self.vm.restore_globals(&globals);
            self.vm.set_random_state(&random).expect("it is put back");
            return Err(error.traceback);
        }
        self.vm.set_random_state(&random).expect("it is put back");

        let mut pairs = Vec::new();
        for (name, new) in self.vm.globals(self.main) {
            let Some(old) = self.vm.snapshot_value(&globals, &name) else {
                continue;
            };
            let same_source = before.names.get(&name) == after.names.get(&name);
            let (was, is) = (self.kind(&old), self.kind(&new));
            if was == Kind::Function && is == Kind::Function {
                if self.vm.replace_code(&old, &new) {
                    self.vm.restore_global(&globals, &name);
                    pairs.push((new, old));
                }
            } else if was == Kind::Class && is == Kind::Class {
                let qualname = self.vm.class_info(&old).expect("a class").qualname;
                let (keep, remove) = attributes_of(&before, &after, &qualname);
                let keep: Vec<&str> = keep.iter().map(String::as_str).collect();
                let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
                match self.vm.patch_class(&old, &new, &keep, &remove) {
                    Ok(patched) => {
                        self.vm.restore_global(&globals, &name);
                        pairs.extend(patched);
                    }
                    Err(error) => assert_eq!(error.type_name, "TypeError", "{error}"),
                }
            } else if same_source {
                self.vm.restore_global(&globals, &name);
            }
        }
        let removed: BTreeSet<&String> = before
            .names
            .keys()
            .filter(|name| !after.names.contains_key(*name))
            .collect();
        for name in removed {
            self.vm.delete_global(self.main, name);
        }
        self.vm
            .substitute(&pairs)
            .map_err(|error| error.traceback)?;
        self.source = source.to_string();
        Ok(())
    }

    fn kind(&mut self, value: &HostValue) -> Kind {
        if self.vm.class_info(value).is_some() {
            Kind::Class
        } else if matches!(value, HostValue::Object(_)) && self.vm.class_name(value) == "function" {
            Kind::Function
        } else {
            Kind::Data
        }
    }

    fn global(&mut self, name: &str) -> HostValue {
        self.vm
            .global(self.main, name)
            .unwrap_or_else(|| panic!("{name} is set"))
    }
}

/// What a class and the classes written in it keep and lose: the data attributes whose source is
/// the same, and those that are no longer written.
fn attributes_of(
    before: &Fingerprints,
    after: &Fingerprints,
    class: &str,
) -> (Vec<String>, Vec<String>) {
    let (mut keep, mut remove) = (Vec::new(), Vec::new());
    for (qualname, had) in &before.classes {
        let Some(inner) = qualname.strip_prefix(class) else {
            continue;
        };
        if !inner.is_empty() && !inner.starts_with('.') {
            continue;
        }
        let path = |attribute: &str| match inner.strip_prefix('.') {
            Some(inner) => format!("{inner}.{attribute}"),
            None => attribute.to_string(),
        };
        let has = after.classes.get(qualname);
        for (attribute, hash) in had {
            let full = format!("{qualname}.{attribute}");
            match has.and_then(|has| has.get(attribute)) {
                None => remove.push(path(attribute)),
                Some(now)
                    if now == hash
                        && !after.functions.contains_key(&full)
                        && !after.classes.contains_key(&full) =>
                {
                    keep.push(path(attribute));
                }
                Some(_) => {}
            }
        }
    }
    (keep, remove)
}

#[derive(Debug, PartialEq)]
enum Kind {
    Function,
    Class,
    Data,
}

fn parsed_fingerprints(source: &str) -> Fingerprints {
    fingerprints(&tern_lang::parse(source, "game.tern").expect("it parses"))
}

const GAME: &str = "\
import random

SPEED = 2
score = 0
NAMES = ['a', 'b']
gone = 1

def step():
    global score
    score += SPEED

def make_counter():
    count = 0
    def tick():
        nonlocal count
        count += 1
        return count
    return tick

tick = make_counter()

class Entity:
    kind = 'entity'
    def __init__(self, name):
        self.name = name
        self.x = 0
    def move(self):
        self.x += 1
    def describe(self):
        return f'{self.kind} {self.name} at {self.x}'

class Player(Entity):
    lives = 3
    def move(self):
        super().move()
    @property
    def label(self):
        return self.name
    @staticmethod
    def version():
        return 1
    @classmethod
    def make(cls):
        return cls('made')

player = Player('p')
everyone = [player, Entity('e')]
by_entity = {player: 'first'}
seen = {player}
handler = player.move
";

const EDITED: &str = "\
import random

SPEED = 5
score = 0
NAMES = ['a', 'b']
added = 'new'

def step():
    global score
    score += SPEED * 10

def make_counter():
    count = 0
    def tick():
        nonlocal count
        count += 1
        return count
    return tick

tick = make_counter()

class Entity:
    kind = 'thing'
    def __init__(self, name):
        self.name = name
        self.x = 0
    def move(self):
        self.x += 100
    def describe(self):
        return f'{self.kind} {self.name} is at {self.x}'

class Player(Entity):
    lives = 3
    def move(self):
        super().move()
        self.x += 1
    @property
    def label(self):
        return self.name.upper()
    @staticmethod
    def version():
        return 2
    @classmethod
    def make(cls):
        return cls('remade')

player = Player('p')
everyone = [player, Entity('e')]
by_entity = {player: 'first'}
seen = {player}
handler = player.move
";

#[test]
fn an_edited_module_runs_on_with_its_state() {
    for stress in [false, true] {
        on_a_big_stack(move || {
            let mut game = Program::start(GAME, stress);
            game.run("step()\nplayer.move()\nplayer.lives = 1\nPlayer.lives = 2\ntick()\n");
            let held = game.global("step");
            let player = game.global("player");
            game.reload(EDITED).unwrap_or_else(|e| panic!("{e}"));
            // Data that was not edited keeps its value, the edited one takes the new one.
            assert_eq!(
                game.run("print(SPEED, score, NAMES, added)\n"),
                "5 2 ['a', 'b'] new\n"
            );
            assert!(game.vm.global(game.main, "gone").is_none());
            // The function that the host holds is the same object, with the new code.
            game.vm
                .invoke(&held, &[], &[])
                .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(game.run("print(score)\n"), "52\n");
            // The counter goes on from where it was.
            assert_eq!(game.run("print(tick())\n"), "2\n");
            // The objects there were have the new methods, through `super()` too.
            assert_eq!(
                game.run("player.move()\nprint(player.describe(), player.label)\n"),
                "thing p is at 102 P\n"
            );
            assert_eq!(game.run("handler()\nprint(player.x)\n"), "203\n");
            assert_eq!(
                game.run(
                    "print(Player.lives, player.lives, Player.version(), Player.make().name)\n"
                ),
                "2 1 2 remade\n"
            );
            // Nothing points at the objects and classes of the second run.
            assert_eq!(
                game.run(
                    "print(type(player) is Player, isinstance(everyone[1], Entity), \
                     everyone[0] is player, by_entity[player], player in seen, \
                     type(Player.make()) is Player)\n"
                ),
                "True True True first True True\n"
            );
            let again = game.global("player");
            assert_eq!(game.vm.object_id(&again), game.vm.object_id(&player));
        });
    }
}

#[test]
fn a_body_that_fails_changes_nothing() {
    on_a_big_stack(|| {
        let mut game = Program::start("import random\nrandom.seed(3)\nx = 1\n", false);
        let expected = Program::start("import random\nrandom.seed(3)\nx = 1\n", false)
            .run("print(random.random())\n");
        let error = game
            .reload("import random\nrandom.seed(9)\nrandom.random()\nx = 2\ny = 3\n1 / 0\n")
            .expect_err("it fails");
        assert!(error.contains("ZeroDivisionError"), "{error}");
        assert_eq!(game.run("print(x)\n"), "1\n");
        assert!(game.vm.global(game.main, "y").is_none());
        assert_eq!(game.run("print(random.random())\n"), expected);
    });
}

#[test]
fn a_new_body_has_to_be_compiled_for_the_names_there_are() {
    on_a_big_stack(|| {
        let mut game = Program::start("x = 1\n", false);
        let parsed = tern_lang::parse("y = x + 1\n", "game.tern").expect("it parses");
        let program = game
            .vm
            .compile_body(game.main, &parsed)
            .expect("it compiles");
        game.vm.set_global(game.main, "z", &HostValue::Int(1));
        let error = game
            .vm
            .run_body(game.main, &program, "game.tern", "y = x + 1\n")
            .expect_err("the names changed");
        assert_eq!(error.type_name, "RuntimeError", "{error}");
        assert!(game.vm.global(game.main, "y").is_none());
    });
}

#[test]
fn replace_code_keeps_the_variables_that_a_function_closed_over() {
    on_a_big_stack(|| {
        let mut game = Program::start(
            "def outer(step):\n    total = 0\n    def add():\n        nonlocal total\n        \
             total += step\n        return total\n    return add\n\
             add = outer(1)\nbefore = add()\n",
            true,
        );
        let add = game.global("add");
        game.run(
            "def outer(step):\n    total = 500\n    def add():\n        nonlocal total\n        \
             total += step * 10\n        return total\n    return add\n\
             fresh = outer(1)\n\
             def outer(step):\n    other = 0\n    def add():\n        return other\n    \
             return add\nunrelated = outer(1)\n",
        );
        let fresh = game.global("fresh");
        let unrelated = game.global("unrelated");
        assert!(game.vm.replace_code(&add, &fresh));
        assert_eq!(game.run("print(add())\n"), "11\n");
        // A variable that the old function did not have: nothing changes.
        assert!(!game.vm.replace_code(&add, &unrelated));
        assert_eq!(game.run("print(add())\n"), "21\n");
        assert!(!game.vm.replace_code(&add, &HostValue::Int(1)));
        let info = game.vm.function_info(&add).expect("a function");
        assert_eq!(info.qualname, "outer.<locals>.add");
        let mut free = info.free.clone();
        free.sort();
        assert_eq!(free, ["step", "total"]);
        assert!(!info.is_async);
    });
}

#[test]
fn a_suspended_coroutine_finishes_with_its_own_code() {
    on_a_big_stack(|| {
        let mut game = Program::start(
            "class Wait:\n    def __await__(self):\n        yield 1\n\
             async def task():\n    await Wait()\n    return 'old'\nrunning = task()\n",
            false,
        );
        let running = game.global("running");
        assert!(matches!(
            game.vm.resume(&running, &HostValue::None),
            Ok(Resume::Yielded(_))
        ));
        let task = game.vm.function_of(&running).expect("its function");
        assert_eq!(
            game.vm.function_info(&task).expect("a function").name,
            "task"
        );
        game.run("async def other():\n    await Wait()\n    return 'new'\n");
        let other = game.global("other");
        assert!(game.vm.replace_code(&task, &other));
        let Ok(Resume::Returned(HostValue::Str(end))) = game.vm.resume(&running, &HostValue::None)
        else {
            panic!("it returns");
        };
        assert_eq!(end, "old");
        game.run("again = task()\n");
        let again = game.global("again");
        game.vm.resume(&again, &HostValue::None).expect("it yields");
        let Ok(Resume::Returned(HostValue::Str(end))) = game.vm.resume(&again, &HostValue::None)
        else {
            panic!("it returns");
        };
        assert_eq!(end, "new");
    });
}

#[test]
fn patched_dataclasses_enums_and_nested_classes_keep_their_objects() {
    let first = "\
import dataclasses, enum

class Color(enum.Enum):
    RED = 1
    GREEN = 2

@dataclasses.dataclass
class Item:
    name: str
    size: int = 1

class Box:
    class Lid:
        opened = 0
        def state(self):
            return 'shut'
    lid = Lid()

item = Item('key')
state = Color.RED
box = Box()
lid = box.lid
";
    let second = "\
import dataclasses, enum

class Color(enum.Enum):
    RED = 10
    GREEN = 2
    BLUE = 3

@dataclasses.dataclass
class Item:
    name: str
    size: int = 1
    weight: float = 0.5

class Box:
    class Lid:
        opened = 0
        def state(self):
            return 'open'
    lid = Lid()

item = Item('key')
state = Color.RED
box = Box()
lid = box.lid
";
    for stress in [false, true] {
        on_a_big_stack(move || {
            let mut game = Program::start(first, stress);
            game.run("Box.Lid.opened = 3\n");
            game.reload(second).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(
                game.run(
                    "print(state is Color.RED, state.value, state == Color(10), len(Color), \
                     Color['BLUE'], type(state) is Color)\n"
                ),
                "True 10 True 3 Color.BLUE True\n"
            );
            assert_eq!(
                game.run("print(Item('a'), Item('b', weight=2.0).weight, type(item) is Item)\n"),
                "Item(name='a', size=1, weight=0.5) 2.0 True\n"
            );
            assert_eq!(
                game.run(
                    "print(lid.state(), Box.Lid().state(), type(lid) is Box.Lid, lid.opened)\n"
                ),
                "open open True 3\n"
            );
        });
    }
}

#[test]
fn patch_class_keeps_and_removes_what_it_is_told() {
    on_a_big_stack(|| {
        let mut game = Program::start(
            "class A:\n    count = 0\n    speed = 1\n    old = 1\n    def f(self):\n        \
             return 1\na = A()\nA.count = 7\nA.runtime = 'kept'\n",
            false,
        );
        let a = game.global("A");
        game.run(
            "class A:\n    count = 0\n    speed = 2\n    def g(self):\n        return 2\nB = A\n",
        );
        // `run` binds `A` anew: the old class is put back as the host would.
        let new = game.global("B");
        game.vm.set_global(game.main, "A", &a);
        let changes = game.vm.class_changes();
        let pairs = game
            .vm
            .patch_class(&a, &new, &["count"], &["old", "f"])
            .expect("they are compatible");
        assert!(game.vm.class_changes() > changes);
        game.vm.substitute(&pairs).expect("they are substituted");
        assert_eq!(
            game.run(
                "print(A.count, A.speed, A.runtime, hasattr(A, 'old'), hasattr(a, 'f'), a.g(), \
                 B is A)\n"
            ),
            "7 2 kept False False 2 True\n"
        );
        let names: Vec<String> = game
            .vm
            .class_attributes(&a)
            .expect("a class")
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert!(names.contains(&"g".to_string()), "{names:?}");

        game.run("class Base:\n    pass\nclass C(Base):\n    pass\n");
        let other = game.global("C");
        let error = game
            .vm
            .patch_class(&a, &other, &[], &[])
            .expect_err("another base");
        assert!(error.message.contains("base class changed"), "{error}");
        let error = game
            .vm
            .patch_class(&a, &HostValue::Int(1), &[], &[])
            .expect_err("not a class");
        assert_eq!(error.type_name, "TypeError");
        let info = game.vm.class_info(&other).expect("a class");
        assert_eq!(
            (info.name.as_str(), info.module.as_str()),
            ("C", "__main__")
        );
        let base = info.base.expect("a base");
        assert_eq!(game.vm.class_info(&base).expect("a class").name, "Base");
    });
}

#[test]
fn substitute_reaches_every_reference() {
    let setup = "\
class Thing:
    def __init__(self, name):
        self.name = name
    def who(self):
        return self.name

old, new = Thing('old'), Thing('new')

def holder():
    kept = new
    def get(x=new, *, y=new):
        return [kept, x, y]
    return get

class Holder:
    shared = new

items = [new, (new, 1), {new: new}, {new, 1}, frozenset([frozenset([new])])]
table = {(new, 2): 'pair', frozenset([new]): 'set', new.who: 'method'}
both = {old: 'old', new: 'new'}
get = holder()
it = iter([new, new])
def gen():
    mine = new
    yield 1
    yield mine
g = gen()
next(g)
error = ValueError(new)
";
    for stress in [false, true] {
        on_a_big_stack(move || {
            let mut game = Program::start(setup, stress);
            let (old, new) = (game.global("old"), game.global("new"));
            let held = game.vm.new_list(std::slice::from_ref(&new));
            game.vm
                .substitute(&[(new.clone(), old.clone())])
                .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(game.vm.object_id(&new), game.vm.object_id(&old));
            game.vm.set_global(game.main, "held", &held);
            assert_eq!(
                game.run(
                    "print(new is old, held[0] is old, items[0] is old, items[1][0] is old, \
                     items[2][old] is old, old in items[3], frozenset([old]) in items[4])\n\
                     print(table[(old, 2)], table[frozenset([old])], table[old.who])\n\
                     print(len(both), both[old], Holder.shared is old, error.args[0] is old)\n\
                     print(all(v is old for v in get()), next(it) is old, next(g) is old)\n"
                ),
                "True True True True True True True\npair set method\n1 new True True\n\
                 True True True\n"
            );
        });
    }
}

#[test]
fn substitute_checks_the_kinds() {
    on_a_big_stack(|| {
        let mut game = Program::start(
            "class A:\n    pass\nclass E(Exception):\n    pass\nitems = []\na = A()\n",
            false,
        );
        let (a, items) = (game.global("a"), game.global("items"));
        let (class, exception) = (game.global("A"), game.global("E"));
        for pair in [
            (a.clone(), items.clone()),
            (class.clone(), a.clone()),
            (class, exception),
            (a.clone(), HostValue::Int(1)),
        ] {
            let error = game.vm.substitute(&[pair]).expect_err("they do not fit");
            assert_eq!(error.type_name, "TypeError", "{error}");
        }
        game.vm
            .substitute(&[(a.clone(), a), (HostValue::Int(1), HostValue::Int(1))])
            .expect("nothing to do");
    });
}

#[test]
fn fingerprints_change_only_with_the_code() {
    let before = parsed_fingerprints(GAME);
    let spaced = GAME.replace("SPEED = 2\n", "# how fast\nSPEED  =  2\n\n\n");
    assert_eq!(parsed_fingerprints(&spaced), before);
    let after = parsed_fingerprints(EDITED);
    let changed: Vec<&str> = after
        .names
        .iter()
        .filter(|&(name, hash)| before.names.get(name).is_some_and(|old| old != hash))
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(changed, ["Entity", "Player", "SPEED", "step"]);
    assert!(before.names.contains_key("gone") && !after.names.contains_key("gone"));
    let function = |of: &Fingerprints, name: &str| of.functions[name];
    for (name, edited) in [
        ("step", true),
        ("make_counter", false),
        ("make_counter.<locals>.tick", false),
        ("Entity.__init__", false),
        ("Entity.move", true),
        ("Player.label", true),
    ] {
        assert_eq!(
            function(&before, name) != function(&after, name),
            edited,
            "{name}"
        );
    }
    assert_eq!(
        before.classes["Player"]["lives"],
        after.classes["Player"]["lives"]
    );
    assert_ne!(
        before.classes["Entity"]["kind"],
        after.classes["Entity"]["kind"]
    );

    // What is under a condition changes with it, and attributes set at the top are apart.
    let first = parsed_fingerprints("if DEBUG:\n    n = 1\nhud.x = 1\nhud.y = 2\nt['a'] = 1\n");
    let second =
        parsed_fingerprints("if not DEBUG:\n    n = 1\nhud.x = 5\nhud.y = 2\nt['a'] = 2\n");
    assert_ne!(first.names["n"], second.names["n"]);
    assert_ne!(first.names["t"], second.names["t"]);
    let key = |a: &str| ("hud".to_string(), a.to_string());
    assert_eq!(
        second.edited_assignments(&first).collect::<Vec<_>>(),
        [("hud", "x")]
    );
    assert_ne!(first.assignments[&key("x")], second.assignments[&key("x")]);
    assert_eq!(first.assignments[&key("y")], second.assignments[&key("y")]);
    assert!(!first.names.contains_key("hud"));
}

#[test]
fn the_modules_of_the_program_can_be_run_again() {
    on_a_big_stack(|| {
        let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("reload_modules");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(
            folder.join("level.tern"),
            "SIZE = 1\ndef size():\n    return SIZE\n",
        )
        .expect("a file");
        let source = "import dataclasses\nimport level\nfrom level import size\n";
        let output = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(output.clone()));
        vm.set_import_roots(Some(&folder), None);
        let module = tern_lang::parse(source, "main.tern").expect("it parses");
        let program = tern_lang::compile(&module).expect("it compiles");
        let main = vm.load_module(&program, "__main__", "main.tern", source);
        vm.execute(main).expect("it runs");
        let modules = vm.script_modules();
        let names: Vec<&str> = modules.iter().map(|(_, name, _)| name.as_str()).collect();
        assert_eq!(names, ["__main__", "level"]);
        let (level, _, file) = &modules[1];
        assert!(file.ends_with("level.tern"), "{file}");
        let old = vm.global(*level, "size").expect("size");
        let edited = "SIZE = 2\ndef size():\n    return SIZE * 10\n";
        let parsed = tern_lang::parse(edited, file).expect("it parses");
        let program = vm.compile_body(*level, &parsed).expect("it compiles");
        vm.run_body(*level, &program, file, edited)
            .expect("it runs");
        let new = vm.global(*level, "size").expect("size");
        assert!(vm.replace_code(&old, &new));
        // What `from level import size` bound runs the new code too.
        let size = vm.global(main, "size").expect("size");
        assert!(matches!(vm.invoke(&size, &[], &[]), Ok(HostValue::Int(20))));
    });
}

fn stop(_vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Err(PyError::interrupt(7))
}

static STOP: Native = Native {
    name: "stop",
    func: stop,
};

#[test]
fn a_native_function_ends_a_new_body_where_it_is() {
    on_a_big_stack(|| {
        let mut game = Program::start("x = 1\n", false);
        let stop = game.vm.to_host(Value::Native(&STOP));
        game.vm.set_global(game.main, "stop", &stop);
        let source = "x = 2\ntry:\n    stop()\nfinally:\n    x = 3\nx = 4\n";
        let parsed = tern_lang::parse(source, "game.tern").expect("it parses");
        let program = game
            .vm
            .compile_body(game.main, &parsed)
            .expect("it compiles");
        let error = game
            .vm
            .run_body(game.main, &program, "game.tern", source)
            .expect_err("it is stopped");
        assert_eq!(error.class, ErrorClass::Interrupted(7));
        assert_eq!(game.run("print(x)\n"), "2\n");
    });
}

#[test]
fn discarded_writes_change_no_file() {
    on_a_big_stack(|| {
        let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("reload_discard");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("sub")).expect("a folder");
        std::fs::write(folder.join("save.txt"), "kept").expect("a file");
        let discard = Rc::new(Cell::new(true));
        let mut game = Program::start("import os\n", false);
        let answer = discard.clone();
        game.vm
            .set_file_hook(Box::new(move |_, _| match answer.get() {
                true => Permission::Discard,
                false => Permission::Allowed,
            }));
        let root = folder.display().to_string().replace('\\', "/");
        let output = game.run(&format!(
            "root = '{root}/'\n\
             for mode in ['w', 'a', 'r+', 'a+', 'w+']:\n    \
                 with open(root + 'save.txt', mode) as f:\n        _ = f.write('gone')\n\
             with open(root + 'new.txt', 'x') as f:\n    _ = f.write('gone')\n\
             os.remove(root + 'save.txt')\nos.rename(root + 'save.txt', root + 'moved.txt')\n\
             os.mkdir(root + 'made')\nos.makedirs(root + 'a/b')\nos.rmdir(root + 'sub')\n\
             print(open(root + 'save.txt').read(), os.path.exists(root + 'new.txt'))\n\
             for path, mode in [('save.txt', 'x'), ('no/file', 'w'), ('no', 'r+')]:\n    \
                 try:\n        open(root + path, mode)\n    \
                 except OSError as e:\n        print(type(e).__name__)\n"
        ));
        assert_eq!(
            output,
            "kept False\nFileExistsError\nFileNotFoundError\nFileNotFoundError\n"
        );
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .expect("the folder")
            .map(|entry| entry.expect("an entry").file_name().display().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["save.txt", "sub"]);
        discard.set(false);
        game.run("with open(root + 'save.txt', 'w') as f:\n    _ = f.write('written')\n");
        assert_eq!(
            std::fs::read_to_string(folder.join("save.txt")).expect("the file"),
            "written"
        );
    });
}

static NODE: ClassSpec = ClassSpec {
    subclassable: true,
    dictionary: true,
    construct: Construct::Plain,
    ..ClassSpec::new("Node")
};

static ENGINE: ModuleSpec = ModuleSpec {
    name: "engine",
    functions: &[],
    computed: &[],
};

#[test]
fn the_host_hears_of_attributes_of_its_objects_and_of_classes() {
    on_a_big_stack(|| {
        let output = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(output.clone()));
        let engine = vm.register_module(&ENGINE);
        let node = vm.register_class(&NODE, "engine", None);
        vm.define_attribute(&engine, "Node", &node);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let log = heard.clone();
        vm.set_attribute_hook(Rc::new(move |vm, object, name| {
            let object = vm.to_host(object);
            let of = vm.class_name(&object);
            let has = vm.overrides(&object, name);
            log.borrow_mut().push(format!("{of}.{name} {has}"));
        }));
        vm.set_gc_stress(true);
        let source = "\
import engine
class Player(engine.Node):
    def __setattr__(self, name, value):
        object.__setattr__(self, name, value)
class Plain:
    pass
p, q = Player(), Plain()
q.update = 1
for i in range(2):
    p.update = lambda: 1
setattr(p, 'draw', 2)
del p.draw
Player.ready = lambda self: 0
del Player.ready
";
        let module = tern_lang::parse(source, "game.tern").expect("it parses");
        let program = tern_lang::compile(&module).expect("it compiles");
        let main = vm.load_module(&program, "__main__", "game.tern", source);
        let changes = vm.class_changes();
        vm.execute(main).unwrap_or_else(|e| panic!("{e}"));
        assert!(vm.class_changes() >= changes + 2);
        assert_eq!(
            *heard.borrow(),
            [
                "Player.update true",
                "Player.update true",
                "Player.draw true",
                "Player.draw false",
                "type.ready false",
                "type.ready false",
            ]
        );
    });
}

#[test]
fn what_a_binding_needs_from_the_machine() {
    on_a_big_stack(|| {
        let mut game = Program::start(
            "table = {}\nitems = [1, 2]\ndef f():\n    pass\n\
             async def task():\n    try:\n        await Wait()\n    except ValueError as e:\n        \
             return f'caught {e}'\n\
             class Wait:\n    def __await__(self):\n        yield\nrunning = task()\n",
            true,
        );
        let (table, items) = (game.global("table"), game.global("items"));
        let f = game.global("f");
        assert!(game.vm.is_callable_value(&f));
        assert!(!game.vm.is_callable_value(&items));
        let key = HostValue::Str("k".to_string());
        game.vm.write_item(&table, &key, &items).expect("it is set");
        let second = game
            .vm
            .read_item(&items, &HostValue::Int(1))
            .expect("an item");
        assert!(matches!(second, HostValue::Int(2)));
        assert_eq!(game.run("print(table)\n"), "{'k': [1, 2]}\n");
        assert_eq!(game.vm.hash(&HostValue::Int(5)).expect("a hash"), 5);
        let error = game.vm.hash(&items).expect_err("no hash");
        assert_eq!(error.message, "unhashable type: 'list'");

        let len = game.vm.builtin("len").expect("len");
        assert!(matches!(
            game.vm.invoke(&len, std::slice::from_ref(&items), &[]),
            Ok(HostValue::Int(2))
        ));
        assert!(game.vm.builtin("no_such_name").is_none());
        let object = game.vm.builtin("object").expect("object");
        assert!(game.vm.get_attr(&object, "__setattr__").is_ok());

        assert!(game.vm.object_id(&items).is_some());
        assert!(game.vm.object_id(&key).is_none());
        let id = game.vm.object_id(&items).expect("an id");
        assert_eq!(game.run("print(id(items))\n"), format!("{id}\n"));

        let running = game.global("running");
        game.vm
            .resume(&running, &HostValue::None)
            .expect("it waits");
        let failed = game.vm.new_error(ExcKind::ValueError, "no answer");
        assert_eq!(failed.type_name, "ValueError");
        assert_eq!(failed.traceback.trim_end(), "ValueError: no answer");
        let Ok(Resume::Returned(HostValue::Str(end))) = game.vm.throw(&running, &failed) else {
            panic!("it catches the error");
        };
        assert_eq!(end, "caught no answer");
    });
}

#[test]
fn the_state_of_random_can_be_put_back() {
    on_a_big_stack(|| {
        let mut game = Program::start("x = 1\n", true);
        game.vm.set_random_seed(5);
        let state = game.vm.random_state().expect("a state");
        let first = game.run("import random\nprint(random.random(), random.gauss())\n");
        game.vm.set_random_state(&state).expect("it is put back");
        assert_eq!(game.run("print(random.random(), random.gauss())\n"), first);
        let middle = game.vm.random_state().expect("a state");
        let next = game.run("print(random.randint(0, 10**9))\n");
        game.vm.set_random_state(&middle).expect("it is put back");
        assert_eq!(game.run("print(random.randint(0, 10**9))\n"), next);
    });
}

#[test]
fn substitute_builds_again_what_is_keyed_by_what_it_replaces() {
    on_a_big_stack(|| {
        let mut game = Program::start(
            "class Key:\n    def __init__(self, of):\n        self.of = of\n    \
             def __hash__(self):\n        [[i] for i in range(20)]\n        \
             return id(self.of)\n    def __eq__(self, other):\n        \
             return self.of is other.of\n\
             class Box:\n    pass\n\
             old, new = Box(), Box()\nold.table = {}\nnew.table = {(Key(1), new): 'inside'}\n\
             outer = {Key(new): 'custom', (new, 1): 'tuple'}\nmembers = {Key(new), new}\n",
            true,
        );
        let (old, new) = (game.global("old"), game.global("new"));
        game.vm
            .substitute(&[(new, old)])
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            game.run(
                "print(outer[Key(old)], outer[(old, 1)], Key(old) in members, old in members, \
                 len(members))\n"
            ),
            "custom tuple True True 2\n"
        );
    });
}

#[test]
fn a_decorator_that_is_taken_away_takes_its_methods() {
    on_a_big_stack(|| {
        let mut game = Program::start(
            "import dataclasses\n\n@dataclasses.dataclass(frozen=True)\nclass P:\n    \
             x: int = 1\np = P()\nnotes = P.__annotations__\n",
            false,
        );
        game.reload(
            "import dataclasses\n\nclass P:\n    y: str = 'a'\n    def __init__(self):\n        \
             self.z = 2\np = P()\nnotes = P.__annotations__\n",
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            game.run(
                "p.x = 5\nprint(p.x, P().z, P.__annotations__, hasattr(P, '__dataclass_fields__'), \
                 p == P(), type(p) is P)\n"
            ),
            "5 2 {'y': <class 'str'>} False False True\n"
        );
    });
}

#[test]
fn code_with_a_new_variable_shares_the_old_ones() {
    for stress in [false, true] {
        on_a_big_stack(move || {
            let mut game = Program::start(
                "def main():\n    count = 0\n    def step():\n        nonlocal count\n        \
                 count += 1\n        return count\n    return step\nstep = main()\n",
                stress,
            );
            game.run("step()\nstep()\n");
            let old = game.global("step");
            let before = game.vm.object_ids();
            let edited = "def main():\n    count = 0\n    by = 10\n    def read():\n        \
                          return count\n    def step():\n        nonlocal count\n        \
                          count += by\n        return (count, read())\n    return step\n\
                          step = main()\n";
            let parsed = tern_lang::parse(edited, "game.tern").expect("it parses");
            let program = game
                .vm
                .compile_body(game.main, &parsed)
                .expect("it compiles");
            game.vm
                .run_body(game.main, &program, "game.tern", edited)
                .unwrap_or_else(|e| panic!("{e}"));
            let new = game.global("step");
            let id = game.vm.object_id(&new).expect("an object");
            assert!(
                !before.contains(&id),
                "a new function is not one of those there were"
            );
            let was = game.vm.closure_cells(&old);
            let is = game.vm.closure_cells(&new);
            // The new code uses `by` and `read`, which the old did not.
            assert!(!game.vm.replace_code(&old, &new));
            assert!(game.vm.adopt_code(&old, &new));
            let mut pairs = vec![(new, old.clone())];
            for (name, cell, _) in is {
                if let Some((_, kept, _)) = was.iter().find(|(n, ..)| *n == name) {
                    pairs.push((cell, kept.clone()));
                }
            }
            game.vm.substitute(&pairs).unwrap_or_else(|e| panic!("{e}"));
            // `read`, a new function that was not merged with any, sees the variable that went on.
            assert_eq!(game.run("print(step())\n"), "(12, 12)\n");
        });
    }
}
