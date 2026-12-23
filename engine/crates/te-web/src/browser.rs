//! The browser: what is on screen, what is loading, and what keys and the mouse do.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use te_core::cell::{Attrs, CellGrid, Color, Style};
use te_core::input::{Event, Key, KeyEvent, KeyKind, MouseButton, MouseEvent, MouseKind};
use te_gfx::encode::ColorDepth;
use te_ui::Rect;
use te_ui::text::truncate;
use url::Url;

use crate::address::{self, How};
use crate::layout::{Layout, Target, page_width};
use crate::limits::Limits;
use crate::net::{Classifier, Client, Kind, Origin, Request};
use crate::page::{self, Page};
use crate::paint::{self, Colors, Paint};

/// Stack of the threads that load and lay out, which recurse as deep as the document.
const STACK: usize = 8 << 20;
/// Pages kept to go back to without loading them again.
const KEPT: usize = 8;
/// Entries of the history.
const HISTORY: usize = 5000;

/// What a browser is made with.
#[derive(Clone)]
pub struct Config {
    /// The colors the terminal can show.
    pub depth: ColorDepth,
    /// The colors pages are drawn with.
    pub colors: Colors,
    /// Whether `file:` addresses may be opened.
    pub files: bool,
    /// The bounds on what a page may do.
    pub limits: Limits,
    /// Says which addresses are local; `None` goes by the usual ranges. For tests.
    pub classifier: Option<Classifier>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            depth: ColorDepth::TrueColor,
            colors: Colors::Page,
            files: true,
            limits: Limits::default(),
            classifier: None,
        }
    }
}

/// What became of an event given to the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The browser acted on it.
    Used,
    /// It was not for the browser.
    Ignored,
    /// The user asked to leave.
    Quit,
}

/// Work on another thread. Dropping it asks the thread to stop.
struct Job<T> {
    result: Receiver<Option<T>>,
    cancel: Arc<AtomicBool>,
}

