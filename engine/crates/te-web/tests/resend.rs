//! Asking for a page of the history again is never freer than asking for it the first time: reloading,
//! going back or forward to a page no longer kept, reopening a closed tab, bookmarks and the address bar.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{Reply, Screen, Server};
use te_core::input::Key;
use te_web::{Config, Space};

/// The server on `public` plays one on the internet; every other address is this machine, unless
/// `moved` says the one on `moves` went from the internet to this machine, as a name may.
struct Net {
    public: u16,
    moves: u16,
    moved: Arc<AtomicBool>,
}

impl Net {
    fn config(&self) -> Config {
        let (public, moves, moved) = (self.public, self.moves, self.moved.clone());
        Config {
            classifier: Some(Arc::new(move |address: SocketAddr| {
                let port = address.port();
                if port == public || port == moves && !moved.load(Ordering::Relaxed) {
                    Space::Public
                } else {
                    Space::Loopback
                }
            })),
            ..Config::default()
        }
    }
}

/// A server of this machine, and one of the internet whose pages all try to make the browser ask the
/// first for `/admin`: `/refresh`, `/header`, `/get` and `/post`.
fn hostile() -> (Server, Server) {
    let inner = Server::start(|_| Reply::html("<p>local admin reached"));
    let target = inner.url("/admin?wipe=1");
    let outer = Server::start(move |request| match request.path.as_str() {
        "/refresh" => Reply::html(format!(
            "<meta http-equiv=refresh content='0;url={target}'>"
        )),
        "/header" => Reply::html("<p>x").with("Refresh", &format!("0;url={target}")),
        "/get" => Reply::html(format!(
            "<form action='{target}'><input type=hidden name=wipe value=1><input type=submit value=Go>\
             </form>"
        )),
        "/post" => Reply::html(format!(
            "<form action='{target}' method=post><input type=hidden name=a value=1>\
             <input type=submit value=Go></form>"
        )),
        path => Reply::html(format!("<title>{path}</title><p>page {path}")),
    });
    (inner, outer)
}

fn screen_for(outer: &Server) -> Screen {
    let net = Net {
        public: outer.address.port(),
        moves: 0,
        moved: Arc::default(),
    };
    Screen::new(net.config())
}

/// Opens the page of `outer` at `path` and does what it takes to be refused.
fn be_refused(screen: &mut Screen, outer: &Server, path: &str) {
    screen.open(&outer.url(path));
    if matches!(path, "/get" | "/post") {
        screen.press(Key::Tab);
        screen.press(Key::Enter);
    }
    assert_refused(screen, path);
}

fn assert_refused(screen: &mut Screen, what: &str) {
    let text = screen.draw();
    assert!(
        screen.browser.error().is_some_and(|e| e.contains("local")),
        "{what}: {:?}\n{text}",
        screen.browser.error()
    );
}

/// Says yes if the browser asks whether to send a form again.
fn agree(screen: &mut Screen) {
    if screen.status() == "Send the form again? (y/n)" {
        screen.write("y");
    }
}

const WAYS: [&str; 4] = ["/refresh", "/header", "/get", "/post"];

#[test]
fn reloading_a_refused_page_asks_for_nothing_local() {
    let (inner, outer) = hostile();
    for path in WAYS {
        let mut screen = screen_for(&outer);
        be_refused(&mut screen, &outer, path);
        screen.press(Key::Char('r'));
        agree(&mut screen);
        screen.press(Key::F(5));
        agree(&mut screen);
        // The reload mark of the address bar.
        screen.click(5, 1);
        agree(&mut screen);
        assert!(inner.paths().is_empty(), "{path}: {:?}", inner.paths());
        assert_refused(&mut screen, path);
    }
}

#[test]
fn going_back_to_a_refused_page_that_is_no_longer_kept_asks_for_nothing_local() {
    let (inner, outer) = hostile();
    for path in WAYS {
        let mut screen = screen_for(&outer);
        be_refused(&mut screen, &outer, path);
        for i in 0..9 {
            screen.open(&outer.url(&format!("/{i}")));
        }
        for _ in 0..9 {
            screen.press(Key::Backspace);
        }
        agree(&mut screen);
        assert!(inner.paths().is_empty(), "{path}: {:?}", inner.paths());
        assert_refused(&mut screen, path);
    }
}

