//! The browser: its tabs and their histories, what is loading, and what is on screen.

mod draw;
mod input;
mod secrets;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use te_gfx::Framebuffer;
use te_gfx::encode::{ColorDepth, Mode};
use te_ui::editor::Editor;
use url::Url;

use crate::address::{self, How};
use crate::dom::NodeId;
use crate::find::Found;
use crate::forms::State;
use crate::images::{Drawing, Images};
use crate::job::Job;
use crate::layout::{Layout, READER_WIDTH, Target, page_width};
use crate::limits::Limits;
use crate::net::{Classifier, Client, Kind, Lookup, Network, Origin, Post, Proxies, Request};
use crate::page::{self, Page, View};
use crate::pages;
use crate::paint::Colors;
use crate::store::{self, Store};
use secrets::Secrets;

/// Pages of a tab kept to go back and forward to without loading them again.
const KEPT: usize = 8;
/// Closed tabs that can be opened again.
const CLOSED: usize = 10;

/// What a browser is made with.
#[derive(Clone)]
pub struct Config {
    /// The colors the terminal can show.
    pub depth: ColorDepth,
    /// The colors pages are drawn with.
    pub colors: Colors,
    /// Whether `file:` addresses may be opened.
    pub files: bool,
    /// Whether pictures are loaded and shown.
    pub images: bool,
    /// The characters pictures are drawn with.
    pub mode: Mode,
    /// Whether the font of the terminal has sextants and octants, which [`Mode::Mosaic`] can use.
    pub sextants: bool,
    pub octants: bool,
    /// Where bookmarks, history and cookies are kept between runs; `None` keeps nothing.
    pub data_dir: Option<PathBuf>,
    /// The bounds on what a page may do.
    pub limits: Limits,
    /// Says which addresses are local; `None` goes by the usual ranges. For tests.
    pub classifier: Option<Classifier>,
    /// Says which addresses names have, in place of the system for those it answers. For tests.
    pub lookup: Option<Lookup>,
    /// The proxy requests go through: that of the environment unless said otherwise.
    pub proxies: Proxies,
    /// Shown inside another program: a status line but no tabs or address bar, and the keys it has no use
    /// for are left to the program.
    pub embedded: bool,
    /// What is given to [`Browser::open`] does not come from the user: it is held to the public
    /// internet, as what a web page asks for by itself, so that it cannot reach this computer or the
    /// local network. Links that the user then follows are not.
    pub public_only: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            depth: ColorDepth::TrueColor,
            colors: Colors::Page,
            files: true,
            images: true,
            mode: Mode::Half,
            sextants: false,
            octants: false,
            data_dir: None,
            limits: Limits::default(),
            classifier: None,
            lookup: None,
            proxies: Proxies::from_env(),
            embedded: false,
            public_only: false,
        }
    }
}

