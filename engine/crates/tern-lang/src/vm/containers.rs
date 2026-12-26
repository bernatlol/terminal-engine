//! Dictionaries, sets, lists and the subscripts of the built-in containers.

use crate::ast::BinOp;

use super::Vm;
use super::dict::Dict;
use super::dict::DictKind;
use super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::hash::HashError;
use super::object::{Iter, Object, PyStr, Range, ViewKind};
use super::ops::{check_length, too_deep};
use super::set::{Probe, Set};
use super::special::Special;
use super::value::Value;

/// Largest sequence built from an iterable, to fail instead of exhausting the memory.
const MAX_ITEMS: u64 = 1 << 28;

fn no_memory() -> Box<super::PyError> {
    error(ExcKind::MemoryError, "out of memory")
}

/// Room for `additional` more values, or `MemoryError`. A `Vec` that grows without being asked first
/// ends the process when the system has no memory left to give it.
pub(super) fn reserve(items: &mut Vec<Value>, additional: usize) -> VmResult<()> {
    items.try_reserve(additional).map_err(|_| no_memory())
}

/// The items of `a` followed by those of `b`, as a new vector: with `b` empty, a copy of `a`.
pub(super) fn joined(a: &[Value], b: &[Value]) -> VmResult<Vec<Value>> {
    let mut items = Vec::new();
    items
        .try_reserve_exact(a.len() + b.len())
        .map_err(|_| no_memory())?;
    items.extend_from_slice(a);
    items.extend_from_slice(b);
    Ok(items)
}

/// The first index, the step and the number of items a slice selects from `length` items.
#[derive(Clone, Copy)]
pub(super) struct SliceRange {
    pub start: i64,
    pub step: i64,
    pub count: usize,
}

impl SliceRange {
    pub fn indexes(self) -> impl Iterator<Item = usize> {
        (0..self.count).map(move |i| (self.start + i as i64 * self.step) as usize)
    }
}

fn bound(part: Value) -> VmResult<Option<i64>> {
    match part {
        Value::None => Ok(None),
        Value::Int(i) => Ok(Some(i)),
        Value::Bool(b) => Ok(Some(i64::from(b))),
        _ => Err(type_error(
            "slice indices must be integers or None or have an __index__ method",
        )),
    }
}

/// CPython's `PySlice_AdjustIndices`: the first position, the stop, the step and the number of
/// positions. In `i128`, since a `range` can have more items than the largest `i64`.
fn adjust_slice(parts: &[Value; 3], length: i128) -> VmResult<(i128, i128, i64, i128)> {
    let step = bound(parts[2])?.unwrap_or(1);
    if step == 0 {
        return Err(value_error("slice step cannot be zero"));
    }
    let step = step.max(-i64::MAX);
    let (low, high) = if step < 0 {
        (-1, length - 1)
    } else {
        (0, length)
    };
    let adjust = |part: Option<i64>, missing: i128| match part.map(i128::from) {
        None => missing,
        Some(i) if i < 0 => (i + length).max(low),
        Some(i) => i.min(high),
    };
    let start = adjust(bound(parts[0])?, if step < 0 { high } else { low });
    let stop = adjust(bound(parts[1])?, if step < 0 { low } else { high });
    let distance = if step < 0 { start - stop } else { stop - start };
    let count = if distance <= 0 {
        0
    } else {
        (distance - 1) / i128::from(step.unsigned_abs()) + 1
    };
    Ok((start, stop, step, count))
}

/// The positions a slice selects from a sequence held in memory.
pub(super) fn slice_range(parts: &[Value; 3], length: usize) -> VmResult<SliceRange> {
    let (start, _, step, count) = adjust_slice(parts, length as i128)?;
    // Everything is within `-1..=length`, and a sequence in memory is far shorter than `i64::MAX`.
    Ok(SliceRange {
        start: start as i64,
        step,
        count: count as usize,
    })
}

/// `sequence[start:stop:step]`, for the items of a list or a tuple.
fn sliced(items: &[Value], parts: &[Value; 3]) -> VmResult<Vec<Value>> {
    let selected = slice_range(parts, items.len())?;
    let mut result = Vec::new();
    reserve(&mut result, selected.count)?;
    result.extend(selected.indexes().map(|i| items[i]));
    Ok(result)
}

/// A position for an index that may count from the end.
pub(super) fn position(index: i64, length: usize) -> Option<usize> {
    let index = if index < 0 {
        index.checked_add(length as i64)?
    } else {
        index
    };
    usize::try_from(index).ok().filter(|&i| i < length)
}

/// `range[start:stop:step]`: the positions of the slice, mapped to the values of the range.
fn slice_of_range(range: Range, parts: &[Value; 3]) -> VmResult<Range> {
    let (start, stop, step, _) = adjust_slice(parts, i128::from(range.len()))?;
    let at = |position: i128| {
        position
            .checked_mul(i128::from(range.step))
            .and_then(|offset| offset.checked_add(i128::from(range.start)))
            .and_then(|value| i64::try_from(value).ok())
            .ok_or_else(overflow)
    };
    Ok(Range {
        start: at(start)?,
        stop: at(stop)?,
        step: range.step.checked_mul(step).ok_or_else(overflow)?,
    })
}

impl Vm {
    // ----- Hashing -----

    pub(super) fn hash_for_dict(&mut self, key: Value) -> VmResult<u64> {
        self.hash_as(key, "dict key")
    }

    pub(super) fn hash_for_set(&mut self, key: Value) -> VmResult<u64> {
        self.hash_as(key, "set element")
    }

    fn hash_as(&mut self, key: Value, role: &str) -> VmResult<u64> {
        let refused = |vm: &Vm, why: &str| {
            type_error(format!(
                "cannot use '{}' as a {role} ({why})",
                vm.type_name(key)
            ))
        };
        match self.hash_of(key) {
            Ok(Ok(hash)) => Ok(hash),
            Ok(Err(HashError::Unhashable(inner))) => {
                Err(refused(self, &format!("unhashable type: '{inner}'")))
            }
            Ok(Err(HashError::TooDeep | HashError::NeedsMachine)) => Err(too_deep()),
            // CPython words a `TypeError` of a `__hash__` anew, but none of its subclasses.
            Err(e) if e.kind == ExcKind::TypeError => {
                if e.value.is_undefined() {
                    Err(refused(self, &e.message))
                } else if self.class_of(e.value) == self.exc_types[ExcKind::TypeError as usize] {
                    let roots = self.root_all(&[e.value, key]);
                    let why = self.str_of(e.value)?;
                    self.roots.truncate(roots);
                    Err(refused(self, &why))
                } else {
                    Err(e)
                }
            }
            Err(e) => Err(e),
        }
    }

