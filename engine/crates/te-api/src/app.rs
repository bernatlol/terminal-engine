//! `te.App`, `te.run`, `te.quit` and `te.on_resize` (`docs/API.md` §1 and §2).

use std::collections::BTreeMap;

use crate::config::RunArgs;
use crate::engine::Shared;
use crate::host::Obj;
use crate::ledger::Entry;
use crate::node::NodeId;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.run", Group::Base),
    ("te.quit", Group::Base),
    ("te.App", Group::Base),
    ("App.root", Group::Base),
    ("App.run", Group::Base),
    ("App.quit", Group::Base),
    ("App.paused", Group::Base),
    ("te.on_resize", Group::Base),
];

/// Identifies an app made with `te.App`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AppId(u64);

pub(crate) struct App {
    pub root: NodeId,
    pub args: RunArgs,
    pub paused: bool,
}

/// The apps of a run.
#[derive(Default)]
pub(crate) struct State {
    pub apps: BTreeMap<AppId, App>,
    next: u64,
    /// The app whose window is open.
    pub running: Option<AppId>,
    /// `te.quit()` was called in it.
    pub quit: bool,
    pub on_resize: Option<Obj>,
}

impl State {
    pub(crate) fn paused(&self) -> bool {
        self.running
            .and_then(|id| self.apps.get(&id))
            .is_some_and(|app| app.paused)
    }
}

/// `te.App(...)`: an app with `root` as its root node, which the binding creates (with
/// [`crate::node::create`]) and keeps alive with the app object.
pub fn new_app(shared: &Shared, root: NodeId, args: RunArgs) -> AppId {
    shared.with(|e| {
        e.app.next += 1;
        let id = AppId(e.app.next);
        let app = App {
            root,
            args,
            paused: false,
        };
        e.app.apps.insert(id, app);
        id
    })
}

/// Forgets an app that a reload made again and does not need: the one that there was goes on.
pub fn forget(shared: &Shared, app: AppId) {
    let gone = shared.with(|e| {
        if e.app.running == Some(app) {
            return None;
        }
        e.app.apps.remove(&app)
    });
    drop(gone);
}

/// The root node of an app.
pub fn root(shared: &Shared, app: AppId) -> Option<NodeId> {
    shared.with(|e| e.app.apps.get(&app).map(|a| a.root))
}

/// `app.paused`: time, timers, tasks, tweens, physics and the nodes' updates stop; input and drawing
/// go on, and so does the `update` of `te.run`.
pub fn paused(shared: &Shared, app: AppId) -> bool {
    shared.with(|e| e.app.apps.get(&app).is_some_and(|a| a.paused))
}

/// `app.paused = ...`.
pub fn set_paused(shared: &Shared, app: AppId, paused: bool) {
    shared.with(|e| {
        if let Some(app) = e.app.apps.get_mut(&app) {
            app.paused = paused;
        }
    });
}

/// `app.quit()`: [`quit`], if the window that is open is this app's.
pub fn quit_app(shared: &Shared, app: AppId) {
    let running = shared.with(|e| e.app.running);
    if running == Some(app) {
        quit(shared);
    }
}

/// `te.quit()`: the window closes after the current callback. Without an open window it does
/// nothing.
pub fn quit(shared: &Shared) {
    shared.with(|e| {
        // Not from a module body that a reload runs again.
        if e.app.running.is_some() && !e.ledger.reloading() {
            e.app.quit = true;
        }
    });
}

/// Whether the running window was asked to close.
pub(crate) fn quitting(shared: &Shared) -> bool {
    shared.with(|e| e.app.quit)
}

/// Whether a window is open.
pub fn running(shared: &Shared) -> bool {
    shared.with(|e| e.app.running.is_some())
}

/// `te.on_resize(fn)`: called with `(cols, rows)` after the screen changes size. It replaces the one
/// before; `None` removes it.
pub fn on_resize(shared: &Shared, function: Option<Obj>) {
    if let Some(function) = &function {
        let copy = function.clone();
        crate::ledger::note(shared, || Entry::OnResize(copy));
    }
    if crate::ledger::reloading(shared) {
        drop(function);
        return;
    }
    set_on_resize(shared, function);
}

/// Sets what `on_resize` calls without recording it, as a reload does.
pub fn set_on_resize(shared: &Shared, function: Option<Obj>) {
    let old = shared.with(|e| std::mem::replace(&mut e.app.on_resize, function));
    drop(old);
}
