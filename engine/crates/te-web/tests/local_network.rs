//! A public page does not reach this computer or the local network, however its name is looked up: what
//! counts is where the connection that brought it goes.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{Reply, Screen, Server};
use te_core::input::Key;
use te_web::{Config, Lookup, Proxies, Space};

/// The server on `public` plays one on the internet; every other address is this machine.
fn config(public: SocketAddr, lookup: Lookup) -> Config {
    Config {
        classifier: Some(Arc::new(move |address: SocketAddr| {
            if address == public {
                Space::Public
            } else {
                Space::Loopback
            }
        })),
        lookup: Some(lookup),
        // The names are made up: no proxy would know them.
        proxies: Proxies::none(),
        ..Config::default()
    }
}

/// A page that tries, by itself, to reach `inner` in every way it has.
fn attack(inner: &str, path: &str) -> Reply {
    match path {
        "/refresh" => Reply::html(format!(
            "<meta http-equiv=refresh content='0;url={inner}/refreshed'><p>attacker page"
        )),
        "/header" => {
            Reply::html("<p>attacker page").with("Refresh", &format!("0;url={inner}/header"))
        }
        "/redirect" => Reply::redirect(&format!("{inner}/redirected")),
        _ => Reply::html(format!(
            "<link rel=stylesheet href='{inner}/sheet.css'><p>attacker page\
             <img src='{inner}/picture.png'>"
        )),
    }
}

const WAYS: [&str; 4] = ["/refresh", "/header", "/redirect", "/parts"];

#[test]
fn a_name_with_a_public_and_a_local_address_counts_as_public() {
    let inner = Server::start(|_| Reply::html("<p>local admin reached"));
    let base = inner.url("");
    let outer = Server::start(move |request| attack(&base, &request.path));
    // The name has both addresses, and the connection goes to the first, which is public.
    let (public, local) = (outer.address, inner.address);
    let lookup: Lookup = Arc::new(move |name, _| (name == "two.test").then(|| vec![public, local]));
    for path in WAYS {
        let mut screen = Screen::new(config(public, lookup.clone()));
        screen.open(&format!("http://two.test:{}{path}", public.port()));
        assert!(
            inner.paths().is_empty(),
            "{path} reached {:?}",
            inner.paths()
        );
    }
}

#[test]
fn a_connection_kept_open_stays_where_it_went_when_the_name_moves() {
    let inner = Server::start(|_| Reply::html("<p>local admin reached"));
    let base = inner.url("");
    let visits = std::sync::atomic::AtomicUsize::new(0);
    let outer = Server::keeping(move |request| {
        if request.path == "/first" || visits.fetch_add(1, Ordering::Relaxed) == 0 {
            return Reply::html("<p>first visit <a href=/parts>next</a>");
        }
        attack(&base, &request.path)
    });
    let (public, local) = (outer.address, inner.address);
    let moved = Arc::new(AtomicBool::new(false));
    let flag = moved.clone();
    let lookup: Lookup = Arc::new(move |name, _| {
        let now = if flag.load(Ordering::Relaxed) {
            local
        } else {
            public
        };
        (name == "moving.test").then(|| vec![now])
    });
    let mut screen = Screen::new(config(public, lookup));
    let url = |path: &str| format!("http://moving.test:{}{path}", public.port());
    let text = screen.open(&url("/refresh"));
    assert!(text.contains("first visit"), "{text}");
    // The name is now that of this machine, but the connection to the server is still there.
    moved.store(true, Ordering::Relaxed);
    screen.press(Key::Char('r'));
    screen.press(Key::Tab);
    assert!(inner.paths().is_empty(), "reload: {:?}", inner.paths());
    // And so for a link of the site, which the user follows.
    screen.open(&url("/first"));
    screen.press(Key::Tab);
    screen.press(Key::Enter);
    assert!(inner.paths().is_empty(), "link: {:?}", inner.paths());
    assert_eq!(outer.connections(), 1, "the connection was not used again");
}

#[test]
fn a_style_sheet_from_the_internet_brings_in_nothing_local() {
    let inner = Server::start(|_| Reply::new(200, "text/css", ""));
    let target = inner.url("/admin?wipe=1");
    // One sheet imports, and one that it imports imports in turn: both are held back, and so is what
    // one sends the browser to.
    let outer = Server::start(move |request| {
        let body = match request.path.as_str() {
            "/sheet.css" => format!("@import '/next.css'; @import '{target}';"),
            "/next.css" => format!("@import '{target}';"),
            _ => String::new(),
        };
        Reply::new(200, "text/css", body)
    });
    // A page of this machine that uses a sheet from the internet.
    let sheet = outer.url("/sheet.css");
    let page = Server::start(move |_| {
        Reply::html(format!("<link rel=stylesheet href='{sheet}'><p>local page"))
    });
    let lookup: Lookup = Arc::new(|_, _| None);
    let mut screen = Screen::new(config(outer.address, lookup));
    let text = screen.open(&page.url("/"));
    assert!(text.contains("local page"), "{text}");
    assert_eq!(outer.paths(), ["/sheet.css", "/next.css"]);
    assert!(inner.paths().is_empty(), "{:?}", inner.paths());
}

#[test]
fn a_style_sheet_from_the_internet_reads_no_local_file() {
    let dir = std::env::temp_dir().join(format!("te-web-imported-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str| {
        url::Url::from_file_path(dir.join(name))
            .unwrap()
            .to_string()
    };
    std::fs::write(dir.join("local.css"), "#a { display: none }").unwrap();
    let import = format!("@import '{}';", file("local.css"));
    let outer = Server::start(move |_| Reply::new(200, "text/css", import.clone()));
    let page = format!(
        "<link rel=stylesheet href='{}'><p id=a>local page",
        outer.url("/sheet.css")
    );
    std::fs::write(dir.join("page.html"), page).unwrap();
    let lookup: Lookup = Arc::new(|_, _| None);
    let mut screen = Screen::new(config(outer.address, lookup));
    let text = screen.open(&file("page.html"));
    assert_eq!(outer.paths(), ["/sheet.css"]);
    assert!(text.contains("local page"), "{text}");
    drop(screen);
    std::fs::remove_dir_all(&dir).unwrap();
}
