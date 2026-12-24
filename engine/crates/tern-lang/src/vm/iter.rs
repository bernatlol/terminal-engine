//! The iteration protocol.

use super::Vm;
use super::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use super::object::{Iter, Object, ViewKind};
use super::special::Special;
use super::value::{ObjRef, Value};

impl Vm {
    /// `iter(value)`.
    pub(super) fn iterator(&mut self, value: Value) -> VmResult<Value> {
        let not_iterable =
            |vm: &Vm| type_error(format!("'{}' object is not iterable", vm.type_name(value)));
        let Value::Obj(r) = value else {
            return Err(not_iterable(self));
        };
        let iter = match self.heap.get(r) {
            Object::Iter(_) | Object::CoroutineWrapper(_) => return Ok(value),
            Object::Tuple(_) if self.named_override(value, Special::Iter).is_some() => {
                return self.instance_iterator(value);
            }
            Object::Generator(_) if self.as_iterating(value).is_some() => return Ok(value),
            Object::List(_) | Object::Tuple(_) => Iter::Seq {
                object: r,
                index: 0,
            },
            Object::Str(_) => Iter::Str {
                string: r,
                position: 0,
            },
            Object::Range(range) => Iter::Range {
                next: range.start,
                step: range.step,
                left: range.len(),
            },
            Object::Dict(dict) => Iter::Dict {
                dict: r,
                kind: ViewKind::Keys,
                position: 0,
                size: dict.len(),
                left: dict.len(),
            },
            &Object::View { dict, kind } => {
                let entries = self.dict(Value::Obj(dict));
                Iter::Dict {
                    dict,
                    kind,
                    position: 0,
                    size: entries.len(),
                    left: entries.len(),
                }
            }
            Object::Set(set) => Iter::Set {
                set: r,
                position: 0,
                size: set.len(),
            },
            Object::Instance(_) => return self.instance_iterator(value),
            Object::Deque(_) => return self.deque_iterator(value, false),
            Object::Class(class) if class.meta.is_some() => return self.instance_iterator(value),
            _ => return Err(not_iterable(self)),
        };
        Ok(self.heap.value(Object::Iter(iter)))
    }

    /// An iterator over the items of a tuple, whatever the class of a named tuple says.
    pub(super) fn item_iterator(&mut self, tuple: Value) -> Value {
        match tuple {
            Value::Obj(object) => self
                .heap
                .value(Object::Iter(Iter::Seq { object, index: 0 })),
            _ => unreachable!("a tuple is in the heap"),
        }
    }

    /// `iter()` of an object: what `__iter__` gives, or a walk by position over `__getitem__`.
    fn instance_iterator(&mut self, value: Value) -> VmResult<Value> {
        let iter = self.special(value, Special::Iter);
        match iter {
            Some(Value::None) => {}
            Some(method) => {
                let iterator = self.call_special(value, method, &[])?;
                let is_iterator = match self.heap.object(iterator) {
                    Some(Object::Iter(_)) => true,
                    _ if self.as_iterating(iterator).is_some() => true,
                    _ => self.special(iterator, Special::Next).is_some(),
                };
                if !is_iterator {
                    return Err(type_error(format!(
                        "iter() returned non-iterator of type '{}'",
                        self.type_name(iterator)
                    )));
                }
                return Ok(iterator);
            }
            None if self.special(value, Special::GetItem).is_some() => {
                let iter = Iter::GetItem {
                    object: value,
                    index: 0,
                };
                return Ok(self.heap.value(Object::Iter(iter)));
            }
            None => {}
        }
        Err(type_error(format!(
            "'{}' object is not iterable",
            self.type_name(value)
        )))
    }

    /// `next_item` for the loops of native functions. Such a loop may run no instruction at all, as
    /// `all(map(str, numbers))` does, so it collects here when a collection is due: everything the
    /// caller still needs must be reachable from the roots.
    pub(super) fn next_in_loop(&mut self, iterator: Value) -> VmResult<Option<Value>> {
        self.safepoint()?;
        self.tick()?;
        self.next_item(iterator)
    }

