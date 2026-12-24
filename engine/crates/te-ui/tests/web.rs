//! Web views: what reaches the browser inside one, and what the interface keeps for itself. The browser
//! here is a stand-in that writes down what it is given.

mod common;

use std::sync::{Arc, Mutex, MutexGuard};

use common::Screen;
use te_core::cell::{Cell, CellGrid, Style};
use te_core::input::{Event, Key, MouseButton, MouseEvent, MouseKind};
use te_ui::{UiEvent, WebSurface, Widget, WidgetId};

/// What the stand-in was asked, and what it answers.
#[derive(Debug, Default)]
struct Log {
    url: String,
    opened: Vec<String>,
    keys: Vec<Key>,
    mouse: Vec<(MouseKind, u16, u16)>,
    size: (u16, u16),
    focused: bool,
    busy: bool,
    /// Where the next draw finds the page to be, as after a redirect.
    moves_to: Option<String>,
    /// Whether the wheel has somewhere to go.
    scrolls: bool,
}

#[derive(Debug, Clone, Default)]
struct Fake(Arc<Mutex<Log>>);

impl Fake {
    fn log(&self) -> MutexGuard<'_, Log> {
        self.0.lock().unwrap()
    }
}

impl WebSurface for Fake {
    fn url(&self) -> String {
        self.log().url.clone()
    }

    fn open(&mut self, address: &str) {
        let mut log = self.log();
        log.opened.push(address.to_string());
        if address != "refused" {
            log.url = format!("web:{address}");
        }
    }

    fn handle(&mut self, event: &Event) -> bool {
        let mut log = self.log();
        match event {
            Event::Key(key) => {
                log.keys.push(key.key);
                if key.key == Key::Enter {
                    log.url = "web:link".into();
                }
                !matches!(key.key, Key::Tab | Key::Esc | Key::Up)
            }
            Event::Mouse(m) => {
                log.mouse.push((m.kind, m.col, m.row));
                match m.kind {
                    MouseKind::WheelUp | MouseKind::WheelDown => log.scrolls,
                    _ => true,
                }
            }
            _ => false,
        }
    }

    fn draw(&mut self, grid: &mut CellGrid, focused: bool) {
        let mut log = self.log();
        log.size = (grid.cols(), grid.rows());
        log.focused = focused;
        if let Some(url) = log.moves_to.take() {
            log.url = url;
        }
        for (x, ch) in (0..).zip(log.url.chars()) {
            let style = Style::default();
            grid.set(x, 0, Cell { ch, style });
        }
    }

    fn busy(&self) -> bool {
        self.log().busy
    }
}

/// A button, a web view and another button, one below the other.
fn page() -> (Screen, Fake, WidgetId, [WidgetId; 2]) {
    let fake = Fake::default();
    let mut screen = Screen::new(30, 12);
    let root = screen.ui.root();
    let before = screen.ui.add(root, Widget::button("before"));
    let view = screen.ui.add(
        root,
        Widget::web_view_with("start", Box::new(fake.clone())).grow(1.0),
    );
    let after = screen.ui.add(root, Widget::button("after"));
    screen.draw();
    (screen, fake, view, [before, after])
}

#[test]
fn it_draws_in_its_place_and_takes_the_keys_it_wants() {
    let (mut screen, fake, view, [before, after]) = page();
    assert_eq!(screen.row(1).trim_end(), "web:start");
    assert_eq!(fake.log().size, (30, 10));
    assert_eq!(screen.ui.text(view), Some("web:start"));
    assert_eq!(screen.ui.focus(), Some(before));
    assert!(!fake.log().focused);

    screen.key(Key::Tab);
    assert_eq!(screen.ui.focus(), Some(view));
    screen.draw();
    assert!(fake.log().focused);
    assert!(screen.key(Key::Char('j')));
    assert!(screen.key(Key::Down));
    assert_eq!(screen.ui.focus(), Some(view));
    // What it has no use for is the interface's: Tab and an arrow move on.
    screen.key(Key::Tab);
    assert_eq!(screen.ui.focus(), Some(after));
    screen.shift(Key::Tab);
    screen.key(Key::Up);
    assert_eq!(screen.ui.focus(), Some(before));
    assert_eq!(
        fake.log().keys,
        [Key::Char('j'), Key::Down, Key::Tab, Key::Up]
    );
    assert!(screen.events().is_empty());
}

