//! The methods of `dict`, of its views, of `set` and of `frozenset`.

use super::methods;
use crate::vm::Vm;
use crate::vm::args::{expected, takes};
use crate::vm::error::{VmResult, type_error};
use crate::vm::object::{Object, ViewKind};
use crate::vm::value::{Args, Value};

type R = VmResult<Value>;

methods! { DICT:
    "clear" => dict_clear, "copy" => dict_copy, "fromkeys" => fromkeys, "get" => get,
    "items" => items, "keys" => keys, "pop" => dict_pop, "popitem" => popitem,
    "setdefault" => setdefault, "update" => update, "values" => values,
}

methods! { VIEW:
    "isdisjoint" => view_isdisjoint,
}

methods! { SET:
    "add" => add, "clear" => set_clear, "copy" => set_copy, "difference" => difference,
    "difference_update" => difference_update, "discard" => discard,
    "intersection" => intersection, "intersection_update" => intersection_update,
    "isdisjoint" => isdisjoint, "issubset" => issubset, "issuperset" => issuperset,
    "pop" => set_pop, "remove" => remove, "symmetric_difference" => symmetric_difference,
    "symmetric_difference_update" => symmetric_difference_update, "union" => union,
    "update" => set_update,
}

methods! { FROZENSET:
    "copy" => set_copy, "difference" => difference, "intersection" => intersection,
    "isdisjoint" => isdisjoint, "issubset" => issubset, "issuperset" => issuperset,
    "symmetric_difference" => symmetric_difference, "union" => union,
}

// ----- dict -----

fn dict_receiver(vm: &Vm, args: &Args, name: &str, min: usize, max: usize) -> VmResult<Value> {
    args.no_keywords(name)?;
    takes(name, args.positional.len().saturating_sub(1), min, max)?;
    vm.this_dict(args)
}

fn dict_clear(vm: &mut Vm, args: Args) -> R {
    let dict = dict_receiver(vm, &args, "dict.clear", 0, 0)?;
    vm.dict_mut(dict).clear();
    Ok(Value::None)
}

fn dict_copy(vm: &mut Vm, args: Args) -> R {
    let dict = dict_receiver(vm, &args, "dict.copy", 0, 0)?;
    let entries = vm.dict(dict).hashed_entries();
    vm.work(entries.len())?;
    let copy = vm.new_dict();
    for (hash, key, value) in entries {
        vm.dict_push(copy, hash, key, value);
    }
    Ok(copy)
}

fn fromkeys(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("dict.fromkeys")?;
    expected("fromkeys", args.positional.len(), 1, 2)?;
    let value = args.positional.get(1).copied().unwrap_or(Value::None);
    let dict = vm.new_dict();
    let roots = vm.roots.len();
    vm.roots.push(dict);
    vm.check_range_length(args.positional[0])?;
    let iterator = vm.iterator(args.positional[0])?;
    vm.roots.push(iterator);
    while let Some(key) = vm.next_in_loop(iterator)? {
        vm.dict_set(dict, key, value)?;
    }
    vm.roots.truncate(roots);
    Ok(dict)
}

fn get(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("dict.get")?;
    expected("get", args.positional.len().saturating_sub(1), 1, 2)?;
    let dict = vm.this_dict(&args)?;
    let default = args.positional.get(2).copied().unwrap_or(Value::None);
    Ok(vm.dict_get(dict, args.positional[1])?.unwrap_or(default))
}

fn dict_view(vm: &mut Vm, args: Args, name: &str, kind: ViewKind) -> R {
    let dict = dict_receiver(vm, &args, name, 0, 0)?;
    Ok(vm.view(dict, kind))
}

fn items(vm: &mut Vm, args: Args) -> R {
    dict_view(vm, args, "dict.items", ViewKind::Items)
}

fn keys(vm: &mut Vm, args: Args) -> R {
    dict_view(vm, args, "dict.keys", ViewKind::Keys)
}

fn values(vm: &mut Vm, args: Args) -> R {
    dict_view(vm, args, "dict.values", ViewKind::Values)
}

fn dict_pop(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("dict.pop")?;
    expected("pop", args.positional.len().saturating_sub(1), 1, 2)?;
    let dict = vm.this_dict(&args)?;
    // An empty dictionary has no key to look for, so CPython does not even hash this one.
    let found = if vm.dict(dict).is_empty() {
        None
    } else {
        vm.dict_remove(dict, args.positional[1])?
    };
    match found {
        Some(value) => Ok(value),
        None => match args.positional.get(2) {
            Some(&default) => Ok(default),
            None => Err(vm.key_error(args.positional[1])),
        },
    }
}

fn popitem(vm: &mut Vm, args: Args) -> R {
    let dict = dict_receiver(vm, &args, "dict.popitem", 0, 0)?;
    let Some((key, value)) = vm.dict_mut(dict).pop_last() else {
        let key = vm.string("popitem(): dictionary is empty");
        return Err(vm.key_error(key));
    };
    Ok(vm.tuple(vec![key, value]))
}

