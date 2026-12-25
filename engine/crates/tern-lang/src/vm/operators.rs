//! The operators on objects of classes: which special methods are asked, in which order, and what
//! their answers mean. The built-in types have no such methods to ask: on their side of an operator
//! the answer is always `NotImplemented`, and their own code runs when nobody else answers.

use crate::ast::{BinOp, CmpOp, UnaryOp};

use super::Vm;
use super::error::{ExcKind, VmResult, error, type_error, value_error};
use super::object::Object;
use super::special::Special;
use super::stdlib;
use super::value::Value;

/// The methods of a binary operator: the usual one, the one for the right operand and the one of
/// the augmented assignment.
fn binary_specials(op: BinOp) -> Option<(Special, Special, Special)> {
    use Special::*;
    Some(match op {
        BinOp::Add => (Add, RAdd, IAdd),
        BinOp::Sub => (Sub, RSub, ISub),
        BinOp::Mul => (Mul, RMul, IMul),
        BinOp::MatMul => (MatMul, RMatMul, IMatMul),
        BinOp::Div => (TrueDiv, RTrueDiv, ITrueDiv),
        BinOp::FloorDiv => (FloorDiv, RFloorDiv, IFloorDiv),
        BinOp::Mod => (Mod, RMod, IMod),
        BinOp::Pow => (Pow, RPow, IPow),
        // Tern has no methods for the operators on bits.
        BinOp::LShift | BinOp::RShift | BinOp::BitOr | BinOp::BitXor | BinOp::BitAnd => {
            return None;
        }
    })
}

/// The method of a comparison and the one it turns into for the other operand.
fn comparison_specials(op: CmpOp) -> Option<(Special, Special)> {
    use Special::*;
    Some(match op {
        CmpOp::Eq => (Eq, Eq),
        CmpOp::NotEq => (Ne, Ne),
        CmpOp::Lt => (Lt, Gt),
        CmpOp::LtE => (Le, Ge),
        CmpOp::Gt => (Gt, Lt),
        CmpOp::GtE => (Ge, Le),
        CmpOp::Is | CmpOp::IsNot | CmpOp::In | CmpOp::NotIn => return None,
    })
}

impl Vm {
    /// Whether the value is an object of a class, which may have special methods.
    pub(super) fn is_instance(&self, value: Value) -> bool {
        matches!(self.heap.object(value), Some(Object::Instance(_)))
    }

    /// Whether a named tuple on either side has a class that answers this comparison: the others
    /// compare as tuples. The right one is asked with the mirrored method.
    pub(super) fn compares_by_their_class(&self, op: CmpOp, a: Value, b: Value) -> bool {
        comparison_specials(op).is_some_and(|(forward, reflected)| {
            self.named_override(a, forward).is_some()
                || self.named_override(b, reflected).is_some()
                // `!=` of tuples does not ask `__eq__`, so it may not go the way of `==`.
                || op == CmpOp::NotEq && self.compares_by_their_class(CmpOp::Eq, a, b)
        })
    }

    /// What `tuple.__eq__`, `__lt__` and the like give; `None` unless both are tuples.
    pub(super) fn tuple_comparison(
        &mut self,
        special: Special,
        object: Value,
        other: Value,
    ) -> VmResult<Option<Value>> {
        if !matches!(self.heap.object(object), Some(Object::Tuple(_)))
            || !matches!(self.heap.object(other), Some(Object::Tuple(_)))
        {
            return Ok(None);
        }
        let op = match special {
            Special::Eq | Special::Ne => {
                let equal = object.identical(other) || self.contents_equal_to(object, other)?;
                return Ok(Some(Value::Bool(equal == (special == Special::Eq))));
            }
            Special::Lt => CmpOp::Lt,
            Special::Le => CmpOp::LtE,
            Special::Gt => CmpOp::Gt,
            Special::Ge => CmpOp::GtE,
            _ => return Ok(None),
        };
        self.order_sequences(op, object, other)
    }

    fn is_not_implemented(&self, value: Value) -> bool {
        value.identical(self.not_implemented)
    }

    /// Calls a special method and gives its answer, unless it is `NotImplemented`.
    /// `modulus` is the third argument of `pow()`, which only `__pow__` and `__rpow__` get.
    fn answer(
        &mut self,
        object: Value,
        method: Value,
        other: Value,
        modulus: Option<Value>,
    ) -> VmResult<Option<Value>> {
        let result = match modulus {
            Some(modulus) => self.call_special(object, method, &[other, modulus])?,
            None => self.call_special(object, method, &[other])?,
        };
        Ok((!self.is_not_implemented(result)).then_some(result))
    }

