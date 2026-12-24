//! Nodes (`docs/API.md` §8) over `te_scene`'s tree: their script objects, lifetime and virtual
//! methods.
//!
//! - Every node a script makes has one script object. The engine holds it weakly; the object holds a
//!   [`NodeHandle`] in its payload, and the node is freed when every handle is gone ([`collect`]).
//! - [`add`] makes parent and child keep each other alive, so a connected tree lives or dies whole: a
//!   detached one stays while the script holds any node of it, and all of a running one stays because
//!   the root does.
//! - The tree only queues `ready` and `exit`; [`flush`] calls them.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use glam::{DVec2, DVec3};
use te_scene::{NodeKind, Place, Tree, TreeError, TreeEvent};

pub use te_scene::NodeId;

use crate::engine::{Drops, Shared};
use crate::error::{ApiError, ApiResult, Result};
use crate::host::{Arg, Obj, ScriptError, ScriptHost, Virtual, VirtualSet, WeakObj};
use crate::input::InputEvent;
use crate::math::{Field, Vector};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Node", Group::Base),
    ("Node.name", Group::Base),
    ("Node.parent", Group::Base),
    ("Node.children", Group::Base),
    ("Node.visible", Group::Base),
    ("Node.paused", Group::Base),
    ("Node.add", Group::Base),
    ("Node.remove", Group::Base),
    ("Node.find", Group::Base),
    ("Node.find_all", Group::Base),
    ("Node.queue_free", Group::Base),
    ("Node.add_to_group", Group::Base),
    ("te.get_group", Group::Base),
    ("Node.is_inside_tree", Group::Base),
    ("Node.ready", Group::Base),
    ("Node.update", Group::Base),
    ("Node.fixed_update", Group::Base),
    ("Node.draw", Group::Base),
    ("Node.input", Group::Base),
    ("Node.exit", Group::Base),
];

/// Most calls of `ready` and `exit` that one [`flush`] makes, as a last stop for callbacks that keep
/// queueing more. A `flush` made from inside one of them (by `add` or `remove`) counts its own, and
/// [`MOST_NESTED`] bounds those.
const MOST_EVENTS: usize = 100_000;
/// Deepest that `ready` and `exit` can run inside one another: a `ready` that adds a node whose
/// `ready` adds another and so on ends here with an error instead of running out of stack.
const MOST_NESTED: u32 = 100;

/// A script object's hold on its node. A binding keeps it in the object's payload; vectors that view
/// the node keep a clone of the `Rc`.
#[derive(Debug)]
pub struct NodeHandle {
    id: NodeId,
    drops: Rc<Drops>,
}

impl NodeHandle {
    /// The node.
    pub fn id(&self) -> NodeId {
        self.id
    }
}

impl Drop for NodeHandle {
    fn drop(&mut self) {
        // Never the engine here: this can run at any moment of a script.
        self.drops.nodes.borrow_mut().push(self.id);
    }
}

/// What the engine knows of a node's script object.
#[derive(Debug, Clone)]
struct Script {
    object: WeakObj,
    virtuals: VirtualSet,
}

/// The nodes of a run.
#[derive(Default)]
pub(crate) struct State {
    pub tree: Tree,
    scripts: HashMap<NodeId, Script>,
    /// `ready` and `exit` not yet called because an earlier one failed.
    pending: Vec<TreeEvent>,
    /// Calls of [`flush`] that are running, one inside another.
    nested: u32,
}

/// Makes a detached node of a kind, for a script class called `class`; without a `name`, it is
/// called like its class. [`add`] and [`crate::session::run_app`] tie it to its script object.
pub fn create<K: NodeKind>(
    shared: &Shared,
    class: &str,
    name: Option<&str>,
    kind: K,
) -> Rc<NodeHandle> {
    let id = shared.with(|e| e.node.tree.create(name.unwrap_or(class), kind));
    crate::ledger::note(shared, || crate::ledger::Entry::Node(id));
    Rc::new(NodeHandle {
        id,
        drops: shared.drops(),
    })
}

/// Tells the engine which script object a node has, and reads which virtual methods it defines.
/// [`add`] does it; a binding needs it for a node that is used before it is added anywhere (the root
/// of a `te.App`). Methods are read at these moments only: see [`assigned`].
pub fn bind(shared: &Shared, host: &mut dyn ScriptHost, node: NodeId, object: &Obj) {
    let script = Script {
        object: host.downgrade(object),
        virtuals: host.overrides(object),
    };
    let old = shared.with(|e| e.node.scripts.insert(node, script));
    drop(old);
}

