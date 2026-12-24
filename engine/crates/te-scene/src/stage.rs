//! A running game in Rust: the tree, its physics, time, signals and the behaviour of its nodes.
//!
//! Each call of [`Stage::step`] does, unless the stage is paused: due timers and coroutines,
//! `fixed_update`, physics, `update`, the engine's own node behaviour (timers, animations,
//! cameras, particles); then the queued nodes are freed. Signals are delivered between these.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use te_3d::Renderer;
use te_gfx::Rgba;
use te_input::Input;
use te_term::Event;

use crate::draw::draw_2d;
use crate::game::Screen;
use crate::nodes3d::scene_of;
use crate::sched::{Due, Scheduler, SignalId, TaskId, TimerId, Wait};
use crate::signal::Signal;
use crate::space::Space;
use crate::tree::{NodeId, NodeKind, Tree, TreeEvent};

/// Most signals emitted one inside another: a chain of nodes answering each other ends here
/// instead of overflowing the stack.
const MOST_NESTED: u32 = 128;

/// Most handlers run for one emission and all those it causes: several handlers that emit again
/// multiply each other, and would hang the game.
const MOST_HANDLERS: u32 = 100_000;

/// What a node of a Rust game does: the virtual methods of a script node. Every method is
/// optional.
pub trait Behavior {
    /// The node entered the running tree for the first time.
    fn ready(&mut self, _stage: &mut Stage, _node: NodeId) {}

    /// Each logic step, before physics.
    fn fixed_update(&mut self, _stage: &mut Stage, _node: NodeId, _input: &Input, _dt: f64) {}

    /// Each logic step, after physics.
    fn update(&mut self, _stage: &mut Stage, _node: NodeId, _input: &Input, _dt: f64) {}

    /// An input event, like a key press. Return true to consume it, so that no other node gets
    /// it.
    fn input(&mut self, _stage: &mut Stage, _node: NodeId, _event: &Event) -> bool {
        false
    }

    /// Draws over the nodes.
    fn draw(&mut self, _stage: &Stage, _node: NodeId, _screen: &mut Screen) {}

    /// The node left the running tree. After [`Tree::free`], which frees at once, the node is
    /// already gone when this runs.
    fn exit(&mut self, _stage: &mut Stage, _node: NodeId) {}
}

/// Something a timer calls.
pub type Callback = Rc<RefCell<dyn FnMut(&mut Stage)>>;

/// A test that `until` asks each step.
pub type Test = Rc<RefCell<dyn FnMut(&mut Stage) -> bool>>;

/// What the scheduler holds for a timer or an `until`.
#[derive(Clone)]
enum Callee {
    Call(Callback),
    Test(Test),
}

/// What a signal calls: with the node that emitted and the other node involved.
type Handler = Rc<RefCell<dyn FnMut(&mut Stage, NodeId, Option<NodeId>)>>;

/// A connected handler. Keep it to disconnect.
#[derive(Clone)]
pub struct Connection {
    node: NodeId,
    signal: &'static str,
    handler: Handler,
}

#[derive(Clone)]
struct Slot(Handler);

impl PartialEq for Slot {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// What a coroutine says when it stops for a while.
pub enum Step {
    /// Call me again after this.
    Wait(Wait<Test>),
    /// Finished.
    Done,
}

impl Step {
    /// Waits some seconds.
    pub fn seconds(seconds: f64) -> Self {
        Step::Wait(Wait::Seconds(seconds))
    }

    /// Waits for the next frame.
    pub fn next_frame() -> Self {
        Step::Wait(Wait::NextFrame)
    }

