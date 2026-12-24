//! `hash()` and the equality used by dictionaries and sets. Numbers and tuples hash as in CPython, which
//! fixes the order of the sets that hold them.

use std::borrow::Cow;
use std::cell::Cell;

use super::dict::DictKind;
use super::heap::Heap;
use super::object::{Object, Tuple, ViewKind};
use super::ops::DEPTH_LIMIT;
use super::value::Value;

/// CPython's modulus for numeric hashes, the Mersenne prime 2^61 - 1.
const MODULUS: u64 = (1 << 61) - 1;

pub fn hash_int(value: i64) -> u64 {
    let magnitude = (value.unsigned_abs() % MODULUS) as i64;
    let hash = if value < 0 { -magnitude } else { magnitude };
    if hash == -1 {
        -2_i64 as u64
    } else {
        hash as u64
    }
}

/// The mantissa in `[0.5, 1)` and the exponent of a finite, positive number.
fn frexp(value: f64) -> (f64, i32) {
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    if exponent == 0 {
        if value == 0.0 {
            return (0.0, 0);
        }
        let (mantissa, exponent) = frexp(value * 2f64.powi(54));
        return (mantissa, exponent - 54);
    }
    let mantissa = f64::from_bits((bits & !(0x7ff << 52)) | (1022 << 52));
    (mantissa, exponent - 1022)
}

pub fn hash_float(value: f64) -> u64 {
    if value.is_infinite() {
        return if value > 0.0 {
            314_159
        } else {
            -314_159_i64 as u64
        };
    }
    if value.is_nan() {
        return 0;
    }
    let (mut mantissa, mut exponent) = frexp(value.abs());
    let mut x: u64 = 0;
    while mantissa != 0.0 {
        x = ((x << 28) & MODULUS) | (x >> (61 - 28));
        mantissa *= 268_435_456.0;
        exponent -= 28;
        let digit = mantissa as u64;
        mantissa -= digit as f64;
        x += digit;
        if x >= MODULUS {
            x -= MODULUS;
        }
    }
    let shift = if exponent >= 0 {
        exponent % 61
    } else {
        60 - ((-1 - exponent) % 61)
    };
    x = ((x << shift) & MODULUS) | x.checked_shr(61 - shift as u32).unwrap_or(0);
    let signed = if value < 0.0 { -(x as i64) } else { x as i64 };
    if signed == -1 {
        -2_i64 as u64
    } else {
        signed as u64
    }
}

pub fn hash_str(text: &str) -> u64 {
    const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
    let mut hash = text.len() as u64;
    let mut chunks = text.as_bytes().chunks_exact(8);
    for chunk in &mut chunks {
        let word = u64::from_le_bytes(chunk.try_into().expect("8 bytes"));
        hash = (hash.rotate_left(5) ^ word).wrapping_mul(K);
    }
    for &byte in chunks.remainder() {
        hash = (hash.rotate_left(5) ^ u64::from(byte)).wrapping_mul(K);
    }
    hash
}

const PRIME_1: u64 = 11_400_714_785_074_694_791;
const PRIME_2: u64 = 14_029_467_366_897_019_727;
const PRIME_5: u64 = 2_870_177_450_012_600_261;

/// The rounds of xxHash over the hashes of the items.
fn mix(hashes: impl Iterator<Item = u64>) -> u64 {
    hashes.fold(PRIME_5, |acc, lane| {
        acc.wrapping_add(lane.wrapping_mul(PRIME_2))
            .rotate_left(31)
            .wrapping_mul(PRIME_1)
    })
}

/// -1 reports an error inside CPython, so no object hashes to it.
fn not_minus_one(hash: u64, instead: u64) -> u64 {
    if hash == u64::MAX { instead } else { hash }
}

/// xxHash-based combination, as CPython does for tuples.
fn combine(hashes: impl ExactSizeIterator<Item = u64>) -> u64 {
    let length = hashes.len() as u64;
    let acc = mix(hashes).wrapping_add(length ^ (PRIME_5 ^ 3_527_539));
    not_minus_one(acc, 1_546_275_796)
}

