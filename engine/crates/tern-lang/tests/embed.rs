//! The embedding interface, as the engine uses it: handles, calls into scripts, errors, native
//! modules and classes, coroutines driven from Rust and interrupting a script.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use tern_lang::{
    Args, ClassSpec, Construct, ErrorClass, ExcKind, HostValue, ModuleId, ModuleSpec, Native,
    PropertySpec, PyError, Resume, SharedBuffer, Value, Vm, VmResult,
};

// ----- A toy host -----

/// What the native functions of the toy module share with the test.
#[derive(Default)]
struct Host {
    /// Payloads of `Node` that have been dropped.
    dropped: Rc<Cell<usize>>,
    log: RefCell<Vec<String>>,
}

struct Node {
    name: String,
    x: f64,
    dropped: Rc<Cell<usize>>,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.dropped.set(self.dropped.get() + 1);
    }
}

fn new_node(vm: &mut Vm) -> VmResult<Box<dyn Any>> {
    let host = vm.host::<Host>().expect("the host");
    Ok(Box::new(Node {
        name: String::new(),
        x: 0.0,
        dropped: host.dropped.clone(),
    }))
}

fn text(vm: &mut Vm, value: Value) -> VmResult<String> {
    match vm.to_host(value) {
        HostValue::Str(text) => Ok(text),
        _ => Err(PyError::new(ExcKind::TypeError, "a string was expected")),
    }
}

fn number(vm: &mut Vm, value: Value) -> VmResult<f64> {
    match vm.to_host(value) {
        HostValue::Int(i) => Ok(i as f64),
        HostValue::Float(f) => Ok(f),
        _ => Err(PyError::new(ExcKind::TypeError, "a number was expected")),
    }
}

fn node_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.__init__", 1, &["name", "x"], 0, &[])?;
    let this = args.positional[0];
    let name = match values[0] {
        Value::Undefined => String::new(),
        value => text(vm, value)?,
    };
    let x = match values[1] {
        Value::Undefined => 0.0,
        value => number(vm, value)?,
    };
    let node = vm.receiver::<Node>(this, "__init__")?;
    node.name = name;
    node.x = x;
    Ok(Value::None)
}

fn node_add(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.add", 1, &["child"], 1, &[])?;
    vm.receiver::<Node>(args.positional[0], "add")?;
    let parent = vm.to_host(args.positional[0]);
    let child = vm.to_host(values[0]);
    vm.keep(&parent, &child).map_err(|e| vm.reraise(&e))?;
    Ok(values[0])
}

fn node_remove(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Node.remove", 1, &["child"], 1, &[])?;
    let parent = vm.to_host(args.positional[0]);
    let child = vm.to_host(values[0]);
    vm.unkeep(&parent, &child);
    Ok(Value::None)
}

fn node_update(_vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::None)
}

fn node_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let node = vm.receiver::<Node>(args.positional[0], "__repr__")?;
    let text = format!("Node({:?})", node.name);
    Ok(vm.to_value(&HostValue::Str(text)))
}

fn node_count(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(vm.to_value(&HostValue::Int(args.positional.len() as i64)))
}

fn node_named(vm: &mut Vm, args: Args) -> VmResult<Value> {
    // A class method: calls the class it was reached through.
    let class = vm.to_host(args.positional[0]);
    let name = vm.to_host(args.positional[1]);
    let made = vm
        .invoke(&class, &[name], &[])
        .map_err(|e| vm.reraise(&e))?;
    Ok(vm.to_value(&made))
}

fn node_get_x(vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(Value::Float(
        vm.receiver::<Node>(args.positional[0], "x")?.x,
    ))
}

fn node_set_x(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let x = number(vm, args.positional[1])?;
    vm.receiver::<Node>(args.positional[0], "x")?.x = x;
    Ok(Value::None)
}

fn node_get_name(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let name = vm
        .receiver::<Node>(args.positional[0], "name")?
        .name
        .clone();
    Ok(vm.to_value(&HostValue::Str(name)))
}

static NODE: ClassSpec = ClassSpec {
    subclassable: true,
    construct: Construct::Payload(new_node),
    methods: &[
        Native {
            name: "__init__",
            func: node_init,
        },
        Native {
            name: "__repr__",
            func: node_repr,
        },
        Native {
            name: "add",
            func: node_add,
        },
        Native {
            name: "remove",
            func: node_remove,
        },
        Native {
            name: "update",
            func: node_update,
        },
    ],
    static_methods: &[Native {
        name: "count",
        func: node_count,
    }],
    class_methods: &[Native {
        name: "named",
        func: node_named,
    }],
    properties: &[
        PropertySpec {
            get: Native {
                name: "x",
                func: node_get_x,
            },
            set: Some(Native {
                name: "x",
                func: node_set_x,
            }),
        },
        PropertySpec {
            get: Native {
                name: "name",
                func: node_get_name,
            },
            set: None,
        },
    ],
    ..ClassSpec::new("Node")
};

/// A subclass among the native classes, not subclassable by scripts.
static SPRITE: ClassSpec = ClassSpec {
    construct: Construct::Payload(new_node),
    ..ClassSpec::new("Sprite")
};

#[derive(Clone, Copy)]
struct Vector(f64, f64);

fn new_vector(vm: &mut Vm, x: f64, y: f64) -> VmResult<Value> {
    let class = vm.module("toy").expect("the module");
    let class = vm.get_attr(&class, "vec").map_err(|e| vm.reraise(&e))?;
    let object = vm.new_object(&class, Box::new(Vector(x, y)));
    Ok(vm.to_value(&object))
}

fn vector_init(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("vec.__init__", 1, &["x", "y"], 2, &[])?;
    let x = number(vm, values[0])?;
    let y = number(vm, values[1])?;
    *vm.receiver::<Vector>(args.positional[0], "__init__")? = Vector(x, y);
    Ok(Value::None)
}

fn vector_add(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let a = *vm.receiver::<Vector>(args.positional[0], "__add__")?;
    match vm.payload::<Vector>(args.positional[1]).copied() {
        Some(b) => new_vector(vm, a.0 + b.0, a.1 + b.1),
        None => Ok(vm.not_implemented()),
    }
}

fn vector_eq(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let a = *vm.receiver::<Vector>(args.positional[0], "__eq__")?;
    Ok(match vm.payload::<Vector>(args.positional[1]) {
        Some(b) => Value::Bool(a.0 == b.0 && a.1 == b.1),
        None => vm.not_implemented(),
    })
}

fn vector_hash(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let a = *vm.receiver::<Vector>(args.positional[0], "__hash__")?;
    Ok(Value::Int((a.0 * 31.0 + a.1) as i64))
}

fn vector_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let a = *vm.receiver::<Vector>(args.positional[0], "__repr__")?;
    Ok(vm.to_value(&HostValue::Str(format!("vec({:?}, {:?})", a.0, a.1))))
}

static VEC: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(Vector(0.0, 0.0)))),
    methods: &[
        Native {
            name: "__init__",
            func: vector_init,
        },
        Native {
            name: "__add__",
            func: vector_add,
        },
        Native {
            name: "__eq__",
            func: vector_eq,
        },
        Native {
            name: "__hash__",
            func: vector_hash,
        },
        Native {
            name: "__repr__",
            func: vector_repr,
        },
    ],
    ..ClassSpec::new("vec")
};