/// For a binding, when a script assigns an attribute of a node object: if it has the name of a
/// virtual method (`node.update = f`), the node's methods are read again, and the engine calls the
/// new one from the next step or frame. A change to a class, which touches many objects, takes
/// [`refresh_virtuals`].
pub fn assigned(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    node: NodeId,
    object: &Obj,
    attribute: &str,
) {
    if Virtual::ALL.iter().any(|v| v.name() == attribute) {
        bind(shared, host, node, object);
    }
}

/// Reads again which virtual methods every node object defines, after code changed.
pub fn refresh_virtuals(shared: &Shared, host: &mut dyn ScriptHost) {
    let nodes: Vec<(NodeId, WeakObj)> = shared.with(|e| {
        e.node
            .scripts
            .iter()
            .map(|(&id, script)| (id, script.object.clone()))
            .collect()
    });
    for (id, weak) in nodes {
        let Some(object) = host.upgrade(&weak) else {
            continue;
        };
        let virtuals = host.overrides(&object);
        shared.with(|e| {
            if let Some(script) = e.node.scripts.get_mut(&id) {
                script.virtuals = virtuals;
            }
        });
    }
}

/// The script object of a node, if it has one that is alive.
pub fn object(shared: &Shared, host: &mut dyn ScriptHost, node: NodeId) -> Option<Obj> {
    let weak = shared.with(|e| e.node.scripts.get(&node).map(|s| s.object.clone()))?;
    host.upgrade(&weak)
}

fn objects(shared: &Shared, host: &mut dyn ScriptHost, nodes: &[NodeId]) -> Vec<Obj> {
    nodes
        .iter()
        .filter_map(|&id| object(shared, host, id))
        .collect()
}

fn tree_error(function: &str, error: TreeError) -> ApiError {
    ApiError::value(format!("{function}: {error}"))
}

/// `parent.add(child)`, with the script objects of both. If `parent` is running, the `ready` of what
/// comes in runs before it returns.
///
/// Both objects are bound again here, so that the virtual methods an object got since it was made are
/// called too.
pub fn add(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    (parent, parent_object): (NodeId, &Obj),
    (child, child_object): (NodeId, &Obj),
) -> Result<()> {
    shared
        .with(|e| e.node.tree.add(parent, child))
        .map_err(|e| tree_error("Node.add", e))?;
    bind(shared, host, parent, parent_object);
    bind(shared, host, child, child_object);
    host.keep(parent_object, child_object);
    host.keep(child_object, parent_object);
    flush(shared, host)?;
    Ok(())
}

fn unkeep(shared: &Shared, host: &mut dyn ScriptHost, parent: NodeId, child: NodeId) {
    let (above, below) = (object(shared, host, parent), object(shared, host, child));
    if let (Some(above), Some(below)) = (above, below) {
        host.unkeep(&above, &below);
        host.unkeep(&below, &above);
    }
}

/// `parent.remove(child)`: the child and what hangs from it stay, out of the tree.
pub fn remove(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    parent: NodeId,
    child: NodeId,
) -> Result<()> {
    shared
        .with(|e| e.node.tree.remove(parent, child))
        .map_err(|e| tree_error("Node.remove", e))?;
    // `exit` first: the objects are still tied while it runs.
    let exited = flush(shared, host);
    unkeep(shared, host, parent, child);
    Ok(exited?)
}

/// Moves a node of the tree under another parent. One that stays in the running tree gets no
/// `exit` and no `ready`.
pub fn reparent(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    child: NodeId,
    parent: NodeId,
) -> Result<()> {
    let before = shared.with(|e| e.node.tree.parent(child));
    if before == Some(parent) {
        return Ok(());
    }
    let above = object(shared, host, parent);
    let below = object(shared, host, child);
    shared
        .with(|e| e.node.tree.reparent(child, parent))
        .map_err(|e| tree_error("Node.add", e))?;
    if let Some(before) = before {
        unkeep(shared, host, before, child);
    }
    if let (Some(above), Some(below)) = (above, below) {
        host.keep(&above, &below);
        host.keep(&below, &above);
    }
    flush(shared, host)?;
    Ok(())
}