/// CPython's `frozenset_hash`: the order of the members does not matter.
fn combine_unordered(hashes: impl ExactSizeIterator<Item = u64>) -> u64 {
    let length = hashes.len() as u64;
    let mut hash = hashes.fold(0, |acc, h| {
        acc ^ ((h ^ 89_869_747) ^ (h << 16)).wrapping_mul(3_644_798_167)
    });
    hash ^= (length + 1).wrapping_mul(1_927_868_237);
    hash ^= (hash >> 11) ^ (hash >> 25);
    hash = hash.wrapping_mul(69_069).wrapping_add(907_133_923);
    not_minus_one(hash, 590_923_713)
}

const NONE_HASH: u64 = 0xfca8_6420;

/// The hash of a tuple from those of its items.
pub fn hash_tuple(items: Vec<u64>) -> u64 {
    combine(items.into_iter())
}

/// The hash of a slice from those of its parts.
pub fn hash_slice(parts: Vec<u64>) -> u64 {
    not_minus_one(mix(parts.into_iter()), 1_546_275_796)
}

/// The hash kept in `cache`, computed the first time.
fn cached(cache: &Cell<u64>, compute: impl FnOnce() -> u64) -> u64 {
    let mut hash = cache.get();
    if hash == 0 {
        hash = compute();
        cache.set(hash);
    }
    hash
}

/// Why a value has no hash.
#[derive(Clone, Debug)]
pub enum HashError {
    /// The name of the type that cannot be hashed.
    Unhashable(Cow<'static, str>),
    /// Containers nested too deep to walk.
    TooDeep,
    /// It holds an object, whose hash its class decides: only the machine can ask.
    NeedsMachine,
}

/// A comparison of keys that could not be finished: it went deeper than the limit, or the host
/// stopped the script in the middle of containers. [`super::Vm::cut_short`] gives the error.
#[derive(Clone, Copy, Debug)]
pub struct Cut;

/// `int == float` without rounding the integer.
pub fn int_equals_float(i: i64, f: f64) -> bool {
    // 2^63 is the first float above the range of i64.
    f.fract() == 0.0 && f >= -(2f64.powi(63)) && f < 2f64.powi(63) && f as i64 == i
}

impl Heap {
    /// `hash(value)`, or why there is none.
    pub fn hash(&self, value: Value) -> Result<u64, HashError> {
        self.hash_at(value, 0)
    }

