//! Loading pages and moving between them.

mod common;

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Reply, Screen, Server};
use te_core::input::{Event, Key, KeyEvent, MouseKind};
use te_web::{Config, Outcome};

fn site() -> Server {
    Server::start(|request| match request.path.as_str() {
        "/" => Reply::html(
            "<title>Start</title><link rel=stylesheet href=/style.css>\
             <p class=gone>hidden by the sheet<p class=also>hidden by the import\
             <h1>Welcome</h1><p><a href=/two>Second page</a> and <a href='#end'>the end</a></p>\
             <p>filler<br>1<br>2<br>3<br>4<br>5<br>6<br>7<br>8<br>9<br>10<br>11<br>12<br>13<br>14\
             <br>15<br>16<br>17<br>18<br>19<br>20</p><h2 id=end>The end</h2><p>last words</p>",
        ),
        "/style.css" => Reply::new(
            200,
            "text/css",
            "@import 'more.css'; .gone { display: none }",
        ),
        "/more.css" => Reply::new(200, "text/css", ".also { display: none }"),
        "/two" => Reply::html("<title>Two</title><p>This is the second page."),
        "/long" => Reply::html(format!("<p>{}", "word ".repeat(20))),
        _ => Reply::new(404, "text/html", "<p>nothing here"),
    })
}

#[test]
fn a_page_with_its_style_sheets_and_a_link_followed_and_back() {
    let server = site();
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/"));
    let mut bars = text.lines();
    assert!(bars.next().unwrap().starts_with(" Start "), "{text}");
    assert!(bars.next().unwrap().contains("http://127.0.0.1"), "{text}");
    assert!(text.contains("Welcome"), "{text}");
    assert!(!text.contains("hidden"), "{text}");
    assert_eq!(screen.browser.title(), "Start");
    assert_eq!(screen.browser.error(), None);

    screen.press(Key::Tab);
    assert_eq!(screen.status(), server.url("/two"));
    let text = screen.press(Key::Enter);
    assert!(text.contains("This is the second page."), "{text}");
    assert_eq!(screen.browser.url(), server.url("/two"));

    let text = screen.press(Key::Backspace);
    assert!(text.contains("Welcome"), "{text}");
    assert_eq!(screen.browser.url(), server.url("/"));
    screen.press(Key::Backspace);
    assert_eq!(screen.status(), "there is no page to go back to");
    // The sheets are not fetched again to go back.
    assert_eq!(server.paths().len(), 4);
}

#[test]
fn scrolling_and_places_within_a_page() {
    let server = site();
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/"));
    assert!(screen.status().starts_with("Top"));
    let text = screen.press(Key::End);
    assert!(text.contains("last words"), "{text}");
    assert!(screen.status().starts_with("Bottom"));
    let text = screen.press(Key::Home);
    assert!(text.contains("Welcome"), "{text}");
    let text = screen.press(Key::PageDown);
    assert!(!text.contains("Welcome"), "{text}");
    screen.press(Key::Char('g'));

    let (col, row) = screen.find("the end");
    let text = screen.click(col, row);
    assert!(text.contains("The end"), "{text}");
    assert!(!text.contains("Welcome"), "{text}");
    let text = screen.press(Key::Backspace);
    assert!(text.contains("Welcome"), "{text}");
    // Only the first load asked the server for anything.
    assert_eq!(server.paths().len(), 3);
}

#[test]
fn the_mouse_scrolls_shows_addresses_and_follows() {
    let server = site();
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/"));
    let (col, row) = screen.find("Second page");
    screen.mouse(MouseKind::Moved, col, row);
    assert_eq!(screen.status(), server.url("/two"));
    let text = screen.mouse(MouseKind::WheelDown, 0, 5);
    assert!(!text.contains("Welcome"), "{text}");
    screen.mouse(MouseKind::WheelUp, 0, 5);
    let text = screen.click(col, row);
    assert!(text.contains("This is the second page."), "{text}");
}

