//! The special methods: the names the machine itself looks for in classes.
//!
//! They are looked up in the class of a value and its ancestors, never among the attributes of an
//! instance, and only classes of the program have them: what the built-in types do is native code.

use super::Vm;
use super::class::Symbol;
use super::object::Object;
use super::value::{ObjRef, Value};

macro_rules! specials {
    ($($special:ident = $name:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Special { $($special),* }

        pub(super) const SPECIAL_NAMES: &[&str] = &[$($name),*];
    };
}

specials! {
    Init = "__init__",
    InitSubclass = "__init_subclass__",
    GetAttr = "__getattr__",
    SetAttr = "__setattr__",
    DelAttr = "__delattr__",
    Call = "__call__",
    Repr = "__repr__",
    Str = "__str__",
    Format = "__format__",
    Eq = "__eq__",
    Ne = "__ne__",
    Lt = "__lt__",
    Le = "__le__",
    Gt = "__gt__",
    Ge = "__ge__",
    Hash = "__hash__",
    Bool = "__bool__",
    Len = "__len__",
    GetItem = "__getitem__",
    SetItem = "__setitem__",
    DelItem = "__delitem__",
    Contains = "__contains__",
    Iter = "__iter__",
    Next = "__next__",
    Enter = "__enter__",
    Exit = "__exit__",
    AEnter = "__aenter__",
    AExit = "__aexit__",
    Await = "__await__",
    AIter = "__aiter__",
    ANext = "__anext__",
    Neg = "__neg__",
    Pos = "__pos__",
    Abs = "__abs__",
    Add = "__add__",
    Sub = "__sub__",
    Mul = "__mul__",
    MatMul = "__matmul__",
    TrueDiv = "__truediv__",
    FloorDiv = "__floordiv__",
    Mod = "__mod__",
    Pow = "__pow__",
    RAdd = "__radd__",
    RSub = "__rsub__",
    RMul = "__rmul__",
    RMatMul = "__rmatmul__",
    RTrueDiv = "__rtruediv__",
    RFloorDiv = "__rfloordiv__",
    RMod = "__rmod__",
    RPow = "__rpow__",
    IAdd = "__iadd__",
    ISub = "__isub__",
    IMul = "__imul__",
    IMatMul = "__imatmul__",
    ITrueDiv = "__itruediv__",
    IFloorDiv = "__ifloordiv__",
    IMod = "__imod__",
    IPow = "__ipow__",
}

impl Vm {
    /// What a class or one of its ancestors defines under a name.
    pub(super) fn class_lookup(&self, class: ObjRef, name: Symbol) -> Option<Value> {
        self.class(class)
            .mro
            .iter()
            .find_map(|&ancestor| self.class(ancestor).attrs.get(name))
    }

    /// A special method of a class, as it is in the class.
    pub(super) fn class_special(&self, class: ObjRef, special: Special) -> Option<Value> {
        self.class_lookup(class, self.special_names[special as usize])
    }

    /// The class of a value that is an instance of a class: an object, a named tuple or a class
    /// that has a class of its own.
    pub(super) fn instance_class(&self, value: Value) -> Option<ObjRef> {
        match self.heap.object(value) {
            Some(Object::Instance(instance)) => Some(instance.class),
            Some(Object::Tuple(tuple)) => tuple.class,
            Some(Object::Class(class)) => class.meta,
            _ => None,
        }
    }

    /// A special method that the class of a value has.
    pub(super) fn special(&self, value: Value, special: Special) -> Option<Value> {
        self.class_special(self.instance_class(value)?, special)
    }

    /// What the class of a named tuple defines in place of what tuples do.
    pub(super) fn named_override(&self, value: Value, special: Special) -> Option<Value> {
        match self.heap.object(value) {
            Some(Object::Tuple(tuple)) => self.class_special(tuple.class?, special),
            _ => None,
        }
    }

    /// Whether the class of a named tuple defines any of these.
    pub(super) fn overrides_any(&self, value: Value, specials: &[Special]) -> bool {
        specials
            .iter()
            .any(|&special| self.named_override(value, special).is_some())
    }

    /// Calls a special method that [`Vm::special`] found for `object`. The caller keeps the
    /// object and the arguments rooted if it needs them afterwards.
    pub(super) fn call_special(
        &mut self,
        object: Value,
        method: Value,
        args: &[Value],
    ) -> super::VmResult<Value> {
        let class = self.class_of(object);
        let roots = self.roots.len();
        self.roots.push(object);
        self.roots.extend_from_slice(args);
        let result = self
            .bind_member(method, object, class)
            .and_then(|(callable, receiver)| self.call_with(callable, receiver, args, &[]));
        self.roots.truncate(roots);
        result
    }
}
