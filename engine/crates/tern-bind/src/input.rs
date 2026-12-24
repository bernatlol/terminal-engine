//! Keys, actions, the mouse, gamepads, typed text, the clipboard and the events that nodes get
//! (`docs/API.md` §5).

use std::rc::Rc;

use te_api::input::{self, InputEvent};
use tern_lang::{Args, ClassSpec, HostValue, Native, PropertySpec, Value, Vm, VmResult};

use crate::context::{ctx, define_class, functions, held, object};
use crate::convert::{items, raise, string, text_value, truth_or};

/// The object given to a node's `input`. It shares the event, so that `consume()` is seen.
pub(crate) fn event_object(vm: &mut Vm, event: Rc<InputEvent>) -> Value {
    object(vm, "Event", event)
}

/// A function of one name that answers yes or no. The parameter has the name of `docs/API.md`.
macro_rules! question {
    ($function:ident, $call:path, $what:literal, $skip:literal, $parameter:literal) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            let values = args.bind($what, $skip, &[$parameter], 1, &[])?;
            let name = string(vm, values[0], $what)?;
            Ok(Value::Bool($call(&ctx(vm).shared, &name).map_err(raise)?))
        }
    };
}

question!(key_down, input::key_down, "te.key_down", 0, "k");
question!(key_pressed, input::key_pressed, "te.key_pressed", 0, "k");
question!(key_released, input::key_released, "te.key_released", 0, "k");
question!(mouse_down, input::mouse_down, "te.mouse.down", 1, "b");
question!(
    mouse_pressed,
    input::mouse_pressed,
    "te.mouse.pressed",
    1,
    "b"
);
question!(
    mouse_released,
    input::mouse_released,
    "te.mouse.released",
    1,
    "b"
);

macro_rules! action {
    ($function:ident, $call:path, $what:literal) => {
        fn $function(vm: &mut Vm, args: Args) -> VmResult<Value> {
            let values = args.bind($what, 0, &["a"], 1, &[])?;
            let name = string(vm, values[0], $what)?;
            Ok(Value::Bool($call(&ctx(vm).shared, &name)))
        }
    };
}

action!(action_down, input::action_down, "te.action_down");
action!(action_pressed, input::action_pressed, "te.action_pressed");
action!(
    action_released,
    input::action_released,
    "te.action_released"
);

fn axis(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.axis", 0, &["neg", "pos"], 2, &[])?;
    let negative = string(vm, values[0], "te.axis: neg")?;
    let positive = string(vm, values[1], "te.axis: pos")?;
    let value = input::axis(&ctx(vm).shared, &negative, &positive).map_err(raise)?;
    Ok(Value::Float(value))
}

fn bind(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.bind", 0, &["action", "keys"], 2, &[])?;
    let action = string(vm, values[0], "te.bind: action")?;
    let keys = match vm.to_host(values[1]) {
        HostValue::Str(key) => vec![key],
        _ => {
            let mut keys = Vec::new();
            for key in items(vm, values[1])? {
                let key = vm.to_value(&key);
                keys.push(string(vm, key, "te.bind: each key")?);
            }
            keys
        }
    };
    input::bind(&ctx(vm).shared, &action, &keys).map_err(raise)?;
    crate::reload::binding(vm, &action, &keys);
    Ok(Value::None)
}

fn text_input(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te.text_input", 0, &[], 0, &[])?;
    let text = input::text_input(&ctx(vm).shared);
    Ok(text_value(vm, &text))
}

// ----- te.mouse -----

macro_rules! mouse_field {
    ($field:ident, $value:expr) => {
        PropertySpec {
            get: Native {
                name: stringify!($field),
                func: |vm, _| {
                    let mouse = input::mouse(&ctx(vm).shared);
                    Ok($value(mouse.$field))
                },
            },
            set: None,
        }
    };
}

fn cell(v: u16) -> Value {
    Value::Int(v.into())
}

fn capture(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.mouse.capture", 1, &["on"], 1, &[])?;
    let on = truth_or(vm, values[0], false)?;
    Ok(Value::Bool(input::mouse_capture(&ctx(vm).shared, on)))
}

static MOUSE: ClassSpec = ClassSpec {
    methods: &[
        Native {
            name: "down",
            func: mouse_down,
        },
        Native {
            name: "pressed",
            func: mouse_pressed,
        },
        Native {
            name: "released",
            func: mouse_released,
        },
        Native {
            name: "capture",
            func: capture,
        },
    ],
    properties: &[
        mouse_field!(x, Value::Float),
        mouse_field!(y, Value::Float),
        mouse_field!(col, cell),
        mouse_field!(row, cell),
        mouse_field!(dx, Value::Float),
        mouse_field!(dy, Value::Float),
        mouse_field!(wheel, Value::Int),
    ],
    ..ClassSpec::new("Mouse")
};

// ----- te.clipboard -----

