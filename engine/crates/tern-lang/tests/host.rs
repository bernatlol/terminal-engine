//! What a program that embeds Tern sets for the scripts it runs: its own modules, the folder they
//! import from, what they may open, their arguments and streams, and when they have to stop.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use tern_lang::{
    Access, Args, ErrorClass, HostValue, ModuleId, ModuleSpec, Native, SharedBuffer, Value, Vm,
    VmResult,
};

fn on_a_big_stack<R: Send + 'static>(test: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(test)
        .expect("a thread")
        .join()
        .expect("the test passes")
}

fn machine() -> (Vm, SharedBuffer) {
    let output = SharedBuffer::default();
    (Vm::new(Box::new(output.clone())), output)
}

fn load(vm: &mut Vm, source: &str) -> ModuleId {
    let module = tern_lang::parse(source, "game.tern").expect("the script parses");
    let program = tern_lang::compile(&module).expect("the script compiles");
    vm.load_module(&program, "__main__", "game.tern", source)
}

/// Runs a script and gives the last line of its error.
fn run(vm: &mut Vm, source: &str) -> Result<(), String> {
    let module = load(vm, source);
    vm.execute(module)
        .map_err(|e| e.traceback.lines().last().unwrap_or_default().to_string())
}

/// A folder of files for one test, which starts empty.
fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    for (file, text) in files {
        let path = folder.join(file);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, text).expect("a file");
    }
    folder
}

// ----- Native modules -----

fn twice(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("twice", 0, &["n"], 1, &[])?;
    let value = vm.to_host(values[0]);
    let HostValue::Int(n) = value else {
        return Ok(Value::None);
    };
    Ok(Value::Int(n * 2))
}

fn frames(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let count = vm.host::<Cell<i64>>().expect("the host");
    count.set(count.get() + 1);
    Ok(Value::Int(count.get()))
}

static ENGINE: ModuleSpec = ModuleSpec {
    name: "engine",
    functions: &[Native {
        name: "twice",
        func: twice,
    }],
    computed: &[Native {
        name: "frame",
        func: frames,
    }],
};

static ENGINE_UI: ModuleSpec = ModuleSpec {
    name: "engine.ui",
    functions: &[Native {
        name: "twice",
        func: twice,
    }],
    computed: &[],
};

#[test]
fn scripts_import_the_modules_of_the_host_and_their_submodules() {
    on_a_big_stack(|| {
        let (mut vm, output) = machine();
        vm.set_host(Rc::new(Cell::new(0i64)));
        let engine = vm.register_module(&ENGINE);
        let ui = vm.register_module(&ENGINE_UI);
        vm.define_attribute(&engine, "ui", &ui);
        vm.define_attribute(&engine, "WIDTH", &HostValue::Int(80));
        run(
            &mut vm,
            "import engine\n\
             from engine import twice, WIDTH, ui\n\
             import engine.ui\n\
             from engine.ui import twice as again\n\
             import sys\n\
             print(twice(WIDTH), engine.frame, engine.frame, ui is engine.ui, again(1))\n\
             print(engine, sys.modules['engine'] is engine, sys.modules['engine.ui'] is ui)\n\
             try:\n    engine.frame = 1\nexcept AttributeError as e:\n    print(e)\n\
             try:\n    import engine.sound\nexcept ImportError as e:\n    print(e)\n",
        )
        .expect("it runs");
        assert_eq!(
            output.text(),
            "160 1 2 True 2\n\
             <module 'engine' (built-in)> True True\n\
             attribute 'frame' of module 'engine' is read-only\n\
             No module named 'engine.sound'\n"
        );
    });
}

// ----- Files of the program -----

