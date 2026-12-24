//! The node tree, signals, groups, pause, timers, coroutines and the physics of nodes.

use std::cell::RefCell;
use std::rc::Rc;

use te_scene::{
    Area, Behavior, Body, BodyKind, Camera3D, DVec2, DVec3, Event, Input, Node2D, Node3D, NodeId,
    Plain, Shape, Signal, Stage, Step, Timer, Tree, TreeError, TreeEvent, view_camera,
};
use te_term::{Key, KeyEvent};

const DT: f64 = 1.0 / 60.0;

type Log = Rc<RefCell<Vec<String>>>;

fn note(log: &Log, text: impl Into<String>) {
    log.borrow_mut().push(text.into());
}

fn take(log: &Log) -> Vec<String> {
    std::mem::take(&mut log.borrow_mut())
}

fn steps(stage: &mut Stage, count: u32) {
    let input = Input::new();
    for _ in 0..count {
        stage.step(&input, DT);
    }
}

/// Writes down every virtual method that runs.
struct Probe(Log);

impl Behavior for Probe {
    fn ready(&mut self, stage: &mut Stage, node: NodeId) {
        note(&self.0, format!("ready {}", stage.tree.name(node)));
    }

    fn fixed_update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, _: f64) {
        note(&self.0, format!("fixed {}", stage.tree.name(node)));
    }

    fn update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, _: f64) {
        note(&self.0, format!("update {}", stage.tree.name(node)));
    }

    fn exit(&mut self, stage: &mut Stage, node: NodeId) {
        note(&self.0, format!("exit {}", stage.tree.name(node)));
    }
}

#[test]
fn nodes_are_added_found_and_removed() {
    let mut tree = Tree::new();
    let player = tree.spawn(tree.root(), "Player", Node2D);
    let weapon = tree.spawn(player, "Weapon", Node2D);
    let tip = tree.spawn(weapon, "Tip", Plain);
    let other = tree.spawn(tree.root(), "Weapon", Plain);
    assert_eq!(tree.find(tree.root(), "Player/Weapon"), Some(weapon));
    assert_eq!(tree.find(tree.root(), "Player/Weapon/Tip"), Some(tip));
    assert_eq!(tree.find(tree.root(), "Player/Tip"), None);
    // A bare name is searched level by level.
    assert_eq!(tree.find(tree.root(), "Weapon"), Some(other));
    assert_eq!(tree.find(tree.root(), "Tip"), Some(tip));
    assert_eq!(tree.find(tree.root(), "Nobody"), None);
    assert_eq!(tree.find(weapon, "../Weapon"), Some(weapon));
    assert_eq!(tree.find_all::<Node2D>(tree.root()), [player, weapon]);

    assert_eq!(tree.add(weapon, player), Err(TreeError::HasParent));
    tree.remove(tree.root(), player).unwrap();
    assert_eq!(tree.add(tip, player), Err(TreeError::Cycle));
    assert_eq!(tree.add(player, player), Err(TreeError::Cycle));
    assert_eq!(tree.add(player, tree.root()), Err(TreeError::Cycle));
    assert_eq!(tree.remove(player, tip), Err(TreeError::NotAChild));
    assert!(!tree.is_inside_tree(tip));
    tree.add(other, player).unwrap();
    assert!(tree.is_inside_tree(tip));
}

#[test]
fn a_freed_identifier_never_points_at_another_node() {
    let mut tree = Tree::new();
    let first = tree.spawn(tree.root(), "first", Plain);
    let child = tree.spawn(first, "child", Plain);
    tree.free(first);
    assert!(!tree.contains(first) && !tree.contains(child));
    let second = tree.spawn(tree.root(), "second", Plain);
    let third = tree.spawn(tree.root(), "third", Plain);
    assert!(second != first && second != child && third != first && third != child);
    assert_eq!(tree.name(first), "");
    assert_eq!(tree.add(first, second), Err(TreeError::Freed));
    assert_eq!(NodeId::from_bits(second.to_bits()), second);
    // Releasing one node leaves its children loose.
    let below = tree.spawn(third, "below", Plain);
    tree.release(third);
    assert!(tree.contains(below) && tree.parent(below).is_none() && !tree.is_inside_tree(below));
    // The root stays.
    tree.free(tree.root());
    tree.release(tree.root());
    tree.queue_free(tree.root());
    assert!(tree.contains(tree.root()));
}