fn clipboard_get(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te.clipboard.get", 1, &[], 0, &[])?;
    let text = input::clipboard_get(&ctx(vm).shared);
    Ok(text_value(vm, &text))
}

fn clipboard_set(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.clipboard.set", 1, &["s"], 1, &[])?;
    let text = string(vm, values[0], "te.clipboard.set: s")?;
    input::clipboard_set(&ctx(vm).shared, &text);
    Ok(Value::None)
}

static CLIPBOARD: ClassSpec = ClassSpec {
    methods: &[
        Native {
            name: "get",
            func: clipboard_get,
        },
        Native {
            name: "set",
            func: clipboard_set,
        },
    ],
    ..ClassSpec::new("Clipboard")
};

// ----- Gamepads -----

fn pad_axis(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Gamepad.axis", 1, &["name"], 1, &[])?;
    let name = string(vm, values[0], "Gamepad.axis: name")?;
    let value = input::gamepad_axis(&ctx(vm).shared, &name).map_err(raise)?;
    Ok(Value::Float(value))
}

fn pad_down(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("Gamepad.down", 1, &["btn"], 1, &[])?;
    let name = string(vm, values[0], "Gamepad.down: btn")?;
    let down = input::gamepad_down(&ctx(vm).shared, &name).map_err(raise)?;
    Ok(Value::Bool(down))
}

fn pad_rumble(vm: &mut Vm, _args: Args) -> VmResult<Value> {
    input::gamepad_rumble(&ctx(vm).shared);
    Ok(Value::None)
}

static GAMEPAD: ClassSpec = ClassSpec {
    methods: &[
        Native {
            name: "axis",
            func: pad_axis,
        },
        Native {
            name: "down",
            func: pad_down,
        },
        Native {
            name: "rumble",
            func: pad_rumble,
        },
    ],
    ..ClassSpec::new("Gamepad")
};

fn gamepads(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("te.gamepads", 0, &[], 0, &[])?;
    let count = input::gamepads(&ctx(vm).shared);
    let pads: Vec<HostValue> = (0..count).map(|_| held(vm, "Gamepad", ())).collect();
    let list = vm.new_list(&pads);
    Ok(vm.to_value(&list))
}

// ----- Events -----

fn event_this(vm: &mut Vm, args: &Args) -> VmResult<Rc<InputEvent>> {
    let event = vm.receiver::<Rc<InputEvent>>(args.positional[0], "Event")?;
    Ok(event.clone())
}

fn optional_text(vm: &mut Vm, text: Option<&str>) -> Value {
    text.map_or(Value::None, |text| text_value(vm, text))
}

macro_rules! event_field {
    ($name:literal, $value:expr) => {
        PropertySpec {
            get: Native {
                name: $name,
                func: |vm, args| {
                    let event = event_this(vm, &args)?;
                    let value: fn(&mut Vm, &InputEvent) -> Value = $value;
                    Ok(value(vm, &event))
                },
            },
            set: None,
        }
    };
}

fn consume(vm: &mut Vm, args: Args) -> VmResult<Value> {
    args.bind("Event.consume", 1, &[], 0, &[])?;
    event_this(vm, &args)?.consume();
    Ok(Value::None)
}

static EVENT: ClassSpec = ClassSpec {
    methods: &[Native {
        name: "consume",
        func: consume,
    }],
    properties: &[
        event_field!("type", |vm, e| text_value(vm, e.kind.name())),
        event_field!("key", |vm, e| optional_text(vm, e.key.as_deref())),
        event_field!("pressed", |_, e| e.pressed.map_or(Value::None, Value::Bool)),
        event_field!("x", |_, e| e.x.map_or(Value::None, Value::Float)),
        event_field!("y", |_, e| e.y.map_or(Value::None, Value::Float)),
        event_field!("col", |_, e| e.col.map_or(Value::None, cell)),
        event_field!("row", |_, e| e.row.map_or(Value::None, cell)),
        event_field!("button", |vm, e| optional_text(vm, e.button)),
        event_field!("wheel", |_, e| e.wheel.map_or(Value::None, Value::Int)),
        event_field!("text", |vm, e| optional_text(vm, e.text.as_deref())),
    ],
    ..ClassSpec::new("Event")
};

macro_rules! function {
    ($name:ident) => {
        Native {
            name: stringify!($name),
            func: $name,
        }
    };
}

static FUNCTIONS: [Native; 10] = [
    function!(key_down),
    function!(key_pressed),
    function!(key_released),
    function!(axis),
    function!(bind),
    function!(action_down),
    function!(action_pressed),
    function!(action_released),
    function!(text_input),
    function!(gamepads),
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    functions(vm, te, &FUNCTIONS);
    for spec in [&MOUSE, &CLIPBOARD, &GAMEPAD, &EVENT] {
        define_class(vm, None, spec, None);
    }
    for (name, class) in [("mouse", "Mouse"), ("clipboard", "Clipboard")] {
        let object = held(vm, class, ());
        vm.define_attribute(te, name, &object);
    }
}
