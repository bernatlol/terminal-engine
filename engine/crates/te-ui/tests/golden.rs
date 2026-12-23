//! Reference pictures and grids of the widgets, in `tests/golden/ui-*` at the root of the repository.
//! The `.txt` shows the characters, wide ones included (the built-in font of the pictures has no
//! ideographs or emoji, ADR 004); the `.png` shows the colors.
//!
//! After a deliberate change, regenerate them with `TE_UPDATE_GOLDEN=1` and look at them before
//! committing.

mod common;

use std::path::PathBuf;

use common::Screen;
use te_core::cell::{CellGrid, Color};
use te_core::input::{Key, MouseKind};
use te_gfx::{Framebuffer, Rgba, io, raster};
use te_ui::{Align, Border, Theme, Widget};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Problems found comparing `grid` with the references called `name`.
fn check(name: &str, grid: &CellGrid) -> Vec<String> {
    let image = raster::render(grid);
    let text = raster::to_text(grid);
    let golden = repository().join("tests/golden");
    let (png, txt) = (
        golden.join(format!("{name}.png")),
        golden.join(format!("{name}.txt")),
    );
    if std::env::var_os("TE_UPDATE_GOLDEN").is_some() {
        io::save_png(&image, &png).unwrap();
        std::fs::write(&txt, &text).unwrap();
        return Vec::new();
    }
    let mut problems = Vec::new();
    match std::fs::read_to_string(&txt) {
        // A checkout on Windows may have changed the line endings.
        Ok(reference) if reference.replace("\r\n", "\n") == text.replace("\r\n", "\n") => {}
        Ok(_) => problems.push(format!("{name}: the text differs:\n{text}")),
        Err(e) => problems.push(format!("{}: {e}", txt.display())),
    }
    match io::load(&png) {
        Ok(reference) if reference == image => {}
        Ok(_) => {
            let actual = repository().join(format!("out/golden/{name}.png"));
            io::save_png(&image, &actual).unwrap();
            problems.push(format!(
                "{name}: the picture differs; see {}",
                actual.display()
            ));
        }
        Err(e) => problems.push(e.to_string()),
    }
    problems
}

/// Controls of one page: every kind that sits in a form.
fn form(theme: Theme) -> Screen {
    let mut s = Screen::new(46, 20);
    s.ui.set_theme(theme);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::panel("Options")
            .border(Border::Round)
            .child(Widget::vbox().gap(1).children([
                Widget::label("Volume and screen"),
                Widget::slider(0.0, 100.0, 80.0),
                Widget::hbox().gap(2).children([
                    Widget::checkbox("Fullscreen", true),
                    Widget::checkbox("Sound", false),
                    Widget::checkbox("Off", false).enabled(false),
                ]),
                Widget::hbox().gap(1).children([
                    Widget::label("Name"),
                    Widget::text_input("Bernat").grow(1.0),
                ]),
                Widget::text_input("").placeholder("Search..."),
                Widget::progress_bar(0.63),
                Widget::hbox().gap(1).justify(Align::Center).children([
                    Widget::button("Save"),
                    Widget::button("Quit"),
                    Widget::button("No").enabled(false),
                ]),
            ])),
    );
    s
}

/// Widgets that hold many things.
fn collections() -> Screen {
    let mut s = Screen::new(60, 22);
    let root = s.ui.root();
    let names = ["north", "south", "east", "west", "up", "down", "in", "out"];
    let rows = [("Ada", "36"), ("Linus", "55"), ("Grace", "85")];
    s.ui.add(
        root,
        Widget::hbox().gap(2).height(9).children([
            Widget::panel("List")
                .width(18)
                .child(Widget::list(names).grow(1.0)),
            Widget::panel("Text")
                .grow(1.0)
                .border(Border::Double)
                .child(
                    Widget::text_area(
                        "A text area wraps long lines at spaces and scrolls when it has more lines \
                     than it can show at once.\n\nSecond paragraph.\nMore\nAnd more",
                    )
                    .grow(1.0),
                ),
        ]),
    );
    s.ui.add(
        root,
        Widget::tabs()
            .tab(
                "Table",
                Widget::table(
                    ["name", "age"],
                    rows.iter()
                        .map(|(n, a)| vec![n.to_string(), a.to_string()])
                        .collect(),
                ),
            )
            .tab("Other", Widget::label("hidden"))
            .height(6),
    );
    s.ui.add(
        root,
        Widget::hbox().gap(2).grow(1.0).children([
            Widget::menu([("New", "ctrl+n"), ("Open", "ctrl+o"), ("Quit", "q")])
                .border(Border::Heavy),
            Widget::scroll_view()
                .width(14)
                .height(4)
                .children((1..9).map(|n| Widget::label(format!("row {n}")))),
            Widget::grid(2).grow(1.0).children([
                Widget::label("one"),
                Widget::label("two"),
                Widget::label("three"),
                Widget::label("four"),
            ]),
        ]),
    );
    s
}

