//! The full browser against a real Edge, Chrome or Chromium, with pages served from this machine.
//!
//! Without a browser these tests say so and pass. `TE_BROWSER` names one that is not in the usual
//! places, and `TE_REQUIRE_BROWSER=1` makes a missing one a failure.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use te_chrome::{FullBrowser, Options, Outcome};
use te_core::cell::CellGrid;
use te_core::input::{Event, Key, KeyEvent, MouseButton, MouseEvent, MouseKind};
use te_gfx::encode::Mode;

const PATIENCE: Duration = Duration::from_secs(30);
const COLS: u16 = 100;
/// Longer than the time in which two presses are a double click.
const DOUBLE: Duration = Duration::from_millis(550);
const ROWS: u16 = 33;

/// Written past the capture of the test runner, so that a skipped test is seen.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

fn required() -> bool {
    std::env::var_os("TE_REQUIRE_BROWSER").is_some_and(|v| v == "1")
}

/// The address as it is: the tests write whole ones.
fn as_written(text: &str) -> Result<String, String> {
    Ok(text.to_string())
}

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("chrome-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the folder is made");
    dir
}

/// A browser to test with, or `None` after saying why there is none.
fn browser(temp: &Path) -> Option<FullBrowser> {
    let named = std::env::var_os("TE_BROWSER").map(PathBuf::from);
    let Some(program) = named.or_else(te_chrome::find) else {
        assert!(!required(), "no browser, and TE_REQUIRE_BROWSER is set");
        say("skipped: no Edge, Chrome or Chromium here (TE_BROWSER names one)");
        return None;
    };
    let mut options = Options::new(program, as_written);
    options.temp_dir = temp.to_path_buf();
    options.mode = Mode::Half;
    match FullBrowser::launch(options, COLS, ROWS) {
        Ok(browser) => Some(browser),
        // A system that does not let the browser make its sandbox: it is never started without it.
        Err(e) if e.to_string().contains("sandbox") && !required() => {
            say(&format!("skipped: the browser cannot start here: {e}"));
            None
        }
        Err(e) => panic!("the browser does not start: {e}"),
    }
}

const FORM: &str = r#"<!doctype html><meta charset=utf-8><title>loading</title>
<style>body{margin:0;font:16px sans-serif;height:3000px}
#b{position:absolute;left:0;top:0;width:400px;height:100px}
#q{position:absolute;left:0;top:120px;width:400px;height:40px;font-size:20px}
a,#c,#d{position:absolute;left:0;width:300px;height:40px;display:block;background:#ddd}
#n{top:200px}#c{top:260px}#d{top:320px}</style>
<button id=b onclick="document.title='clicked'">Press</button>
<form action="/search"><input id=q name=q autocomplete=off></form>
<a id=n href="/other" target=_blank rel=noopener>new tab</a>
<button id=c onclick="document.title=confirm('Sure?')?'yes':'no'">ask</button>
<a id=d href="/file" download="got.bin">download</a>
<script>document.title='Form';
addEventListener('scroll',()=>{if(scrollY>50)document.title='scrolled';
else if(!scrollY&&document.title=='scrolled')document.title='back'});</script>"#;

/// Links one after another in a font narrower than the cells: their words are pushed right.
const LINKS: &str = r##"<!doctype html><meta charset=utf-8><title>links</title>
<body style="font:12px Arial,sans-serif">
<a href="#Privacy">Privacy Policy</a> <a href="#Terms">Terms of Service</a>
<a href="#Cookies">Cookie Settings</a> <a href="#Access">Accessibility</a>
<a href="#Thin">illlllllliiii</a> <a href="#Contact">Contact</a> <a href="#Careers">Careers</a>
<br><a href="#Delete">Delete account</a> <a href="#Keep">Keep account</a>
<script>onhashchange=()=>document.title='went to '+location.hash</script>"##;

