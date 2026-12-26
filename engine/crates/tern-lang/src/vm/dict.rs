//! An insertion-ordered hash map with Python's key equality.
//!
//! Removing leaves a hole in the entries, which are closed up when an insertion finds no room, on the
//! schedule of CPython (`Objects/dictobject.c`): a script that changes a dictionary while it walks it
//! then sees what it would see there.
//!
//! Looking a key up needs the heap (to compare strings and tuples), and a dictionary lives in the heap,
//! so changing one is done in two steps: find the position with a shared borrow, then write.

use hashbrown::HashTable;

use super::hash::{Cut, mix_with, process_secret};
use super::heap::Heap;
use super::value::Value;

#[derive(Clone, Copy, Debug)]
struct Entry {
    hash: u64,
    /// `Undefined` once removed.
    key: Value,
    value: Value,
}

/// Which of the dictionaries of Python it is.
#[derive(Clone, Copy, Debug, Default)]
pub enum DictKind {
    #[default]
    Plain,
    /// `collections.defaultdict`, with its factory.
    Default(Value),
    /// `collections.OrderedDict`.
    Ordered,
    /// `collections.Counter`.
    Counter,
}

#[derive(Debug, Default)]
pub struct Dict {
    pub(crate) kind: DictKind,
    /// No entry before this position is in use: what makes taking from the front cheap.
    first: usize,
    entries: Vec<Entry>,
    index: HashTable<u32>,
    live: usize,
    /// Insertions left before the entries are rebuilt.
    room: usize,
    /// Whether a key compares by code of the program: looking one up then needs the machine.
    pub(crate) custom: bool,
    /// Counts the changes of keys, to notice the ones made while comparing.
    pub(crate) version: u64,
}

/// Where the table keeps a hash. The hashes of small integers are the integers themselves, which
/// need spreading out, and anyone can choose them: the place is mixed with a secret of the process.
/// Nothing sees it, since a dictionary is walked in the order of its insertions.
fn spread(hash: u64) -> u64 {
    mix_with(hash, process_secret())
}

impl Dict {
    /// What one more entry takes, its place in the index included.
    pub const ENTRY_BYTES: usize = size_of::<Entry>() + 8;

    pub fn len(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub fn size_in_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<Entry>() + self.entries.len() * 8
    }

    /// The position of the entry with this key.
    pub fn find(&self, heap: &Heap, hash: u64, key: Value) -> Result<Option<usize>, Cut> {
        let mut cut = None;
        let found = self.index.find(spread(hash), |&i| {
            let entry = &self.entries[i as usize];
            // One comparison that is cut ends the search.
            cut.is_some()
                || entry.hash == hash
                    && heap.key_eq(entry.key, key).unwrap_or_else(|e| {
                        cut = Some(e);
                        true
                    })
        });
        match cut {
            Some(cut) => Err(cut),
            None => Ok(found.map(|&i| i as usize)),
        }
    }

    /// The positions of the entries whose key has this hash, the oldest first.
    pub fn candidates(&self, hash: u64) -> Vec<usize> {
        let mut found: Vec<usize> = self
            .index
            .iter_hash(spread(hash))
            .map(|&i| i as usize)
            .filter(|&i| self.entries[i].hash == hash)
            .collect();
        found.sort_unstable();
        found
    }

    /// The key and the value of the entry at a position.
    pub fn entry(&self, position: usize) -> (Value, Value) {
        let entry = &self.entries[position];
        (entry.key, entry.value)
    }

    pub fn set_value(&mut self, position: usize, value: Value) {
        self.entries[position].value = value;
    }

    /// Adds a key that is not in the dictionary.
    pub fn push(&mut self, hash: u64, key: Value, value: Value) {
        if self.room == 0 {
            self.rebuild();
        }
        self.room -= 1;
        let position = u32::try_from(self.entries.len()).expect("fewer than 2^32 entries");
        self.entries.push(Entry { hash, key, value });
        self.version += 1;
        let entries = &self.entries;
        self.index.insert_unique(spread(hash), position, |&i| {
            spread(entries[i as usize].hash)
        });
        self.live += 1;
    }

    /// Removes the entry at a position and returns its key and value.
    pub fn remove(&mut self, position: usize) -> (Value, Value) {
        let Entry { hash, key, value } = self.entries[position];
        if let Ok(found) = self
            .index
            .find_entry(spread(hash), |&i| i as usize == position)
        {
            found.remove();
        }
        self.entries[position].key = Value::Undefined;
        self.entries[position].value = Value::Undefined;
        self.live -= 1;
        self.version += 1;
        if position == self.first {
            while self
                .entries
                .get(self.first)
                .is_some_and(|e| e.key.is_undefined())
            {
                self.first += 1;
            }
        }
        (key, value)
    }