impl Config {
    /// For a browser inside another program: without bars, keeping nothing, and with no local files.
    pub fn embedded() -> Config {
        Config {
            embedded: true,
            files: false,
            ..Config::default()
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

/// A picture shown on the whole page area, for a caller that can draw it with real pixels.
#[derive(Debug, Clone)]
pub struct PictureView {
    pub image: Arc<Framebuffer>,
    /// The cells of the grid the browser leaves to it.
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
}

/// A place in the history of a tab.
#[derive(Clone)]
struct Entry {
    url: Url,
    /// The request that brought it: who asked, how, and what a form sent.
    request: Request,
    /// The page is what a form answered. The request may not show it: a redirect leaves no form to send.
    answer: bool,
    scroll: u32,
    /// What the user put in the forms.
    state: State,
    /// The document, while it is kept.
    page: Option<Arc<Page>>,
    /// The folded menus and details turned over, and how many times that changed.
    expanded: HashSet<NodeId>,
    menus: u32,
    reader: bool,
    title: String,
}

impl Entry {
    fn new(request: Request) -> Entry {
        Entry {
            url: request.url.clone(),
            request,
            answer: false,
            scroll: 0,
            state: State::new(),
            page: None,
            expanded: HashSet::new(),
            menus: 0,
            reader: false,
            title: String::new(),
        }
    }

    /// The request for this place of the history once more. It is the only way to ask for it again, so
    /// that it is never freer than the first time.
    fn again(&self, reload: bool) -> Request {
        Request {
            url: self.url.clone(),
            reload,
            ..self.request.clone()
        }
    }

    /// Whether this is the error page of an address that only a page asked for, and was refused.
    fn refused(&self) -> bool {
        self.request.held_to_public() && self.page.as_ref().is_some_and(|p| p.refused)
    }

    /// Without the document and what was done in it: the one loaded next may be another.
    fn forget_page(&mut self) {
        self.page = None;
        self.state.clear();
        self.expanded.clear();
    }
}

/// What a layout was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LayoutKey {
    width: u16,
    reader: bool,
    menus: u32,
}

fn layout_key(cols: u16, entry: &Entry) -> LayoutKey {
    let width = page_width(cols);
    LayoutKey {
        width: if entry.reader {
            width.min(READER_WIDTH)
        } else {
            width
        },
        reader: entry.reader,
        menus: entry.menus,
    }
}

/// The page on screen.
struct Shown {
    layout: Arc<Layout>,
    made_for: LayoutKey,
    /// A picture arrived that changes the layout.
    stale: bool,
    left: u32,
    focus: Option<u32>,
    /// The field being written in.
    editor: Option<(u32, Editor)>,
    found: Option<(String, Found)>,
}

/// Where a page being loaded goes in the history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// After the current entry, dropping what was ahead.
    New,
    /// Back or forward to an entry that is there.
    To(usize),
    /// In place of the current entry.
    Same,
}

struct Loading {
    job: Job<(Arc<Page>, Layout)>,
    step: Step,
    /// The entry it becomes, without its page yet.
    entry: Entry,
    /// Start at the place its address names rather than where the entry was.
    fresh: bool,
}

struct Tab {
    entries: Vec<Entry>,
    at: usize,
    shown: Option<Shown>,
    loading: Option<Loading>,
    relayout: Option<(LayoutKey, Job<Layout>)>,
}

impl Tab {
    fn new() -> Tab {
        Tab {
            entries: Vec::new(),
            at: 0,
            shown: None,
            loading: None,
            relayout: None,
        }
    }

    fn entry(&self) -> Option<&Entry> {
        self.entries.get(self.at)
    }

    fn page(&self) -> Option<&Arc<Page>> {
        self.entry()?.page.as_ref()
    }

    /// The title shown on its tab.
    fn name(&self) -> String {
        if let Some(entry) = self.entry() {
            if !entry.title.is_empty() {
                return entry.title.clone();
            }
            return entry.url.to_string();
        }
        match &self.loading {
            Some(loading) => loading.entry.url.to_string(),
            None => "New tab".into(),
        }
    }
}

/// A request a question to the user holds back.
struct Held {
    request: Request,
    step: Step,
    entry: Entry,
}

/// What takes the keys over the page.
enum Overlay {
    None,
    Address(Editor),
    Find {
        editor: Editor,
        /// The row the page was at when the search began.
        from: u32,
    },
    /// Numbers over the links and fields on screen: each with its row and column of the page.
    Numbers {
        typed: String,
        new_tab: bool,
        labels: Vec<(u32, u32, u32)>,
    },
    /// The options of a list.
    Choose {
        control: u32,
        at: usize,
        top: usize,
    },
    Confirm {
        question: &'static str,
        held: Box<Held>,
    },
    /// One picture of the page on the whole screen.
    Picture {
        at: usize,
    },
}

/// A browser. Give it events, call [`update`](Self::update) to take in what finished loading, and draw it.
pub struct Browser {
    client: Arc<Client>,
    images: Images,
    store: Store,
    depth: ColorDepth,
    colors: Colors,
    show_images: bool,
    drawing: Drawing,
    /// New pages open in reader mode.
    reader: bool,
    size: (u16, u16),
    tabs: Vec<Tab>,
    active: usize,
    closed: Vec<Entry>,
    /// The addresses of this run that carry a password, sent there by a form. They are not kept.
    secrets: Secrets,
    overlay: Overlay,
    clipboard: String,
    /// What the status line says until the next action.
    message: Option<String>,
    /// The target under the mouse.
    hover: Option<u32>,
    changed: bool,
    embedded: bool,
    /// See [`Config::public_only`].
    public_only: bool,
    /// Whether the keyboard is on the browser: an embedded one does not always have it.
    focused: bool,
}

impl Browser {
    /// A browser with one empty tab.
    pub fn new(config: Config) -> Self {
        let history = config.limits.history;
        let store = Store::open(config.data_dir, history);
        let network = Network {
            classifier: config.classifier,
            lookup: config.lookup,
            proxies: config.proxies,
        };
        let client = Arc::new(Client::new(config.limits, config.files, network));
        if let Some(path) = store.path(store::COOKIES) {
            client.read_cookies(&path);
        }
        Browser {
            images: Images::new(client.clone()),
            client,
            store,
            depth: config.depth,
            colors: config.colors,
            show_images: config.images,
            drawing: Drawing {
                mode: config.mode,
                depth: config.depth,
                sextants: config.sextants,
                octants: config.octants,
            },
            reader: false,
            size: (80, 24),
            tabs: vec![Tab::new()],
            active: 0,
            closed: Vec::new(),
            secrets: Secrets::default(),
            overlay: Overlay::None,
            clipboard: String::new(),
            message: None,
            hover: None,
            changed: true,
            embedded: config.embedded,
            public_only: config.public_only,
            focused: true,
        }
    }

