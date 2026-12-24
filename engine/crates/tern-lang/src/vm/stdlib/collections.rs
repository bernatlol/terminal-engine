//! `collections`: `deque`, `namedtuple`, `defaultdict`, `OrderedDict` and `Counter`. The kinds of
//! `dict` are dictionaries with a mark, so all that takes a `dict` takes them; a named tuple is a
//! tuple with a class.

use std::collections::VecDeque;

use crate::ast::{BinOp, CmpOp, UnaryOp};

use super::super::Vm;
use super::super::args::{expected, takes};
use super::super::class::{Attrs, Class, Layout};
use super::super::containers::{position, reserve};
use super::super::dict::DictKind;
use super::super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::super::object::{Deque, Iter, Object, Tuple, TypeId};
use super::super::value::{Args, Native, ObjRef, Value};
use super::Attributes;

type R = VmResult<Value>;

macro_rules! table {
    ($table:ident: $($name:literal => $func:path),* $(,)?) => {
        pub(in crate::vm) static $table: &[Native] = &[$(Native { name: $name, func: $func }),*];
    };
}

// ----- deque -----

fn empty() -> Box<super::super::PyError> {
    error(ExcKind::IndexError, "pop from an empty deque")
}

impl Vm {
    pub(crate) fn deque(&self, value: Value) -> Option<&Deque> {
        match self.heap.object(value) {
            Some(Object::Deque(deque)) => Some(deque),
            _ => None,
        }
    }

    fn deque_mut(&mut self, value: Value) -> VmResult<&mut Deque> {
        let kind = self.type_name(value);
        if let Value::Obj(r) = value
            && let Object::Deque(deque) = self.heap.get_mut(r)
        {
            return Ok(deque);
        }
        Err(type_error(format!(
            "descriptor requires a 'collections.deque' object but received a '{kind}'"
        )))
    }

    fn new_deque(&mut self, maxlen: Option<usize>) -> Value {
        self.heap.value(Object::Deque(Box::new(Deque {
            items: VecDeque::new(),
            maxlen,
            version: 0,
        })))
    }

    /// Adds an item at one end, dropping one at the other when the deque is full.
    fn deque_push(&mut self, value: Value, item: Value, left: bool) -> VmResult<()> {
        self.work(1)?;
        let deque = self.deque_mut(value)?;
        if deque.items.try_reserve(1).is_err() {
            return Err(error(ExcKind::MemoryError, "out of memory"));
        }
        if left {
            deque.items.push_front(item);
        } else {
            deque.items.push_back(item);
        }
        deque.version += 1;
        match deque.maxlen {
            Some(maxlen) if deque.items.len() > maxlen => {
                if left {
                    deque.items.pop_back();
                } else {
                    deque.items.pop_front();
                }
            }
            _ => self.heap.grew(size_of::<Value>()),
        }
        Ok(())
    }

    fn deque_extend(&mut self, deque: Value, iterable: Value, left: bool) -> VmResult<()> {
        // Extending a deque with itself walks a copy.
        if iterable.identical(deque) {
            let items = self.sequence_items(iterable)?;
            for item in items {
                self.deque_push(deque, item, left)?;
            }
            return Ok(());
        }
        let roots = self.roots.len();
        let iterator = self.iterator(iterable)?;
        self.roots.push(iterator);
        while let Some(item) = self.next_in_loop(iterator)? {
            self.deque_push(deque, item, left)?;
        }
        self.roots.truncate(roots);
        Ok(())
    }

    fn deque_index(&mut self, value: Value, index: Value) -> VmResult<usize> {
        let index = self.unwrap_int(index);
        let index = match index {
            Value::Int(i) => i,
            Value::Bool(b) => i64::from(b),
            _ => {
                return Err(type_error(format!(
                    "sequence index must be integer, not '{}'",
                    self.type_name(index)
                )));
            }
        };
        let length = self.deque(value).map_or(0, |d| d.items.len());
        position(index, length)
            .ok_or_else(|| error(ExcKind::IndexError, "deque index out of range"))
    }

    pub(crate) fn deque_get(&mut self, value: Value, index: Value) -> VmResult<Value> {
        let at = self.deque_index(value, index)?;
        Ok(self.deque_mut(value)?.items[at])
    }

    pub(crate) fn deque_set(&mut self, value: Value, index: Value, item: Value) -> VmResult<()> {
        let at = self.deque_index(value, index)?;
        self.deque_mut(value)?.items[at] = item;
        Ok(())
    }

    pub(crate) fn deque_delete(&mut self, value: Value, index: Value) -> VmResult<()> {
        let at = self.deque_index(value, index)?;
        let deque = self.deque_mut(value)?;
        deque.items.remove(at);
        deque.version += 1;
        Ok(())
    }

    pub(crate) fn sequence_len_of_deque(&self, value: Value) -> usize {
        self.deque(value).map_or(0, |d| d.items.len())
    }

    fn deque_items(&self, value: Value) -> Vec<Value> {
        self.charge(self.sequence_len_of_deque(value));
        self.deque(value)
            .map_or_else(Vec::new, |d| d.items.iter().copied().collect())
    }

    /// The position of the first item equal to `wanted` between two positions.
    pub(crate) fn deque_find(
        &mut self,
        value: Value,
        wanted: Value,
        from: usize,
        to: usize,
    ) -> VmResult<Option<usize>> {
        let version = self.deque(value).map_or(0, |d| d.version);
        let mut at = from;
        while at < to {
            let Some(item) = self.deque(value).and_then(|d| d.items.get(at).copied()) else {
                break;
            };
            self.tick()?;
            if item.identical(wanted) {
                return Ok(Some(at));
            }
            let roots = self.root_all(&[value, wanted, item]);
            let equal = self.equals(item, wanted);
            self.roots.truncate(roots);
            if equal? {
                return Ok(Some(at));
            }
            if self.deque(value).map_or(0, |d| d.version) != version {
                return Err(error(
                    ExcKind::RuntimeError,
                    "deque mutated during iteration",
                ));
            }
            at += 1;
        }
        Ok(None)
    }

