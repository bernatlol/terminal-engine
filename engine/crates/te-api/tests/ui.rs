//! `te.ui`: the widgets as nodes, what they are set to, the calls they make, and how they look.

mod common;

use std::cell::RefCell;
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{Folder, golden};
use te_api::config::{ColorChoice, ModeChoice, RunArgs};
use te_api::image::Image;
use te_api::mock::{MockHost, mock};
use te_api::node::{self, NodeHandle};
use te_api::project::Project;
use te_api::session::{self, HookActions, RunHooks};
use te_api::ui::{self, Callback, Property as P, UiValue as V, WidgetClass as C};
use te_api::{
    Arg, ErrorKind, Event, Key, KeyEvent, Launch, MouseButton, MouseEvent, MouseKind, Obj, Rgba,
    Shared, Virtual, app, input, time,
};
use te_gfx::encode::{ColorDepth, Mode};
use te_term::{CellGrid, Color};

/// What a test does at a frame: it sees the frame just drawn and gives the events for the next, or
/// nothing to close the window.
type Script = Box<dyn FnMut(u64, &CellGrid) -> Option<Vec<Event>>>;

/// For a test that waits: more frames than it can use.
const ENDLESS: u64 = u64::MAX;
/// How long it waits before it gives up, far more than the slowest machine needs.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
struct Driver {
    last: Rc<RefCell<Option<CellGrid>>>,
    script: Rc<RefCell<Option<Script>>>,
}

impl RunHooks for Driver {
    fn after_frame(&mut self, frame: u64, grid: &CellGrid) -> HookActions {
        *self.last.borrow_mut() = Some(grid.clone());
        let events = self
            .script
            .borrow_mut()
            .as_mut()
            .map_or_else(|| Some(Vec::new()), |script| script(frame, grid));
        HookActions {
            quit: events.is_none(),
            events: events.unwrap_or_default(),
            ..HookActions::default()
        }
    }
}

fn key(key: Key) -> Vec<Event> {
    vec![
        Event::Key(KeyEvent::press(key)),
        Event::Key(KeyEvent::release(key)),
    ]
}

fn typed(text: &str) -> Vec<Event> {
    text.chars().flat_map(|c| key(Key::Char(c))).collect()
}

/// A click on the first place where `what` is written.
fn click_on(grid: &CellGrid, what: &str) -> Vec<Event> {
    let text = te_gfx::raster::to_text(grid);
    let (row, line) = text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains(what))
        .unwrap_or_else(|| panic!("{what:?} is not on the screen:\n{text}"));
    let col = line[..line.find(what).unwrap()].chars().count();
    let mouse = |kind| {
        Event::Mouse(MouseEvent {
            col: col as u16,
            row: row as u16,
            kind,
        })
    };
    vec![
        mouse(MouseKind::Down(MouseButton::Left)),
        mouse(MouseKind::Up(MouseButton::Left)),
    ]
}

struct World {
    shared: Shared,
    host: MockHost,
    root_object: Obj,
    root: Rc<NodeHandle>,
    app: app::AppId,
    driver: Driver,
    /// What the callbacks were given.
    calls: Rc<RefCell<Vec<String>>>,
}

#[derive(Clone)]
struct W {
    object: Obj,
    node: Rc<NodeHandle>,
}

impl World {
    fn new(frames: u64) -> World {
        World::sized(Project::bare(std::env::temp_dir()), frames, (40, 16), None)
    }

    fn sized(project: Project, frames: u64, size: (u16, u16), colors: Option<ColorDepth>) -> World {
        let mut launch = Launch::headless(project);
        launch.options.frames = Some(frames);
        let driver = Driver::default();
        launch.hooks = Some(Box::new(driver.clone()));
        let shared = Shared::new(launch);
        let mut host = MockHost::new();
        let root_object = MockHost::object("root");
        let root = host.node(&shared, &root_object, te_scene::Plain);
        let args = RunArgs {
            size: Some(size),
            mode: Some(ModeChoice::Fixed(Mode::Half)),
            colors: colors.map(ColorChoice::Fixed),
            ..RunArgs::default()
        };
        let app = app::new_app(&shared, root.id(), args);
        World {
            shared,
            host,
            root_object,
            root,
            app,
            driver,
            calls: Rc::default(),
        }
    }

    fn script(&self, mut script: impl FnMut(u64, &CellGrid) -> Vec<Event> + 'static) {
        *self.driver.script.borrow_mut() =
            Some(Box::new(move |frame, grid| Some(script(frame, grid))));
    }

    /// Runs until the script gives nothing. It is for what happens in the background, such as a page
    /// that loads: headless frames do not wait, and how many go by meanwhile depends on the machine,
    /// so the script waits for what it needs and the test fails only if that never comes.
    fn run_until(&mut self, mut script: impl FnMut(&CellGrid) -> Option<Vec<Event>> + 'static) {
        let started = Instant::now();
        *self.driver.script.borrow_mut() = Some(Box::new(move |_, grid| {
            assert!(
                started.elapsed() < PATIENCE,
                "what the test waits for never came:\n{}",
                te_gfx::raster::to_text(grid)
            );
            std::thread::sleep(Duration::from_millis(5));
            script(grid)
        }));
        self.run();
    }

    /// Sends events after the frames given.
    fn send(&self, mut at: Vec<(u64, Vec<Event>)>) {
        self.script(move |frame, _| {
            at.iter_mut()
                .filter(|(f, _)| *f == frame)
                .flat_map(|(_, events)| std::mem::take(events))
                .collect()
        });
    }

