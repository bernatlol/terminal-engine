//! `tern view`: shows a picture, a video, a sound or a 3D model in the terminal, or renders it to files
//! without one.
//!
//! Where the terminal can show real pictures (Sixel, Kitty or iTerm2), a picture is shown as it is;
//! elsewhere it is drawn with characters.

mod media;
mod model;

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use te_gfx::encode::{ColorDepth, EncodeOptions, Encoder, Mode};
use te_gfx::io::Frame;
use te_gfx::pixel::{self, PictureOptions};
use te_gfx::resample::{self, Filter};
use te_gfx::{Framebuffer, Rgba};
use te_term::cell::{CellGrid, Color, Style};
use te_term::{
    App, Caps, Control, CrosstermBackend, Event, FrameInfo, Graphics, Key, KeyKind, Picture,
    RunOptions, caps, graphics, probe, run,
};

use te_gfx::dither::Dither;

use crate::output::{Outputs, default_colors, parse_colors, parse_size};

/// Arguments of `tern view`.
#[derive(clap::Args)]
pub struct ViewArgs {
    /// Picture (PNG, JPEG, GIF and PNG also animated, BMP, WebP), video or sound (with ffmpeg; WAV, MP3,
    /// OGG and FLAC also without it) or 3D model (OBJ) to show
    file: PathBuf,
    /// Where in a video or a sound to start, in seconds; with --snapshot, the moment saved
    #[arg(long, value_name = "SECONDS")]
    at: Option<f64>,
    /// Drawing mode: auto, pixel (the real picture), ascii, half, quadrant, sextant, braille, octant or
    /// mosaic [default: auto, which is pixel for a picture where the terminal can show it and mosaic
    /// elsewhere, and the finest block mode of the font for a model]
    #[arg(long, value_parser = parse_mode)]
    mode: Option<ModeArg>,
    /// Colors: truecolor, 256, 16 or mono [default: what the terminal supports]
    #[arg(long, value_parser = parse_colors)]
    colors: Option<ColorDepth>,
    /// Dithering: none, bayer4, bayer8 or fs
    #[arg(long, value_parser = parse_dither)]
    dither: Option<Dither>,
    /// Save what would be shown as a PNG picture, without using the terminal
    #[arg(long, value_name = "FILE")]
    snapshot: Option<PathBuf>,
    /// Save the characters (no colors) to a text file, without using the terminal
    #[arg(long, value_name = "FILE")]
    text: Option<PathBuf>,
    /// Save the picture as colored text (ANSI), without using the terminal
    #[arg(long, value_name = "FILE")]
    ansi: Option<PathBuf>,
    /// Size in cells for --snapshot, --text and --ansi
    #[arg(long, value_name = "COLSxROWS", value_parser = parse_size, default_value = "120x40")]
    size: (u16, u16),
}

/// The value of `--mode`: a mode, or `None` for `auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ModeArg(Option<Mode>);

fn parse_mode(text: &str) -> Result<ModeArg, String> {
    if text == "auto" {
        return Ok(ModeArg(None));
    }
    Mode::from_name(text)
        .map(|mode| ModeArg(Some(mode)))
        .ok_or_else(|| {
            let names: Vec<&str> = Mode::ALL.iter().map(|m| m.name()).collect();
            format!("choose one of auto, pixel, {}", names.join(", "))
        })
}

fn parse_dither(text: &str) -> Result<Dither, String> {
    Dither::ALL
        .into_iter()
        .find(|d| d.name() == text)
        .ok_or_else(|| "choose one of none, bayer4, bayer8, fs".to_string())
}

/// What the picture is encoded with.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Settings {
    mode: Mode,
    colors: ColorDepth,
    dither: Dither,
    sextants: bool,
    octants: bool,
}

/// Turns the current frame of the picture into cells, or into a real picture.
#[derive(Default)]
struct Painter {
    encoder: Encoder,
}

