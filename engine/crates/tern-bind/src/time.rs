//! The clock, timers, tasks, the awaitables, tweens and signals (`docs/API.md` §6).

use std::rc::Rc;

use te_api::time::{self, SignalHandle, TaskId, TimerId, TweenId};
use te_api::{Arg, Obj, Wait};
use tern_lang::{
    Args, ClassSpec, Construct, HostValue, Native, PropertySpec, PyError, Value, Vm, VmResult,
    WeakHandle,
};

use crate::context::{ctx, define_class, functions, object};
use crate::convert::{engine_error, function, number, raise, string, type_error};
use crate::host::{TernHost, engine_side, to_arg};

// ----- The clock: `te.time`, `te.dt`, `te.frame`, `te.fps` -----

fn now(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::Float(time::time(&ctx(vm).shared)))
}

fn dt(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::Float(time::dt(&ctx(vm).shared)))
}

fn frame(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    let frame = time::frame(&ctx(vm).shared);
    Ok(Value::Int(i64::try_from(frame).unwrap_or(i64::MAX)))
}

fn fps(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    Ok(Value::Float(time::fps(&ctx(vm).shared)))
}

/// The attributes of `te` that are computed when read.
pub(crate) const COMPUTED: &[Native] = &[
    Native {
        name: "time",
        func: now,
    },
    Native {
        name: "dt",
        func: dt,
    },
    Native {
        name: "frame",
        func: frame,
    },
    Native {
        name: "fps",
        func: fps,
    },
];

// ----- Awaitables -----

/// What `te.wait`, `te.next_frame` and `te.until` give.
struct Awaitable(Wait);

/// One `await` in progress: it gives itself to the scheduler once, and then what the scheduler
/// sends back.
struct Waiting {
    wait: Wait,
    yielded: bool,
}

/// What a coroutine yielded, if it is an `await` of something of the engine.
pub(crate) fn wait_of(vm: &mut Vm, value: &HostValue) -> Option<Wait> {
    let HostValue::Object(handle) = value else {
        return None;
    };
    let value = vm.object_value(handle);
    vm.payload::<Waiting>(value).map(|w| w.wait.clone())
}

fn waiting(vm: &mut Vm, wait: Wait) -> VmResult<Value> {
    let yielded = false;
    Ok(object(vm, "Waiting", Waiting { wait, yielded }))
}

fn waiting_next(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let waiting = vm.receiver::<Waiting>(args.positional[0], "__next__")?;
    if std::mem::replace(&mut waiting.yielded, true) {
        return Err(PyError::stop_iteration(Value::None));
    }
    Ok(args.positional[0])
}

fn waiting_send(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let sent = args.positional.get(1).copied().unwrap_or(Value::None);
    let waiting = vm.receiver::<Waiting>(args.positional[0], "send")?;
    if std::mem::replace(&mut waiting.yielded, true) {
        return Err(PyError::stop_iteration(sent));
    }
    Ok(args.positional[0])
}

static WAITING: ClassSpec = ClassSpec {
    methods: &[
        Native {
            name: "__next__",
            func: waiting_next,
        },
        Native {
            name: "send",
            func: waiting_send,
        },
    ],
    ..ClassSpec::new("Waiting")
};

fn awaitable_await(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let wait = vm.receiver::<Awaitable>(args.positional[0], "__await__")?;
    let wait = wait.0.clone();
    waiting(vm, wait)
}

static AWAITABLE: ClassSpec = ClassSpec {
    methods: &[Native {
        name: "__await__",
        func: awaitable_await,
    }],
    ..ClassSpec::new("Wait")
};

fn wait(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.wait", 0, &["s"], 1, &[])?;
    let seconds = number(vm, values[0], "te.wait: s")?;
    if seconds.is_nan() {
        return Err(crate::convert::value_error(
            "te.wait: the time is not a number",
        ));
    }
    Ok(object(vm, "Wait", Awaitable(Wait::Seconds(seconds))))
}

fn next_frame(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te.next_frame", 0, &[], 0, &[])?;
    Ok(object(vm, "Wait", Awaitable(Wait::NextFrame)))
}

fn until(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.until", 0, &["fn"], 1, &[])?;
    let test = function(vm, values[0], "te.until: fn")?;
    Ok(object(vm, "Wait", Awaitable(Wait::Until(test))))
}

// ----- Timers -----

struct Timer(TimerId);

fn timer(vm: &mut Vm, args: &Args, function_name: &str, repeats: bool) -> VmResult<Value> {
    let values = args.bind(function_name, 0, &["s", "fn"], 2, &[])?;
    let seconds = number(vm, values[0], &format!("{function_name}: s"))?;
    let call = function(vm, values[1], &format!("{function_name}: fn"))?;
    let shared = &ctx(vm).shared;
    let timer = if repeats {
        time::every(shared, seconds, call)
    } else {
        time::after(shared, seconds, call)
    };
    Ok(object(vm, "Timer", Timer(timer.map_err(raise)?)))
}