    /// A widget, loose, with what it is set to.
    fn widget(&mut self, class: C, name: &str, set: &[(P, V)]) -> W {
        let node = ui::create(&self.shared, class, class.name(), Some(name));
        let object = MockHost::object(name);
        self.host.adopt(&self.shared, &object, node.clone());
        for (property, value) in set {
            ui::set(&self.shared, node.id(), *property, value.clone()).unwrap();
        }
        W { object, node }
    }

    fn put(&mut self, parent: &W, child: &W) {
        self.host
            .add(&self.shared, parent.node.id(), child.node.id())
            .unwrap();
    }

    fn show(&mut self, widget: &W) {
        self.host
            .add(&self.shared, self.root.id(), widget.node.id())
            .unwrap();
    }

    /// Gives a widget a function that writes down what it is called with.
    fn on(&mut self, widget: &W, callback: Callback) {
        let calls = self.calls.clone();
        let name = mock(&widget.object).name.clone();
        let function = MockHost::function(callback.name(), move |_, args| {
            let args: Vec<String> = args
                .iter()
                .map(|a| match a {
                    Arg::Bool(v) => v.to_string(),
                    Arg::Int(v) => v.to_string(),
                    Arg::Float(v) => format!("{v:?}"),
                    Arg::Str(v) => format!("{v:?}"),
                    other => format!("{other:?}"),
                })
                .collect();
            calls
                .borrow_mut()
                .push(format!("{name}.{}({})", callback.name(), args.join(", ")));
            Ok(Arg::None)
        });
        ui::set_callback(
            &self.shared,
            &mut self.host,
            (widget.node.id(), &widget.object),
            callback,
            Some(function),
        )
        .unwrap();
    }

    fn get(&self, widget: &W, property: P) -> V {
        ui::get(&self.shared, widget.node.id(), property).unwrap()
    }

    fn set(&self, widget: &W, property: P, value: V) {
        ui::set(&self.shared, widget.node.id(), property, value).unwrap();
    }

    fn run(&mut self) {
        let object = self.root_object.clone();
        session::run_app(&self.shared, &mut self.host, self.app, object).unwrap();
    }

    /// Runs until a web view is done with its address, and a few frames more, so that what arrived
    /// is drawn.
    fn run_until_loaded(&mut self, view: &W) {
        let shared = self.shared.clone();
        let node = view.node.clone();
        let mut after = 0;
        self.run_until(move |_| {
            if ui::get(&shared, node.id(), P::Loading).unwrap() == V::Bool(false) {
                after += 1;
            }
            (after < 3).then(Vec::new)
        });
    }

    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }

    fn screen(&self) -> CellGrid {
        self.driver.last.borrow().clone().expect("a frame")
    }

    fn text(&self) -> String {
        te_gfx::raster::to_text(&self.screen())
    }
}

fn s(text: &str) -> V {
    V::Str(text.to_string())
}

fn strs(texts: &[&str]) -> V {
    V::Strs(texts.iter().map(ToString::to_string).collect())
}

/// The example of the document: a panel of options.
fn options(world: &mut World) -> [W; 5] {
    let panel = world.widget(
        C::Panel,
        "panel",
        &[(P::Title, s("Options")), (P::Border, s("round"))],
    );
    let column = world.widget(C::VBox, "column", &[(P::Gap, V::Int(1))]);
    let label = world.widget(C::Label, "label", &[(P::Text, s("Volume"))]);
    let volume = world.widget(C::Slider, "volume", &[(P::Value, V::Int(80))]);
    let full = world.widget(
        C::Checkbox,
        "full",
        &[(P::Text, s("Fullscreen")), (P::Checked, V::Bool(true))],
    );
    let row = world.widget(C::HBox, "row", &[(P::Gap, V::Int(1))]);
    let save = world.widget(C::Button, "save", &[(P::Text, s("Save"))]);
    let quit = world.widget(C::Button, "quit", &[(P::Text, s("Quit"))]);
    world.put(&panel, &column);
    for child in [&label, &volume, &full, &row] {
        world.put(&column, child);
    }
    world.put(&row, &save);
    world.put(&row, &quit);
    world.show(&panel);
    world.on(&volume, Callback::Change);
    world.on(&full, Callback::Change);
    world.on(&save, Callback::Click);
    [panel, volume, full, save, quit]
}

#[test]
fn a_form_is_used_with_the_keyboard_and_the_mouse() {
    let mut world = World::new(20);
    let [panel, volume, full, _, quit] = options(&mut world);
    let shared = world.shared.clone();
    // `on_click=te.quit`.
    let engine = shared.clone();
    let te_quit = MockHost::function("te.quit", move |_, _| {
        app::quit(&engine);
        Ok(Arg::None)
    });
    ui::set_callback(
        &shared,
        &mut world.host,
        (quit.node.id(), &quit.object),
        Callback::Click,
        Some(te_quit),
    )
    .unwrap();
    let found = node::find(&shared, &mut world.host, panel.node.id(), "volume").unwrap();
    assert_eq!(mock(&found).name, "volume");
    let engine = shared.clone();
    let pictured = Rc::new(RefCell::new(None));
    let picture = pictured.clone();
    let frames = Rc::new(RefCell::new(0));
    let ran = frames.clone();
    world.script(move |frame, grid| {
        *ran.borrow_mut() = frame + 1;
        match frame {
            // The slider has the keyboard from the start.
            1 => key(Key::Right),
            2 => key(Key::Tab),
            3 => key(Key::Char(' ')),
            4 => {
                *picture.borrow_mut() = Some(grid.clone());
                click_on(grid, "Save")
            }
            6 => {
                assert!(!input::key_down(&engine, "enter").unwrap());
                click_on(grid, "Quit")
            }
            _ => Vec::new(),
        }
    });
    world.run();
    assert_eq!(
        world.calls(),
        [
            "volume.on_change(81.0)",
            "full.on_change(false)",
            "save.on_click()"
        ]
    );
    assert_eq!(world.get(&volume, P::Value), V::Float(81.0));
    assert_eq!(world.get(&full, P::Checked), V::Bool(false));
    assert!(*frames.borrow() < 10, "Quit closed the window");
    golden("api-ui-form", pictured.borrow().as_ref().unwrap());
}

