//! The loop: the order of a frame, input, pausing, quitting and resizing.

mod common;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use common::{Folder, Frames, Hook, engine, headless};
use te_api::config::RunArgs;
use te_api::mock::MockHost;
use te_api::session::{Callbacks, HookActions};
use te_api::{Arg, Backend, Event, Shared, Virtual, app, input, node, screen, session, time};
use te_term::HeadlessBackend;

const METHODS: [Virtual; 6] = Virtual::ALL;

fn immediate(update: te_api::Obj, draw: te_api::Obj) -> Callbacks {
    Callbacks {
        update: Some(update),
        draw: Some(draw),
    }
}

#[test]
fn a_frame_runs_in_order() {
    let shared = engine(2);
    let mut host = MockHost::new();
    let root_object = MockHost::object("root");
    let root = host.node(&shared, &root_object, te_scene::Plain);
    let app = app::new_app(&shared, root.id(), RunArgs::default());
    let (a, b) = (MockHost::object("a"), MockHost::object("b"));
    MockHost::log_methods(&a, &METHODS);
    MockHost::log_methods(&b, &METHODS);
    let (na, nb) = (
        host.node(&shared, &a, te_scene::Plain),
        host.node(&shared, &b, te_scene::Plain),
    );
    node::add(&shared, &mut host, root.id(), na.id()).unwrap();
    node::add(&shared, &mut host, na.id(), nb.id()).unwrap();
    // Nothing runs before the window opens.
    assert!(host.take_log().is_empty());

    time::after(&shared, 0.0, MockHost::logger("timer")).unwrap();
    session::run_app(&shared, &mut host, app, Some(root_object.clone())).unwrap();
    assert_eq!(
        host.take_log(),
        [
            "b.ready",
            "a.ready",
            "timer",
            "a.fixed_update",
            "b.fixed_update",
            "a.update",
            "b.update",
            "a.draw",
            "b.draw",
            "a.fixed_update",
            "b.fixed_update",
            "a.update",
            "b.update",
            "a.draw",
            "b.draw",
            "b.exit",
            "a.exit",
        ]
    );
    // The tree is as it was, and it can run again: `ready` only once.
    session::run_app(&shared, &mut host, app, Some(root_object)).unwrap();
    let again = host.take_log();
    assert_eq!(again[0], "a.fixed_update", "{again:?}");
    assert_eq!(again.last().unwrap(), "a.exit");
}

#[test]
fn immediate_mode_and_keys() {
    let mut launch = headless(4);
    launch.options.keys = Some("1:space".into());
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let update = MockHost::function("update", move |host, args| {
        let Arg::Float(dt) = args[0] else {
            panic!("{args:?}");
        };
        assert_eq!(dt, 1.0 / 60.0);
        assert_eq!(time::dt(&engine), dt);
        host.log.push(format!(
            "{} {} {} {}",
            time::frame(&engine),
            u8::from(input::key_pressed(&engine, "space").unwrap()),
            u8::from(input::key_down(&engine, "space").unwrap()),
            u8::from(input::key_released(&engine, "space").unwrap()),
        ));
        Ok(Arg::None)
    });
    let draw = MockHost::logger("draw");
    session::run(
        &shared,
        &mut host,
        immediate(update, draw),
        RunArgs::default(),
    )
    .unwrap();
    assert_eq!(
        host.take_log(),
        [
            "0 0 0 0", "draw", "1 1 1 0", "draw", "2 0 0 1", "draw", "3 0 0 0", "draw",
        ]
    );
    assert!(!app::running(&shared));
}

#[test]
fn steps_follow_the_rates() {
    for (fps, fixed_hz, frames, steps) in [(30, 60, 5, 10), (60, 30, 6, 3), (144, 60, 144, 60)] {
        let shared = engine(frames);
        let mut host = MockHost::new();
        let count = Rc::new(Cell::new(0u64));
        let drawn = Rc::new(Cell::new(0u64));
        let (c, d) = (count.clone(), drawn.clone());
        let update = MockHost::function("update", move |_, _| {
            c.set(c.get() + 1);
            Ok(Arg::None)
        });
        let draw = MockHost::function("draw", move |_, _| {
            d.set(d.get() + 1);
            Ok(Arg::None)
        });
        let args = RunArgs {
            fps: Some(fps),
            fixed_hz: Some(fixed_hz),
            ..RunArgs::default()
        };
        session::run(&shared, &mut host, immediate(update, draw), args).unwrap();
        assert_eq!(
            (count.get(), drawn.get()),
            (steps, frames),
            "{fps} {fixed_hz}"
        );
        assert_eq!(time::time(&shared), steps as f64 / f64::from(fixed_hz));
        assert_eq!(time::frame(&shared), frames);
    }
}