    fn hash_at(&self, value: Value, depth: u32) -> Result<u64, HashError> {
        if depth > DEPTH_LIMIT {
            return Err(HashError::TooDeep);
        }
        Ok(match value {
            Value::Int(i) => hash_int(i),
            Value::Bool(b) => u64::from(b),
            Value::Float(f) => hash_float(f),
            Value::None => NONE_HASH,
            Value::Undefined => 0,
            Value::Native(native) => std::ptr::from_ref(native) as u64 >> 4,
            Value::Obj(r) => match self.get(r) {
                Object::Str(s) => cached(&s.hash, || hash_str(&s.text())),
                // Kept once computed, as CPython does: a tuple that holds the same tuple twice,
                // many levels deep, would take for ever otherwise.
                Object::Tuple(tuple) if self.keys_by_class(tuple) => {
                    return Err(HashError::NeedsMachine);
                }
                Object::Tuple(tuple) => match tuple.hash.get() {
                    0 => {
                        let hashes: Result<Vec<u64>, _> =
                            tuple.iter().map(|&v| self.hash_at(v, depth + 1)).collect();
                        self.keep_hash(tuple, hash_tuple(hashes?))
                    }
                    _ if depth + tuple.height.get() > DEPTH_LIMIT => {
                        return Err(HashError::TooDeep);
                    }
                    hash => hash,
                },
                // Equal ranges hash alike: what does not change their items is left out.
                Object::Range(range) => {
                    let length = range.len();
                    let start = if length == 0 {
                        NONE_HASH
                    } else {
                        hash_int(range.start)
                    };
                    let step = if length <= 1 {
                        NONE_HASH
                    } else {
                        hash_int(range.step)
                    };
                    combine([hash_int(length as i64), start, step].into_iter())
                }
                Object::Set(set) if set.frozen => cached(&set.hash, || {
                    combine_unordered(set.hashed_keys().into_iter().map(|(hash, _)| hash))
                }),
                Object::List(_) => return Err(HashError::Unhashable("list".into())),
                Object::Dict(dict) => {
                    let name = match dict.kind {
                        DictKind::Plain => "dict",
                        DictKind::Default(_) => "collections.defaultdict",
                        DictKind::Ordered => "collections.OrderedDict",
                        DictKind::Counter => "Counter",
                    };
                    return Err(HashError::Unhashable(name.into()));
                }
                Object::Deque(_) => {
                    return Err(HashError::Unhashable("collections.deque".into()));
                }
                Object::Set(_) => return Err(HashError::Unhashable("set".into())),
                // Keys and items compare as sets and have no hash; values are only equal to
                // themselves, and hash by identity.
                Object::View {
                    kind: ViewKind::Keys,
                    ..
                } => return Err(HashError::Unhashable("dict_keys".into())),
                Object::View {
                    kind: ViewKind::Items,
                    ..
                } => return Err(HashError::Unhashable("dict_items".into())),
                // A slice keeps no hash, so slices that hold the same one twice, many levels
                // deep, take for ever: only the machine can walk them, which stops in time.
                Object::Slice(parts)
                    if parts
                        .iter()
                        .any(|&v| matches!(self.object(v), Some(Object::Slice(_)))) =>
                {
                    return Err(HashError::NeedsMachine);
                }
                Object::Slice(parts) => {
                    let hashes: Result<Vec<u64>, _> =
                        parts.iter().map(|&v| self.hash_at(v, depth + 1)).collect();
                    hash_slice(hashes?)
                }
                Object::Instance(_) => return Err(HashError::NeedsMachine),
                // Two of these are equal when they are the same method of the same object, so
                // they hash by the identity of the two.
                &Object::BoundMethod { receiver, function } => combine(
                    [self.identity_hash(receiver), self.identity_hash(function)].into_iter(),
                ),
                _ => u64::from(r.0) + 1,
            },
        })
    }

    /// Remembers the hash of a tuple, and how many levels of tuples it took.
    pub(super) fn keep_hash(&self, tuple: &Tuple, hash: u64) -> u64 {
        let height = tuple.iter().map(|&v| self.height(v)).max().unwrap_or(0) + 1;
        tuple.height.set(height);
        tuple.hash.set(hash);
        hash
    }

    /// The levels of tuples and slices in a value that has been hashed.
    fn height(&self, value: Value) -> u32 {
        match self.object(value) {
            Some(Object::Tuple(tuple)) => tuple.height.get(),
            Some(Object::Slice(parts)) => {
                parts.iter().map(|&v| self.height(v)).max().unwrap_or(0) + 1
            }
            _ => 0,
        }
    }

    /// Whether comparing this key with another may take the machine: whether it is, or holds, an
    /// object of a class or a set of such.
    pub(super) fn needs_machine(&self, key: Value, depth: u32) -> bool {
        if depth > DEPTH_LIMIT {
            return true;
        }
        match self.object(key) {
            Some(Object::Instance(_)) => true,
            Some(Object::Tuple(tuple)) if self.keys_by_class(tuple) => true,
            Some(Object::Tuple(tuple)) => {
                if tuple.custom.get() == 0 {
                    let custom = tuple.iter().any(|&v| self.needs_machine(v, depth + 1));
                    tuple.custom.set(1 + u8::from(custom));
                }
                tuple.custom.get() == 2
            }
            Some(Object::Slice(parts)) => {
                self.charge(parts.len()) || parts.iter().any(|&v| self.needs_machine(v, depth + 1))
            }
            Some(Object::Set(set)) => set.custom,
            _ => false,
        }
    }

    /// Whether the class of a named tuple defines `__hash__` or `__eq__`, which then decide how
    /// it works as a key, in place of its items.
    pub(super) fn keys_by_class(&self, tuple: &Tuple) -> bool {
        let (Some(class), Some(names)) = (tuple.class, self.key_names) else {
            return false;
        };
        let Object::Class(class) = self.get(class) else {
            return false;
        };
        class.mro.iter().any(|&ancestor| {
            matches!(self.get(ancestor), Object::Class(c)
                if names.iter().any(|&name| c.attrs.get(name).is_some()))
        })
    }