    /// The size of the screen the browser is drawn on.
    pub fn set_size(&mut self, cols: u16, rows: u16) {
        if (cols, rows) != self.size {
            self.size = (cols, rows);
            self.changed = true;
        }
    }

    /// Opens pages from now on in reader mode, or not.
    pub fn set_reader(&mut self, reader: bool) {
        self.reader = reader;
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// The title of the page on screen.
    pub fn title(&self) -> &str {
        self.tab().page().map_or("", |p| &p.title)
    }

    /// The address of the page on screen.
    pub fn url(&self) -> &str {
        self.tab().entry().map_or("", |e| e.url.as_str())
    }

    /// The address of the page being loaded, or of the one on screen.
    pub(crate) fn heading_for(&self) -> String {
        match &self.tab().loading {
            Some(loading) => loading.entry.url.to_string(),
            None => self.url().to_string(),
        }
    }

    pub(crate) fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Why the page on screen is an error page, or why there is no page at all.
    pub fn error(&self) -> Option<&str> {
        match self.tab().page() {
            Some(page) => page.failed.as_deref(),
            None => self.message.as_deref().filter(|_| !self.busy()),
        }
    }

    /// Whether something is still being loaded or laid out.
    pub fn busy(&self) -> bool {
        self.tabs.iter().any(|t| t.loading.is_some())
            || self.tab().relayout.is_some()
            || self.images.busy()
    }

    /// Opens what the user wrote: an address, a host name, a file or words to search.
    pub fn open(&mut self, input: &str) {
        // What was asked about the page being left goes with it.
        self.overlay = Overlay::None;
        match address::from_input(input) {
            Some(url) => self.navigate_as(url, How::Typed, None, None, self.public_only),
            None => self.message = Some("that is not an address".into()),
        }
        self.changed = true;
    }

    /// Does what a link of an internal page asks, and gives the address without it.
    fn internal_action(&mut self, url: &mut Url) {
        if url.scheme() != "about" {
            return;
        }
        let query = url.query().unwrap_or("").to_string();
        match url.path() {
            "bookmarks" => {
                for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
                    if name == "remove" {
                        self.store.remove_bookmark(&value);
                    }
                }
            }
            "history" if query == "clear" => self.store.clear_history(),
            _ => {}
        }
        url.set_query(None);
    }

    /// Goes to a new page: `from` is the page that asks, `None` when the user does.
    fn navigate(&mut self, url: Url, how: How, from: Option<Origin>, post: Option<Arc<Post>>) {
        self.navigate_as(url, how, from, post, false);
    }

    /// The same, held to public addresses if `restricted` says so.
    fn navigate_as(
        &mut self,
        mut url: Url,
        how: How,
        from: Option<Origin>,
        post: Option<Arc<Post>>,
        restricted: bool,
    ) {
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
        // Only the pages of the browser itself can ask it to change what it keeps.
        self.internal_action(&mut url);
        let request = Request {
            url,
            how,
            kind: Kind::Page,
            from,
            reload: false,
            post,
            restricted,
            cross_site: false,
        };
        let mut entry = Entry::new(request.clone());
        entry.reader = self.reader;
        self.fetch(request, Step::New, entry, true);
    }