#[test]
fn ready_and_exit_run_children_first_and_ready_only_once() {
    let mut tree = Tree::new();
    let parent = tree.create("parent", Plain);
    let child = tree.spawn(parent, "child", Plain);
    assert_eq!(tree.take_events(), []);
    tree.add(tree.root(), parent).unwrap();
    assert_eq!(
        tree.take_events(),
        [TreeEvent::Ready(child), TreeEvent::Ready(parent)]
    );
    tree.remove(tree.root(), parent).unwrap();
    assert_eq!(
        tree.take_events(),
        [TreeEvent::Exit(child), TreeEvent::Exit(parent)]
    );
    tree.add(tree.root(), parent).unwrap();
    assert_eq!(tree.take_events(), []);
}

#[test]
fn virtual_methods_run_in_order_and_pause_stops_a_subtree() {
    let log = Log::default();
    let mut stage = Stage::default();
    let a = stage.add_root("a", Plain);
    let b = stage.add(a, "b", Plain);
    let c = stage.add_root("c", Plain);
    for node in [a, b, c] {
        stage.attach(node, Probe(log.clone()));
    }
    steps(&mut stage, 1);
    assert_eq!(
        take(&log),
        [
            "ready a", "ready b", "ready c", "fixed a", "fixed b", "fixed c", "update a",
            "update b", "update c"
        ]
    );
    stage.tree.set_paused(a, true);
    assert!(stage.tree.is_paused(b));
    steps(&mut stage, 1);
    assert_eq!(take(&log), ["fixed c", "update c"]);
    stage.tree.set_paused(a, false);
    stage.tree.queue_free(a);
    assert!(stage.tree.is_queued(a) && stage.tree.contains(a));
    steps(&mut stage, 1);
    assert_eq!(
        take(&log),
        [
            "fixed a", "fixed b", "fixed c", "update a", "update b", "update c", "exit b", "exit a"
        ]
    );
    assert!(!stage.tree.contains(a) && !stage.tree.contains(b));
    stage.paused = true;
    steps(&mut stage, 1);
    assert!(take(&log).is_empty());
}

#[test]
fn groups_hold_the_running_nodes() {
    let mut tree = Tree::new();
    let a = tree.spawn(tree.root(), "a", Plain);
    let b = tree.create("b", Plain);
    for node in [a, b, a] {
        tree.add_to_group(node, "enemies");
    }
    assert!(tree.is_in_group(b, "enemies"));
    assert_eq!(tree.group("enemies"), [a]);
    tree.add(tree.root(), b).unwrap();
    assert_eq!(tree.group("enemies"), [a, b]);
    tree.remove_from_group(a, "enemies");
    assert_eq!(tree.group("enemies"), [b]);
    tree.free(b);
    assert_eq!(tree.group("enemies"), []);
    assert_eq!(tree.group("nobody"), []);
}

#[test]
fn a_signal_keeps_its_connections_in_order_and_once() {
    let mut signal = Signal::new();
    assert!(signal.connect("a"));
    assert!(signal.connect("b"));
    assert!(!signal.connect("a"));
    assert_eq!(signal.slots(), ["a", "b"]);
    assert!(signal.disconnect(&"a"));
    assert!(!signal.disconnect(&"a"));
    assert_eq!(signal.len(), 1);
}

#[test]
fn signals_call_handlers_and_wake_coroutines() {
    let log = Log::default();
    let mut stage = Stage::default();
    let door = stage.add_root("door", Plain);
    let out = log.clone();
    let first = stage.connect(door, "opened", move |stage, from, _| {
        note(&out, format!("first {}", stage.tree.name(from)));
    });
    let out = log.clone();
    stage.connect(door, "opened", move |stage, from, _| {
        note(&out, "second");
        // Emitting from inside a handler does not enter it again.
        stage.emit(from, "opened", None);
    });
    let out = log.clone();
    let mut waiting = false;
    let task = stage.spawn(move |stage, other| {
        if waiting {
            note(&out, format!("woken {}", other == Some(door)));
            return Step::Done;
        }
        waiting = true;
        stage.wait_for(door, "opened")
    });
    steps(&mut stage, 1);
    stage.emit(door, "opened", Some(door));
    assert_eq!(take(&log), ["first door", "second", "first door"]);
    steps(&mut stage, 1);
    assert_eq!(take(&log), ["woken true"]);
    assert!(!stage.is_running(task));
    assert!(stage.disconnect(&first));
    stage.emit(door, "opened", None);
    assert_eq!(take(&log), ["second"]);
    stage.tree.queue_free(door);
    steps(&mut stage, 1);
    stage.emit(door, "opened", None);
    assert!(take(&log).is_empty());
}

