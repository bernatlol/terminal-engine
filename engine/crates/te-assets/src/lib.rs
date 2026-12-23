//! Assets of Terminal Engine: where files come from, how they are shared and how changes on disk
//! reach the running program.
//!
//! - [`Vfs`] finds a file by its name in the project folder, in mounted `.ternpak` archives or among
//!   the `res://` files built into the program.
//! - [`Assets`] loads images, sounds and texts once however many ask for them, and forgets them when
//!   the last [`Asset`] handle is dropped.
//! - [`Assets::watch`] turns on hot reload: [`Assets::poll`], called once per frame, loads again what
//!   changed on disk, and every handle sees the new contents.

mod assets;
mod vfs;
mod watch;

pub use assets::{Asset, Assets, Change};
pub use vfs::{MAX_FILE, Vfs};

/// An error while finding or loading an asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetError(String);

impl AssetError {
    fn new(path: &str, what: impl std::fmt::Display) -> Self {
        Self(format!("{path}: {what}"))
    }
}

impl std::fmt::Display for AssetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AssetError {}
