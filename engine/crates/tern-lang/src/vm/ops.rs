//! Operators: arithmetic, comparisons, containment and truth.

use std::cmp::Ordering;

use crate::ast::{BinOp, CmpOp, UnaryOp};

use super::Vm;
use super::containers::{joined, reserve};
use super::dict::DictKind;
use super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::hash::int_equals_float;
use super::object::{Object, PyStr, ViewKind};
use super::special::Special;
use super::value::Value;

/// Deepest nesting of containers that comparing, hashing or printing them follows. Each level uses
/// the Rust stack, so deeper ones raise `RecursionError` instead of overflowing it.
pub(super) const DEPTH_LIMIT: u32 = 1000;
/// Longest text or sequence that one operation builds: it fails instead of exhausting the memory.
pub(super) const MAX_LENGTH: usize = 1 << 28;

/// Fails when something of this length would be too big to build.
pub(super) fn check_length(length: usize) -> VmResult<()> {
    if length > MAX_LENGTH {
        return Err(error(ExcKind::MemoryError, "the result would be too long"));
    }
    Ok(())
}

pub(super) fn too_deep() -> Box<super::PyError> {
    error(ExcKind::RecursionError, "maximum recursion depth exceeded")
}

fn zero_division() -> Box<super::PyError> {
    error(ExcKind::ZeroDivisionError, "division by zero")
}

/// A number as the operators see it: `bool` is an `int`.
#[derive(Clone, Copy)]
pub(super) enum Num {
    Int(i64),
    Float(f64),
}

pub(super) fn number(value: Value) -> Option<Num> {
    match value {
        Value::Int(i) => Some(Num::Int(i)),
        Value::Bool(b) => Some(Num::Int(i64::from(b))),
        Value::Float(f) => Some(Num::Float(f)),
        _ => None,
    }
}

impl Num {
    fn float(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(f) => f,
        }
    }
}

fn floor_div(a: i64, b: i64) -> VmResult<i64> {
    if b == 0 {
        return Err(zero_division());
    }
    let q = a.checked_div(b).ok_or_else(overflow)?;
    Ok(if a % b != 0 && (a < 0) != (b < 0) {
        q - 1
    } else {
        q
    })
}

fn modulo(a: i64, b: i64) -> VmResult<i64> {
    if b == 0 {
        return Err(zero_division());
    }
    // `i64::MIN % -1` overflows in the hardware, but its result is 0.
    let r = a.checked_rem(b).unwrap_or(0);
    Ok(if r != 0 && (r < 0) != (b < 0) {
        r + b
    } else {
        r
    })
}

/// `int / int` rounded once, to the nearest float with ties to even, as CPython does.
fn true_divide(a: i64, b: i64) -> f64 {
    // Up to 2^53 both are exact floats and the hardware rounds correctly.
    const EXACT: u64 = 1 << 53;
    let (x, y) = (a.unsigned_abs(), b.unsigned_abs());
    if x <= EXACT && y <= EXACT {
        return a as f64 / b as f64;
    }
    // A quotient of 55 or 56 bits: the mantissa, a bit to round by and a last bit that
    // remembers whether something was left over.
    let bits = |n: u64| 64 - n.leading_zeros() as i32;
    let shift = 55 - (bits(x) - bits(y));
    let (numerator, denominator) = if shift >= 0 {
        (u128::from(x) << shift, u128::from(y))
    } else {
        (u128::from(x), u128::from(y) << -shift)
    };
    let left_over = u128::from(numerator % denominator != 0);
    let quotient = (numerator / denominator) | left_over;
    let result = quotient as f64 * 2f64.powi(-shift);
    if (a < 0) != (b < 0) { -result } else { result }
}

/// CPython's `float_divmod`.
pub(super) fn float_divmod(a: f64, b: f64) -> VmResult<(f64, f64)> {
    if b == 0.0 {
        return Err(zero_division());
    }
    let mut remainder = a % b;
    let mut div = (a - remainder) / b;
    if remainder != 0.0 {
        if (b < 0.0) != (remainder < 0.0) {
            remainder += b;
            div -= 1.0;
        }
    } else {
        remainder = 0f64.copysign(b);
    }
    let floor = if div != 0.0 {
        let mut floor = div.floor();
        if div - floor > 0.5 {
            floor += 1.0;
        }
        floor
    } else {
        0f64.copysign(a / b)
    };
    Ok((floor, remainder))
}

fn int_pow(base: i64, exponent: i64) -> VmResult<Value> {
    if exponent < 0 {
        if base == 0 {
            return Err(error(
                ExcKind::ZeroDivisionError,
                "zero to a negative power",
            ));
        }
        return Ok(Value::Float((base as f64).powf(exponent as f64)));
    }
    let result = match base {
        0 => i64::from(exponent == 0),
        1 => 1,
        -1 => {
            if exponent % 2 == 0 {
                1
            } else {
                -1
            }
        }
        _ => u32::try_from(exponent)
            .ok()
            .and_then(|e| base.checked_pow(e))
            .ok_or_else(overflow)?,
    };
    Ok(Value::Int(result))
}

