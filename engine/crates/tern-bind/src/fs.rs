//! `te.fs`, `te.save` and `te.load` (`docs/API.md` §12).

use te_api::fs::{self, Data, MAX_DEPTH};
use tern_lang::{Args, HostValue, ModuleSpec, Native, Value, Vm, VmResult};

use crate::context::{ctx, functions, module};
use crate::convert::{items, raise, string, text_value, type_error, value_error};

fn read_text(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.fs.read_text", 0, &["p"], 1, &[])?;
    let path = string(vm, values[0], "te.fs.read_text: p")?;
    let text = fs::read_text(&ctx(vm).shared, &path).map_err(raise)?;
    Ok(text_value(vm, &text))
}

fn write_text(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.fs.write_text", 0, &["p", "s"], 2, &[])?;
    let path = string(vm, values[0], "te.fs.write_text: p")?;
    let text = string(vm, values[1], "te.fs.write_text: s")?;
    fs::write_text(&ctx(vm).shared, &path, &text).map_err(raise)?;
    Ok(Value::None)
}

fn exists(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.fs.exists", 0, &["p"], 1, &[])?;
    let path = string(vm, values[0], "te.fs.exists: p")?;
    Ok(Value::Bool(
        fs::exists(&ctx(vm).shared, &path).map_err(raise)?,
    ))
}

fn list(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.fs.list", 0, &["p"], 1, &[])?;
    let path = string(vm, values[0], "te.fs.list: p")?;
    let names = fs::list(&ctx(vm).shared, &path).map_err(raise)?;
    let names: Vec<HostValue> = names.into_iter().map(HostValue::Str).collect();
    let list = vm.new_list(&names);
    Ok(vm.to_value(&list))
}

/// What `te.save` can keep: what JSON holds.
fn data(vm: &mut Vm, value: Value, depth: usize) -> VmResult<Data> {
    if depth > MAX_DEPTH {
        return Err(value_error("te.save: the value is nested too deeply"));
    }
    let held = vm.to_host(value);
    Ok(match held {
        HostValue::None => Data::None,
        HostValue::Bool(b) => Data::Bool(b),
        HostValue::Int(i) => Data::Int(i),
        HostValue::Float(f) => Data::Float(f),
        HostValue::Str(text) => Data::Str(text),
        HostValue::Object(_) => {
            if let Some(entries) = vm.dict_entries(&held) {
                let mut out = Vec::with_capacity(entries.len());
                for (key, value) in &entries {
                    let HostValue::Str(key) = key else {
                        return Err(type_error("te.save: the keys of a dict must be str"));
                    };
                    let value = vm.to_value(value);
                    out.push((key.clone(), data(vm, value, depth + 1)?));
                }
                Data::Dict(out)
            } else {
                let kind = vm.class_name(&held);
                if kind != "list" && kind != "tuple" {
                    return Err(type_error(format!(
                        "te.save: a {kind} cannot be saved (only None, bool, int, float, str, \
                         list, tuple and dict)"
                    )));
                }
                let items = items(vm, value)?;
                let mut out = Vec::with_capacity(items.len());
                for item in &items {
                    let item = vm.to_value(item);
                    out.push(data(vm, item, depth + 1)?);
                }
                Data::List(out)
            }
        }
    })
}

/// A saved value as a value of the script, held while the rest is made.
fn loaded(vm: &mut Vm, data: &Data) -> VmResult<HostValue> {
    Ok(match data {
        Data::None => HostValue::None,
        Data::Bool(b) => HostValue::Bool(*b),
        Data::Int(i) => HostValue::Int(*i),
        Data::Float(f) => HostValue::Float(*f),
        Data::Str(text) => HostValue::Str(text.clone()),
        Data::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(loaded(vm, item)?);
            }
            vm.new_list(&out)
        }
        Data::Dict(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (key, value) in entries {
                out.push((HostValue::Str(key.clone()), loaded(vm, value)?));
            }
            vm.new_dict_of(&out).map_err(|e| vm.reraise(&e))?
        }
    })
}

fn save(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.save", 0, &["key", "obj"], 2, &[])?;
    let key = string(vm, values[0], "te.save: key")?;
    let data = data(vm, values[1], 0)?;
    fs::save(&ctx(vm).shared, &key, &data).map_err(raise)?;
    Ok(Value::None)
}

fn load(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind("te.load", 0, &["key", "default"], 1, &[])?;
    let key = string(vm, values[0], "te.load: key")?;
    match fs::load(&ctx(vm).shared, &key).map_err(raise)? {
        Some(data) => {
            let value = loaded(vm, &data)?;
            Ok(vm.to_value(&value))
        }
        None if values[1].is_undefined() => Ok(Value::None),
        None => Ok(values[1]),
    }
}

macro_rules! function {
    ($name:ident) => {
        Native {
            name: stringify!($name),
            func: $name,
        }
    };
}

static FS_MODULE: ModuleSpec = ModuleSpec {
    name: "te.fs",
    functions: &[],
    computed: &[],
};

static FS_FUNCTIONS: [Native; 4] = [
    function!(read_text),
    function!(write_text),
    function!(exists),
    function!(list),
];

static FUNCTIONS: [Native; 2] = [function!(save), function!(load)];

pub(crate) fn register(vm: &mut Vm, te: &HostValue) {
    functions(vm, te, &FUNCTIONS);
    let fs = module(vm, &FS_MODULE);
    functions(vm, &fs, &FS_FUNCTIONS);
    vm.define_attribute(te, "fs", &fs);
}