fn setdefault(vm: &mut Vm, args: Args) -> R {
    args.no_keywords("dict.setdefault")?;
    expected("setdefault", args.positional.len().saturating_sub(1), 1, 2)?;
    let dict = vm.this_dict(&args)?;
    if let Some(found) = vm.dict_get(dict, args.positional[1])? {
        return Ok(found);
    }
    let default = args.positional.get(2).copied().unwrap_or(Value::None);
    vm.dict_set(dict, args.positional[1], default)?;
    Ok(default)
}

fn update(vm: &mut Vm, args: Args) -> R {
    expected("update", args.positional.len().saturating_sub(1), 0, 1)?;
    let dict = vm.this_dict(&args)?;
    if let Some(&other) = args.positional.get(1) {
        vm.dict_update(dict, other)?;
    }
    for (name, value) in &args.keywords {
        let key = vm.string(name.clone());
        vm.dict_set(dict, key, *value)?;
    }
    Ok(Value::None)
}

// ----- set -----

fn set_receiver(vm: &Vm, args: &Args) -> VmResult<Value> {
    let this = args.get(0);
    match vm.heap.object(this) {
        Some(Object::Set(_)) => Ok(this),
        _ => Err(type_error(format!(
            "descriptor requires a 'set' object but received '{}'",
            vm.type_name(this)
        ))),
    }
}

/// The receiver of a set method with a fixed number of arguments, once they are checked.
fn exact(vm: &Vm, args: &Args, method: &str, min: usize, max: usize) -> VmResult<Value> {
    let name = vm.method_name(args, method);
    args.no_keywords(&name)?;
    takes(&name, args.positional.len().saturating_sub(1), min, max)?;
    set_receiver(vm, args)
}

fn add(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "add", 1, 1)?;
    vm.set_add(set, args.positional[1])?;
    Ok(Value::None)
}

fn set_clear(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "clear", 0, 0)?;
    vm.set_mut(set).clear();
    Ok(Value::None)
}

fn set_copy(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "copy", 0, 0)?;
    let frozen = vm.set(set).frozen;
    vm.copy_set(set, frozen)
}

fn discard(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "discard", 1, 1)?;
    let (hash, key) = vm.discard_key(args.positional[1])?;
    vm.set_discard(set, hash, key)?;
    Ok(Value::None)
}

fn remove(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "remove", 1, 1)?;
    let (hash, key) = vm.discard_key(args.positional[1])?;
    if vm.set_discard(set, hash, key)? {
        Ok(Value::None)
    } else {
        Err(vm.key_error(args.positional[1]))
    }
}

fn set_pop(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "pop", 0, 0)?;
    match vm.set_mut(set).pop() {
        Some(member) => Ok(member),
        None => {
            let key = vm.string("pop from an empty set");
            Err(vm.key_error(key))
        }
    }
}

/// The other operand of a set method as a set: itself when it is one, else a new set of its items.
/// The new set is rooted by the caller's `roots` mark.
fn as_set(vm: &mut Vm, value: Value) -> VmResult<Value> {
    if matches!(vm.heap.object(value), Some(Object::Set(_))) {
        return Ok(value);
    }
    let set = vm.new_set(false);
    vm.roots.push(set);
    vm.set_update(set, value)?;
    Ok(set)
}

fn union(vm: &mut Vm, args: Args) -> R {
    args.no_keywords(&vm.method_name(&args, "union"))?;
    let set = set_receiver(vm, &args)?;
    let frozen = vm.set(set).frozen;
    let roots = vm.roots.len();
    let result = vm.copy_set(set, frozen)?;
    vm.roots.push(result);
    for &other in &args.positional[1..] {
        if !other.identical(set) {
            vm.set_update(result, other)?;
        }
    }
    vm.roots.truncate(roots);
    Ok(result)
}

fn set_update(vm: &mut Vm, args: Args) -> R {
    args.no_keywords(&vm.method_name(&args, "update"))?;
    let set = set_receiver(vm, &args)?;
    for &other in &args.positional[1..] {
        vm.set_update(set, other)?;
    }
    Ok(Value::None)
}

fn intersection(vm: &mut Vm, args: Args) -> R {
    args.no_keywords(&vm.method_name(&args, "intersection"))?;
    let set = set_receiver(vm, &args)?;
    let frozen = vm.set(set).frozen;
    let roots = vm.roots.len();
    let mut result = set;
    for &other in &args.positional[1..] {
        result = vm.intersect(result, other)?;
        vm.roots.push(result);
    }
    if result.identical(set) {
        result = vm.copy_set(set, frozen)?;
    }
    vm.roots.truncate(roots);
    Ok(result)
}

fn intersection_update(vm: &mut Vm, args: Args) -> R {
    args.no_keywords(&vm.method_name(&args, "intersection_update"))?;
    let set = set_receiver(vm, &args)?;
    let roots = vm.roots.len();
    let mut result = set;
    for &other in &args.positional[1..] {
        result = vm.intersect(result, other)?;
        vm.roots.push(result);
    }
    if !result.identical(set) {
        vm.set_replace(set, result);
    }
    vm.roots.truncate(roots);
    Ok(Value::None)
}