#[test]
fn text_is_typed_and_submitted() {
    let mut world = World::new(12);
    let column = world.widget(C::VBox, "column", &[]);
    let name = world.widget(C::TextInput, "name", &[(P::Placeholder, s("your name"))]);
    let notes = world.widget(C::TextArea, "notes", &[(P::Height, V::Int(4))]);
    world.put(&column, &name);
    world.put(&column, &notes);
    world.show(&column);
    world.on(&name, Callback::Change);
    world.on(&name, Callback::Submit);
    world.on(&notes, Callback::Change);
    // Asked before the window opens: given when it does.
    ui::focus(&world.shared, name.node.id()).unwrap();
    let mut first = typed("ab");
    first.extend(key(Key::Enter));
    let mut second = key(Key::Tab);
    second.extend(typed("x"));
    second.extend(key(Key::Enter));
    second.extend(typed("y"));
    world.send(vec![(0, first), (3, second)]);
    world.run();
    assert_eq!(
        world.calls(),
        // Several changes before a step are one call, with what is there then.
        [
            "name.on_change(\"ab\")",
            "name.on_submit(\"ab\")",
            "notes.on_change(\"x\\ny\")",
        ]
    );
    assert_eq!(world.get(&notes, P::Value), s("x\ny"));
}

#[test]
fn a_text_area_may_keep_tab_to_indent() {
    let mut world = World::new(12);
    let column = world.widget(C::VBox, "column", &[]);
    let code = world.widget(C::TextArea, "code", &[(P::TabIndents, V::Bool(true))]);
    let notes = world.widget(C::TextArea, "notes", &[]);
    world.put(&column, &code);
    world.put(&column, &notes);
    world.show(&column);
    assert_eq!(world.get(&code, P::TabIndents), V::Bool(true));
    assert_eq!(world.get(&notes, P::TabIndents), V::Bool(false));
    ui::focus(&world.shared, code.node.id()).unwrap();
    let mut first = key(Key::Tab);
    first.extend(typed("x"));
    world.send(vec![(0, first)]);
    world.run();
    assert_eq!(world.get(&code, P::Value), s("    x"));
}

#[test]
fn a_paste_goes_to_the_field_or_to_the_program() {
    let mut world = World::new(8);
    let column = world.widget(C::VBox, "column", &[]);
    let name = world.widget(C::TextInput, "name", &[]);
    let ok = world.widget(C::Button, "ok", &[(P::Text, s("OK"))]);
    world.put(&column, &name);
    world.put(&column, &ok);
    world.show(&column);
    world.on(&name, Callback::Change);
    world.on(&name, Callback::Submit);
    ui::focus(&world.shared, name.node.id()).unwrap();
    let paste = |text: &str| vec![Event::Paste(text.into())];
    // Into the field, then, with the focus on the button, to the program.
    let mut second = key(Key::Tab);
    second.extend(paste("for\tthe\ngame"));
    world.send(vec![(0, paste("a\tb\n")), (3, second)]);
    // What a node of the program gets, and what polling says at that step.
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let object = MockHost::object("game");
    let log = seen.clone();
    MockHost::method(&object, Virtual::Input, move |_, args| {
        if let [Arg::Event(event)] = args
            && event.kind.name() != "key"
        {
            let kind = event.kind.name();
            log.borrow_mut()
                .push(format!("{kind} {:?}", event.text.as_deref().unwrap()));
        }
        Ok(Arg::None)
    });
    let (shared, log) = (world.shared.clone(), seen.clone());
    MockHost::method(&object, Virtual::Update, move |_, _| {
        let typed = input::text_input(&shared);
        if !typed.is_empty() {
            log.borrow_mut().push(format!("typed {typed:?}"));
        }
        Ok(Arg::None)
    });
    let game = world.host.node(&world.shared, &object, te_scene::Plain);
    world
        .host
        .add(&world.shared, world.root.id(), game.id())
        .unwrap();
    world.run();
    assert_eq!(world.calls(), ["name.on_change(\"a    b \")"]);
    assert_eq!(
        *seen.borrow(),
        ["paste \"for\\tthe\\ngame\"", "typed \"for the game\""]
    );
}

