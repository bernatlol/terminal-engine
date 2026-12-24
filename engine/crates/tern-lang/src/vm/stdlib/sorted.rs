//! `heapq` and `bisect`, which compare with `<` only, as CPython does.

use crate::ast::CmpOp;

use super::super::Vm;
use super::super::args::expected;
use super::super::error::{ExcKind, VmResult, error, type_error, value_error};
use super::super::object::Object;
use super::super::value::{Args, Native, Value};
use super::Attributes;

type R = VmResult<Value>;

// ----- heapq -----

/// The kind of heap: the smallest item first, or the largest.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Min,
    Max,
}

fn out_of_range() -> Box<super::super::PyError> {
    error(ExcKind::IndexError, "index out of range")
}

impl Vm {
    fn heap_argument(&mut self, value: Value, function: &str, numbered: bool) -> VmResult<Value> {
        if matches!(self.heap.object(value), Some(Object::List(_))) {
            return Ok(value);
        }
        let which = if numbered { "argument 1" } else { "argument" };
        Err(type_error(format!(
            "{function}() {which} must be list, not {}",
            self.argument_type(value)
        )))
    }

    /// Whether the item at `a` goes above the item at `b`.
    fn above(&mut self, heap: Value, a: usize, b: usize, order: Order) -> VmResult<bool> {
        let length = self.sequence_len(heap);
        let (x, y) = (self.list_items(heap)[a], self.list_items(heap)[b]);
        let roots = self.root_all(&[x, y]);
        let result = match order {
            Order::Min => self.compare(CmpOp::Lt, x, y),
            Order::Max => self.compare(CmpOp::Lt, y, x),
        };
        self.roots.truncate(roots);
        if self.sequence_len(heap) != length {
            return Err(error(
                ExcKind::RuntimeError,
                "list changed size during iteration",
            ));
        }
        result
    }

    /// Moves an item towards the root while it goes above its parent.
    fn sift_down(
        &mut self,
        heap: Value,
        start: usize,
        mut at: usize,
        order: Order,
    ) -> VmResult<()> {
        while at > start {
            let parent = (at - 1) >> 1;
            if !self.above(heap, at, parent, order)? {
                break;
            }
            self.list_mut(heap).swap(at, parent);
            at = parent;
            self.tick()?;
        }
        Ok(())
    }

    /// Moves a hole from `at` down to a leaf, and the item that was there back up to its place:
    /// fewer comparisons than stopping on the way, as CPython does.
    fn sift_up(&mut self, heap: Value, mut at: usize, order: Order) -> VmResult<()> {
        let end = self.sequence_len(heap);
        let start = at;
        while at < end >> 1 {
            let mut child = 2 * at + 1;
            if child + 1 < end && !self.above(heap, child, child + 1, order)? {
                child += 1;
            }
            self.list_mut(heap).swap(at, child);
            at = child;
            self.tick()?;
        }
        self.sift_down(heap, start, at, order)
    }

    fn push_onto(&mut self, heap: Value, item: Value, order: Order) -> VmResult<()> {
        reserve_one(self, heap)?;
        self.list_mut(heap).push(item);
        self.heap.grew(size_of::<Value>());
        let last = self.sequence_len(heap) - 1;
        self.sift_down(heap, 0, last, order)
    }

    fn pop_from(&mut self, heap: Value, order: Order) -> R {
        let last = self.list_mut(heap).pop().ok_or_else(out_of_range)?;
        if self.sequence_len(heap) == 0 {
            return Ok(last);
        }
        let first = std::mem::replace(&mut self.list_mut(heap)[0], last);
        let roots = self.root_all(&[first]);
        let result = self.sift_up(heap, 0, order);
        self.roots.truncate(roots);
        result.map(|()| first)
    }

    fn replace_top(&mut self, heap: Value, item: Value, order: Order) -> R {
        if self.sequence_len(heap) == 0 {
            return Err(out_of_range());
        }
        let first = std::mem::replace(&mut self.list_mut(heap)[0], item);
        let roots = self.root_all(&[first]);
        let result = self.sift_up(heap, 0, order);
        self.roots.truncate(roots);
        result.map(|()| first)
    }

