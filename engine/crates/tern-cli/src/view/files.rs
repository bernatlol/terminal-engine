//! What `tern view` saves instead of showing: a PNG of the screen, its characters, or its ANSI text.
//!
//! With `--mode pixel` the files hold the real picture: the PNG shows it as read back from what a
//! terminal would receive, and the ANSI file carries the protocol sequences themselves.

use std::io;
use std::path::Path;

use te_gfx::encode::Mode;
use te_gfx::pixel::decode;
use te_gfx::resample::{self, Filter};
use te_gfx::{Framebuffer, raster};
use te_term::cell::CellGrid;
use te_term::{Caps, Graphics, Picture, Protocol, diff, graphics};

use super::{ViewArgs, asked_mode};

/// Writes the files asked for. `paint` fills a grid of the size asked for and gives the real picture that
/// goes over it, when the graphics it gets call for one.
pub(super) fn save(
    args: &ViewArgs,
    caps: &Caps,
    mut paint: impl FnMut(Option<Graphics>, &mut CellGrid) -> Option<Picture>,
) -> io::Result<()> {
    let real = (asked_mode(args) == Some(Mode::Pixel))
        .then(|| graphics::for_file(caps))
        .flatten();
    let mut draw = |graphics| {
        let mut grid = CellGrid::new(args.size.0, args.size.1);
        let picture = paint(graphics, &mut grid);
        (grid, picture)
    };
    if let Some(path) = &args.snapshot {
        // Cells of the size the snapshot draws them.
        let cell = (raster::CELL_WIDTH as u16, raster::CELL_HEIGHT as u16);
        let (grid, picture) = draw(real.map(|g| Graphics { cell, ..g }));
        let mut image = raster::render(&grid);
        if let Some(picture) = picture {
            paste(&mut image, &picture);
        }
        te_gfx::io::save_png(&image, path).map_err(io::Error::other)?;
        println!("Snapshot saved: {}", path.display());
    }
    if let Some(path) = &args.text {
        let (grid, _) = draw(real);
        write(path, raster::to_text(&grid).as_bytes())?;
        println!("Text saved: {}", path.display());
    }
    if let Some(path) = &args.ansi {
        let (grid, picture) = draw(real);
        write(path, &ansi(&grid, picture.as_ref()))?;
        println!("Colored text saved: {}", path.display());
    }
    Ok(())
}

/// Draws the picture on the snapshot, as read back from its data.
fn paste(image: &mut Framebuffer, picture: &Picture) {
    let decoded = match picture.protocol {
        Protocol::Sixel => decode::sixel(&picture.data),
        Protocol::Kitty => decode::kitty(&picture.data).map(|(image, _)| image),
        Protocol::Iterm2 => decode::iterm2(&picture.data).map(|(image, _)| image),
    };
    let Some(mut decoded) = decoded else {
        return;
    };
    let cells = |count: u16, side: u32| u32::from(count) * side;
    // Kitty and iTerm2 stretch a picture over its cells; Sixel pixels are already those of the cells.
    if picture.protocol != Protocol::Sixel {
        let size = (
            cells(picture.cols, raster::CELL_WIDTH),
            cells(picture.rows, raster::CELL_HEIGHT),
        );
        decoded = resample::resize(&decoded, size.0, size.1, Filter::Smooth);
    }
    let left = cells(picture.col, raster::CELL_WIDTH);
    let top = cells(picture.row, raster::CELL_HEIGHT);
    image.blit(&decoded, left as i32, top as i32);
}

/// The colored text of the grid, one line per row, to print or `type` later. The picture is drawn after
/// the lines, going back up to its corner.
fn ansi(grid: &CellGrid, picture: Option<&Picture>) -> Vec<u8> {
    let mut out = Vec::new();
    for row in 0..grid.rows() {
        let mut line = CellGrid::new(grid.cols(), 1);
        for col in 0..grid.cols() {
            if let Some(&cell) = grid.get(col, row) {
                line.set(col, 0, cell);
            }
        }
        let mut bytes = Vec::new();
        diff::encode(None, &line, &mut bytes);
        // Drop the cursor position of the first cell: the lines follow each other.
        out.extend_from_slice(bytes.strip_prefix(b"\x1b[1;1H").unwrap_or(&bytes));
        out.extend_from_slice(b"\x1b[0m\r\n");
    }
    if let Some(picture) = picture {
        let up = grid.rows().saturating_sub(picture.row);
        let column = picture.col + 1;
        out.extend_from_slice(format!("\x1b[{up}A\x1b[{column}G\x1b7").as_bytes());
        out.extend_from_slice(&picture.data);
        out.extend_from_slice(format!("\x1b8\x1b[{up}B\r").as_bytes());
    }
    out
}

/// Writes `data` to `path`, creating its folders.
fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, data)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use te_term::cell::Style;

    use super::*;

    #[test]
    fn colored_text_has_one_line_per_row() {
        let mut grid = CellGrid::new(3, 2);
        grid.put_text(0, 1, "hi", Style::default());
        let text = String::from_utf8(ansi(&grid, None)).unwrap();
        assert_eq!(text, "\x1b[0m   \x1b[0m\r\n\x1b[0mhi \x1b[0m\r\n");
        let picture = Picture {
            col: 1,
            row: 0,
            cols: 2,
            rows: 1,
            protocol: Protocol::Sixel,
            data: Arc::new(b"<picture>".to_vec()),
        };
        let with = String::from_utf8(ansi(&grid, Some(&picture))).unwrap();
        assert!(
            with.ends_with("\r\n\x1b[2A\x1b[2G\x1b7<picture>\x1b8\x1b[2B\r"),
            "{with:?}"
        );
    }
}
