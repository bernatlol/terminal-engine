//! Nodes: lifetime, the calls of `ready` and `exit`, and reading the tree.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::{engine, headless};
use te_api::config::RunArgs;
use te_api::math::{Field, VecRef, Vector};
use te_api::mock::MockHost;
use te_api::node::{self, NodeHandle};
use te_api::session;
use te_api::{Arg, DVec2, DVec3, Error, ErrorKind, Obj, Shared, Virtual, app, time};

struct World {
    shared: Shared,
    host: MockHost,
    root_object: Obj,
    root: Rc<NodeHandle>,
    app: app::AppId,
}

impl World {
    fn new(frames: u64) -> World {
        let shared = engine(frames);
        let mut host = MockHost::new();
        let root_object = MockHost::object("root");
        let root = host.node(&shared, &root_object, te_scene::Plain);
        let app = app::new_app(&shared, root.id(), RunArgs::default());
        World {
            shared,
            host,
            root_object,
            root,
            app,
        }
    }

    /// A node whose object logs `ready`, `update` and `exit`.
    fn node(&mut self, name: &str) -> (Obj, Rc<NodeHandle>) {
        let object = MockHost::object(name);
        MockHost::log_methods(&object, &[Virtual::Ready, Virtual::Exit]);
        let handle = self.host.node(&self.shared, &object, te_scene::Plain);
        (object, handle)
    }

    fn add(&mut self, parent: &NodeHandle, child: &NodeHandle) -> te_api::Result<()> {
        self.host.add(&self.shared, parent.id(), child.id())
    }

    fn run(&mut self) {
        let object = self.root_object.clone();
        session::run_app(&self.shared, &mut self.host, self.app, object).unwrap();
    }

    fn names(&self, objects: &[Obj]) -> Vec<String> {
        objects
            .iter()
            .map(|o| te_api::mock::mock(o).name.clone())
            .collect()
    }
}