    /// Two deques as the lists of their items, which compare as deques do.
    pub(crate) fn deque_compare(&mut self, op: CmpOp, a: Value, b: Value) -> VmResult<Value> {
        let roots = self.roots.len();
        let x = self.deque_items(a);
        let x = self.list(x);
        self.roots.push(x);
        let y = self.deque_items(b);
        let y = self.list(y);
        self.roots.push(y);
        let result = self.compare_value(op, x, y);
        self.roots.truncate(roots);
        result
    }

    /// `a + b` of two deques.
    pub(crate) fn deque_concatenate(&mut self, a: Value, b: Value) -> VmResult<Value> {
        let maxlen = self.deque(a).and_then(|d| d.maxlen);
        let result = self.new_deque(maxlen);
        for source in [a, b] {
            for item in self.deque_items(source) {
                self.deque_push(result, item, false)?;
            }
        }
        Ok(result)
    }

    /// `deque * n`, and `deque *= n` when `inplace`.
    pub(crate) fn deque_repeat(
        &mut self,
        value: Value,
        times: i64,
        inplace: bool,
    ) -> VmResult<Value> {
        let items = self.deque_items(value);
        let maxlen = self.deque(value).and_then(|d| d.maxlen);
        let times = usize::try_from(times).unwrap_or(0);
        let total = items.len().saturating_mul(times);
        let total = maxlen.map_or(total, |m| total.min(m));
        self.check_memory(total.saturating_mul(size_of::<Value>()))?;
        if total > super::super::ops::MAX_LENGTH {
            return Err(error(
                ExcKind::MemoryError,
                "the repeated sequence is too long",
            ));
        }
        let result = if inplace {
            let deque = self.deque_mut(value)?;
            deque.items.clear();
            deque.version += 1;
            value
        } else {
            self.new_deque(maxlen)
        };
        if !items.is_empty() {
            // Only the last `maxlen` items stay.
            let skipped = items.len().saturating_mul(times) - total;
            for i in 0..total {
                let item = items[(skipped + i) % items.len()];
                self.deque_push(result, item, false)?;
            }
        }
        Ok(result)
    }

    pub(crate) fn deque_extend_inplace(&mut self, deque: Value, iterable: Value) -> VmResult<()> {
        self.deque_extend(deque, iterable, false)
    }

    pub(crate) fn deque_iterator(&mut self, value: Value, reverse: bool) -> R {
        let Value::Obj(r) = value else {
            return Err(type_error("not a deque"));
        };
        let version = self.deque(value).map_or(0, |d| d.version);
        Ok(self.heap.value(Object::Iter(Iter::Deque {
            deque: r,
            index: 0,
            version,
            reverse,
        })))
    }
}

/// `deque(iterable=(), maxlen=None)`.
pub(in crate::vm) fn deque_from(vm: &mut Vm, args: Args) -> R {
    let values = args.bind("deque", 0, &["iterable", "maxlen"], 0, &[])?;
    let maxlen = match values[1] {
        Value::Undefined | Value::None => None,
        value => {
            let value = vm.unwrap_int(value);
            let maxlen = match value {
                Value::Int(i) => i,
                Value::Bool(b) => i64::from(b),
                _ => return Err(type_error("an integer is required")),
            };
            Some(usize::try_from(maxlen).map_err(|_| value_error("maxlen must be non-negative"))?)
        }
    };
    let deque = vm.new_deque(maxlen);
    let iterable = values[0];
    if !matches!(iterable, Value::Undefined) {
        let roots = vm.root_all(&[deque]);
        let result = vm.deque_extend(deque, iterable, false);
        vm.roots.truncate(roots);
        result?;
    }
    Ok(deque)
}

/// The deque of a method call that takes `min` to `max` arguments.
fn this_deque(vm: &mut Vm, args: &Args, name: &str, min: usize, max: usize) -> VmResult<Value> {
    let full = format!("deque.{name}");
    args.no_keywords(&full)?;
    takes(&full, args.positional.len().saturating_sub(1), min, max)?;
    let deque = args.get(0);
    vm.deque_mut(deque)?;
    Ok(deque)
}

fn append(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "append", 1, 1)?;
    vm.deque_push(deque, args.positional[1], false)?;
    Ok(Value::None)
}

fn appendleft(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "appendleft", 1, 1)?;
    vm.deque_push(deque, args.positional[1], true)?;
    Ok(Value::None)
}

fn pop(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "pop", 0, 0)?;
    let deque = vm.deque_mut(deque)?;
    deque.version += 1;
    deque.items.pop_back().ok_or_else(empty)
}

fn popleft(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "popleft", 0, 0)?;
    let deque = vm.deque_mut(deque)?;
    deque.version += 1;
    deque.items.pop_front().ok_or_else(empty)
}

fn extend(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "extend", 1, 1)?;
    vm.deque_extend(deque, args.positional[1], false)?;
    Ok(Value::None)
}

fn extendleft(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "extendleft", 1, 1)?;
    vm.deque_extend(deque, args.positional[1], true)?;
    Ok(Value::None)
}

fn rotate(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "rotate", 0, 1)?;
    let steps = match args.positional.get(1) {
        Some(&value) => {
            let value = vm.unwrap_int(value);
            vm.index_arg(value)?
        }
        None => 1,
    };
    vm.work(vm.sequence_len_of_deque(deque) / 8)?;
    let deque = vm.deque_mut(deque)?;
    let length = deque.items.len();
    if length > 1 {
        let right = steps.rem_euclid(length as i64) as usize;
        deque.items.rotate_right(right);
        deque.version += 1;
    }
    Ok(Value::None)
}