/// A signal: a class attribute that gives each object its own.
#[derive(Default)]
struct Signal {
    slots: usize,
}

fn signal_connect(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let signal = vm.to_host(args.positional[0]);
    let slot = vm.to_host(args.positional[1]);
    vm.keep(&signal, &slot).map_err(|e| vm.reraise(&e))?;
    vm.receiver::<Signal>(args.positional[0], "connect")?.slots += 1;
    Ok(Value::None)
}

fn signal_len(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let slots = vm.receiver::<Signal>(args.positional[0], "__len__")?.slots;
    Ok(Value::Int(slots as i64))
}

fn bind_signal(vm: &mut Vm, descriptor: Value, _instance: Value) -> VmResult<Value> {
    let class = vm.to_host(descriptor);
    let class = vm
        .get_attr(&class, "__class__")
        .map_err(|e| vm.reraise(&e))?;
    let own = vm.new_object(&class, Box::new(Signal::default()));
    Ok(vm.to_value(&own))
}

static SIGNAL: ClassSpec = ClassSpec {
    construct: Construct::Payload(|_| Ok(Box::new(Signal::default()))),
    methods: &[
        Native {
            name: "connect",
            func: signal_connect,
        },
        Native {
            name: "__len__",
            func: signal_len,
        },
    ],
    bind: Some(bind_signal),
    ..ClassSpec::new("Signal")
};

/// What `await toy.wait(seconds)` gives the host, and takes back from it.
static WAIT: ClassSpec = ClassSpec {
    construct: Construct::Never,
    methods: &[
        Native {
            name: "__await__",
            func: wait_await,
        },
        Native {
            name: "__next__",
            func: wait_next,
        },
        Native {
            name: "send",
            func: wait_send,
        },
    ],
    ..ClassSpec::new("Wait")
};

struct Wait {
    /// How long the script asks to wait, for a scheduler to read.
    seconds: f64,
    yielded: bool,
}

fn wait(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("wait", 0, &["seconds"], 1, &[])?;
    let seconds = number(vm, values[0])?;
    let module = vm.module("toy").expect("the module");
    let class = vm.get_attr(&module, "Wait").map_err(|e| vm.reraise(&e))?;
    let yielded = false;
    let object = vm.new_object(&class, Box::new(Wait { seconds, yielded }));
    Ok(vm.to_value(&object))
}

fn wait_await(_vm: &mut Vm, args: Args) -> VmResult<Value> {
    Ok(args.positional[0])
}

/// The first turn gives the wait itself to the scheduler; then it is over.
fn wait_next(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let wait = vm.receiver::<Wait>(args.positional[0], "__next__")?;
    if std::mem::replace(&mut wait.yielded, true) {
        return Err(PyError::stop_iteration(Value::None));
    }
    Ok(args.positional[0])
}

/// The scheduler resumes with a value: it is what `await` gives.
fn wait_send(_vm: &mut Vm, args: Args) -> VmResult<Value> {
    Err(PyError::stop_iteration(args.positional[1]))
}

/// A native class whose payload is made by code that calls into the script, when the test asks
/// for it with `toy.on_make`.
fn new_thing(vm: &mut Vm) -> VmResult<Box<dyn Any>> {
    let toy = vm.module("toy").expect("the module");
    if let Ok(on_make) = vm.get_attr(&toy, "on_make") {
        vm.invoke(&on_make, &[], &[]).map_err(|e| vm.reraise(&e))?;
    }
    Ok(Box::new(()))
}

static THING: ClassSpec = ClassSpec {
    subclassable: true,
    construct: Construct::Payload(new_thing),
    ..ClassSpec::new("Thing")
};

/// `toy.boom()`: a bug of the host. It unwinds without the report of the panic hook, which would
/// fill the output of the test.
fn boom(_vm: &mut Vm, _args: Args) -> VmResult<Value> {
    std::panic::resume_unwind(Box::new("boom"));
}

/// `toy.call(f)`: calls, and passes an error on as the host gets it.
fn call(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let function = vm.to_host(args.positional[0]);
    let got = vm.invoke(&function, &[], &[]).map_err(|e| vm.reraise(&e))?;
    Ok(vm.to_value(&got))
}

/// `toy.through(f)`: calls, and passes an error on without looking at it.
fn through(vm: &mut Vm, args: Args) -> VmResult<Value> {
    vm.call_from_native(args.positional[0], &[])
}

/// `toy.rerun(source)`: runs another program in the same machine, as a host that reloads does.
fn rerun(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let source = text(vm, args.positional[0])?;
    let module = tern_lang::parse(&source, "again.tern").expect("a valid program");
    let program = tern_lang::compile(&module).expect("it compiles");
    vm.run(&program, "again.tern", &source)?;
    Ok(Value::None)
}

fn camera_shake(vm: &mut Vm, args: Args) -> VmResult<Value> {
    vm.receiver::<Node>(args.positional[0], "shake")?.x = 100.0;
    Ok(Value::None)
}

/// A native class whose payload is of the same Rust type as that of `Node`.
static CAMERA: ClassSpec = ClassSpec {
    construct: Construct::Payload(new_node),
    methods: &[Native {
        name: "shake",
        func: camera_shake,
    }],
    ..ClassSpec::new("Camera")
};

/// `toy.run(update, draw=None, *, frames=3, title="toy")`: calls back into the script.
fn run(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("run", 0, &["update", "draw"], 1, &["frames", "title"])?;
    let update = vm.to_host(values[0]);
    let draw = (!values[1].is_undefined()).then(|| vm.to_host(values[1]));
    let frames = match values[2] {
        Value::Undefined => 3,
        value => number(vm, value)? as i64,
    };
    let title = match values[3] {
        Value::Undefined => "toy".to_string(),
        value => text(vm, value)?,
    };
    vm.host::<Host>()
        .expect("the host")
        .log
        .borrow_mut()
        .push(title);
    for frame in 0..frames {
        vm.invoke(&update, &[HostValue::Int(frame)], &[])
            .map_err(|e| vm.reraise(&e))?;
        if let Some(draw) = &draw {
            vm.invoke(draw, &[], &[]).map_err(|e| vm.reraise(&e))?;
        }
    }
    Ok(Value::None)
}

fn log(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let line = text(vm, args.positional[0])?;
    vm.host::<Host>()
        .expect("the host")
        .log
        .borrow_mut()
        .push(line);
    Ok(Value::None)
}

fn stop(_vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Err(PyError::interrupt(7))
}

fn time(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let lines = vm.host::<Host>().expect("the host").log.borrow().len();
    Ok(Value::Float(lines as f64 / 2.0))
}

static TOY: ModuleSpec = ModuleSpec {
    name: "toy",
    functions: &[
        Native {
            name: "run",
            func: run,
        },
        Native {
            name: "log",
            func: log,
        },
        Native {
            name: "wait",
            func: wait,
        },
        Native {
            name: "stop",
            func: stop,
        },
        Native {
            name: "boom",
            func: boom,
        },
        Native {
            name: "call",
            func: call,
        },
        Native {
            name: "through",
            func: through,
        },
        Native {
            name: "rerun",
            func: rerun,
        },
    ],
    computed: &[Native {
        name: "time",
        func: time,
    }],
};