#[test]
fn a_change_of_width_lays_the_page_out_again() {
    let server = site();
    let mut screen = Screen::sized(Config::default(), 60, 10);
    screen.open(&server.url("/long"));
    assert_eq!(screen.page().trim_start_matches('\n').lines().count(), 2);
    screen.browser.handle(&Event::Resize { cols: 20, rows: 14 });
    screen.grid.resize(20, 14);
    screen.settle();
    assert_eq!(screen.page().trim_start_matches('\n').lines().count(), 7);
    // Any size at all can be drawn.
    for (cols, rows) in [(1, 1), (0, 0), (3, 3), (9, 2), (7, 6), (200, 4), (60, 10)] {
        screen.browser.handle(&Event::Resize { cols, rows });
        screen.grid.resize(cols, rows);
        screen.settle();
        screen.press(Key::Tab);
        screen.write("?");
        screen.press(Key::Char('b'));
    }
}

#[test]
fn quitting_and_events_that_are_not_for_the_browser() {
    let mut screen = Screen::new(Config::default());
    screen.open("about:home");
    let key = |key| Event::Key(KeyEvent::press(key));
    assert_eq!(
        screen.browser.handle(&key(Key::Char('z'))),
        Outcome::Ignored
    );
    let mut ctrl = KeyEvent::press(Key::Char('z'));
    ctrl.ctrl = true;
    assert_eq!(screen.browser.handle(&Event::Key(ctrl)), Outcome::Ignored);
    assert_eq!(screen.browser.handle(&key(Key::Char('q'))), Outcome::Quit);
    ctrl.key = Key::Char('c');
    assert_eq!(screen.browser.handle(&Event::Key(ctrl)), Outcome::Quit);
}

#[test]
fn kinds_of_content_and_errors() {
    let server = Server::start(|request| match request.path.as_str() {
        "/text" => Reply::new(200, "text/plain", "<b>not bold</b>\n  indented"),
        "/json" => Reply::new(200, "application/json", "{\"a\": 1}"),
        "/zip" => Reply::new(200, "application/zip", vec![0; 3000]),
        "/empty" => Reply::new(500, "text/html", ""),
        _ => Reply::new(404, "text/html", "<p>our own not found page"),
    });
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/text"));
    assert!(text.contains("<b>not bold</b>"), "{text}");
    assert!(text.contains("  indented"), "{text}");
    let text = screen.open(&server.url("/json"));
    assert!(text.contains("{\"a\": 1}"), "{text}");
    let text = screen.open(&server.url("/zip"));
    assert!(text.contains("cannot be shown"), "{text}");
    assert!(text.contains("application/zip, 3 KB"), "{text}");
    let text = screen.open(&server.url("/missing"));
    assert!(text.contains("our own not found page"), "{text}");
    assert_eq!(screen.browser.error(), None);
    let text = screen.open(&server.url("/empty"));
    assert!(text.contains("error 500"), "{text}");
    assert_eq!(
        screen.browser.error(),
        Some("The server answered with error 500.")
    );
}

#[test]
fn a_server_that_is_not_there() {
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&format!("http://127.0.0.1:{port}/"));
    assert!(text.contains("This page cannot be opened"), "{text}");
    assert!(screen.browser.error().is_some());
}

#[test]
fn compressed_pages_and_other_encodings() {
    let server = Server::start(|request| {
        if request.path == "/gzip" {
            let mut zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            zip.write_all(b"<p>unpacked text").unwrap();
            Reply::html(zip.finish().unwrap()).with("Content-Encoding", "gzip")
        } else {
            Reply::new(
                200,
                "text/html; charset=iso-8859-1",
                b"<p>se\xf1or caf\xe9".to_vec(),
            )
        }
    });
    let mut screen = Screen::new(Config::default());
    assert!(screen.open(&server.url("/gzip")).contains("unpacked text"));
    assert!(screen.open(&server.url("/latin")).contains("señor café"));
    let request = &server.requests()[0];
    assert!(request.header("accept-encoding").unwrap().contains("gzip"));
    assert!(
        request
            .header("user-agent")
            .unwrap()
            .contains("TerminalEngine/")
    );
}

#[test]
fn redirects_and_refreshes() {
    let server = Server::start(|request| match request.path.as_str() {
        "/a" => Reply::redirect("/b"),
        "/b" => Reply::redirect("c"),
        "/c" => Reply::html("<meta http-equiv=refresh content='0; url=/d'><p>moving"),
        "/d" => Reply::html("<meta http-equiv=refresh content='30; url=/e'><p>arrived"),
        _ => Reply::html("<p>too far"),
    });
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/a"));
    assert!(text.contains("arrived"), "{text}");
    assert_eq!(screen.browser.url(), server.url("/d"));
    // A refresh with a delay is offered, not followed.
    assert!(text.contains("This page leads on to"), "{text}");
    assert_eq!(server.paths(), ["/a", "/b", "/c", "/d"]);
    screen.press(Key::Tab);
    assert!(screen.press(Key::Enter).contains("too far"));
}