fn value_error(result: te_api::Result<()>) -> String {
    match result {
        Err(Error::Api(e)) if e.kind == ErrorKind::Value => e.message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn parents_and_children_keep_each_other() {
    let mut world = World::new(1);
    let (a_object, a) = world.node("a");
    let (b_object, b) = world.node("b");
    world.add(&a, &b).unwrap();
    assert_eq!(MockHost::kept(&a_object), ["b"]);
    assert_eq!(MockHost::kept(&b_object), ["a"]);
    assert_eq!(
        value_error(world.add(&a, &b)),
        "Node.add: the node already has a parent"
    );
    assert_eq!(
        value_error(world.add(&b, &a)),
        "Node.add: a node cannot be inside itself"
    );
    node::remove(&world.shared, &mut world.host, a.id(), b.id()).unwrap();
    assert!(MockHost::kept(&a_object).is_empty() && MockHost::kept(&b_object).is_empty());
    assert_eq!(
        value_error(node::remove(&world.shared, &mut world.host, a.id(), b.id())),
        "Node.remove: the node is not a child of this one"
    );
}

#[test]
fn ready_runs_at_once_for_what_is_added_while_running() {
    let mut world = World::new(2);
    let (spawner, spawner_node) = world.node("spawner");
    let (child, child_node) = world.node("child");
    let shared = world.shared.clone();
    let id = spawner_node.id();
    let added = child_node.clone();
    let done = Cell::new(false);
    MockHost::method(&spawner, Virtual::Ready, move |host, _| {
        host.log.push("spawner.ready".into());
        if !done.replace(true) {
            host.add(&shared, id, added.id())?;
            host.log.push("added".into());
        }
        Ok(Arg::None)
    });
    node::bind(&world.shared, &mut world.host, spawner_node.id(), &spawner);
    let root = world.root.clone();
    world.add(&root, &spawner_node).unwrap();
    world.run();
    drop((child, child_node));
    assert_eq!(
        world.host.take_log(),
        [
            "spawner.ready",
            "child.ready",
            "added",
            "child.exit",
            "spawner.exit"
        ]
    );
}

#[test]
fn queued_nodes_leave_at_the_end_of_the_step_and_can_come_back() {
    let mut world = World::new(3);
    let (object, child) = world.node("child");
    let root = world.root.clone();
    world.add(&root, &child).unwrap();
    let shared = world.shared.clone();
    let (id, root_id) = (child.id(), root.id());
    let step = Cell::new(0);
    MockHost::method(&object, Virtual::Update, move |host, _| {
        step.set(step.get() + 1);
        node::queue_free(&shared, id);
        host.log.push(format!(
            "update {} inside {}",
            step.get(),
            node::is_inside_tree(&shared, id)
        ));
        let engine = shared.clone();
        time::after(
            &shared,
            0.0,
            MockHost::function("back", move |host, _| {
                host.log.push("again".into());
                host.add(&engine, root_id, id)?;
                Ok(Arg::None)
            }),
        )
        .unwrap();
        Ok(Arg::None)
    });
    node::bind(&world.shared, &mut world.host, child.id(), &object);
    world.run();
    // It was made ready before, so `ready` does not run twice.
    assert_eq!(
        world.host.take_log(),
        [
            "child.ready",
            "update 1 inside true",
            "child.exit",
            "again",
            "update 2 inside true",
            "child.exit",
            "again",
            "update 3 inside true",
            "child.exit",
        ]
    );
    assert!(MockHost::kept(&object).is_empty());
}

#[test]
fn a_node_lives_as_long_as_something_holds_it() {
    let mut world = World::new(1);
    let count = node::count(&world.shared);
    for _ in 0..1000 {
        let (object, handle) = world.node("temporary");
        drop((object, handle));
        node::collect(&world.shared);
    }
    assert_eq!(node::count(&world.shared), count);

    // A vector that views a node keeps it.
    let object = MockHost::object("flat");
    let handle = world.host.node(&world.shared, &object, te_scene::Node2D);
    let view = VecRef::Node {
        node: handle.clone(),
        field: Field::Position,
    };
    let id = handle.id();
    drop((object, handle));
    node::collect(&world.shared);
    assert_eq!(node::count(&world.shared), count + 1);
    view.set_component(&world.shared, 0, 5.0).unwrap();
    assert_eq!(
        view.get(&world.shared),
        Ok(Vector::V2(DVec2::new(5.0, 0.0)))
    );
    assert_eq!(
        node::vector(&world.shared, id, Field::Position),
        Ok(Vector::V2(DVec2::new(5.0, 0.0)))
    );
    drop(view);
    node::collect(&world.shared);
    assert_eq!(node::count(&world.shared), count);
}

#[test]
fn vector_properties() {
    let mut world = World::new(1);
    let parent = MockHost::object("parent");
    let parent = world.host.node(&world.shared, &parent, te_scene::Node3D);
    let child = MockHost::object("child");
    let child = world.host.node(&world.shared, &child, te_scene::Node3D);
    world.add(&parent, &child).unwrap();
    let shared = &world.shared;
    let v3 = |x, y, z| Vector::V3(DVec3::new(x, y, z));
    node::set_vector(shared, parent.id(), Field::Position, v3(1.0, 0.0, 0.0)).unwrap();
    node::set_vector(shared, child.id(), Field::GlobalPosition, v3(3.0, 0.0, 0.0)).unwrap();
    assert_eq!(
        node::vector(shared, child.id(), Field::Position),
        Ok(v3(2.0, 0.0, 0.0))
    );
    node::set_vector(shared, child.id(), Field::Rotation, v3(0.0, 1.0, 0.0)).unwrap();
    assert_eq!(
        node::vector(shared, child.id(), Field::Rotation),
        Ok(v3(0.0, 1.0, 0.0))
    );
    let flat = Vector::V2(DVec2::ONE);
    let error = node::set_vector(shared, child.id(), Field::Scale, flat).unwrap_err();
    assert_eq!(error.message, "scale must be a vec3, not a vec2");
    let error = node::vector(shared, world.root.id(), Field::Position).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Type);
    let own = VecRef::owned(flat);
    assert!(own.set(shared, v3(0.0, 0.0, 0.0)).is_err());
    assert_eq!(own.target_key(), None);
}

#[test]
fn finding_nodes() {
    let mut world = World::new(1);
    let (player_object, player) = world.node("player");
    let (_hand_object, hand) = world.node("hand");
    let (_sword_object, sword) = world.node("sword");
    let root = world.root.clone();
    world.add(&root, &player).unwrap();
    world.add(&player, &hand).unwrap();
    world.add(&hand, &sword).unwrap();
    node::add_to_group(&world.shared, sword.id(), "weapons");
    let (shared, host) = (&world.shared, &mut world.host);
    let found = |o: Option<Obj>| o.map(|o| te_api::mock::mock(&o).name.clone());
    assert_eq!(
        found(node::find(shared, host, root.id(), "sword")).as_deref(),
        Some("sword")
    );
    assert_eq!(
        found(node::find(shared, host, root.id(), "player/hand")).as_deref(),
        Some("hand")
    );
    assert_eq!(
        found(node::find(shared, host, root.id(), "player/sword")),
        None
    );
    assert_eq!(
        found(node::parent(shared, host, hand.id())).as_deref(),
        Some("player")
    );
    assert_eq!(found(node::parent(shared, host, root.id())), None);
    let below = node::descendants(shared, host, root.id());
    let children = node::children(shared, host, player.id());
    assert_eq!(world.names(&below), ["player", "hand", "sword"]);
    assert_eq!(world.names(&children), ["hand"]);
    // Groups only answer with running nodes.
    assert!(node::group(&world.shared, &mut world.host, "weapons").is_empty());
    assert_eq!(node::name(&world.shared, sword.id()), "sword");
    node::set_name(&world.shared, sword.id(), "axe");
    assert_eq!(node::name(&world.shared, sword.id()), "axe");
    drop(player_object);
    let shared = world.shared.clone();
    let update = MockHost::object("watcher");
    MockHost::method(&update, Virtual::Update, move |host, _| {
        let weapons = node::group(&shared, host, "weapons");
        // Below the app's root, which is the tree's child: `parent` stops there.
        host.log.push(format!("{} weapons", weapons.len()));
        Ok(Arg::None)
    });
    let watcher = world.host.node(&world.shared, &update, te_scene::Plain);
    world.add(&root, &watcher).unwrap();
    world.run();
    assert!(world.host.log.contains(&"1 weapons".to_string()));
}

#[test]
fn draw_goes_by_z_and_skips_what_is_hidden() {
    let mut launch = headless(1);
    launch.options.frames = Some(1);
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let root_object = MockHost::object("root");
    let root = host.node(&shared, &root_object, te_scene::Plain);
    let app = app::new_app(&shared, root.id(), RunArgs::default());
    let mut handles = Vec::new();
    for name in ["front", "back", "hidden", "middle"] {
        let object = MockHost::object(name);
        MockHost::log_methods(&object, &[Virtual::Draw]);
        let handle = host.node(&shared, &object, te_scene::Node2D);
        host.add(&shared, root.id(), handle.id()).unwrap();
        handles.push(handle);
    }
    // Scripts reach `z` through the node; the kinds are te-scene's.
    for (at, z) in [(0, 2.0), (1, -1.0), (3, 1.0)] {
        node::set_z(&shared, handles[at].id(), z).unwrap();
    }
    node::set_visible(&shared, handles[2].id(), false);
    session::run_app(&shared, &mut host, app, root_object).unwrap();
    assert_eq!(host.take_log(), ["back.draw", "middle.draw", "front.draw"]);
}

#[test]
fn a_method_an_object_got_before_being_added_is_called() {
    let mut world = World::new(1);
    let object = MockHost::object("late");
    let handle = world.host.node(&world.shared, &object, te_scene::Plain);
    // Set after the node was made, as `__init__` or the program may do.
    MockHost::log_methods(&object, &[Virtual::Update]);
    let root = world.root.clone();
    world.add(&root, &handle).unwrap();
    world.run();
    assert_eq!(world.host.take_log(), ["late.update"]);
}
