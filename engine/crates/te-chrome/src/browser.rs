//! The browser's state: its tabs, what it says and what the keys and the mouse make it do. Drawing is
//! in `view.rs`.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};
use te_gfx::Framebuffer;
use te_gfx::encode::{ColorDepth, Mode};

use crate::cdp::{Connection, Incoming, TOO_LONG};
use crate::input::{self, Pointer};
use crate::line::Line;
use crate::process::{self, Process};
use crate::profile;
use crate::sharp::{self, Places, TextBox};
use crate::view::{Drawn, Shape};

/// How the name of a tab starts until the browser has made it.
const NEW: &str = "new:";
/// Most tabs open at once.
const TABS: usize = 20;
/// Longest wait for a browser to answer while it starts.
const START: Duration = Duration::from_secs(30);
/// Most messages handled in one update, so that a page that floods them does not hold the screen.
const BATCH: usize = 2000;
/// Longest title, address or message of a page that is kept, in characters.
const TEXT: usize = 2000;
/// Largest screen picture accepted, in pixels.
const FRAME_PIXELS: u64 = 16 << 20;
/// Page pixels across one column as the browser starts: about the width of a letter of body text, so
/// that lines of sharp text fit where they are.
const ZOOM: u32 = 7;
/// Page pixels across one column of the terminal, at each step of the zoom. A row is twice as tall.
const ZOOMS: [u32; 8] = [4, 5, 6, 7, 8, 10, 12, 16];
/// How often the title and address of the page are asked: scripts change them without a word.
const INFO_EVERY: Duration = Duration::from_millis(250);
/// The least time between two readings of the text of a page.
const TEXT_EVERY: Duration = Duration::from_millis(700);
/// Two presses this close in time, on one cell, are a double click.
const DOUBLE: Duration = Duration::from_millis(500);

/// How to start and show the browser.
#[derive(Debug, Clone)]
pub struct Options {
    /// The browser program: a full path, from [`crate::find`] or from the user.
    pub program: PathBuf,
    /// Characters the page is drawn with, unless real pictures are used.
    pub mode: Mode,
    /// Colors the terminal can show.
    pub colors: ColorDepth,
    /// Whether the font has sextants.
    pub sextants: bool,
    /// Whether the font has octants.
    pub octants: bool,
    /// Page pixels across one column: a smaller number shows everything larger.
    pub zoom: u32,
    /// Silences the pages.
    pub mute: bool,
    /// Writes the text of pages with the terminal's own characters over the picture, when the page is
    /// drawn with characters.
    pub sharp_text: bool,
    /// Where the profile folder is made.
    pub temp_dir: PathBuf,
    /// Turns what the user writes in the address bar into an address.
    pub resolve: fn(&str) -> Result<String, String>,
}

impl Options {
    /// The usual settings for this browser.
    pub fn new(program: PathBuf, resolve: fn(&str) -> Result<String, String>) -> Self {
        Self {
            program,
            mode: Mode::Mosaic,
            colors: ColorDepth::TrueColor,
            sextants: true,
            octants: false,
            zoom: ZOOM,
            mute: false,
            sharp_text: true,
            temp_dir: std::env::temp_dir(),
            resolve,
        }
    }
}

/// What an event did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Something changed or was sent to the page.
    Used,
    /// Nothing.
    Ignored,
    /// The user wants to leave.
    Quit,
}

/// A question a page asks with `alert`, `confirm` or `prompt`, or before being left.
#[derive(Debug)]
pub(crate) struct Dialog {
    pub(crate) kind: DialogKind,
    pub(crate) message: String,
    pub(crate) answer: Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    Leave,
}

#[derive(Debug, Default)]
pub(crate) struct Tab {
    /// The browser's name for the tab, which is also that of its main frame.
    pub(crate) target: String,
    /// Where its commands go, once the browser has said.
    session: Option<String>,
    pub(crate) title: String,
    /// The address as it is shown.
    pub(crate) url: String,
    /// The address as the browser has it, to be opened again after a crash.
    address: String,
    pub(crate) loading: bool,
    pub(crate) crashed: bool,
    /// The page has been loaded again after a crash: a second one is left as it is.
    retried: bool,
    pub(crate) dialog: Option<Dialog>,
    /// An address to open as soon as the tab is ready.
    wanted: Option<String>,
    /// The last picture of the page, as it came and decoded.
    received: Option<String>,
    pub(crate) frame: Option<Arc<Framebuffer>>,
    /// Replaced whole when the words are read again, never changed.
    pub(crate) texts: Arc<Vec<TextBox>>,
    /// What the page holds is too much to be asked for its words.
    too_large: bool,
    /// The number of the command that is reading the words of the page now shown, until answered.
    reading: Option<u64>,
}

impl Tab {
    fn is_at(&mut self, address: &str) {
        self.address = address.to_string();
        self.url = clean(address);
    }
}

pub(crate) enum Overlay {
    None,
    Address(Line),
    Help,
}

/// What an answer still to come is for.
enum Waiting {
    /// A new tab, known by a name of its own until the browser gives one.
    Created(String),
    Navigate(String),
    History(String, i64),
    Texts(String),
    Info,
    /// Only a failure matters.
    Nothing(&'static str),
}

/// A headless Edge or Chrome shown in the terminal. Dropping it closes the browser and deletes its
/// profile.
pub struct FullBrowser {
    pub(crate) options: Options,
    connection: Connection,
    process: Process,
    profile: PathBuf,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    waiting: HashMap<u64, Waiting>,
    /// The sessions of pages that were reached before it was known which tab they are of.
    reached: HashMap<String, String>,
    /// Size of the screen in cells.
    pub(crate) size: (u16, u16),
    /// Size of a cell in pixels when the page is shown as a real picture.
    pub(crate) cell: Option<(u16, u16)>,
    /// The cells a real picture of the page was put on, if not all those of the page.
    placed: Option<(u16, u16, u16, u16)>,
    pub(crate) overlay: Overlay,
    pub(crate) message: Option<String>,
    pub(crate) drawn: Drawn,
    /// Where the words last written on the screen are on the page, for the mouse.
    pub(crate) places: Places,
    held: Option<MouseButton>,
    clicked: Option<(Instant, u16, u16, u8)>,
    /// Pictures of the page received.
    frames: u64,
    texts_asked: Option<Instant>,
    texts_due: bool,
    info_asked: Instant,
    /// Set once the first tab has been asked for: what the browser had before is left alone.
    started: bool,
    lost: bool,
}

/// What a page gives to be shown on one line, without control characters and not too long.
pub(crate) fn clean(text: &str) -> String {
    kept(text, false)
}

/// The same, for a message of several lines.
fn clean_lines(text: &str) -> String {
    kept(text, true)
}

fn kept(text: &str, lines: bool) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' if lines => Some(c),
            // What keeps words apart still does.
            '\n' | '\t' => Some(' '),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => None,
            c => (!c.is_control()).then_some(c),
        })
        .take(TEXT)
        .collect()
}