impl Painter {
    /// Draws `image` centered in the grid, keeping its proportions. In pixel mode on a terminal with
    /// `graphics` it gives back the real picture to put over the grid.
    fn paint(
        &mut self,
        image: &Framebuffer,
        settings: Settings,
        graphics: Option<Graphics>,
        grid: &mut CellGrid,
    ) -> Option<Picture> {
        if settings.mode == Mode::Pixel
            && let Some(graphics) = graphics
        {
            return real_picture(image, settings.dither, graphics, grid);
        }
        let (pw, ph) = settings.mode.cell_pixels();
        let area_width = u32::from(grid.cols()) * pw;
        let area_height = u32::from(grid.rows()) * ph;
        let size = fit(
            (image.width(), image.height()),
            (area_width, area_height),
            settings.mode.pixel_aspect(),
        );
        self.paint_sized(image, size, settings, grid);
        None
    }

    /// Draws `image` scaled to `size` pixels of the mode, centered in the grid.
    fn paint_sized(
        &mut self,
        image: &Framebuffer,
        (width, height): (u32, u32),
        settings: Settings,
        grid: &mut CellGrid,
    ) {
        let (pw, ph) = settings.mode.cell_pixels();
        let area_width = u32::from(grid.cols()) * pw;
        let area_height = u32::from(grid.rows()) * ph;
        let (width, height) = (width.min(area_width), height.min(area_height));
        // Offsets on whole cells, so that the edges of the picture stay clean.
        let left = (area_width - width) / 2 / pw * pw;
        let top = (area_height - height) / 2 / ph * ph;
        let canvas = on_black(
            image,
            (width, height),
            (area_width, area_height),
            (left, top),
        );
        let options = EncodeOptions {
            colors: settings.colors,
            dither: settings.dither,
            mosaic_sextants: settings.sextants,
            mosaic_octants: settings.octants,
            ..EncodeOptions::default()
        };
        self.encoder.encode(&canvas, settings.mode, &options, grid);
    }
}

/// A black canvas of size `area` with `image` scaled to `size` and its corner at `offset`.
fn on_black(
    image: &Framebuffer,
    (width, height): (u32, u32),
    area: (u32, u32),
    (left, top): (u32, u32),
) -> Framebuffer {
    // Small pixel art stays sharp; everything else is smoothed.
    let filter = if image.width() <= 64 && width >= image.width() * 2 {
        Filter::Nearest
    } else {
        Filter::Smooth
    };
    let scaled = resample::resize(image, width, height, filter);
    let mut canvas = Framebuffer::filled(area.0, area.1, Rgba::BLACK);
    for y in 0..height {
        for x in 0..width {
            let (x, y) = (x as i32, y as i32);
            if let Some(pixel) = scaled.get(x, y) {
                canvas.blend(x + left as i32, y + top as i32, pixel);
            }
        }
    }
    canvas
}

/// The real picture of `image`, as large as it fits in the grid, over the middle cells. The cells of the
/// grid around it are black.
pub(crate) fn real_picture(
    image: &Framebuffer,
    dither: Dither,
    graphics: Graphics,
    grid: &mut CellGrid,
) -> Option<Picture> {
    let black = Style {
        bg: Color::Rgb(0, 0, 0),
        ..Style::default()
    };
    let blank = " ".repeat(usize::from(grid.cols()));
    for row in 0..grid.rows() {
        grid.put_text(0, row, &blank, black);
    }
    let area = graphics.picture(grid.cols(), grid.rows());
    let (width, height) = fit(
        (image.width(), image.height()),
        (area.width, area.height),
        1.0,
    );
    if width == 0 || height == 0 {
        return None;
    }
    let (cw, ch) = (u32::from(graphics.cell.0), u32::from(graphics.cell.1));
    // The cells the picture needs, and no more, centered.
    let cols = width.div_ceil(cw).min(u32::from(area.cols));
    let rows = height.div_ceil(ch).min(u32::from(area.rows));
    let size = (cols * cw, (rows * ch).min(area.height));
    let offset = ((size.0 - width) / 2, (size.1 - height) / 2);
    let canvas = on_black(image, (width, height), size, offset);
    let (cols, rows) = (cols as u16, rows as u16);
    let (col, row) = ((grid.cols() - cols) / 2, (grid.rows() - rows) / 2);
    for y in row..row + rows {
        for x in col..col + cols {
            grid.set(x, y, Default::default());
        }
    }
    let options = PictureOptions {
        cells: (cols, rows),
        colors: graphics.colors,
        dither,
    };
    let mut data = Vec::new();
    pixel::encode(graphics.protocol, &canvas, &options, &mut data);
    Some(Picture {
        col,
        row,
        cols,
        rows,
        protocol: graphics.protocol,
        data: Arc::new(data),
    })
}

