//! The node tree: an arena of nodes with generational identifiers, so that an identifier kept by
//! a script never points at the wrong node.
//!
//! The tree runs no user code. It records what happened ([`Tree::take_events`]) and what nodes
//! emitted ([`Tree::take_emitted`]), and its owner calls the virtual methods.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

use glam::{DAffine2, DAffine3, DMat3, DQuat, DVec2, DVec3, EulerRot};

use crate::draw::Painter;

/// Identifies a node. It stops being valid when the node is freed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId {
    index: u32,
    generation: u32,
}

impl NodeId {
    /// The identifier as one number.
    pub fn to_bits(self) -> u64 {
        u64::from(self.generation) << 32 | u64::from(self.index)
    }

    /// The identifier written by [`NodeId::to_bits`].
    pub fn from_bits(bits: u64) -> Self {
        Self {
            index: bits as u32,
            generation: (bits >> 32) as u32,
        }
    }
}

/// Where a node is in 2D, relative to its parent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform2 {
    /// Position, in pixels.
    pub position: DVec2,
    /// Radians, clockwise on screen.
    pub rotation: f64,
    /// Size factors.
    pub scale: DVec2,
    /// Drawing order, added to the parent's: higher is drawn later.
    pub z: f64,
}

impl Default for Transform2 {
    fn default() -> Self {
        Self {
            position: DVec2::ZERO,
            rotation: 0.0,
            scale: DVec2::ONE,
            z: 0.0,
        }
    }
}

impl Transform2 {
    /// The same as a matrix.
    pub fn affine(&self) -> DAffine2 {
        DAffine2::from_scale_angle_translation(self.scale, self.rotation, self.position)
    }
}

/// Where a node is in 3D, relative to its parent. Its rotation is read and written as Euler
/// angles (yaw around Y first, then pitch around X, then roll around Z) or as a quaternion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform3 {
    /// Position.
    pub position: DVec3,
    /// Size factors.
    pub scale: DVec3,
    euler: DVec3,
    quaternion: DQuat,
}

impl Default for Transform3 {
    fn default() -> Self {
        Self {
            position: DVec3::ZERO,
            scale: DVec3::ONE,
            euler: DVec3::ZERO,
            quaternion: DQuat::IDENTITY,
        }
    }
}

impl Transform3 {
    /// The Euler angles, in radians.
    pub fn rotation(&self) -> DVec3 {
        self.euler
    }

    /// Sets the rotation from Euler angles.
    pub fn set_rotation(&mut self, euler: DVec3) {
        self.euler = euler;
        self.quaternion = DQuat::from_euler(EulerRot::YXZ, euler.y, euler.x, euler.z);
    }

    /// The rotation as a quaternion.
    pub fn quaternion(&self) -> DQuat {
        self.quaternion
    }

    /// Sets the rotation from a quaternion.
    pub fn set_quaternion(&mut self, quaternion: DQuat) {
        self.quaternion = if quaternion.length_squared() > 1.0e-12 {
            quaternion.normalize()
        } else {
            DQuat::IDENTITY
        };
        let (y, x, z) = self.quaternion.to_euler(EulerRot::YXZ);
        self.euler = DVec3::new(x, y, z);
    }

    /// The same as a matrix.
    pub fn affine(&self) -> DAffine3 {
        DAffine3::from_scale_rotation_translation(self.scale, self.quaternion, self.position)
    }
}

/// Which kind of position a node has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// None: its children are placed as if it were not there.
    None,
    /// In the 2D world.
    D2(Transform2),
    /// In the 3D world.
    D3(Transform3),
}

/// What a node is. Each node type is a type implementing this.
pub trait NodeKind: Any + fmt::Debug {
    /// The name of the type, as scripts see it.
    fn type_name(&self) -> &'static str;

    /// The position a new node of this type has.
    fn place(&self) -> Place {
        Place::None
    }

    /// What the engine itself does with the node in one logic step, unless it is paused.
    fn step(&mut self, _context: &mut StepContext<'_>, _dt: f64) {}

    /// Draws the node on the 2D layer.
    fn draw(&self, _painter: &mut Painter<'_>) {}
}

/// A plain node: a name and children.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Plain;

impl NodeKind for Plain {
    fn type_name(&self) -> &'static str {
        "Node"
    }
}

/// What [`NodeKind::step`] can reach.
pub struct StepContext<'a> {
    /// The tree. The kind of the node being stepped is out of it for the duration of the step.
    pub tree: &'a mut Tree,
    /// The node being stepped.
    pub node: NodeId,
}