/// A picture and the place of a web page.
fn views() -> Screen {
    let mut picture = Framebuffer::filled(40, 24, Rgba::rgb(30, 60, 120));
    picture.circfill(12, 12, 8, Rgba::rgb(240, 200, 40));
    picture.rectfill(24, 6, 12, 14, Rgba::rgb(200, 70, 60));
    let mut s = Screen::new(44, 18);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::panel("Picture")
            .height(12)
            .child(Widget::image_view(picture).grow(1.0)),
    );
    s.ui.add(
        root,
        Widget::panel("Web")
            .grow(1.0)
            .child(Widget::web_view("https://example.com").grow(1.0)),
    );
    s
}

/// Wide characters in every widget that shows text, and a dialog over them.
fn unicode() -> Screen {
    let mut s = Screen::new(44, 16);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::panel("漢字 🎮 Unicode").children([
            Widget::list([
                "plain text      |",
                "漢字かな 한글   |",
                "🎮🐍🍎 emoji    |",
                "👨\u{200d}👩\u{200d}👧 👍\u{1f3fd} joined    |",
                "café e\u{301}          |",
            ]),
            Widget::table(
                ["名前", "点"],
                vec![
                    vec!["山田".into(), "90".into()],
                    vec!["Bernat 🚀".into(), "100".into()],
                ],
            ),
            Widget::hbox().children([Widget::button("保存"), Widget::button("やめる")]),
            Widget::label(
                "A wrapped label mixes 漢字漢字漢字 and words 🎮 to the end of the line.",
            ),
        ]),
    );
    s.ui.add(
        root,
        Widget::dialog("Dialog").children([
            Widget::label("Delete ファイル?"),
            Widget::hbox()
                .gap(1)
                .children([Widget::button("Yes"), Widget::button("No")]),
        ]),
    );
    s
}

#[test]
fn widgets_match_their_references() {
    let mut problems = Vec::new();

    let mut s = form(Theme::dark());
    problems.extend(check("ui-form-dark", s.draw()));
    // Focus on the text field, pointer over the second button.
    for _ in 0..3 {
        s.key(Key::Tab);
    }
    s.draw();
    let quit = {
        let mut todo = vec![s.ui.root()];
        let mut found = None;
        while let Some(id) = todo.pop() {
            if s.ui.text(id) == Some("Quit") {
                found = Some(id);
            }
            todo.extend(s.ui.children(id));
        }
        s.ui.rect(found.unwrap())
    };
    s.mouse(quit.x + 1, quit.y, MouseKind::Moved);
    problems.extend(check("ui-form-focus", s.draw()));

    problems.extend(check("ui-form-light", form(Theme::light()).draw()));
    problems.extend(check("ui-form-mono", form(Theme::mono()).draw()));
    problems.extend(check("ui-collections", collections().draw()));
    problems.extend(check("ui-unicode", unicode().draw()));

    problems.extend(check("ui-views", views().draw()));

    // A menu over a picture, as in a game.
    let mut s = Screen::new(32, 10);
    let mut picture = Framebuffer::filled(32, 20, Rgba::rgb(20, 90, 40));
    picture.circfill(8, 10, 7, Rgba::rgb(240, 200, 40));
    picture.rectfill(18, 4, 11, 12, Rgba::rgb(60, 60, 200));
    te_gfx::encode::Encoder::new().encode(
        &picture,
        te_gfx::encode::Mode::Half,
        &te_gfx::encode::EncodeOptions::default(),
        &mut s.grid,
    );
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::label("Score 120").color(Color::Rgb(255, 255, 255)),
    );
    s.ui.add(
        root,
        Widget::menu(["Resume", "Quit"])
            .width(14)
            .align_self(Align::Center)
            .margin((1, 0)),
    );
    let mut grid = s.grid.clone();
    s.ui.draw(&mut grid);
    problems.extend(check("ui-over-game", &grid));

    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