    // ----- Dictionaries -----

    pub(super) fn new_dict(&mut self) -> Value {
        self.heap.value(Object::Dict(Box::default()))
    }

    /// The dictionary behind a value the caller knows is one.
    pub(super) fn dict(&self, value: Value) -> &Dict {
        match self.heap.object(value) {
            Some(Object::Dict(dict)) => dict,
            _ => unreachable!("the value is a dictionary"),
        }
    }

    pub(super) fn dict_mut(&mut self, value: Value) -> &mut Dict {
        match value {
            Value::Obj(r) => match self.heap.get_mut(r) {
                Object::Dict(dict) => dict,
                _ => unreachable!("the value is a dictionary"),
            },
            _ => unreachable!("the value is a dictionary"),
        }
    }

    pub(super) fn dict_len(&self, value: Value) -> usize {
        self.dict(value).len()
    }

    pub(super) fn dict_get(&mut self, dict: Value, key: Value) -> VmResult<Option<Value>> {
        let hash = self.hash_for_dict(key)?;
        let found = self.dict_find(dict, hash, key)?;
        Ok(found.map(|at| self.dict(dict).entry(at).1))
    }

    pub(super) fn dict_set(&mut self, dict: Value, key: Value, value: Value) -> VmResult<()> {
        let hash = self.hash_for_dict(key)?;
        self.dict_insert(dict, hash, key, value)
    }

    pub(super) fn dict_insert(
        &mut self,
        dict: Value,
        hash: u64,
        key: Value,
        value: Value,
    ) -> VmResult<()> {
        let roots = self.root_all(&[key, value]);
        let found = self.dict_find(dict, hash, key)?;
        self.roots.truncate(roots);
        match found {
            Some(at) => self.dict_mut(dict).set_value(at, value),
            None => self.dict_push(dict, hash, key, value),
        }
        Ok(())
    }

    /// Adds a key that the dictionary does not have.
    pub(super) fn dict_push(&mut self, dict: Value, hash: u64, key: Value, value: Value) {
        let custom = self.needs_machine(key);
        let table = self.dict_mut(dict);
        table.custom |= custom;
        table.push(hash, key, value);
        self.heap.grew(Dict::ENTRY_BYTES);
    }

    /// Removes a key and returns its value, if it is there.
    pub(super) fn dict_remove(&mut self, dict: Value, key: Value) -> VmResult<Option<Value>> {
        let hash = self.hash_for_dict(key)?;
        let found = self.dict_find(dict, hash, key)?;
        Ok(found.map(|at| self.dict_mut(dict).remove(at).1))
    }

    /// The error of a key that is not there. The exception has the key itself as its argument, and
    /// prints it with `repr`.
    pub(super) fn key_error(&mut self, key: Value) -> Box<super::PyError> {
        // Printing an object may run code, which Python only does if the error is printed.
        if self.needs_machine(key) {
            let mut e = error(ExcKind::KeyError, "");
            e.payload = key;
            return e;
        }
        match self.repr_of(key) {
            Ok(text) => {
                let mut e = error(ExcKind::KeyError, text);
                e.payload = key;
                e
            }
            Err(e) => e,
        }
    }

    /// Adds to a dictionary the entries of another one, or the key and value pairs of an iterable.
    pub(super) fn dict_update(&mut self, dict: Value, other: Value) -> VmResult<()> {
        if self.has_keys(other)? {
            return self.update_from_mapping(dict, other);
        }
        if matches!(self.heap.object(other), Some(Object::Dict(_))) {
            let roots = self.root_all(&[dict, other]);
            // Into an empty dictionary the entries go as they are, without comparing them.
            let empty = self.dict(dict).is_empty();
            for (hash, key, value) in self.rooted_entries(other) {
                match empty {
                    true => self.dict_push(dict, hash, key, value),
                    false => self.dict_insert(dict, hash, key, value)?,
                }
            }
            self.roots.truncate(roots);
            return Ok(());
        }
        // Each pair goes in as it arrives: the iterable may read the dictionary, or raise halfway.
        let roots = self.root_all(&[dict, other]);
        let iterator = self.iterator(other)?;
        self.roots.push(iterator);
        let mark = self.roots.len();
        let mut i = 0_usize;
        while let Some(pair) = self.next_in_loop(iterator)? {
            self.roots.truncate(mark);
            self.roots.push(pair);
            let iterable = matches!(
                self.heap.object(pair),
                Some(
                    Object::Str(_)
                        | Object::List(_)
                        | Object::Tuple(_)
                        | Object::Dict(_)
                        | Object::Set(_)
                        | Object::Range(_)
                        | Object::Iter(_)
                        | Object::View { .. }
                )
            ) || self.is_instance(pair) && self.is_iterable(pair);
            if !iterable {
                self.roots.truncate(roots);
                return Err(type_error(format!(
                    "cannot convert dictionary update sequence element #{i} to a sequence"
                )));
            }
            let items = self.sequence_items(pair)?;
            self.roots.extend_from_slice(&items);
            let &[key, value] = &items[..] else {
                self.roots.truncate(roots);
                return Err(value_error(format!(
                    "dictionary update sequence element #{i} has length {}; 2 is required",
                    items.len()
                )));
            };
            self.dict_set(dict, key, value)?;
            i += 1;
        }
        self.roots.truncate(roots);
        Ok(())
    }