/// The switches the browser starts with. No address is among them but the empty page: what the user
/// asks for goes over the control connection, where it cannot pass for a switch.
fn switches(profile: &Path, options: &Options, view: (u32, u32)) -> Vec<String> {
    let mut switches: Vec<String> = [
        "--headless=new",
        // The protocol goes over two inherited pipes: no port is opened.
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-sync",
        "--disable-extensions",
        "--disable-breakpad",
        "--no-pings",
        "--hide-scrollbars",
        // No questions of the system's password store.
        "--password-store=basic",
        "--use-mock-keychain",
        // Keeps Edge in the process that has the pipes.
        "--edge-skip-compat-layer-relaunch",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    switches.push(format!("--user-data-dir={}", profile.display()));
    switches.push(format!("--window-size={},{}", view.0, view.1));
    if options.mute {
        switches.push("--mute-audio".into());
    }
    switches.push("about:blank".into());
    switches
}

impl FullBrowser {
    /// Starts the browser for a screen of `cols` × `rows` cells, with one empty tab.
    pub fn launch(options: Options, cols: u16, rows: u16) -> io::Result<Self> {
        Self::launch_unless(options, cols, rows, &mut || false)
    }

    /// Like [`FullBrowser::launch`], but `give_up` is asked while the browser starts: once it says
    /// `true`, the browser is ended and the error is of the kind [`io::ErrorKind::Interrupted`].
    pub fn launch_unless(
        options: Options,
        cols: u16,
        rows: u16,
        give_up: &mut dyn FnMut() -> bool,
    ) -> io::Result<Self> {
        if !options.program.is_absolute() || !options.program.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "no browser at {} (give the full path of its program)",
                    options.program.display()
                ),
            ));
        }
        profile::sweep(&options.temp_dir, process::alive);
        let profile = profile::create(&options.temp_dir)?;
        let view = Shape::of((cols, rows), None, &options).view;
        let launched = process::launch(
            &options.program,
            &switches(&profile, &options, view),
            &profile,
        )?;
        let connection = Connection::new(launched.output, launched.input)?;
        let mut browser = Self::with(options, connection, launched.process, profile, (cols, rows));
        browser.handshake(give_up)?;
        Ok(browser)
    }

    fn with(
        options: Options,
        connection: Connection,
        process: Process,
        profile: PathBuf,
        size: (u16, u16),
    ) -> Self {
        Self {
            options,
            connection,
            process,
            profile,
            tabs: Vec::new(),
            active: 0,
            waiting: HashMap::new(),
            reached: HashMap::new(),
            size,
            cell: None,
            placed: None,
            overlay: Overlay::None,
            message: None,
            drawn: Drawn::default(),
            places: Places::new(),
            held: None,
            clicked: None,
            frames: 0,
            texts_asked: None,
            texts_due: false,
            info_asked: Instant::now(),
            started: false,
            lost: false,
        }
    }

    /// The first commands, each of which has to succeed.
    fn handshake(&mut self, give_up: &mut dyn FnMut() -> bool) -> io::Result<()> {
        self.call("Browser.getVersion", json!({}), give_up)?;
        // No page may write a file anywhere. Without this the browser is not used.
        self.call(
            "Browser.setDownloadBehavior",
            json!({ "behavior": "deny", "eventsEnabled": true }),
            give_up,
        )?;
        self.call(
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
            give_up,
        )?;
        // Every new page is held before it runs anything, so that it is listened to by the time it
        // asks something: a page opened by another one could ask at once.
        self.call(
            "Target.setAutoAttach",
            json!({
                "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
                "filter": [{ "type": "page" }, { "exclude": true }],
            }),
            give_up,
        )?;
        self.started = true;
        let blank = json!({ "url": "about:blank" });
        let created = self.call("Target.createTarget", blank, give_up)?;
        let target = created["targetId"].as_str().unwrap_or_default().to_string();
        self.tabs.push(Tab {
            target: target.clone(),
            ..Tab::default()
        });
        self.activate(0);
        self.claim(0);
        let start = Instant::now();
        while self.tab_of(&target).is_some_and(|t| t.session.is_none()) {
            self.asked_to_stop(give_up)?;
            if start.elapsed() > START || !self.step(Duration::from_millis(20)) {
                return Err(self.failed("the browser opened no tab"));
            }
        }
        Ok(())
    }

    fn failed(&self, why: &str) -> io::Error {
        let said = self.process.complaints();
        // It makes a socket in the temporary folder, whose path the system keeps short.
        if said.contains("Socket path too long") || said.contains("Socket name too long") {
            return io::Error::other(format!(
                "{why}: the path of the temporary folder is too long for the browser (set TMPDIR to a \
                 shorter one, such as /tmp)"
            ));
        }
        let mut message = why.to_string();
        // The line that usually says why.
        if let Some(line) = said
            .lines()
            .rev()
            .find(|l| l.contains("sandbox") || l.contains("FATAL"))
            .or_else(|| said.lines().last())
        {
            message.push_str(": ");
            message.push_str(&clean(line));
        }
        io::Error::other(message)
    }

    fn asked_to_stop(&mut self, give_up: &mut dyn FnMut() -> bool) -> io::Result<()> {
        if !give_up() {
            return Ok(());
        }
        // It is not waited for.
        self.lost = true;
        Err(io::ErrorKind::Interrupted.into())
    }

    /// Sends a command to the browser and waits for its answer.
    fn call(
        &mut self,
        method: &str,
        params: Value,
        give_up: &mut dyn FnMut() -> bool,
    ) -> io::Result<Value> {
        let id = self.connection.send(None, method, params);
        let start = Instant::now();
        while start.elapsed() < START {
            self.asked_to_stop(give_up)?;
            match self.connection.receive(Duration::from_millis(50)) {
                Ok(Some(Incoming::Answer {
                    id: answered,
                    result,
                })) if answered == id => {
                    return result.map_err(|e| self.failed(&format!("{method}: {}", clean(&e))));
                }
                Ok(Some(message)) => self.message_in(message),
                Ok(None) => {}
                Err(_) => {
                    // What it wrote last may still be on its way.
                    std::thread::sleep(Duration::from_millis(100));
                    return Err(self.failed("the browser ended while starting"));
                }
            }
        }
        Err(self.failed("the browser did not answer"))
    }

    /// Handles one message, waiting `wait` for it. `false` once the browser is gone.
    fn step(&mut self, wait: Duration) -> bool {
        match self.connection.receive(wait) {
            Ok(Some(message)) => self.message_in(message),
            Ok(None) => {}
            Err(_) => self.lost = true,
        }
        !self.lost
    }

    /// Takes in what the browser has said since the last update and decodes the latest picture.
    pub fn update(&mut self) {
        for _ in 0..BATCH {
            match self.connection.receive(Duration::ZERO) {
                Ok(Some(message)) => self.message_in(message),
                Ok(None) => break,
                Err(_) => {
                    self.lost = true;
                    break;
                }
            }
        }
        self.decode();
        self.read_texts();
        self.ask_info();
    }

    fn ask_info(&mut self) {
        if self.info_asked.elapsed() < INFO_EVERY {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.session.is_none() {
            return;
        }
        let id = self.connection.send(
            None,
            "Target.getTargetInfo",
            json!({ "targetId": tab.target }),
        );
        self.waiting.insert(id, Waiting::Info);
        self.info_asked = Instant::now();
    }

    /// Takes the title and address the browser gives for a tab.
    fn note(&mut self, info: &Value) {
        let target = info["targetId"].as_str().unwrap_or_default().to_string();
        let Some(tab) = self.tab_of_mut(&target) else {
            return;
        };
        tab.title = clean(info["title"].as_str().unwrap_or_default());
        // While a page loads or after it crashed, the address asked for is shown, not the one there.
        if !tab.loading && !tab.crashed {
            tab.is_at(info["url"].as_str().unwrap_or_default());
        }
    }

    fn decode(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let Some(data) = tab.received.take() else {
            return;
        };
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(data.as_bytes())
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                te_gfx::io::load_bytes_within(&bytes, "screen of the browser", FRAME_PIXELS)
                    .map_err(|e| e.to_string())
            });
        match decoded {
            Ok(frame) => tab.frame = Some(Arc::new(frame)),
            Err(e) => tracing::warn!("a picture of the page cannot be read: {e}"),
        }
    }

    /// Asks for the text of the page when it is to be written over the picture.
    fn read_texts(&mut self) {
        if !self.options.sharp_text
            || self.cell.is_some()
            || !self.texts_due
            || self.texts_asked.is_some_and(|at| at.elapsed() < TEXT_EVERY)
        {
            return;
        }
        // One at a time: reading a large page takes longer than the time between two readings.
        let Some(tab) = self
            .tabs
            .get(self.active)
            .filter(|t| !t.too_large && t.reading.is_none())
        else {
            return;
        };
        let (Some(session), None) = (tab.session.clone(), &tab.dialog) else {
            return;
        };
        let target = tab.target.clone();
        let id = self.connection.send(
            Some(&session),
            "DOMSnapshot.captureSnapshot",
            json!({
                "computedStyles": sharp::STYLES,
                "includePaintOrder": true,
                "includeDOMRects": true,
            }),
        );
        self.waiting.insert(id, Waiting::Texts(target));
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.reading = Some(id);
        }
        self.texts_asked = Some(Instant::now());
        self.texts_due = false;
    }

    fn tab_at(&self, target: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.target == target)
    }

    fn tab_of(&self, target: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.target == target)
    }

    fn tab_of_mut(&mut self, target: &str) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.target == target)
    }

    fn tab_with(&mut self, session: &str) -> Option<&mut Tab> {
        self.tabs
            .iter_mut()
            .find(|t| t.session.as_deref() == Some(session))
    }

    pub(crate) fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    /// The browser has reached a new page, which may be waiting to be told to run.
    fn attached(&mut self, params: &Value) {
        let info = &params["targetInfo"];
        let (Some(session), Some(target)) =
            (params["sessionId"].as_str(), info["targetId"].as_str())
        else {
            return;
        };
        if let Some(index) = self.tab_at(target) {
            self.tabs[index].session = Some(session.to_string());
            self.prepare(index);
            return;
        }
        let url = info["url"].as_str().unwrap_or_default();
        let internal = ["chrome", "devtools:", "edge:"]
            .iter()
            .any(|p| url.starts_with(p));
        // A page got ready in case it is asked for, which is not yet one the user has opened.
        let spare = info["subtype"].as_str().is_some_and(|s| !s.is_empty());
        // What the browser had before, and what is not a page of ours, is let go.
        if !self.started || info["type"] != "page" || internal || spare {
            self.release(session);
            self.tell_browser("Target.detachFromTarget", json!({ "sessionId": session }));
            return;
        }
        if info["openerId"].is_string() {
            // A tab a page opened: it is shown, as browsers do.
            if let Some(index) = self.adopt(target, session, url) {
                self.activate(index);
            }
        } else if self.creating() {
            // The tab being created for us: the answer that names it is still to come.
            self.reached.insert(target.to_string(), session.to_string());
            self.tell_session(session, "Page.enable", json!({}));
            self.release(session);
        } else {
            // Opened with the middle button on a link: a tab behind the one shown.
            self.adopt(target, session, url);
        }
    }

    /// Whether a tab we asked for is still to be named by the browser.
    fn creating(&self) -> bool {
        // The first one is asked for before there is any.
        self.tabs.is_empty()
            || self
                .waiting
                .values()
                .any(|w| matches!(w, Waiting::Created(_)))
    }

    /// Adds the tab of a page that the program did not ask for, unless there are too many.
    fn adopt(&mut self, target: &str, session: &str, url: &str) -> Option<usize> {
        if self.tabs.len() >= TABS {
            self.tell_browser("Target.closeTarget", json!({ "targetId": target }));
            self.release(session);
            self.message = Some("Too many tabs: a new one was closed".into());
            return None;
        }
        let mut tab = Tab {
            target: target.to_string(),
            session: Some(session.to_string()),
            ..Tab::default()
        };
        tab.is_at(url);
        self.tabs.push(tab);
        let index = self.tabs.len() - 1;
        self.prepare(index);
        Some(index)
    }

    /// Once every tab we asked for has its name, a page that is none of theirs is one the user
    /// opened meanwhile.
    fn adopt_reached(&mut self) {
        if self.creating() {
            return;
        }
        for (target, session) in std::mem::take(&mut self.reached) {
            self.adopt(&target, &session, "");
        }
    }

    /// Sets up the tab `index` if its page has been reached already.
    fn claim(&mut self, index: usize) {
        let reached = self
            .tabs
            .get(index)
            .and_then(|t| self.reached.remove(&t.target));
        if let Some(session) = reached {
            self.tabs[index].session = Some(session);
            self.prepare(index);
        }
    }

    fn tell_session(&mut self, session: &str, method: &'static str, params: Value) {
        let id = self.connection.send(Some(session), method, params);
        self.waiting.insert(id, Waiting::Nothing(method));
    }

    /// Lets a page that was held before it started run.
    fn release(&mut self, session: &str) {
        self.tell_session(session, "Runtime.runIfWaitingForDebugger", json!({}));
    }

    /// Sends a command to the tab `index`, if it is ready.
    fn tell(&mut self, index: usize, method: &'static str, params: Value) {
        let Some(session) = self.tabs.get(index).and_then(|t| t.session.clone()) else {
            return;
        };
        self.tell_session(&session, method, params);
    }

    fn tell_browser(&mut self, method: &'static str, params: Value) {
        let id = self.connection.send(None, method, params);
        self.waiting.insert(id, Waiting::Nothing(method));
    }

    /// What the page of a tab is told before anything else. It is said again after a crash: what was
    /// sent to the process that died may never have reached it.
    fn set_up(&mut self, index: usize) {
        self.tell(index, "Page.enable", json!({}));
        self.tell(
            index,
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        );
        self.reshape(index);
    }

    /// Sets a tab up once its session is known, and lets its page run.
    fn prepare(&mut self, index: usize) {
        self.set_up(index);
        if let Some(session) = self.tabs.get(index).and_then(|t| t.session.clone()) {
            self.release(&session);
        }
        if index == self.active {
            self.watch(index);
        }
        if let Some(url) = self.tabs.get_mut(index).and_then(|t| t.wanted.take()) {
            self.navigate(index, url);
        }
    }

    pub(crate) fn shape(&self) -> Shape {
        Shape::of(self.size, self.cell, &self.options)
    }

    /// Gives the page of a tab the size of the screen.
    fn reshape(&mut self, index: usize) {
        let shape = self.shape();
        self.tell(
            index,
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": shape.view.0, "height": shape.view.1,
                "deviceScaleFactor": shape.scale, "mobile": false,
            }),
        );
    }

    /// Asks for pictures of the tab's page as it changes.
    fn watch(&mut self, index: usize) {
        let shape = self.shape();
        self.tell(
            index,
            "Page.startScreencast",
            json!({
                "format": "jpeg", "quality": 80,
                "maxWidth": shape.frame.0, "maxHeight": shape.frame.1,
            }),
        );
        self.texts_due = true;
    }

    /// Applies a new size of the screen or of the page to the tabs.
    fn reshape_all(&mut self) {
        self.tell(self.active, "Page.stopScreencast", json!({}));
        for index in 0..self.tabs.len() {
            self.reshape(index);
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.texts = Arc::default();
            }
        }
        self.watch(self.active);
        self.places.clear();
    }

    /// The size of the screen, in cells.
    pub fn set_size(&mut self, cols: u16, rows: u16) {
        if self.size != (cols, rows) {
            self.size = (cols, rows);
            self.reshape_all();
        }
    }

    /// Shows the page as a real picture with cells of this size, or with characters.
    pub fn set_pictures(&mut self, cell: Option<(u16, u16)>) {
        if self.cell != cell {
            self.cell = cell;
            self.reshape_all();
        }
    }

    /// Says where the real picture of the page went, as column, row, columns and rows: a terminal that
    /// limits the size of pictures shows it smaller than the page's cells, and the mouse follows it.
    pub fn set_picture_place(&mut self, place: Option<(u16, u16, u16, u16)>) {
        self.placed = place;
    }

    fn activate(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if index != self.active {
            self.tell(self.active, "Page.stopScreencast", json!({}));
        }
        self.active = index;
        self.held = None;
        self.places.clear();
        let target = self.tabs[index].target.clone();
        if !target.starts_with(NEW) {
            self.tell_browser("Target.activateTarget", json!({ "targetId": target }));
            self.watch(index);
        }
    }

    fn message_in(&mut self, message: Incoming) {
        match message {
            Incoming::Answer { id, result } => self.answer(id, result),
            Incoming::Event {
                session,
                method,
                params,
            } => match session {
                Some(session) => self.page_event(&session, &method, params),
                None => self.browser_event(&method, params),
            },
        }
    }

    fn answer(&mut self, id: u64, result: Result<Value, String>) {
        let Some(waiting) = self.waiting.remove(&id) else {
            return;
        };
        match (waiting, result) {
            (Waiting::Created(name), Ok(result)) => {
                let target = result["targetId"].as_str().unwrap_or_default().to_string();
                match self.tab_at(&name) {
                    Some(index) => {
                        self.tabs[index].target = target;
                        if index == self.active {
                            self.activate(index);
                        }
                        self.claim(index);
                    }
                    // Closed before it was there.
                    None => {
                        self.reached.remove(&target);
                        self.tell_browser("Target.closeTarget", json!({ "targetId": target }));
                    }
                }
                self.adopt_reached();
            }
            (Waiting::Created(name), Err(why)) => {
                self.message = Some(format!("No new tab: {}", clean(&why)));
                self.forget(&name);
                self.adopt_reached();
            }
            (Waiting::Navigate(target), Ok(result)) => {
                let failed = result["errorText"].as_str().filter(|e| !e.is_empty());
                if let Some(why) = failed {
                    self.message = Some(format!("Could not open the page: {}", clean(why)));
                }
                // Without a new document nothing is loading.
                if let Some(tab) = self.tab_of_mut(&target)
                    && (failed.is_some() || result["loaderId"].is_null())
                {
                    tab.loading = false;
                    // Loading again after a crash failed.
                    tab.crashed |= failed.is_some() && tab.retried && tab.frame.is_none();
                }
            }
            (Waiting::Navigate(target), Err(why)) => {
                self.message = Some(format!("Could not open the page: {}", clean(&why)));
                if let Some(tab) = self.tab_of_mut(&target) {
                    tab.loading = false;
                }
            }
            (Waiting::History(target, delta), Ok(result)) => {
                let entry = result["currentIndex"]
                    .as_i64()
                    .and_then(|at| usize::try_from(at + delta).ok())
                    .and_then(|at| result["entries"].get(at))
                    .and_then(|entry| entry["id"].as_i64());
                match (entry, self.tab_at(&target)) {
                    (Some(entry), Some(index)) => self.tell(
                        index,
                        "Page.navigateToHistoryEntry",
                        json!({ "entryId": entry }),
                    ),
                    _ => self.message = Some("There is no page that way".into()),
                }
            }
            // An answer about a page that has been left is not wanted.
            (Waiting::Texts(target), Ok(result)) => {
                let view = self.shape().view;
                if let Some(tab) = self.tab_of_mut(&target)
                    && tab.reading == Some(id)
                {
                    tab.reading = None;
                    tab.texts = Arc::new(sharp::read(&result, view));
                }
            }
            (Waiting::Texts(target), Err(why)) => {
                if let Some(tab) = self.tab_of_mut(&target)
                    && tab.reading == Some(id)
                {
                    tab.reading = None;
                    if why == TOO_LONG {
                        tab.too_large = true;
                        tab.texts = Arc::default();
                        self.message = Some("This page is too large for sharp text".into());
                    } else {
                        tracing::debug!("the words of a page were not read: {why}");
                    }
                }
            }
            (Waiting::Info, Ok(result)) => self.note(&result["targetInfo"]),
            (Waiting::Info, Err(_)) => {}
            (Waiting::Nothing(method), Err(why)) => {
                tracing::debug!("{method}: {why}");
            }
            (_, Err(why)) => tracing::warn!("the browser refused: {why}"),
            (Waiting::Nothing(_), Ok(_)) => {}
        }
    }

    fn browser_event(&mut self, method: &str, params: Value) {
        let info = &params["targetInfo"];
        let target = info["targetId"]
            .as_str()
            .or_else(|| params["targetId"].as_str())
            .unwrap_or_default()
            .to_string();
        match method {
            "Target.attachedToTarget" => self.attached(&params),
            "Target.targetInfoChanged" => self.note(info),
            "Target.targetDestroyed" => {
                self.reached.remove(&target);
                self.forget(&target);
            }
            "Target.targetCrashed" => self.crashed(&target),
            "Browser.downloadWillBegin" => {
                let name = clean(params["suggestedFilename"].as_str().unwrap_or_default());
                self.message = Some(format!("Download refused: {name}"));
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.loading = false;
                }
            }
            _ => {}
        }
    }

    fn page_event(&mut self, session: &str, method: &str, params: Value) {
        if method == "Page.screencastFrame" {
            self.frames += 1;
            self.texts_due = true;
        }
        // A new process of the engine has taken over after a crash: it is set up again.
        if method == "Inspector.targetReloadedAfterCrash" {
            let found = self
                .tabs
                .iter()
                .position(|t| t.session.as_deref() == Some(session));
            if let Some(index) = found {
                self.set_up(index);
                self.release(session);
                if index == self.active {
                    self.watch(index);
                }
            }
            return;
        }
        let Some(tab) = self.tab_with(session) else {
            return;
        };
        let main = params["frameId"].as_str() == Some(tab.target.as_str());
        match method {
            "Page.screencastFrame" => {
                tab.received = params["data"].as_str().map(str::to_string);
            }
            "Page.frameStartedLoading" if main => {
                tab.loading = true;
                tab.crashed = false;
            }
            "Page.frameStoppedLoading" if main => tab.loading = false,
            "Page.frameNavigated" if params["frame"]["parentId"].is_null() => {
                tab.texts = Arc::default();
                tab.too_large = false;
                tab.reading = None;
                if let Some(url) = params["frame"]["url"].as_str() {
                    let fragment = params["frame"]["urlFragment"].as_str();
                    tab.is_at(&format!("{url}{}", fragment.unwrap_or_default()));
                }
                // Should no picture of the new page come after this.
                self.texts_due = true;
            }
            "Page.javascriptDialogOpening" => {
                let kind = match params["type"].as_str() {
                    Some("confirm") => DialogKind::Confirm,
                    Some("prompt") => DialogKind::Prompt,
                    Some("beforeunload") => DialogKind::Leave,
                    _ => DialogKind::Alert,
                };
                tab.dialog = Some(Dialog {
                    kind,
                    message: clean_lines(params["message"].as_str().unwrap_or_default()),
                    answer: Line::chosen(params["defaultPrompt"].as_str().unwrap_or_default()),
                });
            }
            "Page.javascriptDialogClosed" => tab.dialog = None,
            _ => {}
        }
    }

    /// The page of a tab has crashed. It is loaded again once; engines do crash now and then.
    fn crashed(&mut self, target: &str) {
        let Some(index) = self.tab_at(target) else {
            return;
        };
        tracing::warn!("a page crashed\n{}", self.process.complaints());
        let tab = &mut self.tabs[index];
        tab.loading = false;
        tab.frame = None;
        tab.texts = Arc::default();
        tab.too_large = false;
        tab.reading = None;
        tab.dialog = None;
        if tab.retried || tab.address.is_empty() {
            tab.crashed = true;
            return;
        }
        tab.retried = true;
        let address = tab.address.clone();
        self.navigate(index, address);
    }

    /// A tab is gone. There is always one left.
    fn forget(&mut self, target: &str) {
        let Some(index) = self.tab_at(target) else {
            return;
        };
        let was_active = index == self.active;
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = 0;
            self.new_tab();
        } else if was_active {
            let next = index.min(self.tabs.len() - 1);
            self.active = next;
            self.activate(next);
        } else if index < self.active {
            self.active -= 1;
        }
    }

    /// Opens an empty tab and shows it. It can be written to at once: it gets its page when the browser
    /// has made it.
    fn new_tab(&mut self) {
        if self.tabs.len() >= TABS {
            self.message = Some("Too many tabs".into());
            return;
        }
        let id = self
            .connection
            .send(None, "Target.createTarget", json!({ "url": "about:blank" }));
        let name = format!("{NEW}{id}");
        self.waiting.insert(id, Waiting::Created(name.clone()));
        self.tabs.push(Tab {
            target: name,
            ..Tab::default()
        });
        self.activate(self.tabs.len() - 1);
    }

    fn close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let target = tab.target.clone();
        // Forgotten now, so that a key pressed meanwhile does not go to it.
        if !target.starts_with(NEW) {
            self.tell_browser("Target.closeTarget", json!({ "targetId": target }));
        }
        self.forget(&target);
    }

    /// Opens what the user wrote, in the current tab: an address, a host name, a file or words to
    /// search.
    pub fn open(&mut self, text: &str) {
        self.message = None;
        self.may_retry();
        match (self.options.resolve)(text) {
            Ok(url) => self.navigate(self.active, url),
            Err(why) => self.message = Some(clean(&why)),
        }
    }

    /// The user asks for a page: if it crashes, it is tried once more again.
    fn may_retry(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.retried = false;
        }
    }

    fn navigate(&mut self, index: usize, url: String) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(session) = tab.session.clone() else {
            tab.wanted = Some(url);
            return;
        };
        tab.loading = true;
        tab.crashed = false;
        tab.is_at(&url);
        let target = tab.target.clone();
        let id = self
            .connection
            .send(Some(&session), "Page.navigate", json!({ "url": url }));
        self.waiting.insert(id, Waiting::Navigate(target));
    }

    fn history(&mut self, delta: i64) {
        self.may_retry();
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Some(session) = tab.session.clone() else {
            return;
        };
        let target = tab.target.clone();
        let id = self
            .connection
            .send(Some(&session), "Page.getNavigationHistory", json!({}));
        self.waiting.insert(id, Waiting::History(target, delta));
    }

    fn reload(&mut self) {
        self.may_retry();
        // After a crash there may be nothing to reload but what was asked for.
        match self.tabs.get(self.active) {
            Some(tab) if tab.crashed && !tab.address.is_empty() => {
                let address = tab.address.clone();
                self.navigate(self.active, address);
            }
            _ => self.tell(self.active, "Page.reload", json!({})),
        }
    }

    fn zoom(&mut self, zoom: u32) {
        self.options.zoom = zoom;
        self.message = Some(format!("Zoom {}%", ZOOM * 100 / zoom));
        self.reshape_all();
    }

    fn zoom_step(&mut self, larger: bool) {
        let now = self.options.zoom;
        let next = if larger {
            ZOOMS.iter().rev().find(|&&z| z < now)
        } else {
            ZOOMS.iter().find(|&&z| z > now)
        };
        if let Some(&next) = next {
            self.zoom(next);
        }
    }

    /// Acts on an input event.
    pub fn handle(&mut self, event: &Event) -> Outcome {
        match event {
            Event::Key(key) if key.is_ctrl_c() => Outcome::Quit,
            Event::Key(key) if key.kind != KeyKind::Release => self.key(key),
            Event::Mouse(mouse) => self.mouse(mouse),
            Event::Resize { cols, rows } => {
                self.set_size(*cols, *rows);
                Outcome::Used
            }
            _ => Outcome::Ignored,
        }
    }

    fn key(&mut self, key: &KeyEvent) -> Outcome {
        if key.ctrl && key.key == Key::Char('q') {
            return Outcome::Quit;
        }
        // A page may ask again and again: the keys that leave it stay the browser's.
        let leaves = key.ctrl
            && matches!(key.key, Key::Char('t' | 'w') | Key::PageUp | Key::PageDown)
            || key.alt && matches!(key.key, Key::Char('1'..='9'));
        if !leaves && self.tab().is_some_and(|t| t.dialog.is_some()) {
            self.dialog_key(key);
            return Outcome::Used;
        }
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::None => {}
            Overlay::Help => return Outcome::Used,
            Overlay::Address(mut line) => {
                match key.key {
                    Key::Esc => {}
                    Key::Enter => {
                        let text = line.text();
                        if !text.trim().is_empty() {
                            self.open(text.trim());
                        }
                    }
                    _ => {
                        line.key(key);
                        self.overlay = Overlay::Address(line);
                    }
                }
                return Outcome::Used;
            }
        }
        self.message = None;
        match (key.key, key.ctrl, key.alt) {
            (Key::F(1), ..) => self.overlay = Overlay::Help,
            (Key::F(6), ..) | (Key::Char('l'), true, false) => self.edit_address(),
            (Key::F(5), ..) | (Key::Char('r'), true, false) => self.reload(),
            (Key::Left, false, true) => self.history(-1),
            (Key::Right, false, true) => self.history(1),
            (Key::Char('t'), true, false) => {
                self.new_tab();
                self.edit_address();
            }
            (Key::Char('w'), true, false) => self.close_tab(self.active),
            (Key::PageDown, true, false) => {
                self.activate((self.active + 1) % self.tabs.len().max(1))
            }
            (Key::PageUp, true, false) => {
                let count = self.tabs.len().max(1);
                self.activate((self.active + count - 1) % count);
            }
            (Key::Char(c @ '1'..='9'), false, true) => {
                self.activate(c as usize - '1' as usize);
            }
            (Key::Char('=' | '+'), false, true) => self.zoom_step(true),
            (Key::Char('-'), false, true) => self.zoom_step(false),
            (Key::Char('0'), false, true) => self.zoom(ZOOM),
            (Key::Char('s'), false, true) => {
                self.options.sharp_text = !self.options.sharp_text;
                self.texts_due = true;
                self.message = Some(match (self.options.sharp_text, self.cell) {
                    (false, _) => "Sharp text off".into(),
                    (true, None) => "Sharp text on".into(),
                    (true, Some(_)) => "A real picture is sharp already".into(),
                });
            }
            _ => {
                if key.key == Key::Esc && self.tab().is_some_and(|t| t.loading) {
                    self.tell(self.active, "Page.stopLoading", json!({}));
                }
                for params in input::key(key) {
                    self.tell(self.active, "Input.dispatchKeyEvent", params);
                }
            }
        }
        Outcome::Used
    }

    /// Opens the address bar, with the address of the page ready to be written over.
    pub fn edit_address(&mut self) {
        let url = self.tab().map_or("", |t| t.url.as_str());
        let url = if url == "about:blank" { "" } else { url };
        self.overlay = Overlay::Address(Line::chosen(url));
    }

    fn dialog_key(&mut self, key: &KeyEvent) {
        let active = self.active;
        let Some(dialog) = self.tabs.get_mut(active).and_then(|t| t.dialog.as_mut()) else {
            return;
        };
        let typed = key.text.unwrap_or('\0').to_ascii_lowercase();
        let accept = match (dialog.kind, key.key) {
            (DialogKind::Alert, Key::Enter | Key::Esc) => true,
            (_, Key::Enter) => true,
            (_, Key::Esc) => false,
            (DialogKind::Prompt, _) => {
                dialog.answer.key(key);
                return;
            }
            (DialogKind::Confirm | DialogKind::Leave, _) if typed == 'y' => true,
            (DialogKind::Confirm | DialogKind::Leave, _) if typed == 'n' => false,
            _ => return,
        };
        let text = dialog.answer.text();
        if let Some(tab) = self.tabs.get_mut(active) {
            tab.dialog = None;
        }
        self.tell(
            active,
            "Page.handleJavaScriptDialog",
            json!({ "accept": accept, "promptText": text }),
        );
    }

    /// The place of the page under a cell of the screen, if the cell is in the page.
    fn page_point(&self, col: u16, row: u16) -> Option<(f64, f64)> {
        let shape = self.shape();
        // A real picture may cover less than the page's cells.
        let (left, top, cols, rows) = self
            .placed
            .filter(|_| self.cell.is_some())
            .unwrap_or((0, shape.top, shape.cols, shape.rows));
        let inside = col >= left && col - left < cols && row >= top && row - top < rows;
        inside.then(|| {
            // A word may be written away from where the page has it: it is that word that is meant.
            if let Some(&place) = self.places.get(&(col, row)) {
                return place;
            }
            let at = |cell: u16, cells: u16, pixels: u32| {
                (f64::from(cell) + 0.5) * f64::from(pixels) / f64::from(cells)
            };
            (
                at(col - left, cols, shape.view.0),
                at(row - top, rows, shape.view.1),
            )
        })
    }

    fn pointer(&mut self, what: Pointer, at: (f64, f64)) {
        let params = input::mouse(what, at);
        self.tell(self.active, "Input.dispatchMouseEvent", params);
    }

    fn mouse(&mut self, mouse: &MouseEvent) -> Outcome {
        let MouseEvent { col, row, kind } = *mouse;
        let pressed = matches!(kind, MouseKind::Down(_));
        if pressed && !matches!(self.overlay, Overlay::None) {
            self.overlay = Overlay::None;
            return Outcome::Used;
        }
        // A page that asks something takes no mouse.
        let asking = self.tab().is_some_and(|t| t.dialog.is_some());
        let shape = self.shape();
        if pressed && row < shape.top {
            return self.bar_click(mouse);
        }
        if asking {
            return Outcome::Ignored;
        }
        let Some(at) = self.page_point(col, row) else {
            // A button let go outside the page is let go at its edge.
            if let (MouseKind::Up(button), Some(_)) = (kind, self.held)
                && shape.rows > 0
            {
                self.held = None;
                let edge = row.clamp(shape.top, shape.top + shape.rows - 1);
                if let Some(at) = self.page_point(col.min(shape.cols.saturating_sub(1)), edge) {
                    self.pointer(Pointer::Up(button, 1), at);
                }
                return Outcome::Used;
            }
            return Outcome::Ignored;
        };
        match kind {
            MouseKind::Down(button) => {
                let count = match self.clicked {
                    Some((when, c, r, count))
                        if (c, r) == (col, row) && when.elapsed() < DOUBLE && count < 3 =>
                    {
                        count + 1
                    }
                    _ => 1,
                };
                self.clicked = Some((Instant::now(), col, row, count));
                self.held = Some(button);
                self.message = None;
                self.pointer(Pointer::Moved(None), at);
                self.pointer(Pointer::Down(button, count), at);
            }
            MouseKind::Up(button) => {
                if self.held.take().is_none() {
                    return Outcome::Ignored;
                }
                let count = self.clicked.map_or(1, |c| c.3);
                self.pointer(Pointer::Up(button, count), at);
            }
            MouseKind::Moved => self.pointer(Pointer::Moved(self.held), at),
            MouseKind::WheelUp => self.pointer(Pointer::Wheel(0.0, -input::WHEEL), at),
            MouseKind::WheelDown => self.pointer(Pointer::Wheel(0.0, input::WHEEL), at),
            MouseKind::WheelLeft => self.pointer(Pointer::Wheel(-input::WHEEL, 0.0), at),
            MouseKind::WheelRight => self.pointer(Pointer::Wheel(input::WHEEL, 0.0), at),
        }
        Outcome::Used
    }

    /// A press on the tab bar or the address bar.
    fn bar_click(&mut self, mouse: &MouseEvent) -> Outcome {
        let left = mouse.kind == MouseKind::Down(MouseButton::Left);
        let middle = mouse.kind == MouseKind::Down(MouseButton::Middle);
        if !left && !middle {
            return Outcome::Ignored;
        }
        let shape = self.shape();
        if shape.top == 2 && mouse.row == 0 {
            let col = usize::from(mouse.col);
            let place = self
                .tab_places()
                .into_iter()
                .find(|p| col >= p.start && col < p.end);
            match place {
                Some(p) if middle || p.close == Some(col) => self.close_tab(p.index),
                Some(p) => self.activate(p.index),
                None if left => {
                    self.new_tab();
                    self.edit_address();
                }
                None => {}
            }
        } else if left {
            match mouse.col {
                0..=2 => self.history(-1),
                3..=4 => self.history(1),
                5..=6 => self.reload(),
                _ => self.edit_address(),
            }
        }
        Outcome::Used
    }

    /// The title of the current tab's page.
    pub fn title(&self) -> &str {
        self.tab().map_or("", |t| t.title.as_str())
    }

    /// The address of the current tab's page.
    pub fn url(&self) -> &str {
        self.tab().map_or("", |t| t.url.as_str())
    }

    /// Whether the current tab is loading a page.
    pub fn is_loading(&self) -> bool {
        self.tab().is_some_and(|t| t.loading || t.wanted.is_some())
    }

    /// What the browser last had to say.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// What the page of the current tab is asking, if it is.
    pub fn question(&self) -> Option<&str> {
        self.tab()
            .and_then(|t| t.dialog.as_ref())
            .map(|d| d.message.as_str())
    }

    /// How many tabs are open.
    pub fn tabs(&self) -> usize {
        self.tabs.len()
    }

    /// The latest picture of the current tab's page.
    pub fn frame(&self) -> Option<Arc<Framebuffer>> {
        self.tab().and_then(|t| t.frame.clone())
    }

    /// How many pictures of pages have arrived.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The page of the current tab has crashed, also when loaded again.
    pub fn is_crashed(&self) -> bool {
        self.tab().is_some_and(|t| t.crashed)
    }

    /// The browser is gone: nothing more can happen.
    pub fn is_closed(&self) -> bool {
        self.lost
    }

    /// The folder of the profile.
    pub fn profile(&self) -> &Path {
        &self.profile
    }

    /// The process number of the browser.
    pub fn process_id(&self) -> Option<u32> {
        self.process.id()
    }

    /// Waits until the current page has loaded and its picture has settled, or has crashed, or
    /// `deadline` passes. `false` in the last case.
    pub fn settle(&mut self, deadline: Duration) -> bool {
        let start = Instant::now();
        let mut loaded = None;
        let mut pictured = (self.frames, Instant::now());
        while start.elapsed() < deadline && !self.lost {
            self.step(Duration::from_millis(20));
            self.update();
            if self.frames != pictured.0 {
                pictured = (self.frames, Instant::now());
            }
            if self.is_crashed() {
                return true;
            }
            if self.is_loading() && self.question().is_none() {
                loaded = None;
                continue;
            }
            let since = *loaded.get_or_insert_with(Instant::now);
            // A page that keeps moving is taken after a moment as it is.
            let quiet = pictured.1.elapsed() > Duration::from_millis(400);
            if self.frame().is_some()
                && since.elapsed() > Duration::from_millis(600)
                && (quiet || since.elapsed() > Duration::from_secs(2))
                && (!self.options.sharp_text
                    || self.cell.is_some()
                    || since.elapsed() > TEXT_EVERY * 2)
            {
                return true;
            }
        }
        false
    }
}