/// Where an animation is after `elapsed` time on frame `current`, and how much of that time the frames
/// left behind took. Frames shorter than the time between two redraws are skipped, so the animation keeps
/// its speed.
fn step(frames: &[Frame], current: usize, elapsed: Duration) -> (usize, Duration) {
    let (mut frame, mut spent) = (current, Duration::ZERO);
    // At most one whole turn per redraw.
    for _ in 0..frames.len() {
        let delay = frames[frame].delay;
        if elapsed - spent < delay {
            break;
        }
        spent += delay;
        frame = (frame + 1) % frames.len();
    }
    (frame, spent)
}

/// The largest size inside `area` that shows the picture with its own proportions, when each pixel is
/// `aspect` times as wide as it is tall.
fn fit(image: (u32, u32), area: (u32, u32), aspect: f32) -> (u32, u32) {
    let (iw, ih) = (f64::from(image.0.max(1)), f64::from(image.1.max(1)));
    let (aw, ah) = (f64::from(area.0), f64::from(area.1));
    let aspect = f64::from(aspect);
    let scale = (aw * aspect / iw).min(ah / ih);
    let side = |v: f64, max: u32| (v.round() as u32).clamp(1.min(max), max);
    (side(iw * scale / aspect, area.0), side(ih * scale, area.1))
}

/// The settings asked for on the command line, and what suits this terminal for the rest.
fn settings_for(args: &ViewArgs, caps: &Caps, mode: Mode) -> Settings {
    Settings {
        mode: asked_mode(args).unwrap_or(mode),
        colors: args.colors.unwrap_or_else(|| default_colors(caps)),
        dither: args.dither.unwrap_or_default(),
        sextants: has_sextants(caps),
        octants: caps.glyphs.octants == Some(true),
    }
}

/// The mode on the command line, unless it is `auto` or missing.
fn asked_mode(args: &ViewArgs) -> Option<Mode> {
    args.mode.and_then(|m| m.0)
}

/// Whether to use sextants: what the glyph test said, and without it yes, except on the classic Windows
/// console, whose fonts lack them.
pub(crate) fn has_sextants(caps: &Caps) -> bool {
    caps.glyphs
        .sextants
        .unwrap_or_else(|| !caps.terminal.contains("conhost"))
}

/// The files asked for.
fn outputs(args: &ViewArgs) -> Outputs<'_> {
    Outputs {
        snapshot: args.snapshot.as_deref(),
        text: args.text.as_deref(),
        ansi: args.ansi.as_deref(),
        size: args.size,
    }
}

/// `true` if files are asked for instead of the terminal.
fn wants_files(args: &ViewArgs) -> bool {
    outputs(args).wanted()
}

/// Writes the files asked for. `paint` fills a grid of the size asked for and gives the real picture that
/// goes over it, when the graphics it gets call for one.
fn save(
    args: &ViewArgs,
    caps: &Caps,
    paint: impl FnMut(Option<Graphics>, &mut CellGrid) -> Option<Picture>,
) -> io::Result<()> {
    let real = (asked_mode(args) == Some(Mode::Pixel))
        .then(|| graphics::for_file(caps))
        .flatten();
    outputs(args).save(real, paint)
}

/// What the terminal can do. When only files are asked for, the terminal is left alone.
fn terminal_caps(args: &ViewArgs) -> Caps {
    if wants_files(args) {
        caps::load_without_asking()
    } else {
        caps::load_or_detect()
    }
}

/// The real pictures of this terminal for the viewer: what it has, or, if pixel mode is asked for by
/// name, what it might have without saying.
fn viewer_graphics(args: &ViewArgs, caps: &Caps) -> Option<Graphics> {
    if asked_mode(args) == Some(Mode::Pixel) {
        graphics::insisted(caps.cell_pixels)
    } else {
        graphics::of_terminal()
    }
}

