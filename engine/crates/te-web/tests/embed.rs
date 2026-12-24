//! The browser inside a web view of the widgets.

mod common;

use std::time::{Duration, Instant};

use common::{Reply, Server};
use te_core::cell::CellGrid;
use te_core::input::{Event, Key, KeyEvent, MouseButton, MouseEvent, MouseKind};
use te_ui::{Ui, UiEvent, Widget, WidgetId};

/// A web view between two buttons.
struct Panel {
    ui: Ui,
    grid: CellGrid,
    view: WidgetId,
    before: WidgetId,
    after: WidgetId,
}

impl Panel {
    fn new(address: &str) -> Panel {
        Panel::with(te_web::widget(address))
    }

    fn with(web: Widget) -> Panel {
        let mut ui = Ui::new();
        let root = ui.root();
        let before = ui.add(root, Widget::button("before"));
        let view = ui.add(root, web.grow(1.0));
        let after = ui.add(root, Widget::button("after"));
        ui.set_focus(Some(view));
        let mut panel = Panel {
            ui,
            grid: CellGrid::new(60, 16),
            view,
            before,
            after,
        };
        panel.settle();
        panel
    }

    /// Waits for what is loading and gives the screen.
    fn settle(&mut self) -> String {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            self.ui.draw(&mut self.grid);
            if !self.ui.is_loading(self.view) {
                break;
            }
            assert!(Instant::now() < end, "still loading");
            std::thread::sleep(Duration::from_millis(2));
        }
        self.ui.draw(&mut self.grid);
        te_gfx::raster::to_text(&self.grid)
    }

    fn event(&mut self, event: Event) -> (bool, String) {
        let used = self.ui.handle(&event);
        (used, self.settle())
    }

    fn press(&mut self, key: Key) -> String {
        self.event(Event::Key(KeyEvent::press(key))).1
    }

    fn mouse(&mut self, kind: MouseKind, col: u16, row: u16) -> String {
        self.event(Event::Mouse(MouseEvent { col, row, kind })).1
    }

    fn address(&self) -> &str {
        self.ui.text(self.view).unwrap()
    }
}

fn site() -> Server {
    Server::start(|request| match request.path.as_str() {
        "/" => Reply::html(
            "<title>Front</title><h1>Front page</h1><p><a href=/one>first link</a>\
             <p><a href=/two>second link</a>",
        ),
        "/long" => {
            let rows: String = (1..=60).map(|n| format!("<p>row number {n}")).collect();
            Reply::html(rows)
        }
        path => Reply::html(format!("<p>this is {path}<p><a href=/>to the front</a>")),
    })
}

#[test]
fn a_page_is_shown_and_used_inside_the_interface() {
    let server = site();
    let mut panel = Panel::new(&server.url("/"));
    let text = panel.settle();
    let rows: Vec<&str> = text.lines().collect();
    assert!(rows[0].contains("before"), "{text}");
    assert!(text.contains("Front page"), "{text}");
    // A status line, and no bars above.
    assert!(rows[14].starts_with(" All · f links · / find"), "{text}");
    assert!(!text.contains('×') && !text.contains('↻'), "{text}");

    // Tab goes through the links; Enter follows one and the interface hears of it.
    panel.press(Key::Tab);
    let text = panel.press(Key::Tab);
    assert!(text.contains(&server.url("/two")), "{text}");
    assert!(panel.ui.take_events().is_empty());
    let text = panel.press(Key::Enter);
    assert!(text.contains("this is /two"), "{text}");
    assert_eq!(panel.address(), server.url("/two"));
    assert_eq!(panel.ui.take_events(), [UiEvent::Change(panel.view)]);
    let text = panel.press(Key::Backspace);
    assert!(text.contains("Front page"), "{text}");
    assert_eq!(panel.ui.take_events(), [UiEvent::Change(panel.view)]);
    // There is nothing before it: the key is not the view's.
    assert!(!panel.event(Event::Key(KeyEvent::press(Key::Backspace))).0);

    // Past the last link the focus moves on, and back.
    panel.press(Key::Tab);
    panel.press(Key::Tab);
    assert_eq!(panel.ui.focus(), Some(panel.view));
    let text = panel.press(Key::Tab);
    assert_eq!(panel.ui.focus(), Some(panel.after), "{text}");
    assert!(!text.contains(&server.url("/two")), "{text}");
    panel.ui.set_focus(Some(panel.view));
    let mut back = KeyEvent::press(Key::Tab);
    back.shift = true;
    panel.event(Event::Key(back));
    panel.event(Event::Key(back));
    panel.event(Event::Key(back));
    assert_eq!(panel.ui.focus(), Some(panel.before));
}