#[test]
fn rows_tabs_menus_and_dialogs() {
    let mut world = World::sized(Project::bare(std::env::temp_dir()), 30, (48, 18), None);
    let tabs = world.widget(C::Tabs, "tabs", &[(P::Grow, V::Int(1))]);
    let list = world.widget(C::List, "list", &[(P::Items, strs(&["ant", "bee", "cat"]))]);
    let table = world.widget(
        C::Table,
        "table",
        &[
            (P::Columns, strs(&["name", "legs"])),
            (
                P::Rows,
                V::Rows(vec![
                    vec!["ant".into(), "6".into()],
                    vec!["cat".into(), "4".into()],
                ]),
            ),
        ],
    );
    let menu = world.widget(
        C::Menu,
        "menu",
        &[(
            P::Items,
            V::Pairs(vec![
                ("Open".into(), "ctrl+o".into()),
                ("Close".into(), String::new()),
            ]),
        )],
    );
    let dialog = world.widget(C::Dialog, "dialog", &[(P::Title, s("Sure?"))]);
    let yes = world.widget(C::Button, "yes", &[(P::Text, s("Yes"))]);
    node::set_visible(&world.shared, dialog.node.id(), false);
    world.put(&dialog, &yes);
    world.show(&tabs);
    ui::add_tab(
        &world.shared,
        &mut world.host,
        (tabs.node.id(), &tabs.object),
        "Animals",
        (list.node.id(), &list.object),
    )
    .unwrap();
    world.put(&tabs, &table);
    world.show(&menu);
    world.show(&dialog);
    world.on(&tabs, Callback::Change);
    world.on(&list, Callback::Select);
    world.on(&list, Callback::Activate);
    world.on(&table, Callback::Select);
    world.on(&table, Callback::Activate);
    world.on(&menu, Callback::Activate);
    world.on(&dialog, Callback::Close);
    world.on(&yes, Callback::Click);
    ui::focus(&world.shared, list.node.id()).unwrap();

    let shared = world.shared.clone();
    let (dialog_id, menu_node) = (dialog.node.id(), menu.node.id());
    let pictures = Rc::new(RefCell::new(Vec::new()));
    let seen = pictures.clone();
    world.script(move |frame, grid| {
        match frame {
            0 => seen.borrow_mut().push(grid.clone()),
            1 => return [key(Key::Down), key(Key::Enter)].concat(),
            // The second page: the table.
            3 => return click_on(grid, "table"),
            5 => return click_on(grid, "cat"),
            6 => return key(Key::Enter),
            7 => {
                ui::focus(&shared, menu_node).unwrap();
                return [key(Key::Down), key(Key::Enter)].concat();
            }
            9 => node::set_visible(&shared, dialog_id, true),
            11 => {
                seen.borrow_mut().push(grid.clone());
                return key(Key::Esc);
            }
            13 => assert!(!node::visible(&shared, dialog_id)),
            14 => node::set_visible(&shared, dialog_id, true),
            16 => return key(Key::Enter),
            _ => {}
        }
        Vec::new()
    });
    world.run();
    assert_eq!(
        world.calls(),
        [
            "list.on_select(1)",
            "list.on_activate(1)",
            "tabs.on_change(1)",
            "table.on_select(1)",
            "table.on_activate(1)",
            "menu.on_activate(1)",
            "dialog.on_close()",
            "yes.on_click()",
        ]
    );
    assert_eq!(world.get(&tabs, P::Selected), V::Int(1));
    assert_eq!(world.get(&list, P::Value), V::Int(1));
    assert_eq!(world.get(&menu, P::Selected), V::Int(1));
    let pictures = pictures.borrow();
    golden("api-ui-tabs", &pictures[0]);
    golden("api-ui-dialog", &pictures[1]);
}

#[test]
fn views_pictures_bars_and_grids() {
    let mut world = World::sized(Project::bare(std::env::temp_dir()), 8, (40, 16), None);
    let column = world.widget(C::VBox, "column", &[(P::Padding, V::Int(1))]);
    let grid = world.widget(
        C::Grid,
        "grid",
        &[(P::Columns, V::Int(3)), (P::Gap, V::Int(1))],
    );
    for (at, text) in ["one", "two 中", "three", "four"].into_iter().enumerate() {
        let label = world.widget(
            C::Label,
            &format!("cell{at}"),
            &[(P::Text, s(text)), (P::TextAlign, s("center"))],
        );
        world.put(&grid, &label);
    }
    let bar = world.widget(C::ProgressBar, "bar", &[(P::Value, V::Float(0.4))]);
    let view = world.widget(
        C::ImageView,
        "view",
        &[(P::Height, V::Int(4)), (P::Width, s("50%"))],
    );
    let image = Image::new(8, 8, Rgba::rgb(200, 60, 60)).unwrap();
    ui::set_image(&world.shared, view.node.id(), Some(image.clone())).unwrap();
    let scroll = world.widget(C::ScrollView, "scroll", &[(P::Height, V::Int(3))]);
    for n in 0..8 {
        let line = world.widget(
            C::Label,
            &format!("line{n}"),
            &[(P::Text, s(&format!("line {n}")))],
        );
        world.put(&scroll, &line);
    }
    let colored = world.widget(
        C::Label,
        "colored",
        &[
            (P::Text, s("colored")),
            (P::Color, V::Color(Rgba::rgb(250, 220, 80))),
            (P::Background, V::Color(Rgba::rgb(40, 40, 140))),
            (P::Margin, V::Ints(vec![0, 2])),
        ],
    );
    for child in [&grid, &bar, &view, &scroll, &colored] {
        world.put(&column, child);
    }
    world.show(&column);
    let shared = world.shared.clone();
    let picture = image.clone();
    world.script(move |frame, _| {
        // The view follows the image, and the keys scroll the text.
        if frame == 1 {
            for x in 0..8 {
                for y in 0..4 {
                    picture.set(x, y, Rgba::rgb(60, 200, 60));
                }
            }
            return [key(Key::Down), key(Key::Down)].concat();
        }
        assert!(ui::image(&shared, view.node.id()).unwrap().is_some());
        Vec::new()
    });
    world.run();
    let text = world.text();
    assert!(
        text.contains("line 2") && !text.contains("line 0"),
        "{text}"
    );
    golden("api-ui-views", &world.screen());
}