impl StepContext<'_> {
    /// Emits a signal of the node.
    pub fn emit(&mut self, signal: &'static str) {
        self.tree.emit(self.node, signal, None);
    }
}

/// A signal a node emitted by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Emitted {
    /// Who emitted it.
    pub node: NodeId,
    /// Its name, like `timeout`.
    pub signal: &'static str,
    /// The other node involved, like the body that entered an area.
    pub other: Option<NodeId>,
}

/// Something that happened to the tree and that calls for a virtual method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeEvent {
    /// The node entered the running tree for the first time: `ready`. Children come first, and
    /// siblings in their order.
    Ready(NodeId),
    /// The node left the running tree: `exit`. Children come first. A node that leaves before its
    /// `ready` was run gets neither.
    Exit(NodeId),
}

/// Why a node could not be added or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeError {
    /// The node has been freed.
    Freed,
    /// It already has a parent.
    HasParent,
    /// A node cannot be inside itself, and the root has no parent.
    Cycle,
    /// It is not a child of that node.
    NotAChild,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TreeError::Freed => "the node has been freed",
            TreeError::HasParent => "the node already has a parent",
            TreeError::Cycle => "a node cannot be inside itself",
            TreeError::NotAChild => "the node is not a child of this one",
        })
    }
}

impl std::error::Error for TreeError {}

#[derive(Debug)]
struct Node {
    name: String,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    place: Place,
    kind: Box<dyn NodeKind>,
    visible: bool,
    paused: bool,
    groups: BTreeSet<String>,
    inside: bool,
    ready: bool,
    /// Its `Ready` was recorded and nobody has run it yet.
    unstarted: bool,
    queued: bool,
}

#[derive(Debug)]
struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// Past this many changed nodes, it is cheaper to say that everything changed.
const MOST_CHANGES: usize = 4096;

/// Which nodes may have changed since somebody last asked.
#[derive(Debug)]
pub(crate) struct Changes {
    /// Nodes entered or left the running tree: look at everything.
    pub(crate) all: bool,
    /// Nodes accessed to be changed; what hangs from them may have moved too.
    pub(crate) nodes: Vec<NodeId>,
}

impl Changes {
    fn everything() -> Self {
        Self {
            all: true,
            nodes: Vec::new(),
        }
    }
}

/// The nodes of a game. Only what hangs from [`Tree::root`] is running; other nodes wait to be
/// added.
#[derive(Debug)]
pub struct Tree {
    slots: Vec<Slot>,
    free: Vec<u32>,
    root: NodeId,
    groups: BTreeMap<String, Vec<NodeId>>,
    queued: Vec<NodeId>,
    events: Vec<TreeEvent>,
    emitted: Vec<Emitted>,
    changes: RefCell<Changes>,
    revision: u64,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    /// A tree with a plain root node called `root`.
    pub fn new() -> Self {
        let mut tree = Self {
            slots: Vec::new(),
            free: Vec::new(),
            root: NodeId {
                index: 0,
                generation: 0,
            },
            groups: BTreeMap::new(),
            queued: Vec::new(),
            events: Vec::new(),
            emitted: Vec::new(),
            changes: RefCell::new(Changes::everything()),
            revision: 0,
        };
        tree.root = tree.create("root", Plain);
        if let Some(root) = tree.node_mut(tree.root) {
            root.inside = true;
            root.ready = true;
        }
        tree
    }

    /// The top of the running tree.
    pub fn root(&self) -> NodeId {
        self.root
    }

    /// What may have changed since the last call, for the physics.
    pub(crate) fn take_changes(&self) -> Changes {
        self.changes.replace(Changes {
            all: false,
            nodes: Vec::new(),
        })
    }

    fn touch(&mut self, id: NodeId) {
        let changes = self.changes.get_mut();
        if changes.all || changes.nodes.last() == Some(&id) {
            return;
        }
        if changes.nodes.len() >= MOST_CHANGES {
            *changes = Changes::everything();
        } else {
            changes.nodes.push(id);
        }
    }

