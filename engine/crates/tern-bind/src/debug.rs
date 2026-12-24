//! `te.debug` (`docs/API.md` §13).

use te_api::debug;
use tern_lang::{Args, HostValue, ModuleSpec, Native, Value, Vm, VmResult};

use crate::context::{ctx, functions, module};
use crate::convert::{color, raise, string, truth_or, type_error, vec3};

fn overlay(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.debug.overlay", 0, &["on"], 0, &[])?;
    let on = truth_or(vm, values[0], true)?;
    debug::overlay_on(&ctx(vm).shared, on);
    Ok(Value::None)
}

fn str_of(vm: &mut Vm, value: Value) -> VmResult<String> {
    let held = vm.to_host(value);
    match held {
        HostValue::Str(text) => Ok(text),
        held => vm.str(&held).map_err(|e| vm.reraise(&e)),
    }
}

fn log(vm: &mut Vm, args: Args) -> VmResult<Value> {
    if !args.keywords.is_empty() {
        return Err(type_error("te.debug.log() takes no keyword arguments"));
    }
    let mut words = Vec::with_capacity(args.positional.len());
    for &value in &args.positional {
        words.push(str_of(vm, value)?);
    }
    debug::log(&ctx(vm).shared, &words.join(" "));
    Ok(Value::None)
}

fn draw_line3d(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.debug.draw_line3d", 0, &["a", "b", "c"], 3, &[])?;
    let a = vec3(vm, values[0], "te.debug.draw_line3d: a")?;
    let b = vec3(vm, values[1], "te.debug.draw_line3d: b")?;
    let c = color(vm, values[2], "te.debug.draw_line3d: c")?;
    debug::draw_line3d(&ctx(vm).shared, a, b, c).map_err(raise)?;
    Ok(Value::None)
}

fn watch(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.debug.watch", 0, &["name", "value"], 2, &[])?;
    let name = string(vm, values[0], "te.debug.watch: name")?;
    let value = str_of(vm, values[1])?;
    debug::watch(&ctx(vm).shared, &name, &value);
    Ok(Value::None)
}

fn snapshot(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.debug.snapshot", 0, &["path"], 1, &[])?;
    let path = string(vm, values[0], "te.debug.snapshot: path")?;
    debug::snapshot(&ctx(vm).shared, &path).map_err(raise)?;
    Ok(Value::None)
}

macro_rules! function {
    ($name:ident) => {
        Native {
            name: stringify!($name),
            func: $name,
        }
    };
}

static DEBUG_MODULE: ModuleSpec = ModuleSpec {
    name: "te.debug",
    functions: &[],
    computed: &[],
};

static FUNCTIONS: [Native; 5] = [
    function!(overlay),
    function!(log),
    function!(draw_line3d),
    function!(watch),
    function!(snapshot),
];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    let debug = module(vm, &DEBUG_MODULE);
    functions(vm, &debug, &FUNCTIONS);
    vm.define_attribute(te, "debug", &debug);
}