fn float_pow(base: f64, exponent: f64) -> VmResult<Value> {
    if base == 0.0 && exponent < 0.0 {
        return Err(error(
            ExcKind::ZeroDivisionError,
            "zero to a negative power",
        ));
    }
    if base < 0.0 && exponent.fract() != 0.0 && exponent.is_finite() {
        // CPython answers with a complex number, which Tern does not have.
        return Err(value_error(
            "negative number cannot be raised to a fractional power",
        ));
    }
    let result = base.powf(exponent);
    if result.is_infinite() && base.is_finite() && exponent.is_finite() {
        // The text of the C library, which differs between systems.
        let text = if cfg!(windows) {
            "(34, 'Result too large')"
        } else {
            "(34, 'Numerical result out of range')"
        };
        return Err(error(ExcKind::OverflowError, text));
    }
    Ok(Value::Float(result))
}

fn arithmetic(op: BinOp, a: Num, b: Num) -> Option<VmResult<Value>> {
    let ints = match (a, b) {
        (Num::Int(a), Num::Int(b)) => Some((a, b)),
        _ => None,
    };
    let checked = |r: Option<i64>| r.map(Value::Int).ok_or_else(overflow);
    Some(match (op, ints) {
        (BinOp::Add, Some((a, b))) => checked(a.checked_add(b)),
        (BinOp::Sub, Some((a, b))) => checked(a.checked_sub(b)),
        (BinOp::Mul, Some((a, b))) => checked(a.checked_mul(b)),
        (BinOp::FloorDiv, Some((a, b))) => floor_div(a, b).map(Value::Int),
        (BinOp::Mod, Some((a, b))) => modulo(a, b).map(Value::Int),
        (BinOp::Pow, Some((a, b))) => int_pow(a, b),
        (BinOp::Div, Some((a, b))) => {
            if b == 0 {
                Err(zero_division())
            } else {
                Ok(Value::Float(true_divide(a, b)))
            }
        }
        (BinOp::LShift, Some((a, b))) => {
            if b < 0 {
                Err(value_error("negative shift count"))
            } else if a == 0 {
                Ok(Value::Int(0))
            } else if b < 64 && (a << b) >> b == a {
                Ok(Value::Int(a << b))
            } else {
                Err(overflow())
            }
        }
        (BinOp::RShift, Some((a, b))) => {
            if b < 0 {
                Err(value_error("negative shift count"))
            } else {
                Ok(Value::Int(a >> b.min(63)))
            }
        }
        (BinOp::BitAnd, Some((a, b))) => Ok(Value::Int(a & b)),
        (BinOp::BitOr, Some((a, b))) => Ok(Value::Int(a | b)),
        (BinOp::BitXor, Some((a, b))) => Ok(Value::Int(a ^ b)),
        (BinOp::Add, None) => Ok(Value::Float(a.float() + b.float())),
        (BinOp::Sub, None) => Ok(Value::Float(a.float() - b.float())),
        (BinOp::Mul, None) => Ok(Value::Float(a.float() * b.float())),
        (BinOp::Div, None) => {
            if b.float() == 0.0 {
                Err(zero_division())
            } else {
                Ok(Value::Float(a.float() / b.float()))
            }
        }
        (BinOp::FloorDiv, None) => float_divmod(a.float(), b.float()).map(|(q, _)| Value::Float(q)),
        (BinOp::Mod, None) => float_divmod(a.float(), b.float()).map(|(_, r)| Value::Float(r)),
        (BinOp::Pow, None) => float_pow(a.float(), b.float()),
        _ => return None,
    })
}

impl Vm {
    /// The truth of a value. It can fail: classes define `__bool__` and `__len__`.
    pub(super) fn truthy(&mut self, value: Value) -> VmResult<bool> {
        Ok(match value {
            Value::Bool(b) => b,
            Value::None | Value::Undefined => false,
            Value::Int(i) => i != 0,
            Value::Float(f) => f != 0.0,
            Value::Native(_) => true,
            Value::Obj(r) => match self.heap.get(r) {
                Object::Str(s) => !s.is_empty(),
                Object::List(items) => !items.is_empty(),
                Object::Tuple(_) if self.overrides_any(value, &[Special::Bool, Special::Len]) => {
                    return self.instance_truth(value);
                }
                Object::Tuple(items) => !items.is_empty(),
                Object::Dict(dict) => !dict.is_empty(),
                Object::Set(set) => !set.is_empty(),
                Object::Range(range) => range.len() != 0,
                &Object::View { dict, .. } => self.dict_len(Value::Obj(dict)) != 0,
                Object::Instance(_) => return self.instance_truth(value),
                Object::Deque(deque) => !deque.items.is_empty(),
                Object::NotImplemented => {
                    return Err(type_error(
                        "NotImplemented should not be used in a boolean context",
                    ));
                }
                _ => true,
            },
        })
    }

    /// Copies values into the root list, where they stay while code that can run Tern walks them.
    /// The caller cuts the list back to the returned length when it is done.
    pub(super) fn root_all(&mut self, values: &[Value]) -> usize {
        let start = self.roots.len();
        self.roots.extend_from_slice(values);
        start
    }

    pub(super) fn unary(&mut self, op: UnaryOp, value: Value) -> VmResult<Value> {
        if let Some(special) = Self::unary_special(op)
            && let Some(result) = self.special_unary(value, special)?
        {
            return Ok(result);
        }
        if op != UnaryOp::Not
            && matches!(self.dict_kind(value), Some(DictKind::Counter))
            && op != UnaryOp::Invert
        {
            return self.counter_unary(op, value);
        }
        Ok(match (op, number(self.unwrap_int(value))) {
            (UnaryOp::Not, _) => Value::Bool(!self.truthy(value)?),
            (UnaryOp::Neg, Some(Num::Int(i))) => Value::Int(i.checked_neg().ok_or_else(overflow)?),
            (UnaryOp::Neg, Some(Num::Float(f))) => Value::Float(-f),
            (UnaryOp::Pos, Some(Num::Int(i))) => Value::Int(i),
            (UnaryOp::Pos, Some(Num::Float(f))) => Value::Float(f),
            (UnaryOp::Invert, Some(Num::Int(i))) => Value::Int(!i),
            _ => {
                return Err(type_error(format!(
                    "bad operand type for unary {}: '{}'",
                    op.symbol(),
                    self.type_name(value)
                )));
            }
        })
    }