    /// `a op b` by the special methods of the two; `None` when none of them answers.
    pub(super) fn special_binary(
        &mut self,
        op: BinOp,
        a: Value,
        b: Value,
        inplace: bool,
    ) -> VmResult<Option<Value>> {
        let Some((forward, reflected, augmented)) = binary_specials(op) else {
            return match op {
                BinOp::BitOr => self.union_of_forms(a, b),
                _ => Ok(None),
            };
        };
        // The methods can run code that drops the operands from wherever they were.
        let roots = self.root_all(&[a, b]);
        let result = self.ask_binary(a, b, forward, reflected, inplace.then_some(augmented), None);
        self.roots.truncate(roots);
        result
    }

    /// `|` of the forms of `typing`, such as `Optional[int] | None`, which their class answers
    /// for in `__tern_or__`.
    fn union_of_forms(&mut self, a: Value, b: Value) -> VmResult<Option<Value>> {
        let Some(symbol) = self.symbols.lookup("__tern_or__") else {
            return Ok(None);
        };
        for (object, other, reflected) in [(a, b, false), (b, a, true)] {
            let method = self
                .instance_class(object)
                .and_then(|class| self.class_lookup(class, symbol));
            if let Some(method) = method {
                let roots = self.root_all(&[a, b, method]);
                let result = self.call_value(method, &[object, other, Value::Bool(reflected)]);
                self.roots.truncate(roots);
                let result = result?;
                return Ok((!self.is_not_implemented(result)).then_some(result));
            }
        }
        Ok(None)
    }

    /// `int | None`: the union of two classes, or of a class and `None`, which `typing` makes.
    pub(super) fn union_of_classes(&mut self, a: Value, b: Value) -> VmResult<Option<Value>> {
        let class = |value| matches!(self.heap.object(value), Some(Object::Class(_)));
        let (left, right) = (class(a), class(b));
        let unites = (left || matches!(a, Value::None)) && (right || matches!(b, Value::None));
        if !unites || !(left || right) {
            return Ok(None);
        }
        let roots = self.root_all(&[a, b]);
        let members = self.tuple(vec![a, b]);
        let union = self.call_typing("_union", &[members]);
        self.roots.truncate(roots);
        union.map(Some)
    }

    /// Calls a function of `typing`, which makes what the built-in classes give when they are
    /// joined or subscripted in annotations.
    pub(super) fn call_typing(&mut self, name: &str, arguments: &[Value]) -> VmResult<Value> {
        let typing = stdlib::find("typing").expect("it is in the library");
        let roots = self.root_all(arguments);
        let result = self.library_module(typing).and_then(|module| {
            self.roots.push(module);
            let function = self.get_attribute(module, name)?;
            self.roots.push(function);
            self.call_value(function, arguments)
        });
        self.roots.truncate(roots);
        result
    }

    /// `pow(a, b, modulus)` by the special methods of `a` and `b`, asked as for `a ** b`. The
    /// modulus is never asked, as CPython does with classes.
    pub(super) fn special_power(
        &mut self,
        a: Value,
        b: Value,
        modulus: Value,
    ) -> VmResult<Option<Value>> {
        let roots = self.root_all(&[a, b, modulus]);
        let result = self.ask_binary(a, b, Special::Pow, Special::RPow, None, Some(modulus));
        self.roots.truncate(roots);
        result
    }

    fn ask_binary(
        &mut self,
        a: Value,
        b: Value,
        forward: Special,
        reflected: Special,
        augmented: Option<Special>,
        modulus: Option<Value>,
    ) -> VmResult<Option<Value>> {
        if let Some(augmented) = augmented
            && let Some(method) = self.special(a, augmented)
            && let Some(result) = self.answer(a, method, b, None)?
        {
            return Ok(Some(result));
        }
        let (class_a, class_b) = (self.class_of(a), self.class_of(b));
        let left = self.special(a, forward);
        let right = match class_a == class_b {
            true => None,
            false => self.special(b, reflected),
        };
        // The right operand goes first when its class derives from that of the left one and
        // does the reflected operation its own way.
        let right_first = right.is_some_and(|right| {
            self.is_subclass(class_b, class_a)
                && !self
                    .special(a, reflected)
                    .is_some_and(|inherited| inherited.identical(right))
        });
        self.roots.extend(left.into_iter().chain(right));
        let mut asked = [(a, left, b), (b, right, a)];
        if right_first {
            asked.swap(0, 1);
        }
        for (object, method, other) in asked {
            if let Some(method) = method
                && let Some(result) = self.answer(object, method, other, modulus)?
            {
                return Ok(Some(result));
            }
        }
        Ok(None)
    }

