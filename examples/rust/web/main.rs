//! Example: a web view of the light browser inside a program made of `te-ui` widgets, with an address
//! field and buttons of its own.
//!
//! Usage, from the root of the repository:
//!   cargo run --release --manifest-path engine/Cargo.toml -p te-examples --example web --
//!       [ADDRESS] [--headless] [--frames N] [--snapshot FILE.png]
//!
//! It starts at ADDRESS, or at the help page of the browser. In the page, the arrows scroll, Tab goes from
//! link to link and on to the other controls, and f numbers the links. Ctrl+L goes to the address field,
//! Ctrl+Q leaves.
//!
//! `--headless` uses no terminal and no network: a script presses the buttons, follows a link of a page of
//! the browser and writes an address, and fails unless it ends where expected. `--snapshot` implies it,
//! and `--frames` asks for at least that many frames.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use te_core::logging;
use te_term::cell::CellGrid;
use te_term::{
    App, Backend, Control, CrosstermBackend, Event, FrameInfo, HeadlessBackend, Key, KeyEvent,
    MouseButton, MouseEvent, MouseKind, RunOptions, run,
};
use te_ui::{Border, Ui, UiEvent, Widget, WidgetId};

const USAGE: &str = "Usage: web [ADDRESS] [--headless] [--frames N] [--snapshot FILE.png]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (90, 30);
const START: &str = "about:help";
const HINT: &str =
    "Tab: next link or control · f numbers the links · Ctrl+L address · Ctrl+Q quits";

struct Browsing {
    ui: Ui,
    address: WidgetId,
    start: WidgetId,
    help: WidgetId,
    quit_button: WidgetId,
    page: WidgetId,
    status: WidgetId,
    quit: bool,
    /// Times the page went to another address by itself or by what was done in it.
    moves: usize,
    /// The events of a headless run, one for each frame once the page is there.
    script: VecDeque<Event>,
    /// Set in a headless run: the frames after which it ends.
    frames: Option<u64>,
}

impl Browsing {
    fn new(address: &str) -> Browsing {
        let mut ui = Ui::new();
        let root = ui.root();
        let bar = ui.add(root, Widget::hbox().gap(1));
        let field = ui.add(
            bar,
            Widget::text_input("")
                .placeholder("Address or words to search")
                .grow(1.0),
        );
        let start = ui.add(bar, Widget::button("Start"));
        let help = ui.add(bar, Widget::button("Help"));
        let quit_button = ui.add(bar, Widget::button("Quit"));
        let panel = ui.add(
            root,
            Widget::panel("Page")
                .border(Border::Round)
                .padding(0)
                .grow(1.0),
        );
        // The web view: everything it needs to browse is inside.
        let page = ui.add(panel, te_web::widget(address).grow(1.0));
        let status = ui.add(root, Widget::label(HINT).wrap(false));
        ui.add_shortcut("ctrl+l", "address");
        ui.add_shortcut("ctrl+q", "quit");
        ui.set_focus(Some(page));
        let mut app = Browsing {
            ui,
            address: field,
            start,
            help,
            quit_button,
            page,
            status,
            quit: false,
            moves: 0,
            script: VecDeque::new(),
            frames: None,
        };
        app.show_address();
        app
    }

    /// Writes in the field where the page is.
    fn show_address(&mut self) {
        let url = self.ui.text(self.page).unwrap_or_default().to_string();
        self.ui.set_text(self.address, &url);
    }

    fn go(&mut self, address: &str) {
        self.ui.set_text(self.page, address);
        self.show_address();
        self.ui.set_focus(Some(self.page));
    }

