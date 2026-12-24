//! The screen of a script error: the traceback over the last picture, dimmed.

use te_term::{Attrs, Cell, CellGrid, Color, Style};

use crate::engine::Shared;
use crate::host::{ErrorClass, Interrupt, ScriptError};

/// `color` at a third of its light.
fn dim(color: Color) -> Color {
    match color {
        Color::Rgb(r, g, b) => Color::Rgb(r / 3, g / 3, b / 3),
        // A palette entry or the default cannot be darkened.
        _ => Color::Default,
    }
}

/// Draws `error` over `behind`, which has the size of `grid`. `scroll` is the first line of the
/// traceback to show, counted from where the end of it fits. The engine is there to find the source
/// files, which is not done yet.
pub(crate) fn draw(
    _shared: &Shared,
    grid: &mut CellGrid,
    behind: &CellGrid,
    error: &ScriptError,
    scroll: usize,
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
    // Long lines go on the next row rather than being cut.
    let lines: Vec<String> = error
        .traceback
        .lines()
        .flat_map(|line| {
            let chars: Vec<char> = line.chars().collect();
            if chars.is_empty() {
                vec![String::new()]
            } else {
                chars.chunks(inner).map(String::from_iter).collect()
            }
        })
        .collect();
    // What can be done, over as many rows as it takes.
    let mut footer: Vec<String> = Vec::new();
    for hint in [
        "Save the file to reload",
        "F5 restart",
        "PageUp/PageDown scroll",
        "Esc quit",
    ] {
        match footer.last_mut() {
            Some(line) if line.chars().count() + hint.len() + 3 <= inner => {
                line.push_str(" · ");
                line.push_str(hint);
            }
            _ => footer.push(hint.to_string()),
        }
    }
    let footer_rows = footer.len() as u16;
    let room = usize::from(rows.saturating_sub(3 + footer_rows));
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
    let height = shown.len() as u16 + 1 + footer_rows;
    let top = rows.saturating_sub(height) / 2;
    let mut put = |row: u16, text: &str, style: Style| {
        let blank = " ".repeat(usize::from(width));
        grid.put_text(1, row, &blank, style);
        grid.put_text(2, row, text, style);
    };
    put(top, heading, title);
    for (row, line) in (top + 1..).zip(shown) {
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
    use crate::host::ScriptError;
    use crate::project::Project;

    #[test]
    fn the_end_of_a_long_traceback_is_shown_and_any_size_is_safe() {
        let traceback: String = (0..50).map(|i| format!("line {i}\n")).collect();
        let mut error = ScriptError::from(ApiError::value("boom"));
        error.traceback = traceback + &"x".repeat(500);
        let shared = Shared::new(Launch::headless(Project::bare(".")));
        for (cols, rows) in [(0, 0), (1, 1), (8, 4), (20, 10), (80, 24)] {
            let mut grid = CellGrid::new(cols, rows);
            let behind = grid.clone();
            draw(&shared, &mut grid, &behind, &error, 0);
            draw(&shared, &mut grid, &behind, &error, 1000);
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
        draw(&shared, &mut grid, &behind, &error, 0);
        let text = te_gfx::raster::to_text(&grid);
        assert!(
            text.contains("Script error") && text.contains("line 49"),
            "{text}"
        );
        assert!(!text.contains("line 1\n"), "{text}");
        assert_eq!(grid.get(0, 0).unwrap().style.fg, Color::Rgb(30, 30, 30));
    }
}