struct Machine {
    vm: Vm,
    out: SharedBuffer,
    host: Rc<Host>,
}

impl Machine {
    fn new() -> Machine {
        let out = SharedBuffer::default();
        let mut vm = Vm::new(Box::new(out.clone()));
        let host = Rc::new(Host::default());
        vm.set_host(host.clone());
        let toy = vm.register_module(&TOY);
        let node = vm.register_class(&NODE, "toy", None);
        let sprite = vm.register_class(&SPRITE, "toy", Some(&node));
        let vec = vm.register_class(&VEC, "toy", None);
        let signal = vm.register_class(&SIGNAL, "toy", None);
        let wait = vm.register_class(&WAIT, "toy", None);
        let thing = vm.register_class(&THING, "toy", None);
        let camera = vm.register_class(&CAMERA, "toy", None);
        for (name, value) in [
            ("Node", node),
            ("Sprite", sprite),
            ("vec", vec),
            ("Signal", signal),
            ("Wait", wait),
            ("Thing", thing),
            ("Camera", camera),
            ("ANSWER", HostValue::Int(42)),
        ] {
            vm.define_attribute(&toy, name, &value);
        }
        // `import` is not compiled yet: the tests see the module as a built-in.
        vm.define_builtin("toy", &toy);
        Machine { vm, out, host }
    }

    fn load(&mut self, source: &str) -> ModuleId {
        let module = tern_lang::parse(source, "toy.tern").expect("a valid program");
        let program = tern_lang::compile(&module).expect("it compiles");
        self.vm
            .load_module(&program, "__main__", "toy.tern", source)
    }

    /// Loads and runs a script that must succeed.
    fn run(&mut self, source: &str) -> ModuleId {
        let module = self.load(source);
        if let Err(e) = self.vm.execute(module) {
            panic!("{e}");
        }
        module
    }

    fn global(&mut self, module: ModuleId, name: &str) -> HostValue {
        self.vm.global(module, name).expect("the global")
    }

    /// What the scripts have printed, with `ADDRESS` for the addresses of objects.
    fn printed(&mut self) -> String {
        self.vm.flush().expect("flushes");
        let text = self.out.text();
        let mut parts = text.split("0x");
        let mut plain = parts.next().unwrap_or_default().to_string();
        for part in parts {
            plain.push_str("ADDRESS");
            plain.push_str(part.trim_start_matches(|c: char| c.is_ascii_hexdigit()));
        }
        plain
    }
}

/// Tests run scripts that recurse through native code: they need the stack of a script thread.
fn on_script_thread(test: fn()) {
    std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn(test)
        .expect("a thread")
        .join()
        .expect("the test passes");
}

// ----- Calls, values and errors -----

#[test]
fn the_host_calls_functions_and_reads_values() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run(
            "def add(a, b=10, *, scale=1):\n    return (a + b) * scale\n\
             class Point:\n    def __init__(self):\n        self.x = 1\n\
             \x20   def moved(self, by):\n        return self.x + by\n\
             point = Point()\nitems = [1, 'two', 3.5, None, True]\n\
             table = {'a': 1}\n",
        );
        let add = m.global(module, "add");
        let got =
            m.vm.invoke(&add, &[HostValue::Int(1)], &[("scale", HostValue::Int(3))]);
        assert!(matches!(got, Ok(HostValue::Int(33))), "{got:?}");

        let point = m.global(module, "point");
        let x = m.vm.get_attr(&point, "x").unwrap();
        assert!(matches!(x, HostValue::Int(1)));
        m.vm.set_attr(&point, "x", &HostValue::Int(5)).unwrap();
        let moved = m.vm.invoke_method(&point, "moved", &[HostValue::Int(2)]);
        assert!(matches!(moved, Ok(HostValue::Int(7))));
        assert_eq!(m.vm.class_name(&point), "Point");

        let items = m.global(module, "items");
        assert_eq!(m.vm.repr(&items).unwrap(), "[1, 'two', 3.5, None, True]");
        let read = m.vm.items(&items).unwrap();
        assert!(matches!(read[1], HostValue::Str(ref s) if s == "two"));
        assert!(m.vm.truth(&items).unwrap());

        let table = m.global(module, "table");
        assert_eq!(m.vm.dict_entries(&table).unwrap().len(), 1);
        let made = m.vm.new_list(&[HostValue::Str("a".into()), point.clone()]);
        let dict = m.vm.new_dict_of(&[(HostValue::Int(1), made)]).unwrap();
        m.vm.set_global(module, "given", &dict);
        let text = m.vm.str(&dict).unwrap();
        assert!(
            text.starts_with("{1: ['a', <__main__.Point object at 0x"),
            "{text}"
        );
        let tuple = m.vm.new_tuple(&[HostValue::Int(1), HostValue::Int(2)]);
        assert_eq!(m.vm.repr(&tuple).unwrap(), "(1, 2)");
        assert!(m.vm.are_equal(&tuple, &tuple.clone()).unwrap());
    });
}

#[test]
fn an_error_of_a_call_comes_back_whole_and_the_machine_goes_on() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run(
            "def inner(n):\n    return 10 // n\n\n\
             def outer(n):\n    return inner(n)\n\n\
             def leave():\n    raise SystemExit(3)\n",
        );
        let outer = m.global(module, "outer");
        let error = m.vm.invoke(&outer, &[HostValue::Int(0)], &[]).unwrap_err();
        assert_eq!(error.type_name, "ZeroDivisionError");
        assert_eq!(error.message, "division by zero");
        assert_eq!(error.class, ErrorClass::Error);
        let frames: Vec<(&str, u32)> = error
            .frames
            .iter()
            .map(|f| (f.function.as_str(), f.line))
            .collect();
        assert_eq!(frames, [("outer", 5), ("inner", 2)]);
        assert_eq!(
            error.traceback,
            "Traceback (most recent call last):\n  \
             File \"toy.tern\", line 5, in outer\n    return inner(n)\n  \
             File \"toy.tern\", line 2, in inner\n    return 10 // n\n\
             ZeroDivisionError: division by zero"
        );
        let good = m.vm.invoke(&outer, &[HostValue::Int(2)], &[]);
        assert!(matches!(good, Ok(HostValue::Int(5))));

        let leave = m.global(module, "leave");
        let error = m.vm.invoke(&leave, &[], &[]).unwrap_err();
        assert_eq!(error.class, ErrorClass::Exit(3));
        assert!(m.vm.invoke(&HostValue::Int(1), &[], &[]).is_err());
    });
}

// ----- Native modules and classes -----

