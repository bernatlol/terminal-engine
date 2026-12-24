//! The methods of `list`, `tuple` and `range`, and the sort they share with `sorted()`.

use super::methods;
use crate::ast::CmpOp;
use crate::vm::Vm;
use crate::vm::args::{expected, takes};
use crate::vm::builtins::hash_value;
use crate::vm::containers::{position, reserve};
use crate::vm::error::{ExcKind, VmResult, error, overflow, type_error, value_error};
use crate::vm::object::Object;
use crate::vm::special::Special;
use crate::vm::value::{Args, Native, Value};

type R = VmResult<Value>;

methods! { LIST:
    "append" => append, "clear" => clear, "copy" => copy, "count" => count, "extend" => extend,
    "index" => index, "insert" => insert, "pop" => pop, "remove" => remove,
    "reverse" => reverse, "sort" => sort,
}

methods! { TUPLE:
    "count" => tuple_count, "index" => tuple_index,
}

// What `tuple` itself does, which a class of named tuples reaches with `super()` when it defines
// one of these.
methods! { TUPLE_SLOTS:
    "__len__" => tuple_len, "__getitem__" => tuple_getitem, "__iter__" => tuple_iter,
    "__contains__" => tuple_contains, "__hash__" => tuple_hash, "__eq__" => tuple_eq,
    "__ne__" => tuple_ne, "__lt__" => tuple_lt, "__le__" => tuple_le, "__gt__" => tuple_gt,
    "__ge__" => tuple_ge,
}

/// The special method `name` of `tuple`.
pub(in crate::vm) fn tuple_slot(name: &str) -> Option<&'static Native> {
    TUPLE_SLOTS.iter().find(|native| native.name == name)
}

/// The tuple that one of those was called on, after checking the number of arguments.
fn slot_receiver(vm: &Vm, args: &Args, name: &str, extra: usize) -> VmResult<Value> {
    args.no_keywords(name)?;
    takes(name, args.positional.len().saturating_sub(1), extra, extra)?;
    match args.positional.first() {
        Some(&object) if matches!(vm.heap.object(object), Some(Object::Tuple(_))) => Ok(object),
        _ => Err(type_error(format!(
            "descriptor '{name}' requires a 'tuple' object"
        ))),
    }
}

fn tuple_len(vm: &mut Vm, args: Args) -> R {
    let tuple = slot_receiver(vm, &args, "__len__", 0)?;
    Ok(Value::Int(vm.sequence_len(tuple) as i64))
}

fn tuple_getitem(vm: &mut Vm, args: Args) -> R {
    let tuple = slot_receiver(vm, &args, "__getitem__", 1)?;
    vm.tuple_item(tuple, args.positional[1])
}

fn tuple_iter(vm: &mut Vm, args: Args) -> R {
    let tuple = slot_receiver(vm, &args, "__iter__", 0)?;
    Ok(vm.item_iterator(tuple))
}

fn tuple_contains(vm: &mut Vm, args: Args) -> R {
    let tuple = slot_receiver(vm, &args, "__contains__", 1)?;
    let item = args.positional[1];
    let mut at = 0;
    while let Some(next) = vm.sequence_item(tuple, at) {
        if vm.same_or_equal(next, item)? {
            return Ok(Value::Bool(true));
        }
        at += 1;
    }
    Ok(Value::Bool(false))
}

fn tuple_hash(vm: &mut Vm, args: Args) -> R {
    let tuple = slot_receiver(vm, &args, "__hash__", 0)?;
    let hash = vm.item_hash(tuple)?;
    hash_value(hash)
}

fn compared(vm: &mut Vm, args: &Args, name: &str, special: Special) -> R {
    let tuple = slot_receiver(vm, args, name, 1)?;
    let answer = vm.tuple_comparison(special, tuple, args.positional[1])?;
    Ok(answer.unwrap_or(vm.not_implemented))
}

fn tuple_eq(vm: &mut Vm, args: Args) -> R {
    compared(vm, &args, "__eq__", Special::Eq)
}

