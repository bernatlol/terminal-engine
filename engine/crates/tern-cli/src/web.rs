//! `tern web`: the light browser in the terminal, or a page rendered to files. With `--full` it is the
//! browser of `web_full.rs`.

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use te_gfx::Framebuffer;
use te_gfx::dither::Dither;
use te_gfx::encode::{ColorDepth, Mode};
use te_term::cell::CellGrid;
use te_term::{
    App, Control, CrosstermBackend, Event, FrameInfo, Graphics, Picture, RunOptions, caps, probe,
    run,
};
use te_web::{Browser, Config, Outcome, PictureView};

use crate::output::{Outputs, default_colors, parse_colors, parse_size};
use crate::view::{has_sextants, real_picture};

/// Longest wait for a page rendered to files.
const DEADLINE: Duration = Duration::from_secs(60);

/// Arguments of `tern web`.
#[derive(clap::Args)]
pub struct WebArgs {
    /// Address, file or words to search [default: the start page, or with --full an empty one]
    pub(crate) url: Option<String>,
    /// Use Edge, Chrome or Chromium without a window: pages run their scripts and play videos. It can
    /// reach the local network, and keeps nothing: each run has an empty profile
    #[arg(long)]
    pub(crate) full: bool,
    /// The browser for --full, as the full path of its program [default: the one installed]
    #[arg(long, value_name = "PATH", requires = "full")]
    pub(crate) browser: Option<PathBuf>,
    /// With --full, silence the pages
    #[arg(long, requires = "full")]
    pub(crate) mute: bool,
    /// With --full and a page drawn with characters, do not write its words over the picture
    #[arg(long, requires = "full")]
    pub(crate) no_sharp_text: bool,
    /// Show only the main text of pages, without their styles
    #[arg(long, conflicts_with = "full")]
    reader: bool,
    /// Characters pictures are drawn with: ascii, half, quadrant, sextant, braille, octant or mosaic
    /// [default: mosaic]. With --full also pixel, a real picture, which is the default where the
    /// terminal can show one
    #[arg(long, value_parser = parse_mode)]
    pub(crate) mode: Option<Mode>,
    /// Colors: truecolor, 256, 16 or mono [default: what the terminal supports]
    #[arg(long, value_parser = parse_colors)]
    pub(crate) colors: Option<ColorDepth>,
    /// Do not load pictures
    #[arg(long, conflicts_with = "full")]
    no_images: bool,
    /// Keep nothing: no history, bookmarks or cookies are read or written
    #[arg(long)]
    private: bool,
    /// Save what would be shown as a PNG picture, without using the terminal
    #[arg(long, value_name = "FILE")]
    pub(crate) snapshot: Option<PathBuf>,
    /// Save the characters (no colors) to a text file, without using the terminal
    #[arg(long, value_name = "FILE")]
    pub(crate) text: Option<PathBuf>,
    /// Save the screen as colored text (ANSI), without using the terminal
    #[arg(long, value_name = "FILE")]
    pub(crate) ansi: Option<PathBuf>,
    /// Size in cells for --snapshot, --text and --ansi
    #[arg(long, value_name = "COLSxROWS", value_parser = parse_size, default_value = "120x40")]
    pub(crate) size: (u16, u16),
    /// Rows of the page to skip, for --snapshot, --text and --ansi
    #[arg(
        long,
        value_name = "ROWS",
        default_value_t = 0,
        conflicts_with = "full"
    )]
    scroll: u32,
}

fn parse_mode(text: &str) -> Result<Mode, String> {
    Mode::from_name(text).ok_or_else(mode_names)
}

fn mode_names() -> String {
    let names: Vec<&str> = Mode::ALL.iter().map(|m| m.name()).collect();
    format!("choose one of {}", names.join(", "))
}

/// Where bookmarks, history and cookies are kept: `~/.tern/web`.
fn data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".tern").join("web"))
}

/// What a real picture was made from.
type Drawn = (Arc<Framebuffer>, (u16, u16, u16, u16), Graphics);

/// The browser as an application of the terminal.
struct Web {
    browser: Browser,
    /// The last real picture, so that it is encoded once.
    drawn: Option<(Drawn, CellGrid, Picture)>,
    showing: bool,
}

impl Web {
    fn new(browser: Browser) -> Web {
        Web {
            browser,
            drawn: None,
            showing: false,
        }
    }

