//! The tools of a running program: the F2 console, the F3 panel with watched values, snapshots, the
//! source lines of the error screen and the watchdog.

mod common;

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use common::{Folder, Frames, golden};
use te_api::config::RunArgs;
use te_api::engine::Launch;
use te_api::error::ApiError;
use te_api::mock::MockHost;
use te_api::permissions::{Answer, Asker, Question};
use te_api::project::Project;
use te_api::session::{self, Callbacks};
use te_api::watchdog::watchdog;
use te_api::{Arg, ErrorFrame, ErrorKind, ScriptError, Shared, app, console, debug, fs, text};

fn launch(folder: &Folder, frames: u64) -> Launch {
    let mut launch = Launch::headless(Project::bare(folder.path()));
    launch.options.frames = Some(frames);
    launch
}

fn run(shared: &Shared, update: impl Fn(&Shared, u64) + 'static) {
    let mut host = MockHost::new();
    let engine = shared.clone();
    let count = Cell::new(0);
    let update = MockHost::function("update", move |_, _| {
        update(&engine, count.get());
        count.set(count.get() + 1);
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    let args = RunArgs {
        size: Some((60, 20)),
        ..RunArgs::default()
    };
    session::run(shared, &mut host, callbacks, args).unwrap();
}

/// The frames of a run of `count` frames with scripted keys.
fn frames_of(keys: &str, count: u64, update: impl Fn(&Shared, u64) + 'static) -> Vec<String> {
    let folder = Folder::new("runtime");
    let mut launch = launch(&folder, count);
    launch.options.keys = Some(keys.to_string());
    let frames = Frames::default();
    launch.hooks = Some(Box::new(frames.clone()));
    run(&Shared::new(launch), update);
    let frames = frames.0.borrow();
    frames.iter().map(te_gfx::raster::to_text).collect()
}

#[test]
fn the_console_shows_what_was_printed_and_scrolls() {
    let frames = frames_of("1:f2,3:pageup,5:pagedown,7:f2", 9, |shared, frame| {
        if frame == 0 {
            for i in 0..40 {
                console::write(shared, &format!("line {i}\n"));
            }
            console::write(shared, "\x1b[31mred\x1b[0m\tand\x07 a tab\n");
            console::write(shared, "10%\r99%\n");
            console::write(shared, "\x1b]0;title\x07done\r\n");
            console::write(shared, &format!("{}\n", "long ".repeat(20)));
            console::write(shared, "not ended yet");
        }
    });
    assert!(!frames[0].contains("Console"), "{}", frames[0]);
    let open = &frames[1];
    for wanted in [
        "Console",
        "not ended yet",
        "done",
        "99%",
        "red    and a tab",
        "line 39",
    ] {
        assert!(open.contains(wanted), "{wanted}: {open}");
    }
    assert!(!open.contains("10%") && !open.contains("title") && !open.contains("[31m"));
    assert!(!open.contains("line 20"), "{open}");
    // The bottom half, under the game.
    let title = open.lines().position(|l| l.contains("Console")).unwrap();
    assert_eq!(title, 10, "{open}");

    let back = &frames[3];
    assert!(back.contains("more below"), "{back}");
    assert!(!back.contains("not ended yet"), "{back}");
    assert!(back.contains("line 33"), "{back}");
    assert_eq!(&frames[5], open);
    assert!(!frames[7].contains("Console"));
}

#[test]
fn a_line_written_over_and_over_shows_its_last_state() {
    let folder = Folder::new("progress");
    let shared = Shared::new(launch(&folder, 1));
    for i in 0..3000 {
        console::write(&shared, &format!("\r{i} done"));
    }
    console::write(&shared, "\r");
    console::write(&shared, "all done\nwindows ends\r\n");
    assert_eq!(console::lines(&shared), ["all done", "windows ends\r"]);
}

#[test]
fn watched_values_are_in_the_panel() {
    let frames = frames_of("1:f3", 4, |shared, frame| {
        debug::watch(shared, "speed", &format!("{frame}"));
        debug::watch(shared, "where", "vec3(1.0,\n2.0, \x1b3.0)");
        debug::watch(shared, "big", &"9".repeat(100_000));
    });
    assert!(!frames[0].contains("speed"));
    let shown = &frames[3];
    assert!(shown.contains("fps") && shown.contains("nodes"), "{shown}");
    assert!(shown.contains("speed  3"), "{shown}");
    assert!(shown.contains("where  vec3(1.0, 2.0, "), "{shown}");
    assert!(shown.contains("999..."), "{shown}");
}

#[test]
fn many_watches_do_not_grow_without_end() {
    let frames = frames_of("0:f3", 2, |shared, _| {
        for i in 0..1000 {
            debug::watch(shared, &format!("value{i}"), "x");
        }
    });
    assert!(frames[1].contains("value0") && !frames[1].contains("value999"));
}

#[test]
fn snapshots_are_taken_of_the_finished_frame() {
    let folder = Folder::new("snapshot");
    let shared = Shared::new(launch(&folder, 2));
    // Before any window: what has been written so far.
    text::text(&shared, 1.0, 1.0, "before", text::TextStyle::default());
    debug::snapshot(&shared, "out/before.txt").unwrap();
    let written = std::fs::read_to_string(folder.path().join("out/before.txt")).unwrap();
    assert!(written.contains("before"), "{written}");

    run(&shared, |shared, frame| {
        if frame == 1 {
            debug::snapshot(shared, "out/a.txt").unwrap();
            debug::snapshot(shared, "out/deep/b.PNG").unwrap();
            debug::snapshot(shared, "out/c.ans").unwrap();
            // Written after the frame is drawn, so what comes later in it shows.
            text::text(shared, 0.0, 0.0, "later", text::TextStyle::default());
            app::quit(shared);
        }
    });
    let a = std::fs::read_to_string(folder.path().join("out/a.txt")).unwrap();
    assert!(a.contains("later"), "{a}");
    let png = te_gfx::io::load(folder.path().join("out/deep/b.PNG")).unwrap();
    assert!(png.width() > 100);
    let ans = std::fs::read(folder.path().join("out/c.ans")).unwrap();
    assert!(ans.contains(&0x1b));

    for (path, kind) in [
        ("out/x.gif", ErrorKind::Value),
        ("out/x", ErrorKind::Value),
        ("", ErrorKind::Value),
        ("x.png", ErrorKind::Permission),
        ("out/../x.png", ErrorKind::Permission),
        ("../x.png", ErrorKind::Permission),
    ] {
        assert_eq!(
            debug::snapshot(&shared, path).unwrap_err().kind,
            kind,
            "{path}"
        );
    }
}

#[test]
fn what_the_console_and_the_error_screen_look_like() {
    let folder = Folder::new("looks");
    folder.write("main.tern", program());
    let paint = |shared: &Shared| {
        te_api::draw::cls(shared, te_api::Rgba::rgb(40, 90, 140));
        let gold = te_api::Rgba::rgb(255, 200, 40);
        te_api::draw::circfill(shared, 30.0, 14.0, 10.0, gold);
    };
    let mut launch = launch(&folder, 3);
    launch.options.keys = Some("1:f2,1:f3".to_string());
    let frames = Frames::default();
    launch.hooks = Some(Box::new(frames.clone()));
    let shared = Shared::new(launch);
    run(&shared, move |shared, frame| {
        paint(shared);
        if frame == 0 {
            console::write(shared, "score 10\nloaded level.json\n");
            debug::watch(shared, "player", "vec2(12.0, 4.0)");
        }
    });
    golden("api-console", &frames.last());

    let mut launch = self::launch(&folder, 3);
    launch.options.overlay_on_error = true;
    launch.options.snapshot = Some(folder.path().join("out"));
    let frames = Frames::default();
    launch.hooks = Some(Box::new(frames.clone()));
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let calls = Cell::new(0);
    let update = MockHost::function("update", move |_, _| {
        paint(&engine);
        calls.set(calls.get() + 1);
        match calls.get() {
            1 => Ok(Arg::None),
            _ => Err(error_at("main.tern", 10)),
        }
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    let args = RunArgs {
        size: Some((60, 20)),
        ..RunArgs::default()
    };
    session::run(&shared, &mut host, callbacks, args).unwrap_err();
    let picture = te_gfx::io::load(folder.path().join("out/frame.png")).unwrap();
    let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/golden/api-error-screen.png");
    if std::env::var_os("TE_UPDATE_GOLDEN").is_some() {
        te_gfx::io::save_png(&picture, &reference).unwrap();
    } else {
        assert!(
            te_gfx::io::load(&reference).ok() == Some(picture),
            "api-error-screen differs from the reference"
        );
    }
}

#[test]
fn a_snapshot_asked_for_after_the_last_frame_is_still_written() {
    let folder = Folder::new("snapshot-exit");
    let shared = Shared::new(launch(&folder, 1));
    let mut host = MockHost::new();
    let root_object = MockHost::object("root");
    let root = host.node(&shared, &root_object, te_scene::Plain);
    let app = app::new_app(&shared, root.id(), RunArgs::default());
    let engine = shared.clone();
    MockHost::method(&root_object, te_api::Virtual::Exit, move |_, _| {
        text::text(&engine, 0.0, 0.0, "goodbye", text::TextStyle::default());
        debug::snapshot(&engine, "out/exit.txt").unwrap();
        Ok(Arg::None)
    });
    session::run_app(&shared, &mut host, app, root_object).unwrap();
    let written = std::fs::read_to_string(folder.path().join("out/exit.txt")).unwrap();
    assert!(written.contains("goodbye"), "{written}");
}

/// A script error at `line` of `file`, as a language reports it.
fn error_at(file: &str, line: u32) -> ScriptError {
    let mut error = ScriptError::from(ApiError::value("boom"));
    error.traceback = format!(
        "Traceback (most recent call last):\n  File \"{file}\", line {line}, in update\n\
         ValueError: boom"
    );
    error.frames = vec![ErrorFrame {
        file: file.to_string(),
        line,
        function: "update".to_string(),
    }];
    error
}

/// The error screen of a run whose `update` fails with `error`.
fn error_screen(folder: &Folder, size: (u16, u16), error: ScriptError) -> te_term::CellGrid {
    let mut launch = launch(folder, 3);
    launch.options.snapshot = Some(folder.path().join("out"));
    launch.options.overlay_on_error = true;
    launch.options.size = Some(size);
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let update = MockHost::function("update", move |_, _| Err(error.clone()));
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    session::run(&shared, &mut host, callbacks, RunArgs::default()).unwrap_err();
    let text = std::fs::read_to_string(folder.path().join("out/frame.txt")).unwrap();
    let mut grid = te_term::CellGrid::new(size.0, size.1);
    for (row, line) in (0..).zip(text.lines()) {
        grid.put_text(0, row, line, te_term::Style::default());
    }
    grid
}

fn program() -> String {
    let mut lines: Vec<String> = (1..=20).map(|i| format!("value_{i} = {i}")).collect();
    lines[9] = format!("\tresult = divide(value_9, 0)  # {}", "x".repeat(100));
    lines.join("\n") + "\n"
}

#[test]
fn the_error_screen_shows_the_source_of_the_project() {
    let folder = Folder::new("source");
    let file = folder.write("game/main.tern", program());
    for name in ["game/main.tern", file.to_str().unwrap()] {
        let text = te_gfx::raster::to_text(&error_screen(&folder, (60, 20), error_at(name, 10)));
        for wanted in [
            "Script error",
            "game/main.tern:10 in update",
            "   8  value_8 = 8",
            "> 10      result = divide(value_9, 0)",
            "xxx...",
            "  12  value_12 = 12",
            "ValueError: boom",
            "Esc quit",
        ] {
            assert!(text.contains(wanted), "{wanted}: {text}");
        }
        assert!(!text.contains("value_13"), "{text}");
    }
    // Less around the line when there is little room, and none when there is hardly any.
    let small = te_gfx::raster::to_text(&error_screen(
        &folder,
        (60, 14),
        error_at("game/main.tern", 10),
    ));
    assert!(
        small.contains("> 10") && !small.contains("value_8 "),
        "{small}"
    );
    let tiny = te_gfx::raster::to_text(&error_screen(
        &folder,
        (60, 8),
        error_at("game/main.tern", 10),
    ));
    assert!(
        !tiny.contains("> 10") && tiny.contains("ValueError: boom"),
        "{tiny}"
    );
    for size in [(1, 1), (9, 4), (12, 9)] {
        error_screen(&folder, size, error_at("game/main.tern", 10));
    }
}

#[test]
fn only_files_of_the_project_are_shown() {
    let folder = Folder::new("source-inside");
    let outside = Folder::new("source-outside");
    let secret = outside.write("secret.txt", "the password is swordfish\n");
    let up = format!(
        "../{}/secret.txt",
        outside.path().file_name().unwrap().to_str().unwrap()
    );
    folder.write("main.tern", "pass\n");
    for (file, line) in [
        (secret.to_str().unwrap(), 1),
        (up.as_str(), 1),
        ("<string>", 1),
        ("missing.tern", 3),
        ("main.tern", 0),
        ("main.tern", 4_000_000_000),
        (".", 1),
    ] {
        let grid = error_screen(&folder, (60, 20), error_at(file, line));
        let text = te_gfx::raster::to_text(&grid);
        assert!(
            !text.contains("swordfish") && !text.contains("> "),
            "{text}"
        );
        assert!(text.contains("Script error"), "{text}");
    }
    // The innermost place that can be shown is.
    let mut error = error_at("main.tern", 1);
    error.frames.push(ErrorFrame {
        file: secret.to_str().unwrap().to_string(),
        line: 1,
        function: "helper".to_string(),
    });
    let text = te_gfx::raster::to_text(&error_screen(&folder, (60, 20), error));
    assert!(
        text.contains("main.tern:1 in update") && !text.contains("swordfish"),
        "{text}"
    );
}

/// Takes its time to say yes.
struct Slow;

impl Asker for Slow {
    fn ask(&mut self, _question: &Question) -> Option<Answer> {
        std::thread::sleep(Duration::from_millis(300));
        Some(Answer::Once)
    }
}

#[test]
fn the_time_a_question_takes_is_not_the_scripts() {
    let folder = Folder::new("watchdog");
    folder.write("data.txt", "x");
    let mut launch = launch(&folder, 1);
    launch.options.headless = false;
    launch.asker = Box::new(Slow);
    let shared = Shared::new(launch);
    let dog = watchdog(&shared);
    dog.set_budget(Some(Duration::from_millis(200)));
    let _scope = dog.scope(1);
    assert_eq!(fs::read_text(&shared, "data.txt").unwrap(), "x");
    assert!(!dog.expired());
}

#[test]
fn a_deadline_too_far_to_tell_is_none() {
    let folder = Folder::new("forever");
    let shared = Shared::new(launch(&folder, 1));
    let dog = watchdog(&shared);
    for budget in [Duration::MAX, Duration::from_secs(u64::MAX / 2)] {
        dog.set_budget(Some(budget));
        let _scope = dog.scope(10);
        let pause = dog.pause();
        drop(pause);
        assert!(!dog.expired());
    }
}

#[test]
fn a_line_logged_before_there_is_a_window_reaches_the_console() {
    let folder = Folder::new("logged");
    let shared = Shared::new(launch(&folder, 1));
    debug::log(&shared, "before the window");
    assert_eq!(console::lines(&shared), ["before the window"]);
}
