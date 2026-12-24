//! Script errors: headless they end the run; on a terminal they are shown until the file is saved, F5
//! or Esc. Reloads go through the host.

mod common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use common::{Folder, Hook, engine, headless};
use te_api::config::RunArgs;
use te_api::engine::Launch;
use te_api::mock::{MockHost, raise};
use te_api::project::Project;
use te_api::session::{self, Callbacks, HookActions};
use te_api::{
    Arg, Error, ErrorClass, ErrorKind, Event, Interrupt, Key, KeyEvent, ScriptError, Shared, input,
};
use te_term::{Backend, CellGrid, HeadlessBackend, MouseButton, MouseEvent, MouseKind};

fn update_only(update: te_api::Obj) -> Callbacks {
    Callbacks {
        update: Some(update),
        draw: None,
    }
}

/// Fails on its third call, and counts the calls.
fn failing(calls: Rc<Cell<u32>>, broken: Rc<Cell<bool>>) -> te_api::Obj {
    MockHost::function("update", move |_, _| {
        calls.set(calls.get() + 1);
        if broken.get() && calls.get() >= 3 {
            return Err(raise("the third call"));
        }
        Ok(Arg::None)
    })
}

/// An engine with a terminal of 60 x 16 that exists only in memory.
fn on_terminal(hook: impl FnMut(u64, &CellGrid) -> HookActions + 'static) -> Launch {
    let mut launch = Launch::new(Project::bare(std::env::temp_dir()));
    launch.data_dir = None;
    launch.stdout = Box::new(std::io::sink());
    launch.open_terminal = Box::new(|| {
        let backend: Box<dyn Backend> = Box::new(HeadlessBackend::new(60, 16));
        Ok((backend, te_api::screen::headless_caps()))
    });
    launch.hooks = Some(Box::new(Hook(hook)));
    launch
}

/// Fast frames: the steps depend on the clock, so at most one a frame here.
fn quick() -> RunArgs {
    RunArgs {
        fps: Some(200),
        fixed_hz: Some(200),
        ..RunArgs::default()
    }
}

fn press(key: Key) -> Event {
    Event::Key(KeyEvent::press(key))
}

fn script_error(result: te_api::Result<()>) -> te_api::ScriptError {
    match result {
        Err(Error::Script(error)) => *error,
        other => panic!("{other:?}"),
    }
}

#[test]
fn headless_an_error_ends_the_run_at_once() {
    let shared = engine(100);
    let mut host = MockHost::new();
    let calls = Rc::new(Cell::new(0));
    let update = failing(calls.clone(), Rc::new(Cell::new(true)));
    let result = session::run(&shared, &mut host, update_only(update), RunArgs::default());
    let error = script_error(result);
    assert_eq!(error.message, "the third call");
    assert_eq!(calls.get(), 3);
    assert!(!te_api::app::running(&shared));
    assert!(!session::window_open(&shared));
}

#[test]
fn headless_the_error_screen_can_go_into_the_snapshot() {
    for overlay in [false, true] {
        let folder = Folder::new("overlay");
        let mut launch = headless(10);
        launch.options.snapshot = Some(folder.path().to_path_buf());
        launch.options.overlay_on_error = overlay;
        let shared = Shared::new(launch);
        let mut host = MockHost::new();
        let update = failing(Rc::new(Cell::new(0)), Rc::new(Cell::new(true)));
        let result = session::run(&shared, &mut host, update_only(update), RunArgs::default());
        assert!(result.is_err());
        let text = std::fs::read_to_string(folder.path().join("frame.txt")).unwrap();
        assert_eq!(
            text.contains("Script error") && text.contains("RuntimeError: the third call"),
            overlay,
            "{text}"
        );
    }
}

#[test]
fn system_exit_leaves_at_once() {
    for headless_run in [true, false] {
        let shared = if headless_run {
            engine(10)
        } else {
            Shared::new(on_terminal(|_, _| HookActions::default()))
        };
        let mut host = MockHost::new();
        let update = MockHost::function("update", |_, _| {
            let mut error = raise("bye");
            error.class = ErrorClass::Exit(3);
            Err(error)
        });
        let args = if headless_run {
            RunArgs::default()
        } else {
            quick()
        };
        let error = script_error(session::run(&shared, &mut host, update_only(update), args));
        assert_eq!(error.class, ErrorClass::Exit(3));
        assert!(!session::window_open(&shared));
    }
}