    fn push_and_pop(&mut self, heap: Value, item: Value, order: Order) -> R {
        let Some(&first) = self.list_items(heap).first() else {
            return Ok(item);
        };
        let roots = self.root_all(&[first, item]);
        let goes = match order {
            Order::Min => self.compare(CmpOp::Lt, first, item),
            Order::Max => self.compare(CmpOp::Lt, item, first),
        };
        self.roots.truncate(roots);
        if !goes? {
            return Ok(item);
        }
        self.replace_top(heap, item, order)
    }

    fn make_heap(&mut self, heap: Value, order: Order) -> VmResult<()> {
        let length = self.sequence_len(heap);
        for at in (0..length / 2).rev() {
            if at < self.sequence_len(heap) {
                self.sift_up(heap, at, order)?;
            }
        }
        Ok(())
    }
}

fn reserve_one(vm: &mut Vm, list: Value) -> VmResult<()> {
    super::super::containers::reserve(vm.list_mut(list), 1)
}

fn arguments(args: &Args, name: &str, count: usize) -> VmResult<()> {
    args.no_keywords(&format!("heapq.{name}"))?;
    expected(name, args.positional.len(), count, count)
}

macro_rules! heap_functions {
    ($(($push:ident, $pop:ident, $replace:ident, $pushpop:ident, $heapify:ident, $order:expr, $suffix:literal)),*) => {$(
        fn $push(vm: &mut Vm, args: Args) -> R {
            let name = concat!("heappush", $suffix);
            arguments(&args, name, 2)?;
            let heap = vm.heap_argument(args.positional[0], name, true)?;
            vm.push_onto(heap, args.positional[1], $order)?;
            Ok(Value::None)
        }

        fn $pop(vm: &mut Vm, args: Args) -> R {
            let name = concat!("heappop", $suffix);
            arguments(&args, name, 1)?;
            let heap = vm.heap_argument(args.positional[0], name, false)?;
            vm.pop_from(heap, $order)
        }

        fn $replace(vm: &mut Vm, args: Args) -> R {
            let name = concat!("heapreplace", $suffix);
            arguments(&args, name, 2)?;
            let heap = vm.heap_argument(args.positional[0], name, true)?;
            vm.replace_top(heap, args.positional[1], $order)
        }

        fn $pushpop(vm: &mut Vm, args: Args) -> R {
            let name = concat!("heappushpop", $suffix);
            arguments(&args, name, 2)?;
            let heap = vm.heap_argument(args.positional[0], name, true)?;
            vm.push_and_pop(heap, args.positional[1], $order)
        }

        fn $heapify(vm: &mut Vm, args: Args) -> R {
            let name = concat!("heapify", $suffix);
            arguments(&args, name, 1)?;
            let heap = vm.heap_argument(args.positional[0], name, false)?;
            vm.make_heap(heap, $order)?;
            Ok(Value::None)
        }
    )*};
}

heap_functions! {
    (heappush, heappop, heapreplace, heappushpop, heapify, Order::Min, ""),
    (heappush_max, heappop_max, heapreplace_max, heappushpop_max, heapify_max, Order::Max, "_max")
}

macro_rules! table {
    ($table:ident: $($name:literal => $func:path),* $(,)?) => {
        static $table: &[Native] = &[$(Native { name: $name, func: $func }),*];
    };
}

table! { HEAPQ:
    "heappush" => heappush, "heappop" => heappop, "heapreplace" => heapreplace,
    "heappushpop" => heappushpop, "heapify" => heapify, "heappush_max" => heappush_max,
    "heappop_max" => heappop_max, "heapreplace_max" => heapreplace_max,
    "heappushpop_max" => heappushpop_max, "heapify_max" => heapify_max,
}

pub(super) fn heapq(_vm: &mut Vm) -> Attributes {
    super::natives(HEAPQ)
}

// ----- bisect -----

/// Where `x` goes in the sorted `a`, before (`left`) or after the items equal to it.
struct Search {
    sequence: Value,
    wanted: Value,
    low: usize,
    high: usize,
    key: Value,
}

