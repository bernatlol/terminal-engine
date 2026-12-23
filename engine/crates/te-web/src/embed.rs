//! The browser as what browses inside a web view of `te-ui`.
//!
//! ```
//! use te_core::cell::CellGrid;
//! use te_ui::Ui;
//!
//! let mut ui = Ui::new();
//! let page = ui.add(ui.root(), te_web::widget("about:help").grow(1.0));
//! let mut screen = CellGrid::new(60, 20);
//! while {
//!     ui.draw(&mut screen);
//!     ui.is_loading(page)
//! } {
//!     std::thread::sleep(std::time::Duration::from_millis(5));
//! }
//! assert_eq!(ui.text(page), Some("about:help"));
//! ```

use std::fmt;

use te_core::cell::CellGrid;
use te_core::input::Event;
use te_ui::{WebSurface, Widget};

use crate::browser::{Browser, Config, Outcome};

/// A web view that browses: a browser without bars of its own, at `address`. It keeps nothing and cannot
/// open local files. See [`Widget::web_view_with`] for what the program can do with it.
pub fn widget(address: &str) -> Widget {
    widget_with(address, Config::embedded())
}

/// The same with a browser made with `config`: take [`Config::embedded`] and change what you need, such
/// as the colors of the terminal.
pub fn widget_with(address: &str, config: Config) -> Widget {
    Widget::web_view_with(address, Box::new(Browser::new(config)))
}

impl fmt::Debug for Browser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Browser")
            .field("url", &self.url())
            .finish_non_exhaustive()
    }
}

impl WebSurface for Browser {
    fn url(&self) -> String {
        self.heading_for()
    }

    fn open(&mut self, address: &str) {
        Browser::open(self, address);
    }

    fn handle(&mut self, event: &Event) -> bool {
        Browser::handle(self, event) == Outcome::Used
    }

    fn draw(&mut self, grid: &mut CellGrid, focused: bool) {
        self.set_focused(focused);
        Browser::draw(self, grid);
    }

    fn busy(&self) -> bool {
        Browser::busy(self)
    }
}