/// Runs with an update that fails, pressing `key` once the error is on screen.
fn give_up_with(key: Key) -> (te_api::Result<()>, Shared, String) {
    let shown = Rc::new(RefCell::new(String::new()));
    let seen = shown.clone();
    let mut after_error = 0;
    let shared = Shared::new(on_terminal(move |frame, grid| {
        let text = te_gfx::raster::to_text(grid);
        let mut actions = HookActions::default();
        if text.contains("Script error") {
            *seen.borrow_mut() = text;
            after_error += 1;
            // A few frames pass first: the game stays stopped.
            if after_error == 3 {
                actions.events = vec![press(Key::Char('x')), press(key)];
            }
        }
        actions.quit = frame > 2000;
        actions
    }));
    let mut host = MockHost::new();
    let calls = Rc::new(Cell::new(0));
    let update = failing(calls.clone(), Rc::new(Cell::new(true)));
    let result = session::run(&shared, &mut host, update_only(update), quick());
    assert_eq!(calls.get(), 3, "no step runs while the error is shown");
    let shown = shown.borrow().clone();
    (result, shared, shown)
}

#[test]
fn on_a_terminal_the_error_stays_until_esc() {
    let (result, shared, shown) = give_up_with(Key::Esc);
    assert!(shown.contains("RuntimeError: the third call"), "{shown}");
    assert!(shown.contains("Esc quit"), "{shown}");
    assert_eq!(script_error(result).message, "the third call");
    assert!(!session::window_open(&shared));
}

#[test]
fn f5_asks_for_a_restart_and_keeps_the_terminal() {
    let (result, shared, _) = give_up_with(Key::F(5));
    assert_eq!(
        script_error(result).class,
        ErrorClass::Interrupted(Interrupt::Restart)
    );
    assert!(session::window_open(&shared));
    session::close(&shared);
    assert!(!session::window_open(&shared));
}

#[test]
fn f5_restarts_from_the_console_and_a_restart_keeps_the_terminal() {
    let opened = Rc::new(Cell::new(0));
    let count = opened.clone();
    let mut runs = 0;
    let mut launch = on_terminal(move |frame, _| {
        let mut actions = HookActions::default();
        if frame == 2 {
            runs += 1;
            // The console stays open over the restart.
            if runs == 1 {
                actions.events.push(press(Key::F(2)));
            }
            actions.events.push(press(Key::F(5)));
        }
        actions.quit = frame > 2000;
        actions
    });
    launch.open_terminal = Box::new(move || {
        count.set(count.get() + 1);
        let backend: Box<dyn Backend> = Box::new(HeadlessBackend::new(60, 16));
        Ok((backend, te_api::screen::headless_caps()))
    });
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    te_api::console::write(&shared, "before the window\n");

    // A node of the first program, which lives on after the restart.
    let old = te_api::node::create(&shared, "Node", None, te_scene::Plain);
    let result = session::run(&shared, &mut host, Callbacks::default(), quick());
    assert_eq!(
        script_error(result).class,
        ErrorClass::Interrupted(Interrupt::Restart)
    );

    shared.restart();
    assert!(session::window_open(&shared));
    assert_eq!(te_api::console::lines(&shared), ["before the window"]);
    assert_eq!(te_api::node::count(&shared), 1);
    let new = te_api::node::create(&shared, "Node", Some("new"), te_scene::Plain);
    assert_eq!(new.id(), old.id(), "the same number in another program");
    // Letting go of the old one must not free the new one.
    drop(old);
    te_api::node::collect(&shared);
    assert_eq!(te_api::node::name(&shared, new.id()), "new");

    let result = session::run(&shared, &mut host, Callbacks::default(), quick());
    assert_eq!(
        script_error(result).class,
        ErrorClass::Interrupted(Interrupt::Restart)
    );
    assert_eq!(opened.get(), 1);
    session::close(&shared);
}

