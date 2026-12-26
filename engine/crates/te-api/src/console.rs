//! Where `print` goes, and the F2 console.
//!
//! While the engine owns a terminal, nothing may write to standard output: lines go to a ring of the
//! last ones and to the log. Otherwise they go to standard output (and to the ring). F2 shows the ring
//! over the bottom half of the screen; PageUp and PageDown move through it.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{self, Write};

use te_term::{Cell, CellGrid, Color, Event, Key, KeyKind, Style};
use te_ui::text::{cluster_width, shown, text_width, wrap};
use unicode_segmentation::UnicodeSegmentation;

use crate::engine::Shared;

/// Lines kept for the console.
const KEPT: usize = 1000;
/// Longest line kept, in characters.
const LONGEST: usize = 4096;

/// `text` with no control characters but newline and tab, so that nothing in it can tell the
/// terminal what to do.
pub fn without_controls(text: &str) -> Cow<'_, str> {
    let unsafe_one = |c: char| c.is_control() && c != '\n' && c != '\t';
    if text.contains(unsafe_one) {
        Cow::Owned(text.chars().filter(|&c| !unsafe_one(c)).collect())
    } else {
        Cow::Borrowed(text)
    }
}

/// The console of a run.
pub(crate) struct State {
    stdout: Box<dyn Write>,
    lines: VecDeque<String>,
    /// The line being written, without its end yet.
    partial: String,
    /// F2 is on.
    pub visible: bool,
    /// Rows that the view is above the last one.
    scroll: usize,
    /// Rows that PageUp moves, as last drawn.
    page: usize,
}

impl State {
    pub(crate) fn new(stdout: Box<dyn Write>) -> Self {
        State {
            stdout,
            lines: VecDeque::new(),
            partial: String::new(),
            visible: false,
            scroll: 0,
            page: 10,
        }
    }

    pub(crate) fn keep(&mut self, text: &str) {
        for (at, piece) in text.split('\n').enumerate() {
            if at > 0 {
                let line = std::mem::take(&mut self.partial);
                tracing::info!(target: "script", "{line}");
                self.lines.push_back(line);
                if self.lines.len() > KEPT {
                    self.lines.pop_front();
                }
            }
            // What follows a carriage return writes over the line, so that a progress count does
            // not fill it.
            let mut piece = piece;
            if let Some(at) = piece.trim_end_matches('\r').rfind('\r') {
                self.partial.clear();
                piece = &piece[at + 1..];
            } else if self.partial.ends_with('\r') && !piece.is_empty() {
                self.partial.clear();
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

/// Gives an event to the console while it is open; true if it used it. PageUp and PageDown are the
/// console's; everything else goes to the game.
pub(crate) fn handle(shared: &Shared, event: &Event) -> bool {
    let Event::Key(key) = event else {
        return false;
    };
    if key.kind == KeyKind::Release || !matches!(key.key, Key::PageUp | Key::PageDown) {
        return false;
    }
    shared.with(|e| {
        let console = &mut e.console;
        console.scroll = if key.key == Key::PageUp {
            console.scroll.saturating_add(console.page)
        } else {
            console.scroll.saturating_sub(console.page)
        };
    });
    true
}

/// F2.
pub(crate) fn toggle(shared: &Shared) {
    shared.with(|e| {
        e.console.visible = !e.console.visible;
        e.console.scroll = 0;
    });
}

/// Draws the console over the bottom of the screen, if it is on.
pub(crate) fn overlay(shared: &Shared, grid: &mut CellGrid) {
    shared.with(|e| {
        if e.console.visible {
            e.console.draw(grid);
        }
    });
}

/// A line as it can be shown: without the escape sequences and control characters that a program may
/// have written, tabs as spaces, and only what came after the last carriage return.
pub(crate) fn printable(line: &str) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let line = line.rsplit('\r').next().unwrap_or_default();
    let mut out = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape(&mut chars),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Reads past what follows an escape: a control sequence ends with a letter or a sign, and an
/// operating system command with a bell or `ESC \`.
fn skip_escape(chars: &mut std::str::Chars<'_>) {
    let kind = chars.next();
    if kind == Some('[') {
        chars.find(|c| ('@'..='~').contains(c));
    } else if kind == Some(']') && chars.find(|&c| c == '\x07' || c == '\x1b') == Some('\x1b') {
        chars.next();
    }
}

/// The start of a line that fits in `width` cells, ending in dots if something was left out.
pub(crate) fn cut(line: &str, width: usize) -> String {
    if text_width(line) <= width {
        return line.graphemes(true).flat_map(shown).collect();
    }
    // Three dots: the font of the pictures has no ellipsis.
    let dots = width.min(3);
    let mut out = String::new();
    let mut used = dots;
    for cluster in line.graphemes(true) {
        used += cluster_width(cluster);
        if used > width {
            break;
        }
        out.extend(shown(cluster));
    }
    out.push_str(&"..."[..dots]);
    out
}

/// The rows that a line takes in `width` cells, as they are to be put on the grid.
pub(crate) fn rows_of(line: &str, width: usize) -> impl DoubleEndedIterator<Item = String> + '_ {
    wrap(line, width.max(2))
        .into_iter()
        .map(|range| line[range].graphemes(true).flat_map(shown).collect())
}

impl State {
    fn draw(&mut self, grid: &mut CellGrid) {
        let (cols, rows) = (grid.cols(), grid.rows());
        if cols < 4 || rows < 2 {
            return;
        }
        let height = (rows / 2).max(2);
        let top = rows - height;
        let body = usize::from(height - 1);
        self.page = body.saturating_sub(1).max(1);
        let width = usize::from(cols - 2);

        // The newest first, as many as are needed to fill the view.
        let mut wrapped: Vec<String> = Vec::new();
        let partial = (!self.partial.is_empty()).then_some(&self.partial);
        for line in partial.into_iter().chain(self.lines.iter().rev()) {
            if wrapped.len() >= body.saturating_add(self.scroll) {
                break;
            }
            wrapped.extend(rows_of(&printable(line), width).rev());
        }
        self.scroll = self.scroll.min(wrapped.len().saturating_sub(body));

        let style = |fg, bg| Style {
            fg,
            bg,
            ..Style::default()
        };
        let back = Color::Rgb(16, 18, 28);
        let text = style(Color::Rgb(220, 220, 225), back);
        let bar = style(Color::Rgb(255, 255, 255), Color::Rgb(50, 60, 100));
        for row in top..rows {
            let style = if row == top { bar } else { text };
            for col in 0..cols {
                grid.set(col, row, Cell { ch: ' ', style });
            }
        }
        let more = if self.scroll > 0 { " (more below)" } else { "" };
        let title = format!("Console{more}  F2 close \u{b7} PageUp/PageDown scroll");
        grid.put_text(1, top, &title, bar);
        let lines = wrapped.iter().skip(self.scroll).take(body);
        for (up, line) in (0u16..).zip(lines) {
            grid.put_text(1, rows - 1 - up, line, text);
        }
    }
}
