//! Values on both sides of the boundary.

use crate::abi::{self, RawData, RawList, RawSpan, RawValue};

/// Most lists inside one another, the outer one included.
pub const MAX_DEPTH: usize = 32;
/// Most items of all the lists of one value, a byte of `bytes` counting as one: a script gets them
/// as a list of ints.
pub const MAX_ITEMS: usize = 1_000_000;
/// Most bytes of all the strings and bytes of one value.
pub const MAX_SIZE: usize = 64 << 20;

/// A value that a plugin takes or gives.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
}

/// What the raw arguments of a call point at, kept while the call goes on. A boxed slice does not
/// move when the list that holds it grows.
#[derive(Default)]
pub struct Arguments {
    texts: Vec<Box<[u8]>>,
    lists: Vec<Box<[RawValue]>>,
}

impl Arguments {
    pub fn raw(&mut self, value: &Value) -> RawValue {
        let (kind, data) = match value {
            Value::None => (abi::NONE, RawData { integer: 0 }),
            Value::Bool(b) => (
                abi::BOOL,
                RawData {
                    boolean: i32::from(*b),
                },
            ),
            Value::Int(i) => (abi::INT, RawData { integer: *i }),
            Value::Float(f) => (abi::FLOAT, RawData { number: *f }),
            Value::Str(text) => (abi::STR, self.span(text.as_bytes())),
            Value::Bytes(bytes) => (abi::BYTES, self.span(bytes)),
            Value::List(items) => {
                let items: Box<[RawValue]> = items.iter().map(|item| self.raw(item)).collect();
                let list = RawList {
                    items: items.as_ptr(),
                    len: items.len(),
                };
                self.lists.push(items);
                (abi::LIST, RawData { list })
            }
        };
        RawValue { kind, data }
    }

    /// The bytes, with a 0 after them.
    fn span(&mut self, bytes: &[u8]) -> RawData {
        let mut text = Vec::with_capacity(bytes.len() + 1);
        text.extend_from_slice(bytes);
        text.push(0);
        let text = text.into_boxed_slice();
        let span = RawSpan {
            data: text.as_ptr(),
            len: bytes.len(),
        };
        self.texts.push(text);
        RawData { span }
    }
}

/// How much more a result may hold.
struct Left {
    items: usize,
    size: usize,
}

/// Copies a value that a plugin made, and says what is wrong with one that breaks the rules.
///
/// # Safety
///
/// What the pointers of the value point at is there, as long as its lengths say.
pub unsafe fn read(value: &RawValue) -> Result<Value, String> {
    let mut left = Left {
        items: MAX_ITEMS,
        size: MAX_SIZE,
    };
    // SAFETY: the caller's.
    unsafe { read_at(value, 0, &mut left) }
}

/// # Safety
///
/// As [`read`].
unsafe fn read_at(value: &RawValue, depth: usize, left: &mut Left) -> Result<Value, String> {
    // SAFETY (the reads of the union): `kind` says which member was written, and every member is
    // plain data, so a wrong one is a wrong number and not undefined behaviour.
    Ok(match value.kind {
        abi::NONE => Value::None,
        abi::BOOL => Value::Bool(unsafe { value.data.boolean } != 0),
        abi::INT => Value::Int(unsafe { value.data.integer }),
        abi::FLOAT => Value::Float(unsafe { value.data.number }),
        abi::STR | abi::BYTES => {
            let RawSpan { data, len } = unsafe { value.data.span };
            if len > left.size {
                return Err("more than 64 MB of text and bytes".to_string());
            }
            left.size -= len;
            if value.kind == abi::BYTES {
                if len > left.items {
                    return Err("more than a million items".to_string());
                }
                left.items -= len;
            }
            let bytes = if len == 0 {
                Vec::new()
            } else if data.is_null() {
                return Err("a string or bytes with a length and no data".to_string());
            } else {
                // SAFETY: the caller's.
                unsafe { std::slice::from_raw_parts(data, len) }.to_vec()
            };
            if value.kind == abi::BYTES {
                Value::Bytes(bytes)
            } else {
                Value::Str(
                    String::from_utf8(bytes)
                        .map_err(|_| "a string that is not UTF-8".to_string())?,
                )
            }
        }
        abi::LIST => {
            let RawList { items, len } = unsafe { value.data.list };
            if depth >= MAX_DEPTH {
                return Err("lists more than 32 deep".to_string());
            }
            if len > left.items {
                return Err("more than a million items".to_string());
            }
            left.items -= len;
            if len == 0 {
                return Ok(Value::List(Vec::new()));
            }
            if items.is_null() || !items.is_aligned() {
                return Err("a list with a length and no items".to_string());
            }
            let mut list = Vec::with_capacity(len);
            for at in 0..len {
                // SAFETY: the caller's.
                let item = unsafe { &*items.add(at) };
                // SAFETY: the caller's.
                list.push(unsafe { read_at(item, depth + 1, left) }?);
            }
            Value::List(list)
        }
        other => return Err(format!("a value of unknown type {other}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(value: &Value) -> Result<Value, String> {
        let mut arguments = Arguments::default();
        let raw = arguments.raw(value);
        // SAFETY: the pointers are into `arguments`, which is alive.
        unsafe { read(&raw) }
    }

    #[test]
    fn every_value_comes_back_as_it_went() {
        let value = Value::List(vec![
            Value::None,
            Value::Bool(true),
            Value::Int(i64::MIN),
            Value::Float(-0.5),
            Value::Str("añ\0o".to_string()),
            Value::Bytes(vec![0, 255]),
            Value::List(vec![]),
            Value::Str(String::new()),
            Value::List((0..100).map(Value::Int).collect()),
        ]);
        assert_eq!(round(&value), Ok(value));
    }

    #[test]
    fn a_wrong_value_is_an_error() {
        let read = |kind, data| {
            // SAFETY: nothing that is pointed at is read, or it is what the test made.
            unsafe { read(&RawValue { kind, data }) }
        };
        assert!(read(7, RawData { integer: 0 }).is_err());
        let span = |data: *const u8, len| RawData {
            span: RawSpan { data, len },
        };
        let null = std::ptr::null();
        assert!(read(abi::STR, span(null, 1)).is_err());
        assert!(read(abi::BYTES, span(null, usize::MAX)).is_err());
        assert_eq!(read(abi::STR, span(null, 0)), Ok(Value::Str(String::new())));
        let text = [0xffu8];
        assert!(read(abi::STR, span(text.as_ptr(), 1)).is_err());
        let list = |items: *const RawValue, len| RawData {
            list: RawList { items, len },
        };
        assert!(read(abi::LIST, list(std::ptr::null(), 1)).is_err());
        assert!(read(abi::LIST, list(std::ptr::null(), usize::MAX)).is_err());
    }

    #[test]
    fn a_list_that_holds_itself_ends() {
        let mut item = RawValue {
            kind: abi::LIST,
            data: RawData { integer: 0 },
        };
        let pointer: *mut RawValue = &mut item;
        // SAFETY: a write of the list member of a value that the test owns.
        unsafe {
            (*pointer).data.list = RawList {
                items: pointer,
                len: 1,
            };
        }
        // SAFETY: the list points at the value itself, which is there.
        let read = unsafe { read(&item) };
        assert_eq!(read, Err("lists more than 32 deep".to_string()));
    }
}