#[test]
fn imports_are_looked_for_in_the_folders_that_were_set() {
    on_a_big_stack(|| {
        let project = folder(
            "host_project",
            &[
                ("scripts/helper.tern", "from shared import NAME\n"),
                ("shared.tern", "NAME = 'shared'\n"),
                ("packages/pkg/__init__.tern", "from .part import VALUE\n"),
                ("packages/pkg/part.tern", "VALUE = 7\n"),
                ("packages/shared.tern", "NAME = 'not this one'\n"),
            ],
        );
        let source = "import helper, pkg\nprint(helper.NAME, pkg.VALUE, pkg.part.__name__)\n";

        // Without folders there are only the standard library and the modules of the host.
        let (mut vm, _) = machine();
        assert_eq!(
            run(&mut vm, source),
            Err("ModuleNotFoundError: No module named 'helper'".to_string())
        );
        run(&mut vm, "import math\n").expect("the standard library is there");

        let (mut vm, output) = machine();
        vm.set_import_roots(Some(&project.join("scripts")), Some(&project));
        run(&mut vm, source).expect("it runs");
        assert_eq!(output.text(), "shared 7 pkg.part\n");
    });
}

#[test]
fn a_file_that_does_not_compile_raises_a_syntax_error() {
    on_a_big_stack(|| {
        let project = folder(
            "host_syntax",
            &[("broken.tern", "x = 1\ny = (\n"), ("later.tern", "1 +\n")],
        );
        let (mut vm, output) = machine();
        vm.set_import_roots(Some(&project), None);
        let error = run(&mut vm, "import broken\n").expect_err("it cannot be imported");
        assert_eq!(error, "SyntaxError: '(' was never closed");
        run(
            &mut vm,
            "import sys\n\
             try:\n    import later\nexcept SyntaxError as e:\n    print('caught')\n\
             print('later' in sys.modules)\n",
        )
        .expect("it is an exception like any other");
        assert_eq!(output.text(), "caught\nFalse\n");
    });
}

#[test]
fn errors_show_the_lines_of_the_program_and_none_of_the_standard_library() {
    on_a_big_stack(|| {
        let (mut vm, _) = machine();
        let module = load(
            &mut vm,
            "import functools, heapq, random\n\
             def add(a, b):\n    return a + b\n\
             functools.reduce(add, [1, 'a'])\n",
        );
        let error = vm.execute(module).expect_err("it fails");
        let lines: Vec<u32> = error.frames.iter().map(|f| f.line).collect();
        assert_eq!(lines, [4, 3], "{}", error.traceback);
        assert!(
            error.frames.iter().all(|f| f.file == "game.tern"),
            "{}",
            error.traceback
        );
    });
}

// ----- Permissions -----

#[test]
fn the_permission_hook_decides_what_scripts_may_touch() {
    on_a_big_stack(|| {
        let project = folder("host_files", &[("open.txt", "yes"), ("secret.txt", "no")]);
        let (mut vm, output) = machine();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        vm.set_permission_hook(Box::new(move |path, access| {
            log.borrow_mut().push(access);
            !path.to_string_lossy().contains("secret") && access == Access::Read
        }));
        let at = |name: &str| format!("{:?}", project.join(name).display().to_string());
        let source = format!(
            "import os\n\
             print(open({open}).read())\n\
             for path, mode in [({secret}, 'r'), ({open}, 'w'), ({open}, 'a')]:\n\
             \x20   try:\n        open(path, mode)\n\
             \x20   except PermissionError as e:\n        print('refused', e.errno)\n\
             print(os.path.exists({open}), os.path.exists({secret}), os.path.isfile({secret}))\n\
             for action in [lambda: os.listdir({all}), lambda: os.remove({open}),\n\
             \x20              lambda: os.makedirs({new}), lambda: os.rename({open}, {new}),\n\
             \x20              lambda: os.path.getsize({secret})]:\n\
             \x20   try:\n        action()\n\
             \x20   except PermissionError:\n        print('refused')\n",
            open = at("open.txt"),
            secret = at("secret.txt"),
            all = at(""),
            new = at("new"),
        );
        run(&mut vm, &source).expect("it runs");
        assert_eq!(
            output.text(),
            "yes\nrefused 13\nrefused 13\nrefused 13\nTrue False False\n\
             refused\nrefused\nrefused\nrefused\nrefused\n"
        );
        assert!(project.join("open.txt").exists());
        assert!(!project.join("new").exists());
        assert!(asked.borrow().contains(&Access::Delete));
    });
}

