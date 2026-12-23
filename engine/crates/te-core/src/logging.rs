//! Event log written to a file.
//!
//! Never writes to stdout: stdout is the engine's screen.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Mutex;

use tracing::Level;

/// Sends logs to `path`. Creates the folder if it is missing.
///
/// Only the first global logger counts: if one already exists, it is kept.
pub fn init_file(path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let _ = tracing_subscriber::fmt()
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .with_max_level(Level::INFO)
        .try_init();
    Ok(())
}