fn tuple_ne(vm: &mut Vm, args: Args) -> R {
    compared(vm, &args, "__ne__", Special::Ne)
}

fn tuple_lt(vm: &mut Vm, args: Args) -> R {
    compared(vm, &args, "__lt__", Special::Lt)
}

fn tuple_le(vm: &mut Vm, args: Args) -> R {
    compared(vm, &args, "__le__", Special::Le)
}

fn tuple_gt(vm: &mut Vm, args: Args) -> R {
    compared(vm, &args, "__gt__", Special::Gt)
}

fn tuple_ge(vm: &mut Vm, args: Args) -> R {
    compared(vm, &args, "__ge__", Special::Ge)
}

methods! { RANGE:
    "count" => range_count, "index" => range_index,
}

/// Checks the arguments of a method with a fixed signature and returns its receiver.
fn receiver(vm: &Vm, args: &Args, name: &str, min: usize, max: usize) -> VmResult<Value> {
    args.no_keywords(name)?;
    takes(name, args.positional.len().saturating_sub(1), min, max)?;
    vm.this_list(args)
}

fn append(vm: &mut Vm, args: Args) -> R {
    let list = receiver(vm, &args, "list.append", 1, 1)?;
    let items = vm.list_mut(list);
    reserve(items, 1)?;
    items.push(args.positional[1]);
    vm.heap.grew(size_of::<Value>());
    Ok(Value::None)
}

fn clear(vm: &mut Vm, args: Args) -> R {
    let list = receiver(vm, &args, "list.clear", 0, 0)?;
    vm.list_mut(list).clear();
    Ok(Value::None)
}

fn copy(vm: &mut Vm, args: Args) -> R {
    let list = receiver(vm, &args, "list.copy", 0, 0)?;
    let items = vm.sequence_items(list)?;
    Ok(vm.list(items))
}

fn extend(vm: &mut Vm, args: Args) -> R {
    let list = receiver(vm, &args, "list.extend", 1, 1)?;
    vm.extend(list, args.positional[1])?;
    Ok(Value::None)
}

fn reverse(vm: &mut Vm, args: Args) -> R {
    let list = receiver(vm, &args, "list.reverse", 0, 0)?;
    vm.work(vm.list_items(list).len() / 8)?;
    vm.list_mut(list).reverse();
    Ok(Value::None)
}

fn count(vm: &mut Vm, args: Args) -> R {
    let list = receiver(vm, &args, "list.count", 1, 1)?;
    let mut n = 0;
    let mut i = 0;
    // The list is read again after each comparison, which may have changed it.
    while let Some(&item) = vm.list_items(list).get(i) {
        if vm.item_equals(item, args.positional[1])? {
            n += 1;
        }
        i += 1;
    }
    Ok(Value::Int(n))
}

fn insert(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("list.insert")?;
    expected("insert", args.positional.len().saturating_sub(1), 2, 2)?;
    let list = vm.this_list(&args)?;
    let at = vm.index_arg(args.positional[1])?;
    let length = vm.list_items(list).len() as i64;
    let at = if at < 0 {
        (at + length).max(0)
    } else {
        at.min(length)
    };
    vm.work((length - at) as usize / 8)?;
    let items = vm.list_mut(list);
    reserve(items, 1)?;
    items.insert(at as usize, args.positional[2]);
    vm.heap.grew(size_of::<Value>());
    Ok(Value::None)
}

fn pop(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("list.pop")?;
    expected("pop", args.positional.len().saturating_sub(1), 0, 1)?;
    let list = vm.this_list(&args)?;
    // A bad index is reported before an empty list.
    let index = match args.positional.get(1) {
        Some(&index) => Some(vm.index_arg(index)?),
        None => None,
    };
    let length = vm.list_items(list).len();
    if length == 0 {
        return Err(error(ExcKind::IndexError, "pop from empty list"));
    }
    let at = match index {
        Some(index) => position(index, length)
            .ok_or_else(|| error(ExcKind::IndexError, "pop index out of range"))?,
        None => length - 1,
    };
    vm.work((length - at) / 8)?;
    Ok(vm.list_mut(list).remove(at))
}