#[test]
fn keys_of_a_whole_browser_are_left_to_the_program() {
    let server = site();
    let mut panel = Panel::new(&server.url("/"));
    assert!(panel.ui.add_shortcut("q", "leave"));
    assert!(panel.ui.add_shortcut("j", "never"));
    panel.press(Key::Char('j'));
    assert!(panel.ui.take_events().is_empty());
    panel.press(Key::Char('q'));
    assert_eq!(panel.ui.take_events(), [UiEvent::Shortcut("leave".into())]);
    let text = panel.press(Key::Char('t'));
    assert!(text.contains("Front page"), "{text}");
    // Numbered links work, and in an only tab there is no other to open them in.
    let text = panel.press(Key::Char('F'));
    assert!(text.contains("Type a number to open:"), "{text}");
    let text = panel.press(Key::Char('1'));
    assert!(text.contains("this is /one"), "{text}");
}

#[test]
fn the_program_goes_where_it_wants_but_not_to_files() {
    let server = site();
    let mut panel = Panel::new(&server.url("/"));
    panel.ui.set_text(panel.view, &server.url("/long"));
    let text = panel.settle();
    assert!(text.contains("row number 1"), "{text}");
    assert!(panel.ui.take_events().is_empty());

    let text = panel.mouse(MouseKind::WheelDown, 5, 5);
    assert!(!text.contains("row number 1 "), "{text}");
    panel.press(Key::End);
    let text = panel.settle();
    assert!(text.contains("row number 60"), "{text}");

    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pages/news.html");
    panel.ui.set_text(panel.view, file);
    let text = panel.settle();
    assert!(text.contains("local files cannot be opened"), "{text}");
    assert_eq!(panel.address(), server.url("/long"));

    // A click follows a link.
    panel.ui.set_text(panel.view, &server.url("/"));
    let text = panel.settle();
    let row = text
        .lines()
        .position(|l| l.contains("second link"))
        .unwrap();
    let line = text.lines().nth(row).unwrap();
    let col = line[..line.find("second").unwrap()].chars().count();
    let text = panel.mouse(MouseKind::Down(MouseButton::Left), col as u16, row as u16);
    assert!(text.contains("this is /two"), "{text}");
    assert_eq!(panel.ui.take_events(), [UiEvent::Change(panel.view)]);
}

#[test]
fn the_pages_of_the_browser_speak_of_what_it_has() {
    let mut panel = Panel::new("about:home");
    let text = panel.settle();
    assert!(text.contains("Terminal Engine browser"), "{text}");
    assert!(!text.contains("Press o"), "{text}");
    panel.press(Key::Tab);
    let text = panel.press(Key::Enter);
    assert!(text.contains("Moving"), "{text}");
    assert_eq!(panel.address(), "about:help");
    assert!(!text.contains("Ctrl+L") && !text.contains("Tabs"), "{text}");
}

#[test]
fn a_browser_told_to_hold_what_it_is_given_does_not_reach_this_computer() {
    let server = site();
    let held = te_web::Config {
        public_only: true,
        ..te_web::Config::embedded()
    };
    let mut panel = Panel::with(te_web::widget_with(&server.url("/"), held));
    let text = panel.settle();
    assert!(!text.contains("Front page"), "{text}");
    assert!(text.contains("may not reach this computer"), "{text}");
    assert!(server.paths().is_empty(), "{:?}", server.paths());
    // Writing the address again, or another of the same machine, is the same.
    panel.ui.set_text(panel.view, &server.url("/one"));
    panel.settle();
    assert!(server.paths().is_empty(), "{:?}", server.paths());
}
