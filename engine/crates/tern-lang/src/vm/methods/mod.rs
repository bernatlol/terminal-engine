//! The methods of the built-in types: `"text".upper()`, `[].append(x)`, `{}.get(k)`...
//!
//! A method is a [`Native`] that receives its object as the first argument, so `str.upper(text)` and
//! `text.upper()` run the same function.

mod generator;
mod mapping;
mod number;
pub(super) mod object;
mod property;
mod sequence;
mod string;

pub(super) use sequence::tuple_slot;

use super::Vm;
use super::error::{VmResult, type_error};
use super::object::{Object, TypeId};
use super::stdlib;
use super::value::{Args, Native, Value};

/// A table of methods, searched by name.
macro_rules! methods {
    ($table:ident: $($name:literal => $func:path),* $(,)?) => {
        pub(super) static $table: &[$crate::vm::value::Native] = &[
            $($crate::vm::value::Native { name: $name, func: $func }),*
        ];
    };
}
pub(super) use methods;

/// The method `name` of a type.
pub(super) fn find_method(id: TypeId, name: &str) -> Option<&'static Native> {
    let own = method_table(id).iter().find(|native| native.name == name);
    match id {
        // The kinds of `dict` have the methods of `dict` too.
        TypeId::DefaultDict | TypeId::OrderedDict | TypeId::Counter => {
            own.or_else(|| find_method(TypeId::Dict, name))
        }
        _ => own,
    }
}

/// The methods of a type.
pub(super) fn method_table(id: TypeId) -> &'static [Native] {
    match id {
        TypeId::Str => string::STR,
        TypeId::List => sequence::LIST,
        TypeId::Tuple => sequence::TUPLE,
        TypeId::Range => sequence::RANGE,
        TypeId::Dict => mapping::DICT,
        TypeId::Deque => stdlib::DEQUE,
        TypeId::DefaultDict => stdlib::DEFAULTDICT,
        TypeId::OrderedDict => stdlib::ORDEREDDICT,
        TypeId::Counter => stdlib::COUNTER,
        TypeId::Set => mapping::SET,
        TypeId::FrozenSet => mapping::FROZENSET,
        TypeId::DictKeys | TypeId::DictItems => mapping::VIEW,
        TypeId::Int => number::INT,
        TypeId::Float => number::FLOAT,
        TypeId::Property => property::PROPERTY,
        TypeId::Generator => generator::GENERATOR,
        TypeId::Coroutine => generator::COROUTINE,
        TypeId::CoroutineWrapper => generator::WRAPPER,
        _ => &[],
    }
}

/// Methods that belong to the class, not to its instances: they do not receive an object.
pub(super) fn is_class_method(id: TypeId, name: &str) -> bool {
    match id {
        TypeId::DefaultDict | TypeId::OrderedDict | TypeId::Counter => {
            stdlib::is_dict_class_method(name)
        }
        _ => matches!(
            (id, name),
            (TypeId::Dict, "fromkeys") | (TypeId::Str, "maketrans")
        ),
    }
}

impl Vm {
    /// The receiver of a list method.
    pub(super) fn this_list(&self, args: &Args) -> VmResult<Value> {
        self.this_object(args, "list", |o| matches!(o, Object::List(_)))
    }

    pub(super) fn this_dict(&self, args: &Args) -> VmResult<Value> {
        self.this_object(args, "dict", |o| matches!(o, Object::Dict(_)))
    }

    fn this_object(
        &self,
        args: &Args,
        kind: &str,
        accepts: impl Fn(&Object) -> bool,
    ) -> VmResult<Value> {
        let this = args.get(0);
        match self.heap.object(this) {
            Some(object) if accepts(object) => Ok(this),
            _ => Err(type_error(format!(
                "descriptor requires a '{kind}' object but received '{}'",
                self.type_name(this)
            ))),
        }
    }
}