#[test]
fn going_forward_to_a_refused_page_that_is_no_longer_kept_asks_for_nothing_local() {
    let (inner, outer) = hostile();
    for path in WAYS {
        let mut screen = screen_for(&outer);
        for i in 0..10 {
            screen.open(&outer.url(&format!("/{i}")));
        }
        be_refused(&mut screen, &outer, path);
        // Far enough back that the last page is dropped, then forward to it again.
        let steps = if matches!(path, "/get" | "/post") {
            11
        } else {
            10
        };
        for _ in 0..steps {
            screen.press(Key::Backspace);
        }
        for _ in 0..steps {
            screen.press(Key::Char('L'));
            agree(&mut screen);
        }
        assert!(inner.paths().is_empty(), "{path}: {:?}", inner.paths());
        assert_refused(&mut screen, path);
    }
}

#[test]
fn reopening_the_tab_of_a_refused_page_asks_for_nothing_local() {
    let (inner, outer) = hostile();
    for path in WAYS {
        let mut screen = screen_for(&outer);
        be_refused(&mut screen, &outer, path);
        screen.press(Key::Char('x'));
        screen.press(Key::Char('u'));
        agree(&mut screen);
        assert!(inner.paths().is_empty(), "{path}: {:?}", inner.paths());
        assert_refused(&mut screen, path);
    }
}

#[test]
fn a_refused_address_is_not_bookmarked_nor_left_ready_in_the_address_bar() {
    let (inner, outer) = hostile();
    for path in WAYS {
        let mut screen = screen_for(&outer);
        be_refused(&mut screen, &outer, path);
        // Enter right away in the address bar sends nothing.
        screen.press(Key::Char('o'));
        screen.press(Key::Enter);
        assert!(inner.paths().is_empty(), "{path}: {:?}", inner.paths());
        screen.press(Key::Char('d'));
        assert_eq!(screen.status(), "this page cannot be bookmarked", "{path}");
    }
}

#[test]
fn a_page_reached_from_the_internet_stays_held_to_it_when_asked_again() {
    // The target is on the internet at first, and on this machine afterwards: what a hostile name does.
    let target = Server::start(|_| Reply::html("<title>Target</title><p>target"));
    let there = target.url("/target");
    let to = there.clone();
    let outer = Server::start(move |request| match request.path.as_str() {
        "/redirect" => Reply::redirect(&to),
        path => Reply::html(format!("<title>{path}</title><p>page {path}")),
    });
    let moved = Arc::new(AtomicBool::new(false));
    let net = Net {
        public: outer.address.port(),
        moves: target.address.port(),
        moved: moved.clone(),
    };
    let load = |screen: &mut Screen| {
        moved.store(false, Ordering::Relaxed);
        screen.open(&outer.url("/redirect"));
        assert_eq!(screen.browser.title(), "Target");
    };
    let mut asked = 0;
    let mut check = |screen: &mut Screen, what: &str| {
        asked += 1;
        assert_eq!(target.paths().len(), asked, "{what}: {:?}", target.paths());
        assert_refused(screen, what);
    };

    let mut screen = Screen::new(net.config());
    load(&mut screen);
    moved.store(true, Ordering::Relaxed);
    screen.press(Key::Char('r'));
    check(&mut screen, "reload");

    let mut screen = Screen::new(net.config());
    load(&mut screen);
    for i in 0..9 {
        screen.open(&outer.url(&format!("/{i}")));
    }
    moved.store(true, Ordering::Relaxed);
    for _ in 0..9 {
        screen.press(Key::Backspace);
    }
    check(&mut screen, "back");

    let mut screen = Screen::new(net.config());
    load(&mut screen);
    screen.press(Key::Char('x'));
    moved.store(true, Ordering::Relaxed);
    screen.press(Key::Char('u'));
    check(&mut screen, "reopen");
}

#[test]
fn asking_again_sends_no_cookie_that_the_first_time_did_not() {
    let bank = Server::start(|request| match request.path.as_str() {
        "/login" => {
            Reply::html("<p>in").with("Set-Cookie", "session=secret; SameSite=Strict; Path=/")
        }
        _ => Reply::html("<title>Bank</title><p>account"),
    });
    // Another site, as far as cookies go: by name, where the other is by number.
    let act = format!("http://localhost:{}/act", bank.address.port());
    let to = act.clone();
    let other = Server::start(move |request| match request.path.as_str() {
        "/refresh" => Reply::html(format!("<meta http-equiv=refresh content='0;url={to}'>")),
        "/redirect" => Reply::redirect(&to),
        _ => Reply::html("<p>x"),
    });
    for path in ["/refresh", "/redirect"] {
        let mut screen = Screen::new(Config::default());
        screen.open(&format!("http://localhost:{}/login", bank.address.port()));
        screen.open(&other.url(path));
        assert_eq!(screen.browser.title(), "Bank", "{path}");
        screen.press(Key::Char('r'));
        screen.press(Key::Char('x'));
        screen.press(Key::Char('u'));
        let sent: Vec<_> = bank
            .requests()
            .into_iter()
            .filter(|r| r.path == "/act")
            .collect();
        assert!(sent.len() >= 3, "{path}: {}", sent.len());
        for request in sent {
            assert_eq!(request.header("cookie"), None, "{path}");
        }
    }
}