// ----- Arguments, randomness and streams -----

#[test]
fn the_host_sets_the_arguments_and_the_seed() {
    on_a_big_stack(|| {
        let numbers = |seed| {
            let (mut vm, output) = machine();
            vm.set_argv(vec!["game".into(), "--level=3".into()]);
            vm.set_random_seed(seed);
            run(
                &mut vm,
                "import sys, random\n\
                 print(sys.argv, random.randrange(10**9), random.Random().randrange(10**9))\n",
            )
            .expect("it runs");
            output.text()
        };
        let first = numbers(7);
        assert!(first.starts_with("['game', '--level=3'] "), "{first}");
        assert_eq!(numbers(7), first);
        assert_ne!(numbers(8), first);
    });
}

#[test]
fn the_host_redirects_the_streams_and_refuses_input() {
    on_a_big_stack(|| {
        let (mut vm, first) = machine();
        let (out, err) = (SharedBuffer::default(), SharedBuffer::default());
        vm.set_stdout(Box::new(out.clone()));
        vm.set_stderr(Box::new(err.clone()));
        vm.refuse_input(Some("the engine owns the terminal"));
        run(
            &mut vm,
            "import sys\n\
             print('a')\n\
             sys.stdout.write('b\\n')\n\
             print('c', file=sys.stderr)\n\
             for read in [input, lambda: sys.stdin.readline(), lambda: sys.stdin.read()]:\n\
             \x20   try:\n        read()\n\
             \x20   except RuntimeError as e:\n        print(e)\n",
        )
        .expect("it runs");
        assert_eq!(first.text(), "");
        assert_eq!(
            out.text(),
            format!("a\nb\n{}", "the engine owns the terminal\n".repeat(3))
        );
        assert_eq!(err.text(), "c\n");
    });
}

// ----- Interrupting -----

/// Stops the script once a while has passed since the call, as a watchdog does.
fn watchdog(vm: &mut Vm, after: Duration) {
    let start = Instant::now();
    vm.set_interrupt_hook(
        100,
        Box::new(move || (start.elapsed() > after).then_some(1)),
    );
}

#[test]
fn a_watchdog_stops_what_would_never_end_and_the_machine_goes_on() {
    on_a_big_stack(|| {
        let project = folder(
            "host_interrupt",
            &[("forever.tern", "while True:\n    pass\n")],
        );
        let (mut vm, output) = machine();
        vm.set_import_roots(Some(&project), None);
        let endless = [
            "while True:\n    pass\n",
            "while True:\n    try:\n        while True:\n            pass\n    except BaseException:\n        pass\n    finally:\n        print('no')\n",
            "def f():\n    while True:\n        yield 1\nsum(f())\n",
            "[0 for _ in iter(range(10**12)) if False]\n",
            "sum(range(10**12))\n",
            "max(map(abs, range(10**12)))\n",
            "import itertools\nfor x in itertools.cycle('ab'):\n    pass\n",
            "import itertools, collections\ncollections.deque(itertools.count(), maxlen=1)\n",
            "import time\ntime.sleep(1000)\n",
            "import functools\n@functools.lru_cache\ndef f(n):\n    while True:\n        pass\nf(1)\n",
            "class A:\n    def __eq__(self, other):\n        while True:\n            pass\nA() == A()\n",
            "import forever\n",
        ];
        for source in endless {
            watchdog(&mut vm, Duration::from_millis(100));
            let module = load(&mut vm, source);
            let error = vm.execute(module).expect_err("it is stopped");
            assert_eq!(error.class, ErrorClass::Interrupted(1), "{source}");
            vm.clear_interrupt_hook();
        }
        run(
            &mut vm,
            "import sys\nprint('forever' in sys.modules, sum(range(10)))\n",
        )
        .expect("the machine works");
        assert_eq!(output.text(), "False 45\n");
    });
}