#[test]
fn the_address_is_read_and_written() {
    let (mut screen, fake, view, _) = page();
    // The program goes somewhere: no event, and writing it again does not load it again.
    screen.ui.set_text(view, "docs");
    screen.ui.set_text(view, "docs");
    assert_eq!(screen.ui.text(view), Some("web:docs"));
    screen.draw();
    assert_eq!(fake.log().opened, ["start", "docs"]);
    assert!(screen.events().is_empty());

    // The page turns out to be elsewhere: that is news, and still not a reason to load it again.
    fake.log().moves_to = Some("web:docs/index".into());
    screen.draw();
    assert_eq!(screen.events(), [UiEvent::Change(view)]);
    screen.ui.set_text(view, "docs");
    screen.ui.set_text(view, "web:docs/index");
    assert_eq!(fake.log().opened.len(), 2);

    // The user follows a link: then the program may send it back.
    screen.ui.set_focus(Some(view));
    screen.key(Key::Enter);
    assert_eq!(screen.events(), [UiEvent::Change(view)]);
    assert_eq!(screen.ui.text(view), Some("web:link"));
    screen.ui.set_text(view, "docs");
    assert_eq!(fake.log().opened, ["start", "docs", "docs"]);

    // What cannot be opened is tried once.
    screen.ui.set_text(view, "refused");
    screen.ui.set_text(view, "refused");
    assert_eq!(fake.log().opened.len(), 4);
    assert_eq!(screen.ui.text(view), Some("web:docs"));

    assert!(!screen.ui.is_loading(view));
    fake.log().busy = true;
    assert!(screen.ui.is_loading(view));
}

#[test]
fn the_mouse_is_measured_from_the_view() {
    let (mut screen, fake, view, [before, _]) = page();
    screen.click(4, 3);
    assert_eq!(screen.ui.focus(), Some(view));
    let down = MouseKind::Down(MouseButton::Left);
    let up = MouseKind::Up(MouseButton::Left);
    assert_eq!(fake.log().mouse, [(down, 4, 2), (up, 4, 2)]);
    fake.log().mouse.clear();

    screen.mouse(5, 4, MouseKind::Moved);
    screen.mouse(5, 4, MouseKind::Down(MouseButton::Middle));
    // Leaving it says so, with a place outside.
    screen.mouse(0, 0, MouseKind::Moved);
    assert_eq!(screen.ui.hovered(), Some(before));
    assert_eq!(
        fake.log().mouse,
        [
            (MouseKind::Moved, 5, 3),
            (MouseKind::Down(MouseButton::Middle), 5, 3),
            (MouseKind::Moved, u16::MAX, u16::MAX),
        ]
    );
}

#[test]
fn the_wheel_goes_on_to_what_holds_a_page_at_its_end() {
    let fake = Fake::default();
    let mut screen = Screen::new(30, 6);
    let root = screen.ui.root();
    screen.ui.add(
        root,
        Widget::scroll_view().grow(1.0).children([
            Widget::web_view_with("x", Box::new(fake.clone())).height(5),
            Widget::label("one\ntwo\nthree\nfour\nfive\nlast"),
        ]),
    );
    screen.draw();
    fake.log().scrolls = true;
    screen.mouse(2, 2, MouseKind::WheelDown);
    assert!(screen.row(0).starts_with("web:x"), "{}", screen.text());
    fake.log().scrolls = false;
    screen.mouse(2, 2, MouseKind::WheelDown);
    assert!(!screen.text().contains("web:x"), "{}", screen.text());
    assert_eq!(fake.log().mouse.len(), 2);
}

#[test]
fn any_size_can_be_drawn() {
    for (cols, rows) in [(0, 0), (1, 1), (3, 2), (200, 3)] {
        let fake = Fake::default();
        let mut screen = Screen::new(cols, rows);
        let root = screen.ui.root();
        screen
            .ui
            .add(root, Widget::web_view_with("x", Box::new(fake.clone())));
        screen.draw();
        screen.event(Event::Mouse(MouseEvent {
            col: 0,
            row: 0,
            kind: MouseKind::Down(MouseButton::Left),
        }));
    }
    // Far larger than the screen: what it draws on is bounded.
    let fake = Fake::default();
    let mut screen = Screen::new(20, 5);
    let root = screen.ui.root();
    screen.ui.add(
        root,
        Widget::scroll_view().grow(1.0).child(
            Widget::web_view_with("x", Box::new(fake.clone()))
                .width(u16::MAX)
                .height(u16::MAX),
        ),
    );
    screen.draw();
    let size = fake.log().size;
    assert!(size.0 <= 256 && size.1 <= 256, "{size:?}");
}
