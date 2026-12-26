//! Using pages: forms, numbered links, tabs, history, bookmarks, find, reader mode and pictures.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Reply, Screen, Server};
use te_core::input::{Event, Key, KeyEvent, MouseButton, MouseKind};
use te_gfx::{Framebuffer, Rgba, io, raster};
use te_web::{Config, Outcome, Space};

const FORM: &str = include_str!("pages/forms.html");

/// A folder of this test that does not exist yet.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("te-web-{}-{name}", std::process::id()));
    // Left over from a run that failed, if at all.
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn shift_tab(screen: &mut Screen) -> String {
    let mut key = KeyEvent::press(Key::Tab);
    key.shift = true;
    screen.browser.handle(&Event::Key(key));
    screen.settle()
}

fn forms() -> Server {
    Server::start(|request| match request.path.as_str() {
        "/form" => Reply::html(FORM),
        "/subscribe" => Reply::html("<title>Thanks</title><p>Thank you."),
        "/search" => Reply::html(
            "<form action=/results><p><label for=q>Words</label> <input id=q name=q>\
             <input type=submit value=Go></form>",
        ),
        path => Reply::html(format!("<p>asked for {path}")),
    })
}

#[test]
fn a_form_is_filled_in_and_posted() {
    let server = forms();
    let mut screen = Screen::sized(Config::default(), 70, 32);
    screen.open(&server.url("/form"));
    // The privacy link comes first, then the name.
    screen.press(Key::Tab);
    screen.press(Key::Tab);
    let text = screen.write("Grace Hopper q?");
    assert!(text.contains("[Grace Hopper q?_"), "{text}");
    screen.press(Key::Backspace);
    screen.press(Key::Backspace);
    screen.press(Key::Backspace);
    screen.press(Key::Tab);
    let text = screen.write("pässword");
    assert!(text.contains("[••••••••_"), "{text}");
    assert!(!text.contains("pässword"), "{text}");
    screen.press(Key::Tab);
    assert!(screen.write(" ").contains("[x] Send it every week"));
    screen.press(Key::Tab);
    screen.press(Key::Tab);
    let text = screen.write(" ");
    assert!(text.contains("( ) plain text (•) pictures too"), "{text}");
    screen.press(Key::Tab);
    let text = screen.press(Key::Enter);
    assert!(text.contains("Somewhere else"), "{text}");
    screen.press(Key::Down);
    let text = screen.press(Key::Enter);
    assert!(text.contains("[A friend"), "{text}");
    screen.press(Key::Tab);
    screen.write("line one");
    screen.press(Key::Enter);
    let text = screen.write("line two");
    assert!(text.contains("[line one"), "{text}");
    assert!(text.contains("[line two"), "{text}");

    // Sending a password in the clear is asked about first.
    screen.press(Key::Tab);
    screen.press(Key::Enter);
    assert_eq!(
        screen.status(),
        "Send the password without encryption? (y/n)"
    );
    assert_eq!(server.paths(), ["/form"]);
    let text = screen.write("y");
    assert!(text.contains("Thank you."), "{text}");
    let sent = server.requests().pop().unwrap();
    assert_eq!(
        (sent.method.as_str(), sent.path.as_str()),
        ("POST", "/subscribe")
    );
    assert_eq!(
        sent.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        sent.header("origin"),
        Some(format!("http://{}", server.address).as_str())
    );
    assert_eq!(
        sent.body,
        "name=Grace+Hopper&secret=p%C3%A4ssword&weekly=on&format=html&from=friend\
         &more=line+one%0D%0Aline+two&list=monthly&go=yes"
    );

    // Going back finds what was written; forward does not send it again.
    let text = screen.press(Key::Backspace);
    assert!(text.contains("[Grace Hopper_"), "{text}");
    assert!(text.contains("[x] Send it every week"), "{text}");
    let text = screen.press(Key::Char('L'));
    assert!(text.contains("Thank you."), "{text}");
    assert_eq!(server.paths().len(), 2);
    screen.press(Key::Char('r'));
    assert_eq!(screen.status(), "Send the form again? (y/n)");
    screen.write("n");
    assert_eq!(server.paths().len(), 2);
    screen.press(Key::Char('r'));
    screen.write("y");
    assert_eq!(server.paths().len(), 3);
}

