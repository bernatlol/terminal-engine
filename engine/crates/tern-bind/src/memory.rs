//! The memory of what the engine holds for script objects (pictures, shapes, sounds): it counts
//! against the memory limit of the script, and an object stays alive, and counted, while the engine
//! uses what it stands for.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

use tern_lang::{Value, Vm, VmResult, WeakHandle};

use crate::context::ctx;

/// What an object stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Image,
    Mesh,
    Material,
}

/// Objects by key, without keeping them alive.
struct Table<K> {
    map: HashMap<K, WeakHandle>,
    /// The size at which the entries of collected objects are thrown out.
    prune_at: usize,
}

impl<K> Default for Table<K> {
    fn default() -> Self {
        Table {
            map: HashMap::new(),
            prune_at: 64,
        }
    }
}

#[derive(Default)]
pub(crate) struct Registry {
    /// The object of each picture, mesh and material that has one.
    objects: RefCell<Table<(Kind, u64)>>,
    /// The object that the bytes of a shared buffer were counted on.
    counted: RefCell<Table<usize>>,
}

fn lookup<K: Eq + Hash>(vm: &mut Vm, table: &RefCell<Table<K>>, key: &K) -> Option<Value> {
    let weak = table.borrow().map.get(key)?.clone();
    let handle = vm.upgrade(&weak)?;
    Some(vm.object_value(&handle))
}

fn insert<K: Eq + Hash>(vm: &mut Vm, table: &RefCell<Table<K>>, key: K, object: Value) {
    let host = vm.to_host(object);
    let tern_lang::HostValue::Object(handle) = host else {
        return;
    };
    let weak = vm.downgrade(&handle);
    let full = {
        let mut table = table.borrow_mut();
        table.map.insert(key, weak);
        table.map.len() >= table.prune_at
    };
    if full {
        let mut entries = std::mem::take(&mut table.borrow_mut().map);
        entries.retain(|_, weak| vm.upgrade(weak).is_some());
        let mut table = table.borrow_mut();
        table.prune_at = (2 * entries.len()).max(64);
        table.map = entries;
    }
}

/// The object that stands for this, if the script still has it.
pub(crate) fn find(vm: &mut Vm, kind: Kind, id: u64) -> Option<Value> {
    let ctx = ctx(vm);
    lookup(vm, &ctx.memory.objects, &(kind, id))
}

/// Makes `object` the one that stands for this.
pub(crate) fn remember(vm: &mut Vm, kind: Kind, id: u64, object: Value) {
    let ctx = ctx(vm);
    insert(vm, &ctx.memory.objects, (kind, id), object);
}

/// Counts on `object` the bytes that it keeps in memory. `shared` tells a buffer that several
/// objects may have: it is counted once.
pub(crate) fn count(vm: &mut Vm, object: Value, bytes: usize, shared: Option<usize>) {
    if let Some(shared) = shared {
        let ctx = ctx(vm);
        if lookup(vm, &ctx.memory.counted, &shared).is_some() {
            return;
        }
        insert(vm, &ctx.memory.counted, shared, object);
    }
    vm.grow_payload(object, bytes);
}

/// The object `owner` now uses `new` (the object of a picture, mesh or material) where it used what
/// `old` tells apart: the new one is kept alive with it, the old one is let go.
pub(crate) fn replace(
    vm: &mut Vm,
    owner: Value,
    kind: Kind,
    old: Option<u64>,
    new: Option<Value>,
) -> VmResult<()> {
    let owner = vm.to_host(owner);
    if let Some(new) = new {
        let new = vm.to_host(new);
        vm.keep(&owner, &new).map_err(|e| vm.reraise(&e))?;
    }
    if let Some(old) = old
        && let Some(old) = find(vm, kind, old)
    {
        let old = vm.to_host(old);
        vm.unkeep(&owner, &old);
    }
    Ok(())
}
