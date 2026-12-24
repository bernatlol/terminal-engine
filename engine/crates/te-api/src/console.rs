//! Where `print` goes, and the F2 console.
//!
//! While the engine owns a terminal, nothing may write to standard output: lines go to a ring of the
//! last ones and to the log. Otherwise they go to standard output. Drawing the console (F2) is not built
//! yet.

use std::collections::VecDeque;
use std::io::{self, Write};

use te_term::{CellGrid, Event};

use crate::engine::Shared;

/// Lines kept for the console.
const KEPT: usize = 1000;
/// Longest line kept, in characters.
const LONGEST: usize = 4096;

/// The console of a run.
pub(crate) struct State {
    stdout: Box<dyn Write>,
    lines: VecDeque<String>,
    /// The line being written, without its end yet.
    partial: String,
    /// F2 is on.
    pub visible: bool,
}

impl State {
    pub(crate) fn new(stdout: Box<dyn Write>) -> Self {
        State {
            stdout,
            lines: VecDeque::new(),
            partial: String::new(),
            visible: false,
        }
    }

    fn keep(&mut self, text: &str) {
        for (at, piece) in text.split('\n').enumerate() {
            if at > 0 {
                let line = std::mem::take(&mut self.partial);
                tracing::info!(target: "script", "{line}");
                self.lines.push_back(line);
                if self.lines.len() > KEPT {
                    self.lines.pop_front();
                }
            }
            let room = LONGEST.saturating_sub(self.partial.chars().count());
            self.partial.extend(piece.chars().take(room));
        }
    }
}

/// Takes what a script writes to `sys.stdout`: to the real standard output while there is no window,
/// else to the console and the log.
pub fn write(shared: &Shared, text: &str) {
    let owned = shared.with(|e| e.session.window_open());
    if !owned {
        with_stdout(shared, |stdout| {
            // A closed pipe: nothing to do about it here.
            let _ = stdout.write_all(text.as_bytes());
        });
    }
    shared.with(|e| e.console.keep(text));
}

/// Takes what a script writes to `sys.stderr`: to the real standard error while there is no window,
/// else to the console and the log.
pub fn write_error(shared: &Shared, text: &str) {
    if !shared.with(|e| e.session.window_open()) {
        // What it printed before comes first.
        flush(shared);
        let _ = io::stderr().write_all(text.as_bytes());
    }
    shared.with(|e| e.console.keep(text));
}

/// Writes out what standard output has buffered.
pub fn flush(shared: &Shared) {
    with_stdout(shared, |stdout| {
        let _ = stdout.flush();
    });
}

/// Runs `f` on standard output with the engine not borrowed: the writer may be anything.
fn with_stdout(shared: &Shared, f: impl FnOnce(&mut dyn Write)) {
    // While it is out, whatever is written from inside it goes nowhere.
    let mut stdout =
        shared.with(|e| std::mem::replace(&mut e.console.stdout, Box::new(io::sink())));
    f(&mut stdout);
    shared.with(|e| e.console.stdout = stdout);
}

/// The last lines written, the oldest first (not the one still being written).
pub fn lines(shared: &Shared) -> Vec<String> {
    shared.with(|e| e.console.lines.iter().cloned().collect())
}

/// Whether F2 is on.
pub(crate) fn visible(shared: &Shared) -> bool {
    shared.with(|e| e.console.visible)
}

/// Gives an event to the console while it is open (to scroll it); true if it used it. Not built yet.
pub(crate) fn handle(_shared: &Shared, _event: &Event) -> bool {
    false
}

/// F2.
pub(crate) fn toggle(shared: &Shared) {
    shared.with(|e| e.console.visible = !e.console.visible);
}

/// Draws the console over the bottom of the screen. Not built yet.
pub(crate) fn overlay(_shared: &Shared, _grid: &mut CellGrid) {}