#[test]
fn a_native_module_calls_back_into_the_script() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.run(
            "frames = []\ndef update(n):\n    frames.append(n)\n\
             toy.run(update, frames=4, title='one')\n\
             print(frames, toy.ANSWER, toy.time, toy)\n\
             def bad(n):\n    raise ValueError('frame %d' % n)\n\
             try:\n    toy.run(bad)\nexcept ValueError as e:\n    print('caught', e)\n\
             def show(*args):\n    try:\n        toy.run(*args)\n    \
             except TypeError as e:\n        print(e)\n\
             show()\nshow(1, 2, 3)\n\
             try:\n    toy.run(update, speed=1)\nexcept TypeError as e:\n    print(e)\n\
             try:\n    toy.time = 1\nexcept AttributeError as e:\n    print(e)\n\
             toy.extra = 'kept'\nprint(toy.extra, hasattr(toy, 'nothing'))\n\
             del toy.extra\n\
             try:\n    toy.extra\nexcept AttributeError as e:\n    print(e)\n",
        );
        assert_eq!(
            m.printed(),
            "[0, 1, 2, 3] 42 0.5 <module 'toy' (built-in)>\n\
             caught frame 0\n\
             run() missing 1 required positional argument: 'update'\n\
             run() takes from 1 to 2 positional arguments but 3 were given\n\
             run() got an unexpected keyword argument 'speed'\n\
             attribute 'time' of module 'toy' is read-only\n\
             kept False\n\
             module 'toy' has no attribute 'extra'\n"
        );
    });
}

#[test]
fn an_error_crosses_a_native_function_with_its_traceback() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.load(
            "def update(n):\n    raise KeyError(n)\n\ndef main():\n    toy.run(update)\n\nmain()\n",
        );
        let error = m.vm.execute(module).unwrap_err();
        let names: Vec<&str> = error.frames.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(names, ["<module>", "main", "update"]);
        assert!(error.traceback.ends_with("KeyError: 0"), "{error}");
    });
}

#[test]
fn a_native_class_is_a_class_like_the_others() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run(
            "class Player(toy.Node):\n\
             \x20   def __init__(self, lives):\n\
             \x20       super().__init__('player', x=2)\n\
             \x20       self.lives = lives\n\
             \x20   def update(self, dt):\n\
             \x20       self.x += dt\n\
             class Quiet(toy.Node):\n\
             \x20   pass\n\
             p = Player(3)\n\
             q = Quiet('quiet')\n\
             p.update(1.5)\n\
             print(p, p.x, p.name, p.lives, q, q.x)\n\
             print(isinstance(p, toy.Node), issubclass(toy.Sprite, toy.Node), type(p).__name__)\n\
             print(toy.Node.count(1, 2), p.count(), Player.named('other').__class__.__name__)\n\
             print(toy.Node, toy.Node('n').add, toy.Node.__name__)\n\
             toy.Node.update(p, 1)\n\
             def refused(action):\n\
             \x20   try:\n\
             \x20       action()\n\
             \x20   except (TypeError, AttributeError) as e:\n\
             \x20       print(type(e).__name__, e)\n\
             def set_name():\n\
             \x20   p.name = 'x'\n\
             def set_extra():\n\
             \x20   toy.Node().extra = 1\n\
             def set_class():\n\
             \x20   toy.Node.extra = 1\n\
             def derive():\n\
             \x20   class Wrong(toy.vec):\n\
             \x20       pass\n\
             refused(set_name)\n\
             refused(set_extra)\n\
             refused(set_class)\n\
             refused(derive)\n\
             refused(lambda: toy.Wait())\n\
             refused(lambda: toy.Node(1))\n\
             refused(lambda: toy.Node.add(1, p))\n\
             a = toy.vec(1, 2) + toy.vec(3, 4)\n\
             print(a, a == toy.vec(4, 6), a != toy.vec(0, 0), {a: 'found'}[toy.vec(4, 6)])\n\
             refused(lambda: a + 1)\n",
        );
        assert_eq!(
            m.printed(),
            "Node(\"player\") 3.5 player 3 Node(\"quiet\") 0.0\n\
             True True Player\n\
             2 0 Player\n\
             <class 'toy.Node'> <built-in method add of Node object at ADDRESS> Node\n\
             AttributeError property 'name' of 'Player' object has no setter\n\
             AttributeError 'Node' object has no attribute 'extra' and no __dict__ for setting new \
             attributes\n\
             TypeError cannot set 'extra' attribute of immutable type 'Node'\n\
             TypeError type 'vec' is not an acceptable base type\n\
             TypeError cannot create 'Wait' instances\n\
             TypeError a string was expected\n\
             TypeError descriptor 'add' for 'Node' objects doesn't apply to a 'int' object\n\
             vec(4.0, 6.0) True True found\n\
             TypeError unsupported operand type(s) for +: 'vec' and 'int'\n",
        );
        let p = m.global(module, "p");
        let q = m.global(module, "q");
        let node = m.vm.module("toy").unwrap();
        let node = m.vm.get_attr(&node, "Node").unwrap();
        assert!(m.vm.is_instance_of(&p, &node));
        assert!(m.vm.overrides(&p, "update"));
        assert!(!m.vm.overrides(&q, "update"));
        assert!(!m.vm.overrides(&p, "add"));
        assert!(!m.vm.overrides(&p, "ready"));
    });
}

#[test]
fn payloads_are_dropped_and_kept_values_are_traced() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.vm.set_gc_stress(true);
        let module = m.run(
            "root = toy.Node('root')\n\
             for i in range(20):\n\
             \x20   child = root.add(toy.Node(str(i)))\n\
             \x20   child.add(root)\n\
             loose = toy.Node('loose')\n\
             loose.add(loose)\n\
             loose = child = None\n",
        );
        m.vm.collect_garbage();
        // Only the node that nothing holds is gone: the children live as long as the root.
        assert_eq!(m.host.dropped.get(), 1);
        let root = m.global(module, "root");
        let HostValue::Object(handle) = root else {
            panic!("an object");
        };
        let weak = m.vm.downgrade(&handle);
        m.vm.set_global(module, "root", &HostValue::None);
        m.vm.collect_garbage();
        // The handle still holds it.
        assert_eq!(m.host.dropped.get(), 1);
        assert!(m.vm.upgrade(&weak).is_some());
        drop(handle);
        m.vm.collect_garbage();
        // The root, its twenty children and their names are all gone.
        assert_eq!(m.host.dropped.get(), 22);
        assert!(m.vm.upgrade(&weak).is_none());
    });
}

#[test]
fn handles_keep_alive_and_weak_handles_do_not() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run("def make():\n    return toy.Node('made')\n");
        let make = m.global(module, "make");
        let HostValue::Object(strong) = m.vm.invoke(&make, &[], &[]).unwrap() else {
            panic!("an object");
        };
        let weak = m.vm.downgrade(&strong);
        let twin = strong.clone();
        drop(strong);
        m.vm.collect_garbage();
        assert_eq!(m.host.dropped.get(), 0);
        let upgraded = m.vm.upgrade(&weak).expect("alive");
        let upgraded = HostValue::Object(upgraded);
        let name = m.vm.get_attr(&upgraded, "name").unwrap();
        assert!(matches!(name, HostValue::Str(ref s) if s == "made"));
        drop((twin, upgraded));
        m.vm.collect_garbage();
        assert_eq!(m.host.dropped.get(), 1);
        assert!(m.vm.upgrade(&weak).is_none());
        // The places of dropped handles are used again.
        let before = m.vm.live_objects();
        for _ in 0..1000 {
            m.vm.invoke(&make, &[], &[]).unwrap();
        }
        m.vm.collect_garbage();
        assert_eq!(m.vm.live_objects(), before);
        assert_eq!(m.host.dropped.get(), 1001);
        assert!(m.vm.memory().collections > 0);
    });
}