#[test]
fn a_reload_clears_the_error_and_the_game_goes_on() {
    let calls = Rc::new(Cell::new(0));
    let broken = Rc::new(Cell::new(true));
    let fixed = broken.clone();
    let mut saved = 0;
    let after = calls.clone();
    let shared = Shared::new(on_terminal(move |frame, grid| {
        let mut actions = HookActions::default();
        if te_gfx::raster::to_text(grid).contains("Script error") {
            saved += 1;
            if saved <= 2 {
                actions.changed = vec![PathBuf::from("main.tern")];
            }
        }
        // Some frames after the fix.
        actions.quit = after.get() >= 6 || frame > 2000;
        actions
    }));
    let mut host = MockHost::new();
    let mut reloads = 0;
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    host.reload = Some(Rc::new(move |host, changes| {
        seen.set(seen.get() + 1);
        host.log
            .push(format!("reload {}", changes[0].path.display()));
        if seen.get() == 1 {
            // Saved with a mistake still in it.
            return Some(Err(raise("still wrong")));
        }
        fixed.set(false);
        Some(Ok(()))
    }));
    reloads += 2;
    let update = failing(calls.clone(), broken);
    let result = session::run(&shared, &mut host, update_only(update), quick());
    result.unwrap();
    assert_eq!(count.get(), reloads);
    assert!(calls.get() >= 6, "{}", calls.get());
    assert_eq!(
        host.take_log(),
        [
            "terminal taken",
            "reload main.tern",
            "reload main.tern",
            "terminal given back"
        ]
    );
}

/// A terminal where Ctrl+C is typed once the flag is up.
struct CtrlC(HeadlessBackend, Rc<Cell<bool>>);

impl Backend for CtrlC {
    fn size(&self) -> (u16, u16) {
        self.0.size()
    }
    fn poll_event(&mut self, _timeout: Duration) -> std::io::Result<Option<Event>> {
        Ok(self.1.take().then(|| {
            Event::Key(KeyEvent {
                ctrl: true,
                ..KeyEvent::press(Key::Char('c'))
            })
        }))
    }
    fn present(&mut self, frame: Vec<u8>) -> std::io::Result<()> {
        self.0.present(frame)
    }
}

#[test]
fn ctrl_c_closes_a_game_and_an_error_screen_with_keyboard_interrupt() {
    for broken in [false, true] {
        let typed = Rc::new(Cell::new(false));
        let flag = typed.clone();
        let mut launch = on_terminal(|_, _| HookActions::default());
        launch.open_terminal = Box::new(move || {
            let backend = CtrlC(HeadlessBackend::new(60, 16), flag.clone());
            Ok((
                Box::new(backend) as Box<dyn Backend>,
                te_api::screen::headless_caps(),
            ))
        });
        launch.hooks = Some(Box::new(Hook(move |frame, _: &CellGrid| {
            if frame == 8 {
                typed.set(true);
            }
            HookActions {
                quit: frame > 2000,
                ..HookActions::default()
            }
        })));
        let shared = Shared::new(launch);
        let mut host = MockHost::new();
        let update = failing(Rc::new(Cell::new(0)), Rc::new(Cell::new(broken)));
        let result = session::run(&shared, &mut host, update_only(update), quick());
        // A script that opens one window after another must be able to leave, from both.
        let wanted = te_api::ErrorKind::KeyboardInterrupt;
        assert!(
            matches!(&result, Err(te_api::Error::Api(e)) if e.kind == wanted),
            "broken: {broken}, {result:?}"
        );
        assert!(!session::window_open(&shared));
    }
}

#[test]
fn the_language_is_told_when_the_terminal_is_taken() {
    let shared = Shared::new(on_terminal(|frame, _| HookActions {
        quit: frame == 1,
        ..HookActions::default()
    }));
    let mut host = MockHost::new();
    session::run(&shared, &mut host, Callbacks::default(), quick()).unwrap();
    assert_eq!(host.take_log(), ["terminal taken", "terminal given back"]);
    let shared = engine(2);
    session::run(&shared, &mut host, Callbacks::default(), quick()).unwrap();
    assert!(host.take_log().is_empty());
}

