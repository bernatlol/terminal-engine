//! Bodies, areas, shapes and queries, in 2D and 3D, as a script uses them.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::engine;
use te_api::config::RunArgs;
use te_api::image::{Image, SpriteSheet};
use te_api::math::{Field, Vector};
use te_api::mock::{MockHost, mock};
use te_api::node::{self, NodeHandle};
use te_api::node2d::{self, Kind2D};
use te_api::physics::{self, PhysicsClass, ShapeValue};
use te_api::session;
use te_api::{Arg, DVec2, DVec3, ErrorKind, Obj, Rgba, Shared, Virtual, app, time};

struct World {
    shared: Shared,
    host: MockHost,
    root_object: Obj,
    root: Rc<NodeHandle>,
    app: app::AppId,
}

fn v2(x: f64, y: f64) -> Vector {
    Vector::V2(DVec2::new(x, y))
}

fn v3(x: f64, y: f64, z: f64) -> Vector {
    Vector::V3(DVec3::new(x, y, z))
}

fn rect(w: f64, h: f64) -> ShapeValue {
    ShapeValue::rect(w, h).unwrap()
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

    fn adopt(&mut self, name: &str, handle: Rc<NodeHandle>) -> (Obj, Rc<NodeHandle>) {
        let object = MockHost::object(name);
        self.host.adopt(&self.shared, &object, handle.clone());
        self.host
            .add(&self.shared, self.root.id(), handle.id())
            .unwrap();
        (object, handle)
    }

    /// A body or area with a shape, at a place.
    fn solid(
        &mut self,
        class: PhysicsClass,
        name: &str,
        shape: ShapeValue,
        at: Vector,
    ) -> (Obj, Rc<NodeHandle>) {
        let handle = physics::create(&self.shared, class, class.name(), Some(name));
        physics::set_shape(&self.shared, handle.id(), Some(shape)).unwrap();
        node::set_vector(&self.shared, handle.id(), Field::Position, at).unwrap();
        self.adopt(name, handle)
    }

    /// Runs the window, calling `step` with the frame number in every logic step.
    fn during(&mut self, step: impl Fn(&mut MockHost, u64) + 'static) {
        let object = self.root_object.clone();
        let shared = self.shared.clone();
        MockHost::method(&object, Virtual::Update, move |host, _| {
            step(host, time::frame(&shared));
            Ok(Arg::None)
        });
        session::run_app(&self.shared, &mut self.host, self.app, object).unwrap();
    }
}

fn position(shared: &Shared, node: &NodeHandle) -> Vector {
    node::vector(shared, node.id(), Field::GlobalPosition).unwrap()
}

fn xy(shared: &Shared, node: &NodeHandle) -> DVec2 {
    match position(shared, node) {
        Vector::V2(v) => v,
        other => panic!("{other:?}"),
    }
}

fn velocity(shared: &Shared, node: &NodeHandle, v: Vector) {
    node::set_vector(shared, node.id(), Field::Velocity, v).unwrap();
}

fn names(objects: &[Obj]) -> Vec<String> {
    objects.iter().map(|o| mock(o).name.clone()).collect()
}

#[test]
fn a_body_slides_to_rest_on_floors_walls_and_ceilings() {
    let mut world = World::new(90);
    let shared = world.shared.clone();
    world.solid(
        PhysicsClass::Body,
        "floor",
        rect(200.0, 10.0),
        v2(0.0, 100.0),
    );
    world.solid(PhysicsClass::Body, "wall", rect(10.0, 200.0), v2(60.0, 0.0));
    let (_, player) = world.solid(
        PhysicsClass::Body,
        "player",
        rect(10.0, 10.0),
        v2(0.0, 50.0),
    );
    let (engine, p) = (shared.clone(), player.clone());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    world.during(move |_, frame| {
        // Fast enough to cross a wall or a floor in one step if it were moved in jumps.
        let v = if frame < 40 {
            v2(100.0, 40_000.0)
        } else {
            v2(100.0, -40_000.0)
        };
        velocity(&engine, &p, v);
        physics::move_and_slide(&engine, p.id()).unwrap();
        if frame == 39 || frame == 89 {
            log.borrow_mut().push((
                physics::on_floor(&engine, p.id()).unwrap(),
                physics::on_wall(&engine, p.id()).unwrap(),
                physics::on_ceiling(&engine, p.id()).unwrap(),
                xy(&engine, &p),
            ));
        }
    });
    let seen = seen.borrow();
    let (floor, wall, _, at) = seen[0];
    assert!(floor && wall, "{seen:?}");
    assert!(
        (at.y - 90.0).abs() < 0.1 && (at.x - 50.0).abs() < 0.1,
        "{at}"
    );
    let (floor, wall, _, at) = seen[1];
    // Past the top of the wall it goes on.
    assert!(!floor && !wall && at.y < -1000.0, "{seen:?}");
}