    fn restructured(&mut self) {
        *self.changes.get_mut() = Changes::everything();
        self.revision += 1;
    }

    /// Changes whenever nodes are added, removed or freed, or are shown, hidden, paused or resumed:
    /// for something that mirrors part of the tree and wants to know when to look again.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// A new node with no parent.
    pub fn create(&mut self, name: impl Into<String>, kind: impl NodeKind) -> NodeId {
        let node = Node {
            name: name.into(),
            parent: None,
            children: Vec::new(),
            place: kind.place(),
            kind: Box::new(kind),
            visible: true,
            paused: false,
            groups: BTreeSet::new(),
            inside: false,
            ready: false,
            unstarted: false,
            queued: false,
        };
        let index = self.free.pop().unwrap_or_else(|| {
            self.slots.push(Slot {
                generation: 0,
                node: None,
            });
            (self.slots.len() - 1) as u32
        });
        let slot = &mut self.slots[index as usize];
        slot.node = Some(node);
        NodeId {
            index,
            generation: slot.generation,
        }
    }

    /// A new node added as the last child of `parent`. It stays loose if `parent` was freed.
    pub fn spawn(&mut self, parent: NodeId, name: &str, kind: impl NodeKind) -> NodeId {
        let id = self.create(name, kind);
        // A freed parent leaves the node loose, which `parent()` shows.
        let _ = self.add(parent, id);
        id
    }

    fn node(&self, id: NodeId) -> Option<&Node> {
        let slot = self.slots.get(id.index as usize)?;
        (slot.generation == id.generation)
            .then_some(slot.node.as_ref())
            .flatten()
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        let slot = self.slots.get_mut(id.index as usize)?;
        (slot.generation == id.generation)
            .then_some(slot.node.as_mut())
            .flatten()
    }

    /// Whether the node has not been freed.
    pub fn contains(&self, id: NodeId) -> bool {
        self.node(id).is_some()
    }

    /// Number of nodes, the root included.
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// Whether there is nothing but the root.
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    /// Adds `child` as the last child of `parent`.
    pub fn add(&mut self, parent: NodeId, child: NodeId) -> Result<(), TreeError> {
        let inside = self.node(parent).ok_or(TreeError::Freed)?.inside;
        let node = self.node(child).ok_or(TreeError::Freed)?;
        if child == self.root {
            return Err(TreeError::Cycle);
        }
        if node.parent.is_some() {
            return Err(TreeError::HasParent);
        }
        // Only a node with children can be above the parent: without this, building a deep
        // branch looks all the way up for every node.
        if child == parent {
            return Err(TreeError::Cycle);
        }
        let mut above = (!node.children.is_empty()).then_some(parent);
        while let Some(id) = above {
            if id == child {
                return Err(TreeError::Cycle);
            }
            above = self.parent(id);
        }
        if let Some(node) = self.node_mut(child) {
            node.parent = Some(parent);
        }
        if let Some(node) = self.node_mut(parent) {
            node.children.push(child);
        }
        self.restructured();
        if inside {
            self.enter(child);
        }
        Ok(())
    }

    /// Takes `child` out of `parent`, keeping it and its subtree to be added again.
    pub fn remove(&mut self, parent: NodeId, child: NodeId) -> Result<(), TreeError> {
        let node = self.node(child).ok_or(TreeError::Freed)?;
        if node.parent != Some(parent) {
            return Err(TreeError::NotAChild);
        }
        if node.inside {
            self.leave(child);
        }
        if let Some(node) = self.node_mut(child) {
            node.parent = None;
        }
        if let Some(node) = self.node_mut(parent) {
            // From both ends at once: many children are mostly taken out in order, or in reverse.
            let children = &mut node.children;
            let length = children.len();
            let found = (0..length.div_ceil(2)).find_map(|from| {
                [from, length - 1 - from]
                    .into_iter()
                    .find(|&at| children[at] == child)
            });
            if let Some(at) = found {
                children.remove(at);
            }
        }
        self.restructured();
        Ok(())
    }

