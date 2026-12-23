//! Running code whose panics are caught, such as the decoders of files that come from anywhere.
//!
//! A terminal backend restores the terminal when something panics, because the program is about to
//! end. A panic caught by [`contain`] ends nothing, so the hook leaves the screen alone and only logs
//! it: [`is_contained`] is how the hook knows.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Whether a panic raised now, on this thread, would be caught by [`contain`].
pub fn is_contained() -> bool {
    DEPTH.get() > 0
}

/// Runs `f` and gives `None` if it panics.
///
/// Whatever `f` was changing may be left half changed: the caller must throw it away.
pub fn contain<T>(f: impl FnOnce() -> T) -> Option<T> {
    DEPTH.set(DEPTH.get() + 1);
    let result = catch_unwind(AssertUnwindSafe(f));
    DEPTH.set(DEPTH.get() - 1);
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_caught_and_the_mark_is_cleared() {
        assert!(!is_contained());
        assert_eq!(contain(is_contained), Some(true));
        assert_eq!(contain(|| -> u8 { panic!("expected by the test") }), None);
        assert!(!is_contained());
        let nested = contain(|| {
            let _ = contain(|| ());
            is_contained()
        });
        assert_eq!(nested, Some(true));
    }
}