#[test]
fn a_hook_gives_each_object_its_own_attribute() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.run(
            "class Enemy:\n\
             \x20   died = toy.Signal()\n\
             a, b = Enemy(), Enemy()\n\
             a.died.connect(print)\n\
             a.died.connect(len)\n\
             for enemy in (a, b, a):\n\
             \x20   print(len(enemy.died), end=' ')\n\
             print(a.died is a.died, a.died is b.died, a.died is Enemy.died)\n",
        );
        assert_eq!(m.printed(), "2 0 2 True False False\n");
    });
}

#[test]
fn a_payload_constructor_may_change_the_class() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.vm.set_gc_stress(true);
        // As CPython does when `__new__` changes the class: `__init__` is the one found after it.
        m.run(
            "class Removed(toy.Thing):\n\
             \x20   def __init__(self):\n\
             \x20       print('the old one')\n\
             class Replaced(toy.Thing):\n\
             \x20   def __init__(self):\n\
             \x20       print('the old one')\n\
             class Added(toy.Thing):\n\
             \x20   pass\n\
             def new(self):\n\
             \x20   print('the new one')\n\
             def remove():\n\
             \x20   del Removed.__init__\n\
             \x20   garbage = [str(i) for i in range(20)]\n\
             def replace():\n\
             \x20   Replaced.__init__ = new\n\
             \x20   garbage = [str(i) for i in range(20)]\n\
             def add():\n\
             \x20   Added.__init__ = new\n\
             toy.on_make = remove\n\
             print(type(Removed()).__name__)\n\
             toy.on_make = replace\n\
             print(type(Replaced()).__name__)\n\
             toy.on_make = add\n\
             print(type(Added()).__name__)\n",
        );
        assert_eq!(
            m.printed(),
            "Removed\nthe new one\nReplaced\nthe new one\nAdded\n"
        );
    });
}

// ----- Coroutines -----

#[test]
fn the_host_drives_coroutines() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.vm.set_gc_stress(true);
        let module = m.run(
            "async def task(name):\n\
             \x20   try:\n\
             \x20       got = await toy.wait(0.5)\n\
             \x20       got = await toy.wait(got)\n\
             \x20       return name + ' got ' + str(got)\n\
             \x20   finally:\n\
             \x20       toy.log('end of ' + name)\n\
             def plain():\n    pass\n",
        );
        let task = m.global(module, "task");
        let start = |m: &mut Machine, name: &str| {
            let coroutine =
                m.vm.invoke(&task, &[HostValue::Str(name.into())], &[])
                    .unwrap();
            assert!(m.vm.is_coroutine_value(&coroutine));
            coroutine
        };
        let one = start(&mut m, "one");
        let Ok(Resume::Yielded(request)) = m.vm.resume(&one, &HostValue::None) else {
            panic!("waits");
        };
        assert_eq!(m.vm.class_name(&request), "Wait");
        let HostValue::Object(handle) = &request else {
            panic!("an object");
        };
        let value = m.vm.object_value(handle);
        assert_eq!(m.vm.payload::<Wait>(value).map(|w| w.seconds), Some(0.5));
        let Ok(Resume::Yielded(_)) = m.vm.resume(&one, &HostValue::Int(2)) else {
            panic!("waits again");
        };
        m.vm.collect_garbage();
        let Ok(Resume::Returned(result)) = m.vm.resume(&one, &HostValue::Int(3)) else {
            panic!("ends");
        };
        assert!(matches!(result, HostValue::Str(ref s) if s == "one got 3"));
        assert!(m.vm.resume(&one, &HostValue::None).is_err());

        // Closing runs the `finally`.
        let two = start(&mut m, "two");
        m.vm.resume(&two, &HostValue::None).unwrap();
        m.vm.close(&two).unwrap();
        // An error thrown in goes through it too.
        let three = start(&mut m, "three");
        m.vm.resume(&three, &HostValue::None).unwrap();
        let plain = m.global(module, "plain");
        let error = m.vm.invoke(&plain, &[HostValue::Int(1)], &[]).unwrap_err();
        let thrown = m.vm.throw(&three, &error).unwrap_err();
        assert_eq!(thrown.type_name, "TypeError");
        assert_eq!(
            *m.host.log.borrow(),
            ["end of one", "end of two", "end of three"]
        );
        assert!(!m.vm.is_coroutine_value(&plain));
        assert!(m.vm.resume(&plain, &HostValue::None).is_err());
    });
}

#[test]
fn an_error_thrown_in_reaches_what_the_coroutine_awaits() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.vm.set_gc_stress(true);
        let module = m.run(
            "async def inner():\n\
             \x20   try:\n\
             \x20       await toy.wait(1)\n\
             \x20   except ValueError as e:\n\
             \x20       toy.log('inner caught ' + str(e))\n\
             \x20       return 5\n\
             \x20   finally:\n\
             \x20       toy.log('inner finally')\n\
             async def outer():\n\
             \x20   try:\n\
             \x20       toy.log('outer got ' + str(await inner()))\n\
             \x20   except ValueError:\n\
             \x20       toy.log('outer caught')\n\
             class Custom:\n\
             \x20   def __await__(self):\n\
             \x20       return self\n\
             \x20   def __next__(self):\n\
             \x20       return 1\n\
             \x20   def throw(self, error):\n\
             \x20       toy.log('custom throw ' + str(error))\n\
             \x20       raise StopIteration(2)\n\
             async def custom():\n\
             \x20   toy.log('custom gave ' + str(await Custom()))\n\
             def cancel():\n\
             \x20   raise ValueError('cancel')\n",
        );
        let cancel = m.global(module, "cancel");
        let error = m.vm.invoke(&cancel, &[], &[]).unwrap_err();
        for name in ["outer", "custom"] {
            let function = m.global(module, name);
            let coroutine = m.vm.invoke(&function, &[], &[]).unwrap();
            assert!(matches!(
                m.vm.resume(&coroutine, &HostValue::None),
                Ok(Resume::Yielded(_))
            ));
            let ended = m.vm.throw(&coroutine, &error);
            assert!(matches!(ended, Ok(Resume::Returned(_))), "{ended:?}");
        }
        assert_eq!(
            std::mem::take(&mut *m.host.log.borrow_mut()),
            [
                "inner caught cancel",
                "inner finally",
                "outer got 5",
                "custom throw cancel",
                "custom gave 2"
            ]
        );

        // A script that is stopped runs no clause, however deep it waits.
        let function = m.global(module, "outer");
        let coroutine = m.vm.invoke(&function, &[], &[]).unwrap();
        m.vm.resume(&coroutine, &HostValue::None).unwrap();
        let toy = m.vm.module("toy").unwrap();
        let stop = m.vm.get_attr(&toy, "stop").unwrap();
        let stopped = m.vm.invoke(&stop, &[], &[]).unwrap_err();
        let error = m.vm.throw(&coroutine, &stopped).unwrap_err();
        assert_eq!(error.class, ErrorClass::Interrupted(7));
        assert!(m.host.log.borrow().is_empty(), "no clause ran");
    });
}