#[test]
fn on_a_terminal_the_first_frame_updates_before_it_draws() {
    let shared = Shared::new(on_terminal(|frame, _| HookActions {
        quit: frame == 0,
        ..HookActions::default()
    }));
    let mut host = MockHost::new();
    let callbacks = Callbacks {
        update: Some(MockHost::function("update", |host, _| {
            host.log.push("update".into());
            Ok(Arg::None)
        })),
        draw: Some(MockHost::function("draw", |host, _| {
            host.log.push("draw".into());
            Ok(Arg::None)
        })),
    };
    session::run(&shared, &mut host, callbacks, RunArgs::default()).unwrap();
    assert_eq!(
        host.take_log(),
        ["terminal taken", "update", "draw", "terminal given back"]
    );
}

/// A terminal whose typing the test feeds from anywhere.
struct Typed(HeadlessBackend, Rc<RefCell<VecDeque<Event>>>);

impl Backend for Typed {
    fn size(&self) -> (u16, u16) {
        self.0.size()
    }
    fn poll_event(&mut self, _timeout: Duration) -> std::io::Result<Option<Event>> {
        Ok(self.1.borrow_mut().pop_front())
    }
    fn present(&mut self, frame: Vec<u8>) -> std::io::Result<()> {
        self.0.present(frame)
    }
}

#[test]
fn a_long_callback_can_hear_ctrl_c_and_other_keys_are_not_lost() {
    let keys = Rc::new(RefCell::new(VecDeque::new()));
    let terminal = keys.clone();
    let mut launch = on_terminal(|frame, _| HookActions {
        quit: frame > 2000,
        ..HookActions::default()
    });
    launch.open_terminal = Box::new(move || {
        let backend = Typed(HeadlessBackend::new(60, 16), terminal.clone());
        Ok((
            Box::new(backend) as Box<dyn Backend>,
            te_api::screen::headless_caps(),
        ))
    });
    let shared = Shared::new(launch);
    assert!(!session::poll_ctrl_c(&shared), "no terminal yet");
    let mut host = MockHost::new();
    let engine = shared.clone();
    let calls = Cell::new(0);
    let update = MockHost::function("update", move |host, _| {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            // Typed while the callback runs.
            keys.borrow_mut().push_back(press(Key::Char('a')));
            assert!(!session::poll_ctrl_c(&engine));
            assert!(keys.borrow().is_empty(), "it was read");
        }
        if input::key_pressed(&engine, "a").unwrap() {
            host.log.push("a".into());
            // A callback that would never end, until the user gives up.
            keys.borrow_mut().push_back(Event::Key(KeyEvent {
                ctrl: true,
                ..KeyEvent::press(Key::Char('c'))
            }));
            let start = Instant::now();
            while !session::poll_ctrl_c(&engine) {
                assert!(start.elapsed() < Duration::from_secs(5));
            }
            return Err(ScriptError::interrupted(Interrupt::CtrlC));
        }
        Ok(Arg::None)
    });
    let result = session::run(&shared, &mut host, update_only(update), quick());
    assert_eq!(
        script_error(result).class,
        ErrorClass::Interrupted(Interrupt::CtrlC)
    );
    assert_eq!(
        host.take_log(),
        ["terminal taken", "a", "terminal given back"]
    );
}

#[test]
fn a_terminal_that_cannot_be_opened_is_an_error() {
    let mut launch = headless(1);
    launch.options.headless = false;
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let result = session::run(&shared, &mut host, Callbacks::default(), RunArgs::default());
    let message = result.unwrap_err().to_string();
    assert!(
        message.starts_with("OSError: te.run: cannot use the terminal"),
        "{message}"
    );
    assert!(!te_api::app::running(&shared));
}