/// Pixel mode asked for by name where there are no real pictures: it is mosaic, and the note says why.
fn without_pictures(
    args: &ViewArgs,
    graphics: Option<Graphics>,
    settings: &mut Settings,
) -> Option<&'static str> {
    if asked_mode(args) != Some(Mode::Pixel) || graphics.is_some() {
        return None;
    }
    settings.mode = Mode::Mosaic;
    Some("no real pictures here")
}

/// Whether a file is shown as a picture: by its name, so that a damaged one is reported as such, or else
/// by what it holds.
fn is_picture(file: &std::path::Path) -> bool {
    let kind = file
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    matches!(
        kind.as_deref(),
        Some("png" | "apng" | "jpg" | "jpeg" | "gif" | "bmp" | "webp")
    ) || te_gfx::io::is_picture(file)
}

/// Runs the command.
pub fn run_view(args: &ViewArgs) -> io::Result<()> {
    if model::is_model(&args.file) {
        return model::run_model(args);
    }
    if !is_picture(&args.file) {
        let caps = terminal_caps(args);
        if probe::interrupted() {
            return Ok(());
        }
        return media::run_media(args, &caps, wants_files(args));
    }
    let frames = te_gfx::io::load_frames(&args.file).map_err(io::Error::other)?;
    let caps = terminal_caps(args);
    if probe::interrupted() {
        return Ok(());
    }
    let mut settings = settings_for(args, &caps, Mode::Mosaic);

    if wants_files(args) {
        let mut painter = Painter::default();
        return save(args, &caps, |graphics, grid| {
            painter.paint(&frames[0].image, settings, graphics, grid)
        });
    }

    let name = args
        .file
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let graphics = viewer_graphics(args, &caps);
    // Automatic: the real picture if the terminal can, unless colors of its own are asked for.
    if asked_mode(args).is_none() && args.colors.is_none() && graphics.is_some() {
        settings.mode = Mode::Pixel;
    }
    let note = without_pictures(args, graphics, &mut settings);
    let mut viewer = Viewer::new(name, frames, settings);
    viewer.graphics = graphics;
    viewer.note = note;
    let mut backend = CrosstermBackend::enter()?;
    let options = RunOptions {
        fps: 30,
        max_frames: None,
        max_duration: None,
    };
    run(&mut backend, &mut viewer, options)?;
    Ok(())
}

/// Cells that a text takes.
fn width_of(text: &str) -> usize {
    text.chars()
        .map(|c| usize::from(te_core::cell::char_width(c)))
        .sum()
}

/// The interactive viewer.
struct Viewer {
    name: String,
    frames: Vec<Frame>,
    current: usize,
    /// When the current frame of an animation started.
    since: Instant,
    paused: bool,
    settings: Settings,
    note: Option<&'static str>,
    painter: Painter,
    /// Real pictures on this terminal, if it can show them.
    graphics: Option<Graphics>,
    /// The last picture drawn, and what it was drawn from.
    cache: Option<Cache>,
}

/// What was drawn last.
struct Cache {
    frame: usize,
    settings: Settings,
    graphics: Option<Graphics>,
    cells: CellGrid,
    picture: Option<Picture>,
}

impl Viewer {
    fn new(name: String, frames: Vec<Frame>, settings: Settings) -> Self {
        Self {
            name,
            frames,
            current: 0,
            since: Instant::now(),
            paused: false,
            settings,
            note: None,
            painter: Painter::default(),
            graphics: None,
            cache: None,
        }
    }

    fn advance(&mut self) {
        if self.paused || self.frames.len() < 2 {
            return;
        }
        let elapsed = self.since.elapsed();
        let (frame, spent) = step(&self.frames, self.current, elapsed);
        self.current = frame;
        // Still behind after a whole turn: after a long stop, such as a frozen window, start over instead
        // of rushing to catch up.
        self.since = if elapsed - spent >= self.frames[frame].delay {
            Instant::now()
        } else {
            self.since + spent
        };
    }

