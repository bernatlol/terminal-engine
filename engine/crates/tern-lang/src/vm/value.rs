//! The value representation: 16 bytes, immediate for `None`, booleans, integers, floats and native
//! functions; everything else is a handle into the [heap](super::heap).

use std::rc::Rc;

use super::Vm;
use super::error::VmResult;

/// A handle to an object of the heap. It stays valid while the object is reachable from the roots of
/// the garbage collector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjRef(pub(crate) u32);

#[derive(Clone, Copy, Debug, Default)]
pub enum Value {
    /// Not a Python value: an unbound variable, or a missing entry.
    #[default]
    Undefined,
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// A function written in Rust.
    Native(&'static Native),
    Obj(ObjRef),
}

impl Value {
    pub fn is_undefined(self) -> bool {
        matches!(self, Value::Undefined)
    }

    /// The `is` operator. Immediate values are identical when they are equal.
    pub fn identical(self, other: Value) -> bool {
        match (self, other) {
            (Value::None, Value::None) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
            (Value::Native(a), Value::Native(b)) => std::ptr::eq(a, b),
            (Value::Obj(a), Value::Obj(b)) => a == b,
            (Value::Undefined, Value::Undefined) => true,
            _ => false,
        }
    }
}

/// A native function or method. A method receives its object as the first argument.
#[derive(Debug)]
pub struct Native {
    pub name: &'static str,
    pub func: NativeFn,
}

pub type NativeFn = fn(&mut Vm, Args) -> VmResult<Value>;

/// The arguments of a native call. The values stay rooted while the function runs.
#[derive(Debug, Default)]
pub struct Args {
    pub positional: Vec<Value>,
    pub keywords: Vec<(Rc<str>, Value)>,
}
