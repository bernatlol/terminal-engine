//! Hashing and looking up the keys of dictionaries and sets when a class of the program has its say:
//! `__hash__` and `__eq__`.
//!
//! Numbers, strings and tuples of them are looked up with the heap borrowed, as fast as always. An
//! object, or a container that holds one, has to be compared by the machine, which runs code that
//! may change the table being searched: then the search starts again, as in CPython.

use super::Vm;
use super::error::{VmResult, type_error};
use super::hash::{Cut, HashError};
use super::object::Object;
use super::ops::{DEPTH_LIMIT, too_deep};
use super::set::{Probe, Step};
use super::special::Special;
use super::value::Value;

impl Vm {
    /// The error of a comparison of keys that could not be finished.
    pub(super) fn cut_short(&mut self, _: Cut) -> Box<super::PyError> {
        if self.heap.eq_overflow.replace(false) {
            return too_deep();
        }
        super::PyError::interrupt(self.heap.meter.take().unwrap_or_default())
    }

    /// Whether comparing this key with another may take the machine.
    pub(super) fn needs_machine(&self, key: Value) -> bool {
        self.heap.needs_machine(key, 0)
    }

    /// `hash(value)`, or why there is none. An error is one that a `__hash__` raised.
    pub(super) fn hash_of(&mut self, value: Value) -> VmResult<Result<u64, HashError>> {
        match self.heap.hash(value) {
            Err(HashError::NeedsMachine) => self.hash_with_methods(value),
            hash => Ok(hash),
        }
    }

    /// Each tuple or slice around an object is a level of the Rust stack. The levels are counted
    /// in the machine because a `__hash__` can come back here and add its own.
    fn hash_with_methods(&mut self, value: Value) -> VmResult<Result<u64, HashError>> {
        let (items, slice) = match self.heap.object(value) {
            Some(Object::Instance(_)) => return self.instance_hash(value),
            Some(Object::Tuple(tuple)) if self.heap.keys_by_class(tuple) => {
                return self.instance_hash(value);
            }
            Some(Object::Tuple(tuple)) if tuple.hash.get() != 0 => {
                let deep = self.hash_depth + tuple.height.get() > DEPTH_LIMIT;
                return Ok(match deep {
                    true => Err(HashError::TooDeep),
                    false => Ok(tuple.hash.get()),
                });
            }
            Some(Object::Tuple(items)) => (items.to_vec(), false),
            Some(Object::Slice(parts)) => (parts.to_vec(), true),
            _ => return Ok(self.heap.hash(value)),
        };
        if self.hash_depth >= DEPTH_LIMIT {
            return Ok(Err(HashError::TooDeep));
        }
        let roots = self.root_all(&[value]);
        self.hash_depth += 1;
        let hashes = self.hash_items(items);
        self.hash_depth -= 1;
        self.roots.truncate(roots);
        Ok(
            hashes?.map(|hashes| match (slice, self.heap.object(value)) {
                (false, Some(Object::Tuple(tuple))) => {
                    self.heap.keep_hash(tuple, self.heap.hash_tuple(hashes))
                }
                _ => self.heap.hash_slice(hashes),
            }),
        )
    }

    /// What `tuple.__hash__` gives: the hash of the items, whatever the class of the tuple says.
    pub(super) fn item_hash(&mut self, value: Value) -> VmResult<Result<u64, HashError>> {
        let Some(Object::Tuple(tuple)) = self.heap.object(value) else {
            return self.hash_of(value);
        };
        let items = tuple.to_vec();
        if self.hash_depth >= DEPTH_LIMIT {
            return Ok(Err(HashError::TooDeep));
        }
        let roots = self.root_all(&[value]);
        self.hash_depth += 1;
        let hashes = self.hash_items(items);
        self.hash_depth -= 1;
        self.roots.truncate(roots);
        Ok(hashes?.map(|hashes| self.heap.hash_tuple(hashes)))
    }

    fn hash_items(&mut self, items: Vec<Value>) -> VmResult<Result<Vec<u64>, HashError>> {
        let mut hashes = Vec::with_capacity(items.len());
        for item in items {
            self.work(1)?;
            match self.hash_with_methods(item)? {
                Ok(hash) => hashes.push(hash),
                Err(e) => return Ok(Err(e)),
            }
        }
        Ok(Ok(hashes))
    }

