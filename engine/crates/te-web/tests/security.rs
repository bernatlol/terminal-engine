//! What a hostile page or server must not be able to do.

mod common;

use std::io::Write;
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Reply, Screen, Server};
use te_core::input::{Key, MouseKind};
use te_web::{Config, Limits, Space};

fn limited(limits: Limits) -> Screen {
    Screen::new(Config {
        limits,
        ..Config::default()
    })
}

#[test]
fn endless_redirects_stop() {
    let server = Server::start(|_| Reply::redirect("/again"));
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/"));
    assert!(text.contains("too many redirects"), "{text}");
    assert_eq!(server.paths().len(), 11);
}

#[test]
fn endless_refreshes_stop() {
    let server = Server::start(|request| {
        let n: u32 = request.path.trim_start_matches('/').parse().unwrap_or(0);
        Reply::html(format!(
            "<meta http-equiv=refresh content='0;url=/{}'>page {n}",
            n + 1
        ))
    });
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/0"));
    assert!(text.contains("page 10"), "{text}");
    assert_eq!(server.paths().len(), 11);
}

#[test]
fn a_huge_body_is_cut() {
    // Some tens of kilobytes that unpack to 64 MB. Packed before the server starts: done while
    // the browser waits for the answer, on a busy machine it takes longer than the browser does.
    let mut zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let block = [b'a'; 1 << 16];
    zip.write_all(b"<p>").unwrap();
    for _ in 0..1024 {
        zip.write_all(&block).unwrap();
    }
    let bomb = zip.finish().unwrap();
    let server = Server::start(move |request| {
        if request.path == "/bomb" {
            Reply::html(bomb.clone()).with("Content-Encoding", "gzip")
        } else {
            Reply::html(format!("<p>start{}<p>finish", " filler".repeat(100_000)))
        }
    });
    let mut screen = limited(Limits {
        html_bytes: 32 * 1024,
        ..Limits::default()
    });
    for path in ["/big", "/bomb"] {
        screen.open(&server.url(path));
        assert_eq!(
            screen.status(),
            "the page is too large and was cut",
            "{path}"
        );
        assert!(!screen.press(Key::End).contains("finish"));
    }
}