fn clear(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "clear", 0, 0)?;
    let deque = vm.deque_mut(deque)?;
    deque.items.clear();
    deque.version += 1;
    Ok(Value::None)
}

fn reverse(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "reverse", 0, 0)?;
    vm.work(vm.sequence_len_of_deque(deque) / 8)?;
    let deque = vm.deque_mut(deque)?;
    deque.items.make_contiguous().reverse();
    Ok(Value::None)
}

fn copy(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "copy", 0, 0)?;
    let length = vm.sequence_len_of_deque(deque);
    vm.check_memory(length * size_of::<Value>())?;
    vm.work(length)?;
    let items: VecDeque<Value> = vm.deque_mut(deque)?.items.clone();
    let maxlen = vm.deque(deque).and_then(|d| d.maxlen);
    let result = vm.new_deque(maxlen);
    vm.heap.grew(items.len() * size_of::<Value>());
    vm.deque_mut(result)?.items = items;
    Ok(result)
}

fn count(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "count", 1, 1)?;
    let wanted = args.positional[1];
    let length = vm.deque(deque).map_or(0, |d| d.items.len());
    let (mut found, mut from) = (0, 0);
    while let Some(at) = vm.deque_find(deque, wanted, from, length)? {
        found += 1;
        from = at + 1;
    }
    Ok(Value::Int(found))
}

fn index(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("deque.index")?;
    expected("index", args.positional.len().saturating_sub(1), 1, 3)?;
    let deque = args.get(0);
    let length = vm.deque_mut(deque)?.items.len();
    let bound = |vm: &mut Vm, at: usize, missing: usize| -> VmResult<usize> {
        match args.positional.get(at) {
            Some(&value) => {
                let mut i = vm.index_arg(value)?;
                if i < 0 {
                    i = (i + length as i64).max(0);
                }
                Ok((i as usize).min(length))
            }
            None => Ok(missing),
        }
    };
    let from = bound(vm, 2, 0)?;
    let to = bound(vm, 3, length)?;
    match vm.deque_find(deque, args.positional[1], from, to)? {
        Some(at) => Ok(Value::Int(at as i64)),
        None => Err(value_error("deque.index(x): x not in deque")),
    }
}

fn insert(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("deque.insert")?;
    expected("insert", args.positional.len().saturating_sub(1), 2, 2)?;
    let value = args.get(0);
    let at = vm.index_arg(args.positional[1])?;
    vm.work(vm.sequence_len_of_deque(value) / 8)?;
    let deque = vm.deque_mut(value)?;
    let length = deque.items.len();
    if deque.maxlen == Some(length) {
        return Err(error(
            ExcKind::IndexError,
            "deque already at its maximum size",
        ));
    }
    let at = if at < 0 {
        (at.saturating_add(length as i64)).max(0) as usize
    } else {
        (at as u64).min(length as u64) as usize
    };
    deque.items.insert(at, args.positional[2]);
    deque.version += 1;
    vm.heap.grew(size_of::<Value>());
    Ok(Value::None)
}

fn remove(vm: &mut Vm, args: Args) -> R {
    let deque = this_deque(vm, &args, "remove", 1, 1)?;
    let length = vm.deque(deque).map_or(0, |d| d.items.len());
    let Some(at) = vm.deque_find(deque, args.positional[1], 0, length)? else {
        return Err(value_error("deque.remove(x): x not in deque"));
    };
    vm.work(length / 8)?;
    let deque = vm.deque_mut(deque)?;
    deque.items.remove(at);
    deque.version += 1;
    Ok(Value::None)
}

table! { DEQUE:
    "append" => append, "appendleft" => appendleft, "pop" => pop, "popleft" => popleft,
    "extend" => extend, "extendleft" => extendleft, "rotate" => rotate, "clear" => clear,
    "reverse" => reverse, "copy" => copy, "__copy__" => copy, "count" => count,
    "index" => index, "insert" => insert, "remove" => remove,
}

// ----- The kinds of dict -----

/// The method of a kind of `dict` that is a class method: it gets no object.
pub(in crate::vm) fn is_dict_class_method(name: &str) -> bool {
    name == "fromkeys"
}

impl Vm {
    pub(crate) fn dict_kind(&self, value: Value) -> Option<DictKind> {
        match self.heap.object(value) {
            Some(Object::Dict(dict)) => Some(dict.kind),
            _ => None,
        }
    }

    pub(crate) fn new_dict_kind(&mut self, kind: DictKind) -> Value {
        let dict = self.new_dict();
        self.dict_mut(dict).kind = kind;
        dict
    }

    /// The count of a key of a `Counter`: zero when it has none.
    fn count_of(&mut self, counter: Value, key: Value) -> VmResult<Value> {
        Ok(self.dict_get(counter, key)?.unwrap_or(Value::Int(0)))
    }

    /// Adds (or takes away) the counts of a mapping, or counts the items of an iterable.
    fn counter_update(&mut self, counter: Value, source: Value, op: BinOp) -> VmResult<()> {
        let roots = self.roots.len();
        self.roots.extend([counter, source]);
        let result = self.counter_update_rooted(counter, source, op);
        self.roots.truncate(roots);
        result
    }