#[test]
fn a_script_cannot_point_a_package_outside_the_folders_of_the_host() {
    on_a_big_stack(|| {
        let project = folder(
            "host_inside",
            &[
                ("pkg/__init__.tern", ""),
                ("pkg/own.tern", "value = 'inside'\n"),
            ],
        );
        let outside = folder(
            "host_outside",
            &[
                ("secret.tern", "print('ran a file outside')\n"),
                ("broken.tern", "password = 'hunter2' (\n"),
            ],
        );
        let outside = outside.display().to_string().replace('\\', "/");
        for module in ["secret", "broken"] {
            for trick in [
                format!(
                    "class Fake:\n    __path__ = ['{outside}']\n\
                     sys.modules['fake'] = Fake()\nimport fake.{module}\n"
                ),
                format!("import pkg\npkg.__path__ = ['{outside}']\nimport pkg.{module}\n"),
                format!("import pkg\npkg.__path__[0] = '{outside}'\nfrom pkg import {module}\n"),
                format!("import pkg\npkg.__path__ = ['../host_outside']\nimport pkg.{module}\n"),
                format!("import pkg\npkg.__package__ = '{outside}'\nfrom pkg import {module}\n"),
            ] {
                let (mut vm, output) = machine();
                vm.set_import_roots(Some(&project), None);
                let error = run(&mut vm, &format!("import sys\n{trick}")).expect_err(&trick);
                assert!(
                    error.starts_with("ModuleNotFoundError") || error.starts_with("ImportError"),
                    "{trick}: {error}"
                );
                assert_eq!(output.text(), "", "{trick}");
            }
        }
        // The submodules of a package are still found where it was loaded from.
        let (mut vm, output) = machine();
        vm.set_import_roots(Some(&project), None);
        run(
            &mut vm,
            "import pkg\npkg.__path__ = []\nimport pkg.own\nprint(pkg.own.value)\n",
        )
        .expect("it runs");
        assert_eq!(output.text(), "inside\n");
    });
}

#[test]
fn the_host_says_which_variables_of_the_environment_scripts_see() {
    on_a_big_stack(|| {
        let (mut vm, output) = machine();
        vm.set_environment_hook(Box::new(|name| name == "PATH"));
        run(
            &mut vm,
            "import os\n\
             print(list(os.environ), os.getenv('PATH') is None, os.getenv('HOME'))\n\
             print(os.path.expanduser('~/x'))\n",
        )
        .expect("it runs");
        assert_eq!(output.text(), "['PATH'] False None\n~/x\n");
    });
}

#[test]
fn makedirs_asks_about_every_folder_it_makes() {
    on_a_big_stack(|| {
        let base = folder("host_makedirs", &[]);
        let (mut vm, _) = machine();
        let inner = base.join("a").join("b").join("c");
        let refused = base.join("a");
        vm.set_permission_hook(Box::new(move |path, _| path != refused));
        let source = format!(
            "import os\nos.makedirs('{}')\n",
            inner.display().to_string().replace('\\', "/")
        );
        let error = run(&mut vm, &source).expect_err("refused");
        assert!(error.starts_with("PermissionError"), "{error}");
        assert!(!base.join("a").exists());
    });
}

#[test]
fn a_file_named_as_a_module_of_the_library_does_not_break_the_library() {
    on_a_big_stack(|| {
        let project = folder(
            "host_shadow",
            &[
                ("collections.tern", "name = 'mine'\n"),
                ("copy.tern", "name = 'mine too'\n"),
            ],
        );
        let (mut vm, output) = machine();
        vm.set_import_roots(Some(&project), None);
        vm.set_gc_stress(true);
        run(
            &mut vm,
            "import functools, dataclasses, sys\n\
             import collections, copy\n\
             print(collections.name, copy.name, sys.modules['copy'] is copy)\n\
             @functools.lru_cache\ndef f(x):\n    return x\n\
             @dataclasses.dataclass\nclass P:\n    a: int = 1\n\
             print(f(1), dataclasses.asdict(P()))\n",
        )
        .expect("it runs");
        assert_eq!(output.text(), "mine mine too True\n1 {'a': 1}\n");
    });
}