    fn unsupported(&self, op: BinOp, a: Value, b: Value, inplace: bool) -> Box<super::PyError> {
        let mut symbol = op.symbol().to_string();
        if inplace {
            symbol.push('=');
        } else if op == BinOp::Pow {
            symbol.push_str(" or pow()");
        }
        type_error(format!(
            "unsupported operand type(s) for {symbol}: '{}' and '{}'",
            self.type_name(a),
            self.type_name(b)
        ))
    }

    /// `a op b`, or `a op= b` when `inplace` (the result replaces `a`).
    pub(super) fn binary_op(
        &mut self,
        op: BinOp,
        a: Value,
        b: Value,
        inplace: bool,
    ) -> VmResult<Value> {
        if let (Some(x), Some(y)) = (number(a), number(b)) {
            // `bool & bool` stays a bool.
            if let (Value::Bool(x), Value::Bool(y)) = (a, b) {
                match op {
                    BinOp::BitAnd => return Ok(Value::Bool(x & y)),
                    BinOp::BitOr => return Ok(Value::Bool(x | y)),
                    BinOp::BitXor => return Ok(Value::Bool(x ^ y)),
                    _ => {}
                }
            }
            return arithmetic(op, x, y)
                .unwrap_or_else(|| Err(self.unsupported(op, a, b, inplace)));
        }
        // Text formats whatever stands on its right, and `dict |=` updates from it: neither
        // asks the other operand first.
        let takes_anything = match self.heap.object(a) {
            Some(Object::Str(_)) => op == BinOp::Mod,
            Some(Object::Dict(_)) => op == BinOp::BitOr && inplace,
            _ => false,
        };
        if !takes_anything
            && (self.instance_class(a).is_some() || self.instance_class(b).is_some())
            && let Some(result) = self.special_binary(op, a, b, inplace)?
        {
            return Ok(result);
        }
        if op == BinOp::BitOr
            && let Some(union) = self.union_of_classes(a, b)?
        {
            return Ok(union);
        }
        // The members of an `IntEnum` are integers in all that their class does not say.
        let (x, y) = (self.unwrap_int(a), self.unwrap_int(b));
        if !takes_anything && (!x.identical(a) || !y.identical(b)) {
            return self.binary_op(op, x, y, false);
        }
        if let Some(result) = self.collection_op(op, a, b, inplace)? {
            return Ok(result);
        }
        if let Some(result) = self.object_op(op, a, b, inplace)? {
            return Ok(result);
        }
        Err(self.unsupported(op, a, b, inplace))
    }

    /// The operators of the containers of `collections`; `None` when they do not apply.
    fn collection_op(
        &mut self,
        op: BinOp,
        a: Value,
        b: Value,
        inplace: bool,
    ) -> VmResult<Option<Value>> {
        let (deque_a, deque_b) = (self.deque(a).is_some(), self.deque(b).is_some());
        if deque_a && op == BinOp::Add {
            if inplace {
                self.deque_extend_inplace(a, b)?;
                return Ok(Some(a));
            }
            if !deque_b {
                return Err(self.cannot_concatenate("deque", b));
            }
            return self.deque_concatenate(a, b).map(Some);
        }
        if op == BinOp::Mul && (deque_a || deque_b) {
            let (deque, times) = if deque_a { (a, b) } else { (b, a) };
            let Some(Num::Int(times)) = number(times) else {
                return Err(type_error(format!(
                    "can't multiply sequence by non-int of type '{}'",
                    self.type_name(times)
                )));
            };
            return self
                .deque_repeat(deque, times, inplace && deque_a)
                .map(Some);
        }
        let (kind_a, kind_b) = (self.dict_kind(a), self.dict_kind(b));
        let counter = matches!(kind_a, Some(DictKind::Counter));
        if counter && matches!(op, BinOp::Add | BinOp::Sub | BinOp::BitOr | BinOp::BitAnd) {
            if inplace {
                self.counter_inplace(op, a, b)?;
                return Ok(Some(a));
            }
            if matches!(kind_b, Some(DictKind::Counter)) {
                return self.counter_operator(op, a, b).map(Some);
            }
        }
        // `|` of dictionaries gives one of the kind of the operand that has a kind.
        if op == BinOp::BitOr
            && !inplace
            && let (Some(left), Some(right)) = (kind_a, kind_b)
        {
            let kind = match (left, right) {
                (DictKind::Plain, kind) => kind,
                (kind, _) => kind,
            };
            if !matches!(kind, DictKind::Plain) {
                let result = self.new_dict_kind(kind);
                let roots = self.root_all(&[result]);
                self.dict_update(result, a)?;
                self.dict_update(result, b)?;
                self.roots.truncate(roots);
                return Ok(Some(result));
            }
        }
        Ok(None)
    }