// ----- Interrupting -----

#[test]
fn a_script_can_be_stopped_where_it_is() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let asked = Rc::new(Cell::new(0));
        let count = asked.clone();
        let module = m.run(
            "def forever():\n\
             \x20   while True:\n\
             \x20       try:\n\
             \x20           while True:\n\
             \x20               pass\n\
             \x20       except BaseException:\n\
             \x20           toy.log('caught')\n\
             \x20       finally:\n\
             \x20           toy.log('finally')\n\
             def recursion():\n\
             \x20   def again(n):\n\
             \x20       return again(n - 1) if n else 0\n\
             \x20   while True:\n\
             \x20       again(100)\n\
             def native():\n\
             \x20   return sum(range(10 ** 15))\n\
             def numbers():\n\
             \x20   while True:\n\
             \x20       yield 1\n\
             def generated():\n\
             \x20   return sum(numbers())\n\
             def asked():\n\
             \x20   try:\n\
             \x20       toy.stop()\n\
             \x20   except BaseException:\n\
             \x20       toy.log('caught')\n\
             def fine():\n    return 1\n",
        );
        m.vm.set_interrupt_hook(
            1000,
            Box::new(move || {
                count.set(count.get() + 1);
                (count.get() % 5 == 0).then_some(9)
            }),
        );
        for name in ["forever", "recursion", "native", "generated"] {
            let function = m.global(module, name);
            let error = m.vm.invoke(&function, &[], &[]).unwrap_err();
            assert_eq!(error.class, ErrorClass::Interrupted(9), "{name}: {error}");
            assert_eq!(error.frames[0].function, name);
        }
        assert_eq!(asked.get(), 20);
        m.vm.clear_interrupt_hook();
        let function = m.global(module, "asked");
        let error = m.vm.invoke(&function, &[], &[]).unwrap_err();
        assert_eq!(error.class, ErrorClass::Interrupted(7));
        assert!(m.host.log.borrow().is_empty(), "no clause ran");
        let fine = m.global(module, "fine");
        assert!(matches!(
            m.vm.invoke(&fine, &[], &[]),
            Ok(HostValue::Int(1))
        ));
    });
}

#[test]
fn a_comprehension_that_keeps_nothing_can_be_stopped() {
    on_script_thread(|| {
        let mut m = Machine::new();
        // None of these gives an item to anything: only the turns of their loops can be counted.
        let module = m.run(
            "def filtered():\n\
             \x20   return [x for x in range(100000) if x < 0]\n\
             def either():\n\
             \x20   return {x for x in range(100000) if x < 0 or x < -1}\n\
             def generated():\n\
             \x20   return sum(x for x in range(100000) if not x >= 0)\n\
             def never():\n\
             \x20   return {x: 0 for x in range(100000) if False}\n\
             def empty_inside():\n\
             \x20   return [y for x in range(100000) for y in ()]\n\
             def filtered_outside():\n\
             \x20   return [y for x in range(100000) if x < 0 for y in (1, 2)]\n\
             def filtered_inside():\n\
             \x20   return [y for x in range(400) for y in range(400) if y < 0]\n",
        );
        let asked = Rc::new(Cell::new(0));
        let count = asked.clone();
        m.vm.set_interrupt_hook(
            1000,
            Box::new(move || {
                count.set(count.get() + 1);
                Some(9)
            }),
        );
        for name in [
            "filtered",
            "either",
            "generated",
            "never",
            "empty_inside",
            "filtered_outside",
            "filtered_inside",
        ] {
            let function = m.global(module, name);
            let result = m.vm.invoke(&function, &[], &[]);
            assert!(
                matches!(&result, Err(e) if e.class == ErrorClass::Interrupted(9)),
                "{name}: {result:?}"
            );
        }
        assert_eq!(asked.get(), 7);
    });
}

// ----- What a host can get wrong -----

#[test]
fn the_text_of_an_error_is_written_once() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run(
            "class Boom(Exception):\n\
             \x20   def __str__(self):\n\
             \x20       toy.log('str')\n\
             \x20       return 'x'\n\
             class Slow(Exception):\n\
             \x20   def __str__(self):\n\
             \x20       while True:\n\
             \x20           pass\n\
             def boom():\n\
             \x20   raise Boom()\n\
             def leave():\n\
             \x20   raise SystemExit(Boom())\n\
             def slow():\n\
             \x20   raise Slow()\n\
             def chained():\n\
             \x20   try:\n\
             \x20       raise Slow()\n\
             \x20   except Slow:\n\
             \x20       raise Boom()\n",
        );
        let boom = m.global(module, "boom");
        let error = m.vm.invoke(&boom, &[], &[]).unwrap_err();
        assert_eq!(error.message, "x");
        assert!(error.traceback.ends_with("\nBoom: x"), "{error}");
        assert_eq!(std::mem::take(&mut *m.host.log.borrow_mut()), ["str"]);

        let leave = m.global(module, "leave");
        let error = m.vm.invoke(&leave, &[], &[]).unwrap_err();
        assert_eq!((error.message.as_str(), &*error.traceback), ("x", "x"));
        assert_eq!(std::mem::take(&mut *m.host.log.borrow_mut()), ["str"]);

        // Stopping a `__str__` stops the script: the hook may say so only once.
        for name in ["slow", "chained"] {
            let asked = Rc::new(Cell::new(0));
            let count = asked.clone();
            m.vm.set_interrupt_hook(
                1000,
                Box::new(move || {
                    count.set(count.get() + 1);
                    (count.get() == 1).then_some(9)
                }),
            );
            let function = m.global(module, name);
            let error = m.vm.invoke(&function, &[], &[]).unwrap_err();
            assert_eq!(error.class, ErrorClass::Interrupted(9), "{name}: {error}");
            assert_eq!(asked.get(), 1);
            let again = m.vm.reraise(&error);
            assert_eq!(again.interrupt_code(), Some(9));
        }
        // No `__str__` runs after the one that was stopped.
        assert!(m.host.log.borrow().is_empty());
    });
}

#[test]
fn an_error_passed_on_by_a_native_function_runs_no_str() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.vm.set_gc_stress(true);
        let module = m.run(
            "class Boom(Exception):\n\
             \x20   def __str__(self):\n\
             \x20       toy.log('str')\n\
             \x20       return 'x'\n\
             def boom():\n\
             \x20   raise Boom()\n\
             def fine():\n\
             \x20   return [1, 2]\n\
             print(toy.through(fine))\n\
             try:\n\
             \x20   toy.through(boom)\n\
             except Boom:\n\
             \x20   toy.log('caught')\n\
             def uncaught():\n\
             \x20   toy.through(boom)\n",
        );
        assert_eq!(m.printed(), "[1, 2]\n");
        assert_eq!(std::mem::take(&mut *m.host.log.borrow_mut()), ["caught"]);
        let uncaught = m.global(module, "uncaught");
        let error = m.vm.invoke(&uncaught, &[], &[]).unwrap_err();
        let names: Vec<&str> = error.frames.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(names, ["uncaught", "boom"]);
        assert_eq!(*m.host.log.borrow(), ["str"]);
    });
}

