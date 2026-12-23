//! Reference pictures of pages, in `tests/golden/web-*` at the root of the repository. The `.txt` shows
//! the characters; the `.png` the colors too.
//!
//! After a deliberate change, regenerate them with `TE_UPDATE_GOLDEN=1` and look at them before
//! committing.

mod common;

use std::path::PathBuf;

use common::Screen;
use te_core::cell::CellGrid;
use te_core::input::Key;
use te_gfx::{io, raster};
use te_web::Config;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Compares a grid with the reference files called `name`, or writes them.
fn compare(name: &str, grid: &CellGrid) {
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
        return;
    }
    let reference = std::fs::read_to_string(&txt).unwrap();
    // A checkout on Windows may have changed the line endings.
    assert_eq!(reference.replace("\r\n", "\n"), text.replace("\r\n", "\n"));
    if io::load(&png).unwrap() != image {
        let actual = repository().join(format!("out/golden/{name}.png"));
        io::save_png(&image, &actual).unwrap();
        panic!("the picture differs; see {}", actual.display());
    }
}

/// A browser of 80 columns showing a page of `tests/pages`, `rows` of it.
fn local(file: &str, rows: u16) -> Screen {
    let page = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/pages")
        .join(file);
    let mut screen = Screen::sized(Config::default(), 80, rows + 3);
    screen.open(page.to_str().unwrap());
    assert_eq!(screen.browser.error(), None);
    screen
}

/// The page without the bars, which name the file, somewhere else on every machine.
fn page_rows(screen: &mut Screen) -> CellGrid {
    screen.draw();
    let mut grid = CellGrid::new(screen.grid.cols(), screen.grid.rows() - 3);
    for row in 0..grid.rows() {
        for col in 0..grid.cols() {
            grid.set(col, row, *screen.grid.get(col, row + 2).unwrap());
        }
    }
    grid
}

#[test]
fn an_encyclopedia_article() {
    let mut screen = local("article.html", 64);
    compare("web-article", &page_rows(&mut screen));
}

#[test]
fn a_page_of_search_results() {
    let mut screen = local("search.html", 24);
    compare("web-search", &page_rows(&mut screen));
}

#[test]
fn a_form_being_filled_in() {
    let mut screen = local("forms.html", 24);
    // The privacy link, then the name.
    screen.press(Key::Tab);
    screen.press(Key::Tab);
    screen.write("Grace Hopper");
    screen.press(Key::Tab);
    screen.write("secret");
    screen.press(Key::Tab);
    screen.write(" ");
    screen.press(Key::Esc);
    compare("web-forms", &page_rows(&mut screen));
}

#[test]
fn the_bars_around_a_page() {
    let mut screen = Screen::sized(Config::default(), 80, 30);
    screen.open("about:home");
    screen.press(Key::Char('t'));
    screen.press(Key::Esc);
    screen.open("about:help");
    screen.draw();
    compare("web-chrome", &screen.grid);
}

#[test]
fn a_news_front_page_keeps_its_columns() {
    let page = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/pages/news.html");
    let mut screen = Screen::sized(Config::default(), 80, 20);
    screen.open(page.to_str().unwrap());
    assert_eq!(
        screen.page(),
        [
            "       Y  Sample News new | past | ask | jobs                       login",
            "       1.   A terminal that draws pictures with half blocks (example.org)",
            "            120 points by alice 3 hours ago | hide | 45 comments",
            "       2.   Show: I wrote a layout engine in a weekend, and then spent a",
            "            year on the tables (example.net)",
            "            87 points by bob 5 hours ago | 19 comments",
            "                  A top level comment, long enough to wrap onto a second",
            "                  line of the screen when the table is narrow enough to",
            "                  need it.",
            "                  A reply, indented by a spacer image.",
            "                  A reply to the reply.",
        ]
        .join("\n")
    );
}
