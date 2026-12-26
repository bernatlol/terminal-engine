//! The structures of `include/tern_plugin.h`, and what crosses the boundary.

use std::ffi::{c_char, c_void};

pub const NONE: u32 = 0;
pub const BOOL: u32 = 1;
pub const INT: u32 = 2;
pub const FLOAT: u32 = 3;
pub const STR: u32 = 4;
pub const BYTES: u32 = 5;
pub const LIST: u32 = 6;

/// Most memory that `alloc` gives in one call of a function.
const MAX_ALLOCATED: usize = 256 << 20;

/// `tern_value`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawValue {
    pub kind: u32,
    pub data: RawData,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union RawData {
    pub boolean: i32,
    pub integer: i64,
    pub number: f64,
    /// `str` and `bytes`.
    pub span: RawSpan,
    pub list: RawList,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawSpan {
    pub data: *const u8,
    pub len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawList {
    pub items: *const RawValue,
    pub len: usize,
}

/// `tern_call`.
#[repr(C)]
pub struct RawCall {
    alloc: unsafe extern "C" fn(*mut RawCall, usize) -> *mut c_void,
}

/// `tern_function`. It is declared as one that may unwind so that one that does is caught at the
/// boundary of [`call_function`] instead of being undefined.
pub type PluginFn =
    unsafe extern "C-unwind" fn(*mut RawCall, *const RawValue, usize, *mut RawValue) -> i32;

/// `tern_plugin_init`.
pub type InitFn = unsafe extern "C-unwind" fn(u32) -> *const c_void;

/// `tern_function_def`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawFunction {
    pub name: *const c_char,
    pub function: Option<PluginFn>,
}

/// `tern_plugin`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawPlugin {
    pub abi: u32,
    pub count: u32,
    pub functions: *const RawFunction,
}

/// Calls a function of a plugin. An unwind out of it, which the interface forbids, ends the
/// program here: Rust does not let one cross a function declared `extern "C"`.
///
/// # Safety
///
/// `function` is a function of the interface, and the pointers are what it says.
pub unsafe extern "C" fn call_function(
    function: PluginFn,
    call: *mut RawCall,
    args: *const RawValue,
    count: usize,
    result: *mut RawValue,
) -> i32 {
    // SAFETY: the caller's.
    unsafe { function(call, args, count, result) }
}

/// As [`call_function`], for `tern_plugin_init`.
///
/// # Safety
///
/// `init` is that function of a plugin.
pub unsafe extern "C" fn call_init(init: InitFn, abi: u32) -> *const c_void {
    // SAFETY: the caller's.
    unsafe { init(abi) }
}

/// A call and the memory it has given out.
#[repr(C)]
pub struct Call {
    /// First, so that a pointer to it is a pointer to the whole.
    raw: RawCall,
    /// In words of 8 bytes, which aligns them for any value of the interface. A block does not
    /// move when the list of them grows.
    blocks: Vec<Vec<u64>>,
    allocated: usize,
}

impl Default for Call {
    fn default() -> Self {
        Call {
            raw: RawCall { alloc },
            blocks: Vec::new(),
            allocated: 0,
        }
    }
}

impl Call {
    pub fn as_raw(&mut self) -> *mut RawCall {
        std::ptr::from_mut(self).cast()
    }
}

/// `tern_call.alloc`. It does not panic: it gives null.
unsafe extern "C" fn alloc(call: *mut RawCall, size: usize) -> *mut c_void {
    if call.is_null() || size > MAX_ALLOCATED {
        return std::ptr::null_mut();
    }
    // SAFETY: the pointer is the one that `as_raw` gave for this call, which is still going on.
    let call = unsafe { &mut *call.cast::<Call>() };
    let words = size.div_ceil(8).max(1);
    // An empty block is counted too, so that asking for nothing over and over ends.
    let Some(allocated) = call
        .allocated
        .checked_add(words * 8)
        .filter(|&total| total <= MAX_ALLOCATED)
    else {
        return std::ptr::null_mut();
    };
    let mut block: Vec<u64> = Vec::new();
    if block.try_reserve_exact(words).is_err() || call.blocks.try_reserve(1).is_err() {
        return std::ptr::null_mut();
    }
    block.resize(words, 0);
    call.allocated = allocated;
    call.blocks.push(block);
    call.blocks
        .last_mut()
        .map_or(std::ptr::null_mut(), |block| block.as_mut_ptr().cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_laid_out_as_the_header_says() {
        assert_eq!(std::mem::offset_of!(RawValue, data), 8);
        assert_eq!(size_of::<RawValue>(), 8 + 2 * size_of::<usize>().max(4));
    }

    #[test]
    fn memory_of_a_call_is_aligned_and_has_an_end() {
        let mut call = Call::default();
        let raw = call.as_raw();
        // SAFETY: `raw` is the call.
        let take = |size| unsafe { alloc(raw, size) };
        for size in [0, 1, 7, 8, 9, 4096] {
            let block = take(size);
            assert!(
                !block.is_null() && (block as usize).is_multiple_of(8),
                "{size}"
            );
        }
        assert!(take(usize::MAX).is_null());
        assert!(take(MAX_ALLOCATED + 1).is_null());
        assert!(take(MAX_ALLOCATED).is_null(), "what was given counts");
    }
}