    /// The status line: as much about the picture and its keys as fits in `cols`.
    fn status(&self, cols: u16) -> String {
        let s = &self.settings;
        let name = &self.name;
        let real = self.graphics.filter(|_| s.mode == Mode::Pixel);
        let (mode, details) = match real {
            Some(graphics) => {
                let mode = format!("pixel ({})", graphics.protocol.name());
                let details = format!("{mode} · dither {}", s.dither.name());
                (mode, details)
            }
            None => (
                s.mode.name().to_string(),
                format!(
                    "{} · {} colors · dither {}",
                    s.mode.name(),
                    s.colors.name(),
                    s.dither.name()
                ),
            ),
        };
        let (keys, short) = match self.note {
            Some(note) => (note, note),
            None if real.is_some() => ("1-8 mode · D dither · Q quit", "1-8 D · Q quit"),
            None if self.graphics.is_some() => (
                "1-8 mode · D dither · C colors · Q quit",
                "1-8 D C · Q quit",
            ),
            None => (
                "1-7 mode · D dither · C colors · Q quit",
                "1-7 D C · Q quit",
            ),
        };
        let last = self.note.unwrap_or("Q quit");
        let fits = |text: &String| width_of(text) <= usize::from(cols);
        [
            format!(" {name} · {details} · {keys} "),
            // The keys are shortened before what D and C change goes.
            format!(" {name} · {details} · {short} "),
            format!(" {name} · {mode} · {keys} "),
            format!(" {name} · {keys} "),
            format!(" {name} · {last} "),
        ]
        .into_iter()
        .find(fits)
        // A name as long as the screen: what says how to leave comes first.
        .unwrap_or_else(|| format!(" {last} · {name}"))
    }

    /// The setting after `current` in `all`, going around.
    fn next<T: PartialEq + Copy>(all: &[T], current: T) -> T {
        let i = all.iter().position(|&v| v == current).unwrap_or(0);
        all[(i + 1) % all.len()]
    }

    fn key(&mut self, key: Key) -> Control {
        self.note = None;
        match key {
            Key::Esc | Key::Char('q' | 'Q') => return Control::Quit,
            Key::Char(c @ '1'..='7') => {
                self.settings.mode = Mode::ALL[(c as usize) - ('1' as usize)];
            }
            Key::Char('8') => {
                if self.graphics.is_some() {
                    self.settings.mode = Mode::Pixel;
                } else {
                    self.note = Some("8: this terminal cannot show real pictures");
                }
            }
            Key::Char('d' | 'D') => {
                self.settings.dither = Self::next(&Dither::ALL, self.settings.dither);
            }
            Key::Char('c' | 'C') => {
                self.settings.colors = Self::next(&ColorDepth::ALL, self.settings.colors);
            }
            Key::Char(' ') => {
                self.paused = !self.paused;
                self.since = Instant::now();
            }
            _ => {}
        }
        Control::Continue
    }
}

impl App for Viewer {
    fn event(&mut self, event: &Event) -> Control {
        match event {
            Event::Key(k) if k.kind == KeyKind::Press && !k.ctrl && !k.alt => self.key(k.key),
            _ => Control::Continue,
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        // The size of a cell changes when the font does. A terminal that says it has no pictures keeps
        // those insisted on.
        self.graphics = info.graphics.or(self.graphics);
        self.advance();
        // The picture uses every row but the last, which is the status line.
        let size = (grid.cols(), grid.rows().saturating_sub(1));
        let stale = self.cache.as_ref().is_none_or(|cache| {
            (cache.frame, cache.settings, cache.graphics)
                != (self.current, self.settings, self.graphics)
                || (cache.cells.cols(), cache.cells.rows()) != size
        });
        if stale {
            let mut cells = CellGrid::new(size.0, size.1);
            let picture = self.painter.paint(
                &self.frames[self.current].image,
                self.settings,
                self.graphics,
                &mut cells,
            );
            self.cache = Some(Cache {
                frame: self.current,
                settings: self.settings,
                graphics: self.graphics,
                cells,
                picture,
            });
        }
        grid.clear();
        if let Some(cache) = &self.cache {
            for row in 0..cache.cells.rows() {
                for col in 0..cache.cells.cols() {
                    if let Some(&cell) = cache.cells.get(col, row) {
                        grid.set(col, row, cell);
                    }
                }
            }
        }
        let bar = Style {
            fg: Color::Indexed(15),
            bg: Color::Indexed(0),
            ..Style::default()
        };
        let status = self.status(grid.cols());
        grid.put_text(0, grid.rows().saturating_sub(1), &status, bar);
        Control::Continue
    }

    fn wants_pictures(&self) -> bool {
        true
    }

    fn picture(&mut self) -> Option<Picture> {
        self.cache.as_ref().and_then(|cache| cache.picture.clone())
    }
}

#[cfg(test)]
mod tests {
    use te_gfx::pixel::decode;
    use te_term::{HeadlessBackend, Protocol};