fn after(vm: &mut Vm, args: Args) -> VmResult<Value> {
    timer(vm, &args, "te.after", false)
}

fn every(vm: &mut Vm, args: Args) -> VmResult<Value> {
    timer(vm, &args, "te.every", true)
}

fn timer_cancel(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Timer.cancel", 1, &[], 0, &[])?;
    let timer = vm.receiver::<Timer>(args.positional[0], "cancel")?.0;
    time::cancel_timer(&ctx(vm).shared, timer);
    Ok(Value::None)
}

static TIMER: ClassSpec = ClassSpec {
    methods: &[Native {
        name: "cancel",
        func: timer_cancel,
    }],
    ..ClassSpec::new("Timer")
};

// ----- Tasks -----

struct Task(TaskId);

fn spawn(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.spawn", 0, &["coro"], 1, &[])?;
    let coroutine = Obj::new(vm.to_host(values[0]));
    let shared = ctx(vm).shared.clone();
    let spawned = time::spawn(&shared, &mut TernHost::new(vm), coroutine);
    let task = spawned.map_err(|e| engine_error(vm, e))?;
    Ok(object(vm, "Task", Task(task)))
}

fn task_cancel(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Task.cancel", 1, &[], 0, &[])?;
    let task = vm.receiver::<Task>(args.positional[0], "cancel")?.0;
    let shared = ctx(vm).shared.clone();
    let cancelled = time::cancel_task(&shared, &mut TernHost::new(vm), task);
    cancelled.map_err(|e| engine_error(vm, e))?;
    Ok(Value::None)
}

fn task_done(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let task = vm.receiver::<Task>(args.positional[0], "done")?.0;
    Ok(Value::Bool(time::task_done(&ctx(vm).shared, task)))
}

static TASK: ClassSpec = ClassSpec {
    methods: &[Native {
        name: "cancel",
        func: task_cancel,
    }],
    properties: &[PropertySpec {
        get: Native {
            name: "done",
            func: task_done,
        },
        set: None,
    }],
    ..ClassSpec::new("Task")
};

// ----- Tweens -----

struct Tween(TweenId);

fn tween(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let names = &["obj", "prop", "to", "dur", "ease"];
    let values = args.bind("te.tween", 0, names, 4, &[])?;
    let property = string(vm, values[1], "te.tween: prop")?;
    let duration = number(vm, values[3], "te.tween: dur")?;
    let ease = crate::convert::optional_string(vm, values[4], "te.tween: ease")?;
    let target = Obj::new(vm.to_host(values[0]));
    let to = vm.to_host(values[2]);
    let to = to_arg(vm, to);
    let shared = ctx(vm).shared.clone();
    let started = time::tween(
        &shared,
        &mut TernHost::new(vm),
        target,
        &property,
        to,
        duration,
        ease.as_deref().unwrap_or("quad_out"),
    );
    let tween = started.map_err(|e| engine_error(vm, e))?;
    Ok(object(vm, "Tween", Tween(tween)))
}

fn tween_this(vm: &mut Vm, args: &Args) -> VmResult<TweenId> {
    Ok(vm.receiver::<Tween>(args.positional[0], "Tween")?.0)
}

fn tween_await(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let tween = tween_this(vm, &args)?;
    waiting(vm, Wait::Tween(tween))
}

fn tween_cancel(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Tween.cancel", 1, &[], 0, &[])?;
    let tween = tween_this(vm, &args)?;
    time::cancel_tween(&ctx(vm).shared, tween);
    Ok(Value::None)
}

fn tween_done(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let tween = tween_this(vm, &args)?;
    Ok(Value::Bool(time::tween_done(&ctx(vm).shared, tween)))
}

static TWEEN: ClassSpec = ClassSpec {
    methods: &[
        Native {
            name: "__await__",
            func: tween_await,
        },
        Native {
            name: "cancel",
            func: tween_cancel,
        },
    ],
    properties: &[PropertySpec {
        get: Native {
            name: "done",
            func: tween_done,
        },
        set: None,
    }],
    ..ClassSpec::new("Tween")
};

// ----- Signals -----

/// The payload of a signal: its place among what tasks wait for, and its connections in order. The
/// object keeps the functions alive, so that the collector sees them.
struct Signal {
    handle: Rc<SignalHandle>,
    slots: Vec<WeakHandle>,
}

fn new_signal(vm: &mut Vm) -> Signal {
    Signal {
        handle: time::new_signal(&ctx(vm).shared),
        slots: Vec::new(),
    }
}