fn search_arguments(vm: &mut Vm, args: &mut Args, name: &str) -> VmResult<Search> {
    let key = args.keyword("key").unwrap_or(Value::None);
    for (at, parameter) in ["a", "x"].iter().enumerate() {
        if args.positional.len() <= at && !args.keywords.iter().any(|(k, _)| &**k == *parameter) {
            return Err(type_error(format!(
                "{name}() missing required argument '{parameter}' (pos {})",
                at + 1
            )));
        }
    }
    let values = args.bind(name, 0, &["a", "x", "lo", "hi"], 2, &[])?;
    let sequence = values[0];
    let low = match values[2] {
        Value::Undefined => 0,
        value => vm.index_arg(value)?,
    };
    let low = usize::try_from(low).map_err(|_| value_error("lo must be non-negative"))?;
    let high = match values[3] {
        Value::Undefined | Value::None => None,
        value => Some(vm.index_arg(value)?),
    };
    let high = match high {
        Some(high) if high >= 0 => high as usize,
        _ => vm.length_of(sequence)? as usize,
    };
    Ok(Search {
        sequence,
        wanted: values[1],
        low,
        high,
        key,
    })
}

impl Vm {
    fn bisect(&mut self, search: &Search, wanted: Value, left: bool) -> VmResult<usize> {
        let (mut low, mut high) = (search.low, search.high);
        while low < high {
            let middle = low + (high - low) / 2;
            let index = Value::Int(middle as i64);
            let mut item = self.get_item(search.sequence, index)?;
            let roots = self.root_all(&[item]);
            if !matches!(search.key, Value::None) {
                item = self.call_value(search.key, &[item])?;
                self.roots.push(item);
            }
            let before = if left {
                self.compare(CmpOp::Lt, item, wanted)
            } else {
                self.compare(CmpOp::Lt, wanted, item)
            };
            self.roots.truncate(roots);
            // To the right of the items below it (`left`), or left of those above it.
            if before? == left {
                low = middle + 1;
            } else {
                high = middle;
            }
            self.tick()?;
        }
        Ok(low)
    }

    fn insort(&mut self, search: &Search, left: bool) -> R {
        let roots = self.roots.len();
        let mut wanted = search.wanted;
        if !matches!(search.key, Value::None) {
            wanted = self.call_value(search.key, &[wanted])?;
            self.roots.push(wanted);
        }
        let at = self.bisect(search, wanted, left)?;
        self.roots.truncate(roots);
        let insert = self.get_attribute(search.sequence, "insert")?;
        self.roots.push(insert);
        self.call_value(insert, &[Value::Int(at as i64), search.wanted])?;
        self.roots.truncate(roots);
        Ok(Value::None)
    }
}

fn bisect_left(vm: &mut Vm, mut args: Args) -> R {
    let search = search_arguments(vm, &mut args, "bisect_left")?;
    let at = vm.bisect(&search, search.wanted, true)?;
    Ok(Value::Int(at as i64))
}

fn bisect_right(vm: &mut Vm, mut args: Args) -> R {
    let search = search_arguments(vm, &mut args, "bisect_right")?;
    let at = vm.bisect(&search, search.wanted, false)?;
    Ok(Value::Int(at as i64))
}

fn insort_left(vm: &mut Vm, mut args: Args) -> R {
    let search = search_arguments(vm, &mut args, "insort_left")?;
    vm.insort(&search, true)
}

fn insort_right(vm: &mut Vm, mut args: Args) -> R {
    let search = search_arguments(vm, &mut args, "insort_right")?;
    vm.insort(&search, false)
}

static BISECT_LEFT: Native = Native {
    name: "bisect_left",
    func: bisect_left,
};
static BISECT_RIGHT: Native = Native {
    name: "bisect_right",
    func: bisect_right,
};
static INSORT_LEFT: Native = Native {
    name: "insort_left",
    func: insort_left,
};
static INSORT_RIGHT: Native = Native {
    name: "insort_right",
    func: insort_right,
};

pub(super) fn bisect(_vm: &mut Vm) -> Attributes {
    vec![
        ("bisect_left", Value::Native(&BISECT_LEFT)),
        ("bisect_right", Value::Native(&BISECT_RIGHT)),
        ("bisect", Value::Native(&BISECT_RIGHT)),
        ("insort_left", Value::Native(&INSORT_LEFT)),
        ("insort_right", Value::Native(&INSORT_RIGHT)),
        ("insort", Value::Native(&INSORT_RIGHT)),
    ]
}