fn remove(vm: &mut Vm, args: Args) -> R {
    let list = receiver(vm, &args, "list.remove", 1, 1)?;
    let mut i = 0;
    while let Some(&item) = vm.list_items(list).get(i) {
        if vm.item_equals(item, args.positional[1])? {
            if i < vm.list_items(list).len() {
                vm.list_mut(list).remove(i);
            }
            return Ok(Value::None);
        }
        i += 1;
    }
    Err(value_error("list.remove(x): x not in list"))
}

/// `start` and `stop` of `index`, clipped like a slice.
fn index_bounds(args: &Args, length: usize) -> VmResult<(usize, usize)> {
    let length = length as i64;
    let index = |value| match value {
        Value::Undefined => Ok(None),
        Value::Int(i) => Ok(Some(i)),
        Value::Bool(b) => Ok(Some(i64::from(b))),
        _ => Err(type_error(
            "slice indices must be integers or have an __index__ method",
        )),
    };
    let start = match index(args.get(2))? {
        None => 0,
        Some(s) if s < 0 => (s + length).max(0),
        Some(s) => s,
    };
    let stop = match index(args.get(3))? {
        None => length,
        Some(e) if e < 0 => (e + length).max(0),
        Some(e) => e.min(length),
    };
    Ok((start.min(length) as usize, stop.max(0) as usize))
}

fn index(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("list.index")?;
    expected("index", args.positional.len().saturating_sub(1), 1, 3)?;
    let list = vm.this_list(&args)?;
    let (start, stop) = index_bounds(&args, vm.list_items(list).len())?;
    let mut i = start;
    while let Some(&item) = vm.list_items(list).get(i).filter(|_| i < stop) {
        if vm.item_equals(item, args.positional[1])? {
            return Ok(Value::Int(i as i64));
        }
        i += 1;
    }
    Err(value_error("list.index(x): x not in list"))
}

fn sort(vm: &mut Vm, mut args: Args) -> R {
    let key = args.keyword("key");
    let reverse = args.keyword("reverse");
    args.no_more_keywords("sort")?;
    if args.positional.len() > 1 {
        return Err(type_error("sort() takes no positional arguments"));
    }
    let list = vm.this_list(&args)?;
    let reverse = vm.flag(reverse)?;
    let key = key.filter(|k| !matches!(k, Value::None));
    // The list is empty while it sorts, as in CPython, so that what the key does to it shows: a list
    // that was not touched has not even reserved memory.
    let items = std::mem::take(vm.list_mut(list));
    let sorted = vm.sort_values(items.clone(), key, reverse);
    let modified = vm.list_items(list).capacity() != 0;
    match sorted {
        Ok(sorted) => *vm.list_mut(list) = sorted,
        Err(e) => {
            *vm.list_mut(list) = items;
            return Err(e);
        }
    }
    if modified {
        return Err(value_error("list modified during sort"));
    }
    Ok(Value::None)
}

// ----- tuple and range -----

fn tuple_items(vm: &Vm, args: &Args) -> VmResult<Vec<Value>> {
    match vm.heap.object(args.get(0)) {
        Some(Object::Tuple(items)) => Ok(items.to_vec()),
        _ => Err(type_error(format!(
            "descriptor requires a 'tuple' object but received '{}'",
            vm.type_name(args.get(0))
        ))),
    }
}

fn tuple_count(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("tuple.count")?;
    takes("tuple.count", args.positional.len().saturating_sub(1), 1, 1)?;
    let items = tuple_items(vm, &args)?;
    let mut n = 0;
    for item in items {
        if vm.same_or_equal(item, args.positional[1])? {
            n += 1;
        }
    }
    Ok(Value::Int(n))
}

fn tuple_index(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("tuple.index")?;
    expected("index", args.positional.len().saturating_sub(1), 1, 3)?;
    let items = tuple_items(vm, &args)?;
    let (start, stop) = index_bounds(&args, items.len())?;
    for (i, &item) in items.iter().enumerate().take(stop).skip(start) {
        if vm.same_or_equal(item, args.positional[1])? {
            return Ok(Value::Int(i as i64));
        }
    }
    Err(value_error("tuple.index(x): x not in tuple"))
}