    /// Whether a value is an object that works as a mapping: it has `keys`.
    fn has_keys(&mut self, value: Value) -> VmResult<bool> {
        if !self.is_instance(value) {
            return Ok(false);
        }
        match self.get_attribute(value, "keys") {
            Ok(_) => Ok(true),
            Err(e) if e.kind.is_a(ExcKind::AttributeError) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Adds to a dictionary what `keys()` and `[]` of a mapping give.
    fn update_from_mapping(&mut self, dict: Value, mapping: Value) -> VmResult<()> {
        let roots = self.root_all(&[dict, mapping]);
        let method = self.get_attribute(mapping, "keys")?;
        self.roots.push(method);
        let keys = self.call_value(method, &[])?;
        self.roots.push(keys);
        let iterator = self.iterator(keys)?;
        self.roots.push(iterator);
        let slot = self.roots.len();
        self.roots.extend([Value::Undefined; 2]);
        while let Some(key) = self.next_in_loop(iterator)? {
            self.roots[slot] = key;
            let value = self.get_item(mapping, key)?;
            self.roots[slot + 1] = value;
            self.dict_set(dict, key, value)?;
        }
        self.roots.truncate(roots);
        Ok(())
    }

    /// `{**other}` in a display, or `**other` in a call of `function`.
    pub(super) fn merge_mapping(
        &mut self,
        dict: Value,
        other: Value,
        function: Option<Value>,
    ) -> VmResult<()> {
        let name = function.map(|f| self.callable_name(f));
        let roots = self.roots.len();
        let mut other = other;
        if self.has_keys(other)? {
            let copy = self.new_dict();
            self.roots.push(copy);
            self.update_from_mapping(copy, other)?;
            other = copy;
        }
        if !matches!(self.heap.object(other), Some(Object::Dict(_))) {
            let kind = self.type_name(other);
            return Err(type_error(match name {
                Some(name) => format!("{name}() argument after ** must be a mapping, not {kind}"),
                None => format!("'{kind}' object is not a mapping"),
            }));
        }
        self.roots.push(other);
        for (hash, key, value) in self.rooted_entries(other) {
            if let Some(name) = &name
                && self.dict_find(dict, hash, key)?.is_some()
            {
                let key = self.heap.as_str(key);
                let key = key.as_deref().unwrap_or_default();
                return Err(type_error(format!(
                    "{name}() got multiple values for keyword argument '{key}'"
                )));
            }
            self.dict_insert(dict, hash, key, value)?;
        }
        self.roots.truncate(roots);
        Ok(())
    }

    // ----- Sets -----

    pub(super) fn new_set(&mut self, frozen: bool) -> Value {
        self.heap.value(Object::Set(Box::new(Set::new(frozen))))
    }

    pub(super) fn set(&self, value: Value) -> &Set {
        match self.heap.object(value) {
            Some(Object::Set(set)) => set,
            _ => unreachable!("the value is a set"),
        }
    }

    pub(super) fn set_mut(&mut self, value: Value) -> &mut Set {
        match value {
            Value::Obj(r) => match self.heap.get_mut(r) {
                Object::Set(set) => set,
                _ => unreachable!("the value is a set"),
            },
            _ => unreachable!("the value is a set"),
        }
    }

    pub(super) fn set_insert(&mut self, set: Value, hash: u64, key: Value) -> VmResult<()> {
        if let Probe::Vacant { at, reused } = self.set_probe(set, hash, key)? {
            self.set_put(set, at, reused, hash, key);
        }
        Ok(())
    }

    /// Adds a member that is known to differ from all the others, without comparing it.
    fn set_insert_distinct(&mut self, set: Value, hash: u64, key: Value) {
        let (at, reused) = self.set(set).vacant(hash);
        self.set_put(set, at, reused, hash, key);
    }

    fn set_put(&mut self, set: Value, at: usize, reused: bool, hash: u64, key: Value) {
        let custom = self.needs_machine(key);
        let before = self.set(set).size_in_bytes();
        let table = self.set_mut(set);
        table.custom |= custom;
        table.insert(at, reused, hash, key);
        let after = self.set(set).size_in_bytes();
        self.heap.grew(after.saturating_sub(before));
    }

    /// Makes room for `incoming` more members at once. The new table is reported here, since the
    /// insertions that follow find it already big enough.
    fn set_reserve_merge(&mut self, set: Value, incoming: usize) {
        let before = self.set(set).size_in_bytes();
        self.set_mut(set).reserve_merge(incoming);
        let after = self.set(set).size_in_bytes();
        self.heap.grew(after.saturating_sub(before));
    }

    pub(super) fn set_add(&mut self, set: Value, key: Value) -> VmResult<()> {
        let hash = self.hash_for_set(key)?;
        self.set_insert(set, hash, key)
    }

    /// Removes a member; false when it was not there.
    pub(super) fn set_discard(&mut self, set: Value, hash: u64, key: Value) -> VmResult<bool> {
        Ok(match self.set_probe(set, hash, key)? {
            Probe::Found(at) => {
                self.set_mut(set).remove(at);
                true
            }
            Probe::Vacant { .. } => false,
        })
    }

    /// Adds every item of an iterable to a set.
    pub(super) fn set_update(&mut self, set: Value, iterable: Value) -> VmResult<()> {
        self.check_range_length(iterable)?;
        if matches!(self.heap.object(iterable), Some(Object::Set(_))) {
            return self.merge_set(set, iterable);
        }
        if matches!(self.heap.object(iterable), Some(Object::Dict(_))) {
            let roots = self.root_all(&[set, iterable]);
            let entries = self.rooted_entries(iterable);
            self.set_reserve_merge(set, entries.len());
            for (hash, key, _) in entries {
                self.set_insert(set, hash, key)?;
            }
            self.roots.truncate(roots);
            return Ok(());
        }
        let iterator = self.iterator(iterable)?;
        let roots = self.roots.len();
        self.roots.push(iterator);
        while let Some(item) = self.next_in_loop(iterator)? {
            // The set keeps what it takes; a repeated item needs no root.
            self.set_add(set, item)?;
        }
        self.roots.truncate(roots);
        Ok(())
    }

    /// `|`, `&`, `-` and `^` between two sets, or their in-place forms. The result is of the type of
    /// `a`.
    pub(super) fn set_operator(
        &mut self,
        op: BinOp,
        a: Value,
        b: Value,
        inplace: bool,
    ) -> VmResult<Value> {
        let frozen = self.set(a).frozen;
        let inplace = inplace && !frozen;
        let roots = self.roots.len();
        let result = self.set_operator_rooted(op, a, b, inplace, frozen);
        self.roots.truncate(roots);
        result
    }

    fn set_operator_rooted(
        &mut self,
        op: BinOp,
        a: Value,
        b: Value,
        inplace: bool,
        frozen: bool,
    ) -> VmResult<Value> {
        Ok(match op {
            BinOp::BitOr => {
                let result = match inplace {
                    true => a,
                    false => self.copy_set(a, frozen)?,
                };
                self.roots.push(result);
                // Merging a set into its own copy could still grow the table.
                if !a.identical(b) {
                    self.set_update(result, b)?;
                }
                result
            }
            BinOp::BitAnd => {
                let result = self.intersect(a, b)?;
                if inplace {
                    // `a &= b` keeps the identity of `a`.
                    self.set_replace(a, result);
                    a
                } else {
                    result
                }
            }
            BinOp::Sub => {
                if inplace {
                    self.difference_update(a, b)?;
                    a
                } else {
                    self.difference(a, b)?
                }
            }
            _ => {
                if inplace {
                    self.symmetric_difference_update(a, b)?;
                    a
                } else {
                    self.symmetric_difference(a, b)?
                }
            }
        })
    }

    /// `set.intersection`: a new set of the type of `a` with the members of `a` found in `other`.
    pub(super) fn intersect(&mut self, a: Value, other: Value) -> VmResult<Value> {
        let frozen = self.set(a).frozen;
        if a.identical(other) {
            return self.copy_set(a, frozen);
        }
        let result = self.new_set(frozen);
        let roots = self.roots.len();
        self.roots.push(result);
        if matches!(self.heap.object(other), Some(Object::Set(_))) {
            // The smaller of the two is walked.
            let (walked, looked_up) = if self.set(other).len() > self.set(a).len() {
                (a, other)
            } else {
                (other, a)
            };
            for (hash, key) in self.rooted_members(walked) {
                if self.set_contains(looked_up, hash, key)? {
                    self.set_insert(result, hash, key)?;
                }
            }
        } else {
            let iterator = self.iterator(other)?;
            self.roots.push(iterator);
            while let Some(item) = self.next_in_loop(iterator)? {
                let slot = self.root_all(&[item]);
                let hash = self.hash_for_set(item)?;
                if self.set_contains(a, hash, item)? {
                    self.set_insert(result, hash, item)?;
                }
                self.roots.truncate(slot);
            }
        }
        self.roots.truncate(roots);
        Ok(result)
    }

    /// Gives `target` the contents of `body`, which is emptied.
    pub(super) fn set_replace(&mut self, target: Value, body: Value) {
        let taken = std::mem::replace(self.set_mut(body), Set::new(false));
        self.set_mut(target).take_body(taken);
    }

    /// A key as `discard` and `remove` look it up: a set is looked up as its frozen copy.
    pub(super) fn discard_key(&mut self, key: Value) -> VmResult<(u64, Value)> {
        if matches!(self.heap.object(key), Some(Object::Set(inner)) if !inner.frozen) {
            let frozen = self.copy_set(key, true)?;
            return Ok((self.hash_for_set(frozen)?, frozen));
        }
        Ok((self.hash_for_set(key)?, key))
    }

    /// `set.difference_update` with one argument.
    pub(super) fn difference_update(&mut self, set: Value, other: Value) -> VmResult<()> {
        if set.identical(other) {
            self.set_mut(set).clear();
            return Ok(());
        }
        let roots = self.roots.len();
        if matches!(self.heap.object(other), Some(Object::Set(_))) {
            // A much larger set is first cut down to what the two share.
            let other = if self.set(other).len() >> 3 > self.set(set).len() {
                self.intersect(set, other)?
            } else {
                other
            };
            for (hash, key) in self.rooted_members(other) {
                self.set_discard(set, hash, key)?;
            }
        } else {
            let iterator = self.iterator(other)?;
            self.roots.push(iterator);
            while let Some(item) = self.next_in_loop(iterator)? {
                let slot = self.root_all(&[item]);
                let (hash, key) = self.discard_key(item)?;
                self.set_discard(set, hash, key)?;
                self.roots.truncate(slot);
            }
        }
        self.roots.truncate(roots);
        self.set_mut(set).drop_dummies();
        Ok(())
    }

    /// `set.difference` with one argument.
    pub(super) fn difference(&mut self, a: Value, other: Value) -> VmResult<Value> {
        let frozen = self.set(a).frozen;
        if a.identical(other) {
            return Ok(self.new_set(frozen));
        }
        let sized = match self.heap.object(other) {
            Some(Object::Set(set)) => Some(set.len()),
            Some(Object::Dict(dict)) => Some(dict.len()),
            _ => None,
        };
        // When there is much more to keep than to remove, or `other` cannot be looked into, a
        // copy loses the members of `other`; else the members to keep go to a new set.
        match sized {
            Some(size) if self.set(a).len() >> 2 <= size => {}
            _ => {
                let result = self.copy_set(a, frozen)?;
                let roots = self.roots.len();
                self.roots.push(result);
                self.difference_update(result, other)?;
                self.roots.truncate(roots);
                return Ok(result);
            }
        }
        let result = self.new_set(frozen);
        let roots = self.root_all(&[result]);
        let in_dict = matches!(self.heap.object(other), Some(Object::Dict(_)));
        for (hash, key) in self.rooted_members(a) {
            let found = if in_dict {
                self.dict_find(other, hash, key)?.is_some()
            } else {
                self.set_contains(other, hash, key)?
            };
            if !found {
                self.set_insert(result, hash, key)?;
            }
        }
        self.roots.truncate(roots);
        Ok(result)
    }

    /// Adds what `set` lacks of `keys` and removes what it has of them.
    fn set_toggle(&mut self, set: Value, keys: Vec<(u64, Value)>) -> VmResult<()> {
        let roots = self.root_all(&[set]);
        self.roots.extend(keys.iter().map(|&(_, key)| key));
        for (hash, key) in keys {
            self.work(1)?;
            if !self.set_discard(set, hash, key)? {
                self.set_insert(set, hash, key)?;
            }
        }
        self.roots.truncate(roots);
        Ok(())
    }

    /// `set.symmetric_difference_update`.
    pub(super) fn symmetric_difference_update(&mut self, set: Value, other: Value) -> VmResult<()> {
        if set.identical(other) {
            self.set_mut(set).clear();
            return Ok(());
        }
        let roots = self.roots.len();
        let keys = match self.heap.object(other) {
            Some(Object::Dict(dict)) => dict
                .hashed_entries()
                .into_iter()
                .map(|(hash, key, _)| (hash, key))
                .collect(),
            Some(Object::Set(other)) => other.hashed_keys(),
            _ => {
                let others = self.new_set(false);
                self.roots.push(others);
                self.set_update(others, other)?;
                self.set(others).hashed_keys()
            }
        };
        self.set_toggle(set, keys)?;
        self.roots.truncate(roots);
        Ok(())
    }

    /// `set.symmetric_difference`: the members of `other`, toggled by those of `a`.
    pub(super) fn symmetric_difference(&mut self, a: Value, other: Value) -> VmResult<Value> {
        let frozen = self.set(a).frozen;
        let result = self.new_set(frozen);
        let roots = self.roots.len();
        self.roots.push(result);
        // Built as a copy of `other`: a merge when it is a set.
        self.set_update(result, other)?;
        let keys = self.set(a).hashed_keys();
        self.set_toggle(result, keys)?;
        self.roots.truncate(roots);
        Ok(result)
    }

    pub(super) fn copy_set(&mut self, source: Value, frozen: bool) -> VmResult<Value> {
        let copy = self.new_set(frozen);
        let roots = self.root_all(&[copy]);
        self.merge_set(copy, source)?;
        self.roots.truncate(roots);
        Ok(copy)
    }

    /// CPython's `set_merge`: everything of the set `source` goes into `set`.
    fn merge_set(&mut self, set: Value, source: Value) -> VmResult<()> {
        let incoming = self.set(source).len();
        if set.identical(source) || incoming == 0 {
            return Ok(());
        }
        self.work(incoming)?;
        self.set_reserve_merge(set, incoming);
        // An empty table takes the slots as they are, when the two have the same shape.
        if self.set(set).takes_layout_of(self.set(source)) {
            let layout = self.set(source).clone();
            self.set_mut(set).copy_layout(&layout);
            return Ok(());
        }
        // Into an empty set the members go without being compared, which they were already.
        let empty = self.set(set).is_empty();
        let roots = self.root_all(&[set, source]);
        for (hash, key) in self.rooted_members(source) {
            match empty {
                true => self.set_insert_distinct(set, hash, key),
                false => self.set_insert(set, hash, key)?,
            }
        }
        self.roots.truncate(roots);
        Ok(())
    }

    // ----- Views of dictionaries, as `Objects/dictobject.c` combines them -----

    /// A new set with the members of `value`, built as CPython builds it for a view operator.
    fn set_of(&mut self, value: Value) -> VmResult<Value> {
        // The keys of a view are copied from the dictionary itself.
        let source = match self.heap.object(value) {
            Some(&Object::View {
                dict,
                kind: ViewKind::Keys,
            }) => Value::Obj(dict),
            _ => value,
        };
        let set = self.new_set(false);
        self.roots.push(set);
        self.set_update(set, source)?;
        Ok(set)
    }

    /// `a op b` with `|`, `&`, `-` or `^`, when one of the two is a view of keys or items.
    pub(super) fn view_operator(&mut self, op: BinOp, a: Value, b: Value) -> VmResult<Value> {
        let roots = self.roots.len();
        let result = self.view_operator_rooted(op, a, b);
        self.roots.truncate(roots);
        result
    }

    fn view_operator_rooted(&mut self, op: BinOp, a: Value, b: Value) -> VmResult<Value> {
        if op == BinOp::BitAnd {
            let (mut view, mut other) = if self.is_set_view(a) { (a, b) } else { (b, a) };
            // A set at least as large does the work itself.
            if matches!(self.heap.object(other), Some(Object::Set(s)) if !s.frozen)
                && self.set_len(view) <= self.set_len(other)
            {
                return self.intersect(other, view);
            }
            if self.is_set_view(other) && self.set_len(other) > self.set_len(view) {
                (view, other) = (other, view);
            }
            let result = self.new_set(false);
            self.roots.push(result);
            let iterator = self.iterator(other)?;
            self.roots.push(iterator);
            let slot = self.roots.len();
            self.roots.push(Value::Undefined);
            while let Some(item) = self.next_in_loop(iterator)? {
                self.roots[slot] = item;
                if self.contains(view, item)? {
                    self.set_add(result, item)?;
                }
            }
            return Ok(result);
        }
        if op == BinOp::BitXor
            && let (Some(left), Some(right)) = (self.items_view(a), self.items_view(b))
        {
            return self.items_xor(left, right);
        }
        let result = self.set_of(a)?;
        match op {
            BinOp::BitOr => self.set_update(result, b)?,
            BinOp::Sub => self.difference_update(result, b)?,
            _ => self.symmetric_difference_update(result, b)?,
        }
        Ok(result)
    }

    /// The dictionary of a view of items.
    fn items_view(&self, value: Value) -> Option<Value> {
        match self.heap.object(value) {
            Some(&Object::View {
                dict,
                kind: ViewKind::Items,
            }) => Some(Value::Obj(dict)),
            _ => None,
        }
    }

    /// `left.items() ^ right.items()`: the pairs of one that the other does not have. The values
    /// need not be hashable when they are equal.
    fn items_xor(&mut self, left: Value, right: Value) -> VmResult<Value> {
        let rest = self.new_dict();
        self.roots.push(rest);
        self.dict_update(rest, left)?;
        let result = self.new_set(false);
        self.roots.push(result);
        for (hash, key, value) in self.rooted_entries(right) {
            let found = self.dict_find(rest, hash, key)?;
            let same = match found {
                Some(at) => {
                    let other = self.dict(rest).entry(at).1;
                    self.roots.push(other);
                    self.same_or_equal(other, value)?
                }
                None => false,
            };
            match found {
                Some(at) if same => {
                    self.dict_mut(rest).remove(at);
                }
                _ => {
                    let pair = self.tuple(vec![key, value]);
                    self.roots.push(pair);
                    self.set_add(result, pair)?;
                }
            }
        }
        for (_, key, value) in self.rooted_entries(rest) {
            let pair = self.tuple(vec![key, value]);
            self.roots.push(pair);
            self.set_add(result, pair)?;
        }
        Ok(result)
    }

    // ----- Lists -----

    /// The item of a list or a tuple at a position, as it is now.
    pub(super) fn sequence_item(&self, sequence: Value, at: usize) -> Option<Value> {
        match self.heap.object(sequence) {
            Some(Object::List(items)) => items.get(at).copied(),
            Some(Object::Tuple(items)) => items.get(at).copied(),
            _ => None,
        }
    }

    /// How many items a list or a tuple has now.
    pub(super) fn sequence_len(&self, sequence: Value) -> usize {
        match self.heap.object(sequence) {
            Some(Object::List(items)) => items.len(),
            Some(Object::Tuple(items)) => items.len(),
            _ => 0,
        }
    }

    /// The first position where two lists or tuples differ, if they do before one ends. The two
    /// are read as they are at each step, since comparing can run code that changes them; the
    /// caller keeps them rooted.
    pub(super) fn first_difference(&mut self, a: Value, b: Value) -> VmResult<Option<usize>> {
        let mut at = 0;
        while let (Some(x), Some(y)) = (self.sequence_item(a, at), self.sequence_item(b, at)) {
            let roots = self.root_all(&[x, y]);
            let same = self.same_or_equal(x, y);
            self.roots.truncate(roots);
            if !same? {
                return Ok(Some(at));
            }
            at += 1;
        }
        Ok(None)
    }

    pub(super) fn list_items(&self, value: Value) -> &Vec<Value> {
        match self.heap.object(value) {
            Some(Object::List(items)) => items,
            _ => unreachable!("the value is a list"),
        }
    }

    pub(super) fn list_mut(&mut self, value: Value) -> &mut Vec<Value> {
        match value {
            Value::Obj(r) => match self.heap.get_mut(r) {
                Object::List(items) => items,
                _ => unreachable!("the value is a list"),
            },
            _ => unreachable!("the value is a list"),
        }
    }

    /// Fails at once when the iterable is a range, or an iterator over one, with more items than a
    /// container may hold: taking them one by one would fill the memory first.
    pub(super) fn check_range_length(&mut self, iterable: Value) -> VmResult<()> {
        let length = match self.heap.object(iterable) {
            Some(Object::Range(range)) => range.len(),
            Some(&Object::Iter(Iter::Range { left, .. })) => left,
            _ => 0,
        };
        if length > MAX_ITEMS {
            return Err(error(ExcKind::MemoryError, "the range is too long"));
        }
        self.check_memory((length as usize).saturating_mul(size_of::<Value>()))
    }

    /// The items of any iterable, in order. The result is not rooted: store it, or root it, before
    /// calling back into Tern.
    pub(super) fn sequence_items(&mut self, iterable: Value) -> VmResult<Vec<Value>> {
        match self.heap.object(iterable) {
            Some(Object::List(_) | Object::Tuple(_))
                if self.named_override(iterable, Special::Iter).is_none() =>
            {
                let length = self.sequence_len(iterable);
                self.check_memory(length * size_of::<Value>())?;
                self.work(length)?;
                return match self.heap.object(iterable) {
                    Some(Object::List(items)) => joined(items, &[]),
                    Some(Object::Tuple(items)) => joined(items, &[]),
                    _ => unreachable!("a list or a tuple"),
                };
            }
            _ => self.check_range_length(iterable)?,
        }
        let iterator = self.iterator(iterable)?;
        let start = self.roots.len();
        self.roots.push(iterator);
        let items = self
            .root_items(iterator)
            .and_then(|()| joined(&self.roots[start + 1..], &[]));
        self.roots.truncate(start);
        items
    }

    /// `len()` of an object that is about to be copied into a list: CPython asks for it to make
    /// room, and ignores a `TypeError`.
    pub(super) fn length_hint(&mut self, iterable: Value) -> VmResult<()> {
        if self.special(iterable, Special::Len).is_some() {
            match self.instance_length(iterable) {
                Err(e) if e.kind.is_a(ExcKind::TypeError) => {}
                result => {
                    result?;
                }
            }
        }
        Ok(())
    }

    /// The items of an iterable that a list is made of.
    pub(super) fn copied_items(&mut self, iterable: Value) -> VmResult<Vec<Value>> {
        if !self.is_instance(iterable) {
            return self.sequence_items(iterable);
        }
        let iterator = self.iterator(iterable)?;
        let roots = self.root_all(&[iterator]);
        let items = self
            .length_hint(iterable)
            .and_then(|()| self.sequence_items(iterator));
        self.roots.truncate(roots);
        items
    }

    /// Takes every item of an iterator into the root list.
    fn root_items(&mut self, iterator: Value) -> VmResult<()> {
        loop {
            // With room to spare: advancing a `map` or a `zip` roots a few values of its own.
            reserve(&mut self.roots, 64)?;
            let Some(item) = self.next_in_loop(iterator)? else {
                break;
            };
            self.roots.push(item);
            if self.roots.len().is_multiple_of(4096) {
                self.check_memory(self.roots.len() * size_of::<Value>())?;
            }
            if self.roots.len() as u64 > MAX_ITEMS {
                return Err(error(ExcKind::MemoryError, "the iterable is too long"));
            }
        }
        Ok(())
    }

    /// `list.extend(iterable)`. The items are rooted by the list as they arrive.
    pub(super) fn extend(&mut self, list: Value, iterable: Value) -> VmResult<()> {
        match self.heap.object(iterable) {
            Some(Object::List(_) | Object::Tuple(_)) => {
                let items = self.sequence_items(iterable)?;
                check_length(self.list_items(list).len() + items.len())?;
                reserve(self.list_mut(list), items.len())?;
                self.heap.grew(items.len() * size_of::<Value>());
                self.list_mut(list).extend(items);
            }
            _ => {
                self.check_range_length(iterable)?;
                let iterator = self.iterator(iterable)?;
                let roots = self.roots.len();
                self.roots.push(iterator);
                self.length_hint(iterable)?;
                while let Some(item) = self.next_in_loop(iterator)? {
                    reserve(self.list_mut(list), 1)?;
                    self.list_mut(list).push(item);
                    self.heap.grew(size_of::<Value>());
                    if self.list_items(list).len() as u64 > MAX_ITEMS {
                        return Err(error(ExcKind::MemoryError, "the list is too long"));
                    }
                }
                self.roots.truncate(roots);
            }
        }
        Ok(())
    }

    /// What the errors about the arguments of a call name the function called.
    pub(super) fn callable_name(&self, callee: Value) -> String {
        if let Value::Native(native) = callee {
            return native.name.to_string();
        }
        match self.heap.object(callee) {
            Some(Object::Function(f)) => format!("__main__.{}", f.code.qualname),
            Some(Object::Class(class)) => class.name.to_string(),
            Some(&Object::BoundMethod { receiver, function }) => {
                if matches!(self.heap.object(function), Some(Object::Function(_))) {
                    return self.callable_name(function);
                }
                // `bool` has the methods of `int`.
                let kind = match &*self.type_name(receiver) {
                    "bool" => "int".to_string(),
                    kind => kind.to_string(),
                };
                format!("{kind}.{}", self.callable_name(function))
            }
            _ => self.type_name(callee).to_string(),
        }
    }

    /// `[*value]`.
    pub(super) fn extend_display(&mut self, list: Value, value: Value) -> VmResult<()> {
        if !self.is_iterable(value) {
            return Err(type_error(format!(
                "Value after * must be an iterable, not {}",
                self.type_name(value)
            )));
        }
        self.extend(list, value)
    }

    pub(super) fn is_iterable(&self, value: Value) -> bool {
        if matches!(self.heap.object(value), Some(Object::Class(c)) if c.meta.is_some()) {
            return true;
        }
        if self.is_instance(value) || self.named_override(value, Special::Iter).is_some() {
            return match self.special(value, Special::Iter) {
                Some(method) => !matches!(method, Value::None),
                None => self.special(value, Special::GetItem).is_some(),
            };
        }
        if self.as_iterating(value).is_some() {
            return true;
        }
        matches!(
            self.heap.object(value),
            Some(
                Object::Str(_)
                    | Object::List(_)
                    | Object::Tuple(_)
                    | Object::Dict(_)
                    | Object::Set(_)
                    | Object::Range(_)
                    | Object::Iter(_)
                    | Object::View { .. }
                    | Object::Deque(_)
            )
        )
    }

    // ----- Unpacking -----

    fn check_unpackable(&self, value: Value) -> VmResult<()> {
        if !self.is_iterable(value) {
            return Err(type_error(format!(
                "cannot unpack non-iterable {} object",
                self.type_name(value)
            )));
        }
        Ok(())
    }

    /// Replaces the iterable on top of the stack with its `n` items, the first one on top.
    pub(super) fn unpack(&mut self, n: usize) -> VmResult<()> {
        let value = *self.stack.last().expect("the value to unpack");
        let items = match self.heap.object(value) {
            Some(Object::Tuple(items))
                if items.len() == n && self.named_override(value, Special::Iter).is_none() =>
            {
                items.to_vec()
            }
            _ => self.exactly(value, n)?,
        };
        self.stack.pop();
        self.stack.extend(items.into_iter().rev());
        Ok(())
    }

    /// The `n` items of an iterable that must have that many. As CPython, it takes no more than one
    /// past them, so a huge or endless iterable fails at once.
    fn exactly(&mut self, value: Value, n: usize) -> VmResult<Vec<Value>> {
        self.check_unpackable(value)?;
        // CPython only says how many there are of the containers it can ask.
        let length = match self.heap.object(value) {
            Some(Object::List(items)) => Some(items.len()),
            Some(Object::Tuple(items)) if items.class.is_none() => Some(items.len()),
            Some(Object::Dict(dict)) => Some(dict.len()),
            _ => None,
        };
        if let Some(length) = length.filter(|&length| length > n) {
            return Err(value_error(format!(
                "too many values to unpack (expected {n}, got {length})"
            )));
        }
        let roots = self.roots.len();
        let iterator = self.iterator(value)?;
        self.roots.push(iterator);
        let mut items = Vec::with_capacity(n);
        while items.len() <= n {
            let Some(item) = self.next_in_loop(iterator)? else {
                break;
            };
            self.roots.push(item);
            items.push(item);
        }
        self.roots.truncate(roots);
        if items.len() < n {
            return Err(value_error(format!(
                "not enough values to unpack (expected {n}, got {})",
                items.len()
            )));
        }
        if items.len() > n {
            return Err(value_error(format!(
                "too many values to unpack (expected {n})"
            )));
        }
        Ok(items)
    }

    /// `a, *b, c = value`.
    pub(super) fn unpack_starred(&mut self, before: usize, after: usize) -> VmResult<()> {
        let value = *self.stack.last().expect("the value to unpack");
        self.check_unpackable(value)?;
        let mut items = self.sequence_items(value)?;
        if items.len() < before + after {
            return Err(value_error(format!(
                "not enough values to unpack (expected at least {}, got {})",
                before + after,
                items.len()
            )));
        }
        let tail = items.split_off(items.len() - after);
        let middle = items.split_off(before);
        let middle = self.list(middle);
        self.stack.pop();
        self.stack.extend(tail.into_iter().rev());
        self.stack.push(middle);
        self.stack.extend(items.into_iter().rev());
        Ok(())
    }

    // ----- Subscripts -----

    fn index_of(&self, index: Value, container: &str) -> VmResult<i64> {
        match index {
            Value::Int(i) => Ok(i),
            Value::Bool(b) => Ok(i64::from(b)),
            _ if let Some(i) = self.int_value(index) => Ok(i),
            _ if container == "string" => Err(type_error(format!(
                "string indices must be integers, not '{}'",
                self.type_name(index)
            ))),
            _ => Err(type_error(format!(
                "{container} indices must be integers or slices, not {}",
                self.type_name(index)
            ))),
        }
    }

    fn slice_parts(&self, index: Value) -> Option<[Value; 3]> {
        match self.heap.object(index) {
            Some(Object::Slice(parts)) => Some(**parts),
            _ => None,
        }
    }

    fn out_of_range(what: &str) -> Box<super::PyError> {
        error(ExcKind::IndexError, format!("{what} out of range"))
    }

    fn not_subscriptable(&self, value: Value) -> Box<super::PyError> {
        type_error(format!(
            "'{}' object is not subscriptable",
            self.type_name(value)
        ))
    }

    /// What `d[key]` gives for a key that the dictionary has not.
    fn missing_item(&mut self, dict: Value, key: Value) -> VmResult<Value> {
        match self.dict_kind(dict) {
            Some(DictKind::Counter) => Ok(Value::Int(0)),
            Some(DictKind::Default(factory)) if !matches!(factory, Value::None) => {
                let roots = self.root_all(&[dict, key, factory]);
                let value = self.call_value(factory, &[]);
                let result = value.and_then(|value| {
                    self.roots.push(value);
                    self.dict_set(dict, key, value)?;
                    Ok(value)
                });
                self.roots.truncate(roots);
                result
            }
            _ => Err(self.key_error(key)),
        }
    }

    /// `tuple[index]`, whatever the class of a named tuple says.
    pub(super) fn tuple_item(&mut self, tuple: Value, index: Value) -> VmResult<Value> {
        let slice = self.slice_parts(index);
        let Some(Object::Tuple(items)) = self.heap.object(tuple) else {
            return Err(self.not_subscriptable(tuple));
        };
        Ok(match slice {
            Some(parts) => {
                let items = sliced(items, &parts)?;
                self.check_memory(items.len() * size_of::<Value>())?;
                self.work(items.len())?;
                self.tuple(items)
            }
            None => {
                let i = self.index_of(index, "tuple")?;
                items[position(i, items.len()).ok_or_else(|| Self::out_of_range("tuple index"))?]
            }
        })
    }

    pub(super) fn get_item(&mut self, object: Value, index: Value) -> VmResult<Value> {
        let Value::Obj(r) = object else {
            return Err(self.not_subscriptable(object));
        };
        let slice = self.slice_parts(index);
        Ok(match self.heap.get(r) {
            Object::List(items) => match slice {
                Some(parts) => {
                    let items = sliced(items, &parts)?;
                    self.check_memory(items.len() * size_of::<Value>())?;
                    self.work(items.len())?;
                    self.list(items)
                }
                None => {
                    let i = self.index_of(index, "list")?;
                    items[position(i, items.len())
                        .ok_or_else(|| Self::out_of_range("list index"))?]
                }
            },
            Object::Tuple(_) if self.named_override(object, Special::GetItem).is_some() => {
                self.instance_get_item(object, index)?
            }
            Object::Tuple(_) => self.tuple_item(object, index)?,
            Object::Str(s) => match slice {
                Some(parts) => {
                    let selected = slice_range(&parts, s.chars)?;
                    let text = s.slice(selected.start, selected.step, selected.count);
                    self.check_memory(text.len())?;
                    self.work_bytes(text.len())?;
                    self.str_value(PyStr::new(text.into()))
                }
                None => {
                    let i = self.index_of(index, "string")?;
                    let at =
                        position(i, s.chars).ok_or_else(|| Self::out_of_range("string index"))?;
                    let c = s.char_at(at);
                    self.char_string(c)
                }
            },
            Object::Range(range) => {
                let range = *range;
                match slice {
                    Some(parts) => {
                        let sliced = slice_of_range(range, &parts)?;
                        self.heap.value(Object::Range(sliced))
                    }
                    None => {
                        let i = i128::from(self.index_of(index, "range")?);
                        let length = i128::from(range.len());
                        let at = if i < 0 { i + length } else { i };
                        if !(0..length).contains(&at) {
                            return Err(Self::out_of_range("range object index"));
                        }
                        Value::Int(range.get(at as u64))
                    }
                }
            }
            Object::Dict(_) => match self.dict_get(object, index)? {
                Some(value) => value,
                None => self.missing_item(object, index)?,
            },
            Object::Instance(_) => self.instance_get_item(object, index)?,
            Object::Deque(_) => self.deque_get(object, index)?,
            Object::Class(class) if class.meta.is_some() => {
                self.instance_get_item(object, index)?
            }
            // `list[int]` or `deque[int]`, as annotations write it.
            Object::Class(class)
                if class.builtin
                    && matches!(
                        &*class.name,
                        "list"
                            | "dict"
                            | "set"
                            | "tuple"
                            | "frozenset"
                            | "type"
                            | "deque"
                            | "defaultdict"
                            | "Counter"
                            | "OrderedDict"
                    ) =>
            {
                self.call_typing("_GenericAlias", &[object, index])?
            }
            _ => return Err(self.not_subscriptable(object)),
        })
    }

    /// The one-character string; those of ASCII are shared.
    pub(super) fn char_string(&mut self, c: char) -> Value {
        let mut buffer = [0; 4];
        let text: &str = c.encode_utf8(&mut buffer);
        if c.is_ascii() {
            self.intern(text)
        } else {
            self.string(text)
        }
    }

    pub(super) fn set_item(&mut self, object: Value, index: Value, value: Value) -> VmResult<()> {
        match self.heap.object(object) {
            Some(Object::List(items)) => {
                let length = items.len();
                if let Some(parts) = self.slice_parts(index) {
                    self.set_slice(object, parts, value)?;
                } else {
                    let i = self.index_of(index, "list")?;
                    let at = position(i, length)
                        .ok_or_else(|| Self::out_of_range("list assignment index"))?;
                    self.list_mut(object)[at] = value;
                }
                Ok(())
            }
            Some(Object::Dict(_)) => self.dict_set(object, index, value),
            Some(Object::Deque(_)) => self.deque_set(object, index, value),
            Some(Object::Instance(_)) => self.instance_set_item(object, index, value),
            Some(Object::Tuple(_))
                if self.overrides_any(object, &[Special::SetItem, Special::DelItem]) =>
            {
                self.instance_set_item(object, index, value)
            }
            _ => Err(type_error(format!(
                "'{}' object does not support item assignment",
                self.type_name(object)
            ))),
        }
    }

    /// `list[start:stop:step] = value`.
    fn set_slice(&mut self, list: Value, parts: [Value; 3], value: Value) -> VmResult<()> {
        // Bad indices are reported before the value is read.
        slice_range(&parts, 0)?;
        if !self.is_iterable(value) {
            return Err(type_error("must assign iterable to extended slice"));
        }
        // Reading the value can run Tern code that changes the length of the list, so the positions
        // are found afterwards, as CPython does.
        let new = self.sequence_items(value)?;
        let selected = slice_range(&parts, self.list_items(list).len())?;
        self.work(self.list_items(list).len())?;
        if selected.step == 1 {
            check_length(self.list_items(list).len() - selected.count + new.len())?;
            reserve(
                self.list_mut(list),
                new.len().saturating_sub(selected.count),
            )?;
            self.heap.grew(new.len() * size_of::<Value>());
            let start = selected.start as usize;
            self.list_mut(list)
                .splice(start..start + selected.count, new);
        } else {
            if new.len() != selected.count {
                return Err(value_error(format!(
                    "attempt to assign sequence of size {} to extended slice of size {}",
                    new.len(),
                    selected.count
                )));
            }
            let items = self.list_mut(list);
            for (i, item) in selected.indexes().zip(new) {
                items[i] = item;
            }
        }
        Ok(())
    }

    pub(super) fn delete_item(&mut self, object: Value, index: Value) -> VmResult<()> {
        match self.heap.object(object) {
            Some(Object::List(items)) => {
                let length = items.len();
                self.work(length / 8)?;
                if let Some(parts) = self.slice_parts(index) {
                    let selected = slice_range(&parts, length)?;
                    let mut removed = vec![false; length];
                    selected.indexes().for_each(|i| removed[i] = true);
                    let mut i = 0;
                    self.list_mut(object).retain(|_| {
                        i += 1;
                        !removed[i - 1]
                    });
                } else {
                    let i = self.index_of(index, "list")?;
                    let at = position(i, length)
                        .ok_or_else(|| Self::out_of_range("list assignment index"))?;
                    self.list_mut(object).remove(at);
                }
                Ok(())
            }
            Some(Object::Dict(_)) => match self.dict_remove(object, index)? {
                Some(_) => Ok(()),
                // `del` of a missing count of a `Counter` does nothing.
                None if matches!(self.dict_kind(object), Some(DictKind::Counter)) => Ok(()),
                None => Err(self.key_error(index)),
            },
            Some(Object::Deque(_)) => self.deque_delete(object, index),
            Some(Object::Instance(_)) => self.instance_delete_item(object, index),
            Some(Object::Tuple(_))
                if self.overrides_any(object, &[Special::SetItem, Special::DelItem]) =>
            {
                self.instance_delete_item(object, index)
            }
            _ => {
                // CPython words it by the path it takes: a number as the index of something with
                // items goes through the protocol of sequences.
                let by_position = matches!(index, Value::Int(_) | Value::Bool(_))
                    && matches!(
                        self.heap.object(object),
                        Some(Object::Str(_) | Object::Tuple(_) | Object::Range(_) | Object::Set(_))
                    );
                let not = if by_position { "doesn't" } else { "does not" };
                Err(type_error(format!(
                    "'{}' object {not} support item deletion",
                    self.type_name(object)
                )))
            }
        }
    }

    pub(super) fn view(&mut self, dict: Value, kind: ViewKind) -> Value {
        match dict {
            Value::Obj(r) => self.heap.value(Object::View { dict: r, kind }),
            _ => unreachable!("the value is a dictionary"),
        }
    }
}