    /// Moves `child` under `parent`, as its last child, wherever it was. A node that stays in the
    /// running tree, or out of it, only changes place: it gets no `exit` and no `ready`.
    pub fn reparent(&mut self, child: NodeId, parent: NodeId) -> Result<(), TreeError> {
        let inside = self.node(parent).ok_or(TreeError::Freed)?.inside;
        let node = self.node(child).ok_or(TreeError::Freed)?;
        let Some(before) = node.parent else {
            return self.add(parent, child);
        };
        if before == parent {
            return Ok(());
        }
        let was_inside = node.inside;
        let mut above = Some(parent);
        while let Some(id) = above {
            if id == child {
                return Err(TreeError::Cycle);
            }
            above = self.parent(id);
        }
        if was_inside != inside {
            self.remove(before, child)?;
            return self.add(parent, child);
        }
        if let Some(node) = self.node_mut(before) {
            node.children.retain(|&c| c != child);
        }
        if let Some(node) = self.node_mut(child) {
            node.parent = Some(parent);
        }
        if let Some(node) = self.node_mut(parent) {
            node.children.push(child);
        }
        self.restructured();
        Ok(())
    }

    /// The nodes of a subtree, parents before children.
    pub fn subtree(&self, id: NodeId) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            let Some(node) = self.node(id) else { continue };
            found.push(id);
            pending.extend(node.children.iter().rev());
        }
        found
    }

    fn enter(&mut self, id: NodeId) {
        let subtree = self.subtree(id);
        for &id in &subtree {
            if let Some(node) = self.node_mut(id) {
                node.inside = true;
            }
        }
        // Each node after its subtree, and siblings in the order they were added: the reverse
        // of a walk that takes the last child first.
        let mut order = Vec::with_capacity(subtree.len());
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            order.push(id);
            pending.extend(self.children(id));
        }
        for &id in order.iter().rev() {
            if let Some(node) = self.node_mut(id)
                && !node.ready
            {
                node.ready = true;
                node.unstarted = true;
                self.events.push(TreeEvent::Ready(id));
            }
        }
    }

    fn leave(&mut self, id: NodeId) {
        let subtree = self.subtree(id);
        let mut never_ran = HashSet::new();
        for &id in subtree.iter().rev() {
            if let Some(node) = self.node_mut(id) {
                node.inside = false;
                if node.unstarted {
                    // As if it had never entered: it is ready the next time it does.
                    (node.unstarted, node.ready) = (false, false);
                    never_ran.insert(id);
                } else {
                    self.events.push(TreeEvent::Exit(id));
                }
            }
        }
        if !never_ran.is_empty() {
            self.events
                .retain(|event| !matches!(event, TreeEvent::Ready(id) if never_ran.contains(id)));
        }
    }

    /// What has happened since the last call, for a caller that runs all of it: every `ready` in it
    /// counts as run. One that runs them one by one, while they can change the tree, uses
    /// [`Tree::take_pending_events`].
    pub fn take_events(&mut self) -> Vec<TreeEvent> {
        let events = std::mem::take(&mut self.events);
        for event in &events {
            if let TreeEvent::Ready(id) = *event {
                self.start_ready(id);
            }
        }
        events
    }

    /// What has happened since the last call. Before running the `ready` of a [`TreeEvent::Ready`],
    /// ask [`Tree::start_ready`].
    pub fn take_pending_events(&mut self) -> Vec<TreeEvent> {
        std::mem::take(&mut self.events)
    }

    /// Whether the `ready` of a node still has to run, which it then counts as doing. False if the
    /// node left the tree since the event was recorded.
    pub fn start_ready(&mut self, id: NodeId) -> bool {
        match self.node_mut(id) {
            Some(node) if node.unstarted && node.inside => {
                node.unstarted = false;
                true
            }
            _ => false,
        }
    }

    /// Records a signal of a node.
    pub fn emit(&mut self, node: NodeId, signal: &'static str, other: Option<NodeId>) {
        self.emitted.push(Emitted {
            node,
            signal,
            other,
        });
    }

    /// The signals emitted since the last call.
    pub fn take_emitted(&mut self) -> Vec<Emitted> {
        std::mem::take(&mut self.emitted)
    }

    /// Asks for a node and its subtree to be freed at the end of the step.
    pub fn queue_free(&mut self, id: NodeId) {
        if id == self.root {
            return;
        }
        if let Some(node) = self.node_mut(id)
            && !node.queued
        {
            node.queued = true;
            self.queued.push(id);
        }
    }

    /// Whether [`Tree::queue_free`] was called for the node.
    pub fn is_queued(&self, id: NodeId) -> bool {
        self.node(id).is_some_and(|n| n.queued)
    }

    /// The nodes queued to be freed, in the order they were queued.
    pub fn queued(&self) -> &[NodeId] {
        &self.queued
    }

    /// Takes the queued nodes out of the tree, which records their `Exit` events. They still
    /// exist, so that `exit` can be called; then pass each to [`Tree::free`], or keep it as a loose
    /// node, which can be added and queued again.
    pub fn detach_queued(&mut self) -> Vec<NodeId> {
        let queued = std::mem::take(&mut self.queued);
        for &id in &queued {
            if let Some(node) = self.node_mut(id) {
                node.queued = false;
            }
            if let Some(parent) = self.parent(id) {
                // It is its parent's child, so this cannot fail.
                let _ = self.remove(parent, id);
            }
        }
        queued
    }

    /// Frees a node and its subtree at once.
    pub fn free(&mut self, id: NodeId) {
        if id == self.root {
            return;
        }
        if let Some(parent) = self.parent(id) {
            // It is its parent's child, so this cannot fail.
            let _ = self.remove(parent, id);
        }
        for id in self.subtree(id) {
            self.release(id);
        }
    }

    /// Frees one node; its children are left loose. For a script runtime that collects nodes one
    /// at a time.
    pub fn release(&mut self, id: NodeId) {
        if id == self.root || !self.contains(id) {
            return;
        }
        if let Some(parent) = self.parent(id) {
            // It is its parent's child, so this cannot fail.
            let _ = self.remove(parent, id);
        }
        for child in self.children(id).to_vec() {
            // It is its child, so this cannot fail.
            let _ = self.remove(id, child);
        }
        for group in self.node(id).map(|n| n.groups.clone()).unwrap_or_default() {
            self.remove_from_group(id, &group);
        }
        let slot = &mut self.slots[id.index as usize];
        slot.node = None;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(id.index);
        self.revision += 1;
    }

    /// The name of a node ("" if it was freed).
    pub fn name(&self, id: NodeId) -> &str {
        self.node(id).map_or("", |n| n.name.as_str())
    }

    /// Renames a node.
    pub fn set_name(&mut self, id: NodeId, name: impl Into<String>) {
        if let Some(node) = self.node_mut(id) {
            node.name = name.into();
        }
    }

    /// The parent, if it has one.
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.parent
    }

    /// The children, in order.
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.node(id).map_or(&[], |n| n.children.as_slice())
    }

    /// The type name of the node ("" if it was freed).
    pub fn type_name(&self, id: NodeId) -> &'static str {
        self.node(id).map_or("", |n| n.kind.type_name())
    }

    /// The node as a `T`, if it is one.
    pub fn get<T: NodeKind>(&self, id: NodeId) -> Option<&T> {
        let kind: &dyn Any = &*self.node(id)?.kind;
        kind.downcast_ref()
    }

    /// The node as a `T`, to change it.
    pub fn get_mut<T: NodeKind>(&mut self, id: NodeId) -> Option<&mut T> {
        self.touch(id);
        let kind: &mut dyn Any = &mut *self.node_mut(id)?.kind;
        kind.downcast_mut()
    }

    /// The kind of a node, whatever it is.
    pub fn kind(&self, id: NodeId) -> Option<&dyn NodeKind> {
        Some(&*self.node(id)?.kind)
    }

    /// Runs the engine behaviour of one node.
    pub fn step_node(&mut self, id: NodeId, dt: f64) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let mut kind = std::mem::replace(&mut node.kind, Box::new(Plain));
        kind.step(
            &mut StepContext {
                tree: self,
                node: id,
            },
            dt,
        );
        if let Some(node) = self.node_mut(id) {
            node.kind = kind;
        }
    }

    /// Finds a node below `from`. With `/`, a path of direct children (`Player/Weapon`, `..` is
    /// the parent); a single name is searched in the whole subtree, nearest level first.
    pub fn find(&self, from: NodeId, path: &str) -> Option<NodeId> {
        let child = |id: NodeId, name: &str| {
            self.children(id)
                .iter()
                .copied()
                .find(|&c| self.name(c) == name)
        };
        if path.contains('/') || path == ".." {
            return path
                .split('/')
                .filter(|part| !part.is_empty())
                .try_fold(from, |id, part| match part {
                    ".." => self.parent(id),
                    name => child(id, name),
                });
        }
        let mut level = self.children(from).to_vec();
        while !level.is_empty() {
            if let Some(&found) = level.iter().find(|&&c| self.name(c) == path) {
                return Some(found);
            }
            level = level
                .iter()
                .flat_map(|&c| self.children(c))
                .copied()
                .collect();
        }
        None
    }

    /// Every node below `from` that is a `T`, in tree order.
    pub fn find_all<T: NodeKind>(&self, from: NodeId) -> Vec<NodeId> {
        self.subtree(from)
            .into_iter()
            .skip(1)
            .filter(|&id| self.get::<T>(id).is_some())
            .collect()
    }

    /// Puts a node in a group.
    pub fn add_to_group(&mut self, id: NodeId, group: &str) {
        if let Some(node) = self.node_mut(id)
            && node.groups.insert(group.to_owned())
        {
            self.groups.entry(group.to_owned()).or_default().push(id);
        }
    }

    /// Takes a node out of a group.
    pub fn remove_from_group(&mut self, id: NodeId, group: &str) {
        if let Some(node) = self.node_mut(id)
            && node.groups.remove(group)
            && let Some(list) = self.groups.get_mut(group)
        {
            list.retain(|&n| n != id);
            if list.is_empty() {
                self.groups.remove(group);
            }
        }
    }

    /// The groups of a node, by name.
    pub fn groups_of(&self, id: NodeId) -> Vec<String> {
        self.node(id)
            .map(|n| n.groups.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Whether the node is in the group.
    pub fn is_in_group(&self, id: NodeId, group: &str) -> bool {
        self.node(id).is_some_and(|n| n.groups.contains(group))
    }

    /// The nodes of a group that are in the running tree, in the order they joined it.
    pub fn group(&self, group: &str) -> Vec<NodeId> {
        let list = self.groups.get(group).into_iter().flatten();
        list.copied()
            .filter(|&id| self.is_inside_tree(id))
            .collect()
    }

    /// Whether the node hangs from the root.
    pub fn is_inside_tree(&self, id: NodeId) -> bool {
        self.node(id).is_some_and(|n| n.inside)
    }

    /// The `visible` property of the node itself.
    pub fn visible(&self, id: NodeId) -> bool {
        self.node(id).is_some_and(|n| n.visible)
    }

    /// Shows or hides a node and, with it, its subtree.
    pub fn set_visible(&mut self, id: NodeId, visible: bool) {
        if let Some(node) = self.node_mut(id)
            && node.visible != visible
        {
            node.visible = visible;
            self.revision += 1;
        }
    }

    /// The `paused` property of the node itself.
    pub fn paused(&self, id: NodeId) -> bool {
        self.node(id).is_some_and(|n| n.paused)
    }

    /// Stops or resumes a node and its subtree.
    pub fn set_paused(&mut self, id: NodeId, paused: bool) {
        if let Some(node) = self.node_mut(id)
            && node.paused != paused
        {
            node.paused = paused;
            self.revision += 1;
        }
    }

    /// Whether the node or anything above it is paused.
    pub fn is_paused(&self, id: NodeId) -> bool {
        std::iter::successors(Some(id), |&id| self.parent(id)).any(|id| self.paused(id))
    }

    /// Whether the node and everything above it are visible.
    pub fn is_visible(&self, id: NodeId) -> bool {
        std::iter::successors(Some(id), |&id| self.parent(id)).all(|id| self.visible(id))
    }

    /// The running nodes that are not paused, parents before children.
    pub fn active(&self) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut pending = vec![self.root];
        while let Some(id) = pending.pop() {
            let Some(node) = self.node(id) else { continue };
            if !node.paused {
                found.push(id);
                pending.extend(node.children.iter().rev());
            }
        }
        found
    }

    /// The position of a node, of whatever kind.
    pub fn place(&self, id: NodeId) -> Place {
        self.node(id).map_or(Place::None, |n| n.place)
    }

    /// The 2D position, if the node has one.
    pub fn transform2(&self, id: NodeId) -> Option<&Transform2> {
        match &self.node(id)?.place {
            Place::D2(t) => Some(t),
            _ => None,
        }
    }

    /// The 2D position, to change it.
    pub fn transform2_mut(&mut self, id: NodeId) -> Option<&mut Transform2> {
        self.touch(id);
        match &mut self.node_mut(id)?.place {
            Place::D2(t) => Some(t),
            _ => None,
        }
    }

    /// The 3D position, if the node has one.
    pub fn transform3(&self, id: NodeId) -> Option<&Transform3> {
        match &self.node(id)?.place {
            Place::D3(t) => Some(t),
            _ => None,
        }
    }

    /// The 3D position, to change it.
    pub fn transform3_mut(&mut self, id: NodeId) -> Option<&mut Transform3> {
        self.touch(id);
        match &mut self.node_mut(id)?.place {
            Place::D3(t) => Some(t),
            _ => None,
        }
    }

    /// From the coordinates of the node to those of the 2D world. Nodes without a 2D position
    /// are passed through.
    pub fn global2(&self, id: NodeId) -> DAffine2 {
        std::iter::successors(Some(id), |&id| self.parent(id))
            .filter_map(|id| self.transform2(id))
            .fold(DAffine2::IDENTITY, |inner, t| t.affine() * inner)
    }

    /// From the coordinates of the node to those of the 3D world.
    pub fn global3(&self, id: NodeId) -> DAffine3 {
        std::iter::successors(Some(id), |&id| self.parent(id))
            .filter_map(|id| self.transform3(id))
            .fold(DAffine3::IDENTITY, |inner, t| t.affine() * inner)
    }

    /// Position in the 2D world.
    pub fn global_position2(&self, id: NodeId) -> DVec2 {
        self.global2(id).translation
    }

    /// Position in the 3D world.
    pub fn global_position3(&self, id: NodeId) -> DVec3 {
        self.global3(id).translation
    }

    /// Moves a node to a position of the 2D world.
    pub fn set_global_position2(&mut self, id: NodeId, position: DVec2) {
        let above = self
            .parent(id)
            .map_or(DAffine2::IDENTITY, |p| self.global2(p));
        let local = above.inverse().transform_point2(position);
        if local.is_finite()
            && let Some(t) = self.transform2_mut(id)
        {
            t.position = local;
        }
    }

    /// Moves a node to a position of the 3D world.
    pub fn set_global_position3(&mut self, id: NodeId, position: DVec3) {
        let above = self
            .parent(id)
            .map_or(DAffine3::IDENTITY, |p| self.global3(p));
        let local = above.inverse().transform_point3(position);
        if local.is_finite()
            && let Some(t) = self.transform3_mut(id)
        {
            t.position = local;
        }
    }

    /// Turns a 3D node so that its forward (-Z) points at `target`, a point of the world, keeping
    /// it level.
    pub fn look_at(&mut self, id: NodeId, target: DVec3) {
        let above = self
            .parent(id)
            .map_or(DAffine3::IDENTITY, |p| self.global3(p));
        let target = above.inverse().transform_point3(target);
        let Some(t) = self.transform3_mut(id) else {
            return;
        };
        let d = target - t.position;
        let level = d.x.hypot(d.z);
        if !d.is_finite() || (level < 1.0e-9 && d.y.abs() < 1.0e-9) {
            return;
        }
        let yaw = if level < 1.0e-9 {
            t.rotation().y
        } else {
            libm::atan2(-d.x, -d.z)
        };
        t.set_rotation(DVec3::new(libm::atan2(d.y, level), yaw, 0.0));
    }

    /// The right, top and back of a 3D node as the columns of a matrix, which turns a direction
    /// of the node into one of the world.
    pub fn basis(&self, id: NodeId) -> DMat3 {
        DMat3::from_cols(self.right(id), self.up(id), -self.forward(id))
    }

    /// The direction a 3D node looks at: -Z turned by its rotation.
    pub fn forward(&self, id: NodeId) -> DVec3 {
        self.global3(id)
            .transform_vector3(DVec3::NEG_Z)
            .normalize_or_zero()
    }

    /// The right of a 3D node.
    pub fn right(&self, id: NodeId) -> DVec3 {
        self.global3(id)
            .transform_vector3(DVec3::X)
            .normalize_or_zero()
    }

    /// The top of a 3D node.
    pub fn up(&self, id: NodeId) -> DVec3 {
        self.global3(id)
            .transform_vector3(DVec3::Y)
            .normalize_or_zero()
    }
}