#[test]
fn a_panic_of_the_host_leaves_the_machine_usable() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run(
            "def deep(n):\n\
             \x20   return deep(n - 1) if n else 0\n\
             def inside():\n\
             \x20   toy.boom()\n\
             def handling():\n\
             \x20   try:\n\
             \x20       raise KeyError(1)\n\
             \x20   except KeyError:\n\
             \x20       toy.boom()\n\
             def generator():\n\
             \x20   toy.boom()\n\
             \x20   yield 1\n\
             def generated():\n\
             \x20   return list(generator())\n\
             class Shown:\n\
             \x20   def __repr__(self):\n\
             \x20       toy.boom()\n\
             def shown():\n\
             \x20   return repr([[Shown()]])\n\
             def compared():\n\
             \x20   class Item:\n\
             \x20       def __eq__(self, other):\n\
             \x20           toy.boom()\n\
             \x20   return [[Item()]] == [[Item()]]\n\
             def nested():\n\
             \x20   toy.call(inside)\n\
             def fail():\n\
             \x20   raise ValueError('alone')\n",
        );
        let deep = m.global(module, "deep");
        for name in [
            "inside",
            "handling",
            "generated",
            "shown",
            "compared",
            "nested",
        ] {
            let function = m.global(module, name);
            for _ in 0..300 {
                let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    m.vm.invoke(&function, &[], &[])
                }));
                assert!(caught.is_err(), "{name} panics");
            }
            let got = m.vm.invoke(&deep, &[HostValue::Int(900)], &[]);
            assert!(matches!(got, Ok(HostValue::Int(0))), "{name}: {got:?}");
            let fail = m.global(module, "fail");
            let error = m.vm.invoke(&fail, &[], &[]).unwrap_err();
            assert_eq!(
                error.traceback,
                "Traceback (most recent call last):\n  \
                 File \"toy.tern\", line 28, in fail\n    raise ValueError('alone')\n\
                 ValueError: alone",
                "{name}"
            );
        }
    });
}

#[test]
fn a_module_of_another_machine_is_refused() {
    on_script_thread(|| {
        let mut one = Machine::new();
        let mut two = Machine::new();
        let module = one.run("y = 1\n");
        two.run("y = 2\n");
        let refused = |action: &mut dyn FnMut()| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)).is_err()
        };
        assert!(refused(&mut || drop(two.vm.global(module, "y"))));
        assert!(refused(&mut || two.vm.set_global(
            module,
            "y",
            &HostValue::None
        )));
        assert!(refused(&mut || drop(two.vm.execute(module))));
        assert!(matches!(
            one.vm.global(module, "y"),
            Some(HostValue::Int(1))
        ));
    });
}

#[test]
fn what_is_kept_several_times_is_given_up_one_at_a_time() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.vm.set_gc_stress(true);
        let module = m.run(
            "node = toy.Node('n')\n\
             def make():\n    return [toy.Node(str(i)) for i in range(5)]\n",
        );
        let node = m.global(module, "node");
        let make = m.global(module, "make");
        let list = m.vm.invoke(&make, &[], &[]).unwrap();
        let items = m.vm.items(&list).unwrap();
        m.vm.keep(&node, &list).unwrap();
        for item in &items {
            m.vm.keep(&node, item).unwrap();
            m.vm.keep(&node, item).unwrap();
        }
        m.vm.unkeep(&node, &list);
        let weak: Vec<_> = items
            .iter()
            .map(|item| match item {
                HostValue::Object(handle) => m.vm.downgrade(handle),
                other => panic!("{other:?}"),
            })
            .collect();
        // Given up in order, in reverse and from the middle: every one is still kept once.
        for at in [0, 1, 4, 3, 2] {
            m.vm.unkeep(&node, &items[at]);
        }
        drop((list, items));
        m.vm.collect_garbage();
        assert!(weak.iter().all(|weak| m.vm.upgrade(weak).is_some()));
        for (at, weak) in weak.iter().enumerate().rev() {
            let item = HostValue::Object(m.vm.upgrade(weak).expect("kept"));
            m.vm.unkeep(&node, &item);
            drop(item);
            m.vm.collect_garbage();
            assert!(m.vm.upgrade(weak).is_none(), "{at}");
        }
    });
}

#[test]
fn strings_of_the_host_have_no_identity() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run("node = toy.Node('n')\n");
        let text = HostValue::Str("a text that is long enough".into());
        assert!(m.vm.identical(&text, &text));
        assert!(!m.vm.identical(&text, &HostValue::Str("another".into())));
        let node = m.global(module, "node");
        // A string that was kept can be given back.
        m.vm.collect_garbage();
        let before = m.vm.live_objects();
        for _ in 0..100 {
            m.vm.keep(&node, &text).unwrap();
            m.vm.unkeep(&node, &text);
        }
        m.vm.collect_garbage();
        assert_eq!(m.vm.live_objects(), before);
    });
}

#[test]
fn input_can_be_refused() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.vm.refuse_input(Some("the engine owns the terminal"));
        m.run("try:\n    input()\nexcept RuntimeError as e:\n    print(e)\n");
        assert_eq!(m.printed(), "the engine owns the terminal\n");
    });
}

#[test]
fn a_native_function_may_run_a_program() {
    on_script_thread(|| {
        let script = "def f(n):\n\
             \x20   if n == 2:\n\
             \x20       toy.rerun('print(sorted([2, 1], key=lambda x: [x]))')\n\
             \x20   return [n]\n\
             def work():\n\
             \x20   try:\n\
             \x20       raise KeyError('outer')\n\
             \x20   except KeyError as e:\n\
             \x20       print(list(map(f, range(4))), [f(n) for n in range(3)])\n\
             \x20       print(repr(e))\n\
             \x20   try:\n\
             \x20       list(map(toy.rerun, ['x = 1 // 0']))\n\
             \x20   except ZeroDivisionError as e:\n\
             \x20       print('caught', e)\n\
             work()\n";
        let expected = "[1, 2]\n[1, 2]\n[[0], [1], [2], [3]] [[0], [1], [2]]\n\
             KeyError('outer')\ncaught division by zero\n";
        for stress in [false, true] {
            // Run by the script itself, then called by the host.
            let mut m = Machine::new();
            m.vm.set_gc_stress(stress);
            let module = m.run(script);
            let work = m.global(module, "work");
            m.vm.invoke(&work, &[], &[]).unwrap();
            assert_eq!(m.printed(), expected.repeat(2));
        }
    });
}