#[test]
fn layers_and_masks_say_what_is_met() {
    let mut world = World::new(30);
    let shared = world.shared.clone();
    let (_, ghost_floor) = world.solid(
        PhysicsClass::Body,
        "floor",
        rect(200.0, 10.0),
        v2(0.0, 40.0),
    );
    physics::set_layer(&shared, ghost_floor.id(), 0b10).unwrap();
    let (_, high) = world.solid(PhysicsClass::Body, "sees", rect(4.0, 4.0), v2(-20.0, 0.0));
    let (_, low) = world.solid(PhysicsClass::Body, "blind", rect(4.0, 4.0), v2(20.0, 0.0));
    physics::set_mask(&shared, high.id(), 0b11).unwrap();
    assert_eq!(physics::mask(&shared, high.id()).unwrap(), 3);
    assert_eq!(physics::layer(&shared, ghost_floor.id()).unwrap(), 2);
    let (engine, a, b) = (shared.clone(), high.clone(), low.clone());
    world.during(move |_, _| {
        for body in [&a, &b] {
            velocity(&engine, body, v2(0.0, 300.0));
            physics::move_and_slide(&engine, body.id()).unwrap();
        }
    });
    assert!(
        (xy(&shared, &high).y - 33.0).abs() < 0.1,
        "{}",
        xy(&shared, &high)
    );
    assert!(xy(&shared, &low).y > 100.0);
    for bad in [-1, 1 << 32, i64::MIN] {
        let refused = physics::set_mask(&shared, high.id(), bad);
        assert_eq!(refused.unwrap_err().kind, ErrorKind::Value);
    }
}

#[test]
fn bodies_land_on_tiles_and_dynamic_ones_fall_by_themselves() {
    let mut world = World::new(120);
    let shared = world.shared.clone();
    let map = node2d::create(&shared, Kind2D::TileMap, "TileMap", None);
    let (_, map) = world.adopt("map", map);
    let tiles = Image::new(8, 8, Rgba::WHITE).unwrap();
    let sheet = SpriteSheet::new(tiles, 8, 8).unwrap();
    node2d::set_tileset(&shared, map.id(), Some(sheet)).unwrap();
    node2d::set_solid_ids(&shared, map.id(), &[0]).unwrap();
    for x in -10..10 {
        node2d::set_tile(&shared, map.id(), x, 8, Some(0)).unwrap();
    }
    let (_, ball) = world.solid(
        PhysicsClass::Body,
        "ball",
        ShapeValue::circle(4.0).unwrap(),
        v2(0.0, 0.0),
    );
    physics::set_kind(&shared, ball.id(), "dynamic").unwrap();
    assert_eq!(physics::kind(&shared, ball.id()).unwrap(), "dynamic");
    assert_eq!(
        physics::set_kind(&shared, ball.id(), "rigid")
            .unwrap_err()
            .kind,
        ErrorKind::Value
    );
    let hits = Rc::new(RefCell::new(Vec::new()));
    let (seen, engine) = (hits.clone(), shared.clone());
    world.during(move |host, frame| {
        if frame == 100 {
            let down =
                physics::raycast(&engine, host, v2(20.0, 0.0), v2(0.0, 1.0), None, None, None)
                    .unwrap()
                    .unwrap();
            seen.borrow_mut().push((
                down.node.map(|n| mock(&n).name.clone()),
                down.point,
                down.normal,
                down.distance,
            ));
        }
    });
    // The top of the tiles is at 64, and the ball reaches 4 down.
    assert!(
        (xy(&shared, &ball).y - 60.0).abs() < 0.1,
        "{}",
        xy(&shared, &ball)
    );
    assert!(physics::on_floor(&shared, ball.id()).unwrap());
    assert_eq!(
        hits.borrow()[0],
        (Some("map".to_string()), v2(20.0, 64.0), v2(0.0, -1.0), 64.0)
    );
}