    use super::*;

    #[test]
    fn fast_animations_skip_frames_to_keep_their_speed() {
        let ms = Duration::from_millis;
        let frames: Vec<Frame> = (0..5)
            .map(|_| Frame {
                image: Framebuffer::new(1, 1),
                delay: ms(20),
            })
            .collect();
        assert_eq!(step(&frames, 0, ms(19)), (0, ms(0)));
        assert_eq!(step(&frames, 0, ms(20)), (1, ms(20)));
        // One redraw at 30 fps covers more than one 20 ms frame.
        assert_eq!(step(&frames, 1, ms(67)), (4, ms(60)));
        // Far behind: one turn at most.
        assert_eq!(step(&frames, 2, ms(1000)), (2, ms(100)));
    }

    #[test]
    fn a_slow_animation_advances() {
        let ms = Duration::from_millis;
        let frames: Vec<Frame> = (0..2)
            .map(|_| Frame {
                image: Framebuffer::new(1, 1),
                delay: ms(300),
            })
            .collect();
        let settings = Settings {
            mode: Mode::Half,
            colors: ColorDepth::TrueColor,
            dither: Dither::None,
            sextants: true,
            octants: false,
        };
        // Taken before the viewer starts its clock, so the first frame cannot seem to end early.
        let start = Instant::now();
        let mut viewer = Viewer::new("x.gif".into(), frames, settings);
        // Redrawn every few milliseconds, as the run loop does, until well past the first frame.
        while viewer.current == 0 && start.elapsed() < ms(2000) {
            viewer.advance();
            std::thread::sleep(ms(10));
        }
        assert_eq!(viewer.current, 1);
        assert!(start.elapsed() >= ms(300), "{:?}", start.elapsed());
        // After a long stop it starts over from where it gets, instead of racing.
        viewer.since = Instant::now() - ms(60_000);
        viewer.advance();
        assert!(viewer.since.elapsed() < ms(100));
    }

    #[test]
    fn pictures_keep_their_proportions() {
        // Square pixels: a square picture in a wide area uses the full height.
        assert_eq!(fit((100, 100), (200, 80), 1.0), (80, 80));
        // Pixels twice as tall as wide (ascii): twice as many across to look square.
        assert_eq!(fit((100, 100), (200, 40), 0.5), (80, 40));
        // A very wide picture is limited by the width.
        assert_eq!(fit((1000, 10), (200, 80), 1.0), (200, 2));
        assert_eq!(fit((10, 1000), (0, 0), 1.0), (0, 0));
    }

    #[test]
    fn every_mode_draws_the_picture_in_every_color_depth() {
        let mut image = Framebuffer::filled(30, 20, Rgba::rgb(200, 30, 30));
        image.rectfill(0, 0, 15, 20, Rgba::rgb(30, 30, 200));
        let mut painter = Painter::default();
        for mode in Mode::ALL {
            for colors in ColorDepth::ALL {
                for dither in Dither::ALL {
                    let settings = Settings {
                        mode,
                        colors,
                        dither,
                        sextants: true,
                        octants: true,
                    };
                    let mut grid = CellGrid::new(24, 9);
                    painter.paint(&image, settings, None, &mut grid);
                    let blank = CellGrid::new(24, 9);
                    assert_ne!(grid, blank, "{} {}", mode.name(), colors.name());
                    // Degenerate sizes must not panic.
                    painter.paint(&image, settings, None, &mut CellGrid::new(1, 1));
                    painter.paint(&image, settings, None, &mut CellGrid::new(5, 0));
                }
            }
        }
    }