#[test]
fn a_dripping_server_does_not_hold_the_browser() {
    let server = Server::start(|_| {
        let mut reply = Reply::html(vec![b'a'; 100_000]);
        reply.drip = Some(Duration::from_millis(100));
        reply
    });
    let mut screen = limited(Limits {
        read_timeout: Duration::from_millis(500),
        page_timeout: Duration::from_millis(1500),
        ..Limits::default()
    });
    let start = Instant::now();
    screen.open(&server.url("/"));
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn huge_headers_are_refused() {
    let server = Server::start(|_| Reply::html("<p>x").with("X-Big", &"a".repeat(100_000)));
    let mut screen = Screen::new(Config::default());
    screen.open(&server.url("/"));
    assert!(screen.browser.error().is_some());
}

#[test]
fn style_sheets_are_bounded() {
    let server = Server::start(|request| match request.path.as_str() {
        "/many" => Reply::html(format!(
            "{}<p>x",
            (0..100)
                .map(|i| format!("<link rel=stylesheet href=/s{i}.css>"))
                .collect::<String>()
        )),
        "/deep" => Reply::html("<link rel=stylesheet href=/d0><p>x"),
        "/big" => Reply::html("<link rel=stylesheet href=/huge.css><p class=a>shown"),
        "/huge.css" => Reply::new(
            200,
            "text/css",
            format!("{}.a {{ display: none }}", " ".repeat(4096)),
        ),
        path => match path.strip_prefix("/d").and_then(|n| n.parse::<u32>().ok()) {
            Some(n) => Reply::new(200, "text/css", format!("@import '/d{}';", n + 1)),
            None => Reply::new(200, "text/css", ""),
        },
    });
    let mut screen = limited(Limits {
        css_bytes: 1024,
        ..Limits::default()
    });
    screen.open(&server.url("/many"));
    assert_eq!(server.paths().len(), 1 + 20);
    screen.open(&server.url("/deep"));
    assert_eq!(server.paths().len(), 1 + 20 + 1 + 4);
    // A sheet cut before its rule has no say.
    assert!(screen.open(&server.url("/big")).contains("shown"));
}

#[test]
fn a_web_page_cannot_reach_local_files() {
    let dir = std::env::temp_dir().join(format!("te-web-secret-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret.txt"), "the secret").unwrap();
    std::fs::write(dir.join("secret.css"), ".x { display: none }").unwrap();
    let file = |name: &str| {
        url::Url::from_file_path(dir.join(name))
            .unwrap()
            .to_string()
    };
    let (text_file, css_file) = (file("secret.txt"), file("secret.css"));

    let target = text_file.clone();
    let server = Server::start(move |request| match request.path.as_str() {
        "/redirect" => Reply::redirect(&target),
        "/refresh" => Reply::html(format!(
            "<meta http-equiv=refresh content='0;url={target}'>here"
        )),
        _ => Reply::html(format!(
            "<base href='{target}'><link rel=stylesheet href='{css_file}'>\
             <p class=x>visible<p><a href='{target}'>link</a><iframe src='{target}'></iframe>"
        )),
    });
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/redirect"));
    assert!(!text.contains("the secret"), "{text}");
    assert!(screen.browser.error().is_some());
    let text = screen.open(&server.url("/refresh"));
    assert!(!text.contains("the secret"), "{text}");

    let text = screen.open(&server.url("/page"));
    assert!(text.contains("visible"), "{text}");
    screen.press(Key::Tab);
    let text = screen.press(Key::Enter);
    assert!(!text.contains("the secret"), "{text}");
    assert_eq!(screen.browser.url(), server.url("/page"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_public_page_cannot_load_from_this_machine() {
    let inner = Server::start(|_| Reply::new(200, "text/css", ".x { display: none }"));
    let target = inner.url("/private");
    let by_name = format!("http://localhost:{}/private", inner.address.port());
    let (to, name) = (target.clone(), by_name.clone());
    let outer = Server::start(move |request| match request.path.as_str() {
        "/redirect" => Reply::redirect(&to),
        "/refresh" => Reply::html(format!("<meta http-equiv=refresh content='0;url={name}'>")),
        _ => Reply::html(format!(
            "<link rel=stylesheet href='{to}'><link rel=stylesheet href='{name}'>\
             <p class=x>visible<p><a href='{to}'>link</a>"
        )),
    });
    // The first server plays one on the internet.
    let public = outer.address.port();
    let config = || Config {
        classifier: Some(Arc::new(move |address: SocketAddr| {
            if address.port() == public {
                Space::Public
            } else {
                Space::Loopback
            }
        })),
        ..Config::default()
    };

    let mut screen = Screen::new(config());
    let text = screen.open(&outer.url("/page"));
    assert!(text.contains("visible"), "{text}");
    for path in ["/redirect", "/refresh"] {
        screen.open(&outer.url(path));
        assert!(
            screen.browser.error().is_some_and(|e| e.contains("local")),
            "{path}: {:?}",
            screen.browser.error()
        );
    }
    assert!(inner.paths().is_empty(), "{:?}", inner.paths());

    // Following a link is the choice of the user.
    screen.open(&outer.url("/page"));
    screen.press(Key::Tab);
    screen.press(Key::Enter);
    assert_eq!(screen.browser.url(), target);
    assert_eq!(inner.paths(), ["/private"]);
}

#[test]
fn a_certificate_nobody_vouches_for_is_rejected() {
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], PrivateKeyDer::Pkcs8(key))
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut tls = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            // The browser breaks off the handshake.
            while tls.is_handshaking() && tls.complete_io(&mut stream).is_ok() {}
            return true;
        }
        false
    });
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&format!("https://localhost:{port}/"));
    assert!(server.join().unwrap(), "nothing connected");
    assert!(text.contains("the secure connection failed"), "{text}");
}