impl<T: Send + 'static> Job<T> {
    fn start(work: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> Option<Self> {
        let (send, result) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let spawned = std::thread::Builder::new()
            .name("te-web".into())
            .stack_size(STACK)
            .spawn(move || {
                // A panic here must not restore the terminal in the middle of the browser.
                let _ = send.send(te_core::panic::contain(|| work(&flag)));
            });
        match spawned {
            Ok(_) => Some(Job { result, cancel }),
            Err(error) => {
                tracing::error!(%error, "no thread to load with");
                None
            }
        }
    }

    /// `None` while it runs; then what it made, or `None` inside if it failed.
    fn poll(&self) -> Option<Option<T>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(None),
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Loading {
    job: Job<(Arc<Page>, Layout)>,
    url: Url,
    /// Whether the page being left goes into the history.
    remember: bool,
    /// Where to be in the new page.
    scroll: Option<u32>,
}

/// The page on screen.
struct Shown {
    page: Arc<Page>,
    layout: Arc<Layout>,
    /// The width of the screen it was laid out for.
    cols: u16,
    scroll: u32,
    left: u32,
    focus: Option<u32>,
}

/// A page to go back to.
struct Visit {
    url: Url,
    scroll: u32,
    page: Option<Arc<Page>>,
}

/// A browser. Give it events, call [`update`](Self::update) to take in what finished loading, and draw it.
pub struct Browser {
    client: Arc<Client>,
    depth: ColorDepth,
    colors: Colors,
    size: (u16, u16),
    shown: Option<Shown>,
    history: Vec<Visit>,
    loading: Option<Loading>,
    relayout: Option<(u16, Job<Layout>)>,
    /// What the status line says until the next action.
    message: Option<String>,
    /// The target under the mouse.
    hover: Option<u32>,
    changed: bool,
}

impl Browser {
    /// An empty browser.
    pub fn new(config: Config) -> Self {
        Browser {
            client: Arc::new(Client::new(config.limits, config.files, config.classifier)),
            depth: config.depth,
            colors: config.colors,
            size: (80, 24),
            shown: None,
            history: Vec::new(),
            loading: None,
            relayout: None,
            message: None,
            hover: None,
            changed: true,
        }
    }

    /// The size of the screen the browser is drawn on.
    pub fn set_size(&mut self, cols: u16, rows: u16) {
        if (cols, rows) != self.size {
            self.size = (cols, rows);
            self.changed = true;
        }
    }

    /// The title of the page on screen.
    pub fn title(&self) -> &str {
        self.shown.as_ref().map_or("", |s| &s.page.title)
    }

    /// The address of the page on screen.
    pub fn url(&self) -> &str {
        self.shown.as_ref().map_or("", |s| s.page.url.as_str())
    }

    /// Why the page on screen is an error page.
    pub fn error(&self) -> Option<&str> {
        self.shown.as_ref()?.page.failed.as_deref()
    }

    /// Whether something is still being loaded or laid out.
    pub fn busy(&self) -> bool {
        self.loading.is_some() || self.relayout.is_some()
    }

    /// Opens what the user wrote: an address, a host name, a file or words to search.
    pub fn open(&mut self, input: &str) {
        match address::from_input(input) {
            Some(url) => self.visit(url, How::Typed, None, true),
            None => self.message = Some("that is not an address".into()),
        }
        self.changed = true;
    }

    /// Starts loading a page.
    fn visit(&mut self, url: Url, how: How, from: Option<Origin>, remember: bool) {
        if let Err(why) = address::allowed(
            from.as_ref().map(|f| &f.url),
            &url,
            how,
            self.client.files,
            self.client.limits.url_length,
        ) {
            self.message = Some(format!("{why}: {url}"));
            return;
        }
        self.start(
            Request {
                url,
                how,
                kind: Kind::Page,
                from,
                reload: false,
            },
            remember,
            None,
        );
    }

    fn start(&mut self, request: Request, remember: bool, scroll: Option<u32>) {
        let client = self.client.clone();
        let cols = self.size.0;
        let url = request.url.clone();
        let job = Job::start(move |cancel| {
            let page = page::load(&client, request, cancel);
            let layout = page.render(&client, cols, cancel);
            (Arc::new(page), layout)
        });
        self.load(job, url, remember, scroll);
    }

    fn load(
        &mut self,
        job: Option<Job<(Arc<Page>, Layout)>>,
        url: Url,
        remember: bool,
        scroll: Option<u32>,
    ) {
        self.relayout = None;
        self.message = None;
        self.loading = job.map(|job| Loading {
            job,
            url,
            remember,
            scroll,
        });
    }

    /// Takes in what the loading threads finished. Returns `true` if the screen changed.
    pub fn update(&mut self) -> bool {
        if let Some(result) = self.loading.as_ref().and_then(|l| l.job.poll())
            && let Some(loading) = self.loading.take()
        {
            match result {
                Some((page, layout)) => self.arrive(page, layout, &loading),
                None => self.message = Some("the page could not be shown".into()),
            }
            self.changed = true;
        }
        if let Some(result) = self.relayout.as_ref().and_then(|(_, job)| job.poll())
            && let Some((cols, _)) = self.relayout.take()
            && let (Some(layout), Some(shown)) = (result, &mut self.shown)
        {
            // What was at the top stays there.
            let top = shown
                .layout
                .places
                .iter()
                .filter(|&&(_, row)| row >= shown.scroll)
                .min_by_key(|&&(_, row)| row)
                .copied();
            if let Some((node, row)) = top
                && shown.scroll > 0
                && let Some(&(_, new)) = layout.places.iter().find(|p| p.0 == node)
            {
                shown.scroll = new.saturating_sub(row - shown.scroll);
            }
            shown.layout = Arc::new(layout);
            shown.cols = cols;
            shown.left = 0;
            self.hover = None;
            self.changed = true;
        }
        if self.shown.is_some() {
            self.clamp();
        }
        self.start_relayout();
        std::mem::take(&mut self.changed)
    }

    fn arrive(&mut self, page: Arc<Page>, layout: Layout, loading: &Loading) {
        if let Some(old) = self.shown.take()
            && loading.remember
        {
            self.history.push(Visit {
                url: old.page.url.clone(),
                scroll: old.scroll,
                page: Some(old.page),
            });
            if self.history.len() > HISTORY {
                self.history.remove(0);
            }
            let dropped = self.history.len().saturating_sub(KEPT);
            for visit in &mut self.history[..dropped] {
                visit.page = None;
            }
        }
        let anchor = page
            .url
            .fragment()
            .and_then(|f| layout.anchors.get(f).copied());
        let cols = self.size.0;
        self.hover = None;
        self.message = if page.truncated || layout.truncated {
            Some("the page is too large and was cut".into())
        } else {
            None
        };
        self.shown = Some(Shown {
            page,
            // The width may have changed meanwhile: then it is laid out again.
            cols: if page_width(cols) == layout.width {
                cols
            } else {
                0
            },
            scroll: loading.scroll.or(anchor).unwrap_or(0),
            layout: Arc::new(layout),
            left: 0,
            focus: None,
        });
    }

    fn start_relayout(&mut self) {
        let cols = self.size.0;
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.cols == cols || self.relayout.as_ref().is_some_and(|r| r.0 == cols) {
            return;
        }
        // The same page width gives the same layout.
        if page_width(cols) == shown.layout.width {
            shown.cols = cols;
            self.relayout = None;
            return;
        }
        let (page, client) = (shown.page.clone(), self.client.clone());
        self.relayout =
            Job::start(move |cancel| page.render(&client, cols, cancel)).map(|job| (cols, job));
    }

    /// Waits until nothing is loading, at most `timeout`. Returns `false` if something still is.
    pub fn wait_idle(&mut self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        loop {
            self.update();
            if !self.busy() {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Rows of the screen the page is shown in.
    fn view_rows(&self) -> u32 {
        let rows = u32::from(self.size.1);
        if rows >= 3 { rows - 2 } else { rows }
    }

    fn last_scroll(&self) -> u32 {
        self.shown.as_ref().map_or(0, |s| {
            (s.layout.lines.len() as u32).saturating_sub(self.view_rows())
        })
    }

    fn clamp(&mut self) {
        let last = self.last_scroll();
        let width = u32::from(self.size.0);
        if let Some(shown) = &mut self.shown {
            shown.scroll = shown.scroll.min(last);
            shown.left = shown
                .left
                .min(shown.layout.content_width.saturating_sub(width));
        }
    }

    /// Shows the page from row `row`.
    pub fn scroll_to(&mut self, row: u32) {
        if let Some(shown) = &mut self.shown {
            shown.scroll = row;
            self.changed = true;
        }
        self.clamp();
    }

    fn scroll_by(&mut self, rows: i64, columns: i64) {
        if let Some(shown) = &mut self.shown {
            let add = |at: u32, by: i64| (i64::from(at) + by).clamp(0, i64::from(u32::MAX)) as u32;
            shown.scroll = add(shown.scroll, rows);
            shown.left = add(shown.left, columns);
        }
        self.clamp();
    }

    /// Goes back to the previous page.
    pub fn back(&mut self) {
        let Some(visit) = self.history.pop() else {
            self.message = Some("there is no page to go back to".into());
            return;
        };
        match visit.page {
            // Laid out again from the copy kept.
            Some(page) => {
                let (client, cols) = (self.client.clone(), self.size.0);
                let job = Job::start(move |cancel| {
                    let layout = page.render(&client, cols, cancel);
                    (page, layout)
                });
                self.load(job, visit.url, false, Some(visit.scroll));
            }
            None => self.start(
                Request {
                    url: visit.url,
                    how: How::Typed,
                    kind: Kind::Page,
                    from: None,
                    reload: false,
                },
                false,
                Some(visit.scroll),
            ),
        }
    }

    /// Loads the page on screen again.
    pub fn reload(&mut self) {
        let Some(shown) = &self.shown else {
            return;
        };
        let request = Request {
            url: shown.page.url.clone(),
            how: How::Typed,
            kind: Kind::Page,
            from: None,
            reload: true,
        };
        let scroll = shown.scroll;
        self.start(request, false, Some(scroll));
    }

    /// Acts on the target chosen: a link is followed.
    fn activate(&mut self, target: u32) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let url = match shown.layout.targets.get(target as usize) {
            Some(Target::Link(url)) => url.clone(),
            Some(Target::Control) => {
                self.message = Some("forms cannot be used yet".into());
                return;
            }
            None => return,
        };
        let from = Origin {
            url: shown.page.url.clone(),
            space: shown.page.space,
        };
        // A link to another place of this page only scrolls.
        let without = |u: &Url| {
            let mut u = u.clone();
            u.set_fragment(None);
            u
        };
        if let Some(fragment) = url.fragment()
            && without(&url) == without(&shown.page.url)
        {
            let row = shown.layout.anchors.get(fragment).copied();
            let row = row.or_else(|| (fragment.is_empty() || fragment == "top").then_some(0));
            if let Some(row) = row {
                self.history.push(Visit {
                    url: shown.page.url.clone(),
                    scroll: shown.scroll,
                    page: Some(shown.page.clone()),
                });
                shown.scroll = row;
                self.clamp();
            }
            return;
        }
        if url.scheme() == "mailto" {
            self.message = Some(format!("mail address: {}", url.path()));
            return;
        }
        self.visit(url, How::Link, Some(from), true);
    }

    /// Moves the keyboard to the next or previous link, scrolling to it.
    fn cycle(&mut self, forward: bool) {
        let rows = self.view_rows();
        let Some(shown) = &mut self.shown else {
            return;
        };
        let layout = &shown.layout;
        // The links that show, with their first row.
        let mut links: Vec<(u32, u32)> = Vec::new();
        for (row, line) in layout.lines.iter().enumerate() {
            for span in &line.spans {
                if let Some(t) = span.target
                    && matches!(layout.targets.get(t as usize), Some(Target::Link(_)))
                {
                    links.push((t, row as u32));
                }
            }
        }
        links.sort_unstable();
        links.dedup_by_key(|l| l.0);
        if links.is_empty() {
            return;
        }
        let visible = |row: u32| row >= shown.scroll && row < shown.scroll + rows;
        let at = shown
            .focus
            .and_then(|f| links.iter().position(|l| l.0 == f))
            .filter(|&i| visible(links[i].1));
        let next = match at {
            Some(i) if forward => (i + 1) % links.len(),
            Some(i) => (i + links.len() - 1) % links.len(),
            // Start from what is on screen.
            None if forward => links.iter().position(|l| l.1 >= shown.scroll).unwrap_or(0),
            None => links
                .iter()
                .rposition(|l| l.1 < shown.scroll + rows)
                .unwrap_or(links.len() - 1),
        };
        let (target, row) = links[next];
        shown.focus = Some(target);
        if !visible(row) {
            shown.scroll = row.saturating_sub(rows / 3);
        }
        self.clamp();
    }

    /// Acts on an input event.
    pub fn handle(&mut self, event: &Event) -> Outcome {
        let outcome = match event {
            Event::Key(key) if key.kind != KeyKind::Release => self.key(key),
            Event::Mouse(mouse) => self.mouse(mouse),
            Event::Resize { cols, rows } => {
                self.set_size(*cols, *rows);
                Outcome::Used
            }
            _ => Outcome::Ignored,
        };
        if outcome == Outcome::Used {
            self.changed = true;
        }
        outcome
    }

    fn key(&mut self, key: &KeyEvent) -> Outcome {
        if key.ctrl {
            return Outcome::Ignored;
        }
        if key.alt {
            if key.key == Key::Left {
                self.back();
                return Outcome::Used;
            }
            return Outcome::Ignored;
        }
        let page = i64::from(self.view_rows().saturating_sub(1).max(1));
        let typed = key.text.unwrap_or(match key.key {
            Key::Char(c) => c,
            _ => '\0',
        });
        match key.key {
            Key::Up => self.scroll_by(-1, 0),
            Key::Down => self.scroll_by(1, 0),
            Key::Left => self.scroll_by(0, -8),
            Key::Right => self.scroll_by(0, 8),
            Key::PageUp => self.scroll_by(-page, 0),
            Key::PageDown => self.scroll_by(page, 0),
            Key::Home => self.scroll_to(0),
            Key::End => self.scroll_to(u32::MAX),
            Key::Tab => self.cycle(!key.shift),
            Key::Enter => {
                if let Some(focus) = self.shown.as_ref().and_then(|s| s.focus) {
                    self.activate(focus);
                }
            }
            Key::Backspace => self.back(),
            Key::F(5) => self.reload(),
            Key::Esc => {
                if self.loading.take().is_some() {
                    self.message = Some("stopped".into());
                } else if let Some(shown) = &mut self.shown {
                    shown.focus = None;
                    self.message = None;
                }
            }
            _ => match typed {
                'q' | 'Q' => return Outcome::Quit,
                'k' => self.scroll_by(-1, 0),
                'j' => self.scroll_by(1, 0),
                ' ' => self.scroll_by(page, 0),
                'g' => self.scroll_to(0),
                'G' => self.scroll_to(u32::MAX),
                'H' => self.back(),
                'r' => self.reload(),
                'c' => {
                    self.colors = match self.colors {
                        Colors::Page => Colors::Terminal,
                        Colors::Terminal => Colors::Page,
                    };
                }
                _ => return Outcome::Ignored,
            },
        }
        Outcome::Used
    }

    /// The target drawn at a cell of the screen.
    fn target_at(&self, col: u16, row: u16) -> Option<u32> {
        let shown = self.shown.as_ref()?;
        let first = u16::from(self.size.1 >= 3);
        let row = u32::from(row.checked_sub(first)?);
        if row >= self.view_rows() {
            return None;
        }
        let margin = u32::from(self.size.0).saturating_sub(shown.layout.content_width) / 2;
        let x = (u32::from(col) + shown.left).checked_sub(margin)?;
        let line = shown.layout.lines.get((shown.scroll + row) as usize)?;
        line.spans
            .iter()
            .find(|s| x >= s.x && x < s.x + s.width)?
            .target
    }

    fn mouse(&mut self, mouse: &MouseEvent) -> Outcome {
        match mouse.kind {
            MouseKind::WheelUp => self.scroll_by(-3, 0),
            MouseKind::WheelDown => self.scroll_by(3, 0),
            MouseKind::WheelLeft => self.scroll_by(0, -8),
            MouseKind::WheelRight => self.scroll_by(0, 8),
            MouseKind::Down(MouseButton::Left) => {
                if let Some(target) = self.target_at(mouse.col, mouse.row) {
                    if let Some(shown) = &mut self.shown {
                        shown.focus = Some(target);
                    }
                    self.activate(target);
                }
            }
            MouseKind::Moved => {
                let hover = self.target_at(mouse.col, mouse.row);
                if hover == self.hover {
                    return Outcome::Ignored;
                }
                self.hover = hover;
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Used
    }

    fn status(&self) -> String {
        if let Some(loading) = &self.loading {
            return format!("Loading {}…", loading.url);
        }
        if let Some(message) = &self.message {
            return message.clone();
        }
        let Some(shown) = &self.shown else {
            return String::new();
        };
        let link = self.hover.or(shown.focus);
        if let Some(Target::Link(url)) = link.and_then(|t| shown.layout.targets.get(t as usize)) {
            return url.to_string();
        }
        let last = self.last_scroll();
        let place = match (shown.scroll * 100).checked_div(last) {
            None => "All".to_string(),
            Some(0) if shown.scroll == 0 => "Top".to_string(),
            Some(100) => "Bottom".to_string(),
            Some(percent) => format!("{percent}%"),
        };
        format!("{place} · Tab links · Backspace back · q quit")
    }

    /// Draws the whole browser on the grid.
    pub fn draw(&mut self, grid: &mut CellGrid) {
        self.set_size(grid.cols(), grid.rows());
        self.update();
        let (cols, rows) = (grid.cols(), grid.rows());
        let chrome = rows >= 3;
        let area = Rect {
            x: 0,
            y: i32::from(chrome),
            w: i32::from(cols),
            h: self.view_rows() as i32,
        };
        match &self.shown {
            Some(shown) => paint::paint(
                &shown.layout,
                grid,
                area,
                shown.left,
                shown.scroll,
                Paint {
                    colors: self.colors,
                    depth: self.depth,
                    focus: shown.focus,
                },
            ),
            None => grid.clear(),
        }
        if !chrome {
            return;
        }
        let bar = Style {
            fg: Color::Indexed(15),
            bg: Color::Indexed(8),
            attrs: Attrs::NONE,
        };
        let top = match &self.shown {
            Some(shown) if !shown.page.title.is_empty() => {
                format!(" {} — {}", shown.page.title, shown.page.url)
            }
            Some(shown) => format!(" {}", shown.page.url),
            None => String::new(),
        };
        for (row, text) in [(0, top), (rows - 1, format!(" {}", self.status()))] {
            let blank = " ".repeat(usize::from(cols));
            grid.put_text(0, row, &blank, bar);
            grid.put_text(0, row, &truncate(&text, usize::from(cols)), bar);
        }
    }
}
