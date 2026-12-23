//! A light web browser for the terminal: it fetches pages, applies a part of CSS and lays them out in
//! cells. No JavaScript is run.
//!
//! Everything a page sends is untrusted: its size, its time and where it may connect are bounded, and its
//! text only reaches the screen through the cell grid, which holds no control characters.

mod address;
mod css;
mod dom;
mod layout;
mod limits;
mod net;
mod style;

pub use limits::Limits;
pub use net::{Classifier, Space, classify};
