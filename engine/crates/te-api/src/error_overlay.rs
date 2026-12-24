//! The screen of a script error: the source lines where it happened and the traceback, over the last
//! picture, dimmed.

use std::path::Path;

use te_term::{Attrs, Cell, CellGrid, Color, Style};

use crate::console::{cut, printable, rows_of};
use crate::engine::Shared;
use crate::host::{ErrorClass, Interrupt, ScriptError};
use crate::permissions;

/// Largest source file whose lines are shown.
const LARGEST_SOURCE: u64 = 1 << 20;
/// Lines shown before and after the one of the error, when there is room.
const CONTEXT: u32 = 2;
/// Most of a traceback that is shown, from its end.
const LONGEST: usize = 64 * 1024;

/// `color` at a third of its light.
fn dim(color: Color) -> Color {
    match color {
        Color::Rgb(r, g, b) => Color::Rgb(r / 3, g / 3, b / 3),
        // A palette entry or the default cannot be darkened.
        _ => Color::Default,
    }
}

/// The source around the innermost place of an error that is in the project. It is read once, when
/// the error happens: a file saved afterwards does not put new lines under an old traceback.
pub(crate) struct Source {
    /// `file:line in function`.
    place: String,
    /// The lines with their numbers.
    lines: Vec<(u32, String)>,
    /// The one of the error.
    at: u32,
}

impl Source {
    /// Finds the source of the innermost frame whose file is a file of the project: what the
    /// traceback names elsewhere is not read.
    pub(crate) fn of(shared: &Shared, error: &ScriptError) -> Option<Source> {
        let root = shared.with(|e| e.permissions.root.clone());
        let networks = shared.with(|e| e.permissions.networks.clone());
        // The innermost few: a traceback can be very deep.
        error.frames.iter().rev().take(32).find_map(|frame| {
            // A language names a file from the project folder or from where it was started.
            let named = Path::new(&frame.file);
            let file = [root.join(named), named.to_path_buf()]
                .iter()
                .filter_map(|path| permissions::resolve(path, &networks).ok())
                .find(|file| file.starts_with(&root) && file.is_file())?;
            let name = file.strip_prefix(&root).ok()?;
            if std::fs::metadata(&file).ok()?.len() > LARGEST_SOURCE {
                return None;
            }
            let bytes = std::fs::read(&file).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let first = frame.line.saturating_sub(CONTEXT).max(1);
            let lines: Vec<(u32, String)> = (1u32..)
                .zip(text.lines())
                .skip(first as usize - 1)
                .take_while(|&(number, _)| number <= frame.line.saturating_add(CONTEXT))
                .map(|(number, line)| (number, printable(line)))
                .collect();
            lines
                .iter()
                .any(|&(number, _)| number == frame.line)
                .then(|| {
                    let name = name.display().to_string().replace('\\', "/");
                    Source {
                        place: printable(&format!("{name}:{} in {}", frame.line, frame.function)),
                        lines,
                        at: frame.line,
                    }
                })
        })
    }

    /// The rows to show in at most `room` rows: the place, the lines and an empty row, with less
    /// around the error when there is little room. Each comes with whether it is the line of the
    /// error.
    fn rows(&self, room: usize) -> Vec<(String, bool)> {
        let Some(context) = (0..=CONTEXT).rev().find(|&c| 2 * c as usize + 3 <= room) else {
            return Vec::new();
        };
        let digits = self
            .lines
            .last()
            .map_or(1, |(number, _)| number.to_string().len());
        let mut rows = vec![(self.place.clone(), false)];
        for (number, line) in &self.lines {
            if number.abs_diff(self.at) <= context {
                let here = *number == self.at;
                let mark = if here { '>' } else { ' ' };
                rows.push((format!("{mark} {number:>digits$}  {line}"), here));
            }
        }
        rows.push((String::new(), false));
        rows
    }
}