fn range_of(vm: &Vm, args: &Args) -> VmResult<crate::vm::object::Range> {
    match vm.heap.object(args.get(0)) {
        Some(Object::Range(range)) => Ok(*range),
        _ => Err(type_error(format!(
            "descriptor requires a 'range' object but received '{}'",
            vm.type_name(args.get(0))
        ))),
    }
}

fn range_count(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("range.count")?;
    takes("range.count", args.positional.len().saturating_sub(1), 1, 1)?;
    let range = range_of(vm, &args)?;
    let found = match args.positional[1] {
        Value::Int(i) => range.index_of(i).is_some(),
        Value::Bool(b) => range.index_of(i64::from(b)).is_some(),
        Value::Float(f) => f.fract() == 0.0 && range.index_of(f as i64).is_some(),
        _ => false,
    };
    Ok(Value::Int(i64::from(found)))
}

fn range_index(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("range.index")?;
    takes("range.index", args.positional.len().saturating_sub(1), 1, 1)?;
    let range = range_of(vm, &args)?;
    let found = match args.positional[1] {
        Value::Int(i) => range.index_of(i),
        Value::Bool(b) => range.index_of(i64::from(b)),
        Value::Float(f) if f.fract() == 0.0 => range.index_of(f as i64),
        _ => None,
    };
    match found {
        Some(at) => i64::try_from(at).map(Value::Int).map_err(|_| overflow()),
        None if matches!(args.positional[1], Value::Int(_) | Value::Bool(_)) => {
            Err(value_error("range.index(x): x not in range"))
        }
        None => Err(value_error("sequence.index(x): x not in sequence")),
    }
}

// ----- Sorting -----

/// Up to this many items the sort is CPython's: a run, then binary insertion.
const SMALL: usize = 64;

impl Vm {
    /// Whether an item of a container is the value searched for. The item is rooted: comparing can
    /// run code that removes it from the container.
    fn item_equals(&mut self, item: Value, value: Value) -> VmResult<bool> {
        let roots = self.root_all(&[item]);
        let equal = self.same_or_equal(item, value);
        self.roots.truncate(roots);
        equal
    }

    fn sort_less(&mut self, a: Value, b: Value) -> VmResult<bool> {
        self.work(1)?;
        if let (Value::Int(x), Value::Int(y)) = (a, b) {
            return Ok(x < y);
        }
        self.compare(CmpOp::Lt, a, b)
    }

    /// The items in ascending order, stable. `key` is called once per item. The items and the keys stay
    /// rooted while the key function and the comparisons run.
    pub(in crate::vm) fn sort_values(
        &mut self,
        items: Vec<Value>,
        key: Option<Value>,
        reverse: bool,
    ) -> VmResult<Vec<Value>> {
        let roots = self.roots.len();
        self.roots.extend_from_slice(&items);
        let result = self.sort_rooted(items, key, reverse);
        self.roots.truncate(roots);
        result
    }

    /// Sorts the items by the keys that go with them, as `sorted` does.
    pub(in crate::vm) fn sort_by_keys(
        &mut self,
        items: Vec<Value>,
        keys: Vec<Value>,
        reverse: bool,
    ) -> VmResult<Vec<Value>> {
        let roots = self.roots.len();
        self.roots.extend_from_slice(&items);
        self.roots.extend_from_slice(&keys);
        let mut pairs: Vec<(Value, Value)> = keys.into_iter().zip(items).collect();
        if reverse {
            pairs.reverse();
        }
        let result = self.sort_pairs(&mut pairs);
        if reverse {
            pairs.reverse();
        }
        self.roots.truncate(roots);
        result.map(|()| pairs.into_iter().map(|(_, item)| item).collect())
    }