/// The parent of a node in the tree, the root of an app included.
pub fn parent_id(shared: &Shared, node: NodeId) -> Option<NodeId> {
    shared.with(|e| e.node.tree.parent(node))
}

/// The children of a node, in order.
pub fn child_ids(shared: &Shared, node: NodeId) -> Vec<NodeId> {
    shared.with(|e| e.node.tree.children(node).to_vec())
}

/// The groups of a node.
pub fn groups(shared: &Shared, node: NodeId) -> Vec<String> {
    shared.with(|e| e.node.tree.groups_of(node))
}

/// Takes a node out of a group.
pub fn remove_from_group(shared: &Shared, node: NodeId, group: &str) {
    shared.with(|e| e.node.tree.remove_from_group(node, group));
}

/// Stands for what a node holds that is not among its properties: the cells of a `GridMap` with
/// what covers them, and the tiles of a `TileMap`. 0 for other nodes. A hot reload tells with it
/// whether a level was edited.
pub fn content_key(shared: &Shared, node: NodeId) -> u64 {
    shared.with(|e| {
        let tree = &e.node.tree;
        if let Some(grid) = tree.get::<crate::mesh::GridNode>(node) {
            return crate::mesh::grid_key(grid);
        }
        let Some(map) = tree.get::<te_scene::TileMap>(node) else {
            return 0;
        };
        let mut hasher = DefaultHasher::new();
        for tile in map.filled() {
            tile.hash(&mut hasher);
        }
        hasher.finish()
    })
}

/// Gives `to` the cells of a `GridMap` or the tiles of a `TileMap` that `from` has.
pub fn copy_content(shared: &Shared, from: NodeId, to: NodeId) {
    shared.with(|e| {
        let tree = &mut e.node.tree;
        if let Some(grid) = tree.get::<crate::mesh::GridNode>(from) {
            let (map, walls) = (grid.map.clone(), grid.walls.clone());
            let (floor, ceiling) = (grid.floor.clone(), grid.ceiling.clone());
            if let Some(old) = tree.get_mut::<crate::mesh::GridNode>(to) {
                (old.map, old.walls) = (map, walls);
                (old.floor, old.ceiling) = (floor, ceiling);
            }
            return;
        }
        let Some(tiles) = tree
            .get::<te_scene::TileMap>(from)
            .map(|map| map.filled().collect::<HashMap<_, _>>())
        else {
            return;
        };
        if let Some(map) = tree.get_mut::<te_scene::TileMap>(to) {
            let had: Vec<(i32, i32)> = map.filled().map(|(cell, _)| cell).collect();
            for (cx, cy) in had {
                if !tiles.contains_key(&(cx, cy)) {
                    map.set(cx, cy, None);
                }
            }
            for ((cx, cy), id) in tiles {
                if map.get(cx, cy) != Some(id) {
                    map.set(cx, cy, Some(id));
                }
            }
        }
    });
}

/// Calls the `ready` and `exit` that the tree has queued.
pub fn flush(shared: &Shared, host: &mut dyn ScriptHost) -> std::result::Result<(), ScriptError> {
    let too_deep = shared.with(|e| {
        let too_deep = e.node.nested >= MOST_NESTED;
        if too_deep {
            // Those that did not get their `ready` will not get an `exit` either.
            drop(e.node.tree.take_pending_events());
        } else {
            e.node.nested += 1;
        }
        too_deep
    });
    if too_deep {
        return Err(ApiError::runtime(
            "`ready` and `exit` are nested too deeply: does `ready` add a node whose `ready` adds \
             another?",
        )
        .into());
    }
    let result = deliver_events(shared, host);
    shared.with(|e| e.node.nested -= 1);
    result
}