#[test]
fn quitting_stops_after_the_callback() {
    let shared = engine(100);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let update = MockHost::function("update", move |host, _| {
        host.log.push("update".into());
        if time::frame(&engine) == 2 {
            app::quit(&engine);
        }
        Ok(Arg::None)
    });
    let draw = MockHost::logger("draw");
    session::run(
        &shared,
        &mut host,
        immediate(update, draw),
        RunArgs::default(),
    )
    .unwrap();
    assert_eq!(
        host.take_log(),
        ["update", "draw", "update", "draw", "update"]
    );
    // Outside a window it does nothing to the next run.
    app::quit(&shared);
    let draw = MockHost::logger("draw");
    let update = MockHost::logger("u");
    let mut limited = engine_with(2);
    session::run(
        &limited,
        &mut host,
        immediate(update, draw),
        RunArgs::default(),
    )
    .unwrap();
    assert_eq!(host.take_log().len(), 4);
    limited = engine_with(1);
    app::quit(&limited);
    let callbacks = immediate(MockHost::logger("u"), MockHost::logger("d"));
    session::run(&limited, &mut host, callbacks, RunArgs::default()).unwrap();
    assert_eq!(host.take_log().len(), 2);
}

fn engine_with(frames: u64) -> Shared {
    engine(frames)
}