    fn sort_rooted(
        &mut self,
        items: Vec<Value>,
        key: Option<Value>,
        reverse: bool,
    ) -> VmResult<Vec<Value>> {
        let mut pairs: Vec<(Value, Value)> = match key {
            None => items.iter().map(|&v| (v, v)).collect(),
            Some(function) => {
                let mut pairs = Vec::with_capacity(items.len());
                for &item in &items {
                    self.work(1)?;
                    let k = self.call_value(function, &[item])?;
                    self.roots.push(k);
                    pairs.push((k, item));
                }
                pairs
            }
        };
        if reverse {
            pairs.reverse();
        }
        self.sort_pairs(&mut pairs)?;
        if reverse {
            pairs.reverse();
        }
        Ok(pairs.into_iter().map(|(_, item)| item).collect())
    }

    fn sort_pairs(&mut self, pairs: &mut [(Value, Value)]) -> VmResult<()> {
        let n = pairs.len();
        if n < 2 {
            return Ok(());
        }
        if n < SMALL {
            let run = self.count_run(pairs)?;
            return self.binary_insertion(pairs, run);
        }
        let mut buffer = pairs.to_vec();
        self.merge_sort(pairs, &mut buffer)
    }

    /// Length of the sorted run at the start, after putting a descending one in order, as
    /// CPython 3.14 finds it: it compares the same pairs, which `__lt__` can tell.
    fn count_run(&mut self, pairs: &mut [(Value, Value)]) -> VmResult<usize> {
        let n = pairs.len();
        let mut run = 2;
        if !self.sort_less(pairs[1].0, pairs[0].0)? {
            while run < n && !self.sort_less(pairs[run].0, pairs[run - 1].0)? {
                run += 1;
            }
            if run == n || self.sort_less(pairs[0].0, pairs[run - 1].0)? {
                return Ok(run);
            }
            // All of them equal: they start a descending run, and keep their order in it.
            pairs[..run].reverse();
            run += 1;
        }
        // Equal items at the end of the run, which the reversal must not swap.
        let mut equal = 0;
        while run < n {
            if self.sort_less(pairs[run].0, pairs[run - 1].0)? {
                pairs[run - equal - 1..run].reverse();
                equal = 0;
            } else if self.sort_less(pairs[run - 1].0, pairs[run].0)? {
                break;
            } else {
                equal += 1;
            }
            run += 1;
        }
        pairs[run - equal - 1..run].reverse();
        pairs[..run].reverse();
        while run < n && !self.sort_less(pairs[run].0, pairs[run - 1].0)? {
            run += 1;
        }
        Ok(run)
    }

    fn binary_insertion(&mut self, pairs: &mut [(Value, Value)], sorted: usize) -> VmResult<()> {
        for start in sorted..pairs.len() {
            let pivot = pairs[start];
            let (mut low, mut high) = (0, start);
            while low < high {
                let middle = low + (high - low) / 2;
                if self.sort_less(pivot.0, pairs[middle].0)? {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            pairs[low..=start].rotate_right(1);
        }
        Ok(())
    }

    fn merge_sort(
        &mut self,
        pairs: &mut [(Value, Value)],
        buffer: &mut [(Value, Value)],
    ) -> VmResult<()> {
        let n = pairs.len();
        if n < SMALL {
            let run = self.count_run(pairs)?;
            return self.binary_insertion(pairs, run);
        }
        let middle = n / 2;
        {
            let (left, right) = pairs.split_at_mut(middle);
            let (left_buffer, right_buffer) = buffer.split_at_mut(middle);
            self.merge_sort(left, left_buffer)?;
            self.merge_sort(right, right_buffer)?;
        }
        buffer.copy_from_slice(pairs);
        let (left, right) = buffer.split_at(middle);
        let (mut i, mut j, mut k) = (0, 0, 0);
        while i < left.len() && j < right.len() {
            // The right item goes first only when it is strictly smaller: the sort is stable.
            if self.sort_less(right[j].0, left[i].0)? {
                pairs[k] = right[j];
                j += 1;
            } else {
                pairs[k] = left[i];
                i += 1;
            }
            k += 1;
        }
        for &pair in &left[i..] {
            pairs[k] = pair;
            k += 1;
        }
        for &pair in &right[j..] {
            pairs[k] = pair;
            k += 1;
        }
        Ok(())
    }
}