#[test]
fn widgets_follow_their_nodes() {
    let mut world = World::new(14);
    let column = world.widget(C::VBox, "column", &[]);
    let first = world.widget(C::Button, "first", &[(P::Text, s("First"))]);
    let second = world.widget(C::Button, "second", &[(P::Text, s("Second"))]);
    // A node that is not a widget, between a widget and its parent.
    let plain = MockHost::object("plain");
    let plain_node = world.host.node(&world.shared, &plain, te_scene::Plain);
    let third = world.widget(C::Button, "third", &[(P::Text, s("Third"))]);
    world.put(&column, &first);
    world.put(&column, &second);
    world
        .host
        .add(&world.shared, column.node.id(), plain_node.id())
        .unwrap();
    world
        .host
        .add(&world.shared, plain_node.id(), third.node.id())
        .unwrap();
    world.show(&column);
    let shared = world.shared.clone();
    let (a, b, p, c) = (
        first.node.id(),
        second.node.id(),
        plain_node.id(),
        column.node.id(),
    );
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    world.script(move |frame, grid| {
        let text = te_gfx::raster::to_text(grid);
        let shown: Vec<&str> = ["First", "Second", "Third"]
            .into_iter()
            .filter(|name| text.contains(name))
            .collect();
        log.borrow_mut().push(shown.join(" "));
        match frame {
            0 => node::set_visible(&shared, a, false),
            1 => node::set_visible(&shared, p, false),
            2 => {
                node::set_visible(&shared, a, true);
                node::set_visible(&shared, p, true);
                node::queue_free(&shared, b);
            }
            4 => node::set_visible(&shared, c, false),
            _ => {}
        }
        Vec::new()
    });
    world.run();
    let seen = seen.borrow();
    assert_eq!(
        seen[..6],
        [
            "First Second Third",
            "Second Third",
            "Second",
            "First Third",
            "First Third",
            ""
        ],
        "{seen:?}"
    );
    // The window closed: the widgets are loose, with what they were set to.
    assert_eq!(world.get(&first, P::Text), s("First"));
}

#[test]
fn a_widget_lives_as_long_as_something_holds_it() {
    let mut world = World::new(2);
    let count = node::count(&world.shared);
    for n in 0..500 {
        let parent = world.widget(C::VBox, "parent", &[]);
        let child = world.widget(C::Label, &format!("child{n}"), &[]);
        world.put(&parent, &child);
        mock(&parent.object);
        // The mock has no collector: what keeps each other is let go by hand.
        node::remove(
            &world.shared,
            &mut world.host,
            parent.node.id(),
            child.node.id(),
        )
        .unwrap();
        drop((parent, child));
        node::collect(&world.shared);
    }
    assert_eq!(node::count(&world.shared), count);
    let last = world.widget(C::Button, "last", &[(P::Text, s("Still here"))]);
    world.show(&last);
    world.run();
    assert!(world.text().contains("Still here"), "{}", world.text());
}

#[test]
fn shortcuts_and_a_game_that_keeps_its_arrows() {
    let mut world = World::new(8);
    let shared = world.shared.clone();
    ui::set_auto_focus(&shared, false);
    assert!(!ui::auto_focus(&shared));
    let button = world.widget(
        C::Button,
        "help",
        &[(P::Text, s("Help")), (P::Shortcut, s("f1"))],
    );
    world.show(&button);
    world.on(&button, Callback::Click);
    let calls = world.calls.clone();
    let save = MockHost::function("save", move |_, _| {
        calls.borrow_mut().push("saved".into());
        Ok(Arg::None)
    });
    ui::shortcut(&shared, "ctrl+s", MockHost::logger("old")).unwrap();
    ui::shortcut(&shared, "ctrl+s", save).unwrap();
    ui::shortcut(&shared, "q", MockHost::logger("q")).unwrap();
    ui::remove_shortcut(&shared, "q").unwrap();
    let bad = ui::shortcut(&shared, "hyper+s", MockHost::logger("x"));
    assert_eq!(bad.unwrap_err().kind, ErrorKind::Value);

    let saved = Event::Key(KeyEvent {
        ctrl: true,
        ..KeyEvent::press(Key::Char('s'))
    });
    let mut events = vec![saved];
    events.extend(key(Key::F(1)));
    events.extend(key(Key::Char('q')));
    events.push(Event::Key(KeyEvent::press(Key::Right)));
    world.send(vec![(0, events)]);
    let held = Rc::new(RefCell::new(Vec::new()));
    let (log, engine) = (held.clone(), shared.clone());
    let object = world.root_object.clone();
    MockHost::method(&object, Virtual::Update, move |_, _| {
        if time::frame(&engine) == 2 {
            log.borrow_mut().push((
                input::key_down(&engine, "right").unwrap(),
                input::key_down(&engine, "s").unwrap(),
                input::key_down(&engine, "q").unwrap(),
            ));
        }
        Ok(Arg::None)
    });
    world.run();
    assert_eq!(world.calls(), ["saved", "help.on_click()"]);
    assert_eq!(*held.borrow(), [(true, false, false)]);
    assert_eq!(world.get(&button, P::Focused), V::Bool(false));
    assert!(
        world
            .host
            .log
            .iter()
            .all(|line| line != "old" && line != "q")
    );
}

