//! The clock, timers, tasks, the awaitables, tweens and signals (`docs/API.md` §6).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use te_api::time::{self, SignalHandle, TaskId, TimerId, TweenId};
use te_api::{Arg, Obj, Wait};
use tern_lang::{
    Args, ClassSpec, Construct, HostValue, Native, PropertySpec, PyError, Value, Vm, VmResult,
    WeakHandle,
};

use crate::context::{ctx, define_class, functions, held, object};
use crate::convert::{engine_error, function, number, raise, string, type_error};
use crate::host::{TernHost, engine_side, to_arg};
use crate::reload;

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

/// A handle of `te.after` and `te.every`. The identifier is shared with what a reload notes, which
/// can make the handle stand for a timer that there was.
struct Timer(Rc<Cell<TimerId>>);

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
    let id = Rc::new(Cell::new(timer.map_err(raise)?));
    let callee = vm.to_host(values[1]);
    let handle = held(vm, "Timer", Timer(id.clone()));
    reload::timer(vm, &handle, id, &callee, seconds, repeats);
    Ok(vm.to_value(&handle))
}

fn after(vm: &mut Vm, args: Args) -> VmResult<Value> {
    timer(vm, &args, "te.after", false)
}

fn every(vm: &mut Vm, args: Args) -> VmResult<Value> {
    timer(vm, &args, "te.every", true)
}