    /// A hash that goes with `is`, for any value, hashable or not.
    fn identity_hash(&self, value: Value) -> u64 {
        match value {
            Value::Obj(r) => u64::from(r.0) + 1,
            Value::Float(f) => f.to_bits(),
            // The other immediates hash by their value and never fail.
            immediate => self.hash(immediate).unwrap_or(0),
        }
    }

    /// Equality of hashable values: what dictionary keys and set members use. NaN is equal to itself,
    /// as the identity check of CPython makes it for the same object.
    ///
    /// There may be no answer: see [`Cut`]. No answer is ever made up, which could put a value
    /// under the wrong key.
    pub fn key_eq(&self, a: Value, b: Value) -> Result<bool, Cut> {
        if a.identical(b) {
            return Ok(true);
        }
        // Hashing bounds how deep tuples can be, but frozensets keep their hashes: the depth is
        // counted here too. Beyond the limit the script fails, and so does every comparison until
        // the error is raised, which ends the searches that wait for one.
        if self.eq_overflow.get() {
            return Err(Cut);
        }
        let depth = self.eq_depth.get();
        if depth > DEPTH_LIMIT {
            self.eq_overflow.set(true);
            self.pending.set(true);
            return Err(Cut);
        }
        self.eq_depth.set(depth + 1);
        let equal = self.contents_equal(a, b);
        self.eq_depth.set(depth);
        equal
    }

    /// Counts the comparison of the items of a container, and gives up when the host stops the
    /// script. That ends a walk of containers that hold the same one twice, many levels deep. The
    /// outermost containers are always compared in full.
    fn count_items(&self, items: usize) -> Result<(), Cut> {
        match self.charge(items) && self.eq_depth.get() > 1 {
            true => Err(Cut),
            false => Ok(()),
        }
    }

    fn contents_equal(&self, a: Value, b: Value) -> Result<bool, Cut> {
        Ok(match (a, b) {
            (Value::Int(x), Value::Int(y)) => x == y,
            (Value::Int(x), Value::Bool(y)) | (Value::Bool(y), Value::Int(x)) => x == i64::from(y),
            (Value::Int(i), Value::Float(f)) | (Value::Float(f), Value::Int(i)) => {
                int_equals_float(i, f)
            }
            (Value::Bool(b), Value::Float(f)) | (Value::Float(f), Value::Bool(b)) => {
                int_equals_float(i64::from(b), f)
            }
            (Value::Float(x), Value::Float(y)) => x == y,
            (Value::Obj(x), Value::Obj(y)) => match (self.get(x), self.get(y)) {
                (Object::Str(x), Object::Str(y)) => {
                    self.charge(x.byte_len() / 64);
                    *x.text() == *y.text()
                }
                (
                    &Object::BoundMethod { receiver, function },
                    &Object::BoundMethod {
                        receiver: other_receiver,
                        function: other_function,
                    },
                ) => receiver.identical(other_receiver) && function.identical(other_function),
                (Object::Tuple(x), Object::Tuple(y)) => {
                    if x.len() != y.len() {
                        return Ok(false);
                    }
                    self.count_items(x.len() + 1)?;
                    self.all_equal(x, y)?
                }
                (Object::Slice(x), Object::Slice(y)) => {
                    self.count_items(x.len())?;
                    self.all_equal(&x[..], &y[..])?
                }
                (Object::Range(x), Object::Range(y)) => {
                    let n = x.len();
                    n == y.len() && (n == 0 || x.start == y.start && (n == 1 || x.step == y.step))
                }
                (Object::Set(x), Object::Set(y)) => {
                    if x.len() != y.len() {
                        return Ok(false);
                    }
                    self.count_items(x.len())?;
                    for (hash, key) in x.hashed_keys() {
                        if !y.contains(self, hash, key)? {
                            return Ok(false);
                        }
                    }
                    true
                }
                _ => false,
            },
            _ => false,
        })
    }

    /// Whether the items of two containers of the same length are equal, one by one.
    fn all_equal(&self, a: &[Value], b: &[Value]) -> Result<bool, Cut> {
        for (&x, &y) in a.iter().zip(b) {
            if !self.key_eq(x, y)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