    /// The document of an internal page.
    fn internal(&self, url: &Url) -> Option<String> {
        (url.scheme() == "about")
            .then(|| pages::about(url.path(), &self.store, self.embedded))
            .flatten()
    }

    fn view_of(&self, entry: &Entry) -> View {
        View {
            sizes: self.images.sizes(),
            images: self.show_images,
            expanded: entry.expanded.clone(),
            reader: entry.reader,
        }
    }

    fn fetch(&mut self, request: Request, step: Step, entry: Entry, fresh: bool) {
        let client = self.client.clone();
        let cols = self.size.0;
        let internal = self.internal(&request.url);
        let view = self.view_of(&entry);
        let job = Job::start(move |cancel| {
            let page = page::load(&client, request, internal, cancel);
            let layout = page.render(&client, cols, &view, cancel);
            (Arc::new(page), layout)
        });
        self.load(job, step, entry, fresh);
    }

    fn load(
        &mut self,
        job: Option<Job<(Arc<Page>, Layout)>>,
        step: Step,
        entry: Entry,
        fresh: bool,
    ) {
        self.message = None;
        self.images.drop_queue();
        let tab = &mut self.tabs[self.active];
        tab.relayout = None;
        tab.loading = job.map(|job| Loading {
            job,
            step,
            entry,
            fresh,
        });
    }

    /// Takes in what the loading threads finished. Returns `true` if the screen changed.
    pub fn update(&mut self) -> bool {
        let mut arrived = false;
        for index in 0..self.tabs.len() {
            let tab = &mut self.tabs[index];
            if let Some(result) = tab.loading.as_ref().and_then(|l| l.job.poll())
                && let Some(loading) = tab.loading.take()
            {
                match result {
                    Some((page, layout)) => {
                        self.arrive(index, page, layout, loading);
                        arrived = true;
                    }
                    None => self.message = Some("the page could not be shown".into()),
                }
                self.changed = true;
            }
            self.relaid(index);
        }
        let known = self.images.poll();
        if !known.is_empty() {
            arrived = true;
            self.changed = true;
            let sizes = self.images.sizes();
            for tab in &mut self.tabs {
                if let Some(shown) = &mut tab.shown {
                    // Those whose size was a guess, and those that cannot be shown after all.
                    shown.stale |= shown.layout.pictures.iter().any(|slot| {
                        known.contains(&slot.url)
                            && (slot.unsized_until_loaded || sizes.get(&slot.url) == Some(&(0, 0)))
                    });
                }
            }
        }
        if arrived && let Some(path) = self.store.path(store::COOKIES) {
            self.client.write_cookies(&path);
        }
        self.clamp();
        self.start_relayout();
        self.want_pictures();
        std::mem::take(&mut self.changed)
    }

    fn arrive(&mut self, index: usize, page: Arc<Page>, layout: Layout, loading: Loading) {
        let Loading {
            step,
            mut entry,
            fresh,
            ..
        } = loading;
        let cols = self.size.0;
        // What a form answers is not kept between runs, nor is an address with a password in it,
        // wherever it leads and however often it is asked for again.
        entry.answer |= entry.request.post.is_some();
        let secret = self.secrets.holds(&entry.url) || self.secrets.holds(&page.url);
        if secret {
            self.secrets.address(&page.url);
        }
        entry.url = page.url.clone();
        entry.request = page.asked.clone();
        entry.title.clone_from(&page.title);
        entry.page = Some(page.clone());
        if fresh {
            let anchor = page.url.fragment().and_then(|f| layout.anchors.get(f));
            entry.scroll = anchor.copied().unwrap_or(0);
        }
        // What is kept between runs: pages of the web and files.
        if step == Step::New
            && page.failed.is_none()
            && !entry.answer
            && !secret
            && matches!(page.url.scheme(), "http" | "https" | "file")
        {
            self.store.visit(page.url.as_str(), &page.title);
        }
        if index == self.active {
            self.message = (page.truncated || layout.truncated)
                .then(|| "the page is too large and was cut".into());
            self.hover = None;
            // What was over the old page goes; an address being written stays.
            if !matches!(self.overlay, Overlay::Address(_) | Overlay::Confirm { .. }) {
                self.overlay = Overlay::None;
            }
        }
        // The width may have changed meanwhile: then it is laid out again.
        let mut made_for = layout_key(cols, &entry);
        if !entry.reader && page_width(cols) != layout.width {
            made_for.width = layout.width;
        }
        let limit = self.client.limits.tab_history.max(1);
        let tab = &mut self.tabs[index];
        match step {
            Step::New => {
                tab.entries.truncate(tab.at + 1);
                tab.entries.push(entry);
                if tab.entries.len() > limit {
                    tab.entries.remove(0);
                }
                tab.at = tab.entries.len() - 1;
            }
            Step::To(to) if to < tab.entries.len() => {
                tab.entries[to] = entry;
                tab.at = to;
            }
            Step::To(_) | Step::Same => {
                if tab.at < tab.entries.len() {
                    tab.entries[tab.at] = entry;
                } else {
                    tab.entries.push(entry);
                    tab.at = tab.entries.len() - 1;
                }
            }
        }
        let at = tab.at;
        for (i, other) in tab.entries.iter_mut().enumerate() {
            if i.abs_diff(at) >= KEPT {
                other.page = None;
            }
        }
        tab.relayout = None;
        tab.shown = Some(Shown {
            layout: Arc::new(layout),
            made_for,
            stale: false,
            left: 0,
            focus: None,
            editor: None,
            found: None,
        });
    }

