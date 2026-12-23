//! Signals: a list of things to call when something happens.

/// The connections of one signal, in the order they were made.
#[derive(Debug, Clone)]
pub struct Signal<C> {
    slots: Vec<C>,
}

impl<C> Default for Signal<C> {
    fn default() -> Self {
        Self { slots: Vec::new() }
    }
}

impl<C: Clone + PartialEq> Signal<C> {
    /// A signal with nothing connected.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a connection; false if it was already there (it stays once).
    pub fn connect(&mut self, slot: C) -> bool {
        let new = !self.slots.contains(&slot);
        if new {
            self.slots.push(slot);
        }
        new
    }

    /// Takes a connection away; false if there was none.
    pub fn disconnect(&mut self, slot: &C) -> bool {
        let before = self.slots.len();
        self.slots.retain(|s| s != slot);
        self.slots.len() != before
    }

    /// Number of connections.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether nothing is connected.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// What to call for one emission: a copy, so that the calls may connect and disconnect
    /// without changing who is called this time.
    pub fn slots(&self) -> Vec<C> {
        self.slots.clone()
    }
}