/// Draws `error` over `behind`, which has the size of `grid`. With `reloads`, saving the file is
/// offered as a way out. `scroll` is the first line of the
/// traceback to show, counted from where the end of it fits. `source` is what [`Source::of`] read.
pub(crate) fn draw(
    grid: &mut CellGrid,
    behind: &CellGrid,
    error: &ScriptError,
    source: Option<&Source>,
    scroll: usize,
    reloads: bool,
) {
    for row in 0..grid.rows() {
        for col in 0..grid.cols() {
            let cell = behind.get(col, row).copied().unwrap_or_default();
            let style = Style {
                fg: dim(cell.style.fg),
                bg: dim(cell.style.bg),
                attrs: Attrs::NONE,
            };
            grid.set(col, row, Cell { style, ..cell });
        }
    }
    let (cols, rows) = (grid.cols(), grid.rows());
    if cols < 8 || rows < 4 {
        return;
    }
    let width = cols - 2;
    let style = |fg, attrs| Style {
        fg,
        bg: Color::Rgb(48, 8, 8),
        attrs,
    };
    let plain = style(Color::Rgb(240, 240, 240), Attrs::NONE);
    let title = style(Color::Rgb(255, 120, 100), Attrs::BOLD);
    let faint = style(Color::Rgb(170, 140, 140), Attrs::NONE);

    let inner = usize::from(width - 2);
    // Long lines go on the next row rather than being cut. Only the end of an enormous traceback is
    // kept.
    let mut from = error.traceback.len().saturating_sub(LONGEST);
    while !error.traceback.is_char_boundary(from) {
        from += 1;
    }
    let lines: Vec<String> = error.traceback[from..]
        .lines()
        .flat_map(|line| rows_of(&printable(line), inner).collect::<Vec<_>>())
        .collect();
    // What can be done, over as many rows as it takes.
    let mut footer: Vec<String> = Vec::new();
    let save = reloads.then_some("Save the file to reload");
    for hint in save
        .into_iter()
        .chain(["F5 restart", "PageUp/PageDown scroll", "Esc quit"])
    {
        match footer.last_mut() {
            Some(line) if line.chars().count() + hint.len() + 3 <= inner => {
                line.push_str(" · ");
                line.push_str(hint);
            }
            _ => footer.push(hint.to_string()),
        }
    }
    let footer_rows = footer.len() as u16;
    let mut room = usize::from(rows.saturating_sub(3 + footer_rows));
    // The source comes first, as long as the end of the traceback still has a few rows.
    let source = source
        .map(|source| source.rows(room.saturating_sub(lines.len().min(4))))
        .unwrap_or_default();
    room -= source.len();
    // The last lines say what happened: they show first, and PageUp goes back.
    let last_start = lines.len().saturating_sub(room);
    let start = if scroll == 0 {
        last_start
    } else {
        scroll.min(last_start)
    };
    let shown = &lines[start..lines.len().min(start + room)];

    let heading = match error.class {
        ErrorClass::Interrupted(Interrupt::Blocked) => "Script blocked",
        _ => "Script error",
    };
    let height = (source.len() + shown.len()) as u16 + 1 + footer_rows;
    let top = rows.saturating_sub(height) / 2;
    let mut put = |row: u16, text: &str, style: Style| {
        let blank = " ".repeat(usize::from(width));
        grid.put_text(1, row, &blank, style);
        grid.put_text(2, row, text, style);
    };
    put(top, heading, title);
    let marked = style(Color::Rgb(255, 220, 120), Attrs::BOLD);
    for (row, (line, here)) in (top + 1..).zip(&source) {
        // A long line of source is cut, not wrapped.
        put(row, &cut(line, inner), if *here { marked } else { faint });
    }
    for (row, line) in (top + 1 + source.len() as u16..).zip(shown) {
        put(row, line, plain);
    }
    for (row, line) in (top + height - footer_rows..).zip(&footer) {
        put(row, line, faint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Launch;
    use crate::error::ApiError;
    use crate::host::{ErrorFrame, ScriptError};
    use crate::project::Project;

    #[test]
    fn the_end_of_a_long_traceback_is_shown_and_any_size_is_safe() {
        let traceback: String = (0..50).map(|i| format!("line {i}\n")).collect();
        let mut error = ScriptError::from(ApiError::value("boom"));
        error.traceback = traceback + &"x".repeat(500);
        for (cols, rows) in [(0, 0), (1, 1), (8, 4), (20, 10), (80, 24)] {
            let mut grid = CellGrid::new(cols, rows);
            let behind = grid.clone();
            draw(&mut grid, &behind, &error, None, 0, false);
            draw(&mut grid, &behind, &error, None, 1000, true);
        }
        let mut grid = CellGrid::new(80, 24);
        let mut behind = grid.clone();
        behind.put_text(
            0,
            0,
            "game",
            Style {
                fg: Color::Rgb(90, 90, 90),
                ..Style::default()
            },
        );
        draw(&mut grid, &behind, &error, None, 0, false);
        let text = te_gfx::raster::to_text(&grid);
        assert!(
            text.contains("Script error") && text.contains("line 49"),
            "{text}"
        );
        assert!(!text.contains("line 1\n"), "{text}");
        // Saving the file is offered only when that does something.
        assert!(!text.contains("Save the file"), "{text}");
        draw(&mut grid, &behind, &error, None, 0, true);
        let text = te_gfx::raster::to_text(&grid);
        assert!(text.contains("Save the file to reload"), "{text}");
        assert_eq!(grid.get(0, 0).unwrap().style.fg, Color::Rgb(30, 30, 30));
    }

    #[test]
    fn the_source_shown_is_the_one_of_when_the_error_happened() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp/overlay-source");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("main.tern"), "a = 1\nboom(a)\n").unwrap();
        let shared = Shared::new(Launch::headless(Project::bare(&folder)));
        let mut error = ScriptError::from(ApiError::value("boom"));
        error.frames = vec![ErrorFrame {
            file: "main.tern".into(),
            line: 2,
            function: "<module>".into(),
        }];
        let source = Source::of(&shared, &error);
        std::fs::write(folder.join("main.tern"), "a = 1\nfixed = a\n").unwrap();
        let mut grid = CellGrid::new(60, 16);
        let behind = grid.clone();
        draw(&mut grid, &behind, &error, source.as_ref(), 0, true);
        let text = te_gfx::raster::to_text(&grid);
        assert!(
            text.contains("boom(a)") && !text.contains("fixed"),
            "{text}"
        );
    }
}