/// Characters that move the cursor, reorder text or start terminal commands.
fn harmful(c: char) -> bool {
    c != te_core::cell::CONTINUATION
        && (c.is_control()
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

#[test]
fn nothing_a_page_says_reaches_the_terminal_as_a_command() {
    const BAD: &str = "\x1b]0;owned\x07\x1b[2J\u{9b}31m\u{202e}\r\x08\x00";
    let server = Server::start(|request| {
        if request.path == "/type" {
            return Reply::new(200, "a/b\u{9b}2J", BAD);
        }
        Reply::html(format!(
            "<title>t{BAD}&#x1b;&#x9b;&#x202e;</title><p>text{BAD}&#x1b;[2J&#x9b;x&#x202e;\
             <p><a href='/x{BAD}' title='{BAD}'>link{BAD}</a><img alt='alt{BAD}' src=a>\
             <input value='value{BAD}'><input type=submit value='b{BAD}'><select><option>o{BAD}</select>\
             <ul style='list-style: \"{BAD}\"'><li>item</ul><style>p::after {{ content: 'c\\1b [2J\\9b ' }}</style>\
             <pre>pre{BAD}</pre><textarea>area{BAD}</textarea>"
        ))
    });
    let mut screen = Screen::sized(Config::default(), 80, 40);
    let check = |screen: &mut Screen| {
        screen.draw();
        for row in 0..screen.grid.rows() {
            for col in 0..screen.grid.cols() {
                let ch = screen.grid.get(col, row).unwrap().ch;
                assert!(!harmful(ch), "U+{:04X} at {col},{row}", u32::from(ch));
            }
        }
    };
    screen.open(&server.url("/"));
    check(&mut screen);
    screen.press(Key::Tab);
    check(&mut screen);
    let (col, row) = screen.find("link");
    screen.mouse(MouseKind::Moved, col, row);
    check(&mut screen);
    screen.press(Key::Enter);
    check(&mut screen);
    screen.open(&server.url("/type"));
    check(&mut screen);
    screen.open(&format!("http://127.0.0.1:1/{BAD}"));
    check(&mut screen);
}

#[test]
fn absurd_documents_are_survived() {
    let server = Server::start(|request| {
        let body = match request.path.as_str() {
            "/deep" => format!("{}deep", "<div>".repeat(30_000)),
            "/inline" => format!("{}deep", "<span><b><i>".repeat(10_000)),
            "/tables" => format!("{}deep", "<table><tr><td>".repeat(5_000)),
            "/nodes" => "<br>".repeat(210_000),
            "/spans" => {
                "<table><tr><td colspan=999999999 rowspan=999999999>x<td>y<tr><td>z</table>"
                    .repeat(200)
            }
            "/wide" => format!("<table><tr>{}</table>", "<td>c".repeat(50_000)),
            "/attributes" => format!(
                "<p {}>x",
                (0..20_000).map(|i| format!("a{i}=1 ")).collect::<String>()
            ),
            "/braces" => format!("<style>{}</style><p>x", "@media screen{a{".repeat(20_000)),
            "/variables" => {
                let mut css = String::from(":root{--a0:xxxxxxxxxx;");
                for i in 1..40 {
                    css.push_str(&format!("--a{i}:var(--a{0}) var(--a{0});", i - 1));
                }
                format!("<style>{css}}} p {{ color: var(--a39) }}</style><p>x")
            }
            "/selectors" => format!(
                "<style>{}{{color:red}}</style>{}x",
                "div ".repeat(3_000) + "p",
                "<div>".repeat(250)
            ),
            _ => format!("<p>{}", "&amp;".repeat(200_000)),
        };
        Reply::html(body)
    });
    let mut screen = Screen::new(Config::default());
    for path in [
        "/deep",
        "/inline",
        "/tables",
        "/nodes",
        "/spans",
        "/wide",
        "/attributes",
        "/braces",
        "/variables",
        "/selectors",
        "/entities",
    ] {
        screen.open(&server.url(path));
        screen.press(Key::End);
        screen.press(Key::Tab);
        assert_eq!(screen.browser.url(), server.url(path));
    }
}

#[test]
fn badly_nested_tags_do_not_overflow_the_stack() {
    let soup = "<font><i><em><font><dd></i></a></dd><em></button></a></i><font><i>".repeat(2000);
    let server = Server::start(move |_| Reply::html(format!("<p>before{soup}")));
    let mut screen = Screen::new(Config::default());
    let text = screen.open(&server.url("/"));
    assert!(text.contains("before"), "{text}");
}

#[test]
fn a_redirect_does_not_take_a_form_to_another_server() {
    let other = Server::start(|_| Reply::html("<p>received"));
    let target = other.url("/taken");
    let server = Server::start(move |request| match request.path.as_str() {
        "/away" => Reply::new(307, "text/plain", "").with("Location", &target),
        "/stays" => Reply::new(308, "text/plain", "").with("Location", "/kept"),
        "/kept" => Reply::html("<p>kept here"),
        path => Reply::html(format!(
            "<form method=post action={}><input type=hidden name=key value=secret>\
             <input type=submit value=Go></form>",
            if path == "/first" { "/away" } else { "/stays" }
        )),
    });
    let mut screen = Screen::sized(Config::default(), 90, 20);
    screen.open(&server.url("/first"));
    screen.press(Key::Tab);
    let text = screen.press(Key::Enter);
    assert!(text.contains("the form was not sent on"), "{text}");
    assert!(other.requests().is_empty(), "{:?}", other.requests());
    // Within the same server it goes on with what it holds.
    screen.open(&server.url("/second"));
    screen.press(Key::Tab);
    let text = screen.press(Key::Enter);
    assert!(text.contains("kept here"), "{text}");
    let last = server.requests().pop().unwrap();
    assert_eq!(
        (last.method.as_str(), last.body.as_str()),
        ("POST", "key=secret")
    );
}

/// A page whose own sheet hides a paragraph, after `selectors` of a kind that is costly to apply.
fn styled_page(selectors: &str, declarations: usize, elements: usize) -> Server {
    let html = format!(
        "<style>.gone {{ display: none }} {selectors} {{ {} }}</style>{}<p class=gone>shown",
        "color:red;".repeat(declarations),
        "<i></i>".repeat(elements),
    );
    Server::start(move |_| Reply::html(html.clone()))
}

/// The sheets of a page that cost too much to apply are given up, so its hidden paragraph shows.
fn gives_up_its_sheets(server: Server) {
    let mut screen = limited(Limits {
        style_work: 100_000,
        ..Limits::default()
    });
    let text = screen.open(&server.url("/"));
    assert!(text.contains("shown"), "{text}");
}

#[test]
fn declarations_count_as_styling_work() {
    let selectors = vec!["*"; 200].join(",");
    gives_up_its_sheets(styled_page(&selectors, 1000, 0));
}

#[test]
fn rules_passed_over_count_as_styling_work() {
    // No element has such an ancestor, which is seen without testing the selectors one by one.
    let selectors = vec!["nope *"; 2000].join(",");
    gives_up_its_sheets(styled_page(&selectors, 1, 500));
}

/// Rules of one compound made of many tests, each of which takes long on the element it is for.
fn costly_compounds(compound: &str, element: &str) -> Server {
    let selectors = vec![compound; 200].join(",");
    let html = format!(
        "<style>.gone {{ display: none }} {selectors} {{ color: red }}</style>{element}\
         <p class=gone>shown"
    );
    Server::start(move |_| Reply::html(html.clone()))
}

#[test]
fn each_simple_selector_counts_as_styling_work() {
    // What has to be looked through to test one: the children, a long list of classes, a long value.
    let empty = format!("b{}", ":empty".repeat(60));
    let comments = format!("<b>{}</b>", "<!---->".repeat(2000));
    gives_up_its_sheets(costly_compounds(&empty, &comments));
    let classes = format!("i{}", ".a".repeat(60));
    let listed = format!("<i class='a {}'>x</i>", "k ".repeat(8000));
    gives_up_its_sheets(costly_compounds(&classes, &listed));
    let values = format!("i{}", "[title*=b i]".repeat(60));
    let long = format!("<i title='{}b'>x</i>", "a".repeat(20_000));
    gives_up_its_sheets(costly_compounds(&values, &long));
}

#[test]
fn the_bytes_looked_through_for_variables_count_as_styling_work() {
    // Each use of --x walks over 8 KB of a fallback that is not taken.
    let html = format!(
        "<style>.gone {{ display: none }} :root {{ --n: ; --x: var(--n,{}) }} p {{ {} }}</style>\
         <p>x<p class=gone>shown",
        "a".repeat(8000),
        format!("color:{};", "var(--x)".repeat(250)).repeat(5),
    );
    gives_up_its_sheets(Server::start(move |_| Reply::html(html.clone())));
}