impl Drop for FullBrowser {
    /// Closes the browser, waits for it to end and deletes its profile.
    fn drop(&mut self) {
        // Asked nicely if nothing is wrong; killed in any case.
        self.connection.send(None, "Browser.close", json!({}));
        self.process.end(!std::thread::panicking() && !self.lost);
    }
}

#[cfg(test)]
mod tests {
    //! What is said to the browser, with no browser: what it says is given to [`FullBrowser`] here,
    //! and what is written to it is read back.

    use std::io::{Read, Write};
    use std::sync::mpsc::{self, Receiver, Sender};

    use te_core::cell::CellGrid;
    use te_gfx::Rgba;

    use super::*;
    use crate::sharp::Kind;

    /// Gives each command written to it to the test.
    struct Tap(Sender<Vec<u8>>);

    impl Write for Tap {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let _ = self.0.send(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A browser that says nothing and does not close.
    struct Silent(Receiver<()>);

    impl Read for Silent {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    struct Fake {
        browser: FullBrowser,
        written: Receiver<Vec<u8>>,
        _open: Sender<()>,
    }

    /// A browser with one tab, `one`, in the session `first`.
    fn fake() -> Fake {
        let (tap, written) = mpsc::channel();
        let (open, silent) = mpsc::channel();
        let connection = Connection::new(Box::new(Silent(silent)), Box::new(Tap(tap))).unwrap();
        let program = PathBuf::from("none");
        let options = Options::new(program, |text| Ok(text.to_string()));
        let mut browser = FullBrowser::with(
            options,
            connection,
            Process::gone(),
            PathBuf::new(),
            (100, 33),
        );
        browser.started = true;
        browser.tabs.push(Tab {
            target: "one".into(),
            session: Some("first".into()),
            ..Tab::default()
        });
        Fake {
            browser,
            written,
            _open: open,
        }
    }

    impl Fake {
        /// The commands written since the last time.
        fn said(&mut self) -> Vec<Value> {
            self.browser.connection.send(None, "Test.mark", json!({}));
            let mut said = Vec::new();
            loop {
                let bytes = self.written.recv_timeout(Duration::from_secs(10)).unwrap();
                let command: Value = serde_json::from_slice(&bytes[..bytes.len() - 1]).unwrap();
                if command["method"] == "Test.mark" {
                    return said;
                }
                said.push(command);
            }
        }

        fn event(&mut self, session: Option<&str>, method: &str, params: Value) {
            self.browser.message_in(Incoming::Event {
                session: session.map(str::to_string),
                method: method.into(),
                params,
            });
        }
    }

    /// Where among `said` the command is that goes to `session`.
    fn at(said: &[Value], method: &str, session: &str) -> usize {
        said.iter()
            .position(|c| c["method"] == method && c["sessionId"] == session)
            .unwrap_or_else(|| panic!("no {method} for {session} in {said:#?}"))
    }

    fn page(target: &str, opener: Option<&str>) -> Value {
        let mut info = json!({ "targetId": target, "type": "page", "url": "" });
        if let Some(opener) = opener {
            info["openerId"] = opener.into();
        }
        info
    }

    #[test]
    fn a_page_a_page_opens_is_listened_to_before_it_runs() {
        let mut fake = fake();
        fake.event(
            None,
            "Target.attachedToTarget",
            json!({ "sessionId": "second", "targetInfo": page("two", Some("one")) }),
        );
        let said = fake.said();
        assert!(
            at(&said, "Page.enable", "second")
                < at(&said, "Runtime.runIfWaitingForDebugger", "second")
        );
        assert_eq!(fake.browser.tabs.len(), 2);
        assert_eq!(fake.browser.active, 1);
    }

    /// The page of a link clicked with the middle button names no page that opened it.
    #[test]
    fn a_page_no_page_opened_is_a_tab_behind_the_one_shown() {
        let mut fake = fake();
        fake.event(
            None,
            "Target.attachedToTarget",
            json!({ "sessionId": "second", "targetInfo": page("two", None) }),
        );
        let said = fake.said();
        at(&said, "Page.enable", "second");
        at(&said, "Runtime.runIfWaitingForDebugger", "second");
        assert_eq!((fake.browser.tabs.len(), fake.browser.active), (2, 0));
        // Also when it comes while a tab of ours has no name yet.
        fake.browser.new_tab();
        let id = fake.said()[0]["id"].as_u64().unwrap();
        for (session, target) in [("third", "three"), ("fourth", "four")] {
            fake.event(
                None,
                "Target.attachedToTarget",
                json!({ "sessionId": session, "targetInfo": page(target, None) }),
            );
        }
        fake.browser.answer(id, Ok(json!({ "targetId": "four" })));
        let tabs: Vec<&str> = fake.browser.tabs.iter().map(|t| &t.target[..]).collect();
        assert_eq!(tabs, ["one", "two", "four", "three"]);
        assert_eq!(fake.browser.active, 2);
        at(&fake.said(), "Runtime.runIfWaitingForDebugger", "third");
    }

    #[test]
    fn a_new_tab_is_set_up_whichever_comes_first_its_name_or_its_page() {
        for name_first in [false, true] {
            let mut fake = fake();
            fake.browser.new_tab();
            let id = fake.said()[0]["id"].as_u64().unwrap();
            let name = |fake: &mut Fake| {
                fake.browser.answer(id, Ok(json!({ "targetId": "two" })));
            };
            let reach = |fake: &mut Fake| {
                fake.event(
                    None,
                    "Target.attachedToTarget",
                    json!({ "sessionId": "second", "targetInfo": page("two", None) }),
                );
            };
            if name_first {
                name(&mut fake);
                reach(&mut fake);
            } else {
                reach(&mut fake);
                name(&mut fake);
            }
            let said = fake.said();
            at(&said, "Runtime.runIfWaitingForDebugger", "second");
            at(&said, "Page.startScreencast", "second");
            assert_eq!(fake.browser.tabs[1].session.as_deref(), Some("second"));
        }
    }

    #[test]
    fn a_page_is_set_up_again_after_a_crash() {
        let mut fake = fake();
        fake.browser.tabs[0].too_large = true;
        fake.event(None, "Target.targetCrashed", json!({ "targetId": "one" }));
        assert!(!fake.browser.tabs[0].too_large);
        fake.said();
        fake.event(
            Some("first"),
            "Inspector.targetReloadedAfterCrash",
            json!({}),
        );
        let said = fake.said();
        at(&said, "Page.enable", "first");
        at(&said, "Emulation.setFocusEmulationEnabled", "first");
        at(&said, "Page.startScreencast", "first");
    }

    #[test]
    fn a_crashed_page_is_opened_again_at_its_whole_address() {
        let mut fake = fake();
        let address = format!("http://localhost/?q={}", "x".repeat(3 * TEXT));
        fake.browser.open(&address);
        assert_eq!(fake.browser.url().len(), TEXT);
        fake.said();
        fake.event(None, "Target.targetCrashed", json!({ "targetId": "one" }));
        let said = fake.said();
        assert_eq!(
            said[at(&said, "Page.navigate", "first")]["params"]["url"],
            address
        );
        // And by the user's asking, once it is left as it is.
        fake.event(None, "Target.targetCrashed", json!({ "targetId": "one" }));
        fake.said();
        fake.browser.reload();
        let said = fake.said();
        assert_eq!(
            said[at(&said, "Page.navigate", "first")]["params"]["url"],
            address
        );
    }

    #[test]
    fn the_lines_of_a_message_stay_apart() {
        let mut fake = fake();
        fake.event(
            Some("first"),
            "Page.javascriptDialogOpening",
            json!({ "type": "alert", "message": "first line\r\nsecond\tline" }),
        );
        assert_eq!(fake.browser.question(), Some("first line\nsecond line"));
        let mut grid = CellGrid::new(100, 33);
        fake.browser.draw(&mut grid);
        let shown = te_gfx::raster::to_text(&grid);
        let row = |words: &str| shown.lines().position(|l| l.contains(words)).unwrap();
        assert_eq!(row("second line"), row("first line") + 1, "{shown}");
        assert_eq!(clean("two\nlines"), "two lines");
    }

    #[test]
    fn the_picture_is_looked_at_once_for_each_word_not_on_every_draw() {
        let mut fake = fake();
        let piece = TextBox {
            x: 0.0,
            y: 0.0,
            width: 28.0,
            height: 14.0,
            text: "word".into(),
            color: Rgba::BLACK,
            kind: Kind::Text,
        };
        fake.browser.tabs[0].texts = Arc::new(vec![piece.clone()]);
        fake.browser.tabs[0].frame = Some(Arc::new(Framebuffer::filled(200, 120, Rgba::WHITE)));
        let mut grid = CellGrid::new(100, 33);
        let looks = || crate::sharp::LOOKS.with(std::cell::Cell::get);
        let before = looks();
        fake.browser.draw(&mut grid);
        fake.browser.draw(&mut grid);
        assert_eq!(looks() - before, 1);
        // New words are looked at.
        fake.browser.tabs[0].texts = Arc::new(vec![piece]);
        fake.browser.draw(&mut grid);
        assert_eq!(looks() - before, 2);
    }
}
