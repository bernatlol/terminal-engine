//! The full web browser: Edge, Chrome or Chromium started without a window, controlled over the Chrome
//! DevTools Protocol and shown in the terminal. Pages run their scripts, play their videos and can
//! reach the local network, as in any browser.
//!
//! It runs with a profile of its own, made for the run and deleted after it, and talks over two pipes
//! that no other program can reach. See `docs/decisions/023-full-browser.md`.
//!
//! This is for a program's user, from the command line: scripts and the widgets have no way to it.

mod browser;
mod cdp;
mod find;
mod input;
mod line;
mod process;
mod profile;
mod sharp;
mod view;

pub use browser::{FullBrowser, Options, Outcome};
pub use find::{candidates, find};
pub use process::end_all;
pub use view::PictureArea;
