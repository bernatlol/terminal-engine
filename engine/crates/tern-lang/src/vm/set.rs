//! The set, laid out like CPython's (`Objects/setobject.c`) so that a script prints and iterates sets
//! of numbers and tuples in the same order in both.

use std::cell::Cell;

use super::hash::Cut;
use super::heap::Heap;
use super::value::Value;

const MIN_SIZE: usize = 8;
/// Slots tried one after another before jumping elsewhere.
const LINEAR_PROBES: usize = 9;
const PERTURB_SHIFT: u32 = 5;
/// The hash of a removed slot.
const DUMMY: u64 = u64::MAX;

#[derive(Clone, Copy, Debug)]
struct Slot {
    hash: u64,
    /// `Undefined` when empty (hash 0) or removed (hash [`DUMMY`]).
    key: Value,
}

const EMPTY: Slot = Slot {
    hash: 0,
    key: Value::Undefined,
};

impl Slot {
    fn is_empty(&self) -> bool {
        self.key.is_undefined() && self.hash == 0
    }

    fn is_dummy(&self) -> bool {
        self.key.is_undefined() && self.hash == DUMMY
    }
}

/// A search of the table for the slots that hold a hash. It can be left and taken up again, so
/// that keys can be compared by code of the program.
#[derive(Clone, Copy, Debug)]
pub struct Walk {
    /// The start of the run of slots being tried, and how far into it.
    at: usize,
    offset: usize,
    perturb: u64,
    /// The last removed slot passed on the way.
    free: Option<usize>,
}

/// What a walk comes to next.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    /// A slot whose key has the hash.
    Candidate(usize, Value),
    /// No more: the key is missing, and this is where to put it.
    Vacant { at: usize, reused: bool },
}

/// Where a key is, or where to put it.
#[derive(Clone, Copy, Debug)]
pub enum Probe {
    Found(usize),
    Vacant { at: usize, reused: bool },
}

#[derive(Clone, Debug)]
pub struct Set {
    table: Vec<Slot>,
    /// Slots that are used or removed.
    fill: usize,
    used: usize,
    /// Where `pop` starts looking.
    finger: usize,
    pub frozen: bool,
    /// Whether a member compares by code of the program: looking one up then needs the machine.
    pub(crate) custom: bool,
    /// Counts the changes, to notice the ones made while comparing.
    pub(crate) version: u64,
    /// The hash of a frozenset, once asked for; 0 before. Every change of the members resets it.
    pub(crate) hash: Cell<u64>,
}

impl Set {
    pub fn new(frozen: bool) -> Set {
        Set {
            table: vec![EMPTY; MIN_SIZE],
            fill: 0,
            used: 0,
            finger: 0,
            frozen,
            custom: false,
            version: 0,
            hash: Cell::new(0),
        }
    }

    pub fn len(&self) -> usize {
        self.used
    }

    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    pub fn size_in_bytes(&self) -> usize {
        self.table.len() * size_of::<Slot>()
    }

    /// The start of a search for a hash.
    pub fn walk(&self, hash: u64) -> Walk {
        Walk {
            at: hash as usize & (self.table.len() - 1),
            offset: 0,
            perturb: hash,
            free: None,
        }
    }

    /// Goes on to the next slot that holds the hash, or to the end of the search.
    pub fn step(&self, walk: &mut Walk, hash: u64) -> Step {
        let mask = self.table.len() - 1;
        loop {
            let probes = if walk.at + LINEAR_PROBES <= mask {
                LINEAR_PROBES
            } else {
                0
            };
            while walk.offset <= probes {
                let at = walk.at + walk.offset;
                walk.offset += 1;
                let slot = &self.table[at];
                if slot.is_empty() {
                    return match walk.free {
                        Some(at) => Step::Vacant { at, reused: true },
                        None => Step::Vacant { at, reused: false },
                    };
                }
                if slot.is_dummy() {
                    // The last removed slot passed on the way is the one reused.
                    walk.free = Some(at);
                } else if slot.hash == hash {
                    return Step::Candidate(at, slot.key);
                }
            }
            walk.offset = 0;
            walk.perturb >>= PERTURB_SHIFT;
            walk.at = walk
                .at
                .wrapping_mul(5)
                .wrapping_add(1)
                .wrapping_add(walk.perturb as usize)
                & mask;
        }
    }

    pub fn probe(&self, heap: &Heap, hash: u64, key: Value) -> Result<Probe, Cut> {
        let mut walk = self.walk(hash);
        loop {
            match self.step(&mut walk, hash) {
                Step::Candidate(at, found) => {
                    if heap.key_eq(found, key)? {
                        return Ok(Probe::Found(at));
                    }
                }
                Step::Vacant { at, reused } => return Ok(Probe::Vacant { at, reused }),
            }
        }
    }

    /// Where a member that differs from all the others goes, and whether the slot was used.
    pub fn vacant(&self, hash: u64) -> (usize, bool) {
        let mut walk = self.walk(hash);
        loop {
            if let Step::Vacant { at, reused } = self.step(&mut walk, hash) {
                return (at, reused);
            }
        }
    }