    /// Takes in a layout made again for the page on screen.
    fn relaid(&mut self, index: usize) {
        let tab = &mut self.tabs[index];
        let Some(result) = tab.relayout.as_ref().and_then(|(_, job)| job.poll()) else {
            return;
        };
        let Some((made_for, _)) = tab.relayout.take() else {
            return;
        };
        let (Some(layout), Some(shown), Some(entry)) =
            (result, &mut tab.shown, tab.entries.get_mut(tab.at))
        else {
            return;
        };
        // What was at the top stays there.
        let top = shown
            .layout
            .places
            .iter()
            .filter(|&&(_, row)| row >= entry.scroll)
            .min_by_key(|&&(_, row)| row)
            .copied();
        if let Some((node, row)) = top
            && entry.scroll > 0
            && let Some(&(_, new)) = layout.places.iter().find(|p| p.0 == node)
        {
            entry.scroll = new.saturating_sub(row - entry.scroll);
        }
        // Targets are numbered anew: what was chosen is found again by its control, or by what it folds.
        let control = shown.editor.as_ref().map(|e| e.0);
        let fold = shown
            .focus
            .and_then(|f| folded(shown.layout.targets.get(f as usize)?));
        shown.focus = control.and_then(|c| field_target(&layout, c));
        if shown.focus.is_none() {
            shown.editor = None;
            shown.focus = fold.and_then(|node| {
                let at = layout
                    .targets
                    .iter()
                    .position(|t| folded(t) == Some(node))?;
                Some(at as u32)
            });
        }
        if let Some((words, found)) = &mut shown.found {
            let current = found.current;
            *found = Found::search(&layout, words, entry.scroll);
            found.current = current.min(found.len().saturating_sub(1));
        }
        shown.layout = Arc::new(layout);
        shown.made_for = made_for;
        shown.left = 0;
        if index == self.active {
            self.hover = None;
            if matches!(
                self.overlay,
                Overlay::Numbers { .. } | Overlay::Picture { .. }
            ) {
                self.overlay = Overlay::None;
            }
        }
        self.changed = true;
    }

    fn start_relayout(&mut self) {
        let cols = self.size.0;
        let tab = &self.tabs[self.active];
        let (Some(shown), Some(entry), Some(page)) = (&tab.shown, tab.entry(), tab.page()) else {
            return;
        };
        let wanted = layout_key(cols, entry);
        if tab.loading.is_some() {
            return;
        }
        if shown.made_for == wanted && !shown.stale {
            return;
        }
        if tab.relayout.as_ref().is_some_and(|r| r.0 == wanted) {
            return;
        }
        let (page, client) = (page.clone(), self.client.clone());
        let view = self.view_of(entry);
        let tab = &mut self.tabs[self.active];
        tab.relayout = Job::start(move |cancel| page.render(&client, cols, &view, cancel))
            .map(|job| (wanted, job));
        if let Some(shown) = &mut tab.shown {
            shown.stale = false;
        }
    }

