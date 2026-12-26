//! The module `te_tern` (`docs/API.md` §16): native plugins. It is what only Tern has, so it is not
//! in `te`.
//!
//! Whether a file may be loaded is decided by `te-api`, and how it is loaded and called is
//! `tern-plugin`'s; this turns values of scripts into those of plugins and back.

use te_api::permissions;
use te_api::{ApiError, ErrorKind as Failed, Interrupt};
use tern_lang::{
    Args, ClassSpec, ExcKind, HostValue, ModuleSpec, Native, PyError, Value, Vm, VmResult,
};
use tern_plugin::{ErrorKind, MAX_DEPTH, MAX_ITEMS, MAX_SIZE, Plugin, Value as Plain};

use crate::context::{ctx, define_class_in, object};
use crate::convert::{raise, string, type_error, value_error};

const LOAD: &str = "te_tern.load_plugin";

/// The payload of what `load_plugin` gives.
struct Loaded {
    name: String,
}

/// The payload of one function of a plugin.
struct Function {
    plugin: &'static Plugin,
    index: usize,
    /// `plugin.function`.
    name: String,
}

static MODULE: ModuleSpec = ModuleSpec {
    name: "te_tern",
    functions: &[Native {
        name: "load_plugin",
        func: load_plugin,
    }],
    computed: &[],
};

static PLUGIN: ClassSpec = ClassSpec {
    // The functions of the plugin are attributes of the object.
    dictionary: true,
    methods: &[Native {
        name: "__repr__",
        func: plugin_repr,
    }],
    ..ClassSpec::new("Plugin")
};

static FUNCTION: ClassSpec = ClassSpec {
    methods: &[
        Native {
            name: "__call__",
            func: call,
        },
        Native {
            name: "__repr__",
            func: function_repr,
        },
    ],
    ..ClassSpec::new("PluginFunction")
};

pub(crate) fn register(vm: &mut Vm) {
    let module = vm.register_module(&MODULE);
    for class in [&PLUGIN, &FUNCTION] {
        define_class_in(vm, "te_tern", Some(&module), class, None);
    }
}

fn load_plugin(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let values = args.bind(LOAD, 0, &["name"], 1, &[])?;
    let name = string(vm, values[0], "te_tern.load_plugin: name")?;
    // What the program has printed comes before a question about the plugin.
    vm.flush()?;
    let file = permissions::plugin(&ctx(vm).shared, LOAD, &name).map_err(refusal)?;
    // SAFETY: `permissions::plugin` gives a file only once the user has allowed it as it is, and
    // holds it until the library is loaded.
    let plugin = unsafe { tern_plugin::load(&file.load_path(), &file.sha256) }.map_err(|why| {
        PyError::new(
            ExcKind::ImportError,
            format!("{LOAD}: cannot load the plugin '{name}': {why}"),
        )
    })?;
    let loaded = object(vm, "Plugin", Loaded { name: name.clone() });
    let loaded = vm.to_host(loaded);
    for (index, function) in plugin.names().enumerate() {
        let callable = object(
            vm,
            "PluginFunction",
            Function {
                plugin,
                index,
                name: format!("{name}.{function}"),
            },
        );
        let callable = vm.to_host(callable);
        vm.set_attr(&loaded, function, &callable)
            .map_err(|e| vm.reraise(&e))?;
    }
    Ok(vm.to_value(&loaded))
}

/// Ctrl+C at the question stops the program as Ctrl+C does anywhere else: no `except` catches it.
fn refusal(error: ApiError) -> Box<PyError> {
    match error.kind {
        Failed::KeyboardInterrupt => PyError::interrupt(Interrupt::CtrlC.code()),
        _ => raise(error),
    }
}

fn plugin_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let name = vm
        .receiver::<Loaded>(args.positional[0], "Plugin")?
        .name
        .clone();
    Ok(crate::convert::text_value(vm, &format!("<plugin {name}>")))
}

fn function_repr(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let name = vm
        .receiver::<Function>(args.positional[0], "PluginFunction")?
        .name
        .clone();
    Ok(crate::convert::text_value(
        vm,
        &format!("<plugin function {name}>"),
    ))
}

/// How much more the arguments of one call may hold.
struct Left {
    items: usize,
    size: usize,
}

/// The value that a plugin gets for a value of the script.
fn plain(vm: &mut Vm, value: &HostValue, depth: usize, left: &mut Left) -> VmResult<Plain> {
    Ok(match value {
        HostValue::None => Plain::None,
        HostValue::Bool(b) => Plain::Bool(*b),
        HostValue::Int(i) => Plain::Int(*i),
        HostValue::Float(f) => Plain::Float(*f),
        HostValue::Str(text) => {
            left.size = left
                .size
                .checked_sub(text.len())
                .ok_or_else(|| value_error("a plugin takes up to 64 MB of text in one call"))?;
            Plain::Str(text.clone())
        }
        HostValue::Object(_) => {
            let class = vm.class_name(value);
            if class != "list" && class != "tuple" {
                return Err(type_error(format!(
                    "a plugin takes None, bool, int, float, str, and lists and tuples of them, \
                     not {class}"
                )));
            }
            if depth >= MAX_DEPTH {
                return Err(value_error(
                    "a plugin takes lists up to 32 deep, and none that holds itself",
                ));
            }
            let items = vm.items(value).map_err(|e| vm.reraise(&e))?;
            left.items = left
                .items
                .checked_sub(items.len())
                .ok_or_else(|| value_error("a plugin takes up to a million items in one call"))?;
            let mut list = Vec::with_capacity(items.len());
            for item in &items {
                list.push(plain(vm, item, depth + 1, left)?);
            }
            Plain::List(list)
        }
    })
}

/// The value of the script for what a plugin gave.
fn given(vm: &mut Vm, value: Plain) -> HostValue {
    match value {
        Plain::None => HostValue::None,
        Plain::Bool(b) => HostValue::Bool(b),
        Plain::Int(i) => HostValue::Int(i),
        Plain::Float(f) => HostValue::Float(f),
        Plain::Str(text) => HostValue::Str(text),
        // Tern has no bytes.
        Plain::Bytes(bytes) => {
            let items: Vec<HostValue> = bytes
                .into_iter()
                .map(|byte| HostValue::Int(byte.into()))
                .collect();
            vm.new_list(&items)
        }
        Plain::List(items) => {
            let items: Vec<HostValue> = items.into_iter().map(|item| given(vm, item)).collect();
            vm.new_list(&items)
        }
    }
}

fn call(vm: &mut Vm, args: Args) -> VmResult<Value> {
    let function = vm.receiver::<Function>(args.positional[0], "PluginFunction")?;
    let (plugin, index, name) = (function.plugin, function.index, function.name.clone());
    if !args.keywords.is_empty() {
        return Err(type_error(format!("{name}() takes no keyword arguments")));
    }
    let mut left = Left {
        items: MAX_ITEMS,
        size: MAX_SIZE,
    };
    let mut values = Vec::with_capacity(args.positional.len().saturating_sub(1));
    for &argument in &args.positional[1..] {
        let argument = vm.to_host(argument);
        values.push(plain(vm, &argument, 0, &mut left)?);
    }
    let result = plugin.call(index, &values).map_err(|e| {
        let kind = match e.kind {
            ErrorKind::Runtime => ExcKind::RuntimeError,
            ErrorKind::Value => ExcKind::ValueError,
            ErrorKind::Type => ExcKind::TypeError,
        };
        PyError::new(kind, format!("{name}: {}", e.message))
    })?;
    let result = given(vm, result);
    Ok(vm.to_value(&result))
}