fn deliver_events(
    shared: &Shared,
    host: &mut dyn ScriptHost,
) -> std::result::Result<(), ScriptError> {
    let mut calls = 0;
    loop {
        // What an earlier failure left first, then what has happened since. A nested flush (an `add`
        // inside a `ready`) only sees the new ones, and runs them at once.
        let batch = shared.with(|e| {
            let mut batch = std::mem::take(&mut e.node.pending);
            batch.extend(e.node.tree.take_pending_events());
            batch
        });
        if batch.is_empty() {
            return Ok(());
        }
        // Held until the last one is called: an `exit` can take apart what kept the next node.
        let _held: Vec<Obj> = batch
            .iter()
            .filter_map(|event| match *event {
                TreeEvent::Ready(node) | TreeEvent::Exit(node) => object(shared, host, node),
            })
            .collect();
        let mut batch = batch.into_iter();
        while let Some(event) = batch.next() {
            let (node, method) = match event {
                // What ran before may have taken it out again.
                TreeEvent::Ready(node) if !shared.with(|e| e.node.tree.start_ready(node)) => {
                    continue;
                }
                TreeEvent::Ready(node) => (node, Virtual::Ready),
                TreeEvent::Exit(node) => (node, Virtual::Exit),
            };
            calls += 1;
            if calls > MOST_EVENTS {
                tracing::error!("`ready` and `exit` stopped after {MOST_EVENTS} calls");
                return Ok(());
            }
            if let Err(error) = call(shared, host, node, method, &[]) {
                shared.with(|e| e.node.pending.extend(batch));
                return Err(error);
            }
        }
    }
}

/// Drops the `ready` and `exit` that are queued.
pub(crate) fn forget_events(shared: &Shared) {
    shared.with(|e| {
        e.node.pending.clear();
        drop(e.node.tree.take_pending_events());
    });
}

/// Calls a virtual method of a node, if its object defines it.
fn call(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    node: NodeId,
    method: Virtual,
    args: &[Arg],
) -> std::result::Result<(), ScriptError> {
    let weak = shared.with(|e| {
        e.node
            .scripts
            .get(&node)
            .filter(|s| s.virtuals.contains(method))
            .map(|s| s.object.clone())
    });
    let Some(object) = weak.and_then(|weak| host.upgrade(&weak)) else {
        return Ok(());
    };
    host.call_method(&object, method, args)
}

/// The nodes of the running tree that run now (not paused) and define `method`, parents first.
fn runners(shared: &Shared, method: Virtual) -> Vec<NodeId> {
    shared.with(|e| {
        let mut nodes = e.node.tree.active();
        nodes.retain(|id| {
            e.node
                .scripts
                .get(id)
                .is_some_and(|s| s.virtuals.contains(method))
        });
        nodes
    })
}

/// Whether what ran before in this frame left the node running: in the tree and not paused.
fn still_runs(shared: &Shared, node: NodeId) -> bool {
    shared.with(|e| e.node.tree.is_inside_tree(node) && !e.node.tree.is_paused(node))
}

/// Calls `update(dt)` or `fixed_update(dt)` of the running nodes, in tree order, until one quits.
pub(crate) fn run(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    method: Virtual,
    dt: f64,
) -> std::result::Result<(), ScriptError> {
    for node in runners(shared, method) {
        if crate::app::quitting(shared) {
            break;
        }
        if still_runs(shared, node) {
            call(shared, host, node, method, &[Arg::Float(dt)])?;
        }
    }
    Ok(())
}

/// Draws the 2D layer of the running nodes (paused ones too) by `z` and then tree order: each
/// node's own picture, then its `draw` method, so that a node with a higher `z` covers both.
pub(crate) fn draw(
    shared: &Shared,
    host: &mut dyn ScriptHost,
) -> std::result::Result<(), ScriptError> {
    let (order, view) = shared.with(|e| {
        crate::node2d::refresh(e);
        let tree = &e.node.tree;
        let screen = &e.screen.screen;
        let view = te_scene::view_of(tree, screen.width(), screen.height());
        (te_scene::draw_order(tree), view)
    });
    let mut next = 0;
    // Whether a script ran, which can have hidden or removed what comes after it.
    let mut scripted = false;
    while next < order.len() {
        // Everything up to and including the next node that has a `draw` of its own.
        let method = shared.with(|e| {
            while let Some(item) = order.get(next) {
                next += 1;
                let node = item.node;
                if scripted && !(e.node.tree.is_inside_tree(node) && e.node.tree.is_visible(node)) {
                    continue;
                }
                crate::node2d::paint(e, view, item);
                let defines = e
                    .node
                    .scripts
                    .get(&node)
                    .is_some_and(|s| s.virtuals.contains(Virtual::Draw));
                if defines {
                    return Some(node);
                }
            }
            None
        });
        let Some(node) = method else {
            break;
        };
        if crate::app::quitting(shared) {
            break;
        }
        call(shared, host, node, Virtual::Draw, &[])?;
        scripted = true;
    }
    Ok(())
}

