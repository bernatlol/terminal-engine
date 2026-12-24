//! Timers, tasks, signals and tweens inside the loop.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{Hook, engine, headless};
use te_api::config::RunArgs;
use te_api::mock::{MockHost, raise};
use te_api::session::{self, Callbacks, HookActions};
use te_api::{Arg, Obj, Resumed, Shared, Wait, time};

/// Runs `frames` frames at 60 steps and 60 frames a second, with `setup` done in the first `update`.
fn run(frames: u64, setup: impl Fn(&Shared, &mut MockHost) + 'static) -> Vec<String> {
    let shared = engine(frames);
    let mut host = MockHost::new();
    run_with(&shared, &mut host, setup);
    host.take_log()
}

fn run_with(
    shared: &Shared,
    host: &mut MockHost,
    setup: impl Fn(&Shared, &mut MockHost) + 'static,
) {
    let engine = shared.clone();
    let done = Cell::new(false);
    let update = MockHost::function("update", move |host, _| {
        if !done.replace(true) {
            setup(&engine, host);
        }
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    session::run(shared, host, callbacks, RunArgs::default()).unwrap();
}

/// A function that writes its name and the frame.
fn stamp(shared: &Shared, name: &'static str) -> Obj {
    let engine = shared.clone();
    MockHost::function(name, move |host, _| {
        host.log.push(format!("{name} {}", time::frame(&engine)));
        Ok(Arg::None)
    })
}

/// A coroutine that awaits each of `waits` in turn, writing the frame and what it was resumed with.
fn script(shared: &Shared, name: &'static str, waits: Vec<Wait>) -> Obj {
    let engine = shared.clone();
    let at = Cell::new(0);
    MockHost::coroutine(name, move |host, values| {
        let values = match values {
            [] => String::new(),
            values => format!(" {values:?}"),
        };
        host.log
            .push(format!("{name} {}{values}", time::frame(&engine)));
        let next = waits.get(at.get()).cloned();
        at.set(at.get() + 1);
        Ok(next.map_or(Resumed::Done, Resumed::Await))
    })
}

#[test]
fn timers_run_when_due_in_order() {
    let log = run(10, |shared, _| {
        // 0.05 s is 3 steps, 0.025 s is 1.5.
        time::after(shared, 0.1, stamp(shared, "late")).unwrap();
        time::after(shared, 0.05, stamp(shared, "first")).unwrap();
        time::after(shared, 0.05, stamp(shared, "second")).unwrap();
        time::every(shared, 0.025, stamp(shared, "tick")).unwrap();
        let cancelled = time::after(shared, 0.05, stamp(shared, "never")).unwrap();
        time::cancel_timer(shared, cancelled);
        assert!(time::every(shared, 0.0, stamp(shared, "x")).is_err());
        assert!(time::after(shared, f64::NAN, stamp(shared, "x")).is_err());
    });
    assert_eq!(
        log,
        [
            "tick 2", "first 3", "second 3", "tick 3", "tick 5", "late 6", "tick 6", "tick 8",
            "tick 9"
        ]
    );
}

#[test]
fn a_timer_made_before_the_window_counts_from_its_start() {
    let shared = engine(8);
    let mut host = MockHost::new();
    time::after(&shared, 0.05, stamp(&shared, "after")).unwrap();
    let args = RunArgs {
        fixed_hz: Some(120),
        fps: Some(120),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, Callbacks::default(), args).unwrap();
    // 0.05 s at 120 steps per second: the 6th step.
    assert_eq!(host.take_log(), ["after 5"]);
}

#[test]
fn a_task_waits_for_time_frames_tests_and_signals() {
    let log = run(14, |shared, host| {
        let signal = time::new_signal(shared);
        let ready = Rc::new(Cell::new(false));
        let answer = ready.clone();
        let until = MockHost::function("until", move |_, _| Ok(Arg::Bool(answer.get())));
        let task = script(
            shared,
            "task",
            vec![
                Wait::Seconds(0.0),
                Wait::Seconds(0.05),
                Wait::NextFrame,
                Wait::Until(until),
                Wait::Signal(signal.id()),
            ],
        );
        let id = time::spawn(shared, host, task).unwrap();
        assert!(!time::task_done(shared, id));
        let engine = shared.clone();
        time::after(
            shared,
            0.15,
            MockHost::function("go", move |_, _| {
                ready.set(true);
                Ok(Arg::None)
            }),
        )
        .unwrap();
        time::after(
            shared,
            0.17,
            MockHost::function("emit", move |_, _| {
                time::emit(&engine, signal.id(), &[Arg::Int(5)]);
                Ok(Arg::None)
            }),
        )
        .unwrap();
    });
    // Spawned in frame 0 it starts in the next step; the signal wakes it a step after the emission.
    assert_eq!(
        log,
        [
            "task 1",
            "task 2",
            "task 5",
            "task 6",
            "task 9",
            "task 12 [Int(5)]"
        ]
    );
}

#[test]
fn spawn_takes_only_coroutines_and_cancel_closes() {
    let log = run(6, |shared, host| {
        let error = time::spawn(shared, host, MockHost::function("f", |_, _| Ok(Arg::None)));
        assert!(error.unwrap_err().to_string().starts_with("TypeError"));
        let waiting = script(shared, "waiting", vec![Wait::Seconds(10.0)]);
        let id = time::spawn(shared, host, waiting).unwrap();
        // One that cancels itself is closed when it next awaits.
        let engine = shared.clone();
        let own = Rc::new(RefCell::new(None));
        let slot = own.clone();
        let suicidal = MockHost::coroutine("self", move |host, _| {
            let id = slot.borrow().expect("set below");
            time::cancel_task(&engine, host, id).unwrap();
            host.log.push("after cancel".into());
            Ok(Resumed::Await(Wait::NextFrame))
        });
        let me = time::spawn(shared, host, suicidal).unwrap();
        *own.borrow_mut() = Some(me);
        let engine = shared.clone();
        time::after(
            shared,
            0.05,
            MockHost::function("stop", move |host, _| {
                time::cancel_task(&engine, host, id).unwrap();
                assert!(time::task_done(&engine, id) && time::task_done(&engine, me));
                time::cancel_task(&engine, host, id).unwrap();
                Ok(Arg::None)
            }),
        )
        .unwrap();
    });
    assert_eq!(
        log,
        ["waiting 1", "after cancel", "close self", "close waiting"]
    );
}

#[test]
fn what_waits_when_the_window_closes_is_closed() {
    let log = run(3, |shared, host| {
        let waiting = script(shared, "waiting", vec![Wait::Seconds(10.0)]);
        time::spawn(shared, host, waiting).unwrap();
        time::after(shared, 10.0, stamp(shared, "never")).unwrap();
    });
    assert_eq!(log, ["waiting 1", "close waiting"]);
}

#[test]
fn a_signal_nobody_holds_takes_its_waiters_with_it() {
    let shared = engine(4);
    let mut host = MockHost::new();
    let engine = shared.clone();
    run_with(&shared, &mut host, move |shared, host| {
        let signal = time::new_signal(shared);
        let waiting = script(shared, "waiting", vec![Wait::Signal(signal.id())]);
        let id = time::spawn(shared, host, waiting).unwrap();
        let engine = engine.clone();
        let held = RefCell::new(Some(signal));
        time::after(
            shared,
            0.02,
            MockHost::function("drop", move |host, _| {
                held.borrow_mut().take();
                time::collect(&engine);
                host.log
                    .push(format!("done {}", time::task_done(&engine, id)));
                Ok(Arg::None)
            }),
        )
        .unwrap();
    });
    assert_eq!(host.take_log(), ["waiting 1", "done true"]);
}

fn number(object: &Obj, name: &str) -> f64 {
    match MockHost::attr(object, name) {
        Some(Arg::Float(f)) => f,
        Some(Arg::Int(i)) => i as f64,
        other => panic!("{other:?}"),
    }
}

#[test]
fn tweens_move_attributes_and_replace_each_other() {
    let thing = MockHost::object("thing");
    MockHost::put(&thing, "x", Arg::Int(0));
    MockHost::put(&thing, "at", Arg::Vec2(te_api::DVec2::ZERO));
    MockHost::put(&thing, "name", Arg::Str("t".into()));
    let target = thing.clone();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let values = seen.clone();
    let shared = Shared::new({
        let mut launch = headless(14);
        let watched = thing.clone();
        launch.hooks = Some(Box::new(Hook(move |_, _: &te_term::CellGrid| {
            values.borrow_mut().push(number(&watched, "x"));
            HookActions::default()
        })));
        launch
    });
    let mut host = MockHost::new();
    run_with(&shared, &mut host, move |shared, host| {
        let tween = |host: &mut MockHost, property, to, seconds| {
            time::tween(
                shared,
                host,
                target.clone(),
                property,
                to,
                seconds,
                "linear",
            )
        };
        // 0.1 s: 6 steps.
        let first = tween(host, "x", Arg::Int(60), 0.1).unwrap();
        let waiting = script(shared, "waiting", vec![Wait::Tween(first)]);
        time::spawn(shared, host, waiting).unwrap();
        tween(host, "at", Arg::Vec2(te_api::DVec2::new(4.0, 8.0)), 0.05).unwrap();
        assert!(tween(host, "name", Arg::Int(1), 1.0).is_err());
        assert!(tween(host, "at", Arg::Int(1), 1.0).is_err());
        assert!(tween(host, "missing", Arg::Int(1), 1.0).is_err());
        assert!(tween(host, "x", Arg::Str("a".into()), 1.0).is_err());
        assert!(tween(host, "x", Arg::Int(1), -1.0).is_err());
        assert!(time::tween(shared, host, target.clone(), "x", Arg::Int(1), 1.0, "nope").is_err());
    });
    assert_eq!(seen.borrow().last(), Some(&60.0));
    assert!(matches!(
        MockHost::attr(&thing, "at"),
        Some(Arg::Vec2(v)) if v == te_api::DVec2::new(4.0, 8.0)
    ));
    assert_eq!(host.take_log(), ["waiting 1", "waiting 7"]);
}

#[test]
fn a_tween_reaches_its_end_exactly_and_wakes_who_waits() {
    let thing = MockHost::object("thing");
    MockHost::put(&thing, "x", Arg::Int(0));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let values = seen.clone();
    let shared = Shared::new({
        let mut launch = headless(10);
        let watched = thing.clone();
        launch.hooks = Some(Box::new(Hook(move |_, _: &te_term::CellGrid| {
            values.borrow_mut().push(number(&watched, "x"));
            HookActions::default()
        })));
        launch
    });
    let mut host = MockHost::new();
    let target = thing.clone();
    run_with(&shared, &mut host, move |shared, host| {
        let id = time::tween(
            shared,
            host,
            target.clone(),
            "x",
            Arg::Int(60),
            0.1,
            "linear",
        )
        .unwrap();
        assert!(!time::tween_done(shared, id));
        let waiting = script(shared, "waiting", vec![Wait::Tween(id)]);
        time::spawn(shared, host, waiting).unwrap();
    });
    assert_eq!(
        *seen.borrow(),
        [0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 60.0, 60.0, 60.0]
    );
    // The last write is the value asked for, an integer here.
    assert!(matches!(MockHost::attr(&thing, "x"), Some(Arg::Int(60))));
    // Ended in frame 6; who waits goes on in the next step.
    assert_eq!(host.take_log(), ["waiting 1", "waiting 7"]);
}

#[test]
fn a_new_tween_of_the_same_attribute_ends_the_old_one() {
    let thing = MockHost::object("thing");
    MockHost::put(&thing, "x", Arg::Float(0.0));
    let shared = engine(8);
    let mut host = MockHost::new();
    let target = thing.clone();
    run_with(&shared, &mut host, move |shared, host| {
        let first = time::tween(
            shared,
            host,
            target.clone(),
            "x",
            Arg::Int(100),
            1.0,
            "linear",
        )
        .unwrap();
        let waiting = script(shared, "waiting", vec![Wait::Tween(first)]);
        time::spawn(shared, host, waiting).unwrap();
        let engine = shared.clone();
        let target = target.clone();
        time::after(
            shared,
            0.05,
            MockHost::function("replace", move |host, _| {
                let second = time::tween(
                    &engine,
                    host,
                    target.clone(),
                    "x",
                    Arg::Int(-1),
                    0.0,
                    "linear",
                )
                .unwrap();
                assert!(time::tween_done(&engine, first));
                assert!(!time::tween_done(&engine, second));
                Ok(Arg::None)
            }),
        )
        .unwrap();
    });
    assert_eq!(number(&thing, "x"), -1.0);
    assert_eq!(host.take_log(), ["waiting 1", "waiting 4"]);
}

#[test]
fn what_is_completed_outside_wakes_who_awaits_it() {
    let log = run(6, |shared, host| {
        let request = time::new_external(shared);
        let waiting = script(shared, "waiting", vec![Wait::External(request)]);
        time::spawn(shared, host, waiting).unwrap();
        let engine = shared.clone();
        time::after(
            shared,
            0.05,
            MockHost::function("answer", move |_, _| {
                time::complete_external(&engine, request, &[Arg::Str("body".into())]);
                Ok(Arg::None)
            }),
        )
        .unwrap();
    });
    assert_eq!(log, ["waiting 1", "waiting 4 [Str(\"body\")]"]);
}

#[test]
fn an_error_does_not_lose_what_was_due_with_it() {
    let shared = engine(20);
    let mut host = MockHost::new();
    time::after(
        &shared,
        0.0,
        MockHost::function("bad", |_, _| Err(raise("bad"))),
    )
    .unwrap();
    time::after(&shared, 0.0, stamp(&shared, "good")).unwrap();
    let callbacks = Callbacks::default;
    assert!(session::run(&shared, &mut host, callbacks(), RunArgs::default()).is_err());
    assert!(host.take_log().is_empty(), "the run ended at the error");
    // Everything is cancelled with the window.
    session::run(&shared, &mut host, callbacks(), RunArgs::default()).unwrap();
    assert!(host.take_log().is_empty());
}