#[test]
fn timers_coroutines_and_timer_nodes_keep_game_time() {
    let log = Log::default();
    let mut stage = Stage::default();
    let out = log.clone();
    stage.after(0.5, move |stage| {
        note(&out, format!("after {:.2}", stage.time))
    });
    let out = log.clone();
    let mut seconds = 0;
    let task = stage.spawn(move |stage, _| {
        note(&out, format!("tick {seconds} at {:.2}", stage.time));
        seconds += 1;
        Step::seconds(1.0)
    });
    let mut node = Timer::new(0.25, false);
    node.start();
    let timer = stage.add_root("timer", node);
    let out = log.clone();
    stage.connect(timer, "timeout", move |_, _, _| note(&out, "timeout"));
    steps(&mut stage, 63);
    assert_eq!(
        take(&log),
        [
            "tick 0 at 0.02",
            "timeout",
            "after 0.50",
            "timeout",
            "timeout",
            "timeout",
            "tick 1 at 1.02"
        ]
    );
    stage.cancel(task);
    stage.tree.get_mut::<Timer>(timer).unwrap().stop();
    steps(&mut stage, 120);
    assert!(take(&log).is_empty());
}

#[test]
fn until_is_asked_each_step() {
    let log = Log::default();
    let mut stage = Stage::default();
    let out = log.clone();
    let mut asked = false;
    stage.spawn(move |_, _| {
        if asked {
            note(&out, "open");
            return Step::Done;
        }
        asked = true;
        Step::until(|stage| stage.time > 0.099)
    });
    steps(&mut stage, 5);
    assert!(take(&log).is_empty());
    steps(&mut stage, 1);
    assert_eq!(take(&log), ["open"]);
}

#[test]
fn transforms_add_up_through_plain_nodes() {
    let mut tree = Tree::new();
    let car = tree.spawn(tree.root(), "car", Node2D);
    let folder = tree.spawn(car, "folder", Plain);
    let wheel = tree.spawn(folder, "wheel", Node2D);
    let t = tree.transform2_mut(car).unwrap();
    t.position = DVec2::new(10.0, 0.0);
    t.rotation = std::f64::consts::FRAC_PI_2;
    t.scale = DVec2::splat(2.0);
    tree.transform2_mut(wheel).unwrap().position = DVec2::new(3.0, 0.0);
    assert!((tree.global_position2(wheel) - DVec2::new(10.0, 6.0)).length() < 1.0e-9);
    tree.set_global_position2(wheel, DVec2::new(10.0, 10.0));
    assert!((tree.transform2(wheel).unwrap().position - DVec2::new(5.0, 0.0)).length() < 1.0e-9);

    let turret = tree.spawn(tree.root(), "turret", Node3D);
    let barrel = tree.spawn(turret, "barrel", Node3D);
    tree.transform3_mut(barrel).unwrap().position = DVec3::new(0.0, 0.0, -2.0);
    tree.look_at(turret, DVec3::new(5.0, 0.0, 0.0));
    assert!((tree.forward(turret) - DVec3::X).length() < 1.0e-9);
    assert!((tree.global_position3(barrel) - DVec3::new(2.0, 0.0, 0.0)).length() < 1.0e-9);
    assert!((tree.right(turret) - DVec3::Z).length() < 1.0e-9);
}