/// Gives input events to the nodes, the deepest and last one first, until one consumes each.
pub(crate) fn input(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    events: &[Rc<InputEvent>],
) -> std::result::Result<(), ScriptError> {
    for event in events {
        for node in runners(shared, Virtual::Input).into_iter().rev() {
            if crate::app::quitting(shared) {
                return Ok(());
            }
            if still_runs(shared, node) {
                call(
                    shared,
                    host,
                    node,
                    Virtual::Input,
                    &[Arg::Event(event.clone())],
                )?;
            }
            if event.consumed() {
                break;
            }
        }
    }
    Ok(())
}

/// The engine's own node behaviour of one logic step (timers, animations, cameras, particles), and
/// the signals the nodes emitted.
pub(crate) fn step(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    dt: f64,
) -> std::result::Result<(), ScriptError> {
    shared.with(|e| {
        for id in e.node.tree.active() {
            if e.node.tree.is_inside_tree(id) {
                e.node.tree.step_node(id, dt);
            }
        }
    });
    deliver(shared, host)
}

/// Emits in scripts the signals that nodes emitted by themselves.
///
/// What all of them carry is held before the first one is emitted: a handler may take a node out
/// of the tree and let it go, and a later signal of the same step still has to give it.
pub(crate) fn deliver(
    shared: &Shared,
    host: &mut dyn ScriptHost,
) -> std::result::Result<(), ScriptError> {
    let emitted = shared.with(|e| e.node.tree.take_emitted());
    let held: Vec<(&str, Obj, Option<Option<Obj>>)> = emitted
        .into_iter()
        .filter_map(|signal| {
            let owner = object(shared, host, signal.node)?;
            let other = signal.other.map(|other| object(shared, host, other));
            Some((signal.signal, owner, other))
        })
        .collect();
    // An area keeps the bodies in it, so that `body_exited` still has the one that was freed. Kept
    // at once: a handler that fails does not leave a later body of the step unkept.
    for (signal, owner, other) in &held {
        if let Some(Some(body)) = other
            && *signal == "body_entered"
        {
            host.keep(owner, body);
        }
    }
    let mut result = Ok(());
    for (signal, owner, other) in &held {
        if result.is_ok() {
            let args: Vec<Arg> = other
                .iter()
                .map(|other| other.clone().map_or(Arg::None, Arg::Obj))
                .collect();
            result = host.emit(owner, signal, &args);
        }
        if let Some(Some(body)) = other
            && *signal == "body_exited"
        {
            host.unkeep(owner, body);
        }
    }
    result
}

/// `node.z` of a 2D node: the drawing order, added to the parent's.
pub fn z(shared: &Shared, node: NodeId) -> Option<f64> {
    shared.with(|e| e.node.tree.transform2(node).map(|t| t.z))
}

/// `node.z = ...`.
pub fn set_z(shared: &Shared, node: NodeId, z: f64) -> ApiResult<()> {
    shared.with(|e| {
        let tree = &mut e.node.tree;
        match tree.transform2_mut(node) {
            Some(_) if !z.is_finite() => Err(ApiError::value("z must be a finite number")),
            Some(t) => {
                t.z = z;
                Ok(())
            }
            None => Err(ApiError::type_error(format!(
                "a {} has no z",
                tree.type_name(node)
            ))),
        }
    })
}

/// The number of nodes there are, the root of the tree included.
pub fn count(shared: &Shared) -> usize {
    shared.with(|e| e.node.tree.len())
}

/// `node.queue_free()`: at the end of the step, `exit` runs and the node leaves its parent. It goes
/// on as a loose node while the script holds it.
pub fn queue_free(shared: &Shared, node: NodeId) {
    shared.with(|e| e.node.tree.queue_free(node));
}

/// Takes the queued nodes out of the tree.
pub(crate) fn free_queued(
    shared: &Shared,
    host: &mut dyn ScriptHost,
) -> std::result::Result<(), ScriptError> {
    let pairs: Vec<(Option<NodeId>, NodeId)> = shared.with(|e| {
        let tree = &e.node.tree;
        let pairs = tree
            .queued()
            .iter()
            .map(|&id| (tree.parent(id), id))
            .collect();
        e.node.tree.detach_queued();
        pairs
    });
    if pairs.is_empty() {
        return Ok(());
    }
    let exited = flush(shared, host);
    for (parent, child) in pairs {
        if let Some(parent) = parent {
            unkeep(shared, host, parent, child);
        }
    }
    exited
}

