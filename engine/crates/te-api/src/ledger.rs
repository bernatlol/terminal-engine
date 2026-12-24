//! What the body of a module did while it ran: the nodes it made, what it registered. A hot reload
//! compares two runs of a module by it.
//!
//! Only the signatures and the recording of a few entries exist: reload is not built yet.

use crate::engine::Shared;
use crate::host::Obj;
use crate::node::NodeId;
use crate::time::{TaskId, TimerId};

/// Something a module body did.
#[derive(Debug, Clone)]
pub enum Entry {
    /// A node was made.
    Node(NodeId),
    /// A property of a node was written, as [`crate::ScriptHost::value_key`] of the value.
    Written {
        /// The node.
        node: NodeId,
        /// The property.
        property: &'static str,
        /// What stands for the value.
        key: u64,
    },
    /// `te.bind` of an action.
    Binding(String),
    /// `te.after` or `te.every`.
    Timer(TimerId, Obj),
    /// `te.spawn`.
    Task(TaskId),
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