#[test]
fn an_area_reports_bodies_coming_and_going_and_a_dynamic_body_falls() {
    let log = Log::default();
    let mut stage = Stage::default();
    let floor = stage.add_root(
        "floor",
        Body::new_2d(Shape::rect(200.0, 10.0), BodyKind::Static),
    );
    stage.tree.transform2_mut(floor).unwrap().position = DVec2::new(0.0, 105.0);
    let mut ball = Body::new_2d(Shape::circle(5.0), BodyKind::Dynamic);
    ball.layer = 0b10;
    let ball = stage.add_root("ball", ball);
    let mut zone = Area::new_2d(Shape::rect(20.0, 20.0));
    zone.mask = 0b10;
    let zone = stage.add_root("zone", zone);
    stage.tree.transform2_mut(zone).unwrap().position = DVec2::new(0.0, 50.0);
    for signal in ["body_entered", "body_exited"] {
        let out = log.clone();
        stage.connect(zone, signal, move |stage, _, body| {
            let name = stage.tree.name(body.expect("a body"));
            note(&out, format!("{signal} {name}"));
        });
    }
    steps(&mut stage, 120);
    assert_eq!(take(&log), ["body_entered ball", "body_exited ball"]);
    let body = stage.tree.get::<Body>(ball).unwrap();
    assert!(body.on_floor, "{body:?}");
    assert!((stage.tree.global_position2(ball).y - 94.99).abs() < 0.01);
    // A ray sees the bodies, not the areas; a freed body is gone from the world.
    let down = stage.space.raycast_2d(
        &stage.tree,
        DVec2::new(0.0, 0.0),
        DVec2::Y,
        500.0,
        u32::MAX,
        None,
    );
    assert_eq!(down.and_then(|hit| hit.node), Some(ball));
    stage.tree.queue_free(ball);
    steps(&mut stage, 1);
    let down = stage.space.raycast_2d(
        &stage.tree,
        DVec2::new(0.0, 0.0),
        DVec2::Y,
        500.0,
        u32::MAX,
        None,
    );
    assert_eq!(down.and_then(|hit| hit.node), Some(floor));
}

#[test]
fn an_area_reports_a_body_freed_inside_it() {
    let log = Log::default();
    let mut stage = Stage::default();
    let body = stage.add_root("coin", Body::new_3d(Shape::sphere(1.0), BodyKind::Static));
    let zone = stage.add_root("zone", Area::new_3d(Shape::sphere(1.0)));
    for signal in ["body_entered", "body_exited"] {
        let out = log.clone();
        stage.connect(zone, signal, move |_, _, _| note(&out, signal));
    }
    steps(&mut stage, 2);
    stage.tree.queue_free(body);
    steps(&mut stage, 2);
    assert_eq!(take(&log), ["body_entered", "body_exited"]);
}

#[test]
fn colliders_follow_their_parents_their_properties_and_the_tree() {
    let mut stage = Stage::default();
    let cart = stage.add_root("cart", Node2D);
    let load = stage.add(
        cart,
        "load",
        Body::new_2d(Shape::rect(10.0, 10.0), BodyKind::Static),
    );
    let hit = |stage: &mut Stage| {
        let found =
            stage
                .space
                .raycast_2d(&stage.tree, DVec2::ZERO, DVec2::X, 1000.0, u32::MAX, None);
        found.map(|hit| hit.distance)
    };
    stage.tree.transform2_mut(cart).unwrap().position = DVec2::new(100.0, 0.0);
    assert_eq!(hit(&mut stage), Some(95.0));
    stage.tree.transform2_mut(cart).unwrap().position = DVec2::new(200.0, 0.0);
    assert_eq!(hit(&mut stage), Some(195.0));
    stage.tree.get_mut::<Body>(load).unwrap().shape = Shape::rect(50.0, 10.0);
    assert_eq!(hit(&mut stage), Some(175.0));
    stage.tree.get_mut::<Body>(load).unwrap().layer = 0;
    assert_eq!(hit(&mut stage), None);
    stage.tree.get_mut::<Body>(load).unwrap().layer = 1;
    stage.tree.remove(stage.tree.root(), cart).unwrap();
    assert_eq!(hit(&mut stage), None);
    stage.tree.add(stage.tree.root(), cart).unwrap();
    assert_eq!(hit(&mut stage), Some(175.0));
}