    #[test]
    fn the_classic_console_gets_no_sextants_unless_its_font_passed_the_test() {
        let mut caps = Caps {
            terminal: "Windows console (conhost)".into(),
            ..Caps::default()
        };
        assert!(!has_sextants(&caps));
        caps.glyphs.sextants = Some(true);
        assert!(has_sextants(&caps));
        let mut caps = Caps {
            terminal: "Windows Terminal".into(),
            ..Caps::default()
        };
        assert!(has_sextants(&caps));
        caps.glyphs.sextants = Some(false);
        assert!(!has_sextants(&caps));
    }

    #[test]
    fn options_are_parsed() {
        assert_eq!(parse_size("120x40"), Ok((120, 40)));
        assert!(parse_size("120").is_err() && parse_size("0x4").is_err());
        assert_eq!(parse_mode("braille"), Ok(ModeArg(Some(Mode::Braille))));
        assert_eq!(parse_mode("pixel"), Ok(ModeArg(Some(Mode::Pixel))));
        assert_eq!(parse_mode("auto"), Ok(ModeArg(None)));
        assert!(parse_mode("sixel").unwrap_err().contains("pixel"));
        assert_eq!(parse_colors("256"), Ok(ColorDepth::Palette256));
        assert_eq!(parse_dither("fs"), Ok(Dither::FloydSteinberg));
    }

    #[test]
    fn keys_change_the_settings() {
        let settings = Settings {
            mode: Mode::Mosaic,
            colors: ColorDepth::TrueColor,
            dither: Dither::None,
            sextants: true,
            octants: false,
        };
        let mut viewer = Viewer::new("x.png".into(), Vec::new(), settings);
        assert_eq!(viewer.key(Key::Char('2')), Control::Continue);
        assert_eq!(viewer.settings.mode, Mode::Half);
        viewer.key(Key::Char('d'));
        viewer.key(Key::Char('c'));
        assert_eq!(viewer.settings.dither, Dither::Bayer4);
        assert_eq!(viewer.settings.colors, ColorDepth::Palette256);
        viewer.key(Key::Char('8'));
        assert!(viewer.status(200).contains("cannot show real pictures"));
        assert_eq!(viewer.settings.mode, Mode::Half);
        viewer.graphics = Some(test_graphics(Protocol::Sixel));
        viewer.key(Key::Char('8'));
        assert_eq!(viewer.settings.mode, Mode::Pixel);
        assert!(
            viewer.status(200).contains("pixel (sixel)"),
            "{}",
            viewer.status(200)
        );
        // The way out stays on screen in a narrow terminal, however long the name of the file.
        for name in ["x.png", &format!("{}.png", "holiday".repeat(12))] {
            viewer.name = name.to_string();
            for graphics in [viewer.graphics, None] {
                viewer.graphics = graphics;
                for cols in [40, 60, 80, 120, 200] {
                    let status = viewer.status(cols);
                    let shown: String = status.chars().take(usize::from(cols)).collect();
                    assert!(shown.contains("Q quit"), "{cols}: {status}");
                }
            }
        }
        // Wide letters take two cells each.
        viewer.name = format!("{}.png", "写真".repeat(14));
        for graphics in [viewer.graphics, None] {
            viewer.graphics = graphics;
            for cols in [60, 80, 120] {
                let mut grid = CellGrid::new(cols, 1);
                grid.put_text(0, 0, &viewer.status(cols), Style::default());
                let shown: String = grid.cells().iter().map(|c| c.ch).collect();
                assert!(shown.contains("Q quit"), "{cols}: {shown}");
            }
        }
        assert_eq!(viewer.key(Key::Char('q')), Control::Quit);
    }

    #[test]
    fn eighty_columns_still_say_what_the_colors_and_the_dither_are() {
        let settings = Settings {
            mode: Mode::Quadrant,
            colors: ColorDepth::TrueColor,
            dither: Dither::Bayer8,
            sextants: true,
            octants: false,
        };
        let viewer = Viewer::new("pic.png".into(), Vec::new(), settings);
        let status = viewer.status(80);
        for part in ["truecolor colors", "dither bayer8", "D C", "Q quit"] {
            assert!(status.contains(part), "{status}");
        }
        assert!(width_of(&status) <= 80, "{status}");
    }