#[test]
fn enter_sends_a_search_and_reset_clears() {
    let server = forms();
    let mut screen = Screen::sized(Config::default(), 60, 32);
    screen.open(&server.url("/search"));
    // Clicking the label gives the field the keyboard.
    let (col, row) = screen.find("Words");
    screen.click(col, row);
    screen.write("two words & more");
    let text = screen.press(Key::Enter);
    let path = "/results?q=two+words+%26+more";
    assert!(text.contains(&format!("asked for {path}")), "{text}");
    assert_eq!(screen.browser.url(), server.url(path));

    screen.open(&server.url("/form"));
    screen.press(Key::Tab);
    screen.press(Key::Tab);
    screen.write("abc");
    screen.press(Key::Esc);
    let (col, row) = screen.find("[ Reset ]");
    let text = screen.click(col, row);
    assert!(text.contains("[Ada Lovelace_"), "{text}");
    // Tab goes on and Shift+Tab comes back to the same field.
    screen.press(Key::Tab);
    screen.press(Key::Tab);
    screen.write("one");
    screen.press(Key::Tab);
    screen.write("two");
    shift_tab(&mut screen);
    let text = screen.write("!");
    assert!(text.contains("[one!_"), "{text}");
    assert!(text.contains("[•••_"), "{text}");
}

#[test]
fn numbers_choose_links_and_tabs_keep_their_places() {
    let server = Server::start(|request| match request.path.as_str() {
        "/" => {
            let links: String = (1..=12)
                .map(|n| format!("<p><a href=/{n}>link number {n}</a>"))
                .collect();
            Reply::html(format!(
                "<title>Index</title><style>p{{margin:0}}</style>{links}"
            ))
        }
        path => Reply::html(format!("<title>Page {path}</title><p>this is {path}")),
    });
    let mut screen = Screen::sized(Config::default(), 60, 24);
    screen.open(&server.url("/"));
    let text = screen.press(Key::Char('f'));
    // Numbers go before the links without covering any of them.
    assert!(text.contains("\n12›link number 12"), "{text}");
    // Three can only be three.
    let text = screen.press(Key::Char('3'));
    assert!(text.contains("this is /3"), "{text}");
    screen.press(Key::Backspace);
    // One could still be ten, eleven or twelve.
    screen.press(Key::Char('f'));
    screen.press(Key::Char('1'));
    assert!(screen.status().contains("Type a number"));
    assert!(screen.press(Key::Char('2')).contains("this is /12"));
    screen.press(Key::Backspace);
    screen.press(Key::Char('f'));
    screen.press(Key::Char('1'));
    assert!(screen.press(Key::Enter).contains("this is /1"));
    screen.press(Key::Backspace);

    // A new tab in the background, by number and by the middle button.
    screen.press(Key::Char('F'));
    let text = screen.press(Key::Char('2'));
    assert!(text.contains("link number 5"), "{text}");
    let (col, row) = screen.find("link number 4");
    screen.mouse(MouseKind::Down(MouseButton::Middle), col, row);
    let bar = screen.draw().lines().next().unwrap().to_string();
    assert!(bar.contains("Index") && bar.contains("Page /2") && bar.contains("Page /4"));
    assert!(screen.press(Key::Char(']')).contains("this is /4"));
    assert!(screen.press(Key::Char(']')).contains("this is /2"));
    assert!(screen.press(Key::Char('[')).contains("this is /4"));

    // Each tab has its own history.
    screen.press(Key::Backspace);
    assert_eq!(screen.status(), "there is no page to go back to");

    // Closed with the key and opened again; chosen and closed with the mouse.
    let text = screen.press(Key::Char('x'));
    assert!(!text.contains("Page /4"), "{text}");
    let text = screen.press(Key::Char('u'));
    assert!(text.contains("this is /4"), "{text}");
    let (col, row) = screen.find("Page /2");
    assert!(screen.click(col, row).contains("this is /2"));
    let bar = screen.draw().lines().next().unwrap().to_string();
    let close = bar[..bar.find("Page /2").unwrap()].chars().count();
    let close = close + bar.chars().skip(close).position(|c| c == '×').unwrap();
    let text = screen.click(close as u16, 0);
    assert!(!text.contains("Page /2"), "{text}");

    // A new tab asks where to go.
    screen.press(Key::Char('t'));
    assert!(screen.draw().contains("Go to:"));
    screen.write(&server.url("/typed"));
    assert!(screen.press(Key::Enter).contains("this is /typed"));
    for _ in 0..8 {
        screen.press(Key::Char('x'));
    }
    assert!(screen.draw().contains("Terminal Engine browser"));
}