#[test]
fn a_paused_body_stays_in_the_air_and_a_timer_can_cancel_another() {
    let log = Log::default();
    let mut stage = Stage::default();
    let ball = stage.add_root("ball", Body::new_3d(Shape::sphere(1.0), BodyKind::Dynamic));
    stage.tree.set_paused(ball, true);
    let second = Rc::new(RefCell::new(None));
    let (out, other) = (log.clone(), second.clone());
    stage.after(0.0, move |stage| {
        note(&out, "first");
        if let Some(timer) = *other.borrow() {
            stage.cancel_timer(timer);
        }
    });
    let out = log.clone();
    *second.borrow_mut() = Some(stage.after(0.0, move |_| note(&out, "second")));
    steps(&mut stage, 30);
    assert_eq!(take(&log), ["first"]);
    assert_eq!(stage.tree.global_position3(ball), DVec3::ZERO);
    stage.tree.set_paused(ball, false);
    steps(&mut stage, 30);
    assert!(stage.tree.global_position3(ball).y < -1.0);
}

#[test]
fn input_reaches_the_top_node_first_until_one_consumes_it() {
    struct Listener(Log, bool);
    impl Behavior for Listener {
        fn input(&mut self, stage: &mut Stage, node: NodeId, _: &Event) -> bool {
            note(&self.0, stage.tree.name(node));
            self.1
        }
    }
    let log = Log::default();
    let mut stage = Stage::default();
    for (name, consumes) in [("back", false), ("middle", true), ("front", false)] {
        let node = stage.add_root(name, Plain);
        stage.attach(node, Listener(log.clone(), consumes));
    }
    let event = Event::Key(KeyEvent::press(Key::Char('a')));
    assert!(stage.event(&event));
    assert_eq!(take(&log), ["front", "middle"]);
    stage.paused = true;
    assert!(!stage.event(&event));
    assert!(take(&log).is_empty());
}

#[test]
fn a_camera_node_turns_a_pixel_into_a_ray() {
    let mut tree = Tree::new();
    let holder = tree.spawn(tree.root(), "holder", Node3D);
    tree.transform3_mut(holder).unwrap().position = DVec3::new(0.0, 2.0, 0.0);
    let eye = tree.spawn(holder, "eye", Camera3D::default());
    tree.look_at(eye, DVec3::new(10.0, 2.0, 0.0));
    let camera = view_camera(&tree, eye).expect("a camera");
    assert!(view_camera(&tree, holder).is_none());
    let ray = camera.screen_to_ray(40.0, 20.0, te_3d::Viewport::new(80, 40, 1.0));
    assert!(
        (ray.direction - te_3d::Vec3::X).length() < 1.0e-6,
        "{ray:?}"
    );
    assert!((ray.origin - te_3d::Vec3::new(0.0, 2.0, 0.0)).length() < 1.0e-6);
}

/// Does something once, in its first update.
struct Meddler<F: FnMut(&mut Stage, NodeId)>(F, bool);

impl<F: FnMut(&mut Stage, NodeId) + 'static> Behavior for Meddler<F> {
    fn update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, _: f64) {
        if !std::mem::replace(&mut self.1, true) {
            (self.0)(stage, node);
        }
    }
}

#[test]
fn a_node_freed_removed_or_paused_during_a_frame_does_not_run_and_still_exits() {
    type Meddle = fn(&mut Stage, NodeId);
    let cases: [(Meddle, &[&str]); 3] = [
        (|stage, other| stage.tree.free(other), &["exit "]),
        (
            |stage, other| stage.tree.remove(stage.tree.root(), other).unwrap(),
            &["exit b"],
        ),
        (|stage, other| stage.tree.set_paused(other, true), &[]),
    ];
    for (meddle, expected) in cases {
        let log = Log::default();
        let mut stage = Stage::default();
        let a = stage.add_root("a", Plain);
        let b = stage.add_root("b", Plain);
        stage.attach(a, Meddler(move |stage, _| meddle(stage, b), false));
        stage.attach(b, Probe(log.clone()));
        steps(&mut stage, 1);
        // `b` was ready and had its fixed update before `a` acted.
        let mut ran = vec!["ready b".to_owned(), "fixed b".to_owned()];
        ran.extend(expected.iter().map(|&s| s.to_owned()));
        assert_eq!(take(&log), ran);
    }
}

#[test]
fn a_node_that_frees_itself_still_exits_and_one_freed_before_ready_never_runs() {
    let log = Log::default();
    let mut stage = Stage::default();

    struct Gone(Log);
    impl Behavior for Gone {
        fn update(&mut self, stage: &mut Stage, node: NodeId, _: &Input, _: f64) {
            note(&self.0, "update");
            stage.tree.free(node);
        }
        fn exit(&mut self, _: &mut Stage, _: NodeId) {
            note(&self.0, "exit");
        }
    }
    let node = stage.add_root("gone", Plain);
    stage.attach(node, Gone(log.clone()));
    steps(&mut stage, 3);
    assert_eq!(take(&log), ["update", "exit"]);

    let early = stage.add_root("early", Plain);
    stage.attach(early, Probe(log.clone()));
    stage.tree.free(early);
    steps(&mut stage, 3);
    assert!(take(&log).is_empty());
}