    pub fn contains(&self, heap: &Heap, hash: u64, key: Value) -> Result<bool, Cut> {
        Ok(matches!(self.probe(heap, hash, key)?, Probe::Found(_)))
    }

    /// Puts a key where [`Set::probe`] said it was missing.
    pub fn insert(&mut self, at: usize, reused: bool, hash: u64, key: Value) {
        self.table[at] = Slot { hash, key };
        self.version += 1;
        self.used += 1;
        self.hash.set(0);
        if reused {
            return;
        }
        self.fill += 1;
        if self.fill * 5 >= (self.table.len() - 1) * 3 {
            let target = if self.used > 50_000 {
                self.used * 2
            } else {
                self.used * 4
            };
            self.resize(target);
        }
    }

    pub fn remove(&mut self, at: usize) {
        self.table[at] = Slot {
            hash: DUMMY,
            key: Value::Undefined,
        };
        self.used -= 1;
        self.version += 1;
        self.hash.set(0);
    }

    fn resize(&mut self, minimum: usize) {
        let mut size = MIN_SIZE;
        while size <= minimum {
            size <<= 1;
        }
        let old = std::mem::replace(&mut self.table, vec![EMPTY; size]);
        let mask = size - 1;
        for slot in old.into_iter().filter(|s| !s.key.is_undefined()) {
            let mut perturb = slot.hash;
            let mut i = slot.hash as usize & mask;
            'search: loop {
                let probes = if i + LINEAR_PROBES <= mask {
                    LINEAR_PROBES
                } else {
                    0
                };
                for at in i..=i + probes {
                    if self.table[at].is_empty() {
                        self.table[at] = slot;
                        break 'search;
                    }
                }
                perturb >>= PERTURB_SHIFT;
                i = i
                    .wrapping_mul(5)
                    .wrapping_add(1)
                    .wrapping_add(perturb as usize)
                    & mask;
            }
        }
        self.fill = self.used;
        self.version += 1;
    }

    /// CPython grows the table once, before merging another set or a dictionary into it.
    pub fn reserve_merge(&mut self, incoming: usize) {
        if (self.fill + incoming) * 5 >= (self.table.len() - 1) * 3 {
            self.resize((self.used + incoming) * 2);
        }
    }

    /// Whether an empty set can copy the table of `source` slot by slot, as CPython does.
    pub fn takes_layout_of(&self, source: &Set) -> bool {
        self.fill == 0 && self.table.len() == source.table.len() && source.fill == source.used
    }

    /// Only after [`Set::takes_layout_of`].
    pub fn copy_layout(&mut self, source: &Set) {
        self.table.copy_from_slice(&source.table);
        self.fill = source.fill;
        self.used = source.used;
        self.custom = source.custom;
        self.version += 1;
        self.hash.set(0);
    }

    /// Rebuilds the table when removed slots take more than a quarter of it, as CPython does after
    /// removing many members at once.
    pub fn drop_dummies(&mut self) {
        if self.fill - self.used <= (self.table.len() - 1) / 4 {
            return;
        }
        let target = if self.used > 50_000 {
            self.used * 2
        } else {
            self.used * 4
        };
        self.resize(target);
    }

    /// Empties the set. Like CPython, it keeps where `pop` was looking.
    pub fn clear(&mut self) {
        *self = Set {
            finger: self.finger,
            version: self.version + 1,
            ..Set::new(self.frozen)
        };
    }

    /// Takes the members of `body`, keeping what belongs to the object: frozen and `pop`'s place.
    pub fn take_body(&mut self, body: Set) {
        *self = Set {
            finger: self.finger,
            frozen: self.frozen,
            version: self.version + 1,
            ..body
        };
    }

    pub fn pop(&mut self) -> Option<Value> {
        if self.used == 0 {
            return None;
        }
        let size = self.table.len();
        let mut at = self.finger % size;
        while self.table[at].key.is_undefined() {
            at = (at + 1) % size;
        }
        let key = self.table[at].key;
        self.remove(at);
        self.finger = at + 1;
        Some(key)
    }

    /// The first key in a slot at or after `position`, with its slot.
    pub fn next_from(&self, position: usize) -> Option<(usize, Value)> {
        self.table
            .iter()
            .enumerate()
            .skip(position)
            .find(|(_, slot)| !slot.key.is_undefined())
            .map(|(i, slot)| (i, slot.key))
    }

    pub fn iter(&self) -> impl Iterator<Item = Value> + '_ {
        self.table
            .iter()
            .filter(|slot| !slot.key.is_undefined())
            .map(|slot| slot.key)
    }

    /// The keys to rewrite in place. A set whose keys change has to be built again afterwards.
    pub(super) fn keys_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        self.table
            .iter_mut()
            .filter(|slot| !slot.key.is_undefined())
            .map(|slot| &mut slot.key)
    }

    /// The keys with their hashes, in table order.
    pub fn hashed_keys(&self) -> Vec<(u64, Value)> {
        self.table
            .iter()
            .filter(|slot| !slot.key.is_undefined())
            .map(|slot| (slot.hash, slot.key))
            .collect()
    }
}