#[test]
fn areas_tell_who_comes_and_goes_and_keep_them_until_told() {
    let mut world = World::new(12);
    let shared = world.shared.clone();
    let (area_object, area) =
        world.solid(PhysicsClass::Area, "area", rect(20.0, 20.0), v2(0.0, 0.0));
    let (body_object, body) =
        world.solid(PhysicsClass::Body, "coin", rect(4.0, 4.0), v2(100.0, 0.0));
    let log = Rc::new(RefCell::new(Vec::new()));
    for signal in ["body_entered", "body_exited"] {
        let log = log.clone();
        let engine = shared.clone();
        MockHost::connect(&area_object, signal, move |_, args| {
            let who = match args {
                [Arg::Obj(o)] => mock(o).name.clone(),
                other => format!("{other:?}"),
            };
            log.borrow_mut()
                .push(format!("{signal} {who} at {}", time::frame(&engine)));
            Ok(Arg::None)
        });
    }
    let (engine, id) = (shared.clone(), body.id());
    // Only the engine holds them from here.
    let kept = body_object.clone();
    let frames = Rc::new(Cell::new(0));
    let count = frames.clone();
    world.during(move |_, frame| {
        count.set(frame);
        match frame {
            2 => node::set_vector(&engine, id, Field::Position, v2(0.0, 0.0)).unwrap(),
            5 => node::queue_free(&engine, id),
            _ => {}
        }
    });
    // The signals of the step after the move; the freed body is still given to `body_exited`.
    assert_eq!(
        *log.borrow(),
        ["body_entered coin at 3", "body_exited coin at 6"]
    );
    assert!(
        MockHost::kept(&area_object)
            .iter()
            .all(|name| name != "coin")
    );
    assert!(MockHost::kept(&kept).is_empty());
    drop((area, body));
}

#[test]
fn an_area_that_leaves_or_loses_its_shape_lets_go_of_what_was_in_it() {
    let mut world = World::new(16);
    let shared = world.shared.clone();
    let (area_object, area) =
        world.solid(PhysicsClass::Area, "area", rect(20.0, 20.0), v2(0.0, 0.0));
    let (body_object, body) = world.solid(PhysicsClass::Body, "coin", rect(4.0, 4.0), v2(0.0, 0.0));
    let log = Rc::new(RefCell::new(Vec::new()));
    for signal in ["body_entered", "body_exited"] {
        let log = log.clone();
        let engine = shared.clone();
        MockHost::connect(&area_object, signal, move |_, args| {
            let who = match args {
                [Arg::Obj(o)] => mock(o).name.clone(),
                other => format!("{other:?}"),
            };
            log.borrow_mut()
                .push(format!("{signal} {who} at {}", time::frame(&engine)));
            Ok(Arg::None)
        });
    }
    let (engine, root, id) = (shared.clone(), world.root.id(), area.id());
    let (watched, held) = (area_object.clone(), Rc::new(RefCell::new(Vec::new())));
    let seen = held.clone();
    world.during(move |host, frame| {
        match frame {
            3 => node::remove(&engine, host, root, id).unwrap(),
            7 => host.add(&engine, root, id).unwrap(),
            11 => physics::set_shape(&engine, id, None).unwrap(),
            _ => {}
        }
        if matches!(frame, 2 | 5 | 9 | 13) {
            let kept = MockHost::kept(&watched);
            seen.borrow_mut()
                .push(kept.iter().filter(|name| *name == "coin").count());
        }
    });
    assert_eq!(
        *log.borrow(),
        [
            "body_entered coin at 0",
            "body_exited coin at 4",
            "body_entered coin at 8",
            "body_exited coin at 12"
        ]
    );
    // Kept once while it is inside, and not at all after it left.
    assert_eq!(*held.borrow(), [1, 0, 1, 0]);
    drop((body_object, body));
}

