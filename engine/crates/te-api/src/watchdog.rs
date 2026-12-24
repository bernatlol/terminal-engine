//! Deadlines for script code: a binding opens a [`Watchdog::scope`] around each call into a script and
//! asks [`Watchdog::expired`] from its interrupt hook.
//!
//! It lives outside the engine, so the hook can ask it at any moment.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::engine::Shared;

#[derive(Debug, Default)]
struct State {
    budget: Cell<Option<Duration>>,
    deadline: Cell<Option<Instant>>,
}

/// The deadline of the running script code. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct Watchdog(Rc<State>);

/// A scope with its own deadline; dropping it brings the outer one back.
#[must_use]
pub struct Scope {
    state: Rc<State>,
    outer: Option<Instant>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.state.deadline.set(self.outer);
    }
}

/// Time that does not count for the outer deadline, such as a window loop or a question to the user.
#[must_use]
pub struct Pause {
    state: Rc<State>,
    /// What the outer code had left.
    left: Option<Duration>,
}

impl Drop for Pause {
    fn drop(&mut self) {
        // A deadline too far to be told is none.
        self.state
            .deadline
            .set(self.left.and_then(|left| Instant::now().checked_add(left)));
    }
}

impl Watchdog {
    /// Sets how long one call may take; `None` turns it off.
    pub fn set_budget(&self, budget: Option<Duration>) {
        self.0.budget.set(budget);
    }

    /// Gives the code that runs while the scope lives `factor` times the budget.
    pub fn scope(&self, factor: u32) -> Scope {
        let outer = self.0.deadline.get();
        let deadline = self
            .0
            .budget
            .get()
            .and_then(|budget| Instant::now().checked_add(budget.saturating_mul(factor)));
        self.0.deadline.set(deadline);
        Scope {
            state: self.0.clone(),
            outer,
        }
    }

    /// Stops the clock until the value is dropped.
    pub fn pause(&self) -> Pause {
        let left = self
            .0
            .deadline
            .get()
            .map(|d| d.saturating_duration_since(Instant::now()));
        self.0.deadline.set(None);
        Pause {
            state: self.0.clone(),
            left,
        }
    }

    /// Whether the running code has gone past its deadline.
    pub fn expired(&self) -> bool {
        self.0.deadline.get().is_some_and(|d| Instant::now() >= d)
    }
}

/// The watchdog of an engine.
pub fn watchdog(shared: &Shared) -> Watchdog {
    shared.with(|e| e.session.watchdog.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_nest_and_pauses_do_not_count() {
        let dog = Watchdog::default();
        assert!(!dog.expired());
        {
            let _off = dog.scope(1);
            assert!(!dog.expired(), "no budget, no deadline");
        }
        dog.set_budget(Some(Duration::from_millis(40)));
        let outer = dog.scope(1);
        {
            let _inner = dog.scope(0);
            assert!(dog.expired());
        }
        assert!(!dog.expired());
        {
            let _pause = dog.pause();
            std::thread::sleep(Duration::from_millis(60));
            assert!(!dog.expired());
        }
        // The time paused is given back.
        assert!(!dog.expired());
        std::thread::sleep(Duration::from_millis(60));
        assert!(dog.expired());
        drop(outer);
        assert!(!dog.expired());
    }
}