    fn counter_update_rooted(&mut self, counter: Value, source: Value, op: BinOp) -> VmResult<()> {
        let mapping = matches!(self.heap.object(source), Some(Object::Dict(_)))
            || self.get_attribute(source, "items").is_ok();
        if mapping {
            let items = self.get_attribute(source, "items")?;
            self.roots.push(items);
            let items = self.call_value(items, &[])?;
            self.roots.push(items);
            let iterator = self.iterator(items)?;
            self.roots.push(iterator);
            let empty = self.dict_len(counter) == 0;
            while let Some(pair) = self.next_in_loop(iterator)? {
                let pair = self.sequence_items(pair)?;
                let &[key, count] = &pair[..] else {
                    return Err(value_error("not enough values to unpack (expected 2)"));
                };
                self.roots.extend([key, count]);
                // An empty counter takes the counts as they are.
                let total = if empty && op == BinOp::Add {
                    count
                } else {
                    let old = self.count_of(counter, key)?;
                    self.roots.push(old);
                    let total = self.binary_op(op, old, count, false)?;
                    self.roots.pop();
                    total
                };
                self.roots.push(total);
                self.dict_set(counter, key, total)?;
                self.roots.truncate(self.roots.len() - 3);
            }
        } else {
            let iterator = self.iterator(source)?;
            self.roots.push(iterator);
            while let Some(key) = self.next_in_loop(iterator)? {
                self.roots.push(key);
                let old = self.count_of(counter, key)?;
                let total = match old {
                    Value::Int(i) => Value::Int(
                        match op {
                            BinOp::Add => i.checked_add(1),
                            _ => i.checked_sub(1),
                        }
                        .ok_or_else(overflow)?,
                    ),
                    old => self.binary_op(op, old, Value::Int(1), false)?,
                };
                self.dict_set(counter, key, total)?;
                self.roots.pop();
            }
        }
        Ok(())
    }

    /// The entries of a `Counter`, the highest counts first; those of equal counts keep their
    /// order.
    pub(crate) fn most_common(&mut self, counter: Value) -> VmResult<Vec<(Value, Value)>> {
        self.work(self.dict_len(counter))?;
        let entries: Vec<(Value, Value)> = self.dict(counter).iter().collect();
        if entries.iter().all(|(_, v)| matches!(v, Value::Int(_))) {
            let mut sorted = entries;
            sorted.sort_by_key(|&(_, v)| match v {
                Value::Int(i) => std::cmp::Reverse(i),
                _ => std::cmp::Reverse(0),
            });
            return Ok(sorted);
        }
        let roots = self.roots.len();
        for &(key, value) in &entries {
            self.roots.extend([key, value]);
        }
        // Sorted by the positions, which carry their counts as keys.
        let positions = (0..entries.len() as i64).map(Value::Int).collect();
        let counts = entries.iter().map(|&(_, v)| v).collect();
        let order = self.sort_by_keys(positions, counts, true);
        self.roots.truncate(roots);
        Ok(order?
            .into_iter()
            .filter_map(|at| match at {
                Value::Int(at) => entries.get(at as usize).copied(),
                _ => None,
            })
            .collect())
    }

    fn positive(&mut self, value: Value) -> VmResult<bool> {
        self.compare(CmpOp::Gt, value, Value::Int(0))
    }

    /// `a + b`, `a - b`, `a | b` and `a & b` of counters, which keep only the positive counts.
    pub(crate) fn counter_operator(&mut self, op: BinOp, a: Value, b: Value) -> VmResult<Value> {
        let roots = self.roots.len();
        self.roots.extend([a, b]);
        let result = self.new_dict_kind(DictKind::Counter);
        self.roots.push(result);
        let mine: Vec<(Value, Value)> = self.dict(a).iter().collect();
        for &(key, count) in &mine {
            self.roots.extend([key, count]);
        }
        for (key, count) in mine {
            self.work(1)?;
            let other = self.count_of(b, key)?;
            self.roots.push(other);
            let total = match op {
                BinOp::Add => self.binary_op(BinOp::Add, count, other, false)?,
                BinOp::Sub => self.binary_op(BinOp::Sub, count, other, false)?,
                BinOp::BitOr if self.compare(CmpOp::Lt, count, other)? => other,
                BinOp::BitAnd if !self.compare(CmpOp::Lt, count, other)? => other,
                _ => count,
            };
            self.roots.push(total);
            if self.positive(total)? {
                self.dict_set(result, key, total)?;
            }
        }
        if op != BinOp::BitAnd {
            let theirs: Vec<(Value, Value)> = self.dict(b).iter().collect();
            for &(key, count) in &theirs {
                self.roots.extend([key, count]);
            }
            for (key, count) in theirs {
                self.work(1)?;
                if self.dict_get(a, key)?.is_some() {
                    continue;
                }
                let total = match op {
                    BinOp::Sub => self.binary_op(BinOp::Sub, Value::Int(0), count, false)?,
                    _ => count,
                };
                self.roots.push(total);
                if self.positive(total)? {
                    self.dict_set(result, key, total)?;
                }
            }
        }
        self.roots.truncate(roots);
        Ok(result)
    }

    /// Removes the entries of a `Counter` whose counts are not positive.
    fn keep_positive(&mut self, counter: Value) -> VmResult<()> {
        let entries: Vec<(Value, Value)> = self.dict(counter).iter().collect();
        let roots = self.roots.len();
        for &(key, value) in &entries {
            self.roots.extend([key, value]);
        }
        for (key, value) in entries {
            self.work(1)?;
            if !self.positive(value)? {
                self.dict_remove(counter, key)?;
            }
        }
        self.roots.truncate(roots);
        Ok(())
    }

    /// `a += b` and the other augmented operators of a `Counter`.
    pub(crate) fn counter_inplace(&mut self, op: BinOp, a: Value, b: Value) -> VmResult<()> {
        let roots = self.roots.len();
        self.roots.extend([a, b]);
        match op {
            BinOp::Add | BinOp::Sub => self.counter_update(a, b, op)?,
            _ => {
                let items = self.get_attribute(b, "items")?;
                self.roots.push(items);
                let items = self.call_value(items, &[])?;
                self.roots.push(items);
                let items = self.sequence_items(items)?;
                self.roots.extend_from_slice(&items);
                for pair in items {
                    self.work(1)?;
                    let pair = self.sequence_items(pair)?;
                    let &[key, other] = &pair[..] else {
                        return Err(value_error("not enough values to unpack (expected 2)"));
                    };
                    self.roots.extend([key, other]);
                    let count = self.count_of(a, key)?;
                    self.roots.push(count);
                    let replace = match op {
                        BinOp::BitOr => self.compare(CmpOp::Gt, other, count)?,
                        _ => self.compare(CmpOp::Lt, other, count)?,
                    };
                    if replace {
                        self.dict_set(a, key, other)?;
                    }
                }
                // `&=` also drops the keys that the other has not.
                if op == BinOp::BitAnd {
                    let keys: Vec<Value> = self.dict(a).iter().map(|(k, _)| k).collect();
                    self.roots.extend_from_slice(&keys);
                    for key in keys {
                        self.work(1)?;
                        if !self.contains(b, key)? {
                            self.dict_remove(a, key)?;
                        }
                    }
                }
            }
        }
        self.keep_positive(a)?;
        self.roots.truncate(roots);
        Ok(())
    }