#[test]
fn a_form_answered_with_a_redirect_is_not_sent_again() {
    let server = Server::start(|request| match request.path.as_str() {
        "/form" => Reply::html(
            "<form action=/send method=post><input type=hidden name=a value=1>\
             <input type=submit value=Go></form>",
        ),
        "/send" => Reply::new(303, "text/plain", "").with("Location", "/done"),
        _ => Reply::html("<title>Done</title><p>done"),
    });
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/form"));
    screen.press(Key::Tab);
    screen.press(Key::Enter);
    assert_eq!(screen.browser.title(), "Done");
    screen.press(Key::Char('r'));
    assert_ne!(screen.status(), "Send the form again? (y/n)");
    let last = server.requests().pop().unwrap();
    assert_eq!((last.method.as_str(), last.path.as_str()), ("GET", "/done"));
}

#[test]
fn a_password_sent_in_an_address_is_not_kept() {
    let server = Server::start(|request| match request.path.split('?').next() {
        Some("/form") => {
            Reply::html("<title>Form</title><form action=/s><input type=password name=pw></form>")
        }
        // A page that links to itself, and one that leads on.
        Some("/s") => Reply::html(format!(
            "<title>Sent</title><p><a href='{}'>this page</a>",
            request.path
        )),
        Some("/away") => Reply::redirect("/landed"),
        Some("/form2") => Reply::html(
            "<title>Form</title><form action=/away><input type=password name=pw></form>",
        ),
        _ => Reply::html("<title>Landed</title><p>landed"),
    });
    let dir = std::env::temp_dir().join(format!("te-web-password-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = Config {
        data_dir: Some(dir.clone()),
        ..Config::default()
    };
    let mut screen = Screen::new(config);
    for form in ["/form", "/form2"] {
        screen.open(&server.url(form));
        screen.press(Key::Tab);
        screen.write("hunter2");
        screen.press(Key::Enter);
        assert_eq!(
            screen.status(),
            "Send the password without encryption? (y/n)"
        );
        screen.write("y");
        // Every other way of getting to the same address again.
        if form == "/form" {
            assert_eq!(screen.browser.title(), "Sent");
            screen.press(Key::Char('d'));
            screen.press(Key::Char('o'));
            screen.press(Key::Enter);
            screen.press(Key::Tab);
            screen.press(Key::Enter);
            screen.press(Key::Char('r'));
            screen.press(Key::Char('x'));
            screen.press(Key::Char('u'));
            assert_eq!(screen.browser.title(), "Sent");
        }
    }
    assert!(server.paths().iter().any(|p| p == "/s?pw=hunter2"));

    let text = screen.press(Key::Char('v'));
    assert!(text.contains("Form"), "{text}");
    assert!(
        !text.contains("hunter2") && !text.contains("Sent"),
        "{text}"
    );
    for file in ["history.tsv", "bookmarks.toml"] {
        let kept = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
        assert!(!kept.contains("hunter2"), "{file}: {kept}");
    }
    drop(screen);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_closed_tab_stays_closed_if_its_form_is_not_sent_again() {
    let server = Server::start(|request| match request.path.as_str() {
        "/form" => Reply::html(
            "<title>Form</title><form action=/send method=post><input type=hidden name=a value=1>\
             <input type=submit value=Go></form>",
        ),
        path => Reply::html(format!("<title>{path}</title><p>page {path}")),
    });
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/first"));
    screen.press(Key::Char('t'));
    screen.press(Key::Esc);
    screen.open(&server.url("/form"));
    screen.press(Key::Tab);
    screen.press(Key::Enter);
    screen.press(Key::Char('t'));
    screen.press(Key::Esc);
    screen.open(&server.url("/last"));
    // The tab with the answer to the form, between the two, is closed.
    screen.press(Key::Char('['));
    screen.press(Key::Char('x'));
    screen.press(Key::Char('['));
    assert_eq!(screen.browser.title(), "/first");
    let sent = server.paths().len();
    for _ in 0..2 {
        screen.press(Key::Char('u'));
        assert_eq!(screen.status(), "Send the form again? (y/n)");
        screen.write("n");
        assert_eq!(screen.status(), "not sent");
        assert_eq!(screen.browser.title(), "/first");
        assert_eq!(server.paths().len(), sent);
    }
    screen.press(Key::Char('u'));
    screen.write("y");
    assert_eq!(screen.browser.title(), "/send");
    assert_eq!(server.requests().pop().unwrap().body, "a=1");
}
