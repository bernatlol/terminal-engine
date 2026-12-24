//! Counting the steps of a script, to ask the host every so often whether to stop it.
//!
//! A step is a backward jump, a call or an item of a loop of native code; native code that works
//! over a whole container or string at once counts it in proportion. The count lives in the heap so
//! that what only borrows it, such as comparing the keys of a dictionary, can count too.

use std::cell::{Cell, RefCell};
use std::fmt;

use super::host::InterruptHook;

#[derive(Default)]
pub(crate) struct Meter {
    /// Steps left until the hook is asked. 0 while a stop waits to be raised.
    left: Cell<u32>,
    /// How many steps go between two questions.
    every: Cell<u32>,
    hook: RefCell<Option<InterruptHook>>,
    /// The code the host stopped the script with, until the error of it is raised.
    stopped: Cell<Option<u32>>,
}

impl fmt::Debug for Meter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Meter")
            .field("left", &self.left.get())
            .field("every", &self.every.get())
            .field("stopped", &self.stopped.get())
            .finish_non_exhaustive()
    }
}

impl Meter {
    pub fn set(&self, every: u32, hook: InterruptHook) {
        let every = every.max(1);
        self.every.set(every);
        self.left.set(every);
        *self.hook.borrow_mut() = Some(hook);
    }

    pub fn clear(&self) {
        *self.hook.borrow_mut() = None;
        self.stopped.set(None);
        self.left.set(u32::MAX);
    }

    pub fn has_hook(&self) -> bool {
        self.hook.borrow().is_some()
    }

    /// Makes the next step ask the hook.
    pub fn due(&self) {
        self.left.set(0);
    }

    /// Counts `steps`. True when the script is to stop: the code is then [`Meter::take`]'s.
    #[inline]
    pub fn count(&self, steps: usize) -> bool {
        let left = self.left.get();
        if steps < left as usize {
            self.left.set(left - steps as u32);
            false
        } else {
            self.ask()
        }
    }

    #[cold]
    fn ask(&self) -> bool {
        if self.stopped.get().is_some() {
            return true;
        }
        let Ok(mut hook) = self.hook.try_borrow_mut() else {
            return false;
        };
        let Some(hook) = hook.as_mut() else {
            self.left.set(u32::MAX);
            return false;
        };
        self.left.set(self.every.get());
        match hook() {
            Some(code) => {
                self.stopped.set(Some(code));
                self.left.set(0);
                true
            }
            None => false,
        }
    }

    /// The code to stop with, which is taken: the error that carries it goes on from here.
    pub fn take(&self) -> Option<u32> {
        let code = self.stopped.take();
        if code.is_some() {
            self.left.set(self.every.get());
        }
        code
    }
}