    /// Asks for the pictures on and near the screen.
    fn want_pictures(&mut self) {
        if !self.show_images {
            return;
        }
        let rows = self.view_rows();
        let limit = self.client.limits.images_per_page;
        let tab = &self.tabs[self.active];
        let (Some(shown), Some(entry), Some(page)) = (&tab.shown, tab.entry(), tab.page()) else {
            return;
        };
        let near = entry.scroll.saturating_sub(rows)..entry.scroll.saturating_add(3 * rows);
        let from = Origin {
            url: page.url.clone(),
            space: page.space,
        };
        self.images.next_round();
        for slot in shown.layout.pictures.iter().take(limit) {
            if slot.y < near.end && slot.y + slot.rows > near.start {
                self.images.want(&slot.url, &from, false);
            }
        }
        self.images.start();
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

    /// The rows above the page and below it.
    fn chrome(&self) -> (u16, u16) {
        if self.embedded {
            return (0, u16::from(self.size.1 >= 3));
        }
        match self.size.1 {
            0..=2 => (0, 0),
            3..=5 => (1, 1),
            _ => (2, 1),
        }
    }

    /// Rows of the screen the page is shown in.
    fn view_rows(&self) -> u32 {
        let (top, bottom) = self.chrome();
        u32::from(self.size.1.saturating_sub(top + bottom))
    }

    fn last_scroll(&self) -> u32 {
        self.tab().shown.as_ref().map_or(0, |s| {
            (s.layout.lines.len() as u32).saturating_sub(self.view_rows())
        })
    }

    fn scroll(&self) -> u32 {
        self.tab().entry().map_or(0, |e| e.scroll)
    }

    fn clamp(&mut self) {
        let last = self.last_scroll();
        let width = u32::from(self.size.0);
        let tab = &mut self.tabs[self.active];
        if let (Some(shown), Some(entry)) = (&mut tab.shown, tab.entries.get_mut(tab.at)) {
            entry.scroll = entry.scroll.min(last);
            shown.left = shown
                .left
                .min(shown.layout.content_width.saturating_sub(width));
        }
    }

    /// Shows the page from row `row`.
    pub fn scroll_to(&mut self, row: u32) {
        let tab = &mut self.tabs[self.active];
        if let Some(entry) = tab.entries.get_mut(tab.at) {
            entry.scroll = row;
            self.changed = true;
        }
        self.clamp();
    }

    fn scroll_by(&mut self, rows: i64, columns: i64) {
        let add = |at: u32, by: i64| (i64::from(at) + by).clamp(0, i64::from(u32::MAX)) as u32;
        let tab = &mut self.tabs[self.active];
        if let (Some(shown), Some(entry)) = (&mut tab.shown, tab.entries.get_mut(tab.at)) {
            entry.scroll = add(entry.scroll, rows);
            shown.left = add(shown.left, columns);
        }
        self.clamp();
    }

    /// Scrolls so that row `row` and column `x` of the page show.
    fn reveal(&mut self, row: u32, x: u32) {
        let rows = self.view_rows();
        let width = u32::from(self.size.0);
        let top = self.scroll();
        if row < top || row >= top + rows {
            self.scroll_to(row.saturating_sub(rows / 3));
        }
        if let Some(shown) = &mut self.tabs[self.active].shown {
            if x < shown.left {
                shown.left = x;
            } else if x >= shown.left + width {
                shown.left = x.saturating_sub(width / 2);
            }
        }
        self.clamp();
    }

    /// Goes one place back or forward in the history of the tab.
    fn travel(&mut self, forward: bool) {
        let tab = &self.tabs[self.active];
        let to = if forward {
            Some(tab.at + 1).filter(|&to| to < tab.entries.len())
        } else {
            tab.at.checked_sub(1)
        };
        let Some(to) = to else {
            let way = if forward { "forward" } else { "back" };
            self.message = Some(format!("there is no page to go {way} to"));
            return;
        };
        let entry = tab.entries[to].clone();
        let Some(page) = entry.page.clone() else {
            self.send_again(entry.again(false), Step::To(to), entry);
            return;
        };
        // Laid out again from the copy kept.
        let (client, cols) = (self.client.clone(), self.size.0);
        let view = self.view_of(&entry);
        let job = Job::start(move |cancel| {
            let layout = page.render(&client, cols, &view, cancel);
            (page, layout)
        });
        self.load(job, Step::To(to), entry, false);
    }

    /// Goes back to the previous page.
    pub fn back(&mut self) {
        self.travel(false);
    }

    /// Goes forward again.
    pub fn forward(&mut self) {
        self.travel(true);
    }

    /// Fetches a page of the history, asking first if that would send a form again.
    fn send_again(&mut self, request: Request, step: Step, entry: Entry) {
        if request.post.is_some() {
            self.overlay = Overlay::Confirm {
                question: "Send the form again? (y/n)",
                held: Box::new(Held {
                    request,
                    step,
                    entry,
                }),
            };
        } else {
            self.fetch(request, step, entry, false);
        }
    }

    /// Loads the page on screen again.
    pub fn reload(&mut self) {
        let Some(mut entry) = self.tab().entry().cloned() else {
            return;
        };
        self.images.forget_failed();
        entry.forget_page();
        self.send_again(entry.again(true), Step::Same, entry);
    }

    /// Opens a tab and goes to `url` in it. In the background the current tab stays.
    fn open_tab(&mut self, url: Url, how: How, from: Option<Origin>, background: bool) {
        let back = self.active;
        if !self.add_tab() {
            return;
        }
        self.navigate(url, how, from, None);
        if background {
            self.active = back;
        }
    }

    /// Adds an empty tab after the current one and goes to it. `false` if there is no room.
    fn add_tab(&mut self) -> bool {
        if self.tabs.len() >= self.client.limits.tabs {
            self.message = Some("there are too many tabs".into());
            return false;
        }
        self.tabs.insert(self.active + 1, Tab::new());
        self.active += 1;
        self.overlay = Overlay::None;
        true
    }

    /// Makes another tab the current one.
    fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            self.overlay = Overlay::None;
            self.message = None;
            self.hover = None;
            self.images.drop_queue();
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        if let Some(entry) = tab.entry()
            && entry.url.scheme() != "about"
        {
            let mut entry = entry.clone();
            entry.forget_page();
            self.closed.push(entry);
            if self.closed.len() > CLOSED {
                self.closed.remove(0);
            }
        }
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.overlay = Overlay::None;
        self.message = None;
        self.hover = None;
        self.images.drop_queue();
        if self.tabs.is_empty() {
            self.tabs.push(Tab::new());
            self.open("about:home");
        }
    }