    /// `+counter` keeps the positive counts, `-counter` the negated negative ones.
    pub(crate) fn counter_unary(&mut self, op: UnaryOp, counter: Value) -> VmResult<Value> {
        let roots = self.roots.len();
        self.roots.push(counter);
        let empty = self.new_dict_kind(DictKind::Counter);
        self.roots.push(empty);
        let (left, right) = match op {
            UnaryOp::Neg => (empty, counter),
            _ => (counter, empty),
        };
        let op = match op {
            UnaryOp::Neg => BinOp::Sub,
            _ => BinOp::Add,
        };
        let result = self.counter_operator(op, left, right);
        self.roots.truncate(roots);
        result
    }

    /// Equality of counters, where a missing key counts zero, and `<=` as multisets.
    pub(crate) fn counter_within(&mut self, a: Value, b: Value, test: CmpOp) -> VmResult<bool> {
        let roots = self.roots.len();
        self.roots.extend([a, b]);
        let mut keys: Vec<Value> = self.dict(a).iter().map(|(k, _)| k).collect();
        keys.extend(self.dict(b).iter().map(|(k, _)| k));
        self.roots.extend_from_slice(&keys);
        let mut holds = true;
        for key in keys {
            self.work(1)?;
            let x = self.count_of(a, key)?;
            self.roots.push(x);
            let y = self.count_of(b, key)?;
            self.roots.push(y);
            if !self.compare(test, x, y)? {
                holds = false;
                break;
            }
        }
        self.roots.truncate(roots);
        Ok(holds)
    }
}

/// `Counter(iterable_or_mapping=None, **counts)`.
pub(in crate::vm) fn counter_from(vm: &mut Vm, args: Args) -> R {
    if args.positional.len() > 1 {
        return Err(type_error(format!(
            "Counter.__init__() takes from 1 to 2 positional arguments but {} were given",
            args.positional.len() + 1
        )));
    }
    let counter = vm.new_dict_kind(DictKind::Counter);
    let roots = vm.root_all(&[counter]);
    let result = counter_add(vm, counter, &args, BinOp::Add);
    vm.roots.truncate(roots);
    result?;
    Ok(counter)
}

/// The arguments of `Counter()`, `update` and `subtract`: a mapping or an iterable, and counts
/// by name.
fn counter_add(vm: &mut Vm, counter: Value, args: &Args, op: BinOp) -> VmResult<()> {
    if let Some(&source) = args.positional.first()
        && !matches!(source, Value::None)
    {
        vm.counter_update(counter, source, op)?;
    }
    if !args.keywords.is_empty() {
        let named = vm.new_dict();
        let roots = vm.root_all(&[named]);
        for (name, value) in &args.keywords {
            let key = vm.string(name.clone());
            vm.dict_set(named, key, *value)?;
        }
        vm.counter_update(counter, named, op)?;
        vm.roots.truncate(roots);
    }
    Ok(())
}

/// `defaultdict(default_factory=None, ...)`, the rest as for `dict`.
pub(in crate::vm) fn defaultdict_from(vm: &mut Vm, mut args: Args) -> R {
    let factory = if args.positional.is_empty() {
        Value::None
    } else {
        args.positional.remove(0)
    };
    if !matches!(factory, Value::None) && !vm.is_callable(factory) {
        return Err(type_error("first argument must be callable or None"));
    }
    dict_from(vm, DictKind::Default(factory), args)
}

/// `OrderedDict(...)`, as `dict`.
pub(in crate::vm) fn ordereddict_from(vm: &mut Vm, args: Args) -> R {
    dict_from(vm, DictKind::Ordered, args)
}

fn dict_from(vm: &mut Vm, kind: DictKind, args: Args) -> R {
    expected("dict", args.positional.len(), 0, 1)?;
    let dict = vm.new_dict_kind(kind);
    let roots = vm.root_all(&[dict]);
    let result = (|| {
        if let Some(&other) = args.positional.first() {
            vm.dict_update(dict, other)?;
        }
        for (key, value) in &args.keywords {
            let key = vm.string(key.clone());
            vm.dict_set(dict, key, *value)?;
        }
        Ok(dict)
    })();
    vm.roots.truncate(roots);
    result
}

fn this_kind(
    vm: &mut Vm,
    args: &Args,
    name: &str,
    wanted: fn(DictKind) -> bool,
) -> VmResult<Value> {
    let value = args.get(0);
    match vm.dict_kind(value) {
        Some(kind) if wanted(kind) => Ok(value),
        _ => Err(type_error(format!(
            "descriptor '{name}' doesn't apply to a '{}' object",
            vm.type_name(value)
        ))),
    }
}

fn this_counter(vm: &mut Vm, args: &Args, name: &str) -> VmResult<Value> {
    this_kind(vm, args, name, |k| matches!(k, DictKind::Counter))
}

fn counter_argument(args: &Args, name: &str) -> VmResult<Args> {
    if args.positional.len() > 2 {
        return Err(type_error(format!(
            "Counter.{name}() takes from 1 to 2 positional arguments but {} were given",
            args.positional.len()
        )));
    }
    Ok(Args {
        positional: args.positional[1..].to_vec(),
        keywords: args.keywords.clone(),
    })
}