/// Words a page has but does not show, next to ones it does.
const HIDDEN: &str = r##"<!doctype html><meta charset=utf-8><title>hidden</title>
<style>body{font:14px sans-serif}p{margin:6px 0}
.sr-only{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap}
#cover{position:absolute;left:0;top:0;width:300px;height:100%;background:white}
#over{position:relative;background:#fff}</style>
<p>seen first</p>
<p style="color:transparent">no-color</p>
<p style="color:rgba(0,0,0,0)">no-alpha</p>
<div style="opacity:0"><p>no-opacity</p></div>
<div><span class="sr-only">for-readers</span></div><br>
<div style="height:0;overflow:hidden"><p>folded-menu</p></div><br>
<p style="clip-path:inset(100%)">clipped-away</p>
<p style="clip-path:inset(0 0 100% 0)">clipped-below</p>
<p style="position:relative">under-a-cover<span id=cover></span></p>
<p style="color:white">white-on-white</p>
<p><input value=plain-field> <input type=PASSWORD value=hunter2>
<input value=masked-field style="-webkit-text-security:disc"> <input value=faded-field style="opacity:0"></p>
<div style="width:70px;overflow:hidden;white-space:nowrap">shortened beyond-the-edge</div>
<div style="width:200px">not-under <span id=over>a long marked phrase that goes on to the next line</span></div>
<p>seen last</p>"##;

/// An area of several lines and a list, to be written in and chosen from.
const AREA: &str = r##"<!doctype html><meta charset=utf-8><title>area</title>
<style>body{margin:0;font:14px sans-serif}textarea{position:absolute;left:0;top:0;width:500px;height:80px}
select{position:absolute;left:0;top:100px;width:120px;height:24px}
#long{top:140px;height:50px}</style>
<textarea id=t></textarea><select><option>Spain<option>France<option>Germany</select>
<textarea id=long>row-1
row-2
row-3
row-4
row-5
row-6
row-7
row-8</textarea>
<script>long.scrollTop=10000</script>"##;

/// A page that holds more than one answer of the browser may carry.
const HUGE: &str = r##"<!doctype html><title>huge</title><h1>huge page</h1>
<script>document.body.dataset.much='x'.repeat(70e6);document.title='filled'</script>"##;

/// A page that does nothing but ask, again and again.
const ASKING: &str = "<!doctype html><title>asking</title>\
<script>setTimeout(()=>{for(;;)alert('again and again')},300)</script>";

/// Two ways to open a page: one keeps a tie to this one, the other does not.
const OPENING: &str = r##"<!doctype html><title>opening</title>
<style>body{margin:0}button,a{position:absolute;left:0;width:300px;height:40px;display:block}
a{top:60px;background:#ddd}button{top:0}</style>
<button onclick="window.open('/at-once')">open</button>
<a href="/at-once" target=_blank rel=noopener>open apart</a>"##;

/// A page that asks as soon as it can.
const AT_ONCE: &str = r"<!doctype html><title>at once</title>
<script>alert('at once\nand again')</script>";

/// Serves the pages of the tests, a thread for each connection.
fn server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("its address"));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                let Ok(reading) = stream.try_clone() else {
                    return;
                };
                let mut lines = BufReader::new(reading).lines();
                let Some(Ok(request)) = lines.next() else {
                    return;
                };
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let path = request.split(' ').nth(1).unwrap_or("/");
                let (kind, body) = if path == "/" {
                    ("text/html", FORM.to_string())
                } else if path == "/opening" {
                    ("text/html", OPENING.to_string())
                } else if path == "/at-once" {
                    ("text/html", AT_ONCE.to_string())
                } else if path == "/asking" {
                    ("text/html", ASKING.to_string())
                } else if path == "/huge" {
                    ("text/html", HUGE.to_string())
                } else if path == "/hidden" {
                    ("text/html", HIDDEN.to_string())
                } else if path == "/area" {
                    ("text/html", AREA.to_string())
                } else if path == "/links" {
                    ("text/html", LINKS.to_string())
                } else if let Some(query) = path.strip_prefix("/search?") {
                    let query: String = query
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || "=+".contains(*c))
                        .collect();
                    ("text/html", format!("<title>Results {query}</title>Found"))
                } else if path == "/file" {
                    ("application/octet-stream", "data".to_string())
                } else {
                    ("text/html", "<title>Other</title>Another page".to_string())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    address
}