#[test]
fn themes_colors_and_a_screen_smaller_than_the_terminal() {
    let colors = |depth: Option<ColorDepth>, theme: Option<&str>| {
        let mut world = World::sized(Project::bare(std::env::temp_dir()), 2, (30, 6), depth);
        if let Some(theme) = theme {
            ui::set_theme(&world.shared, theme).unwrap();
        }
        let button = world.widget(C::Button, "go", &[(P::Text, s("Go"))]);
        world.show(&button);
        world.run();
        let grid = world.screen();
        let at = (0..grid.cols())
            .find(|&col| grid.get(col, 0).unwrap().ch == 'G')
            .unwrap();
        (grid.get(at, 0).unwrap().style.bg, ui::theme(&world.shared))
    };
    assert!(matches!(colors(None, None), (Color::Rgb(..), "dark")));
    let light = colors(None, Some("light"));
    assert_ne!(light.0, colors(None, None).0);
    assert_eq!(light.1, "light");
    assert!(matches!(
        colors(Some(ColorDepth::Ansi16), None).0,
        Color::Indexed(0..16)
    ));
    assert!(matches!(
        colors(Some(ColorDepth::Palette256), None).0,
        Color::Indexed(_)
    ));
    assert_eq!(
        colors(Some(ColorDepth::Mono), None),
        (Color::Default, "mono")
    );
    let shared = World::new(1).shared;
    assert_eq!(
        ui::set_theme(&shared, "neon").unwrap_err().kind,
        ErrorKind::Value
    );

    // A fixed screen in a larger terminal: the interface is drawn and clicked on the screen.
    let mut world = World::new(6);
    let [_, _, _, save, _] = options(&mut world);
    world.script(|frame, grid| {
        if frame == 1 {
            click_on(grid, "Save")
        } else {
            Vec::new()
        }
    });
    world.run();
    assert_eq!(world.calls(), ["save.on_click()"]);
    drop(save);
}

#[test]
fn properties_read_back_and_refuse_what_does_not_suit() {
    let mut world = World::new(3);
    let shared = world.shared.clone();
    for class in C::ALL {
        let widget = world.widget(class, class.name(), &[]);
        assert_eq!(ui::class(&shared, widget.node.id()), Some(class));
        world.show(&widget);
        for property in P::ALL {
            match ui::get(&shared, widget.node.id(), property) {
                Ok(value) => {
                    assert!(property.belongs(class));
                    let written = ui::set(&shared, widget.node.id(), property, value.clone());
                    // What is read only, and what reads as nothing until it is set.
                    let unset = matches!(property, P::Focused | P::Loading)
                        || value == V::None && written.is_err();
                    assert!(written.is_ok() || unset, "{class:?} {property:?} {value:?}");
                }
                Err(e) => {
                    assert!(!property.belongs(class), "{class:?} {property:?} {e}");
                    assert_eq!(e.kind, ErrorKind::Type);
                }
            }
        }
        for callback in Callback::ALL {
            let got = ui::callback(&shared, &mut world.host, widget.node.id(), callback);
            assert_eq!(
                got.is_ok(),
                callback.belongs(class),
                "{class:?} {callback:?}"
            );
        }
    }

    let slider = world.widget(C::Slider, "slider", &[]);
    let set = |p, v| ui::set(&shared, slider.node.id(), p, v);
    for bad in [f64::NAN, f64::INFINITY] {
        for p in [P::Value, P::Min, P::Max, P::Step, P::Grow] {
            assert_eq!(
                set(p, V::Float(bad)).unwrap_err().kind,
                ErrorKind::Value,
                "{p:?}"
            );
        }
    }
    set(P::Min, V::Float(1.0e300)).unwrap();
    assert_eq!(world.get(&slider, P::Max), V::Float(1.0e300));
    set(P::Max, V::Float(-1.0e300)).unwrap();
    set(P::Value, V::Float(5.0)).unwrap();
    assert_eq!(
        set(P::Width, V::Int(-1)).unwrap_err().kind,
        ErrorKind::Value
    );
    assert_eq!(set(P::Width, s("wide")).unwrap_err().kind, ErrorKind::Value);
    assert_eq!(set(P::Width, s("NaN%")).unwrap_err().kind, ErrorKind::Value);
    set(P::Width, s("1e30%")).unwrap();
    set(P::Height, V::Int(i64::MAX)).unwrap();
    set(P::Margin, V::Int(i64::MAX)).unwrap();
    set(P::Gap, V::Int(i64::MAX)).unwrap();
    assert_eq!(
        set(P::Padding, V::Ints(vec![1, 2, 3])).unwrap_err().kind,
        ErrorKind::Type
    );
    assert_eq!(set(P::Align, s("left")).unwrap_err().kind, ErrorKind::Value);
    assert_eq!(
        set(P::Border, s("thick")).unwrap_err().kind,
        ErrorKind::Value
    );
    assert_eq!(set(P::Color, s("red")).unwrap_err().kind, ErrorKind::Type);
    assert_eq!(
        set(P::Focused, V::Bool(true)).unwrap_err().kind,
        ErrorKind::Type
    );
    assert_eq!(set(P::Items, strs(&[])).unwrap_err().kind, ErrorKind::Type);
    let list = world.widget(C::List, "list", &[(P::Items, strs(&["a"]))]);
    let refused = ui::set(&shared, list.node.id(), P::Selected, V::Int(-1));
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Index);
    world.set(&list, P::Selected, V::Int(i64::MAX));
    assert_eq!(world.get(&list, P::Selected), V::Int(0));
    let many = V::Strs(vec![String::new(); 200_000]);
    let refused = ui::set(&shared, list.node.id(), P::Items, many);
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Value);
    world.show(&slider);

    // Not a widget.
    let none = ui::get(&shared, world.root.id(), P::Value);
    assert_eq!(none.unwrap_err().kind, ErrorKind::Type);
    let refused = ui::add_tab(
        &shared,
        &mut world.host,
        (list.node.id(), &list.object),
        "x",
        (slider.node.id(), &slider.object),
    );
    assert!(refused.is_err());
    world.run();
}