    /// Waits until a test says yes.
    pub fn until(test: impl FnMut(&mut Stage) -> bool + 'static) -> Self {
        Step::Wait(Wait::Until(Rc::new(RefCell::new(test))))
    }
}

/// A coroutine: called again each time what it waited for has happened. When it waited for a
/// signal, it gets the other node the signal carried.
pub type Coroutine = Box<dyn FnMut(&mut Stage, Option<NodeId>) -> Step>;

/// The running game.
pub struct Stage {
    /// The nodes.
    pub tree: Tree,
    /// Their collisions.
    pub space: Space,
    /// Stops all game logic and time.
    pub paused: bool,
    /// What the screen is cleared to when there is no 3D camera.
    pub background: Rgba,
    /// Seconds of game time.
    pub time: f64,
    sched: Scheduler<Callee, Coroutine, Option<NodeId>>,
    behaviors: HashMap<NodeId, Box<dyn Behavior>>,
    signals: BTreeMap<(NodeId, &'static str), Signal<Slot>>,
    waits: BTreeMap<(NodeId, &'static str), SignalId>,
    /// Emissions inside one another now, and handlers run by the outermost of them.
    nested: u32,
    handled: u32,
    renderer: Renderer,
}

impl Default for Stage {
    fn default() -> Self {
        Self::new(60)
    }
}

impl Stage {
    /// An empty stage with `hz` logic steps per second.
    pub fn new(hz: u32) -> Self {
        Self {
            tree: Tree::new(),
            space: Space::default(),
            paused: false,
            background: Rgba::BLACK,
            time: 0.0,
            sched: Scheduler::new(hz),
            behaviors: HashMap::new(),
            signals: BTreeMap::new(),
            waits: BTreeMap::new(),
            nested: 0,
            handled: 0,
            renderer: Renderer::new(),
        }
    }

    /// Adds a node under `parent`.
    pub fn add(&mut self, parent: NodeId, name: &str, kind: impl NodeKind) -> NodeId {
        self.tree.spawn(parent, name, kind)
    }

    /// Adds a node under the root.
    pub fn add_root(&mut self, name: &str, kind: impl NodeKind) -> NodeId {
        self.tree.spawn(self.tree.root(), name, kind)
    }

    /// Gives a node its behaviour. Its `ready` runs at the next step if it has not been in the
    /// running tree yet.
    pub fn attach(&mut self, node: NodeId, behavior: impl Behavior + 'static) {
        if self.tree.contains(node) {
            self.behaviors.insert(node, Box::new(behavior));
        }
    }

    /// Calls `call` once after `seconds` of game time.
    pub fn after(&mut self, seconds: f64, call: impl FnMut(&mut Stage) + 'static) -> TimerId {
        let callee = Callee::Call(Rc::new(RefCell::new(call)));
        self.sched.after(seconds, callee)
    }

    /// Calls `call` every `seconds`. `None` if `seconds` is not above zero.
    pub fn every(
        &mut self,
        seconds: f64,
        call: impl FnMut(&mut Stage) + 'static,
    ) -> Option<TimerId> {
        let callee = Callee::Call(Rc::new(RefCell::new(call)));
        self.sched.every(seconds, callee)
    }

    /// Stops a timer.
    pub fn cancel_timer(&mut self, timer: TimerId) {
        self.sched.cancel(timer);
    }

    /// Starts a coroutine; it first runs in the next step.
    pub fn spawn(
        &mut self,
        coroutine: impl FnMut(&mut Stage, Option<NodeId>) -> Step + 'static,
    ) -> TaskId {
        self.sched.spawn(Box::new(coroutine))
    }

    /// Ends a coroutine.
    pub fn cancel(&mut self, task: TaskId) {
        self.sched.cancel_task(task);
    }

    /// Whether a coroutine has not ended yet.
    pub fn is_running(&self, task: TaskId) -> bool {
        self.sched.is_alive(task)
    }

    /// Calls `handler` each time `node` emits `signal`.
    pub fn connect(
        &mut self,
        node: NodeId,
        signal: &'static str,
        handler: impl FnMut(&mut Stage, NodeId, Option<NodeId>) + 'static,
    ) -> Connection {
        let handler: Handler = Rc::new(RefCell::new(handler));
        let slot = Slot(handler.clone());
        self.signals
            .entry((node, signal))
            .or_default()
            .connect(slot);
        Connection {
            node,
            signal,
            handler,
        }
    }

    /// Takes a connection away.
    pub fn disconnect(&mut self, connection: &Connection) -> bool {
        let slot = Slot(connection.handler.clone());
        self.signals
            .get_mut(&(connection.node, connection.signal))
            .is_some_and(|signal| signal.disconnect(&slot))
    }

    /// What a coroutine yields to wait for the next `signal` of `node`. If the node is freed
    /// before it emits, the coroutine ends.
    pub fn wait_for(&mut self, node: NodeId, signal: &'static str) -> Step {
        let sched = &mut self.sched;
        let id = *self
            .waits
            .entry((node, signal))
            .or_insert_with(|| sched.new_signal());
        Step::Wait(Wait::Signal(id))
    }

    /// Emits a signal of a node: coroutines waiting for it go on in the next step, and the
    /// connected handlers run now, in the order they were connected. A handler that is already
    /// running is not entered again, and a runaway cascade of emissions is cut off with an error
    /// in the log. A node that has been freed calls no handler, and a handler that frees it stops
    /// the ones after it.
    pub fn emit(&mut self, node: NodeId, signal: &'static str, other: Option<NodeId>) {
        // Waiting coroutines first: a handler that emits again must not replace what they get.
        if let Some(&id) = self.waits.get(&(node, signal)) {
            self.sched.emit(id, other);
        }
        let slots = self
            .signals
            .get(&(node, signal))
            .map(Signal::slots)
            .unwrap_or_default();
        if self.nested == 0 {
            self.handled = 0;
        }
        if self.nested >= MOST_NESTED {
            if !slots.is_empty() {
                tracing::error!("signal `{signal}` not delivered: {MOST_NESTED} emissions deep");
            }
            return;
        }
        self.nested += 1;
        for Slot(handler) in slots {
            if !self.tree.contains(node) || self.handled >= MOST_HANDLERS {
                break;
            }
            if let Ok(mut handler) = handler.try_borrow_mut() {
                self.handled += 1;
                if self.handled == MOST_HANDLERS {
                    tracing::error!(
                        "signal `{signal}`: cut off after {MOST_HANDLERS} handlers in one emission"
                    );
                }
                handler(self, node, other);
            }
        }
        self.nested -= 1;
    }

    fn deliver(&mut self) {
        // Handlers may cause more signals; a limit stops two that keep answering each other.
        for _ in 0..16 {
            let emitted = self.tree.take_emitted();
            if emitted.is_empty() {
                return;
            }
            for e in emitted {
                self.emit(e.node, e.signal, e.other);
            }
        }
    }

    /// Runs a method of the behaviour of a node, if it has one.
    fn call(&mut self, node: NodeId, method: impl FnOnce(&mut dyn Behavior, &mut Stage)) {
        let Some(mut behavior) = self.behaviors.remove(&node) else {
            return;
        };
        method(behavior.as_mut(), self);
        // Kept even if the method freed its own node: its `exit` is still to come. Unless the
        // method attached another one.
        self.behaviors.entry(node).or_insert(behavior);
    }

    /// Like [`Stage::call`], for the methods of a running node: what ran before in this frame
    /// may have freed it, taken it out of the tree or paused it.
    fn call_running(&mut self, node: NodeId, method: impl FnOnce(&mut dyn Behavior, &mut Stage)) {
        if self.tree.is_inside_tree(node) && !self.tree.is_paused(node) {
            self.call(node, method);
        }
    }

    fn dispatch_events(&mut self) {
        for _ in 0..16 {
            let events = self.tree.take_pending_events();
            if events.is_empty() {
                return;
            }
            for event in events {
                match event {
                    // Freed before it was ever ready: it has nothing to begin or to end.
                    TreeEvent::Ready(id) if !self.tree.contains(id) => {
                        self.behaviors.remove(&id);
                    }
                    // An earlier `ready` may have taken it out: then it gets neither.
                    TreeEvent::Ready(id) if !self.tree.start_ready(id) => {}
                    TreeEvent::Ready(id) => self.call(id, |b, stage| b.ready(stage, id)),
                    TreeEvent::Exit(id) => self.call(id, |b, stage| b.exit(stage, id)),
                }
            }
        }
    }

    /// Drops what is left of the nodes that were freed. Only after their `exit` has run.
    fn forget_freed(&mut self) {
        let tree = &self.tree;
        self.behaviors.retain(|&node, _| tree.contains(node));
        self.signals.retain(|(node, _), _| tree.contains(*node));
        let mut gone = Vec::new();
        self.waits.retain(|(node, _), &mut id| {
            let keep = tree.contains(*node);
            if !keep {
                gone.push(id);
            }
            keep
        });
        if !gone.is_empty() {
            // Nothing can wake them any more.
            drop(self.sched.cancel_waiting(&gone));
        }
    }

    fn resume(&mut self, task: TaskId, value: Option<NodeId>) {
        let Some(mut coroutine) = self.sched.take(task) else {
            return;
        };
        match coroutine(self, value) {
            Step::Done => {
                self.sched.cancel_task(task);
            }
            Step::Wait(wait) => {
                let wait = match wait {
                    Wait::Seconds(s) => Wait::Seconds(s),
                    Wait::NextFrame => Wait::NextFrame,
                    Wait::Until(test) => Wait::Until(Callee::Test(test)),
                    Wait::Signal(signal) => Wait::Signal(signal),
                };
                // Dropped here if it was cancelled while it ran.
                drop(self.sched.suspend(task, coroutine, wait));
            }
        }
    }

    fn run_due(&mut self) {
        for due in self.sched.due() {
            match due {
                Due::Call(timer, Callee::Call(callback)) => {
                    if self.sched.claim(timer)
                        && let Ok(mut callback) = callback.try_borrow_mut()
                    {
                        callback(self);
                    }
                }
                Due::Resume(task, value) => self.resume(task, value.flatten()),
                Due::Test(task, Callee::Test(test)) => {
                    if test.try_borrow_mut().is_ok_and(|mut t| t(self)) {
                        self.resume(task, None);
                    }
                }
                // Timers are only made with calls, and `until` only with tests.
                Due::Call(_, Callee::Test(_)) | Due::Test(_, Callee::Call(_)) => {}
            }
        }
    }

    /// The nodes that run now and have a behaviour, in tree order.
    fn behaving(&self) -> Vec<NodeId> {
        let mut active = self.tree.active();
        active.retain(|id| self.behaviors.contains_key(id));
        active
    }

    /// Gives an input event to the behaviours, the last node of the tree first (what is drawn on
    /// top hears first), until one consumes it. Returns whether one did. Paused nodes, and all of
    /// them while the stage is paused, do not hear.
    pub fn event(&mut self, event: &Event) -> bool {
        self.dispatch_events();
        if self.paused {
            return false;
        }
        for id in self.behaving().into_iter().rev() {
            let mut consumed = false;
            self.call_running(id, |b, stage| consumed = b.input(stage, id, event));
            if consumed {
                return true;
            }
        }
        false
    }

    /// One logic step of `dt` seconds.
    pub fn step(&mut self, input: &Input, dt: f64) {
        self.dispatch_events();
        if !self.paused {
            self.time += dt;
            self.run_due();
            self.dispatch_events();
            self.deliver();
            // What a handler spawned gets `ready` before any method of a frame.
            self.dispatch_events();
            for id in self.behaving() {
                self.call_running(id, |b, stage| b.fixed_update(stage, id, input, dt));
            }
            self.dispatch_events();
            self.space.step(&mut self.tree, dt);
            self.deliver();
            self.dispatch_events();
            for id in self.behaving() {
                self.call_running(id, |b, stage| b.update(stage, id, input, dt));
            }
            self.dispatch_events();
            for id in self.tree.active() {
                if self.tree.is_inside_tree(id) {
                    self.tree.step_node(id, dt);
                }
            }
            self.deliver();
        }
        self.free_queued();
        self.dispatch_events();
        self.forget_freed();
    }

    fn free_queued(&mut self) {
        let queued = self.tree.detach_queued();
        if queued.is_empty() {
            return;
        }
        // `exit` runs while the nodes still exist.
        self.dispatch_events();
        for id in queued {
            self.tree.free(id);
        }
    }

    /// Draws the 3D world if there is a camera, then the 2D nodes, then what behaviours draw.
    pub fn draw(&mut self, screen: &mut Screen) {
        match scene_of(&self.tree) {
            Some(scene) => {
                let aspect = screen.pixel_aspect();
                self.renderer.render(&scene, &mut screen.canvas, aspect);
            }
            None => screen.canvas.clear(self.background),
        }
        draw_2d(&self.tree, screen);
        screen.canvas.set_clip(None);
        let mut behaviors = std::mem::take(&mut self.behaviors);
        for id in self.tree.subtree(self.tree.root()) {
            // `is_visible` walks up to the root: only for the nodes that have a behaviour.
            if let Some(behavior) = behaviors.get_mut(&id)
                && self.tree.is_visible(id)
            {
                behavior.draw(self, id, screen);
            }
        }
        self.behaviors = behaviors;
        self.sched.new_frame();
    }
}