#[test]
fn a_body_in_3d_stands_on_a_floor_and_rays_and_overlaps_find_it() {
    let mut world = World::new(90);
    let shared = world.shared.clone();
    let cuboid = |x, y, z| ShapeValue::cuboid(DVec3::new(x, y, z)).unwrap();
    world.solid(
        PhysicsClass::Body3D,
        "floor",
        cuboid(20.0, 1.0, 20.0),
        v3(0.0, -0.5, 0.0),
    );
    let (_, walker) = world.solid(
        PhysicsClass::Body3D,
        "walker",
        ShapeValue::capsule(0.4, 1.8).unwrap(),
        v3(0.0, 3.0, 0.0),
    );
    let (_, zone) = world.solid(
        PhysicsClass::Area3D,
        "zone",
        ShapeValue::sphere(2.0).unwrap(),
        v3(3.0, 1.0, 0.0),
    );
    let (engine, w) = (shared.clone(), walker.clone());
    let found = Rc::new(RefCell::new(Vec::new()));
    let log = found.clone();
    world.during(move |host, frame| {
        velocity(&engine, &w, v3(2.0, -5.0, 0.0));
        physics::move_and_slide(&engine, w.id()).unwrap();
        if frame != 89 {
            return;
        }
        let at = position(&engine, &w);
        let me = Some(w.id());
        let mut cast = |from: Vector, dir: Vector, far, exclude| {
            physics::raycast(&engine, host, from, dir, far, None, exclude)
                .unwrap()
                .map(|hit| (mock(&hit.node.unwrap()).name.clone(), hit.distance))
        };
        let Vector::V3(center) = at else {
            panic!("a 3D node");
        };
        // From over its own head the ray meets the walker, unless it is told to go through.
        let above = v3(center.x, center.y + 3.0, center.z);
        let own = cast(above, v3(0.0, -1.0, 0.0), None, None);
        let floor = cast(at, v3(0.0, -1.0, 0.0), None, me);
        let short = cast(at, v3(0.0, -1.0, 0.0), Some(0.5), me);
        let nowhere = cast(at, v3(0.0, 0.0, 0.0), None, me);
        let ball = ShapeValue::sphere(5.0).unwrap();
        let near = physics::overlap(&engine, host, ball, at, None, None).unwrap();
        let others = physics::overlap(&engine, host, ball, at, None, me).unwrap();
        let none = physics::overlap(&engine, host, ball, at, Some(0), None).unwrap();
        log.borrow_mut().push((
            own,
            floor,
            short,
            nowhere,
            names(&near),
            names(&others),
            names(&none),
        ));
    });
    let at = match position(&shared, &walker) {
        Vector::V3(v) => v,
        other => panic!("{other:?}"),
    };
    assert!((at.y - 0.9).abs() < 0.01 && at.x > 2.5, "{at}");
    assert!(physics::on_floor(&shared, walker.id()).unwrap());
    let found = found.borrow();
    let (own, floor, short, nowhere, near, others, none) = &found[0];
    assert_eq!(own.as_ref().unwrap().0, "walker");
    let (name, distance) = floor.as_ref().unwrap();
    assert!(
        name == "floor" && (distance - 0.9).abs() < 0.01,
        "{floor:?}"
    );
    assert_eq!((short, nowhere), (&None, &None));
    // Areas are not found: they stop nothing.
    assert_eq!(near, &["floor", "walker"]);
    assert_eq!(others, &["floor"]);
    assert!(none.is_empty());
    drop(zone);
}