/// Frees the nodes whose script objects are gone.
pub fn collect(shared: &Shared) {
    let drops = shared.drops();
    let dead: Vec<NodeId> = drops.nodes.borrow_mut().drain(..).collect();
    if dead.is_empty() {
        return;
    }
    let scripts: Vec<Script> = shared.with(|e| {
        dead.into_iter()
            .filter_map(|id| {
                e.node.tree.release(id);
                e.node.scripts.remove(&id)
            })
            .collect()
    });
    drop(scripts);
}

/// `node.name`.
pub fn name(shared: &Shared, node: NodeId) -> String {
    shared.with(|e| e.node.tree.name(node).to_string())
}

/// `node.name = ...`.
pub fn set_name(shared: &Shared, node: NodeId, name: &str) {
    shared.with(|e| e.node.tree.set_name(node, name));
}

/// The parent, unless the node is loose or is the root of an app.
pub fn parent(shared: &Shared, host: &mut dyn ScriptHost, node: NodeId) -> Option<Obj> {
    let parent = shared.with(|e| {
        let tree = &e.node.tree;
        tree.parent(node).filter(|&p| p != tree.root())
    })?;
    object(shared, host, parent)
}

/// `node.children`, in order.
pub fn children(shared: &Shared, host: &mut dyn ScriptHost, node: NodeId) -> Vec<Obj> {
    let children = shared.with(|e| e.node.tree.children(node).to_vec());
    objects(shared, host, &children)
}

/// Every node below `node`, in tree order: the binding keeps those of the class that
/// `find_all(type)` asks for.
pub fn descendants(shared: &Shared, host: &mut dyn ScriptHost, node: NodeId) -> Vec<Obj> {
    let found: Vec<NodeId> =
        shared.with(|e| e.node.tree.subtree(node).into_iter().skip(1).collect());
    objects(shared, host, &found)
}

/// `node.find(path)`: with `/`, a path of direct children (`..` is the parent); a bare name searches
/// the whole subtree, nearest level first.
pub fn find(shared: &Shared, host: &mut dyn ScriptHost, node: NodeId, path: &str) -> Option<Obj> {
    let found = shared.with(|e| {
        let tree = &e.node.tree;
        tree.find(node, path).filter(|&n| n != tree.root())
    })?;
    object(shared, host, found)
}

/// `te.get_group(g)`: the running nodes of a group, in the order they joined it.
pub fn group(shared: &Shared, host: &mut dyn ScriptHost, group: &str) -> Vec<Obj> {
    let nodes = shared.with(|e| e.node.tree.group(group));
    objects(shared, host, &nodes)
}

/// `node.add_to_group(g)`.
pub fn add_to_group(shared: &Shared, node: NodeId, group: &str) {
    shared.with(|e| e.node.tree.add_to_group(node, group));
}

/// `node.is_inside_tree`.
pub fn is_inside_tree(shared: &Shared, node: NodeId) -> bool {
    shared.with(|e| e.node.tree.is_inside_tree(node))
}

/// `node.visible`.
pub fn visible(shared: &Shared, node: NodeId) -> bool {
    shared.with(|e| e.node.tree.visible(node))
}

/// `node.visible = ...`: hides or shows the subtree.
pub fn set_visible(shared: &Shared, node: NodeId, visible: bool) {
    shared.with(|e| e.node.tree.set_visible(node, visible));
}

/// `node.paused`.
pub fn paused(shared: &Shared, node: NodeId) -> bool {
    shared.with(|e| e.node.tree.paused(node))
}

/// `node.paused = ...`: the subtree gets no updates and no input.
pub fn set_paused(shared: &Shared, node: NodeId, paused: bool) {
    shared.with(|e| e.node.tree.set_paused(node, paused));
}

fn no_field(tree: &Tree, node: NodeId, field: Field) -> ApiError {
    ApiError::type_error(format!(
        "a {} has no {}",
        tree.type_name(node),
        field.name()
    ))
}

