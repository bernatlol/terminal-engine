//! A small web server on this machine for the tests, so that none of them needs the internet.

// Each test program uses the part it needs.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use te_core::cell::CellGrid;
use te_core::input::{Event, Key, KeyEvent, MouseButton, MouseEvent, MouseKind};
use te_web::{Browser, Config};

/// A request the server received.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// What the server answers.
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Pause before each byte of the body, for a server that drips.
    pub drip: Option<Duration>,
}

impl Reply {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Reply {
        Reply {
            status,
            headers: vec![("Content-Type".into(), content_type.into())],
            body: body.into(),
            drip: None,
        }
    }

    pub fn html(body: impl Into<Vec<u8>>) -> Reply {
        Reply::new(200, "text/html; charset=utf-8", body)
    }

    pub fn redirect(to: &str) -> Reply {
        Reply::new(302, "text/plain", "").with("Location", to)
    }

    pub fn with(mut self, name: &str, value: &str) -> Reply {
        self.headers.push((name.into(), value.into()));
        self
    }
}

type Handler = dyn Fn(&Seen) -> Reply + Send + Sync;

pub struct Server {
    pub address: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
    connections: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

fn serve(
    stream: TcpStream,
    handler: &Handler,
    seen: &Mutex<Vec<Seen>>,
    stop: &AtomicBool,
    keep: bool,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut stream = stream;
    while answer(&mut reader, &mut stream, handler, seen, stop, keep)? && keep {
        // While nothing is asked, look now and then whether the test is over.
        stream.set_read_timeout(Some(Duration::from_millis(20)))?;
        while let Err(error) = reader.fill_buf().map(|_| ()) {
            let waiting = matches!(
                error.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            );
            if !waiting || stop.load(Ordering::Relaxed) {
                return Ok(());
            }
        }
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    }
    Ok(())
}

/// Reads one request and answers it. `false` if the connection was closed instead.
fn answer(
    reader: &mut BufReader<TcpStream>,
    stream: &mut TcpStream,
    handler: &Handler,
    seen: &Mutex<Vec<Seen>>,
    stop: &AtomicBool,
    keep: bool,
) -> std::io::Result<bool> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(false);
    }
    let mut first = line.split(' ');
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("/").to_string();
    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.to_string(), value.trim().to_string()));
        }
    }
    let length = headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length.min(1 << 20)];
    reader.read_exact(&mut body)?;
    let request = Seen {
        method,
        path,
        body: String::from_utf8_lossy(&body).into_owned(),
        headers,
    };
    seen.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(request.clone());
    let reply = handler(&request);
    let connection = if keep { "keep-alive" } else { "close" };
    let mut head = format!(
        "HTTP/1.1 {} Status\r\nConnection: {connection}\r\n",
        reply.status
    );
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", reply.body.len()));
    stream.write_all(head.as_bytes())?;
    match reply.drip {
        None => stream.write_all(&reply.body)?,
        Some(pause) => {
            for byte in &reply.body {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(pause);
                stream.write_all(&[*byte])?;
            }
        }
    }
    stream.flush()?;
    Ok(true)
}

impl Server {
    /// A server that closes each connection after its answer.
    pub fn start(handler: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Server {
        Server::serving(handler, false)
    }

    /// A server that leaves connections open for more requests.
    pub fn keeping(handler: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Server {
        Server::serving(handler, true)
    }

    /// How many connections were made to it.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }

    fn serving(handler: impl Fn(&Seen) -> Reply + Send + Sync + 'static, keep: bool) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let handler: Arc<Handler> = Arc::new(handler);
        let count = Arc::new(AtomicUsize::new(0));
        let (log, flag, counted) = (seen.clone(), stop.clone(), count.clone());
        let thread = std::thread::spawn(move || {
            let mut connections = Vec::new();
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        counted.fetch_add(1, Ordering::Relaxed);
                        let (handler, log, flag) = (handler.clone(), log.clone(), flag.clone());
                        connections.push(std::thread::spawn(move || {
                            // A browser that hangs up is not a failure of the server.
                            let _ = stream
                                .set_nonblocking(false)
                                .and_then(|()| serve(stream, &*handler, &log, &flag, keep));
                        }));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
            for connection in connections {
                let _ = connection.join();
            }
        });
        Server {
            address,
            seen,
            stop,
            connections: count,
            thread: Some(thread),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn requests(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn paths(&self) -> Vec<String> {
        self.requests().into_iter().map(|r| r.path).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A browser and the grid it is drawn on.
pub struct Screen {
    pub browser: Browser,
    pub grid: CellGrid,
}

impl Screen {
    pub fn new(config: Config) -> Screen {
        Screen::sized(config, 60, 20)
    }

    pub fn sized(config: Config, cols: u16, rows: u16) -> Screen {
        let mut browser = Browser::new(config);
        browser.set_size(cols, rows);
        Screen {
            browser,
            grid: CellGrid::new(cols, rows),
        }
    }

    /// Waits for what is loading and draws.
    pub fn settle(&mut self) -> String {
        assert!(
            self.browser.wait_idle(Duration::from_secs(30)),
            "still loading"
        );
        self.draw()
    }

    pub fn open(&mut self, address: &str) -> String {
        self.browser.open(address);
        self.settle()
    }

    /// The characters on screen, rows trimmed at the end.
    pub fn draw(&mut self) -> String {
        self.browser.draw(&mut self.grid);
        te_gfx::raster::to_text(&self.grid)
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The rows between the bars, without empty ones at the end.
    pub fn page(&mut self) -> String {
        let all = self.draw();
        let rows: Vec<&str> = all.lines().collect();
        let end = rows.len().saturating_sub(1);
        rows.get(2..end)
            .unwrap_or_default()
            .join("\n")
            .trim_end()
            .to_string()
    }

    /// Presses the keys that write `text`, one after another.
    pub fn write(&mut self, text: &str) -> String {
        for c in text.chars() {
            let mut key = KeyEvent::press(Key::Char(te_core::input::lower(c)));
            key.text = Some(c);
            self.browser.handle(&Event::Key(key));
        }
        self.settle()
    }

    pub fn status(&mut self) -> String {
        self.draw().lines().last().unwrap_or("").trim().to_string()
    }

    pub fn press(&mut self, key: Key) -> String {
        self.browser.handle(&Event::Key(KeyEvent::press(key)));
        self.settle()
    }

    pub fn mouse(&mut self, kind: MouseKind, col: u16, row: u16) -> String {
        self.browser
            .handle(&Event::Mouse(MouseEvent { col, row, kind }));
        self.settle()
    }

    pub fn click(&mut self, col: u16, row: u16) -> String {
        self.mouse(MouseKind::Down(MouseButton::Left), col, row)
    }

    /// Where `text` starts on screen.
    pub fn find(&mut self, text: &str) -> (u16, u16) {
        let all = self.draw();
        for (row, line) in all.lines().enumerate() {
            if let Some(at) = line.find(text) {
                return (line[..at].chars().count() as u16, row as u16);
            }
        }
        panic!("{text:?} is not on screen:\n{all}");
    }
}

/// Waits until `done` is true.
pub fn wait_for(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "it did not happen");
        std::thread::sleep(Duration::from_millis(5));
    }
}