fn update(vm: &mut Vm, args: Args) -> R {
    let counter = this_counter(vm, &args, "update")?;
    let rest = counter_argument(&args, "update")?;
    counter_add(vm, counter, &rest, BinOp::Add)?;
    Ok(Value::None)
}

fn subtract(vm: &mut Vm, args: Args) -> R {
    let counter = this_counter(vm, &args, "subtract")?;
    let rest = counter_argument(&args, "subtract")?;
    counter_add(vm, counter, &rest, BinOp::Sub)?;
    Ok(Value::None)
}

fn most_common(vm: &mut Vm, mut args: Args) -> R {
    let counter = this_counter(vm, &args, "most_common")?;
    args.positional.remove(0);
    args.by_name("most_common", &["n"], 0)?;
    let n = match args.positional.first() {
        None | Some(Value::None) => None,
        Some(&value) => Some(usize::try_from(vm.index_arg(value)?).unwrap_or(0)),
    };
    let mut entries = vm.most_common(counter)?;
    if let Some(n) = n {
        entries.truncate(n);
    }
    vm.work(entries.len())?;
    let pairs = entries
        .into_iter()
        .map(|(key, value)| vm.tuple(vec![key, value]))
        .collect();
    Ok(vm.list(pairs))
}

fn elements(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("elements")?;
    let counter = this_counter(vm, &args, "elements")?;
    let entries: Vec<(Value, Value)> = vm.dict(counter).iter().collect();
    let mut items = Vec::new();
    for (key, count) in entries {
        let count = vm.unwrap_int(count);
        let count = vm.index_arg(count)?;
        let count = usize::try_from(count).unwrap_or(0);
        let total = items.len().saturating_add(count);
        vm.check_memory(total.saturating_mul(size_of::<Value>()))?;
        if total > super::super::ops::MAX_LENGTH {
            return Err(error(ExcKind::MemoryError, "too many elements"));
        }
        reserve(&mut items, count)?;
        vm.work(count + 1)?;
        items.extend(std::iter::repeat_n(key, count));
    }
    let list = vm.list(items);
    let roots = vm.root_all(&[list]);
    let iterator = vm.iterator(list);
    vm.roots.truncate(roots);
    iterator
}

fn total(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("total")?;
    let counter = this_counter(vm, &args, "total")?;
    let values: Vec<Value> = vm.dict(counter).iter().map(|(_, v)| v).collect();
    let roots = vm.root_all(&values);
    let slot = vm.roots.len();
    let mut total = Value::Int(0);
    vm.roots.push(total);
    for value in values {
        vm.work(1)?;
        total = vm.binary_op(BinOp::Add, total, value, false)?;
        vm.roots[slot] = total;
    }
    vm.roots.truncate(roots);
    Ok(total)
}

fn counter_fromkeys(_vm: &mut Vm, _args: Args) -> R {
    Err(error(
        ExcKind::NotImplementedError,
        "Counter.fromkeys() is undefined.  Instead use Counter(iterable).",
    ))
}

fn copy_dict(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("copy")?;
    takes("copy", args.positional.len().saturating_sub(1), 0, 0)?;
    let source = args.get(0);
    let Some(kind) = vm.dict_kind(source) else {
        return Err(type_error("copy() of what is not a dict"));
    };
    let entries = vm.dict(source).hashed_entries();
    vm.work(entries.len())?;
    let copy = vm.new_dict_kind(kind);
    for (hash, key, value) in entries {
        vm.dict_push(copy, hash, key, value);
    }
    Ok(copy)
}

fn move_to_end(vm: &mut Vm, mut args: Args) -> R {
    let dict = this_kind(vm, &args, "move_to_end", |k| matches!(k, DictKind::Ordered))?;
    args.positional.remove(0);
    args.by_name("move_to_end", &["key", "last"], 1)?;
    let key = args.positional[0];
    let last = match args.positional.get(1) {
        Some(&value) => vm.truthy(value)?,
        None => true,
    };
    let hash = vm.hash_for_dict(key)?;
    let Some(at) = vm.dict_find(dict, hash, key)? else {
        return Err(vm.key_error(key));
    };
    // What can fail or be stopped comes before the first change, so that no key is ever lost: the
    // entry is moved with no hashing or comparing.
    let length = vm.dict_len(dict);
    vm.work(length)?;
    // As CPython does, the key that the dictionary has is kept, not the one that was given.
    let (stored, value) = vm.dict_mut(dict).remove(at);
    if last {
        vm.dict_push(dict, hash, stored, value);
    } else {
        // The others go after it again, in their order.
        let rest = vm.dict(dict).hashed_entries();
        vm.dict_mut(dict).clear();
        vm.dict_push(dict, hash, stored, value);
        for (hash, k, v) in rest {
            vm.dict_push(dict, hash, k, v);
        }
    }
    Ok(Value::None)
}

fn popitem(vm: &mut Vm, mut args: Args) -> R {
    let dict = this_kind(vm, &args, "popitem", |k| matches!(k, DictKind::Ordered))?;
    args.positional.remove(0);
    if args.positional.len() > 1 {
        return Err(type_error(format!(
            "popitem() takes at most 1 argument ({} given)",
            args.positional.len()
        )));
    }
    args.by_name("popitem", &["last"], 0)?;
    let last = match args.positional.first() {
        Some(&value) => vm.truthy(value)?,
        None => true,
    };
    let entries = vm.dict(dict);
    let found = if last {
        entries.previous_from(entries.end())
    } else {
        entries.next_from(0)
    };
    let Some((at, key, value)) = found else {
        return Err(error(ExcKind::KeyError, "dictionary is empty"));
    };
    vm.dict_mut(dict).remove(at);
    Ok(vm.tuple(vec![key, value]))
}