    /// The operators of strings, sequences, sets and dictionaries; `None` when they do not apply.
    fn object_op(
        &mut self,
        op: BinOp,
        a: Value,
        b: Value,
        inplace: bool,
    ) -> VmResult<Option<Value>> {
        // Repetition also takes the number on the left.
        if op == BinOp::Mul {
            let (sequence, times) = if number(a).is_some() { (b, a) } else { (a, b) };
            if matches!(
                self.heap.object(sequence),
                Some(Object::Str(_) | Object::List(_) | Object::Tuple(_))
            ) {
                let Some(Num::Int(times)) = number(times) else {
                    return Err(type_error(format!(
                        "can't multiply sequence by non-int of type '{}'",
                        self.type_name(times)
                    )));
                };
                return self
                    .repeat(sequence, times, inplace && sequence.identical(a))
                    .map(Some);
            }
            return Ok(None);
        }
        // A view of keys or items is a set on either side of these operators.
        if matches!(
            op,
            BinOp::BitOr | BinOp::BitAnd | BinOp::Sub | BinOp::BitXor
        ) && (self.is_set_view(a) || self.is_set_view(b))
            // `dict |= view` is still an update of the dictionary.
            && !(inplace && matches!(self.heap.object(a), Some(Object::Dict(_))))
        {
            return self.view_operator(op, a, b).map(Some);
        }
        let Value::Obj(left) = a else {
            return Ok(None);
        };
        Ok(match (op, self.heap.get(left)) {
            (BinOp::Add, Object::Str(x)) => match self.heap.object(b) {
                Some(Object::Str(y)) => {
                    let length = x.byte_len() + y.byte_len();
                    check_length(length)?;
                    self.check_memory(length)?;
                    let result = self.heap.concat(a, b);
                    self.work(0)?;
                    Some(result)
                }
                _ => return Err(self.cannot_concatenate("str", b)),
            },
            (BinOp::Mod, Object::Str(x)) => {
                let format = x.text();
                Some(self.percent_format(&format, b)?)
            }
            (BinOp::Add, Object::List(x)) => {
                if inplace {
                    // `list += iterable` extends the list itself.
                    self.extend(a, b)?;
                    Some(a)
                } else {
                    match self.heap.object(b) {
                        Some(Object::List(y)) => {
                            let length = x.len() + y.len();
                            check_length(length)?;
                            self.check_memory(length * size_of::<Value>())?;
                            self.work(length)?;
                            let Some(Object::List(x)) = self.heap.object(a) else {
                                unreachable!("a list");
                            };
                            let Some(Object::List(y)) = self.heap.object(b) else {
                                unreachable!("a list");
                            };
                            let items = joined(x, y)?;
                            Some(self.list(items))
                        }
                        _ => return Err(self.cannot_concatenate("list", b)),
                    }
                }
            }
            (BinOp::Add, Object::Tuple(x)) => match self.heap.object(b) {
                Some(Object::Tuple(y)) => {
                    let length = x.len() + y.len();
                    check_length(length)?;
                    self.check_memory(length * size_of::<Value>())?;
                    self.work(length)?;
                    let Some(Object::Tuple(x)) = self.heap.object(a) else {
                        unreachable!("a tuple");
                    };
                    let Some(Object::Tuple(y)) = self.heap.object(b) else {
                        unreachable!("a tuple");
                    };
                    let items = joined(x, y)?;
                    Some(self.tuple(items))
                }
                _ => return Err(self.cannot_concatenate("tuple", b)),
            },
            (BinOp::BitOr | BinOp::BitAnd | BinOp::Sub | BinOp::BitXor, Object::Set(_)) => {
                if !matches!(self.heap.object(b), Some(Object::Set(_))) {
                    return Ok(None);
                }
                Some(self.set_operator(op, a, b, inplace)?)
            }
            (BinOp::BitOr, Object::Dict(_)) => {
                if inplace {
                    self.dict_update(a, b)?;
                    Some(a)
                } else if matches!(self.heap.object(b), Some(Object::Dict(_))) {
                    let result = self.new_dict();
                    let roots = self.roots.len();
                    self.roots.push(result);
                    self.dict_update(result, a)?;
                    self.dict_update(result, b)?;
                    self.roots.truncate(roots);
                    Some(result)
                } else {
                    None
                }
            }
            _ => None,
        })
    }

    fn cannot_concatenate(&self, kind: &str, other: Value) -> Box<super::PyError> {
        type_error(format!(
            "can only concatenate {kind} (not \"{}\") to {kind}",
            self.type_name(other)
        ))
    }

    fn repeat(&mut self, sequence: Value, times: i64, inplace: bool) -> VmResult<Value> {
        let times = usize::try_from(times).unwrap_or(0);
        let item = match self.heap.object(sequence) {
            Some(Object::Str(s)) => s.byte_len(),
            _ => self.sequence_len(sequence) * size_of::<Value>(),
        };
        // Repeating nothing is nothing, however many times.
        let times = if item == 0 { 0 } else { times };
        self.check_memory(item.saturating_mul(times))?;
        match self.heap.object(sequence) {
            Some(Object::Str(_)) => self.work_bytes(item.saturating_mul(times))?,
            _ => self.work(self.sequence_len(sequence).saturating_mul(times))?,
        }
        let fits = |length: usize| {
            length
                .checked_mul(times)
                .filter(|&total| total <= MAX_LENGTH)
                .ok_or_else(|| error(ExcKind::MemoryError, "the repeated sequence is too long"))
        };
        Ok(match self.heap.object(sequence) {
            Some(Object::Str(s)) => {
                fits(s.byte_len())?;
                let text = s.text().repeat(times);
                self.string(text)
            }
            Some(Object::List(items)) => {
                let total = fits(items.len())?;
                let mut result = Vec::new();
                reserve(&mut result, total)?;
                for _ in 0..times {
                    result.extend_from_slice(items);
                }
                if inplace
                    && let Value::Obj(r) = sequence
                    && let Object::List(items) = self.heap.get_mut(r)
                {
                    *items = result;
                    self.heap.grew(total * size_of::<Value>());
                    sequence
                } else {
                    self.list(result)
                }
            }
            Some(Object::Tuple(items)) => {
                let total = fits(items.len())?;
                let mut result = Vec::new();
                reserve(&mut result, total)?;
                for _ in 0..times {
                    result.extend_from_slice(items);
                }
                self.tuple(result)
            }
            _ => unreachable!("checked by the caller"),
        })
    }