#[test]
fn a_callback_is_kept_by_its_widget() {
    let mut world = World::new(1);
    let button = world.widget(C::Button, "button", &[]);
    let shared = world.shared.clone();
    let give = |world: &mut World, function: Option<Obj>| {
        ui::set_callback(
            &shared,
            &mut world.host,
            (button.node.id(), &button.object),
            Callback::Click,
            function,
        )
        .unwrap();
    };
    give(&mut world, Some(MockHost::logger("one")));
    assert_eq!(MockHost::kept(&button.object), ["one"]);
    give(&mut world, Some(MockHost::logger("two")));
    assert_eq!(MockHost::kept(&button.object), ["two"]);
    let got = ui::callback(&shared, &mut world.host, button.node.id(), Callback::Click).unwrap();
    assert_eq!(mock(&got.unwrap()).name, "two");
    give(&mut world, None);
    assert!(MockHost::kept(&button.object).is_empty());
}

#[test]
fn a_web_view_browses_only_with_the_network_permission() {
    let mut world = World::new(1);
    let view = world.widget(C::WebView, "web", &[]);
    let refused = ui::set(&world.shared, view.node.id(), P::Url, s("about:help"));
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Permission);
    world.set(&view, P::Url, s(""));

    let folder = Folder::new("web-view");
    folder.write("tern.toml", "[permissions]\nnetwork = true\n");
    let project = Project::in_folder(folder.path()).unwrap();
    let mut world = World::sized(project, ENDLESS, (60, 20), None);
    let view = world.widget(C::WebView, "web", &[(P::Url, s("about:help"))]);
    world.set(&view, P::Grow, V::Int(1));
    world.show(&view);
    world.run_until_loaded(&view);
    assert_eq!(world.get(&view, P::Url), s("about:help"));
    assert_eq!(world.get(&view, P::Loading), V::Bool(false));
    let text = world.text();
    assert!(text.contains("Moving"), "{text}");

    // Following a link of the page changes the address, and the view says so.
    let project = Project::in_folder(folder.path()).unwrap();
    let mut world = World::sized(project, ENDLESS, (60, 20), None);
    let view = world.widget(C::WebView, "web", &[(P::Url, s("about:home"))]);
    world.set(&view, P::Grow, V::Int(1));
    world.show(&view);
    world.on(&view, Callback::Change);
    let calls = world.calls.clone();
    let shared = world.shared.clone();
    let node = view.node.clone();
    let (mut ready, mut frames) = (false, 0);
    let (mut arrived, mut after) = (false, 0);
    world.run_until(move |grid| {
        let text = te_gfx::raster::to_text(grid);
        let loading = ui::get(&shared, node.id(), P::Loading).unwrap() == V::Bool(true);
        // The link can be chosen only once its page is there.
        ready = ready || (!loading && text.contains("Choose a link"));
        frames += u64::from(ready);
        // A few frames more once it is there, for a call that should not be made.
        arrived = arrived || (!loading && text.contains("Moving") && !calls.borrow().is_empty());
        after += u64::from(arrived);
        match frames {
            2 => Some(key(Key::Tab)),
            4 => Some(key(Key::Enter)),
            _ => (after < 3).then(Vec::new),
        }
    });
    assert_eq!(world.calls(), ["web.on_change(\"about:help\")"]);
    assert_eq!(world.get(&view, P::Url), s("about:help"));

    // The files of this computer are not pages for a program to show.
    let secret = folder.write("secret.txt", "a-word-that-stays-on-disk");
    let written = secret.display().to_string();
    for address in [format!("file://{written}"), written] {
        let project = Project::in_folder(folder.path()).unwrap();
        let mut world = World::sized(project, ENDLESS, (80, 20), None);
        let view = world.widget(C::WebView, "web", &[(P::Url, s(&address))]);
        world.set(&view, P::Grow, V::Int(1));
        world.show(&view);
        world.run_until_loaded(&view);
        let text = world.text();
        assert!(
            !text.contains("a-word-that-stays-on-disk"),
            "{address}: {text}"
        );
    }
}

#[test]
fn a_value_set_before_what_holds_it_is_not_lost() {
    let mut world = World::new(30);
    // A slider whose value is given before its range.
    let slider = world.widget(C::Slider, "slider", &[(P::Value, V::Int(500))]);
    assert_eq!(world.get(&slider, P::Value), V::Float(100.0));
    world.set(&slider, P::Max, V::Int(1000));
    assert_eq!(world.get(&slider, P::Value), V::Float(500.0));
    // And the other end, and the step.
    world.set(&slider, P::Value, V::Int(-37));
    world.set(&slider, P::Step, V::Int(10));
    world.set(&slider, P::Min, V::Int(-100));
    assert_eq!(world.get(&slider, P::Value), V::Float(-40.0));
    world.set(&slider, P::Step, V::Int(1));
    assert_eq!(world.get(&slider, P::Value), V::Float(-37.0));

    // A row chosen before there are rows.
    let list = world.widget(C::List, "list", &[(P::Selected, V::Int(2))]);
    world.set(&list, P::Items, strs(&["a", "b", "c", "d"]));
    assert_eq!(world.get(&list, P::Selected), V::Int(2));
    let menu = world.widget(C::Menu, "menu", &[(P::Value, V::Int(1))]);
    world.set(&menu, P::Items, strs(&["a", "b"]));
    assert_eq!(world.get(&menu, P::Selected), V::Int(1));
    let table = world.widget(C::Table, "table", &[(P::Selected, V::Int(1))]);
    let rows = V::Rows(vec![vec!["a".into()], vec!["b".into()]]);
    world.set(&table, P::Rows, rows);
    assert_eq!(world.get(&table, P::Selected), V::Int(1));
    // What is chosen afterwards is what stays.
    world.set(&list, P::Selected, V::Int(0));
    world.set(&list, P::Items, strs(&["e", "f", "g"]));
    assert_eq!(world.get(&list, P::Selected), V::Int(0));

    // A page chosen before the pages are there.
    let tabs = world.widget(C::Tabs, "tabs", &[(P::Selected, V::Int(1))]);
    for title in ["one", "two"] {
        let page = world.widget(C::Label, title, &[(P::Text, s(title))]);
        world.put(&tabs, &page);
    }
    assert_eq!(world.get(&tabs, P::Selected), V::Int(1));
}

