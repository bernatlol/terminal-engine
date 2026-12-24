//! What the body of a module did while it ran: the nodes it made and what it registered. A hot
//! reload compares two runs of a module by it.
//!
//! While a body runs *again* ([`begin`] with `reloading`) nothing that it registers is installed:
//! timers, tasks, bindings and `on_resize` are only recorded, and what it would write outside the
//! engine is thrown away. Whoever runs the body decides afterwards what to install.

use crate::engine::Shared;
use crate::host::Obj;
use crate::node::NodeId;
use crate::time::{TaskId, TimerId};

/// Something a module body did.
#[derive(Debug, Clone)]
pub enum Entry {
    /// A node was made.
    Node(NodeId),
    /// `te.bind`.
    Binding {
        /// The action.
        action: String,
        /// Its keys.
        keys: Vec<String>,
    },
    /// `te.after` or `te.every`.
    Timer {
        /// The timer, which may only be reserved.
        id: TimerId,
        /// What it calls.
        callee: Obj,
        /// Its time.
        seconds: f64,
        /// Whether it is `every`.
        repeats: bool,
    },
    /// `te.spawn`.
    Task {
        /// The task, which may only be reserved.
        id: TaskId,
        /// The coroutine.
        coroutine: Obj,
    },
    /// `te.on_resize`.
    OnResize(Obj),
}

/// The entries of one run of a module body.
#[derive(Debug, Default)]
pub struct Ledger {
    /// In the order they happened.
    pub entries: Vec<Entry>,
}

/// The recording in progress.
#[derive(Default)]
pub(crate) struct State {
    recording: Option<Ledger>,
    /// A body is being run again by a reload: what it writes outside the engine is thrown away.
    reloading: bool,
}

impl State {
    /// Whether files, saves and the clipboard are not to be written now.
    pub(crate) fn discards_writes(&self) -> bool {
        self.reloading
    }

    pub(crate) fn reloading(&self) -> bool {
        self.reloading
    }
}

/// Starts recording; `reloading` also throws writes away until [`end`].
pub fn begin(shared: &Shared, reloading: bool) {
    let old = shared.with(|e| {
        e.ledger.reloading = reloading;
        e.ledger.recording.replace(Ledger::default())
    });
    drop(old);
}

/// Stops recording and gives what was recorded.
pub fn end(shared: &Shared) -> Ledger {
    shared.with(|e| {
        e.ledger.reloading = false;
        e.ledger.recording.take().unwrap_or_default()
    })
}

/// Whether a module body is being run again by a reload: then nothing is installed.
pub fn reloading(shared: &Shared) -> bool {
    shared.with(|e| e.ledger.reloading)
}

/// Adds an entry, if something is recording.
pub fn note(shared: &Shared, entry: impl FnOnce() -> Entry) {
    if shared.with(|e| e.ledger.recording.is_none()) {
        return;
    }
    let entry = entry();
    shared.with(|e| {
        if let Some(ledger) = &mut e.ledger.recording {
            ledger.entries.push(entry);
        }
    });
}