#[test]
fn a_run_inside_a_run_is_refused() {
    let shared = engine(1);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let update = MockHost::function("update", move |host, _| {
        let error = session::run(&engine, host, Callbacks::default(), RunArgs::default());
        host.log.push(error.unwrap_err().to_string());
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    session::run(&shared, &mut host, callbacks, RunArgs::default()).unwrap();
    assert_eq!(
        host.take_log(),
        ["RuntimeError: te.run: a window is already running"]
    );
}

#[test]
fn a_paused_app_still_hears_and_draws() {
    let mut launch = headless(3);
    launch.options.keys = Some("1:a".into());
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let root_object = MockHost::object("root");
    let root = host.node(&shared, &root_object, te_scene::Plain);
    let app = app::new_app(&shared, root.id(), RunArgs::default());
    let a = MockHost::object("a");
    MockHost::log_methods(&a, &[Virtual::Update, Virtual::Draw]);
    let engine = shared.clone();
    MockHost::method(&a, Virtual::Input, move |host, args| {
        let [Arg::Event(event)] = args else {
            panic!("{args:?}");
        };
        host.log.push(format!("input {}", event.kind.name()));
        if event.pressed == Some(true) {
            app::set_paused(&engine, app, false);
        }
        Ok(Arg::None)
    });
    let na = host.node(&shared, &a, te_scene::Plain);
    node::add(&shared, &mut host, root.id(), na.id()).unwrap();
    time::after(&shared, 0.0, MockHost::logger("timer")).unwrap();
    app::set_paused(&shared, app, true);
    session::run_app(&shared, &mut host, app, Some(root_object)).unwrap();
    assert_eq!(
        host.take_log(),
        [
            "a.draw",
            // The key press unpauses, in the same step.
            "input key",
            "input text",
            "timer",
            "a.update",
            "a.draw",
            "input key",
            "a.update",
            "a.draw",
        ]
    );
    // The time only moved while it was not paused.
    assert_eq!(time::time(&shared), 2.0 / 60.0);
}

#[test]
fn a_consumed_event_stops_there() {
    let mut launch = headless(2);
    launch.options.keys = Some("0:+x".into());
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let root_object = MockHost::object("root");
    let root = host.node(&shared, &root_object, te_scene::Plain);
    let app = app::new_app(&shared, root.id(), RunArgs::default());
    let mut handles = Vec::new();
    for name in ["first", "second", "third"] {
        let object = MockHost::object(name);
        MockHost::method(&object, Virtual::Input, move |host, args| {
            let [Arg::Event(event)] = args else {
                panic!("{args:?}");
            };
            host.log.push(format!("{name} {}", event.kind.name()));
            if name == "second" && event.key.is_some() {
                event.consume();
            }
            Ok(Arg::None)
        });
        let handle = host.node(&shared, &object, te_scene::Plain);
        node::add(&shared, &mut host, root.id(), handle.id()).unwrap();
        handles.push(handle);
    }
    session::run_app(&shared, &mut host, app, Some(root_object)).unwrap();
    // The last node first; the key stops at the second, the typed text reaches all.
    assert_eq!(
        host.take_log(),
        [
            "third key",
            "second key",
            "third text",
            "second text",
            "first text"
        ]
    );
}

/// A terminal whose size the test changes.
struct Resizing(HeadlessBackend, Rc<Cell<(u16, u16)>>);

impl Backend for Resizing {
    fn size(&self) -> (u16, u16) {
        self.1.get()
    }
    fn poll_event(&mut self, timeout: Duration) -> std::io::Result<Option<Event>> {
        self.0.poll_event(timeout)
    }
    fn present(&mut self, frame: Vec<u8>) -> std::io::Result<()> {
        self.0.present(frame)
    }
}

#[test]
fn the_first_ready_sees_the_real_size_and_changes_are_told() {
    let size = Rc::new(Cell::new((50, 12)));
    let mut launch = headless(100);
    launch.options.headless = false;
    launch.options.frames = None;
    let terminal = size.clone();
    launch.open_terminal = Box::new(move || {
        let backend = Resizing(HeadlessBackend::new(50, 12), terminal.clone());
        Ok((
            Box::new(backend) as Box<dyn Backend>,
            screen::headless_caps(),
        ))
    });
    let resized = size.clone();
    launch.hooks = Some(Box::new(Hook(move |frame, grid: &te_term::CellGrid| {
        if frame == 2 {
            resized.set((40, 10));
        }
        if frame == 4 {
            assert_eq!((grid.cols(), grid.rows()), (40, 10));
        }
        HookActions {
            quit: frame == 4,
            ..HookActions::default()
        }
    })));
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    app::on_resize(
        &shared,
        Some(MockHost::function("resize", move |host, args| {
            host.log
                .push(format!("resize {args:?} {}", screen::cols(&engine)));
            Ok(Arg::None)
        })),
    );
    let root_object = MockHost::object("root");
    let root = host.node(&shared, &root_object, te_scene::Plain);
    let app = app::new_app(&shared, root.id(), RunArgs::default());
    let object = MockHost::object("node");
    let engine = shared.clone();
    MockHost::method(&object, Virtual::Ready, move |host, _| {
        host.log.push(format!("ready {}", screen::cols(&engine)));
        Ok(Arg::None)
    });
    let child = host.node(&shared, &object, te_scene::Plain);
    node::add(&shared, &mut host, root.id(), child.id()).unwrap();
    session::run_app(&shared, &mut host, app, Some(root_object)).unwrap();
    assert_eq!(
        host.take_log(),
        [
            "terminal taken",
            "ready 50",
            "resize [Int(40), Int(10)] 40",
            "terminal given back"
        ]
    );
}

#[test]
fn a_fixed_screen_sits_in_the_middle_of_a_bigger_terminal() {
    let folder = Folder::new("centered");
    let mut launch = headless(1);
    launch.options.snapshot = Some(folder.path().join("shot"));
    let frames = Frames::default();
    launch.hooks = Some(Box::new(frames.clone()));
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let draw = MockHost::function("draw", move |_, _| {
        te_api::draw::cls(&engine, te_api::Rgba::rgb(0, 0, 255));
        te_api::text::text(&engine, 0.0, 0.0, "hi", Default::default());
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: None,
        draw: Some(draw),
    };
    let args = RunArgs {
        size: Some((6, 2)),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, callbacks, args).unwrap();
    // Headless, the terminal is the size of the screen.
    let grid = frames.last();
    assert_eq!((grid.cols(), grid.rows()), (6, 2));
    assert_eq!(frames.text().lines().next(), Some("hi"));
    let text = std::fs::read_to_string(folder.path().join("shot/frame.txt")).unwrap();
    assert_eq!(text, frames.text());
    assert!(folder.path().join("shot/frame.ans").is_file());
    let png = te_gfx::io::load(folder.path().join("shot/frame.png")).unwrap();
    assert_eq!(
        (png.width(), png.height()),
        (
            6 * te_gfx::raster::CELL_WIDTH,
            2 * te_gfx::raster::CELL_HEIGHT
        )
    );
}

#[test]
fn hooks_feed_events_and_can_close() {
    let mut launch = headless(100);
    let seen = Rc::new(Cell::new(0u64));
    let count = seen.clone();
    launch.hooks = Some(Box::new(Hook(move |frame, _: &te_term::CellGrid| {
        count.set(frame);
        let mut actions = HookActions::default();
        if frame == 1 {
            actions.events = vec![te_api::Event::Key(te_api::KeyEvent::press(
                te_api::Key::Enter,
            ))];
        }
        actions.quit = frame == 3;
        actions
    })));
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let update = MockHost::function("update", move |host, _| {
        if input::key_pressed(&engine, "enter").unwrap() {
            host.log
                .push(format!("enter in frame {}", time::frame(&engine)));
        }
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    session::run(&shared, &mut host, callbacks, RunArgs::default()).unwrap();
    assert_eq!(host.take_log(), ["enter in frame 2"]);
    assert_eq!(seen.get(), 3);
}