#[test]
fn a_method_of_a_native_class_takes_only_its_own_objects() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run(
            "def bad(f, *args, **keywords):\n\
             \x20   try:\n\
             \x20       print('no error', f(*args, **keywords))\n\
             \x20   except TypeError as e:\n\
             \x20       print(e)\n\
             node = toy.Node('n')\n\
             camera = toy.Camera()\n\
             bad(toy.Node.__repr__)\n\
             bad(toy.Node.__repr__, 5)\n\
             bad(toy.Camera.shake, node)\n\
             bad(toy.Node.update, 5)\n\
             bad(toy.Node.x.fget)\n\
             bad(toy.Node.x.fget, camera)\n\
             bad(toy.Node.x.fset, node)\n\
             bad(toy.Node.x.fset, camera, 1.0)\n\
             bad(toy.Node.name.fget, node, node)\n\
             bad(toy.Node.x.fget, node, node=node)\n\
             class Stranger:\n\
             \x20   x = toy.Node.x\n\
             \x20   shake = toy.Camera.shake\n\
             def read(name):\n\
             \x20   return getattr(Stranger(), name)\n\
             bad(read, 'x')\n\
             bad(read, 'shake')\n\
             class Borrower:\n\
             \x20   __init__ = toy.Node.__init__\n\
             bad(Borrower)\n\
             class Taker:\n\
             \x20   def f(self):\n\
             \x20       return 'own'\n\
             def call_f():\n\
             \x20   return Taker().f()\n\
             for turn in range(3):\n\
             \x20   bad(call_f)\n\
             \x20   Taker.f = toy.Camera.shake\n\
             print(node.x, toy.Node.update, toy.Node.update is toy.Node.update)\n\
             print(toy.Node.update.__name__, callable(toy.Node.update))\n\
             class Mine(toy.Node):\n\
             \x20   def __repr__(self):\n\
             \x20       return 'Mine ' + toy.Node.__repr__(self)\n\
             mine = Mine('m')\n\
             toy.Node.x.fset(mine, 4)\n\
             toy.Node.update(mine)\n\
             print(mine, toy.Node.x.fget(mine), toy.Node.__repr__(toy.Sprite()))\n",
        );
        assert_eq!(
            m.printed(),
            "unbound method Node.__repr__() needs an argument\n\
             descriptor '__repr__' for 'Node' objects doesn't apply to a 'int' object\n\
             descriptor 'shake' for 'Camera' objects doesn't apply to a 'Node' object\n\
             descriptor 'update' for 'Node' objects doesn't apply to a 'int' object\n\
             unbound method Node.x() needs an argument\n\
             descriptor 'x' for 'Node' objects doesn't apply to a 'Camera' object\n\
             Node.x() takes 2 positional arguments but 1 was given\n\
             descriptor 'x' for 'Node' objects doesn't apply to a 'Camera' object\n\
             Node.name() takes 1 positional argument but 2 were given\n\
             Node.x() takes no keyword arguments\n\
             descriptor 'x' for 'Node' objects doesn't apply to a 'Stranger' object\n\
             descriptor 'shake' for 'Camera' objects doesn't apply to a 'Stranger' object\n\
             descriptor '__init__' for 'Node' objects doesn't apply to a 'Borrower' object\n\
             no error own\n\
             descriptor 'shake' for 'Camera' objects doesn't apply to a 'Taker' object\n\
             descriptor 'shake' for 'Camera' objects doesn't apply to a 'Taker' object\n\
             0.0 <method 'update' of 'Node' objects> True\n\
             update True\n\
             Mine Node(\"m\") 4.0 Node(\"\")\n"
        );
        // The host reaches the same method, with the same check.
        let node = m.global(module, "node");
        let class = m.vm.get_attr(&node, "__class__").unwrap();
        let update = m.vm.get_attr(&class, "update").unwrap();
        let error = m.vm.invoke(&update, &[], &[]).unwrap_err();
        assert_eq!(error.type_name, "TypeError");
        assert!(m.vm.invoke(&update, &[node], &[]).is_ok());
    });
}

#[test]
fn an_uncaught_keyboard_interrupt_of_a_script_is_no_exit() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.load("raise KeyboardInterrupt");
        let error = m.vm.execute(module).unwrap_err();
        assert_eq!(error.type_name, "KeyboardInterrupt");
        assert_eq!(error.class, ErrorClass::Error);
        let module = m.load("class Leave(SystemExit):\n    pass\nraise Leave(4)");
        let error = m.vm.execute(module).unwrap_err();
        assert_eq!(error.class, ErrorClass::Exit(4));
    });
}

#[test]
fn super_gives_the_object_its_own_attribute_of_a_hooked_one() {
    on_script_thread(|| {
        for stress in [false, true] {
            let mut m = Machine::new();
            m.vm.set_gc_stress(stress);
            m.run(
                "class Base:\n\
             \x20   hit = toy.Signal()\n\
             class Same(Base):\n\
             \x20   def wire(self):\n\
             \x20       super().hit.connect(print)\n\
             \x20       print(super().hit is self.hit, len(self.hit), len(Base.hit))\n\
             class Other(Base):\n\
             \x20   hit = toy.Signal()\n\
             \x20   def wire(self):\n\
             \x20       super().hit.connect(print)\n\
             \x20       print(super().hit is self.hit, super().hit is super().hit)\n\
             \x20       print(len(super().hit), len(self.hit), len(Base.hit), len(Other.hit))\n\
             Same().wire()\nOther().wire()\n\
             late = Same()\nprint(late.hit is not Base.hit)\nlate.wire()\n\
             late.hit = 'mine'\n\
             class Reader(Base):\n\
             \x20   def read(self):\n\
             \x20       return super().hit\n\
             reader = Reader()\nreader.hit = 'mine'\n\
             print(reader.hit, len(reader.read()), reader.read() is reader.read())\n",
            );
            assert_eq!(
                m.printed(),
                "True 1 0\nFalse True\n1 0 0 0\nTrue\nTrue 1 0\nmine 0 True\n"
            );
        }
    });
}

#[test]
fn an_object_with_a_payload_is_made_of_a_native_class_only() {
    on_script_thread(|| {
        let mut m = Machine::new();
        let module = m.run("class Plain:\n    pass\nkinds = [int, ValueError, object, Plain]\n");
        let kinds = m.global(module, "kinds");
        for class in m.vm.items(&kinds).unwrap() {
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                m.vm.new_object(&class, Box::new(()))
            }));
            assert!(made.is_err(), "{}", m.vm.repr(&class).unwrap());
        }
        // A class of a script that derives from a native one is native too.
        let module = m.run("class Mine(toy.Thing):\n    pass\n");
        let mine = m.global(module, "Mine");
        let made = m.vm.new_object(&mine, Box::new(()));
        assert_eq!(m.vm.class_name(&made), "Mine");
    });
}

#[test]
fn a_module_keeps_its_class() {
    on_script_thread(|| {
        let mut m = Machine::new();
        m.run(
            "try:\n    toy.__class__ = int\nexcept NotImplementedError as e:\n    print(e)\n\
             class Mine(toy.Node):\n    pass\n\
             try:\n    Mine().__class__ = toy.Camera\n\
             except NotImplementedError as e:\n    print(e)\n",
        );
        assert_eq!(
            m.printed(),
            "assignment to '__class__' is not supported\n\
             assignment to '__class__' is not supported\n"
        );
    });
}
