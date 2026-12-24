//! Values of the engine that belong to one thread.
//!
//! The engine lives on the thread that first uses it, and what it hands out (a node's handle, a
//! picture) counts its references without atomics. Python objects can be reached from any thread,
//! and the collector frees them on whichever one triggers it, so such a value is wrapped here: it is
//! only read on the engine's thread, and one freed elsewhere waits until that thread takes it.

use std::any::Any;
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, ThreadId};

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;

/// A value left by a thread that could not drop it.
struct Orphan {
    /// Only held to be dropped.
    _value: Box<dyn Any>,
    owner: ThreadId,
}

// SAFETY: it is only dropped by the thread that made it, in `adopt`.
unsafe impl Send for Orphan {}

static ORPHANS: Mutex<Vec<Orphan>> = Mutex::new(Vec::new());
/// Whether there is any, asked at every call of the API without taking the lock.
static ANY: AtomicBool = AtomicBool::new(false);

/// Drops what other threads freed of this thread's values.
pub(crate) fn adopt() {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let here = thread::current().id();
    let mine: Vec<Orphan> = {
        let Ok(mut orphans) = ORPHANS.lock() else {
            return;
        };
        let (mine, others): (Vec<_>, Vec<_>) = orphans.drain(..).partition(|o| o.owner == here);
        ANY.store(!others.is_empty(), Ordering::Release);
        *orphans = others;
        mine
    };
    drop(mine);
}

/// The error of using something of the engine from another thread.
pub(crate) fn wrong_thread() -> PyErr {
    PyRuntimeError::new_err("te can only be used from the thread that used it first")
}

pub(crate) struct Pinned<T: 'static> {
    value: ManuallyDrop<T>,
    owner: ThreadId,
}

// SAFETY: the value is only reached through `get`, which checks the thread, and `drop` hands it
// back to its own thread.
unsafe impl<T> Send for Pinned<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Pinned<T> {}

impl<T> Pinned<T> {
    pub fn new(value: T) -> Self {
        Pinned {
            value: ManuallyDrop::new(value),
            owner: thread::current().id(),
        }
    }

    pub fn get(&self) -> PyResult<&T> {
        if crate::engine::forked_child() {
            Err(crate::engine::after_fork())
        } else if thread::current().id() == self.owner {
            Ok(&self.value)
        } else {
            Err(wrong_thread())
        }
    }
}

impl<T> Drop for Pinned<T> {
    fn drop(&mut self) {
        // SAFETY: taken once, here.
        let value = unsafe { ManuallyDrop::take(&mut self.value) };
        if crate::engine::forked_child() {
            // It is the parent's: a video would end the parent's decoders.
            std::mem::forget(value);
        } else if thread::current().id() == self.owner {
            drop(value);
        } else if let Ok(mut orphans) = ORPHANS.lock() {
            orphans.push(Orphan {
                _value: Box::new(value),
                owner: self.owner,
            });
            ANY.store(true, Ordering::Release);
        } else {
            std::mem::forget(value);
        }
    }
}