    /// Puts the real picture of `view` over the page area.
    fn place(&mut self, view: PictureView, graphics: Graphics, grid: &mut CellGrid) {
        let key = (
            view.image,
            (view.col, view.row, view.cols, view.rows),
            graphics,
        );
        let same = self.drawn.as_ref().is_some_and(|(drawn, ..)| {
            Arc::ptr_eq(&drawn.0, &key.0) && drawn.1 == key.1 && drawn.2 == key.2
        });
        if !same {
            let mut cells = CellGrid::new(view.cols, view.rows);
            let picture = real_picture(&key.0, Dither::default(), graphics, &mut cells);
            self.drawn = picture.map(|mut picture| {
                picture.col += view.col;
                picture.row += view.row;
                (key, cells, picture)
            });
        }
        let Some((_, cells, _)) = &self.drawn else {
            return;
        };
        for row in 0..cells.rows() {
            for col in 0..cells.cols() {
                if let Some(&cell) = cells.get(col, row) {
                    grid.set(view.col + col, view.row + row, cell);
                }
            }
        }
        self.showing = true;
    }
}

impl App for Web {
    fn event(&mut self, event: &Event) -> Control {
        match self.browser.handle(event) {
            Outcome::Quit => Control::Quit,
            Outcome::Used | Outcome::Ignored => Control::Continue,
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        self.browser.draw(grid);
        self.showing = false;
        if let Some(graphics) = info.graphics
            && let Some(view) = self.browser.picture()
        {
            self.place(view, graphics, grid);
        }
        Control::Continue
    }

    fn wants_pictures(&self) -> bool {
        true
    }

    fn picture(&mut self) -> Option<Picture> {
        self.drawn
            .as_ref()
            .filter(|_| self.showing)
            .map(|(_, _, picture)| picture.clone())
    }
}

/// An error message for the terminal: nothing in it can move the cursor.
pub(crate) fn report(message: &str) {
    let clean: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    // Nothing to do if even that fails.
    let _ = writeln!(io::stderr(), "error: {clean}");
}

fn show(args: &WebArgs) -> io::Result<ExitCode> {
    if args.mode == Some(Mode::Pixel) {
        report(&format!("pixel is only for --full: {}", mode_names()));
        return Ok(ExitCode::FAILURE);
    }
    let outputs = Outputs {
        snapshot: args.snapshot.as_deref(),
        text: args.text.as_deref(),
        ansi: args.ansi.as_deref(),
        size: args.size,
    };
    // Files are rendered without touching the terminal.
    let caps = if outputs.wanted() {
        caps::load_without_asking()
    } else {
        caps::load_or_detect()
    };
    if probe::interrupted() {
        return Ok(ExitCode::SUCCESS);
    }
    // Rendering to files leaves nothing behind.
    let keeps = !args.private && !outputs.wanted();
    let mut browser = Browser::new(Config {
        depth: args.colors.unwrap_or_else(|| default_colors(&caps)),
        images: !args.no_images,
        mode: args.mode.unwrap_or(Mode::Mosaic),
        sextants: has_sextants(&caps),
        octants: caps.glyphs.octants == Some(true),
        data_dir: keeps.then(data_dir).flatten(),
        ..Config::default()
    });
    browser.set_reader(args.reader);
    let url = args.url.as_deref().unwrap_or("about:home");

    if outputs.wanted() {
        browser.set_size(args.size.0, args.size.1);
        browser.open(url);
        if !browser.wait_idle(DEADLINE) {
            report("the page took too long");
            return Ok(ExitCode::FAILURE);
        }
        browser.scroll_to(args.scroll);
        // The pictures of the rows now in view.
        if !browser.wait_idle(DEADLINE) {
            report("the pictures took too long");
        }
        outputs.save(None, |_, grid| {
            browser.draw(grid);
            None
        })?;
        return Ok(match browser.error() {
            Some(why) => {
                report(why);
                ExitCode::FAILURE
            }
            None => ExitCode::SUCCESS,
        });
    }

    let mut backend = CrosstermBackend::enter()?;
    let size = te_term::Backend::size(&backend);
    browser.set_size(size.0, size.1);
    browser.open(url);
    let options = RunOptions {
        fps: 30,
        max_frames: None,
        max_duration: None,
    };
    run(&mut backend, &mut Web::new(browser), options)?;
    Ok(ExitCode::SUCCESS)
}

/// Runs the command.
pub fn run_web(args: &WebArgs) -> ExitCode {
    let shown = if args.full {
        crate::web_full::show(args)
    } else {
        show(args)
    };
    match shown {
        Ok(code) => code,
        Err(e) => {
            report(&e.to_string());
            ExitCode::FAILURE
        }
    }
}