#[test]
fn the_helpers_of_the_library_cannot_change_built_in_objects() {
    on_a_big_stack(|| {
        let (mut vm, output) = machine();
        run(
            &mut vm,
            "import dataclasses, re\n\
             class K:\n    pass\n\
             match = re.match('a', 'a')\n\
             for change in [lambda: dataclasses._set_meta(int, K), lambda: dataclasses._add_base(int, K),\n\
             \x20              lambda: dataclasses._set_int(match, 1), lambda: dataclasses._bind(len, 1)]:\n\
             \x20   try:\n        change()\n        print('changed')\n\
             \x20   except TypeError:\n        print('refused')\n\
             print(match.group())\n",
        )
        .expect("it runs");
        assert_eq!(output.text(), "refused\nrefused\nrefused\nrefused\na\n");
    });
}

// ----- Memory -----

#[test]
fn a_script_over_the_memory_limit_gets_an_error_it_can_handle() {
    on_a_big_stack(|| {
        let (mut vm, output) = machine();
        vm.set_memory_limit(Some(32 << 20));
        run(
            &mut vm,
            "def fill(make):\n\
             \x20   items = []\n\
             \x20   try:\n        while True:\n            items.append(make(len(items)))\n\
             \x20   except MemoryError:\n        count = len(items)\n        items = None\n\
             \x20       return count > 1000\n\
             print(fill(lambda i: str(i) * 10), fill(lambda i: [i]), fill(lambda i: {i: i}))\n\
             for make in [lambda: [0] * 10**8, lambda: 'a' * 10**8, lambda: list(range(10**8))]:\n\
             \x20   try:\n        make()\n\
             \x20   except MemoryError:\n        print('refused')\n\
             for i in range(200):\n    block = ['x' * 1000] * 10000\n\
             print('done')\n",
        )
        .expect("it runs");
        assert_eq!(
            output.text(),
            "True True True\nrefused\nrefused\nrefused\ndone\n"
        );
        let error = run(&mut vm, "x = []\nwhile True:\n    x.append('y' * 100)\n")
            .expect_err("nothing catches it");
        assert!(error.starts_with("MemoryError"), "{error}");
        assert!(vm.memory().live_bytes < 64 << 20);
    });
}

// ----- The prompt -----

#[test]
fn entries_of_a_prompt_share_their_module_and_show_values() {
    on_a_big_stack(|| {
        let (mut vm, output) = machine();
        let main = load(&mut vm, "import math\n");
        vm.execute(main).expect("it runs");
        let mut entry = |source: &str| {
            let parsed = tern_lang::parse(source, "<stdin>").expect("it parses");
            let program = vm.compile_entry(main, &parsed).expect("it compiles");
            vm.run_entry(main, &program, "<stdin>", source)
                .map_err(|e| e.to_string())
        };
        entry("def area(r):\n    return math.pi * r * r\n").expect("a definition");
        entry("size = 2\n").expect("an assignment");
        entry("area(size)\nNone\n'text'\n").expect("values");
        entry("_\n").expect("the last value");
        entry("for i in range(2):\n    i\n").expect("values in a block");
        let error = entry("area(missing)\n").expect_err("an error");
        assert_eq!(
            error,
            "Traceback (most recent call last):\n  File \"<stdin>\", line 1, in <module>\n    \
             area(missing)\nNameError: name 'missing' is not defined"
        );
        assert_eq!(output.text(), "12.566370614359172\n'text'\n'text'\n0\n1\n");

        let names = |vm: &mut Vm, line: &str| vm.completions(main, line);
        assert_eq!(names(&mut vm, "x = are"), (3, vec!["area".to_string()]));
        assert_eq!(names(&mut vm, "math.is"), {
            let found = ["isclose", "isfinite", "isinf", "isnan", "isqrt"];
            (2, found.map(String::from).to_vec())
        });
        assert_eq!(
            names(&mut vm, "import colle"),
            (5, vec!["collections".to_string()])
        );
        assert_eq!(names(&mut vm, "size.bit_l").1, ["bit_length"]);
        assert_eq!(names(&mut vm, "nothing.at"), (2, Vec::new()));
    });
}