    // ----- Comparisons -----

    /// `a == b`.
    pub(super) fn equals(&mut self, a: Value, b: Value) -> VmResult<bool> {
        self.nested_comparison(|vm| {
            if vm.is_instance(a) || vm.is_instance(b) || vm.compares_by_their_class(CmpOp::Eq, a, b)
            {
                let answer = vm.rich_compare(CmpOp::Eq, a, b)?;
                return vm.truthy(answer);
            }
            vm.contents_equal_to(a, b)
        })
    }

    /// Runs one level of a comparison. The depth is kept in the VM because a comparison can come back
    /// here through `contains`, when it walks the members of a set or of a view.
    fn nested_comparison<T>(
        &mut self,
        level: impl FnOnce(&mut Self) -> VmResult<T>,
    ) -> VmResult<T> {
        if self.compare_depth > DEPTH_LIMIT {
            return Err(too_deep());
        }
        self.compare_depth += 1;
        let result = level(self);
        self.compare_depth -= 1;
        result
    }

    /// Equality as containers test it: an object is equal to itself, even NaN.
    pub(super) fn same_or_equal(&mut self, a: Value, b: Value) -> VmResult<bool> {
        // Searching and comparing containers come through here once for each item.
        self.work(1)?;
        Ok(a.identical(b) || self.equals(a, b)?)
    }

    pub(super) fn contents_equal_to(&mut self, a: Value, b: Value) -> VmResult<bool> {
        Ok(match (a, b) {
            (Value::Int(x), Value::Int(y)) => x == y,
            (Value::Float(x), Value::Float(y)) => x == y,
            (Value::Int(i), Value::Float(f)) | (Value::Float(f), Value::Int(i)) => {
                int_equals_float(i, f)
            }
            (Value::Obj(x), Value::Obj(y)) => {
                if x == y {
                    return Ok(true);
                }
                match (self.heap.get(x), self.heap.get(y)) {
                    (Object::List(x), Object::List(y)) if x.len() != y.len() => return Ok(false),
                    (Object::Tuple(x), Object::Tuple(y)) if x.len() != y.len() => return Ok(false),
                    (Object::List(_), Object::List(_)) | (Object::Tuple(_), Object::Tuple(_)) => {}
                    // Slices compare as the tuples of their three parts.
                    (Object::Slice(x), Object::Slice(y)) => {
                        let (x, y) = (**x, **y);
                        for (x, y) in x.into_iter().zip(y) {
                            if !self.same_or_equal(x, y)? {
                                return Ok(false);
                            }
                        }
                        return Ok(true);
                    }
                    (Object::Dict(x), Object::Dict(y))
                        if matches!(x.kind, DictKind::Counter)
                            && matches!(y.kind, DictKind::Counter) =>
                    {
                        return self.counter_within(a, b, CmpOp::Eq);
                    }
                    (Object::Deque(_), Object::Deque(_)) => {
                        let result = self.deque_compare(CmpOp::Eq, a, b)?;
                        return self.truthy(result);
                    }
                    (Object::Dict(x), Object::Dict(y)) => {
                        if x.len() != y.len() {
                            return Ok(false);
                        }
                        let ordered = matches!(x.kind, DictKind::Ordered)
                            && matches!(y.kind, DictKind::Ordered);
                        let entries = x.hashed_entries();
                        // As in CPython: first as dictionaries, then two ordered ones also have
                        // to agree on the order of their keys.
                        return Ok(self.entries_equal(entries, b)?
                            && (!ordered || self.same_key_order(a, b)?));
                    }
                    (Object::View { .. }, Object::View { .. } | Object::Set(_))
                    | (Object::Set(_), Object::View { .. }) => {
                        // Keys and items compare as sets; a view of values is only equal to itself.
                        if !self.is_set_like(a) || !self.is_set_like(b) {
                            return Ok(false);
                        }
                        return Ok(self.set_len(a) == self.set_len(b) && self.all_contained(a, b)?);
                    }
                    (
                        &Object::BoundMethod { receiver, function },
                        &Object::BoundMethod {
                            receiver: other_receiver,
                            function: other_function,
                        },
                    ) => {
                        return Ok(receiver.identical(other_receiver)
                            && function.identical(other_function));
                    }
                    (Object::Set(x), Object::Set(y)) if x.custom || y.custom => {
                        return Ok(x.len() == y.len() && self.all_contained(a, b)?);
                    }
                    _ => return self.heap.key_eq(a, b).map_err(|cut| self.cut_short(cut)),
                }
                // Lists or tuples of the same length.
                let roots = self.root_all(&[a, b]);
                let difference = self.first_difference(a, b);
                self.roots.truncate(roots);
                difference?.is_none() && self.sequence_len(a) == self.sequence_len(b)
            }
            (Value::None, Value::None) => true,
            (Value::Native(x), Value::Native(y)) => std::ptr::eq(x, y),
            _ => match (number(a), number(b)) {
                (Some(x), Some(y)) => match (x, y) {
                    (Num::Int(x), Num::Int(y)) => x == y,
                    (Num::Int(i), Num::Float(f)) | (Num::Float(f), Num::Int(i)) => {
                        int_equals_float(i, f)
                    }
                    (Num::Float(x), Num::Float(y)) => x == y,
                },
                _ => false,
            },
        })
    }