fn difference(vm: &mut Vm, args: Args) -> R {
    args.no_keywords(&vm.method_name(&args, "difference"))?;
    let set = set_receiver(vm, &args)?;
    let frozen = vm.set(set).frozen;
    let Some((&first, rest)) = args.positional[1..].split_first() else {
        return vm.copy_set(set, frozen);
    };
    let roots = vm.roots.len();
    let result = vm.difference(set, first)?;
    vm.roots.push(result);
    for &other in rest {
        vm.difference_update(result, other)?;
    }
    vm.roots.truncate(roots);
    Ok(result)
}

fn difference_update(vm: &mut Vm, args: Args) -> R {
    args.no_keywords(&vm.method_name(&args, "difference_update"))?;
    let set = set_receiver(vm, &args)?;
    for &other in &args.positional[1..] {
        vm.difference_update(set, other)?;
    }
    Ok(Value::None)
}

fn symmetric_difference(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "symmetric_difference", 1, 1)?;
    vm.symmetric_difference(set, args.positional[1])
}

fn symmetric_difference_update(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "symmetric_difference_update", 1, 1)?;
    vm.symmetric_difference_update(set, args.positional[1])?;
    Ok(Value::None)
}

// ----- views of keys and items -----

fn view_isdisjoint(vm: &mut Vm, args: Args) -> R {
    let name = vm.method_name(&args, "isdisjoint");
    args.no_keywords(&name)?;
    takes(&name, args.positional.len().saturating_sub(1), 1, 1)?;
    let (mut view, mut other) = (args.get(0), args.get(1));
    if !vm.is_set_view(view) {
        return Err(type_error(format!(
            "descriptor 'isdisjoint' requires a dictionary view but received '{}'",
            vm.type_name(view)
        )));
    }
    if view.identical(other) {
        return Ok(Value::Bool(vm.set_len(view) == 0));
    }
    // The shorter of the two is walked, when both answer `in` quickly.
    let quick =
        vm.is_set_view(other) || matches!(vm.heap.object(other), Some(Object::Set(s)) if !s.frozen);
    if quick && vm.set_len(other) > vm.set_len(view) {
        (view, other) = (other, view);
    }
    let roots = vm.roots.len();
    let iterator = vm.iterator(other)?;
    vm.roots.push(iterator);
    let mut disjoint = true;
    let slot = vm.roots.len();
    vm.roots.push(Value::Undefined);
    while let Some(item) = vm.next_in_loop(iterator)? {
        vm.roots[slot] = item;
        if vm.contains(view, item)? {
            disjoint = false;
            break;
        }
    }
    vm.roots.truncate(roots);
    Ok(Value::Bool(disjoint))
}

fn isdisjoint(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "isdisjoint", 1, 1)?;
    let other = args.positional[1];
    if matches!(vm.heap.object(other), Some(Object::Set(_))) {
        let roots = vm.roots.len();
        let mut disjoint = true;
        for (hash, key) in vm.rooted_members(other) {
            if vm.set_contains(set, hash, key)? {
                disjoint = false;
                break;
            }
        }
        vm.roots.truncate(roots);
        return Ok(Value::Bool(disjoint));
    }
    let roots = vm.roots.len();
    let iterator = vm.iterator(other)?;
    vm.roots.push(iterator);
    let mut disjoint = true;
    let slot = vm.roots.len();
    vm.roots.push(Value::Undefined);
    while let Some(item) = vm.next_in_loop(iterator)? {
        vm.roots[slot] = item;
        let hash = vm.hash_for_set(item)?;
        if vm.set_contains(set, hash, item)? {
            disjoint = false;
            break;
        }
    }
    vm.roots.truncate(roots);
    Ok(Value::Bool(disjoint))
}

fn issubset(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "issubset", 1, 1)?;
    let roots = vm.roots.len();
    let other = as_set(vm, args.positional[1])?;
    let result = vm.compare(crate::ast::CmpOp::LtE, set, other)?;
    vm.roots.truncate(roots);
    Ok(Value::Bool(result))
}

fn issuperset(vm: &mut Vm, args: Args) -> R {
    let set = exact(vm, &args, "issuperset", 1, 1)?;
    let other = args.positional[1];
    if matches!(vm.heap.object(other), Some(Object::Set(_))) {
        let result = vm.compare(crate::ast::CmpOp::GtE, set, other)?;
        return Ok(Value::Bool(result));
    }
    // As CPython does, the first item that is missing ends the walk.
    let roots = vm.roots.len();
    let iterator = vm.iterator(other)?;
    vm.roots.push(iterator);
    let mut superset = true;
    let slot = vm.roots.len();
    vm.roots.push(Value::Undefined);
    while let Some(item) = vm.next_in_loop(iterator)? {
        vm.roots[slot] = item;
        let hash = vm.hash_for_set(item)?;
        if !vm.set_contains(set, hash, item)? {
            superset = false;
            break;
        }
    }
    vm.roots.truncate(roots);
    Ok(Value::Bool(superset))
}