#[test]
fn cookies_are_sent_back_and_the_cache_is_used_until_reload() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let server = Server::start(move |request| match request.path.as_str() {
        "/login" => Reply::html("<p><a href=/who>who</a>").with("Set-Cookie", "name=ana; Path=/"),
        "/who" => Reply::html(format!(
            "<p>cookie: {}",
            request.header("cookie").unwrap_or("none")
        )),
        _ => {
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            Reply::html(format!("<p>visit {n}")).with("Cache-Control", "max-age=60")
        }
    });
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/login"));
    screen.press(Key::Tab);
    let text = screen.press(Key::Enter);
    assert!(text.contains("cookie: name=ana"), "{text}");

    assert!(screen.open(&server.url("/cached")).contains("visit 1"));
    assert!(screen.open(&server.url("/cached")).contains("visit 1"));
    assert!(screen.press(Key::Char('r')).contains("visit 2"));
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[test]
fn local_files_and_pages_of_the_browser() {
    let dir = std::env::temp_dir().join(format!("te-web-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a page.html"),
        "<link rel=stylesheet href=s.css><p>from a file<p class=x>not this<p><a href=b.txt>b</a>",
    )
    .unwrap();
    std::fs::write(dir.join("s.css"), ".x { display: none }").unwrap();
    std::fs::write(dir.join("b.txt"), "plain <words>").unwrap();

    let mut screen = Screen::new(Config::default());
    let text = screen.open(dir.join("a page.html").to_str().unwrap());
    assert!(text.contains("from a file"), "{text}");
    assert!(!text.contains("not this"), "{text}");
    assert!(screen.browser.url().starts_with("file:///"));
    screen.press(Key::Tab);
    assert!(screen.press(Key::Enter).contains("plain <words>"));

    assert!(
        screen
            .open("about:home")
            .contains("Terminal Engine browser")
    );
    assert!(
        screen
            .open("about:nothing")
            .contains("There is no such page.")
    );

    // A browser that may not read files says so.
    let mut closed = Screen::new(Config {
        files: false,
        ..Config::default()
    });
    closed.open(dir.join("b.txt").to_str().unwrap());
    let status = closed.status();
    assert!(!closed.draw().contains("plain"), "{status}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn loading_can_be_stopped() {
    let server = Server::start(|_| {
        let mut reply = Reply::html(vec![b'a'; 1000]);
        reply.drip = Some(std::time::Duration::from_millis(50));
        reply
    });
    let mut screen = Screen::new(Config::default());
    screen.browser.open(&server.url("/"));
    assert!(screen.browser.busy());
    assert!(screen.draw().contains("Loading http://127.0.0.1"));
    screen
        .browser
        .handle(&Event::Key(KeyEvent::press(Key::Esc)));
    assert!(!screen.browser.busy());
    assert_eq!(screen.status(), "stopped");
}

#[test]
fn a_redirect_written_outside_ascii_is_followed() {
    let server = Server::start(|request| match request.path.as_str() {
        "/" => Reply::redirect("/café"),
        "/caf%C3%A9" => Reply::html("<p>there"),
        _ => Reply::new(404, "text/plain", "lost"),
    });
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/"));
    assert!(text.contains("there"), "{text}");
}

#[test]
fn errors_say_what_went_wrong() {
    // A server without TLS answers a secure connection in clear.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut hello = [0; 512];
        let _ = std::io::Read::read(&mut stream, &mut hello).unwrap();
        stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .unwrap();
        // Read until the browser hangs up, so that the answer is not cut off.
        while std::io::Read::read(&mut stream, &mut hello).is_ok_and(|n| n > 0) {}
    });
    let mut screen = Screen::new(Config::default());
    screen.open(&format!("https://127.0.0.1:{port}/"));
    server.join().unwrap();
    let error = screen.browser.error().unwrap().to_string();
    assert!(!error.contains("InvalidContentType"), "{error}");
    assert!(error.contains("http address"), "{error}");
    let missing = std::env::temp_dir()
        .join("te-web-no-such-folder")
        .join("x.html");
    screen.open(missing.to_str().unwrap());
    assert_eq!(
        screen.browser.error(),
        Some("there is no file at this address")
    );
}