/// A signal written in a class body is one per object.
fn bind_signal(vm: &mut Vm, _class_attribute: Value, _instance: Value) -> VmResult<Value> {
    let signal = new_signal(vm);
    Ok(object(vm, "Signal", signal))
}

/// Where a function is among the connections.
fn find_slot(vm: &mut Vm, signal: Value, function: &HostValue) -> VmResult<Option<usize>> {
    let slots = vm.receiver::<Signal>(signal, "Signal")?.slots.clone();
    for (at, slot) in slots.iter().enumerate() {
        let Some(slot) = vm.upgrade(slot) else {
            continue;
        };
        let equal = vm.are_equal(&HostValue::Object(slot), function);
        if equal.map_err(|e| vm.reraise(&e))? {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

fn connect(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Signal.connect", 1, &["fn"], 1, &[])?;
    let signal = args.positional[0];
    function(vm, values[0], "Signal.connect: fn")?;
    let slot = vm.to_host(values[0]);
    if find_slot(vm, signal, &slot)?.is_some() {
        return Ok(Value::None);
    }
    let owner = vm.to_host(signal);
    vm.keep(&owner, &slot).map_err(|e| vm.reraise(&e))?;
    let HostValue::Object(handle) = &slot else {
        return Err(type_error("Signal.connect: fn must be callable"));
    };
    let weak = vm.downgrade(handle);
    vm.receiver::<Signal>(signal, "connect")?.slots.push(weak);
    Ok(Value::None)
}

fn disconnect(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Signal.disconnect", 1, &["fn"], 1, &[])?;
    let signal = args.positional[0];
    let slot = vm.to_host(values[0]);
    let Some(at) = find_slot(vm, signal, &slot)? else {
        return Ok(Value::None);
    };
    let weak = vm
        .receiver::<Signal>(signal, "disconnect")?
        .slots
        .remove(at);
    if let Some(stored) = vm.upgrade(&weak) {
        let owner = vm.to_host(signal);
        vm.unkeep(&owner, &HostValue::Object(stored));
    }
    Ok(Value::None)
}

fn emit(vm: &mut Vm, args: Args) -> VmResult<Value> {
    if !args.keywords.is_empty() {
        return Err(type_error("Signal.emit() takes no keyword arguments"));
    }
    let signal = vm.receiver::<Signal>(args.positional[0], "emit")?;
    let (id, slots) = (signal.handle.id(), signal.slots.clone());
    // Those connected now: what connects or disconnects meanwhile counts from the next time. Held,
    // so that one that disconnects another does not free it.
    let slots: Vec<_> = slots.iter().filter_map(|slot| vm.upgrade(slot)).collect();
    let values = &args.positional[1..];
    for slot in slots {
        let function = vm.object_value(&slot);
        let result = vm.call_from_native(function, values)?;
        if matches!(result, Value::Obj(_)) {
            let result = vm.to_host(result);
            if vm.is_coroutine_value(&result) {
                vm.close(&result).map_err(engine_side).ok();
                return Err(type_error(
                    "a function connected to a signal must be a plain function, not an async one: \
                     start a coroutine with te.spawn()",
                ));
            }
        }
    }
    // By reference, so that whoever awaits gets the very objects.
    let values: Vec<Arg> = values
        .iter()
        .map(|&value| match vm.to_host(value) {
            object @ HostValue::Object(_) => Arg::Obj(Obj::new(object)),
            plain => to_arg(vm, plain),
        })
        .collect();
    time::emit(&ctx(vm).shared, id, &values);
    Ok(Value::None)
}

fn signal_await(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let signal = vm.receiver::<Signal>(args.positional[0], "__await__")?;
    let id = signal.handle.id();
    waiting(vm, Wait::Signal(id))
}

static SIGNAL: ClassSpec = ClassSpec {
    construct: Construct::Payload(|vm| Ok(Box::new(new_signal(vm)))),
    methods: &[
        Native {
            name: "connect",
            func: connect,
        },
        Native {
            name: "disconnect",
            func: disconnect,
        },
        Native {
            name: "emit",
            func: emit,
        },
        Native {
            name: "__await__",
            func: signal_await,
        },
    ],
    bind: Some(bind_signal),
    ..ClassSpec::new("Signal")
};

macro_rules! function {
    ($name:ident) => {
        Native {
            name: stringify!($name),
            func: $name,
        }
    };
}

static FUNCTIONS: [Native; 7] = [
    function!(wait),
    function!(next_frame),
    function!(until),
    function!(after),
    function!(every),
    function!(spawn),
    function!(tween),
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    functions(vm, te, &FUNCTIONS);
    define_class(vm, Some(te), &SIGNAL, None);
    for spec in [&AWAITABLE, &WAITING, &TIMER, &TASK, &TWEEN] {
        define_class(vm, None, spec, None);
    }
}