    fn test_graphics(protocol: Protocol) -> Graphics {
        Graphics {
            protocol,
            cell: (10, 20),
            colors: 256,
            max_size: None,
        }
    }

    fn read(picture: &Picture) -> Framebuffer {
        match picture.protocol {
            Protocol::Sixel => decode::sixel(&picture.data).unwrap(),
            Protocol::Kitty => decode::kitty(&picture.data).unwrap().0,
            Protocol::Iterm2 => decode::iterm2(&picture.data).unwrap().0,
        }
    }

    #[test]
    fn the_real_picture_is_centered_and_keeps_its_proportions() {
        // A square picture, red on the left and blue on the right, in 30 x 10 cells of 10 x 20.
        let mut image = Framebuffer::filled(100, 100, Rgba::rgb(0, 0, 255));
        image.rectfill(0, 0, 50, 100, Rgba::rgb(255, 0, 0));
        let settings = Settings {
            mode: Mode::Pixel,
            colors: ColorDepth::TrueColor,
            dither: Dither::None,
            sextants: true,
            octants: false,
        };
        for protocol in Protocol::ALL {
            let mut grid = CellGrid::new(30, 10);
            let graphics = Some(test_graphics(protocol));
            let picture = Painter::default()
                .paint(&image, settings, graphics, &mut grid)
                .unwrap();
            // Sixel stops at whole bands of 6 rows: 198 pixels, so the picture is 198 x 198.
            assert_eq!(
                (picture.col, picture.row, picture.cols, picture.rows),
                (5, 0, 20, 10)
            );
            let shown = read(&picture);
            let height = if protocol == Protocol::Sixel {
                198
            } else {
                200
            };
            assert_eq!((shown.width(), shown.height()), (200, height));
            assert_eq!(shown.get(20, 100), Some(Rgba::rgb(255, 0, 0)));
            assert_eq!(shown.get(180, 100), Some(Rgba::rgb(0, 0, 255)));
            // Blank cells under the picture, black ones around it.
            assert_eq!(grid.get(5, 0), Some(&Default::default()));
            assert_eq!(grid.get(24, 9), Some(&Default::default()));
            assert_eq!(grid.get(4, 0).unwrap().style.bg, Color::Rgb(0, 0, 0));
            assert_eq!(grid.get(25, 9).unwrap().style.bg, Color::Rgb(0, 0, 0));
        }
        // Without graphics, pixel mode is drawn with characters.
        let mut grid = CellGrid::new(30, 10);
        let picture = Painter::default().paint(&image, settings, None, &mut grid);
        assert!(picture.is_none());
        assert_eq!(grid.get(8, 5).unwrap().style.bg, Color::Rgb(255, 0, 0));
        // Degenerate areas give no picture and do not panic.
        for (cols, rows) in [(0, 3), (3, 0), (1, 1)] {
            let graphics = Some(test_graphics(Protocol::Sixel));
            Painter::default().paint(&image, settings, graphics, &mut CellGrid::new(cols, rows));
        }
    }

    #[test]
    fn the_viewer_shows_a_real_picture_and_goes_back_to_characters() {
        let settings = Settings {
            mode: Mode::Pixel,
            colors: ColorDepth::TrueColor,
            dither: Dither::None,
            sextants: true,
            octants: false,
        };
        let image = Framebuffer::filled(40, 40, Rgba::rgb(0, 255, 0));
        let frames = vec![Frame {
            image,
            delay: Duration::ZERO,
        }];
        let mut viewer = Viewer::new("x.png".into(), frames, settings);
        let mut backend = HeadlessBackend::new(60, 20);
        backend.set_graphics(Some(test_graphics(Protocol::Kitty)));
        let options = RunOptions {
            fps: 0,
            max_frames: Some(3),
            max_duration: None,
        };
        run(&mut backend, &mut viewer, options).unwrap();
        assert_eq!(backend.pictures(), 1);
        assert!(backend.picture().is_some());
        // Back to characters: there is no picture to show, and the run loop removes the old one.
        viewer.key(Key::Char('2'));
        run(&mut backend, &mut viewer, options).unwrap();
        assert!(App::picture(&mut viewer).is_none());
        assert_eq!(backend.pictures(), 1);
    }
}