fn fromkeys_of(vm: &mut Vm, args: Args, kind: DictKind) -> R {
    args.no_keywords("fromkeys")?;
    expected("fromkeys", args.positional.len(), 1, 2)?;
    let value = args.positional.get(1).copied().unwrap_or(Value::None);
    let dict = vm.new_dict_kind(kind);
    let roots = vm.root_all(&[dict]);
    let iterator = vm.iterator(args.positional[0])?;
    vm.roots.push(iterator);
    while let Some(key) = vm.next_in_loop(iterator)? {
        vm.roots.push(key);
        vm.dict_set(dict, key, value)?;
        vm.roots.pop();
    }
    vm.roots.truncate(roots);
    Ok(dict)
}

fn ordered_fromkeys(vm: &mut Vm, args: Args) -> R {
    fromkeys_of(vm, args, DictKind::Ordered)
}

fn default_fromkeys(vm: &mut Vm, args: Args) -> R {
    fromkeys_of(vm, args, DictKind::Default(Value::None))
}

table! { COUNTER:
    "update" => update, "subtract" => subtract, "most_common" => most_common,
    "elements" => elements, "total" => total, "copy" => copy_dict, "__copy__" => copy_dict,
    "fromkeys" => counter_fromkeys,
}

table! { ORDEREDDICT:
    "move_to_end" => move_to_end, "popitem" => popitem, "copy" => copy_dict,
    "__copy__" => copy_dict, "fromkeys" => ordered_fromkeys,
}

table! { DEFAULTDICT:
    "copy" => copy_dict, "__copy__" => copy_dict, "fromkeys" => default_fromkeys,
}

// ----- namedtuple -----

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || unicode_ident::is_xid_start(c))
        && chars.all(unicode_ident::is_xid_continue)
}

impl Vm {
    /// A class of named tuples, with its fields and the values of the last ones when not given.
    pub(crate) fn make_named_tuple(
        &mut self,
        name: &str,
        fields: &[&str],
        defaults: Vec<Value>,
        module: &str,
    ) -> ObjRef {
        let object = self.types[TypeId::Object as usize];
        let tuple = self.types[TypeId::Tuple as usize];
        self.classes_made += 1;
        let class = self.heap.alloc(Object::Class(Box::new(Class {
            name: name.into(),
            qualname: name.into(),
            module: module.into(),
            builtin: false,
            number: self.classes_made,
            layout: Layout::NamedTuple,
            mro: Box::default(),
            attrs: Attrs::default(),
            meta: None,
        })));
        let mut attrs = Attrs::default();
        let names: Vec<Value> = fields.iter().map(|&f| self.string(f)).collect();
        let field_names = self.tuple(names.clone());
        attrs.set(self.symbols.intern("_fields"), field_names);
        attrs.set(self.symbols.intern("__match_args__"), field_names);
        for (at, field) in fields.iter().enumerate() {
            let getter = self.heap.value(Object::TupleGetter(at as u32));
            attrs.set(self.symbols.intern(field), getter);
        }
        let field_defaults = self.new_dict();
        let first = fields.len() - defaults.len();
        for (at, &value) in defaults.iter().enumerate() {
            // A string key cannot fail to hash.
            let _ = self.dict_set(field_defaults, names[first + at], value);
        }
        attrs.set(self.symbols.intern("_field_defaults"), field_defaults);
        let defaults = self.tuple(defaults);
        attrs.set(self.symbols.intern("__tern_defaults__"), defaults);
        let doc = self.string(format!("{name}({})", fields.join(", ")));
        attrs.set(self.symbols.intern("__doc__"), doc);
        for native in NAMED_METHODS {
            let method = self.heap.value(Object::MethodDescriptor {
                native,
                class,
                arguments: None,
            });
            attrs.set(self.symbols.intern(native.name), method);
        }
        let make = self.heap.value(Object::ClassMethod(Value::Native(&MAKE)));
        attrs.set(self.symbols.intern("_make"), make);
        self.heap.grew(attrs.size_in_bytes());
        if let Object::Class(data) = self.heap.get_mut(class) {
            data.mro = Box::new([class, tuple, object]);
            data.attrs = attrs;
        }
        class
    }

    /// A named tuple of a class with these items.
    pub(crate) fn named_tuple(&mut self, class: ObjRef, items: Vec<Value>) -> Value {
        self.heap.value(Object::Tuple(Tuple {
            items: items.into_boxed_slice(),
            class: Some(class),
            ..Tuple::default()
        }))
    }

    fn class_value(&self, class: ObjRef, name: &str) -> Option<Value> {
        let symbol = self.symbols.lookup(name)?;
        self.class_lookup(class, symbol)
    }