#[test]
fn shapes_and_queries_refuse_what_does_not_suit() {
    for bad in [f64::NAN, -1.0, f64::INFINITY, 1.0e9] {
        for refused in [
            ShapeValue::rect(bad, 1.0),
            ShapeValue::circle(bad),
            ShapeValue::cuboid(DVec3::new(1.0, bad, 1.0)),
            ShapeValue::sphere(bad),
            ShapeValue::capsule(1.0, bad),
        ] {
            assert_eq!(refused.unwrap_err().kind, ErrorKind::Value, "{bad}");
        }
    }
    let mut world = World::new(2);
    let shared = world.shared.clone();
    let body = physics::create(&shared, PhysicsClass::Body, "Body", None);
    let solid = physics::create(&shared, PhysicsClass::Body3D, "Body3D", None);
    let area = physics::create(&shared, PhysicsClass::Area, "Area", None);
    assert_eq!(physics::shape(&shared, body.id()).unwrap(), None);
    let refused = physics::set_shape(&shared, body.id(), Some(ShapeValue::sphere(1.0).unwrap()));
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Type);
    let refused = physics::set_shape(&shared, solid.id(), Some(rect(1.0, 1.0)));
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Type);
    // An area is not a body.
    for refused in [
        physics::on_floor(&shared, area.id()).err(),
        physics::kind(&shared, area.id()).err(),
        physics::move_and_slide(&shared, area.id()).err(),
        node::set_vector(&shared, area.id(), Field::Velocity, v2(1.0, 1.0)).err(),
        node::set_vector(&shared, body.id(), Field::Velocity, v3(1.0, 1.0, 1.0)).err(),
        node::vector(&shared, area.id(), Field::Velocity).err(),
        physics::shape(&shared, world.root.id()).err(),
    ] {
        assert_eq!(refused.unwrap().kind, ErrorKind::Type);
    }
    let nan = node::set_vector(&shared, body.id(), Field::Velocity, v2(f64::NAN, 0.0));
    assert_eq!(nan.unwrap_err().kind, ErrorKind::Value);
    assert_eq!(
        physics::vector_field(&shared, body.id(), "velocity"),
        Some(Field::Velocity)
    );
    assert_eq!(physics::vector_field(&shared, area.id(), "velocity"), None);

    // A body with no shape goes where its velocity takes it.
    let (_, loose) = world.adopt("loose", body);
    velocity(&shared, &loose, v2(1.0e300, 60.0));
    let (engine, l) = (shared.clone(), loose.clone());
    let checked = Rc::new(Cell::new(0));
    let done = checked.clone();
    world.during(move |host, frame| {
        physics::move_and_slide(&engine, l.id()).unwrap();
        if frame != 1 {
            return;
        }
        let huge = v2(1.0e300, -1.0e300);
        let cast = |host: &mut MockHost, from, dir, far| {
            physics::raycast(&engine, host, from, dir, far, None, None)
        };
        assert!(cast(host, huge, huge, None).unwrap().is_none());
        assert!(
            cast(host, v2(0.0, 0.0), huge, Some(1.0e308))
                .unwrap()
                .is_none()
        );
        assert!(
            cast(host, v2(0.0, 0.0), v2(1.0, 0.0), Some(-5.0))
                .unwrap()
                .is_none()
        );
        for refused in [
            cast(host, v2(f64::NAN, 0.0), v2(1.0, 0.0), None),
            cast(host, v2(0.0, 0.0), v2(1.0, f64::INFINITY), None),
            cast(host, v2(0.0, 0.0), v2(1.0, 0.0), Some(f64::NAN)),
        ] {
            assert_eq!(refused.unwrap_err().kind, ErrorKind::Value);
        }
        let mixed = cast(host, v2(0.0, 0.0), v3(1.0, 0.0, 0.0), None);
        assert_eq!(mixed.unwrap_err().kind, ErrorKind::Type);
        let flat = physics::overlap(&engine, host, rect(1.0, 1.0), v3(0.0, 0.0, 0.0), None, None);
        assert_eq!(flat.unwrap_err().kind, ErrorKind::Type);
        let large = rect(1.0e6, 1.0e6);
        assert!(
            physics::overlap(&engine, host, large, huge, None, None)
                .unwrap()
                .is_empty()
        );
        done.set(done.get() + 1);
    });
    assert_eq!(checked.get(), 1);
    assert!((xy(&shared, &loose).y - 2.0).abs() < 1.0e-9);
}