    /// Whether two dictionaries of the same size have equal keys at each position.
    fn same_key_order(&mut self, a: Value, b: Value) -> VmResult<bool> {
        let keys = |vm: &Vm, dict| vm.dict(dict).iter().map(|(key, _)| key).collect::<Vec<_>>();
        let (mine, theirs) = (keys(self, a), keys(self, b));
        let roots = self.root_all(&mine);
        self.roots.extend_from_slice(&theirs);
        let mut same = Ok(mine.len() == theirs.len());
        for (x, y) in mine.into_iter().zip(theirs) {
            if !matches!(same, Ok(true)) {
                break;
            }
            same = self.same_or_equal(x, y);
        }
        self.roots.truncate(roots);
        same
    }

    /// Whether the dictionary `b` holds the same values under the keys of these entries.
    fn entries_equal(&mut self, entries: Vec<(u64, Value, Value)>, b: Value) -> VmResult<bool> {
        // Comparing can run code that changes either dictionary.
        let roots = self.roots.len();
        for &(_, key, value) in &entries {
            self.roots.extend([key, value]);
        }
        let slot = self.roots.len();
        self.roots.push(Value::Undefined);
        let mut equal = true;
        for (hash, key, value) in entries {
            let other = match self.heap.object(b) {
                Some(Object::Dict(_)) => {
                    let found = self.dict_find(b, hash, key)?;
                    found.map(|at| self.dict(b).entry(at).1)
                }
                _ => None,
            };
            let Some(other) = other else {
                equal = false;
                break;
            };
            self.roots[slot] = other;
            if !self.same_or_equal(value, other)? {
                equal = false;
                break;
            }
        }
        self.roots.truncate(roots);
        Ok(equal)
    }

    /// The ordering of two numbers or strings for `<` and friends; `None` when a NaN makes them
    /// unordered. `op` only names the operator in the error message.
    fn order(&mut self, a: Value, b: Value, op: CmpOp) -> VmResult<Option<Ordering>> {
        if let (Some(x), Some(y)) = (number(a), number(b)) {
            return Ok(match (x, y) {
                (Num::Int(x), Num::Int(y)) => Some(x.cmp(&y)),
                (Num::Float(x), Num::Float(y)) => x.partial_cmp(&y),
                (Num::Int(i), Num::Float(f)) => int_float_order(i, f),
                (Num::Float(f), Num::Int(i)) => int_float_order(i, f).map(Ordering::reverse),
            });
        }
        if let (Value::Obj(x), Value::Obj(y)) = (a, b)
            && let (Object::Str(x), Object::Str(y)) = (self.heap.get(x), self.heap.get(y))
        {
            self.heap.charge(x.byte_len().min(y.byte_len()) / 64);
            return Ok(Some(x.text().cmp(&y.text())));
        }
        Err(self.not_orderable(a, b, op))
    }

    /// `<` and friends between two lists or two tuples: the comparison of their first items that
    /// differ, else that of their lengths. `None` for other values.
    pub(super) fn order_sequences(
        &mut self,
        op: CmpOp,
        a: Value,
        b: Value,
    ) -> VmResult<Option<Value>> {
        let (Value::Obj(x), Value::Obj(y)) = (a, b) else {
            return Ok(None);
        };
        if !matches!(
            (self.heap.get(x), self.heap.get(y)),
            (Object::List(_), Object::List(_)) | (Object::Tuple(_), Object::Tuple(_))
        ) {
            return Ok(None);
        }
        let roots = self.root_all(&[a, b]);
        let result = self.order_at_difference(op, a, b);
        self.roots.truncate(roots);
        result.map(Some)
    }

    fn order_at_difference(&mut self, op: CmpOp, a: Value, b: Value) -> VmResult<Value> {
        if let Some(at) = self.first_difference(a, b)?
            && let (Some(x), Some(y)) = (self.sequence_item(a, at), self.sequence_item(b, at))
        {
            let roots = self.root_all(&[x, y]);
            let result = self.nested_comparison(|vm| vm.compare_value(op, x, y));
            self.roots.truncate(roots);
            return result;
        }
        let lengths = self.sequence_len(a).cmp(&self.sequence_len(b));
        Ok(Value::Bool(holds(op, lengths)))
    }

    pub(super) fn not_orderable(&self, a: Value, b: Value, op: CmpOp) -> Box<super::PyError> {
        type_error(format!(
            "'{}' not supported between instances of '{}' and '{}'",
            op.symbol(),
            self.type_name(a),
            self.type_name(b)
        ))
    }

    /// Whether a comparison holds.
    pub(super) fn compare(&mut self, op: CmpOp, a: Value, b: Value) -> VmResult<bool> {
        let result = self.compare_value(op, a, b)?;
        self.truthy(result)
    }