    /// The hash of an object: the first class of its ancestors that has `__hash__` or `__eq__`
    /// decides. One that only has `__eq__` leaves its objects without a hash.
    fn instance_hash(&mut self, value: Value) -> VmResult<Result<u64, HashError>> {
        let hash = self.special_names[Special::Hash as usize];
        let eq = self.special_names[Special::Eq as usize];
        let class = self.class_of(value);
        let mut method = None;
        for &ancestor in &self.class(class).mro {
            let attrs = &self.class(ancestor).attrs;
            if let Some(found) = attrs.get(hash) {
                method = Some(found);
                break;
            }
            if attrs.get(eq).is_some() {
                method = Some(Value::None);
                break;
            }
        }
        match method {
            None => Ok(Ok(Self::identity_hash(value))),
            Some(Value::None) => Ok(Err(HashError::Unhashable(
                self.type_name(value).into_owned().into(),
            ))),
            Some(method) => {
                let result = self.call_special(value, method, &[])?;
                let hash = match result {
                    Value::Int(hash) => hash,
                    Value::Bool(hash) => i64::from(hash),
                    _ => return Err(type_error("__hash__ method should return an integer")),
                };
                // -1 stands for an error inside CPython, so no object hashes to it.
                Ok(Ok(if hash == -1 { -2 } else { hash } as u64))
            }
        }
    }

    /// What `object.__hash__` gives.
    pub(super) fn identity_hash(value: Value) -> u64 {
        match value {
            Value::Obj(r) => u64::from(r.0) + 1,
            _ => 0,
        }
    }

    /// The position of the entry of a dictionary with this key.
    pub(super) fn dict_find(
        &mut self,
        dict: Value,
        hash: u64,
        key: Value,
    ) -> VmResult<Option<usize>> {
        let table = self.dict(dict);
        if !table.custom && !self.needs_machine(key) {
            return table
                .find(&self.heap, hash, key)
                .map_err(|cut| self.cut_short(cut));
        }
        let roots = self.root_all(&[dict, key]);
        let found = self.search_dict(dict, hash, key);
        self.roots.truncate(roots);
        found
    }

    fn search_dict(&mut self, dict: Value, hash: u64, key: Value) -> VmResult<Option<usize>> {
        'search: loop {
            let version = self.dict(dict).version;
            for at in self.dict(dict).candidates(hash) {
                let (stored, _) = self.dict(dict).entry(at);
                if stored.identical(key) {
                    return Ok(Some(at));
                }
                let roots = self.root_all(&[stored]);
                let equal = self.equals(stored, key);
                self.roots.truncate(roots);
                let equal = equal?;
                if self.dict(dict).version != version {
                    continue 'search;
                }
                if equal {
                    return Ok(Some(at));
                }
            }
            return Ok(None);
        }
    }

    /// Where a key is in a set, or where to put it.
    pub(super) fn set_probe(&mut self, set: Value, hash: u64, key: Value) -> VmResult<Probe> {
        let table = self.set(set);
        if !table.custom && !self.needs_machine(key) {
            return table
                .probe(&self.heap, hash, key)
                .map_err(|cut| self.cut_short(cut));
        }
        let roots = self.root_all(&[set, key]);
        let found = self.search_set(set, hash, key);
        self.roots.truncate(roots);
        found
    }

    fn search_set(&mut self, set: Value, hash: u64, key: Value) -> VmResult<Probe> {
        'search: loop {
            let version = self.set(set).version;
            let mut walk = self.set(set).walk(hash);
            loop {
                let (at, stored) = match self.set(set).step(&mut walk, hash) {
                    Step::Candidate(at, stored) => (at, stored),
                    Step::Vacant { at, reused } => return Ok(Probe::Vacant { at, reused }),
                };
                if stored.identical(key) {
                    return Ok(Probe::Found(at));
                }
                let roots = self.root_all(&[stored]);
                let equal = self.equals(stored, key);
                self.roots.truncate(roots);
                let equal = equal?;
                if self.set(set).version != version {
                    continue 'search;
                }
                if equal {
                    return Ok(Probe::Found(at));
                }
            }
        }
    }

    pub(super) fn set_contains(&mut self, set: Value, hash: u64, key: Value) -> VmResult<bool> {
        Ok(matches!(self.set_probe(set, hash, key)?, Probe::Found(_)))
    }

    /// The members of a set with their hashes, to walk while code of the program may run: they
    /// are rooted until the caller cuts the root list back.
    pub(super) fn rooted_members(&mut self, set: Value) -> Vec<(u64, Value)> {
        let members = self.set(set).hashed_keys();
        self.charge(members.len());
        self.roots.extend(members.iter().map(|&(_, key)| key));
        members
    }

    /// The same for the entries of a dictionary.
    pub(super) fn rooted_entries(&mut self, dict: Value) -> Vec<(u64, Value, Value)> {
        let entries = self.dict(dict).hashed_entries();
        self.charge(entries.len());
        for &(_, key, value) in &entries {
            self.roots.extend([key, value]);
        }
        entries
    }
}