/// The value of a vector property.
pub fn vector(shared: &Shared, node: NodeId, field: Field) -> ApiResult<Vector> {
    shared.with(|e| {
        let tree = &e.node.tree;
        if matches!(field, Field::Velocity | Field::Gravity) {
            return crate::physics::velocity(tree, node)
                .filter(|_| field == Field::Velocity)
                .or_else(|| crate::node2d::particle_vector(tree, node, field).map(Vector::V2))
                .ok_or_else(|| no_field(tree, node, field));
        }
        let value = match (tree.place(node), field) {
            (Place::D2(t), Field::Position) => Some(Vector::V2(t.position)),
            (Place::D2(t), Field::Scale) => Some(Vector::V2(t.scale)),
            (Place::D2(_), Field::GlobalPosition) => Some(Vector::V2(tree.global_position2(node))),
            (Place::D3(t), Field::Position) => Some(Vector::V3(t.position)),
            (Place::D3(t), Field::Scale) => Some(Vector::V3(t.scale)),
            (Place::D3(t), Field::Rotation) => Some(Vector::V3(t.rotation())),
            (Place::D3(_), Field::GlobalPosition) => Some(Vector::V3(tree.global_position3(node))),
            (Place::D3(_), Field::Direction) => {
                crate::node3d::direction(tree, node).map(Vector::V3)
            }
            (Place::D3(_), Field::Size) => {
                crate::node3d::billboard_size(tree, node).map(Vector::V2)
            }
            (Place::None, _)
            | (Place::D2(_), Field::Rotation | Field::Direction | Field::Size)
            | (_, Field::Velocity | Field::Gravity) => None,
        };
        value.ok_or_else(|| no_field(tree, node, field))
    })
}

/// Sets a vector property.
pub fn set_vector(shared: &Shared, node: NodeId, field: Field, value: Vector) -> ApiResult<()> {
    let finite = match value {
        Vector::V2(v) => v.is_finite(),
        Vector::V3(v) => v.is_finite(),
        _ => true,
    };
    if !finite {
        return Err(ApiError::value(format!(
            "{} must be finite numbers",
            field.name()
        )));
    }
    shared.with(|e| {
        let tree = &mut e.node.tree;
        if field == Field::Velocity && tree.get::<te_scene::Body>(node).is_some() {
            return crate::physics::set_velocity(tree, node, value);
        }
        if matches!(field, Field::Velocity | Field::Gravity) {
            return crate::node2d::set_particle_vector(tree, node, field, value);
        }
        let place = tree.place(node);
        let mismatch = |wanted: &str| {
            Err(ApiError::type_error(format!(
                "{} must be a {wanted}, not a {}",
                field.name(),
                value.type_name()
            )))
        };
        match place {
            Place::D3(_) if matches!(field, Field::Direction | Field::Size) => {
                crate::node3d::set_extra_vector(tree, node, field, value)
            }
            Place::D2(_)
                if matches!(
                    field,
                    Field::Position | Field::GlobalPosition | Field::Scale
                ) =>
            {
                let Vector::V2(v) = value else {
                    return mismatch("vec2");
                };
                set_planar(tree, node, field, v);
                Ok(())
            }
            Place::D3(_) => {
                let Vector::V3(v) = value else {
                    return mismatch("vec3");
                };
                set_spatial(tree, node, field, v);
                Ok(())
            }
            _ => Err(no_field(tree, node, field)),
        }
    })
}

fn set_planar(tree: &mut Tree, node: NodeId, field: Field, v: DVec2) {
    if field == Field::GlobalPosition {
        tree.set_global_position2(node, v);
    } else if let Some(t) = tree.transform2_mut(node) {
        if field == Field::Position {
            t.position = v;
        } else {
            t.scale = v;
        }
    }
}

fn set_spatial(tree: &mut Tree, node: NodeId, field: Field, v: DVec3) {
    if field == Field::GlobalPosition {
        tree.set_global_position3(node, v);
    } else if let Some(t) = tree.transform3_mut(node) {
        match field {
            Field::Position => t.position = v,
            Field::Scale => t.scale = v,
            Field::Rotation => t.set_rotation(v),
            Field::GlobalPosition
            | Field::Direction
            | Field::Size
            | Field::Velocity
            | Field::Gravity => {}
        }
    }
}