    /// What a comparison gives: a boolean, or what a special method of an object returns.
    pub(super) fn compare_value(&mut self, op: CmpOp, a: Value, b: Value) -> VmResult<Value> {
        if let Some(result) = self.compare_collections(op, a, b)? {
            return Ok(result);
        }
        if self.compares_by_their_class(op, a, b) {
            return self.rich_compare(op, a, b);
        }
        Ok(Value::Bool(match op {
            CmpOp::Is => a.identical(b),
            CmpOp::IsNot => !a.identical(b),
            CmpOp::In => self.contains(b, a)?,
            CmpOp::NotIn => !self.contains(b, a)?,
            _ if self.is_instance(a) || self.is_instance(b) => return self.rich_compare(op, a, b),
            CmpOp::Eq => self.equals(a, b)?,
            CmpOp::NotEq => !self.equals(a, b)?,
            CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE => {
                if self.is_set_like(a) && self.is_set_like(b) {
                    // Sets are ordered by inclusion.
                    let (small, large) = match op {
                        CmpOp::Lt | CmpOp::LtE => (a, b),
                        _ => (b, a),
                    };
                    let (inside, outside) = (self.set_len(small), self.set_len(large));
                    let strict = matches!(op, CmpOp::Lt | CmpOp::Gt);
                    inside <= outside
                        && (!strict || inside < outside)
                        && self.all_contained(small, large)?
                } else if let Some(result) = self.order_sequences(op, a, b)? {
                    return Ok(result);
                } else {
                    self.order(a, b, op)?.is_some_and(|order| holds(op, order))
                }
            }
        }))
    }

    /// The comparisons of deques and counters; `None` for other operands.
    fn compare_collections(&mut self, op: CmpOp, a: Value, b: Value) -> VmResult<Option<Value>> {
        if !matches!(
            op,
            CmpOp::Eq | CmpOp::NotEq | CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE
        ) {
            return Ok(None);
        }
        if self.deque(a).is_some() && self.deque(b).is_some() {
            return self.deque_compare(op, a, b).map(Some);
        }
        let counter = |vm: &Vm, v| matches!(vm.dict_kind(v), Some(DictKind::Counter));
        if !counter(self, a) || !counter(self, b) {
            return Ok(None);
        }
        let holds = match op {
            CmpOp::Eq => self.counter_within(a, b, CmpOp::Eq)?,
            CmpOp::NotEq => !self.counter_within(a, b, CmpOp::Eq)?,
            CmpOp::LtE => self.counter_within(a, b, CmpOp::LtE)?,
            CmpOp::GtE => self.counter_within(a, b, CmpOp::GtE)?,
            CmpOp::Lt => {
                self.counter_within(a, b, CmpOp::LtE)? && !self.counter_within(a, b, CmpOp::Eq)?
            }
            _ => self.counter_within(a, b, CmpOp::GtE)? && !self.counter_within(a, b, CmpOp::Eq)?,
        };
        Ok(Some(Value::Bool(holds)))
    }

    /// Whether the value is a view of the keys or of the items of a dictionary.
    pub(super) fn is_set_view(&self, value: Value) -> bool {
        matches!(
            self.heap.object(value),
            Some(Object::View {
                kind: ViewKind::Keys | ViewKind::Items,
                ..
            })
        )
    }

    /// A set, a frozenset, or a view that behaves like one.
    fn is_set_like(&self, value: Value) -> bool {
        matches!(self.heap.object(value), Some(Object::Set(_))) || self.is_set_view(value)
    }

    /// The size of a set or of a view.
    pub(super) fn set_len(&self, value: Value) -> usize {
        match self.heap.object(value) {
            Some(Object::Set(set)) => set.len(),
            Some(&Object::View { dict, .. }) => self.dict_len(Value::Obj(dict)),
            _ => unreachable!("the value is a set or a view"),
        }
    }

    /// Whether every member of a set or view is in another one.
    fn all_contained(&mut self, small: Value, large: Value) -> VmResult<bool> {
        if matches!(self.heap.object(small), Some(Object::Set(_)))
            && matches!(self.heap.object(large), Some(Object::Set(_)))
        {
            let roots = self.root_all(&[small, large]);
            let mut all = true;
            for (hash, key) in self.rooted_members(small) {
                if !self.set_contains(large, hash, key)? {
                    all = false;
                    break;
                }
            }
            self.roots.truncate(roots);
            return Ok(all);
        }
        // The pairs of a view of items are new, and comparing their values can collect.
        let items = self.sequence_items(small)?;
        let roots = self.roots.len();
        self.roots.extend_from_slice(&items);
        let mut all = Ok(true);
        for item in items {
            all = self.contains(large, item);
            if !matches!(all, Ok(true)) {
                break;
            }
        }
        self.roots.truncate(roots);
        all
    }

