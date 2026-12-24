//! The clipboard: what a program sets is what it gets, and an open window hands it to the terminal.

mod common;

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::time::Duration;

use common::engine;
use te_api::config::RunArgs;
use te_api::engine::Launch;
use te_api::mock::MockHost;
use te_api::project::Project;
use te_api::session::{self, Callbacks};
use te_api::{Arg, Backend, Event, Shared, app, input};
use te_term::HeadlessBackend;

/// A terminal in memory that keeps every byte sent to it.
struct Recording {
    inner: HeadlessBackend,
    sent: Rc<RefCell<Vec<u8>>>,
}

impl Backend for Recording {
    fn size(&self) -> (u16, u16) {
        self.inner.size()
    }
    fn poll_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        self.inner.poll_event(timeout)
    }
    fn present(&mut self, frame: Vec<u8>) -> io::Result<()> {
        self.sent.borrow_mut().extend_from_slice(&frame);
        self.inner.present(frame)
    }
}

#[test]
fn set_and_get_without_a_window() {
    let shared = engine(1);
    assert_eq!(input::clipboard_get(&shared), "");
    input::clipboard_set(&shared, "hello\nworld \u{e9}");
    assert_eq!(input::clipboard_get(&shared), "hello\nworld \u{e9}");
    let long = "x".repeat(3 << 20);
    input::clipboard_set(&shared, &long);
    assert_eq!(input::clipboard_get(&shared).len(), long.len());
}

#[test]
fn a_window_sends_it_to_the_terminal() {
    let sent: Rc<RefCell<Vec<u8>>> = Rc::default();
    let record = sent.clone();
    let mut launch = Launch::new(Project::bare(std::env::temp_dir()));
    launch.data_dir = None;
    launch.stdout = Box::new(io::sink());
    launch.open_terminal = Box::new(move || {
        let backend: Box<dyn Backend> = Box::new(Recording {
            inner: HeadlessBackend::new(40, 10),
            sent: record.clone(),
        });
        Ok((backend, te_api::screen::headless_caps()))
    });
    let shared = Shared::new(launch);
    let mut host = MockHost::new();
    let engine = shared.clone();
    let update = MockHost::function("update", move |_, _| {
        input::clipboard_set(&engine, "copied");
        input::clipboard_set(&engine, &"x".repeat(3 << 20));
        app::quit(&engine);
        Ok(Arg::None)
    });
    let callbacks = Callbacks {
        update: Some(update),
        draw: None,
    };
    session::run(&shared, &mut host, callbacks, RunArgs::default()).unwrap();
    let text = String::from_utf8_lossy(&sent.borrow()).into_owned();
    // "copied" in base64; what is too long is not sent.
    assert_eq!(
        text.matches("\x1b]52;c;Y29waWVk\x07").count(),
        1,
        "{text:?}"
    );
    assert_eq!(text.matches("\x1b]52;").count(), 1);
}
