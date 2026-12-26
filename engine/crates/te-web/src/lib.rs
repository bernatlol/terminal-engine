//! A light web browser for the terminal: it fetches pages, applies a part of CSS and lays them out in
//! cells. No JavaScript is run.
//!
//! Everything a page sends is untrusted: its size, its time and where it may connect are bounded, and its
//! text only reaches the screen through the cell grid, which holds no control characters.

mod address;
mod browser;
mod css;
mod dom;
mod embed;
mod find;
mod forms;
mod images;
mod job;
mod layout;
mod limits;
mod net;
mod page;
mod pages;
mod paint;
mod reader;
mod store;
mod style;

pub use address::typed_address;
pub use browser::{Browser, Config, Outcome, PictureView};
pub use embed::{widget, widget_with};
pub use limits::Limits;
pub use net::{Classifier, Lookup, Proxies, Space, classify};
pub use paint::Colors;