    /// `item in container`.
    pub(super) fn contains(&mut self, container: Value, item: Value) -> VmResult<bool> {
        let Value::Obj(r) = container else {
            return Err(self.not_container(container));
        };
        let of_class = match self.heap.get(r) {
            Object::Tuple(_) => self.named_override(container, Special::Contains).is_some(),
            _ => self.instance_class(container).is_some(),
        };
        if of_class {
            return self.instance_contains(container, item);
        }
        if matches!(self.heap.get(r), Object::Deque(_)) {
            let length = self.sequence_len_of_deque(container);
            return Ok(self.deque_find(container, item, 0, length)?.is_some());
        }
        match self.heap.get(r) {
            Object::Str(haystack) => match self.heap.object(item) {
                Some(Object::Str(needle)) => {
                    let (haystack, needle) = (haystack.text(), needle.text());
                    self.work_bytes(haystack.len())?;
                    Ok(haystack.contains(&*needle))
                }
                _ => Err(type_error(format!(
                    "'in <string>' requires string as left operand, not {}",
                    self.type_name(item)
                ))),
            },
            Object::List(_) | Object::Tuple(_) => {
                let mut i = 0;
                loop {
                    let next = match self.heap.get(r) {
                        Object::List(items) => items.get(i).copied(),
                        Object::Tuple(items) => items.get(i).copied(),
                        _ => None,
                    };
                    let Some(next) = next else {
                        return Ok(false);
                    };
                    if self.same_or_equal(next, item)? {
                        return Ok(true);
                    }
                    i += 1;
                }
            }
            Object::Dict(_) => Ok(self.dict_get(container, item)?.is_some()),
            Object::Set(_) => {
                // A set is looked up as its frozen copy would be.
                let roots = self.root_all(&[container, item]);
                let mut key = item;
                if matches!(self.heap.object(item), Some(Object::Set(inner)) if !inner.frozen) {
                    key = self.copy_set(item, true)?;
                    self.roots.push(key);
                }
                let hash = self.hash_for_set(key)?;
                let found = self.set_contains(container, hash, key);
                self.roots.truncate(roots);
                found
            }
            Object::Range(range) => {
                let range = *range;
                match number(item) {
                    Some(Num::Int(i)) => Ok(range.index_of(i).is_some()),
                    Some(Num::Float(f)) => {
                        Ok(f.fract() == 0.0 && range.index_of(f as i64).is_some())
                    }
                    None => Ok(false),
                }
            }
            &Object::View { dict, kind } => {
                let dict = Value::Obj(dict);
                match kind {
                    ViewKind::Keys => Ok(self.dict_get(dict, item)?.is_some()),
                    ViewKind::Items => {
                        let Some(Object::Tuple(pair)) = self.heap.object(item) else {
                            return Ok(false);
                        };
                        let &[key, value] = &pair[..] else {
                            return Ok(false);
                        };
                        match self.dict_get(dict, key)? {
                            Some(found) => self.same_or_equal(found, value),
                            None => Ok(false),
                        }
                    }
                    ViewKind::Values => {
                        let values = self.sequence_items(container)?;
                        let roots = self.root_all(&values);
                        let mut found = false;
                        for value in values {
                            if self.same_or_equal(value, item)? {
                                found = true;
                                break;
                            }
                        }
                        self.roots.truncate(roots);
                        Ok(found)
                    }
                }
            }
            Object::Iter(_) | Object::CoroutineWrapper(_) => self.search(container, item),
            Object::Generator(_) if self.as_iterating(container).is_some() => {
                self.search(container, item)
            }
            _ => Err(self.not_container(container)),
        }
    }

    /// Consumes an iterator up to the first item equal to the one sought.
    fn search(&mut self, iterator: Value, item: Value) -> VmResult<bool> {
        // Comparing can collect too, so the item read is rooted.
        let roots = self.roots.len();
        self.roots.extend([iterator, item, Value::Undefined]);
        let mut found = false;
        while let Some(next) = self.next_in_loop(iterator)? {
            self.roots[roots + 2] = next;
            if self.same_or_equal(next, item)? {
                found = true;
                break;
            }
        }
        self.roots.truncate(roots);
        Ok(found)
    }

    /// `item in object`: `__contains__`, else a search through what iterating it gives.
    fn instance_contains(&mut self, container: Value, item: Value) -> VmResult<bool> {
        if let Some(method) = self.special(container, Special::Contains) {
            if matches!(method, Value::None) {
                return Err(type_error(format!(
                    "'{}' object is not a container",
                    self.type_name(container)
                )));
            }
            let answer = self.call_special(container, method, &[item])?;
            return self.truthy(answer);
        }
        if !self.is_iterable(container) {
            return Err(self.not_container(container));
        }
        let roots = self.root_all(&[container, item]);
        let iterator = self.iterator(container)?;
        let found = self.search(iterator, item);
        self.roots.truncate(roots);
        found
    }

    fn not_container(&self, value: Value) -> Box<super::PyError> {
        type_error(format!(
            "argument of type '{}' is not a container or iterable",
            self.type_name(value)
        ))
    }

    /// `+` for `sum()`, which refuses strings.
    pub(super) fn add(&mut self, a: Value, b: Value) -> VmResult<Value> {
        self.binary_op(BinOp::Add, a, b, false)
    }

    pub(super) fn str_value(&mut self, text: PyStr) -> Value {
        self.heap.value(Object::Str(text))
    }
}

/// Whether `<`, `<=`, `>` or `>=` holds for two values in this order.
fn holds(op: CmpOp, order: Ordering) -> bool {
    match op {
        CmpOp::Lt => order == Ordering::Less,
        CmpOp::LtE => order != Ordering::Greater,
        CmpOp::Gt => order == Ordering::Greater,
        _ => order != Ordering::Less,
    }
}

/// Exact comparison of an integer with a float.
fn int_float_order(i: i64, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f >= 2f64.powi(63) {
        return Some(Ordering::Less);
    }
    if f < -(2f64.powi(63)) {
        return Some(Ordering::Greater);
    }
    let floor = f.floor();
    Some(i.cmp(&(floor as i64)).then_with(|| {
        if f > floor {
            Ordering::Less
        } else {
            Ordering::Equal
        }
    }))
}