#[test]
fn runaway_signals_are_cut_off() {
    // Twelve handlers that each emit again: factorial without a limit.
    let mut stage = Stage::default();
    let node = stage.add_root("node", Plain);
    let calls = Rc::new(std::cell::Cell::new(0u32));
    for _ in 0..12 {
        let calls = calls.clone();
        stage.connect(node, "hit", move |stage, node, _| {
            calls.set(calls.get() + 1);
            stage.emit(node, "hit", None);
        });
    }
    stage.emit(node, "hit", None);
    assert_eq!(calls.get(), 100_000);
    // The next emission starts afresh.
    calls.set(0);
    stage.emit(node, "hit", None);
    assert_eq!(calls.get(), 100_000);

    // A long chain of nodes, each answering the one before: no stack overflow.
    let mut stage = Stage::default();
    let nodes: Vec<NodeId> = (0..100_000)
        .map(|_| stage.tree.create("link", Plain))
        .collect();
    let calls = Rc::new(std::cell::Cell::new(0u32));
    for pair in nodes.windows(2) {
        let (calls, next) = (calls.clone(), pair[1]);
        stage.connect(pair[0], "hit", move |stage, _, _| {
            calls.set(calls.get() + 1);
            stage.emit(next, "hit", None);
        });
    }
    stage.emit(nodes[0], "hit", None);
    assert_eq!(calls.get(), 128);
}

#[test]
fn the_basis_turns_a_direction_of_a_node_into_one_of_the_world() {
    let mut tree = Tree::new();
    let node = tree.spawn(tree.root(), "node", Node3D);
    tree.transform3_mut(node).unwrap().set_rotation(DVec3::new(
        0.0,
        std::f64::consts::FRAC_PI_2,
        0.0,
    ));
    // Turned a quarter to the left: its forward is -X and its right is -Z.
    let ahead = tree.basis(node) * DVec3::new(0.0, 0.0, -1.0);
    assert!(ahead.abs_diff_eq(DVec3::NEG_X, 1.0e-9), "{ahead}");
    let side = tree.basis(node) * DVec3::X;
    assert!(side.abs_diff_eq(DVec3::NEG_Z, 1.0e-9), "{side}");
}

#[test]
fn a_node_spawned_by_a_handler_is_ready_before_its_first_frame_method() {
    let log = Log::default();
    let mut stage = Stage::default();
    let area = stage.add_root("area", Area::new_2d(Shape::rect(10.0, 10.0)));
    let body = Body::new_2d(Shape::rect(4.0, 4.0), BodyKind::Static);
    stage.add_root("body", body);
    let timer = stage.add_root("timer", Timer::new(DT, true));
    stage.tree.get_mut::<Timer>(timer).unwrap().start();
    for (emitter, signal, name) in [(area, "body_entered", "a"), (timer, "timeout", "t")] {
        let log = log.clone();
        stage.connect(emitter, signal, move |stage, _, _| {
            let node = stage.add_root(name, Node2D);
            stage.attach(node, Probe(log.clone()));
        });
    }
    steps(&mut stage, 3);
    let ran = take(&log);
    for name in ["a", "t"] {
        let first = ran.iter().find(|line| line.ends_with(&format!(" {name}")));
        assert_eq!(first, Some(&format!("ready {name}")), "{ran:?}");
    }
}

