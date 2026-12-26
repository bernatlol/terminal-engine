//! Packed games: the `.ternpak` format, the standalone programs that carry one at their end, and the
//! files of the game that runs from it.
//!
//! - [`Pak`] reads a `.ternpak` (a zip file) that may come from a stranger, and [`Writer`] makes one.
//! - [`exe`] is the layout of a standalone program.
//! - [`mount`] makes the files of a pak those of one folder, the game folder, without unpacking them.
//!   From then on [`metadata`], [`read`], [`list`] and the others answer for both; with nothing
//!   mounted they are the ordinary functions of the file system.

pub mod exe;
mod mount;
mod pak;

pub use mount::{
    Game, Metadata, code_is_file, code_read, exists, game, is_dir, is_file, is_packed, list,
    metadata, mount, only_packed, prepare_parent, prepare_write, read, real,
};
pub use pak::{BUILD_INFO, MAX_FILE, MAX_FILES, MAX_NAMES, MAX_TOTAL, Pak, Writer, check_name};

/// What is wrong with a pak or a standalone program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PakError(String);

impl PakError {
    fn new(what: impl std::fmt::Display) -> Self {
        Self(what.to_string())
    }
}

impl std::fmt::Display for PakError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PakError {}