fn timer_cancel(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Timer.cancel", 1, &[], 0, &[])?;
    let timer = vm.receiver::<Timer>(args.positional[0], "cancel")?.0.get();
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

/// The cell of the identifier of a timer, if this is its handle.
pub(crate) fn timer_cell(vm: &mut Vm, value: &HostValue) -> Option<Rc<Cell<TimerId>>> {
    let HostValue::Object(handle) = value else {
        return None;
    };
    let value = vm.object_value(handle);
    vm.payload::<Timer>(value).map(|timer| timer.0.clone())
}

/// As [`timer_cell`], for a task.
pub(crate) fn task_cell(vm: &mut Vm, value: &HostValue) -> Option<Rc<Cell<TaskId>>> {
    let HostValue::Object(handle) = value else {
        return None;
    };
    let value = vm.object_value(handle);
    vm.payload::<Task>(value).map(|task| task.0.clone())
}

// ----- Tasks -----

/// A handle of `te.spawn`, as [`Timer`].
struct Task(Rc<Cell<TaskId>>);

fn spawn(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.spawn", 0, &["coro"], 1, &[])?;
    let coroutine = Obj::new(vm.to_host(values[0]));
    let shared = ctx(vm).shared.clone();
    let started = crate::host::held(&coroutine);
    let spawned = time::spawn(&shared, &mut TernHost::new(vm), coroutine);
    let task = spawned.map_err(|e| engine_error(vm, e))?;
    let id = Rc::new(Cell::new(task));
    let handle = held(vm, "Task", Task(id.clone()));
    reload::task(vm, &handle, id, &started);
    Ok(vm.to_value(&handle))
}

fn task_cancel(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Task.cancel", 1, &[], 0, &[])?;
    let task = vm.receiver::<Task>(args.positional[0], "cancel")?.0.get();
    let shared = ctx(vm).shared.clone();
    let cancelled = time::cancel_task(&shared, &mut TernHost::new(vm), task);
    cancelled.map_err(|e| engine_error(vm, e))?;
    Ok(Value::None)
}

fn task_done(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let task = vm.receiver::<Task>(args.positional[0], "done")?.0.get();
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

/// The payload of a signal: its place among what tasks wait for, and which connections it has. The
/// functions are in a dictionary of the language that the signal object keeps, by the number of the
/// connection and so in their order: the collector sees them, and one is found and taken out
/// without going through the others.
struct Signal {
    handle: Rc<SignalHandle>,
    /// How many reloads had begun when it was made.
    born: u64,
    /// The dictionary, made by the first connection.
    functions: Option<WeakHandle>,
    /// The connections by the `hash` of their function, which tells most others apart without
    /// comparing them; `None` for those that cannot be hashed.
    by_hash: HashMap<Option<i64>, Vec<u64>>,
    /// Connections made, to number them.
    made: u64,
}

fn new_signal(vm: &mut Vm, born: u64) -> Signal {
    Signal {
        handle: time::new_signal(&ctx(vm).shared),
        born,
        functions: None,
        by_hash: HashMap::new(),
        made: 0,
    }
}

/// Of a signal object, how many reloads had begun when it was made; `None` for anything else.
pub(crate) fn signal_born(vm: &mut Vm, value: &HostValue) -> Option<u64> {
    let HostValue::Object(handle) = value else {
        return None;
    };
    let value = vm.object_value(handle);
    vm.payload::<Signal>(value).map(|signal| signal.born)
}

/// A signal written in a class body is one per object.
fn bind_signal(vm: &mut Vm, _class_attribute: Value, instance: Value) -> VmResult<Value> {
    let instance = vm.to_host(instance);
    let born = reload::born_for(vm, &instance);
    let signal = new_signal(vm, born);
    Ok(object(vm, "Signal", signal))
}

/// The dictionary of the functions of a signal, if it ever had one.
fn functions_of(vm: &mut Vm, signal: Value) -> VmResult<Option<HostValue>> {
    let weak = vm.receiver::<Signal>(signal, "Signal")?.functions.clone();
    Ok(weak
        .and_then(|weak| vm.upgrade(&weak))
        .map(HostValue::Object))
}

/// A method of a dictionary.
fn of_dict(vm: &mut Vm, dict: &HostValue, method: &str, args: &[HostValue]) -> VmResult<HostValue> {
    vm.invoke_method(dict, method, args)
        .map_err(|e| vm.reraise(&e))
}

/// The connection of a function, as its number and the hash it is filed under. It runs the
/// `__eq__` of the program, which may connect and disconnect meanwhile.
fn find_connection(
    vm: &mut Vm,
    signal: Value,
    function: &HostValue,
    hash: Option<i64>,
) -> VmResult<Option<(u64, Option<i64>)>> {
    let Some(functions) = functions_of(vm, signal)? else {
        return Ok(None);
    };
    let by_hash = &vm.receiver::<Signal>(signal, "Signal")?.by_hash;
    let filed = |key: Option<i64>| {
        by_hash
            .get(&key)
            .into_iter()
            .flatten()
            .map(move |&id| (id, key))
    };
    let mut candidates: Vec<(u64, Option<i64>)> = match hash {
        Some(_) => filed(hash).chain(filed(None)).collect(),
        // One without a hash may be equal to any.
        None => by_hash.keys().flat_map(|&key| filed(key)).collect(),
    };
    // The first connected first, as a list would be searched.
    candidates.sort_unstable_by_key(|&(id, _)| id);
    for (id, key) in candidates {
        let connected = of_dict(vm, &functions, "get", &[HostValue::Int(id as i64)])?;
        if matches!(connected, HostValue::None) {
            continue;
        }
        let equal = vm.are_equal(&connected, function);
        if equal.map_err(|e| vm.reraise(&e))? {
            return Ok(Some((id, key)));
        }
    }
    Ok(None)
}

fn connect(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Signal.connect", 1, &["fn"], 1, &[])?;
    let signal = args.positional[0];
    function(vm, values[0], "Signal.connect: fn")?;
    let slot = vm.to_host(values[0]);
    let born = vm.receiver::<Signal>(signal, "connect")?.born;
    let owner = vm.to_host(signal);
    if !reload::connecting(vm, &owner, born, &slot) {
        return Ok(Value::None);
    }
    let mut hash = ctx(vm).hash(vm, values[0])?;
    // While a body runs again the function, or its object, may give way to the old one afterwards,
    // and its hash with it: filed as one without a hash, it is still found.
    if reload::replaying(vm) {
        hash = None;
    }
    if find_connection(vm, signal, &slot, hash)?.is_some() {
        return Ok(Value::None);
    }
    let functions = match functions_of(vm, signal)? {
        Some(functions) => functions,
        None => {
            let functions = vm.new_dict_of(&[]).map_err(|e| vm.reraise(&e))?;
            let owner = vm.to_host(signal);
            vm.keep(&owner, &functions).map_err(|e| vm.reraise(&e))?;
            if let HostValue::Object(handle) = &functions {
                let weak = vm.downgrade(handle);
                vm.receiver::<Signal>(signal, "connect")?.functions = Some(weak);
            }
            functions
        }
    };
    let this = vm.receiver::<Signal>(signal, "connect")?;
    this.made += 1;
    let id = this.made;
    this.by_hash.entry(hash).or_default().push(id);
    ctx(vm).store(vm, &functions, HostValue::Int(id as i64), slot)?;
    Ok(Value::None)
}

fn disconnect(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Signal.disconnect", 1, &["fn"], 1, &[])?;
    let signal = args.positional[0];
    let slot = vm.to_host(values[0]);
    let hash = ctx(vm).hash(vm, values[0])?;
    let Some((id, key)) = find_connection(vm, signal, &slot, hash)? else {
        return Ok(Value::None);
    };
    let by_hash = &mut vm.receiver::<Signal>(signal, "disconnect")?.by_hash;
    if let Some(ids) = by_hash.get_mut(&key) {
        ids.retain(|&other| other != id);
        if ids.is_empty() {
            by_hash.remove(&key);
        }
    }
    if let Some(functions) = functions_of(vm, signal)? {
        // Comparing may have disconnected it already.
        let gone = [HostValue::Int(id as i64), HostValue::None];
        of_dict(vm, &functions, "pop", &gone)?;
    }
    Ok(Value::None)
}

fn emit(vm: &mut Vm, args: Args) -> VmResult<Value> {
    if !args.keywords.is_empty() {
        return Err(type_error("Signal.emit() takes no keyword arguments"));
    }
    let emitter = vm.receiver::<Signal>(args.positional[0], "emit")?;
    let (id, born) = (emitter.handle.id(), emitter.born);
    // A module body that runs again does not set off what the program has connected.
    if reload::replaying(vm) && born < reload::generation(vm) {
        return Ok(Value::None);
    }
    // Those connected now: what connects or disconnects meanwhile counts from the next time. Held,
    // so that one that disconnects another does not free it.
    let slots = functions_of(vm, args.positional[0])?
        .and_then(|functions| vm.dict_entries(&functions))
        .unwrap_or_default();
    let values = &args.positional[1..];
    for (_, slot) in slots {
        let function = vm.to_value(&slot);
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
    construct: Construct::Payload(|vm| {
        let born = reload::generation(vm);
        Ok(Box::new(new_signal(vm, born)))
    }),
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