    pub(crate) fn named_tuple_fields(&self, class: ObjRef) -> Vec<std::rc::Rc<str>> {
        let fields = self.class_value(class, "_fields");
        match fields.and_then(|f| self.heap.object(f)) {
            Some(Object::Tuple(fields)) => fields
                .iter()
                .filter_map(|&f| self.heap.as_str(f).map(|t| t.into_rc()))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// What calling a class of named tuples gives.
    pub(crate) fn new_named_tuple(&mut self, class: ObjRef, args: &Args) -> VmResult<Value> {
        // The class that `namedtuple` made, which the messages name.
        let made = self
            .class(class)
            .mro
            .iter()
            .rev()
            .nth(2)
            .copied()
            .unwrap_or(class);
        let function = format!("{}.__new__", self.class(made).name);
        let fields = self.named_tuple_fields(class);
        let names: Vec<&str> = fields.iter().map(|f| &**f).collect();
        let defaults = match self
            .class_value(class, "__tern_defaults__")
            .and_then(|d| self.heap.object(d))
        {
            Some(Object::Tuple(defaults)) => defaults.to_vec(),
            _ => Vec::new(),
        };
        let required = names.len() - defaults.len().min(names.len());
        // The messages count the class among the arguments, as `__new__` gets it.
        let mut positional = vec!["_cls"];
        positional.extend(&names);
        let mut given = vec![Value::Obj(class)];
        given.extend_from_slice(&args.positional);
        let bound = Args {
            positional: given,
            keywords: args.keywords.clone(),
        }
        .bind(&function, 0, &positional, required + 1, &[])?;
        let items = bound[1..]
            .iter()
            .enumerate()
            .map(|(i, &v)| match v {
                Value::Undefined => defaults[i - required],
                v => v,
            })
            .collect();
        Ok(self.named_tuple(class, items))
    }
}

fn this_named(vm: &mut Vm, args: &Args) -> VmResult<(ObjRef, Vec<Value>)> {
    match vm.heap.object(args.get(0)) {
        Some(Object::Tuple(tuple)) if tuple.class.is_some() => {
            Ok((tuple.class.expect("seen"), tuple.to_vec()))
        }
        _ => Err(type_error("descriptor requires a named tuple")),
    }
}

fn asdict(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("_asdict")?;
    takes("_asdict", args.positional.len() - 1, 0, 0)?;
    let (class, items) = this_named(vm, &args)?;
    let fields = vm.named_tuple_fields(class);
    let dict = vm.new_dict();
    for (field, item) in fields.iter().zip(items) {
        let key = vm.string(field.clone());
        vm.dict_set(dict, key, item)?;
    }
    Ok(dict)
}

fn replace(vm: &mut Vm, args: Args) -> R {
    if args.positional.len() > 1 {
        return Err(type_error(format!(
            "_replace() takes 1 positional argument but {} were given",
            args.positional.len()
        )));
    }
    let (class, mut items) = this_named(vm, &args)?;
    let fields = vm.named_tuple_fields(class);
    let mut unknown = Vec::new();
    for (name, value) in &args.keywords {
        match fields.iter().position(|f| f == name) {
            Some(at) => items[at] = *value,
            None => unknown.push(super::super::repr::str_repr(name)),
        }
    }
    if !unknown.is_empty() {
        return Err(type_error(format!(
            "Got unexpected field names: [{}]",
            unknown.join(", ")
        )));
    }
    Ok(vm.named_tuple(class, items))
}

fn make(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("_make")?;
    takes("_make", args.positional.len() - 1, 1, 1)?;
    let Some((class, _)) = vm.as_class(args.positional[0]) else {
        return Err(type_error("_make() needs a class"));
    };
    let items = vm.sequence_items(args.positional[1])?;
    let fields = vm.named_tuple_fields(class).len();
    if items.len() != fields {
        return Err(type_error(format!(
            "Expected {fields} arguments, got {}",
            items.len()
        )));
    }
    Ok(vm.named_tuple(class, items))
}

table! { NAMED_METHODS:
    "_asdict" => asdict, "_replace" => replace, "__replace__" => replace,
}

static MAKE: Native = Native {
    name: "_make",
    func: make,
};

fn namedtuple(vm: &mut Vm, mut args: Args) -> R {
    let rename = args.keyword("rename");
    let defaults = args.keyword("defaults");
    let module = args.keyword("module");
    args.by_name("namedtuple", &["typename", "field_names"], 2)?;
    let rename = vm.flag(rename)?;
    let typename = vm.str_of(args.positional[0])?;
    let listed = args.positional[1];
    let mut fields: Vec<String> = match vm.text(listed) {
        Some(text) => text
            .replace(',', " ")
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        None => {
            let items = vm.sequence_items(listed)?;
            let roots = vm.root_all(&items);
            let mut fields = Vec::with_capacity(items.len());
            for item in items {
                fields.push(vm.str_of(item)?);
            }
            vm.roots.truncate(roots);
            fields
        }
    };
    let shown = |name: &str| super::super::repr::str_repr(name);
    if rename {
        let mut seen = std::collections::HashSet::new();
        for (at, field) in fields.iter_mut().enumerate() {
            vm.work(1)?;
            let new = seen.insert(field.clone());
            if !new
                || !is_identifier(field)
                || KEYWORDS.contains(&field.as_str())
                || field.starts_with('_')
            {
                *field = format!("_{at}");
            }
        }
    }
    for name in std::iter::once(&typename).chain(&fields) {
        if !is_identifier(name) {
            return Err(value_error(format!(
                "Type names and field names must be valid identifiers: {}",
                shown(name)
            )));
        }
        if KEYWORDS.contains(&name.as_str()) {
            return Err(value_error(format!(
                "Type names and field names cannot be a keyword: {}",
                shown(name)
            )));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for field in &fields {
        vm.work(1)?;
        if field.starts_with('_') && !rename {
            return Err(value_error(format!(
                "Field names cannot start with an underscore: {}",
                shown(field)
            )));
        }
        if !seen.insert(field) {
            return Err(value_error(format!(
                "Encountered duplicate field name: {}",
                shown(field)
            )));
        }
    }
    let defaults = match defaults {
        None | Some(Value::None) => Vec::new(),
        Some(defaults) => vm.sequence_items(defaults)?,
    };
    if defaults.len() > fields.len() {
        return Err(type_error("Got more default values than field names"));
    }
    let module = match module.and_then(|m| vm.text(m)) {
        Some(module) => module.to_string(),
        None => vm.running_module_name().to_string(),
    };
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    let class = vm.make_named_tuple(&typename, &fields, defaults, &module);
    Ok(Value::Obj(class))
}

pub(super) fn setup(vm: &mut Vm) -> Attributes {
    vec![
        ("deque", vm.type_object(TypeId::Deque)),
        ("defaultdict", vm.type_object(TypeId::DefaultDict)),
        ("OrderedDict", vm.type_object(TypeId::OrderedDict)),
        ("Counter", vm.type_object(TypeId::Counter)),
        ("namedtuple", Value::Native(&NAMEDTUPLE)),
    ]
}

static NAMEDTUPLE: Native = Native {
    name: "namedtuple",
    func: namedtuple,
};
