//! The standard library. A module is a list of native values, a source written in Tern, or both: the
//! source finds the native values as globals that are already set.

mod collections;
pub(super) mod files;
mod helpers;
mod json;
mod math;
mod os;
mod paths;
mod random;
mod re;
mod re_syntax;
mod sorted;
mod sys;
mod textwrap;
mod time;

pub(super) use collections::{
    COUNTER, DEFAULTDICT, DEQUE, ORDEREDDICT, counter_from, defaultdict_from, deque_from,
    is_dict_class_method, ordereddict_from,
};
pub(super) use files::open;
pub use files::{Access, EnvironmentHook, FileHook, Permission, PermissionHook};
pub(super) use files::{seal as seal_file, sealed as sealed_file};
pub use random::RandomState;
pub(super) use re::Compiled;
pub(super) use sys::Stream;

use super::Vm;
use super::error::VmResult;
use super::value::Value;

/// The values a module starts with.
pub type Attributes = Vec<(&'static str, Value)>;

/// One module of the standard library.
pub struct StdModule {
    pub name: &'static str,
    /// The part written in Tern.
    pub source: Option<&'static str>,
    pub setup: fn(&mut Vm) -> Attributes,
    /// What is done once the module is made.
    pub finish: fn(&mut Vm, Value) -> VmResult<()>,
}

fn nothing(_vm: &mut Vm) -> Attributes {
    Vec::new()
}

fn done(_vm: &mut Vm, _module: Value) -> VmResult<()> {
    Ok(())
}

macro_rules! module {
    ($name:literal, $setup:expr) => {
        StdModule {
            name: $name,
            source: None,
            setup: $setup,
            finish: done,
        }
    };
    ($name:literal, $setup:expr, tern $file:literal) => {
        StdModule {
            name: $name,
            source: Some(include_str!($file)),
            setup: $setup,
            finish: done,
        }
    };
}

static MODULES: &[StdModule] = &[
    module!("__future__", nothing, tern "future.tern"),
    module!("bisect", sorted::bisect),
    module!("collections", collections::setup),
    module!("copy", helpers::reflection, tern "copy.tern"),
    module!("dataclasses", helpers::reflection, tern "dataclasses.tern"),
    module!("enum", helpers::reflection, tern "enum.tern"),
    module!("functools", helpers::reflection, tern "functools.tern"),
    module!("heapq", sorted::heapq, tern "heapq.tern"),
    module!("itertools", nothing, tern "itertools.tern"),
    module!("json", json::setup, tern "json.tern"),
    module!("math", math::setup),
    StdModule {
        name: "os",
        source: None,
        setup: os::setup,
        finish: os::finish,
    },
    module!("random", random::setup, tern "random.tern"),
    module!("re", re::setup, tern "re.tern"),
    module!("string", nothing, tern "string.tern"),
    module!("sys", sys::setup),
    module!("textwrap", textwrap::setup, tern "textwrap.tern"),
    module!("time", time::setup),
    module!("typing", helpers::reflection, tern "typing.tern"),
];

/// The module of the standard library with this name.
pub(super) fn find(name: &str) -> Option<&'static StdModule> {
    MODULES.iter().find(|module| module.name == name)
}

/// The names that can be imported, for the completion of the prompt.
pub(super) fn names() -> impl Iterator<Item = &'static str> {
    MODULES
        .iter()
        .map(|module| module.name)
        .filter(|name| !name.starts_with('_'))
}

/// Native functions as attributes, by their names.
pub(super) fn natives(table: &'static [super::value::Native]) -> Attributes {
    table
        .iter()
        .map(|native| (native.name, Value::Native(native)))
        .collect()
}