#[test]
fn going_back_and_forward_and_the_history_page() {
    let server = Server::start(|request| {
        let path = request.path.trim_start_matches('/');
        let next: u32 = path.parse().unwrap_or(0) + 1;
        Reply::html(format!(
            "<title>Step {path}</title><p>step {path}<p><a href=/{next}>next</a>"
        ))
    });
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/1"));
    for _ in 0..11 {
        screen.press(Key::Tab);
        screen.press(Key::Enter);
    }
    assert_eq!(screen.browser.title(), "Step 12");
    // Further back than the copies kept: loaded again.
    for _ in 0..11 {
        screen.press(Key::Backspace);
    }
    assert_eq!(screen.browser.title(), "Step 1");
    screen.press(Key::Char('L'));
    assert_eq!(screen.browser.title(), "Step 2");

    let text = screen.press(Key::Char('v'));
    assert!(text.contains("clear the history"), "{text}");
    assert!(text.contains("Step 12"), "{text}");
    let (col, row) = screen.find("[clear the history]");
    let text = screen.click(col + 1, row);
    assert!(text.contains("No pages visited yet."), "{text}");
}

#[test]
fn bookmarks_history_and_cookies_are_kept_between_runs() {
    let server = Server::start(|request| match request.path.as_str() {
        "/who" => Reply::html(format!(
            "<p>cookie: {}",
            request.header("cookie").unwrap_or("none")
        )),
        _ => Reply::html("<title>Kept page</title><p>worth keeping")
            .with("Set-Cookie", "kept=yes; Max-Age=600")
            .with("Set-Cookie", "gone=yes"),
    });
    let dir = folder("kept");
    let config = |dir: &PathBuf| Config {
        data_dir: Some(dir.clone()),
        ..Config::default()
    };
    let mut screen = Screen::new(config(&dir));
    screen.open(&server.url("/page"));
    screen.press(Key::Char('d'));
    assert_eq!(screen.status(), "bookmarked");
    drop(screen);

    let mut screen = Screen::new(config(&dir));
    let text = screen.open(&server.url("/who"));
    assert!(text.contains("cookie: kept=yes"), "{text}");
    assert!(!text.contains("gone"), "{text}");
    let text = screen.press(Key::Char('b'));
    assert!(text.contains("Kept page [remove]"), "{text}");
    let text = screen.press(Key::Char('v'));
    assert!(text.contains("Kept page"), "{text}");
    let text = screen.press(Key::Char('b'));
    let (col, row) = screen.find("[remove]");
    assert!(text.contains("Kept page"), "{text}");
    let text = screen.click(col + 1, row);
    assert!(text.contains("No bookmarks yet"), "{text}");
    drop(screen);
    let file = std::fs::read_to_string(dir.join("bookmarks.toml")).unwrap();
    assert!(!file.contains("Kept page"), "{file}");
    std::fs::remove_dir_all(&dir).unwrap();

    // Without a folder nothing is written anywhere.
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/page"));
    screen.press(Key::Char('d'));
    assert!(screen.press(Key::Char('b')).contains("Kept page"));
    drop(screen);
    assert!(!dir.exists());
}

#[test]
fn words_are_found_in_the_page() {
    let filler = "<p>filler".repeat(30);
    let html = format!(
        "<p>a needle here{filler}<p>another Needle{filler}<p>the last needle{filler}<p>end"
    );
    let server = Server::start(move |_| Reply::html(html.clone()));
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/"));
    screen.press(Key::Char('/'));
    let text = screen.write("needle");
    assert!(text.contains("1 of 3"), "{text}");
    screen.press(Key::Enter);
    assert!(screen.status().contains("1 of 3"), "{}", screen.status());
    let text = screen.press(Key::Char('n'));
    assert!(text.contains("another Needle"), "{text}");
    assert!(screen.status().contains("2 of 3"));
    screen.press(Key::Char('n'));
    assert!(screen.press(Key::Char('n')).contains("a needle here"));
    assert!(screen.press(Key::Char('N')).contains("the last needle"));
    screen.press(Key::Esc);
    assert!(!screen.status().contains("of 3"));
    screen.press(Key::Char('/'));
    assert!(screen.write("absent").contains("nothing found"));
    // Esc goes back to where the search began.
    screen.press(Key::Esc);
    screen.press(Key::Char('g'));
    screen.press(Key::Char('/'));
    screen.write("the last");
    assert!(!screen.press(Key::Esc).contains("the last needle"));
}