    /// The next item of an iterator, or `None` when it is exhausted. The caller keeps the iterator
    /// rooted; the item is not rooted.
    pub(super) fn next_item(&mut self, iterator: Value) -> VmResult<Option<Value>> {
        let Value::Obj(r) = iterator else {
            return Err(self.not_iterator(iterator));
        };
        // The simple iterators advance in place.
        match self.heap.get_mut(r) {
            Object::Iter(Iter::Range { next, step, left }) => {
                if *left == 0 {
                    return Ok(None);
                }
                let value = *next;
                *next = next.wrapping_add(*step);
                *left -= 1;
                return Ok(Some(Value::Int(value)));
            }
            Object::Iter(Iter::Done(_)) => return Ok(None),
            &mut Object::Iter(Iter::Seq { object, index }) => {
                let item = match self.heap.get(object) {
                    Object::List(items) => items.get(index).copied(),
                    Object::Tuple(items) => items.get(index).copied(),
                    _ => None,
                };
                if item.is_some() {
                    if let Object::Iter(Iter::Seq { index, .. }) = self.heap.get_mut(r) {
                        *index += 1;
                    }
                    return Ok(item);
                }
                // The end is told the long way.
            }
            Object::Iter(_) => {}
            Object::Instance(_) => return self.instance_next(iterator),
            Object::Tuple(tuple) if tuple.class.is_some() => return self.instance_next(iterator),
            Object::Generator(_) | Object::CoroutineWrapper(_) => {
                return match self.as_iterating(iterator) {
                    Some(generator) => self.generator_next(generator),
                    None => Err(self.not_iterator(iterator)),
                };
            }
            _ => return Err(self.not_iterator(iterator)),
        }
        // `map`, `zip` and the like advance their sources in turn, each on the Rust stack.
        if self.iterator_depth >= super::ops::DEPTH_LIMIT {
            return Err(super::ops::too_deep());
        }
        let roots = self.roots.len();
        // A callback may drop the last other reference to the iterator that is running it.
        self.roots.push(iterator);
        self.iterator_depth += 1;
        let item = self.advance(iterator);
        self.iterator_depth -= 1;
        self.roots.truncate(roots);
        // A function that `map` or `filter` calls may raise `StopIteration`, which ends the
        // iteration over it.
        let item = match item {
            Err(e) if e.kind.is_a(ExcKind::StopIteration) => return Ok(None),
            item => item?,
        };
        if item.is_none() {
            self.finish(iterator, r);
        }
        Ok(item)
    }