#[test]
fn a_coroutine_waiting_for_a_freed_node_ends_and_one_already_woken_goes_on() {
    let mut stage = Stage::default();
    let held = Rc::new(());
    let (mut tasks, mut heard) = (Vec::new(), Vec::new());
    for emits in [false, true] {
        let node = stage.add_root("node", Node2D);
        let (keep, done) = (held.clone(), Rc::new(RefCell::new(false)));
        heard.push(done.clone());
        let mut waited = false;
        tasks.push(stage.spawn(move |stage, _| {
            let _keep = &keep;
            if !waited {
                waited = true;
                return stage.wait_for(node, "hit");
            }
            *done.borrow_mut() = true;
            Step::Done
        }));
        steps(&mut stage, 1);
        if emits {
            stage.emit(node, "hit", None);
        }
        stage.tree.queue_free(node);
        steps(&mut stage, 2);
    }
    assert!(!stage.is_running(tasks[0]) && !stage.is_running(tasks[1]));
    assert_eq!(Rc::strong_count(&held), 1);
    assert!(!*heard[0].borrow() && *heard[1].borrow());
}

#[test]
fn a_freed_node_calls_no_more_handlers() {
    let mut stage = Stage::default();
    let area = stage.add_root("area", Area::new_2d(Shape::rect(100.0, 100.0)));
    for name in ["first", "second"] {
        let body = Body::new_2d(Shape::rect(4.0, 4.0), BodyKind::Static);
        stage.add_root(name, body);
    }
    let log = Log::default();
    for handler in ["frees", "after"] {
        let log = log.clone();
        stage.connect(area, "body_entered", move |stage, area, _| {
            note(&log, handler);
            stage.tree.free(area);
        });
    }
    steps(&mut stage, 2);
    assert_eq!(take(&log), ["frees"]);

    let node = stage.add_root("node", Node2D);
    let heard = log.clone();
    stage.connect(node, "hit", move |_, _, _| note(&heard, "hit"));
    stage.tree.free(node);
    stage.emit(node, "hit", None);
    assert!(take(&log).is_empty());
}

#[test]
fn siblings_added_together_are_ready_in_their_order_and_after_their_children() {
    let mut tree = Tree::new();
    let level = tree.create("level", Plain);
    let map = tree.spawn(level, "map", Plain);
    let tile = tree.spawn(map, "tile", Plain);
    let player = tree.spawn(level, "player", Plain);
    tree.add(tree.root(), level).unwrap();
    let order = [tile, map, player, level].map(TreeEvent::Ready);
    assert_eq!(tree.take_events(), order);
}

#[test]
fn a_node_that_leaves_before_its_ready_gets_neither_ready_nor_exit() {
    let mut tree = Tree::new();
    let level = tree.create("level", Plain);
    let a = tree.spawn(level, "a", Plain);
    let b = tree.spawn(level, "b", Plain);
    tree.add(tree.root(), level).unwrap();
    assert_eq!(
        tree.take_pending_events(),
        [a, b, level].map(TreeEvent::Ready)
    );
    assert!(tree.start_ready(a));
    assert!(!tree.start_ready(a), "once");
    // What `a` did in its `ready`.
    tree.remove(level, b).unwrap();
    assert!(!tree.start_ready(b));
    assert_eq!(tree.take_pending_events(), []);
    // It is ready when it next enters.
    tree.add(level, b).unwrap();
    assert_eq!(tree.take_pending_events(), [TreeEvent::Ready(b)]);
    // Still queued when the node goes: the queue forgets it.
    tree.remove(level, b).unwrap();
    tree.add(level, b).unwrap();
    assert_eq!(tree.take_pending_events(), [TreeEvent::Ready(b)]);
}

/// Takes a node out in its `ready`, and writes down what it runs.
struct Remover(Log, Option<(NodeId, NodeId)>);

impl Behavior for Remover {
    fn ready(&mut self, stage: &mut Stage, node: NodeId) {
        self.0
            .borrow_mut()
            .push(format!("ready {}", stage.tree.name(node)));
        if let Some((parent, child)) = self.1 {
            stage.tree.remove(parent, child).unwrap();
        }
    }

    fn exit(&mut self, stage: &mut Stage, node: NodeId) {
        self.0
            .borrow_mut()
            .push(format!("exit {}", stage.tree.name(node)));
    }
}

#[test]
fn a_stage_runs_no_ready_for_a_node_that_an_earlier_one_took_out() {
    let log = Log::default();
    let mut stage = Stage::default();
    let a = stage.add_root("a", Plain);
    let b = stage.add_root("b", Plain);
    let root = stage.tree.root();
    stage.attach(a, Remover(log.clone(), Some((root, b))));
    stage.attach(b, Remover(log.clone(), None));
    steps(&mut stage, 2);
    assert_eq!(take(&log), ["ready a"]);
}