    /// Removes the last entry and returns its key and value. As CPython does, it also gives up the
    /// holes before it, so the next insertion lands right after what is left.
    pub fn pop_last(&mut self) -> Option<(Value, Value)> {
        let position = self.entries.iter().rposition(|e| !e.key.is_undefined())?;
        let pair = self.remove(position);
        self.entries.truncate(position);
        self.first = self.first.min(position);
        Some(pair)
    }

    /// Closes the holes, and makes room as CPython does: its table gets the first power of two that
    /// is three times the live entries, at least 8, and takes two thirds of that in entries.
    fn rebuild(&mut self) {
        self.version += 1;
        let size = (self.live * 3).max(8).next_power_of_two();
        self.room = size * 2 / 3 - self.live;
        if self.entries.len() == self.live {
            return;
        }
        self.entries.retain(|entry| !entry.key.is_undefined());
        self.first = 0;
        self.index.clear();
        let entries = &self.entries;
        for (position, entry) in entries.iter().enumerate() {
            self.index
                .insert_unique(spread(entry.hash), position as u32, |&i| {
                    spread(entries[i as usize].hash)
                });
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
        self.first = 0;
        self.live = 0;
        self.room = 0;
        self.custom = false;
        self.version += 1;
    }

    /// The first entry at or after `position`, with its position.
    pub fn next_from(&self, position: usize) -> Option<(usize, Value, Value)> {
        self.entries
            .iter()
            .enumerate()
            .skip(position.max(self.first))
            .find(|(_, entry)| !entry.key.is_undefined())
            .map(|(i, entry)| (i, entry.key, entry.value))
    }

    /// The last entry before `position`, with its position.
    pub fn previous_from(&self, position: usize) -> Option<(usize, Value, Value)> {
        self.entries
            .iter()
            .enumerate()
            .take(position)
            .rfind(|(_, entry)| !entry.key.is_undefined())
            .map(|(i, entry)| (i, entry.key, entry.value))
    }

    /// Where a walk from the end starts.
    pub fn end(&self) -> usize {
        self.entries.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (Value, Value)> + '_ {
        self.entries
            .iter()
            .filter(|entry| !entry.key.is_undefined())
            .map(|entry| (entry.key, entry.value))
    }

    /// The keys and values to rewrite in place. A dictionary whose keys change has to be built
    /// again afterwards.
    pub(super) fn entries_mut(&mut self) -> impl Iterator<Item = (&mut Value, &mut Value)> {
        self.entries
            .iter_mut()
            .filter(|entry| !entry.key.is_undefined())
            .map(|entry| (&mut entry.key, &mut entry.value))
    }

    /// The entries with their hashes, to copy them without hashing again.
    pub fn hashed_entries(&self) -> Vec<(u64, Value, Value)> {
        self.entries
            .iter()
            .filter(|entry| !entry.key.is_undefined())
            .map(|entry| (entry.hash, entry.key, entry.value))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dictionary_used_as_a_queue_does_not_grow() {
        let mut dict = Dict::default();
        for i in 0..100_000 {
            dict.push(i, Value::Int(i as i64), Value::None);
            if dict.len() > 10 {
                let (oldest, ..) = dict.next_from(0).expect("an entry");
                dict.remove(oldest);
            }
        }
        assert_eq!(dict.len(), 10);
        assert!(dict.entries.len() <= 42, "{} entries", dict.entries.len());
    }

    #[test]
    fn numbers_chosen_to_share_a_place_in_the_table_do_not() {
        // The table takes the place from the low bits and a tag from the top seven. These integers
        // agree in both under a multiplication that anyone can undo.
        const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut inverse: u64 = 1;
        for _ in 0..6 {
            inverse = inverse.wrapping_mul(2u64.wrapping_sub(GOLDEN.wrapping_mul(inverse)));
        }
        let chosen: Vec<u64> = (0u64..)
            .map(|i| (i << 20).rotate_right(26).wrapping_mul(inverse))
            .filter(|&hash| hash < (1 << 61))
            .take(1000)
            .collect();
        let places: std::collections::HashSet<u64> =
            chosen.iter().map(|&hash| spread(hash) & 0xfffff).collect();
        assert!(places.len() > 900, "{} places", places.len());
    }
}