    /// The next item that `__next__` gives.
    fn instance_next(&mut self, iterator: Value) -> VmResult<Option<Value>> {
        let method = match self.special(iterator, Special::Next) {
            Some(method) if !matches!(method, Value::None) => method,
            _ => return Err(self.not_iterator(iterator)),
        };
        match self.call_special(iterator, method, &[]) {
            Ok(item) => Ok(Some(item)),
            Err(e) if e.kind.is_a(ExcKind::StopIteration) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The item of an object at a position; `None` when it says there is none.
    fn item_at(&mut self, object: Value, index: i64) -> VmResult<Option<Value>> {
        match self.get_item(object, Value::Int(index)) {
            Ok(item) => Ok(Some(item)),
            Err(e) if e.kind.is_a(ExcKind::IndexError) || e.kind.is_a(ExcKind::StopIteration) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Marks an exhausted iterator over a container so that it stays exhausted even if the container
    /// grows. The iterators built on other iterators are left as they are, as CPython leaves them:
    /// their sources stay exhausted by themselves, and a call of theirs may still be running.
    fn finish(&mut self, iterator: Value, r: ObjRef) {
        let kind = self.type_of(iterator);
        if let Object::Iter(iter) = self.heap.get_mut(r)
            && !matches!(
                iter,
                Iter::Enumerate { .. } | Iter::Zip { .. } | Iter::Map { .. } | Iter::Filter { .. }
            )
        {
            *iter = Iter::Done(kind);
        }
    }

    fn not_iterator(&self, value: Value) -> Box<super::PyError> {
        type_error(format!(
            "'{}' object is not an iterator",
            self.type_name(value)
        ))
    }

    fn advance(&mut self, iterator: Value) -> VmResult<Option<Value>> {
        let Value::Obj(r) = iterator else {
            unreachable!("checked by next_item");
        };
        let Object::Iter(iter) = self.heap.get(r) else {
            unreachable!("checked by next_item");
        };
        match iter {
            &Iter::Deque {
                deque,
                index,
                version,
                reverse,
            } => {
                let Object::Deque(data) = self.heap.get(deque) else {
                    unreachable!("the iterator of a deque holds one");
                };
                if data.version != version {
                    return Err(error(
                        ExcKind::RuntimeError,
                        "deque mutated during iteration",
                    ));
                }
                let at = if reverse {
                    data.items.len().checked_sub(index + 1)
                } else {
                    Some(index)
                };
                let item = at.and_then(|at| data.items.get(at).copied());
                if item.is_some()
                    && let Object::Iter(Iter::Deque { index, .. }) = self.heap.get_mut(r)
                {
                    *index += 1;
                }
                Ok(item)
            }
            &Iter::Seq { object, index } => {
                let item = match self.heap.get(object) {
                    Object::List(items) => items.get(index).copied(),
                    Object::Tuple(items) => items.get(index).copied(),
                    _ => None,
                };
                if item.is_some()
                    && let Object::Iter(Iter::Seq { index, .. }) = self.heap.get_mut(r)
                {
                    *index += 1;
                }
                Ok(item)
            }
            &Iter::SeqReverse { object, left } => {
                let item = match self.heap.get(object) {
                    Object::List(items) => left.checked_sub(1).and_then(|i| items.get(i).copied()),
                    Object::Tuple(items) => left.checked_sub(1).and_then(|i| items.get(i).copied()),
                    _ => None,
                };
                if item.is_some()
                    && let Object::Iter(Iter::SeqReverse { left, .. }) = self.heap.get_mut(r)
                {
                    *left -= 1;
                }
                Ok(item)
            }
            &Iter::Str { string, position } => {
                let Object::Str(s) = self.heap.get(string) else {
                    unreachable!("the iterator of a string holds one");
                };
                let Some(c) = s.text()[position..].chars().next() else {
                    return Ok(None);
                };
                if let Object::Iter(Iter::Str { position, .. }) = self.heap.get_mut(r) {
                    *position += c.len_utf8();
                }
                Ok(Some(self.char_string(c)))
            }
            &Iter::Dict {
                dict,
                kind,
                position,
                size,
                left,
            } => {
                let dict = self.dict(Value::Obj(dict));
                if dict.len() != size {
                    return Err(Self::size_changed());
                }
                let Some((at, key, value)) = dict.next_from(position) else {
                    return Ok(None);
                };
                // More entries than there were: some were removed and others added.
                if left == 0 {
                    return Err(error(
                        ExcKind::RuntimeError,
                        "dictionary keys changed during iteration",
                    ));
                }
                if let Object::Iter(Iter::Dict { position, left, .. }) = self.heap.get_mut(r) {
                    *position = at + 1;
                    *left -= 1;
                }
                Ok(Some(self.entry_item(kind, key, value)))
            }
            &Iter::DictReverse {
                dict,
                kind,
                position,
                size,
            } => {
                let dict = self.dict(Value::Obj(dict));
                if dict.len() != size {
                    return Err(Self::size_changed());
                }
                let Some((at, key, value)) = dict.previous_from(position) else {
                    return Ok(None);
                };
                if let Object::Iter(Iter::DictReverse { position, .. }) = self.heap.get_mut(r) {
                    *position = at;
                }
                Ok(Some(self.entry_item(kind, key, value)))
            }
            &Iter::Set {
                set,
                position,
                size,
            } => {
                let set = self.set(Value::Obj(set));
                if set.len() != size {
                    return Err(error(
                        ExcKind::RuntimeError,
                        "Set changed size during iteration",
                    ));
                }
                let Some((at, key)) = set.next_from(position) else {
                    return Ok(None);
                };
                if let Object::Iter(Iter::Set { position, .. }) = self.heap.get_mut(r) {
                    *position = at + 1;
                }
                Ok(Some(key))
            }
            &Iter::Enumerate { inner, .. } => {
                let Some(item) = self.next_item(inner)? else {
                    return Ok(None);
                };
                // Read after the call, which may have advanced this same iterator.
                let Object::Iter(Iter::Enumerate { count, .. }) = self.heap.get_mut(r) else {
                    unreachable!("a composed iterator stays what it is");
                };
                let Some(number) = *count else {
                    return Err(overflow());
                };
                *count = number.checked_add(1);
                Ok(Some(self.tuple(vec![Value::Int(number), item])))
            }
            Iter::Zip { inners, strict } => {
                let (inners, strict) = (inners.to_vec(), *strict);
                if inners.is_empty() {
                    return Ok(None);
                }
                let start = self.roots.len();
                for (i, &inner) in inners.iter().enumerate() {
                    match self.next_item(inner)? {
                        Some(item) => self.roots.push(item),
                        None => {
                            self.roots.truncate(start);
                            if strict {
                                self.strict_lengths("zip", &inners, i)?;
                            }
                            return Ok(None);
                        }
                    }
                }
                let items = self.roots.split_off(start);
                Ok(Some(self.tuple(items)))
            }
            Iter::Map {
                function,
                inners,
                strict,
            } => {
                let (function, inners, strict) = (*function, inners.to_vec(), *strict);
                let start = self.roots.len();
                for (i, &inner) in inners.iter().enumerate() {
                    match self.next_item(inner)? {
                        Some(item) => self.roots.push(item),
                        None => {
                            self.roots.truncate(start);
                            if strict {
                                self.strict_lengths("map", &inners, i)?;
                            }
                            return Ok(None);
                        }
                    }
                }
                let args = self.roots[start..].to_vec();
                let result = self.call_value(function, &args);
                self.roots.truncate(start);
                result.map(Some)
            }
            &Iter::Filter { function, inner } => loop {
                // The items it rejects are garbage.
                let Some(item) = self.next_in_loop(inner)? else {
                    return Ok(None);
                };
                let keep = if matches!(function, Value::None) {
                    let start = self.root_all(&[item]);
                    let truth = self.truthy(item);
                    self.roots.truncate(start);
                    truth?
                } else {
                    let start = self.roots.len();
                    self.roots.push(item);
                    let keep = self.call_value(function, &[item]).and_then(|result| {
                        self.roots.push(result);
                        self.truthy(result)
                    });
                    self.roots.truncate(start);
                    keep?
                };
                if keep {
                    return Ok(Some(item));
                }
            },
            &Iter::GetItem { object, index } => {
                let item = self.item_at(object, index)?;
                // Read after the call, which may have advanced this same iterator.
                if item.is_some()
                    && let Object::Iter(Iter::GetItem { index, .. }) = self.heap.get_mut(r)
                {
                    *index += 1;
                }
                Ok(item)
            }
            &Iter::GetItemReverse { object, left } => {
                if left <= 0 {
                    return Ok(None);
                }
                let item = self.item_at(object, left - 1)?;
                if item.is_some()
                    && let Object::Iter(Iter::GetItemReverse { left, .. }) = self.heap.get_mut(r)
                {
                    *left -= 1;
                }
                Ok(item)
            }
            Iter::Range { .. } | Iter::Done(_) => unreachable!("handled by next_item"),
        }
    }

    fn size_changed() -> Box<super::PyError> {
        error(
            ExcKind::RuntimeError,
            "dictionary changed size during iteration",
        )
    }

    /// What a walk over a dictionary gives for one of its entries.
    fn entry_item(&mut self, kind: ViewKind, key: Value, value: Value) -> Value {
        match kind {
            ViewKind::Keys => key,
            ViewKind::Values => value,
            ViewKind::Items => self.tuple(vec![key, value]),
        }
    }

    /// The error of `zip` or `map` with `strict=True` when the iterable at `ended` ran out.
    fn strict_lengths(&mut self, name: &str, inners: &[Value], ended: usize) -> VmResult<()> {
        let others = |n: usize| {
            if n == 1 {
                " 1".to_string()
            } else {
                format!("s 1-{n}")
            }
        };
        if ended > 0 {
            return Err(value_error(format!(
                "{name}() argument {} is shorter than argument{}",
                ended + 1,
                others(ended)
            )));
        }
        for (i, &inner) in inners.iter().enumerate().skip(1) {
            if self.next_item(inner)?.is_some() {
                return Err(value_error(format!(
                    "{name}() argument {} is longer than argument{}",
                    i + 1,
                    others(i)
                )));
            }
        }
        Ok(())
    }
}