#[test]
fn what_the_user_chooses_is_not_undone_by_an_older_wish() {
    let mut world = World::new(8);
    let column = world.widget(C::VBox, "column", &[]);
    let slider = world.widget(C::Slider, "slider", &[(P::Value, V::Int(500))]);
    world.put(&column, &slider);
    world.show(&column);
    // Left once and back: it shows what it showed, but the user put it there.
    world.send(vec![(1, key(Key::Left)), (2, key(Key::Right))]);
    world.run();
    assert_eq!(world.get(&slider, P::Value), V::Float(100.0));
    world.set(&slider, P::Max, V::Int(1000));
    assert_eq!(world.get(&slider, P::Value), V::Float(100.0));
}

#[test]
fn a_button_taken_away_or_turned_off_gets_no_second_click() {
    for what in ["remove", "queue_free", "disable", "hide"] {
        let mut world = World::new(8);
        let column = world.widget(C::VBox, "column", &[]);
        let save = world.widget(C::Button, "save", &[(P::Text, s("Save"))]);
        world.put(&column, &save);
        world.show(&column);
        let clicks = Rc::new(RefCell::new(0));
        let count = clicks.clone();
        let (shared, parent, id) = (world.shared.clone(), column.node.id(), save.node.id());
        let function = MockHost::function("once", move |host, _| {
            *count.borrow_mut() += 1;
            match what {
                "remove" => node::remove(&shared, host, parent, id).unwrap(),
                "queue_free" => node::queue_free(&shared, id),
                "disable" => ui::set(&shared, id, P::Enabled, V::Bool(false)).unwrap(),
                _ => node::set_visible(&shared, id, false),
            }
            Ok(Arg::None)
        });
        ui::set_callback(
            &world.shared,
            &mut world.host,
            (save.node.id(), &save.object),
            Callback::Click,
            Some(function),
        )
        .unwrap();
        // Two clicks before the next logic step.
        world.script(|frame, grid| {
            if frame == 1 {
                let mut twice = click_on(grid, "Save");
                twice.extend(click_on(grid, "Save"));
                twice
            } else {
                Vec::new()
            }
        });
        world.run();
        assert_eq!(*clicks.borrow(), 1, "{what}");
    }
}

#[test]
fn an_address_from_a_program_reaches_this_computer_only_if_the_project_says_so() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let local = server.local_addr().unwrap();
    let address = format!("http://{local}/status");
    // Counted on a thread of its own, which is left waiting at the end: the test never waits for a
    // connection that is not to come.
    let came = Arc::new(AtomicUsize::new(0));
    let count = came.clone();
    std::thread::spawn(move || {
        for connection in server.incoming() {
            // Counted before it is closed: whoever sees it closed finds it counted.
            count.fetch_add(1, Ordering::SeqCst);
            drop(connection);
        }
    });
    // Opens the address and runs until the view is done with it, whatever that came to.
    let knocks = move |permissions: &str| {
        let before = came.load(Ordering::SeqCst);
        let folder = Folder::new("web-local");
        folder.write("tern.toml", permissions);
        let project = Project::in_folder(folder.path()).unwrap();
        let mut world = World::sized(project, ENDLESS, (60, 20), None);
        let view = world.widget(C::WebView, "web", &[(P::Url, s(&address))]);
        world.set(&view, P::Grow, V::Int(1));
        world.show(&view);
        world.run_until_loaded(&view);
        // Connections are taken in the order they came, so once the server has closed one made now,
        // it has counted all those of the view.
        let mut last = std::net::TcpStream::connect(local).unwrap();
        let _ = last.read(&mut [0]);
        came.load(Ordering::SeqCst) - before - 1
    };
    assert_eq!(knocks("[permissions]\nnetwork = true\n"), 0);
    let allowed = "[permissions]\nnetwork = true\nlocal_network = true\n";
    assert!(knocks(allowed) > 0);
}

#[test]
fn thousands_of_widgets_nested_in_one_another_do_not_slow_the_frames_down() {
    let mut world = World::new(5);
    let top = world.widget(C::VBox, "top", &[]);
    world.show(&top);
    let mut parent = top.clone();
    let mut deep = None;
    for depth in 1..6000 {
        if depth == 20 {
            let label = world.widget(C::Label, "label", &[(P::Text, s("near the top"))]);
            world.put(&parent, &label);
        }
        let class = if depth == 5999 { C::Button } else { C::VBox };
        let child = world.widget(class, "c", &[]);
        world.put(&parent, &child);
        if depth == 5999 {
            deep = Some(child.clone());
        }
        parent = child;
    }
    let start = std::time::Instant::now();
    world.run();
    let took = start.elapsed();
    assert!(world.text().contains("near the top"), "{}", world.text());
    // It is not on the screen, so it cannot have the keyboard.
    assert_eq!(world.get(&deep.unwrap(), P::Focused), V::Bool(false));
    // Five frames: without the limit, tens of seconds in a build for tests.
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
}