    /// Does what the user did with the widgets.
    fn act(&mut self) {
        for event in self.ui.take_events() {
            match event {
                UiEvent::Change(id) if id == self.page => {
                    self.moves += 1;
                    self.show_address();
                }
                UiEvent::Submit(id) if id == self.address => {
                    let typed = self.ui.text(id).unwrap_or_default().to_string();
                    self.go(&typed);
                }
                UiEvent::Click(id) if id == self.start => self.go("about:home"),
                UiEvent::Click(id) if id == self.help => self.go(START),
                UiEvent::Click(id) if id == self.quit_button => self.quit = true,
                UiEvent::Shortcut(name) => match name.as_str() {
                    "address" => self.ui.set_focus(Some(self.address)),
                    "quit" => self.quit = true,
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn draw(&mut self, grid: &mut CellGrid) {
        grid.clear();
        self.ui.draw(grid);
        // Drawing is when the page takes in what arrived.
        self.act();
        let status = if self.ui.is_loading(self.page) {
            "Loading…"
        } else {
            HINT
        };
        self.ui.set_text(self.status, status);
    }
}

impl App for Browsing {
    fn event(&mut self, event: &Event) -> Control {
        self.ui.handle(event);
        self.act();
        if self.quit {
            Control::Quit
        } else {
            Control::Continue
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        self.draw(grid);
        let Some(frames) = self.frames else {
            return Control::Continue;
        };
        if self.ui.is_loading(self.page) {
            // A headless run has no frame limit: do not spin while waiting.
            std::thread::sleep(Duration::from_millis(2));
        } else if let Some(event) = self.script.pop_front() {
            if self.event(&event) == Control::Quit {
                return Control::Quit;
            }
            self.draw(grid);
        } else if info.frame >= frames {
            return Control::Quit;
        }
        Control::Continue
    }
}

fn key(key: Key) -> Event {
    Event::Key(KeyEvent::press(key))
}

fn ctrl(c: char) -> Event {
    let mut event = KeyEvent::press(Key::Char(c));
    (event.ctrl, event.text) = (true, None);
    Event::Key(event)
}

fn typed(text: &str) -> impl Iterator<Item = Event> + '_ {
    text.chars().map(|c| {
        let mut event = KeyEvent::press(Key::Char(te_core::input::lower(c)));
        event.text = Some(c);
        Event::Key(event)
    })
}

/// A click in the middle of a widget, where the layout puts it.
fn click(app: &mut Browsing, id: WidgetId) -> [Event; 2] {
    app.ui.layout(HEADLESS.0, HEADLESS.1);
    let rect = app.ui.rect(id);
    let col = (rect.x + rect.w / 2) as u16;
    let row = (rect.y + rect.h / 2) as u16;
    [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ]
    .map(|kind| Event::Mouse(MouseEvent { col, row, kind }))
}

/// What a headless run does, only with the pages the browser writes itself.
fn script(app: &mut Browsing) {
    let mut events = vec![key(Key::Down), key(Key::Down)];
    events.extend(click(app, app.start));
    // The start page has one link, to the help: Tab chooses it and Enter follows it.
    events.extend([key(Key::Tab), key(Key::Enter)]);
    events.extend([ctrl('l'), ctrl('a')]);
    events.extend(typed("about:home"));
    events.push(key(Key::Enter));
    events.extend(click(app, app.help));
    app.script = events.into();
}

struct Args {
    address: Option<String>,
    headless: bool,
    frames: Option<u64>,
    snapshot: Option<PathBuf>,
}

fn read_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        address: None,
        headless: false,
        frames: None,
        snapshot: None,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--headless" => out.headless = true,
            "--snapshot" => {
                out.snapshot = Some(PathBuf::from(value()?));
                out.headless = true;
            }
            "--frames" => {
                out.frames = Some(value()?.parse().map_err(|_| "--frames needs a number")?);
            }
            other if other.starts_with('-') => return Err(format!("unknown option: {other}")),
            address => out.address = Some(address.to_string()),
        }
    }
    Ok(out)
}

/// Runs the script on a virtual screen and checks where it ended.
fn headless(args: &Args) -> Result<String, String> {
    let mut app = Browsing::new(START);
    script(&mut app);
    app.frames = Some(args.frames.unwrap_or(0));
    let mut backend = HeadlessBackend::new(HEADLESS.0, HEADLESS.1);
    let options = RunOptions {
        fps: 0,
        max_frames: None,
        max_duration: Some(Duration::from_secs(60)),
    };
    let stats = run(&mut backend, &mut app, options).map_err(|e| e.to_string())?;
    let mut grid = CellGrid::new(backend.size().0, backend.size().1);
    app.draw(&mut grid);
    if let Some(path) = &args.snapshot {
        let picture = te_gfx::raster::render(&grid);
        te_gfx::io::save_png(&picture, path).map_err(|e| e.to_string())?;
    }
    if !app.script.is_empty() {
        return Err(format!("out of time: {} events left", app.script.len()));
    }
    let at = app.ui.text(app.page).unwrap_or_default();
    let field = app.ui.text(app.address).unwrap_or_default();
    // Only the link was followed in the page: the buttons and the field are the program's own doing.
    if (at, field, app.moves) != (START, START, 1) {
        return Err(format!(
            "ended at {at:?}, the field says {field:?}, links followed: {}",
            app.moves
        ));
    }
    Ok(format!(
        "Frames: {}. Both buttons, a link of the page and the address field worked.",
        stats.frames
    ))
}

/// Runs in the terminal.
fn interactive(args: &Args) -> io::Result<()> {
    let mut app = Browsing::new(args.address.as_deref().unwrap_or(START));
    let mut backend = CrosstermBackend::enter()?;
    let options = RunOptions {
        fps: 30,
        max_frames: args.frames,
        max_duration: None,
    };
    run(&mut backend, &mut app, options)?;
    Ok(())
}

fn main() -> ExitCode {
    let args = match read_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = logging::init_file(Path::new("logs/tern.log")) {
        eprintln!("warning: no event log: {e}");
    }
    let result = if args.headless {
        headless(&args).map(Some)
    } else {
        interactive(&args).map(|()| None).map_err(|e| e.to_string())
    };
    match result {
        Ok(report) => {
            if let Some(report) = report {
                println!("{report}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headless_script_browses() {
        let args = read_args(["--headless".to_string()].into_iter()).unwrap();
        headless(&args).unwrap();
    }
}