    fn reopen_tab(&mut self) {
        if self.closed.is_empty() {
            self.message = Some("no tab was closed".into());
        } else if self.add_tab()
            && let Some(entry) = self.closed.pop()
        {
            self.send_again(entry.again(false), Step::New, entry);
        }
    }

    /// The answer to a question was no.
    fn not_sent(&mut self, held: Held) {
        let tab = self.tab();
        // A closed tab that was to be opened again stays closed.
        if tab.entries.is_empty() && tab.loading.is_none() {
            let index = self.active;
            self.closed.push(held.entry);
            self.close_tab(index);
            // Back to the one it was opened from.
            self.active = index.saturating_sub(1);
        }
        self.message = Some("not sent".into());
    }

    /// The picture to show with real pixels, when one has the whole screen.
    pub fn picture(&mut self) -> Option<PictureView> {
        let Overlay::Picture { at } = self.overlay else {
            return None;
        };
        let slot = self.tab().shown.as_ref()?.layout.pictures.get(at)?;
        let url = slot.url.clone();
        let image = self.images.get(&url)?;
        let (top, _) = self.chrome();
        let rows = self.view_rows() as u16;
        (rows > 0 && self.size.0 > 0).then_some(PictureView {
            image,
            col: 0,
            row: top,
            cols: self.size.0,
            rows,
        })
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(path) = self.store.path(store::COOKIES) {
            self.client.write_cookies(&path);
        }
    }
}

/// The element a target folds or unfolds.
fn folded(target: &Target) -> Option<NodeId> {
    match target {
        &Target::Expand(node) | &Target::Collapse(node) => Some(node),
        _ => None,
    }
}

/// The first row of a control among the targets of a layout.
fn field_target(layout: &Layout, control: u32) -> Option<u32> {
    let at = layout
        .targets
        .iter()
        .position(|t| matches!(t, &Target::Field { control: c, line: 0 } if c == control))?;
    Some(at as u32)
}
