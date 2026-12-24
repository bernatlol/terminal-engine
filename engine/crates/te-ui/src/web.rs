//! Web views: the widget keeps the place and the focus, and something else browses inside it.
//!
//! This crate has no network code. A browser is anything that implements [`WebSurface`]; the light one
//! of the engine is in `te-web`, whose `widget` function makes a web view that works.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use te_core::cell::CellGrid;
use te_core::input::Event;

/// What browses inside a [`Widget::web_view_with`](crate::Widget::web_view_with).
pub trait WebSurface: fmt::Debug + Send {
    /// The address of the page on screen, or of the one being loaded.
    fn url(&self) -> String;

    /// Goes to what a user could write in an address bar.
    fn open(&mut self, address: &str);

    /// Takes a key press or a mouse event, with the mouse measured from the top left corner of the view
    /// (a position outside it is `u16::MAX`). Returns `false` for what it has no use for, such as an
    /// arrow at the end of the page or Tab past the last link, so that the interface can have it.
    fn handle(&mut self, event: &Event) -> bool;

    /// Takes in what finished loading and draws on `grid`, which has the size of the view. `focused` says
    /// whether the view has the keyboard.
    fn draw(&mut self, grid: &mut CellGrid, focused: bool);

    /// Whether a page or something it needs is still on its way.
    fn busy(&self) -> bool;
}

/// The contents of a web view widget. Copies of it show the same surface.
#[derive(Debug, Clone)]
pub(crate) struct Web {
    /// The address last read from the surface, or the one given to a view without one.
    pub url: String,
    /// The address the program last asked for, while the user has not gone elsewhere. A program that
    /// writes it again and again must not load it again and again, also when the page is at another
    /// address after redirects or could not be opened.
    asked: Option<String>,
    surface: Option<Arc<Mutex<dyn WebSurface>>>,
}

impl Web {
    pub fn new(url: String) -> Web {
        Web {
            url,
            asked: None,
            surface: None,
        }
    }

    pub fn with(url: String, mut surface: Box<dyn WebSurface>) -> Web {
        surface.open(&url);
        let shown = surface.url();
        Web {
            url: shown,
            asked: Some(url),
            surface: Some(Arc::new(Mutex::new(Shared(surface)))),
        }
    }

    pub fn surface(&self) -> Option<MutexGuard<'_, dyn WebSurface + 'static>> {
        self.surface
            .as_ref()
            .map(|s| s.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn has_surface(&self) -> bool {
        self.surface.is_some()
    }

    /// Goes where the program says.
    pub fn open(&mut self, address: &str) {
        if address == self.url || self.asked.as_deref() == Some(address) {
            return;
        }
        let Some(surface) = &self.surface else {
            self.url = address.to_string();
            return;
        };
        let mut surface = surface.lock().unwrap_or_else(PoisonError::into_inner);
        surface.open(address);
        self.url = surface.url();
        self.asked = Some(address.to_string());
    }

    /// Reads the address again. `by_user`: what may have changed it is something the user did. Returns
    /// `true` if it is another one.
    pub fn follow(&mut self, by_user: bool) -> bool {
        let Some(url) = self.surface().map(|s| s.url()) else {
            return false;
        };
        if url == self.url {
            return false;
        }
        self.url = url;
        if by_user {
            self.asked = None;
        }
        true
    }
}

/// A boxed surface, to share it: a `Mutex` cannot be made directly from a box of a trait.
#[derive(Debug)]
struct Shared(Box<dyn WebSurface>);

impl WebSurface for Shared {
    fn url(&self) -> String {
        self.0.url()
    }

    fn open(&mut self, address: &str) {
        self.0.open(address);
    }

    fn handle(&mut self, event: &Event) -> bool {
        self.0.handle(event)
    }

    fn draw(&mut self, grid: &mut CellGrid, focused: bool) {
        self.0.draw(grid, focused);
    }

    fn busy(&self) -> bool {
        self.0.busy()
    }
}