/// Updates the browser until `done` holds.
fn until(browser: &mut FullBrowser, what: &str, done: impl Fn(&FullBrowser) -> bool) {
    let start = Instant::now();
    loop {
        browser.update();
        if done(browser) {
            return;
        }
        assert!(
            start.elapsed() < PATIENCE && !browser.is_closed(),
            "waiting for {what}: title {:?}, address {:?}, message {:?}",
            browser.title(),
            browser.url(),
            browser.message()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn press(browser: &mut FullBrowser, key: Key) -> Outcome {
    browser.handle(&Event::Key(KeyEvent::press(key)))
}

fn with(browser: &mut FullBrowser, key: Key, ctrl: bool, alt: bool) -> Outcome {
    let mut event = KeyEvent::press(key);
    (event.ctrl, event.alt) = (ctrl, alt);
    if ctrl || alt {
        event.text = None;
    }
    browser.handle(&Event::Key(event))
}

fn write(browser: &mut FullBrowser, text: &str) {
    for c in text.chars() {
        press(browser, Key::Char(c));
    }
}

fn mouse(browser: &mut FullBrowser, col: u16, row: u16, kind: MouseKind) {
    browser.handle(&Event::Mouse(MouseEvent { col, row, kind }));
}

/// Clicks the cell over a place of the page: a column is 7 of its pixels and a row 14, under the two
/// rows of bars.
fn click(browser: &mut FullBrowser, x: u16, y: u16) {
    let (col, row) = (x / 7, y / 14 + 2);
    mouse(browser, col, row, MouseKind::Down(MouseButton::Left));
    mouse(browser, col, row, MouseKind::Up(MouseButton::Left));
}

/// The characters of the screen.
fn screen(browser: &mut FullBrowser) -> String {
    let mut grid = CellGrid::new(COLS, ROWS);
    browser.draw(&mut grid);
    te_gfx::raster::to_text(&grid)
}

/// The cell where `text` starts on the screen, once it is there.
fn find(browser: &mut FullBrowser, text: &str) -> (u16, u16) {
    let start = Instant::now();
    loop {
        let shown = screen(browser);
        let found = shown.lines().enumerate().skip(2).find_map(|(row, line)| {
            let at = line.find(text)?;
            Some((line[..at].chars().count() as u16, row as u16))
        });
        if let Some(found) = found {
            return found;
        }
        assert!(start.elapsed() < PATIENCE, "no {text:?} in\n{shown}");
        thread::sleep(Duration::from_millis(50));
    }
}

/// The process numbers whose command line names `folder`.
#[cfg(target_os = "linux")]
fn processes(folder: &Path) -> Vec<u32> {
    let folder = folder.to_string_lossy().into_owned();
    std::fs::read_dir("/proc")
        .expect("/proc")
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|id| {
            std::fs::read(format!("/proc/{id}/cmdline"))
                .is_ok_and(|line| String::from_utf8_lossy(&line).contains(&folder))
        })
        .collect()
}

#[test]
fn a_page_with_scripts_is_clicked_scrolled_and_searched_from() {
    let temp = folder("use");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();

    browser.open(&format!("{site}/"));
    until(&mut browser, "the script", |b| b.title() == "Form");
    until(&mut browser, "a picture", |b| b.frame().is_some());

    click(&mut browser, 40, 40);
    until(&mut browser, "the click", |b| b.title() == "clicked");

    mouse(&mut browser, 60, 20, MouseKind::WheelDown);
    until(&mut browser, "the scroll", |b| b.title() == "scrolled");
    for _ in 0..5 {
        mouse(&mut browser, 60, 20, MouseKind::WheelUp);
    }
    // Back at the top before anything there is clicked: a scroll takes a while.
    until(&mut browser, "the top", |b| b.title() == "back");

    // The search box, written in and sent with Enter.
    click(&mut browser, 40, 140);
    write(&mut browser, "tern bird");
    press(&mut browser, Key::Enter);
    until(&mut browser, "the results", |b| {
        b.title() == "Results q=tern+bird"
    });

    // The words of the page are on the screen as characters, and its address in the bar.
    until(&mut browser, "the text", |b| !b.is_loading());
    let start = Instant::now();
    while !screen(&mut browser).contains("Found") {
        assert!(start.elapsed() < PATIENCE, "{}", screen(&mut browser));
        thread::sleep(Duration::from_millis(50));
    }
    assert!(screen(&mut browser).contains("/search?q=tern+bird"));

    with(&mut browser, Key::Left, false, true);
    until(&mut browser, "the page before", |b| {
        !b.url().contains("search")
    });
    with(&mut browser, Key::Right, false, true);
    until(&mut browser, "the page after", |b| {
        b.url().contains("search")
    });

    // The address bar.
    with(&mut browser, Key::Char('l'), true, false);
    write(&mut browser, &format!("{site}/other"));
    press(&mut browser, Key::Enter);
    until(&mut browser, "the other page", |b| b.title() == "Other");

    assert_eq!(
        with(&mut browser, Key::Char('q'), true, false),
        Outcome::Quit
    );
    assert_eq!(
        with(&mut browser, Key::Char('c'), true, false),
        Outcome::Quit
    );
}

#[test]
fn the_mouse_follows_a_real_picture_wherever_it_is() {
    let temp = folder("picture");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.set_pictures(Some((10, 20)));
    browser.open(&format!("{site}/"));
    until(&mut browser, "the page", |b| {
        b.title() == "Form" && b.frame().is_some()
    });
    let mut grid = CellGrid::new(COLS, ROWS);
    let area = browser.draw(&mut grid).expect("a real picture");
    assert_eq!((area.col, area.row, area.cols, area.rows), (0, 2, COLS, 30));
    // Shown at half size further in, as a terminal that limits pictures does: the button, 400 by 100
    // of the page's 700 by 420, is then in the first 29 columns and 4 rows of it.
    browser.set_picture_place(Some((20, 10, 50, 15)));
    mouse(&mut browser, 40, 11, MouseKind::Down(MouseButton::Left));
    mouse(&mut browser, 40, 11, MouseKind::Up(MouseButton::Left));
    until(&mut browser, "the click", |b| b.title() == "clicked");
}

#[test]
fn tabs_questions_and_downloads() {
    let temp = folder("tabs");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/"));
    until(&mut browser, "the page", |b| {
        b.title() == "Form" && b.frame().is_some()
    });

    // A link that asks for a new tab opens one, shown at once.
    click(&mut browser, 40, 220);
    until(&mut browser, "the new tab", |b| {
        b.tabs() == 2 && b.title() == "Other"
    });
    with(&mut browser, Key::Char('1'), false, true);
    until(&mut browser, "the first tab", |b| b.title() == "Form");
    with(&mut browser, Key::Char('2'), false, true);
    with(&mut browser, Key::Char('w'), true, false);
    until(&mut browser, "one tab", |b| {
        b.tabs() == 1 && b.title() == "Form"
    });
    with(&mut browser, Key::Char('t'), true, false);
    write(&mut browser, &format!("{site}/other"));
    press(&mut browser, Key::Enter);
    until(&mut browser, "a tab of one's own", |b| {
        b.tabs() == 2 && b.title() == "Other"
    });
    with(&mut browser, Key::Char('w'), true, false);
    until(&mut browser, "the form again", |b| b.title() == "Form");

    // Closing the only tab leaves an empty one, which works.
    with(&mut browser, Key::Char('w'), true, false);
    until(&mut browser, "an empty tab", |b| {
        b.tabs() == 1 && b.title() != "Form"
    });
    browser.open(&format!("{site}/"));
    until(&mut browser, "the form in it", |b| {
        b.title() == "Form" && b.frame().is_some()
    });

    click(&mut browser, 40, 280);
    until(&mut browser, "the question", |b| {
        b.question() == Some("Sure?")
    });
    assert!(screen(&mut browser).contains("The page says:"));
    press(&mut browser, Key::Char('y'));
    until(&mut browser, "the answer", |b| b.title() == "yes");

    click(&mut browser, 40, 340);
    until(&mut browser, "the refusal", |b| {
        b.message()
            .is_some_and(|m| m.starts_with("Download refused"))
    });
    thread::sleep(Duration::from_millis(500));
    let saved = std::fs::read_dir(browser.profile().join("downloads")).map(Iterator::count);
    assert_eq!(saved.ok(), Some(0));
}

#[test]
fn a_video_plays_and_the_size_of_the_screen_is_followed() {
    let temp = folder("video");
    let video = temp.join("video.webm");
    let made = Command::new("ffmpeg")
        // Nothing to answer: it must not stop to ask.
        .stdin(std::process::Stdio::null())
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"])
        .args(["testsrc2=size=320x240:rate=15", "-t", "3", "-c:v", "libvpx"])
        .arg(&video)
        .status();
    if !made.is_ok_and(|s| s.success()) {
        say("skipped: no ffmpeg here to make a video with");
        return;
    }
    let page = temp.join("video.html");
    std::fs::write(
        &page,
        "<!doctype html><title>Video</title><body style='margin:0'>\
         <video src=video.webm autoplay muted loop style='width:100%'></video>",
    )
    .expect("written");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let file =
        format!("file:///{}", page.to_string_lossy().trim_start_matches('/')).replace('\\', "/");
    browser.open(&file);
    until(&mut browser, "the page", |b| {
        b.title() == "Video" && b.frame().is_some()
    });

    // The picture keeps changing.
    let mut seen = Vec::new();
    let start = Instant::now();
    while seen.len() < 5 {
        browser.update();
        if let Some(frame) = browser.frame()
            && seen.last() != Some(&*frame)
        {
            seen.push((*frame).clone());
        }
        assert!(start.elapsed() < PATIENCE, "{} pictures", seen.len());
        thread::sleep(Duration::from_millis(30));
    }

    // A smaller screen asks for smaller pictures. Half blocks take two pixels a column.
    let wide = browser.frame().expect("a picture").width();
    browser.handle(&Event::Resize { cols: 50, rows: 20 });
    until(&mut browser, "a smaller picture", |b| {
        b.frame().is_some_and(|f| f.width() <= 100)
    });
    assert!(wide > 100, "{wide}");
}

#[test]
fn a_page_that_crashes_is_said_and_the_browser_goes_on() {
    let temp = folder("crash");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/"));
    // Loaded whole: news of its end of loading would pass for news of the next page.
    until(&mut browser, "the page", |b| {
        b.title() == "Form" && b.frame().is_some() && !b.is_loading()
    });
    // A page of the engine that ends its own process.
    browser.open("chrome://crash");
    let start = Instant::now();
    while !screen(&mut browser).contains("The page crashed") {
        assert!(start.elapsed() < PATIENCE, "{}", screen(&mut browser));
        thread::sleep(Duration::from_millis(50));
    }
    browser.open(&format!("{site}/other"));
    until(&mut browser, "another page", |b| {
        b.title() == "Other" && b.frame().is_some()
    });
}

#[test]
fn closing_ends_the_browser_and_deletes_its_profile() {
    let temp = folder("close");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let profile = browser.profile().to_path_buf();
    assert!(profile.starts_with(&temp) && profile.is_dir());
    browser.update();
    #[cfg(target_os = "linux")]
    assert!(!processes(&profile).is_empty());
    drop(browser);
    assert!(!profile.exists());
    #[cfg(target_os = "linux")]
    {
        let start = Instant::now();
        while !processes(&profile).is_empty() {
            assert!(start.elapsed() < PATIENCE, "{:?}", processes(&profile));
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn a_program_that_is_not_there_leaves_nothing() {
    let temp = folder("missing");
    for program in [PathBuf::from("chrome"), temp.join("no-such-browser")] {
        let mut options = Options::new(program, as_written);
        options.temp_dir = temp.clone();
        assert!(FullBrowser::launch(options, 80, 24).is_err());
    }
    assert_eq!(std::fs::read_dir(&temp).expect("the folder").count(), 0);
}

#[test]
fn a_click_on_a_written_word_reaches_that_word() {
    let temp = folder("words");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/links"));
    until(&mut browser, "the page", |b| {
        b.title() == "links" && b.frame().is_some()
    });
    let links = [
        ("Keep account", "Keep"),
        ("Delete account", "Delete"),
        ("Careers", "Careers"),
        ("Contact", "Contact"),
        ("Accessibility", "Access"),
        ("Cookie Settings", "Cookies"),
        ("Terms of Service", "Terms"),
        ("Privacy Policy", "Privacy"),
    ];
    // Each word at its first and its last letter. Every click goes somewhere new.
    for last in [false, true] {
        for (words, name) in links {
            let (col, row) = find(&mut browser, words);
            let col = col + if last { words.len() as u16 - 1 } else { 0 };
            mouse(&mut browser, col, row, MouseKind::Down(MouseButton::Left));
            mouse(&mut browser, col, row, MouseKind::Up(MouseButton::Left));
            let title = format!("went to #{name}");
            until(&mut browser, &title, |b| b.title() == title);
            thread::sleep(DOUBLE);
        }
    }
}

#[test]
fn words_that_a_page_does_not_show_are_not_written_over_it() {
    let temp = folder("hidden");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/hidden"));
    until(&mut browser, "the page", |b| {
        b.title() == "hidden" && b.frame().is_some()
    });
    find(&mut browser, "seen last");
    let shown = screen(&mut browser);
    for seen in [
        "seen first",
        "plain-field",
        "•••••••",
        "shortened",
        "not-under",
    ] {
        assert!(shown.contains(seen), "no {seen:?} in\n{shown}");
    }
    for hidden in [
        "no-color",
        "no-alpha",
        "no-opacity",
        "for-readers",
        "folded",
        "clipped",
        "under-a",
        "white-on",
        "hunter2",
        "masked",
        "faded",
        "beyond-the-edge",
    ] {
        assert!(!shown.contains(hidden), "{hidden:?} in\n{shown}");
    }
}

#[test]
fn what_is_typed_in_an_area_and_chosen_from_a_list_is_written() {
    let temp = folder("area");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/area"));
    until(&mut browser, "the page", |b| {
        b.title() == "area" && b.frame().is_some()
    });
    // The list's first choice, and the end of the area that is scrolled to it.
    find(&mut browser, "Spain");
    find(&mut browser, "row-8");
    assert!(!screen(&mut browser).contains("row-1"));

    click(&mut browser, 100, 30);
    write(&mut browser, "typed words");
    press(&mut browser, Key::Enter);
    write(&mut browser, "second line");
    let first = find(&mut browser, "typed words");
    let second = find(&mut browser, "second line");
    assert_eq!((second.0, second.1), (first.0, first.1 + 1));

    click(&mut browser, 40, 110);
    press(&mut browser, Key::Down);
    press(&mut browser, Key::Enter);
    find(&mut browser, "France");
    assert!(!screen(&mut browser).contains("Spain"));
}

#[test]
fn a_page_too_large_to_be_read_loses_its_sharp_text_and_nothing_else() {
    let temp = folder("huge");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/huge"));
    until(&mut browser, "the refusal", |b| {
        b.message() == Some("This page is too large for sharp text")
    });
    assert!(!browser.is_closed());
    screen(&mut browser);
    // The next page has its words written again.
    browser.open(&format!("{site}/other"));
    until(&mut browser, "another page", |b| b.title() == "Other");
    find(&mut browser, "Another page");
}

#[test]
fn a_page_that_never_stops_asking_can_be_closed() {
    let temp = folder("asking");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/asking"));
    until(&mut browser, "the question", |b| b.question().is_some());
    press(&mut browser, Key::Enter);
    until(&mut browser, "the question again", |b| {
        b.question().is_some()
    });
    with(&mut browser, Key::Char('w'), true, false);
    until(&mut browser, "an empty tab", |b| {
        b.tabs() == 1 && b.question().is_none()
    });
    browser.open(&format!("{site}/other"));
    until(&mut browser, "another page", |b| b.title() == "Other");
}

/// A page opened by another one asks before anything else could be said to it.
#[test]
fn a_page_that_asks_as_soon_as_it_is_opened_is_heard() {
    let temp = folder("popup");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/opening"));
    until(&mut browser, "the page", |b| {
        b.title() == "opening" && b.frame().is_some()
    });
    // With a tie to the page that opens it and without one, a few times each.
    for y in [20, 80].repeat(3) {
        click(&mut browser, 40, y);
        until(&mut browser, "the question", |b| {
            b.tabs() == 2 && b.question() == Some("at once\nand again")
        });
        press(&mut browser, Key::Enter);
        until(&mut browser, "its answer", |b| b.question().is_none());
        with(&mut browser, Key::Char('w'), true, false);
        until(&mut browser, "the page again", |b| {
            b.tabs() == 1 && b.title() == "opening" && b.frame().is_some()
        });
        thread::sleep(DOUBLE);
    }
}

/// The browser opens a tab for such a click, with nothing that says which page it came from.
#[test]
fn a_link_clicked_with_the_middle_button_gets_a_tab_behind() {
    let temp = folder("middle");
    let Some(mut browser) = browser(&temp) else {
        return;
    };
    let site = server();
    browser.open(&format!("{site}/opening"));
    until(&mut browser, "the page", |b| {
        b.title() == "opening" && b.frame().is_some() && !b.is_loading()
    });
    let (col, row) = (40 / 7, 80 / 14 + 2);
    mouse(&mut browser, col, row, MouseKind::Down(MouseButton::Middle));
    mouse(&mut browser, col, row, MouseKind::Up(MouseButton::Middle));
    until(&mut browser, "its tab", |b| b.tabs() == 2);
    assert_eq!(browser.title(), "opening");
    with(&mut browser, Key::Char('2'), false, true);
    until(&mut browser, "its page", |b| {
        b.question() == Some("at once\nand again")
    });
}

/// Every file in `folder` and below.
#[cfg(target_os = "linux")]
fn files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .flat_map(|e| match e.file_type() {
            Ok(kind) if kind.is_dir() => files(&e.path()),
            _ => vec![e.path()],
        })
        .collect()
}

/// A report of a crash names the pages that were open. None may stay in the user's folders.
#[cfg(target_os = "linux")]
#[test]
fn a_crash_leaves_no_report_in_the_user_s_folders() {
    use std::os::unix::fs::PermissionsExt;

    let temp = folder("reports");
    let named = std::env::var_os("TE_BROWSER").map(PathBuf::from);
    let Some(real) = named.or_else(te_chrome::find) else {
        assert!(!required(), "no browser, and TE_REQUIRE_BROWSER is set");
        say("skipped: no Edge, Chrome or Chromium here (TE_BROWSER names one)");
        return;
    };
    // The browser, started with a home of its own to look through afterwards.
    let home = temp.join("home");
    std::fs::create_dir(&home).expect("a home");
    let program = temp.join("browser-at-home");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nexport HOME='{}'\nunset XDG_CONFIG_HOME\nexec '{}' \"$@\"\n",
            home.display(),
            real.display()
        ),
    )
    .expect("written");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).expect("runnable");
    let mut browser = loop {
        let mut options = Options::new(program.clone(), as_written);
        options.temp_dir = temp.clone();
        match FullBrowser::launch(options, COLS, ROWS) {
            // Another test was starting a program while this one was being written.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {}
            Err(e) if e.to_string().contains("sandbox") && !required() => {
                say(&format!("skipped: the browser cannot start here: {e}"));
                return;
            }
            Err(e) => panic!("the browser does not start: {e}"),
            Ok(browser) => break browser,
        }
    };
    let site = server();
    browser.open(&format!("{site}/"));
    until(&mut browser, "the page", |b| {
        b.title() == "Form" && b.frame().is_some() && !b.is_loading()
    });
    browser.open("chrome://crash");
    let start = Instant::now();
    while !screen(&mut browser).contains("The page crashed") {
        assert!(start.elapsed() < PATIENCE, "{}", screen(&mut browser));
        thread::sleep(Duration::from_millis(50));
    }
    drop(browser);
    let reports: Vec<PathBuf> = files(&home)
        .into_iter()
        .filter(|f| f.extension().is_some_and(|e| e == "dmp"))
        .collect();
    assert!(reports.is_empty(), "{reports:?}");
}

/// A stand-in for a browser that never answers: it leaves something in its temporary folder and says
/// where that is.
#[cfg(unix)]
#[test]
fn starting_can_be_given_up_and_leaves_nothing_behind() {
    use std::os::unix::fs::PermissionsExt;

    // A short path, as the browser's temporary folder is inside of the profile then.
    let temp = PathBuf::from(format!("/tmp/tc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir(&temp).expect("the folder is made");
    let scripts = folder("give-up");
    let program = scripts.join("silent");
    let said = scripts.join("said");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nmkdir \"$TMPDIR/left\"\n\
             printf '%s\\n' \"$TMPDIR\" \"$BREAKPAD_DUMP_LOCATION\" \"$CHROME_CONFIG_HOME\" > '{0}.new'\n\
             mv '{0}.new' '{0}'\nexec sleep 100\n",
            said.display()
        ),
    )
    .expect("written");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).expect("runnable");

    let start = Instant::now();
    let error = loop {
        let mut options = Options::new(program.clone(), as_written);
        options.temp_dir = temp.clone();
        let launched = FullBrowser::launch_unless(options, 80, 24, &mut || {
            said.exists() || start.elapsed() > PATIENCE
        });
        match launched {
            // Another test was starting a program while this one was being written.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {}
            Err(e) => break e,
            Ok(_) => panic!("there is no browser to start"),
        }
    };
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
    assert!(start.elapsed() < Duration::from_secs(10));
    // Its temporary folder, and where it is to put reports of crashes and its settings.
    let used = std::fs::read_to_string(&said).expect("where it was");
    assert_eq!(used.lines().count(), 3, "{used}");
    for folder in used.lines() {
        assert!(Path::new(folder).starts_with(&temp), "{used}");
    }
    assert_eq!(std::fs::read_dir(&temp).expect("the folder").count(), 0);
    std::fs::remove_dir(&temp).expect("empty");
}

#[cfg(unix)]
#[test]
fn a_temporary_folder_with_too_long_a_path_is_said_to_be_the_trouble() {
    use std::os::unix::fs::PermissionsExt;

    let scripts = folder("long-path");
    let program = scripts.join("gives-up");
    std::fs::write(
        &program,
        "#!/bin/sh\necho '[1:1:FATAL:process_singleton_posix.cc] Socket path too long: /x' >&2\n\
         i=0\nwhile [ $i -lt 60 ]; do echo \"#$i 0x1 in the trace\" >&2; i=$((i+1)); done\n",
    )
    .expect("written");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).expect("runnable");
    let error = loop {
        let mut options = Options::new(program.clone(), as_written);
        options.temp_dir = scripts.clone();
        match FullBrowser::launch(options, 80, 24) {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {}
            Err(e) => break e.to_string(),
            Ok(_) => panic!("there is no browser to start"),
        }
    };
    assert!(error.contains("set TMPDIR to a shorter one"), "{error}");
}