#[test]
fn a_tween_that_fails_keeps_its_kind_and_does_not_fail_again_after_a_reload() {
    let thing = MockHost::object("thing");
    MockHost::put(&thing, "x", Arg::Int(0));
    let update = |shared: &Shared, thing: &te_api::Obj| {
        let (engine, thing) = (shared.clone(), thing.clone());
        let started = Cell::new(false);
        MockHost::function("update", move |host, _| {
            if !started.replace(true) {
                te_api::time::tween(
                    &engine,
                    host,
                    thing.clone(),
                    "x",
                    Arg::Int(1),
                    1.0,
                    "linear",
                )?;
                // Not a number any more when the tween reads it.
                MockHost::put(&thing, "x", Arg::Str("gone".into()));
            }
            Ok(Arg::None)
        })
    };

    let shared = engine(10);
    let mut host = MockHost::new();
    let callbacks = update_only(update(&shared, &thing));
    let result = session::run(&shared, &mut host, callbacks, RunArgs::default());
    let error = script_error(result);
    assert_eq!(error.kind, Some(ErrorKind::Type), "{error}");
    assert!(error.raised.is_none());

    MockHost::put(&thing, "x", Arg::Int(0));
    let mut reloaded = false;
    let mut after = 0;
    let shared = Shared::new(on_terminal(move |frame, grid| {
        let mut actions = HookActions::default();
        if te_gfx::raster::to_text(grid).contains("Script error") && !reloaded {
            reloaded = true;
            actions.changed = vec![PathBuf::from("main.tern")];
        } else if reloaded {
            after += 1;
        }
        actions.quit = after >= 20 || frame > 2000;
        actions
    }));
    host.reload = Some(Rc::new(|_, _| Some(Ok(()))));
    let callbacks = update_only(update(&shared, &thing));
    session::run(&shared, &mut host, callbacks, quick()).unwrap();
}

fn mouse(col: u16, row: u16, kind: MouseKind) -> Event {
    Event::Mouse(MouseEvent { col, row, kind })
}

#[test]
fn the_margin_around_a_screen_of_a_fixed_size_is_not_clicked() {
    use MouseKind::{Down, Moved, Up, WheelUp};
    let left = MouseButton::Left;
    // A screen of 20 x 6 in the middle of 60 x 16 starts at column 20, row 5.
    let shared = Shared::new(on_terminal(move |frame, _| {
        let events = match frame {
            2 => vec![
                mouse(0, 0, Down(left)),
                mouse(59, 15, WheelUp),
                mouse(40, 7, Down(left)),
            ],
            8 => vec![mouse(0, 0, Up(left)), mouse(40, 7, Up(left))],
            14 => vec![mouse(25, 7, Down(left))],
            // Dragged out and released there: still seen, at the edge.
            20 => vec![mouse(59, 15, Moved), mouse(59, 15, Up(left))],
            _ => Vec::new(),
        };
        HookActions {
            events,
            quit: frame == 40,
            ..HookActions::default()
        }
    }));
    let mut host = MockHost::new();
    let engine = shared.clone();
    let update = MockHost::function("update", move |host, _| {
        let at = input::mouse(&engine);
        for (happened, name) in [
            (input::mouse_pressed(&engine, "left")?, "pressed"),
            (input::mouse_released(&engine, "left")?, "released"),
            (at.wheel != 0, "wheel"),
        ] {
            if happened {
                host.log.push(format!("{name} {} {}", at.col, at.row));
            }
        }
        Ok(Arg::None)
    });
    let args = RunArgs {
        size: Some((20, 6)),
        ..quick()
    };
    session::run(&shared, &mut host, update_only(update), args).unwrap();
    assert_eq!(
        host.take_log(),
        [
            "terminal taken",
            "pressed 5 2",
            "released 19 5",
            "terminal given back"
        ]
    );
}

#[test]
fn a_game_of_few_frames_a_second_runs_at_its_speed() {
    let shared = Shared::new(on_terminal(|frame, _| HookActions {
        quit: frame == 2,
        ..HookActions::default()
    }));
    let mut host = MockHost::new();
    let steps = Rc::new(Cell::new(0));
    let count = steps.clone();
    let update = MockHost::function("update", move |_, _| {
        count.set(count.get() + 1);
        Ok(Arg::None)
    });
    let args = RunArgs {
        fps: Some(2),
        fixed_hz: Some(60),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, update_only(update), args).unwrap();
    // Two frames of half a second after the first one: 61 steps, or a few less or more.
    assert!(steps.get() >= 50, "{}", steps.get());
}