#[test]
fn reader_mode_shows_only_the_text() {
    let text = "A sentence of the article. ".repeat(12);
    let html = format!(
        "<title>Story</title><style>.ad {{ display: none }}</style><nav>{}</nav>\
         <h1>The title</h1><article><p>{text}<p class=ad>buy this<p>The end.</article>\
         <footer>small print</footer>",
        "<a href=/x>menu entry</a> ".repeat(5)
    );
    let server = Server::start(move |_| Reply::html(html.clone()));
    let mut screen = Screen::new(Config::default());
    let all = screen.open(&server.url("/"));
    assert!(all.contains("menu entry"), "{all}");
    let read = screen.press(Key::Char('R'));
    assert!(read.contains("[reader]"), "{read}");
    assert!(read.contains("The title"), "{read}");
    assert!(!read.contains("menu entry"), "{read}");
    let bottom = screen.press(Key::End);
    assert!(bottom.contains("The end."), "{bottom}");
    assert!(!bottom.contains("small print"), "{bottom}");
    assert!(!bottom.contains("buy this"), "{bottom}");
    assert!(screen.press(Key::Char('R')).contains("menu entry"));
    let main = screen.press(Key::Char('m'));
    assert!(main.contains("A sentence of the article."), "{main}");
}

/// The bytes of a picture of one color.
fn png(width: u32, height: u32, color: (u8, u8, u8)) -> Vec<u8> {
    let picture = Framebuffer::filled(width, height, Rgba::rgb(color.0, color.1, color.2));
    // Tests run side by side: each call has its own folder.
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let dir = folder(&format!("png-{call}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.png");
    io::save_png(&picture, &path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    bytes
}

/// How many cells of the screen are mostly of this color.
fn cells_of(screen: &mut Screen, color: (u8, u8, u8)) -> usize {
    screen.draw();
    let picture = raster::render(&screen.grid);
    let wanted = Some(Rgba::rgb(color.0, color.1, color.2));
    let (cols, rows) = (u32::from(screen.grid.cols()), u32::from(screen.grid.rows()));
    let (width, height) = (picture.width() / cols, picture.height() / rows);
    (0..rows)
        .flat_map(|row| (0..cols).map(move |col| (col, row)))
        .filter(|&(col, row)| {
            let x = (col * width + width / 2) as i32;
            let y = (row * height + height / 4) as i32;
            picture.get(x, y) == wanted
        })
        .count()
}

fn gallery() -> Server {
    let red = png(160, 64, (255, 0, 0));
    let blue = png(320, 128, (0, 0, 255));
    Server::start(move |request| match request.path.as_str() {
        "/" => Reply::html(format!(
            "<p>top<p><img src=/red.png width=160 height=64 alt='a red square'>\
             <p>between<p><img src=/blue.png alt='a blue one'><p>under{}\
             <img src=/far.png width=80 height=64 alt=far>",
            "<p>filler".repeat(60)
        )),
        "/red.png" => Reply::new(200, "image/png", red.clone()),
        "/blue.png" | "/far.png" => Reply::new(200, "image/png", blue.clone()),
        _ => Reply::new(404, "text/plain", "no"),
    })
}

#[test]
fn pictures_are_drawn_and_shown_large() {
    let server = gallery();
    let mut screen = Screen::sized(Config::default(), 60, 24);
    screen.open(&server.url("/"));
    // 20 by 4 cells as the page asks, 40 by 8 as it measures.
    assert_eq!(cells_of(&mut screen, (255, 0, 0)), 80);
    assert_eq!(cells_of(&mut screen, (0, 0, 255)), 40 * 8);
    let text = screen.draw();
    assert!(text.contains("under"), "{text}");
    // The one far below is not asked for yet.
    assert!(!server.paths().contains(&"/far.png".to_string()));
    screen.press(Key::End);
    assert!(server.paths().contains(&"/far.png".to_string()));

    screen.press(Key::Home);
    assert!(screen.browser.picture().is_none());
    screen.press(Key::Char('i'));
    let view = screen.browser.picture().unwrap();
    assert_eq!((view.image.width(), view.image.height()), (160, 64));
    assert_eq!((view.col, view.row, view.cols, view.rows), (0, 2, 60, 21));
    assert!(screen.status().starts_with("Picture 1 of 3"));
    assert_eq!(cells_of(&mut screen, (255, 0, 0)), 60 * 12);
    screen.press(Key::Right);
    let view = screen.browser.picture().unwrap();
    assert_eq!(view.image.width(), 320);
    screen.press(Key::Esc);
    assert!(screen.browser.picture().is_none());
}

#[test]
fn without_pictures_their_words_show() {
    let server = gallery();
    let mut screen = Screen::new(Config {
        images: false,
        ..Config::default()
    });
    let text = screen.open(&server.url("/"));
    assert!(text.contains("[a red square]"), "{text}");
    assert!(text.contains("[a blue one]"), "{text}");
    assert_eq!(server.paths(), ["/"]);
}

#[test]
fn broken_and_oversized_pictures_leave_their_words() {
    let big = png(600, 600, (0, 255, 0));
    let server = Server::start(move |request| match request.path.as_str() {
        "/" => Reply::html(
            "<p><img src=/broken.png alt=broken><p><img src=/big.png alt=big>\
             <p><img src=/missing.png alt=missing><p><img src='data:image/png;base64,####' alt=bad>",
        ),
        "/broken.png" => Reply::new(200, "image/png", "not a picture"),
        "/big.png" => Reply::new(200, "image/png", big.clone()),
        _ => Reply::new(404, "text/plain", "no"),
    });
    let mut config = Config::default();
    config.limits.image_pixels = 100_000;
    let mut screen = Screen::new(config);
    let text = screen.open(&server.url("/"));
    for words in ["[broken]", "[big]", "[missing]", "[bad]"] {
        assert!(text.contains(words), "{words}: {text}");
    }
}

#[test]
fn a_page_from_outside_cannot_reach_in() {
    let inner = Server::start(|_| Reply::html("<p>secret"));
    let form = format!(
        "<form action='{}' method=post><input name=a value=1><input type=submit value=Send>\
         </form><img src='{}' width=100 height=100><p><a href='about:history?clear'>clear</a>\
         <p><a href='file:///etc/passwd'>file</a>",
        inner.url("/post"),
        inner.url("/picture.png")
    );
    let outer = Server::start(move |_| Reply::html(form.clone()));
    let public = outer.address.port();
    let dir = folder("outside");
    let mut screen = Screen::new(Config {
        classifier: Some(Arc::new(move |address: std::net::SocketAddr| {
            if address.port() == public {
                Space::Public
            } else {
                Space::Loopback
            }
        })),
        data_dir: Some(dir.clone()),
        ..Config::default()
    });
    screen.open(&outer.url("/"));
    let (col, row) = screen.find("[ Send ]");
    let text = screen.click(col, row);
    assert!(text.contains("local"), "{text}");
    assert!(screen.browser.error().is_some());
    assert!(inner.paths().is_empty(), "{:?}", inner.paths());
    screen.press(Key::Backspace);
    for link in ["clear", "file"] {
        let (col, row) = screen.find(link);
        screen.click(col, row);
        assert!(screen.browser.url().starts_with(&outer.url("/")));
        assert!(!screen.status().is_empty());
    }
    let history = std::fs::read_to_string(dir.join("history.tsv")).unwrap();
    assert!(history.contains(&outer.url("/")), "{history}");
    drop(screen);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_password_is_not_kept_wherever_an_address_carries_it() {
    let server = Server::start(|request| {
        let path = request.path.split('?').next().unwrap_or_default();
        Reply::html(match path {
            "/" => {
                "<form action=/in><input type=password name=p><input type=submit value=Go></form>"
            }
            "/in" => "<p><a href='/next?token=s%c3%a9cr%23t%20word'>next</a>",
            // A delayed refresh shows as a link to follow.
            "/next" => {
                "<meta http-equiv=refresh content='9;url=/later?back=%3Fp%3Ds%25C3%25A9cr%2523t%2Bword'>\
                 <p>second page"
            }
            "/later" => "<p><a href='/harmless?q=secret'>on</a>",
            _ => "<p>last page",
        })
    });
    let dir = folder("carried");
    let mut screen = Screen::sized(
        Config {
            data_dir: Some(dir.clone()),
            ..Config::default()
        },
        90,
        20,
    );
    screen.open(&server.url("/"));
    screen.press(Key::Tab);
    screen.write("s\u{e9}cr#t word");
    screen.press(Key::Enter);
    assert_eq!(
        screen.status(),
        "Send the password without encryption? (y/n)"
    );
    screen.write("y");
    for expected in ["second page", "on", "last page"] {
        screen.press(Key::Tab);
        let text = screen.press(Key::Enter);
        assert!(text.contains(expected), "{expected}: {text}");
        if expected != "last page" {
            screen.press(Key::Char('d'));
            assert_eq!(
                screen.status(),
                "not bookmarked: the address holds a password"
            );
        }
    }
    let history = std::fs::read_to_string(dir.join("history.tsv")).unwrap();
    for kept in ["/next", "/later", "/in?"] {
        assert!(!history.contains(kept), "{history}");
    }
    assert!(history.contains("/harmless?q=secret"), "{history}");
    assert!(!dir.join("bookmarks.toml").exists());
    drop(screen);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_answer_to_a_form_stays_out_of_the_history_when_its_tab_is_reopened() {
    let server = Server::start(|request| match (&*request.method, &*request.path) {
        ("POST", _) => Reply::new(303, "text/plain", "").with("Location", "/account"),
        (_, "/account") => Reply::html("<title>Account of Bob</title><p>answer of the form"),
        _ => Reply::html("<form method=post action=/in><input type=submit value=Go></form>"),
    });
    let dir = folder("answer");
    let mut screen = Screen::new(Config {
        data_dir: Some(dir.clone()),
        ..Config::default()
    });
    screen.open(&server.url("/"));
    screen.press(Key::Tab);
    assert!(screen.press(Key::Enter).contains("answer of the form"));
    for _ in 0..2 {
        screen.press(Key::Char('x'));
        assert!(screen.press(Key::Char('u')).contains("answer of the form"));
    }
    assert_eq!(
        server.paths(),
        ["/", "/in", "/account", "/account", "/account"]
    );
    let history = std::fs::read_to_string(dir.join("history.tsv")).unwrap();
    assert!(history.contains(&server.url("/")), "{history}");
    assert!(!history.contains("/account"), "{history}");
    drop(screen);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn details_open_and_close() {
    let server = Server::start(|_| {
        Reply::html(
            "<details><summary>Click to open</summary><p>Hidden inside.</details>\
             <details open><summary style=display:flex>Already open</summary>in sight</details>\
             <details>no summary <b>here</b></details>",
        )
    });
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/"));
    assert!(text.contains("▸ Click to open"), "{text}");
    assert!(text.contains("in sight"), "{text}");
    assert!(text.contains("▸ Details"), "{text}");
    assert!(!text.contains("Hidden inside."), "{text}");
    assert!(!text.contains("no summary"), "{text}");

    // With the mouse.
    let (col, row) = screen.find("Click to open");
    let text = screen.click(col, row);
    assert!(text.contains("▾ Click to open"), "{text}");
    assert!(text.contains("Hidden inside."), "{text}");
    let text = screen.click(col, row);
    assert!(!text.contains("Hidden inside."), "{text}");

    // With the keyboard, which stays on the summary.
    assert!(screen.press(Key::Enter).contains("Hidden inside."));
    assert!(!screen.press(Key::Enter).contains("Hidden inside."));

    // What is shown can be found.
    screen.press(Key::Enter);
    screen.press(Key::Char('/'));
    assert!(screen.write("inside").contains("1 of 1"));
    screen.press(Key::Esc);

    // By number.
    screen.press(Key::Char('f'));
    let text = screen.press(Key::Char('3'));
    assert!(text.contains("no summary here"), "{text}");
}

#[test]
fn link_numbers_cover_no_text() {
    let server = Server::start(|_| {
        Reply::html(
            "<p>1. <a href=/v>▲</a> <a href=/a>Undocumented thing</a> (<a href=/s>site.com</a>)\
             <p><a href=/u>someone</a> <a href=/t>2 hours ago</a> | <a href=/c>17 comments</a>",
        )
    });
    let mut screen = Screen::sized(Config::default(), 70, 12);
    screen.open(&server.url("/"));
    let text = screen.press(Key::Char('f'));
    assert!(
        text.contains("1›▲ 2›Undocumented thing (3›site.com)"),
        "{text}"
    );
    assert!(
        text.contains("4›someone 5›2 hours ago | 6›17 comments"),
        "{text}"
    );
    // The page is as it was once they are put away.
    assert!(screen.press(Key::Esc).contains("1. ▲ Undocumented thing"));
}

#[test]
fn a_placeholder_does_not_look_typed_and_a_script_link_says_why() {
    let server = Server::start(|_| {
        Reply::html(
            "<p><input placeholder=Name> <input value=Ada>\
             <p><a href='javascript:go()'>run it</a>",
        )
    });
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/"));
    let style = |screen: &mut Screen, text: &str| {
        let (col, row) = screen.find(text);
        screen.grid.get(col, row).unwrap().style
    };
    assert_ne!(style(&mut screen, "Name"), style(&mut screen, "Ada"));
    let (col, row) = screen.find("run it");
    screen.click(col, row);
    assert_eq!(screen.status(), "this link needs JavaScript");
}

#[test]
fn local_pages_open_from_bookmarks_and_history() {
    let dir = folder("local");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("notes.html");
    std::fs::write(&file, "<title>Local notes</title><p>written at home").unwrap();
    let mut screen = Screen::new(Config::default());
    screen.open(file.to_str().unwrap());
    screen.press(Key::Char('d'));
    assert_eq!(screen.status(), "bookmarked");
    for list in ['b', 'v'] {
        screen.press(Key::Char(list));
        let (col, row) = screen.find("Local notes");
        // The tab bar names it too: the link is further down.
        let row = if row < 2 {
            screen
                .draw()
                .lines()
                .skip(2)
                .position(|l| l.contains("Local notes"))
                .unwrap() as u16
                + 2
        } else {
            row
        };
        let text = screen.click(col.max(4), row);
        assert!(text.contains("written at home"), "{list}: {text}");
    }
    assert!(screen.press(Key::Char('v')).contains("times are in UTC"));
    std::fs::remove_dir_all(&dir).unwrap();

    // A path that is not there is said to be so, not searched for.
    let text = screen.open(file.to_str().unwrap());
    assert!(screen.browser.url().starts_with("file:///"), "{text}");
    assert!(screen.browser.error().is_some(), "{text}");
    screen.open("ftp://user:secret@example.org/x");
    assert!(!screen.status().contains("secret"), "{}", screen.status());
}

#[test]
fn link_numbers_push_nothing_off_the_screen() {
    let server = Server::start(|_| {
        Reply::html(
            "<p><a href=a>Jump to tables</a> · <a href=b>Form</a> · <a href=c>JS link</a> · \
             <a href=d>Mail</a> · <a href=e>Broken link</a> · <a href=f>A binary file</a> · \
             <a href=g>Text file</a></p><p>after</p>",
        )
    });
    let mut screen = Screen::sized(Config::default(), 80, 12);
    screen.open(&server.url("/"));
    let before = screen.page();
    let text = screen.press(Key::Char('f'));
    for (number, name) in [
        "Jump to tables",
        "Form",
        "JS link",
        "Mail",
        "Broken link",
        "A binary file",
        "Text file",
    ]
    .iter()
    .enumerate()
    {
        let marked = format!("{}›{}", number + 1, name.split(' ').next().unwrap());
        assert!(text.contains(&marked), "{marked}:\n{before}\n{text}");
    }
}

#[test]
fn a_page_wider_than_the_screen_says_so_and_home_goes_back_to_its_start() {
    let server = Server::start(|_| {
        Reply::html(format!(
            "<p>Start of the page<pre>{}end</pre>{}",
            "wide ".repeat(30),
            "<p>more".repeat(30)
        ))
    });
    let mut screen = Screen::sized(Config::default(), 60, 12);
    screen.open(&server.url("/"));
    assert!(screen.status().contains("wider →"), "{}", screen.status());
    for home in [Key::Home, Key::Char('g'), Key::End] {
        screen.press(Key::Right);
        assert!(screen.status().contains("← wider"), "{}", screen.status());
        screen.press(home);
        assert!(screen.status().contains("wider →"), "{}", screen.status());
    }
    assert!(screen.press(Key::Home).contains("Start of the page"));
}

#[test]
fn a_focused_picture_has_a_frame() {
    let picture = png(64, 64, (40, 90, 160));
    let server = Server::start(move |request| match request.path.as_str() {
        "/p.png" => Reply::new(200, "image/png", picture.clone()),
        _ => Reply::html("<p><a href=/two><img src=p.png width=160 height=128></a>"),
    });
    let mut screen = Screen::sized(Config::default(), 60, 20);
    screen.open(&server.url("/"));
    assert!(!screen.draw().contains('┏'));
    let text = screen.press(Key::Tab);
    for corner in ['┏', '┓', '┗', '┛'] {
        assert!(text.contains(corner), "{text}");
    }
}

#[test]
fn pasted_text_goes_into_what_is_being_written() {
    let server = forms();
    let mut screen = Screen::sized(Config::default(), 70, 20);
    screen.open(&server.url("/search"));
    let paste = |screen: &mut Screen, text: &str| {
        let outcome = screen.browser.handle(&Event::Paste(text.into()));
        (outcome, screen.settle())
    };
    // With nothing to write in, none of it is a command.
    let (outcome, _) = paste(&mut screen, "q\to\n");
    assert_eq!(outcome, Outcome::Ignored);
    assert_eq!(screen.browser.url(), server.url("/search"));
    // Into a field: the Tab goes into the text and the line break sends nothing.
    screen.press(Key::Tab);
    screen.write("a");
    let (outcome, text) = paste(&mut screen, "b\tc\nd");
    assert_eq!(outcome, Outcome::Used);
    assert!(text.contains("[ab    c d_"), "{text}");
    assert_eq!(server.paths(), ["/search"]);
    screen.press(Key::Esc);
    // Into the address bar, over the address that is selected there.
    let mut address = KeyEvent::press(Key::Char('l'));
    address.ctrl = true;
    screen.browser.handle(&Event::Key(address));
    paste(&mut screen, &format!("{}\n", server.url("/pasted")));
    let text = screen.press(Key::Enter);
    assert!(text.contains("asked for /pasted"), "{text}");
}

#[test]
fn a_paste_longer_than_the_field_takes_is_cut() {
    let server = Server::start(|_| Reply::html("<p><input maxlength=10> <input type=submit>"));
    let mut screen = Screen::sized(Config::default(), 70, 12);
    screen.open(&server.url("/"));
    screen.press(Key::Tab);
    let ctrl = |screen: &mut Screen, c: char| {
        let mut key = KeyEvent::press(Key::Char(c));
        key.ctrl = true;
        screen.browser.handle(&Event::Key(key));
        screen.settle()
    };
    let paste = |screen: &mut Screen, text: &str| {
        screen.browser.handle(&Event::Paste(text.into()));
        screen.settle()
    };
    let text = paste(&mut screen, "abcdefghijKLMNOP");
    assert!(text.contains("[abcdefghij_"), "{text}");
    // A full field takes no more.
    let text = paste(&mut screen, "xyz");
    assert!(text.contains("[abcdefghij_"), "{text}");
    // What is selected makes room for as much.
    ctrl(&mut screen, 'a');
    let text = paste(&mut screen, "0123456789ABC");
    assert!(text.contains("[0123456789_"), "{text}");
    // Ctrl+V is cut the same way: twice four letters, then the two that fit.
    ctrl(&mut screen, 'a');
    paste(&mut screen, "wxyz");
    ctrl(&mut screen, 'a');
    ctrl(&mut screen, 'x');
    ctrl(&mut screen, 'v');
    ctrl(&mut screen, 'v');
    let text = ctrl(&mut screen, 'v');
    assert!(text.contains("[wxyzwxyzwx_"), "{text}");
}