    /// A comparison where one side at least is an object: what the method that answers returns,
    /// which need not be a boolean.
    pub(super) fn rich_compare(&mut self, op: CmpOp, a: Value, b: Value) -> VmResult<Value> {
        let Some((forward, reflected)) = comparison_specials(op) else {
            return Ok(Value::Bool(a.identical(b) == (op == CmpOp::Is)));
        };
        let (class_a, class_b) = (self.class_of(a), self.class_of(b));
        let mut asked = [(a, forward, b), (b, reflected, a)];
        if class_a != class_b && self.is_subclass(class_b, class_a) {
            asked.swap(0, 1);
        }
        let roots = self.root_all(&[a, b]);
        let mut answer = Ok(None);
        for (object, special, other) in asked {
            answer = self.ask_comparison(object, special, other);
            if !matches!(answer, Ok(None)) {
                break;
            }
        }
        self.roots.truncate(roots);
        if let Some(result) = answer? {
            return Ok(result);
        }
        // The members of an `IntEnum` compare as the integers they are.
        let (x, y) = (self.unwrap_int(a), self.unwrap_int(b));
        if !x.identical(a) || !y.identical(b) {
            return self.compare_value(op, x, y);
        }
        match op {
            CmpOp::Eq => Ok(Value::Bool(a.identical(b))),
            CmpOp::NotEq => Ok(Value::Bool(!a.identical(b))),
            _ => Err(self.not_orderable(a, b, op)),
        }
    }

    fn ask_comparison(
        &mut self,
        object: Value,
        special: Special,
        other: Value,
    ) -> VmResult<Option<Value>> {
        if let Some(method) = self.special(object, special) {
            return self.answer(object, method, other, None);
        }
        if matches!(self.heap.object(object), Some(Object::Tuple(_))) {
            return self.tuple_comparison(special, object, other);
        }
        // Without a `__ne__` of its own, an object with `__eq__` is unequal when that says no.
        if special == Special::Ne
            && let Some(method) = self.special(object, Special::Eq)
            && let Some(equal) = self.answer(object, method, other, None)?
        {
            return Ok(Some(Value::Bool(!self.truthy(equal)?)));
        }
        Ok(None)
    }

    /// The truth of an object: `__bool__`, else `__len__`, else true.
    pub(super) fn instance_truth(&mut self, value: Value) -> VmResult<bool> {
        if let Some(method) = self.special(value, Special::Bool) {
            return match self.call_special(value, method, &[])? {
                Value::Bool(truth) => Ok(truth),
                other => Err(type_error(format!(
                    "__bool__ should return bool, returned {}",
                    self.type_name(other)
                ))),
            };
        }
        match self.special(value, Special::Len) {
            Some(_) => Ok(self.length_of(value)? != 0),
            None => Ok(self.int_value(value) != Some(0)),
        }
    }

    /// `len()` of an object, through its `__len__`.
    pub(super) fn instance_length(&mut self, value: Value) -> VmResult<u64> {
        let Some(method) = self.special(value, Special::Len) else {
            return Err(type_error(format!(
                "object of type '{}' has no len()",
                self.type_name(value)
            )));
        };
        let result = self.call_special(value, method, &[])?;
        let length = self.index_arg(result)?;
        u64::try_from(length).map_err(|_| value_error("__len__() should return >= 0"))
    }

    /// `-x`, `+x` and `abs(x)` of an object; `None` when its class does not do it.
    pub(super) fn special_unary(
        &mut self,
        value: Value,
        special: Special,
    ) -> VmResult<Option<Value>> {
        match self.special(value, special) {
            Some(method) => self.call_special(value, method, &[]).map(Some),
            None => Ok(None),
        }
    }

    pub(super) fn unary_special(op: UnaryOp) -> Option<Special> {
        match op {
            UnaryOp::Neg => Some(Special::Neg),
            UnaryOp::Pos => Some(Special::Pos),
            UnaryOp::Invert | UnaryOp::Not => None,
        }
    }

    /// `object[index]` of an object of a class.
    pub(super) fn instance_get_item(&mut self, object: Value, index: Value) -> VmResult<Value> {
        match self.special(object, Special::GetItem) {
            Some(method) => self.call_special(object, method, &[index]),
            None => Err(type_error(format!(
                "'{}' object is not subscriptable",
                self.type_name(object)
            ))),
        }
    }

    /// `object[index] = value`.
    pub(super) fn instance_set_item(
        &mut self,
        object: Value,
        index: Value,
        value: Value,
    ) -> VmResult<()> {
        let Some(method) = self.special(object, Special::SetItem) else {
            return Err(match self.special(object, Special::DelItem) {
                Some(_) => error(ExcKind::AttributeError, "__setitem__"),
                None => type_error(format!(
                    "'{}' object does not support item assignment",
                    self.type_name(object)
                )),
            });
        };
        self.call_special(object, method, &[index, value])?;
        Ok(())
    }

    /// `del object[index]`.
    pub(super) fn instance_delete_item(&mut self, object: Value, index: Value) -> VmResult<()> {
        let Some(method) = self.special(object, Special::DelItem) else {
            return Err(match self.special(object, Special::SetItem) {
                Some(_) => error(ExcKind::AttributeError, "__delitem__"),
                None => type_error(format!(
                    "'{}' object doesn't support item deletion",
                    self.type_name(object)
                )),
            });
        };
        self.call_special(object, method, &[index])?;
        Ok(())
    }
}
