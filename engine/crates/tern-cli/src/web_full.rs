//! `tern web --full`: Edge, Chrome or Chromium without a window, shown in the terminal (ADR 023), or a
//! page of it rendered to files.

use std::io;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use te_chrome::{FullBrowser, Options, Outcome, PictureArea};
use te_gfx::Framebuffer;
use te_gfx::dither::Dither;
use te_gfx::encode::Mode;
use te_gfx::raster;
use te_term::cell::{CellGrid, Style};
use te_term::{
    App, Backend, Control, CrosstermBackend, Event, FrameInfo, Graphics, Picture, Protocol,
    RunOptions, caps, diff, probe, run,
};

use crate::output::{Outputs, default_colors};
use crate::view::{has_sextants, real_picture};
use crate::web::{WebArgs, report};

/// Longest wait for a page rendered to files.
const DEADLINE: Duration = Duration::from_secs(30);

/// What the user wrote, as an address for the full browser, which has no start page of its own.
fn resolve(text: &str) -> Result<String, String> {
    te_web::typed_address(text).map(|address| match address.as_str() {
        "about:home" => "about:blank".to_string(),
        _ => address,
    })
}

/// The browser as an application of the terminal.
struct Full {
    browser: FullBrowser,
    /// Real pictures are used where the terminal has them.
    pictures: bool,
    /// The last real picture and what it was made from, so that it is encoded once.
    drawn: Option<(Drawn, CellGrid, Picture)>,
    showing: bool,
}

type Drawn = (Arc<Framebuffer>, (u16, u16, u16, u16), Graphics);

impl Full {
    fn new(browser: FullBrowser, pictures: bool) -> Full {
        Full {
            browser,
            pictures,
            drawn: None,
            showing: false,
        }
    }

    /// Draws the browser on `grid`, with the page as a real picture where `graphics` shows them.
    fn paint(&mut self, graphics: Option<Graphics>, grid: &mut CellGrid) {
        self.browser.set_pictures(graphics.map(|g| g.cell));
        self.showing = false;
        if let Some(area) = self.browser.draw(grid)
            && let Some(graphics) = graphics
        {
            self.place(area, graphics, grid);
        }
        let place = self
            .drawn
            .as_ref()
            .filter(|_| self.showing)
            .map(|(_, _, p)| (p.col, p.row, p.cols, p.rows));
        self.browser.set_picture_place(place);
    }

    /// Puts the real picture of the page over its area.
    fn place(&mut self, area: PictureArea, graphics: Graphics, grid: &mut CellGrid) {
        let place = (area.col, area.row, area.cols, area.rows);
        let key = (area.image, place, graphics);
        let same = self.drawn.as_ref().is_some_and(|(drawn, ..)| {
            Arc::ptr_eq(&drawn.0, &key.0) && drawn.1 == key.1 && drawn.2 == key.2
        });
        if !same {
            let mut cells = CellGrid::new(area.cols, area.rows);
            let picture = real_picture(&key.0, Dither::default(), graphics, &mut cells);
            self.drawn = picture.map(|mut picture| {
                picture.col += area.col;
                picture.row += area.row;
                (key, cells, picture)
            });
        }
        let Some((_, cells, _)) = &self.drawn else {
            return;
        };
        for row in 0..cells.rows() {
            for col in 0..cells.cols() {
                if let Some(&cell) = cells.get(col, row) {
                    grid.set(area.col + col, area.row + row, cell);
                }
            }
        }
        self.showing = true;
    }
}

impl App for Full {
    fn event(&mut self, event: &Event) -> Control {
        match self.browser.handle(event) {
            Outcome::Quit => Control::Quit,
            Outcome::Used | Outcome::Ignored => Control::Continue,
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        self.paint(info.graphics.filter(|_| self.pictures), grid);
        if self.browser.is_closed() {
            Control::Quit
        } else {
            Control::Continue
        }
    }

    fn wants_pictures(&self) -> bool {
        self.pictures
    }

    fn picture(&mut self) -> Option<Picture> {
        self.drawn
            .as_ref()
            .filter(|_| self.showing)
            .map(|(_, _, picture)| picture.clone())
    }
}

/// Runs the command.
pub(crate) fn show(args: &WebArgs) -> io::Result<ExitCode> {
    let shown = browse(args);
    // A signal that is ending the program ends the browser too, which looks like a failure from here.
    te_term::wait_if_ending();
    shown
}

fn browse(args: &WebArgs) -> io::Result<ExitCode> {
    let outputs = Outputs {
        snapshot: args.snapshot.as_deref(),
        text: args.text.as_deref(),
        ansi: args.ansi.as_deref(),
        size: args.size,
    };
    // Said before a browser is started for nothing.
    let address = match args.url.as_deref().map(resolve) {
        Some(Err(why)) => {
            report(&why);
            return Ok(ExitCode::FAILURE);
        }
        Some(Ok(address)) if address != "about:blank" => Some(address),
        _ => None,
    };
    let Some(program) = args.browser.clone().or_else(te_chrome::find) else {
        report(
            "no Edge, Chrome or Chromium is installed in the usual places; name one with --browser and \
             the full path of its program",
        );
        return Ok(ExitCode::FAILURE);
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
    // A signal runs no destructor: the browser and its profile are still to be removed.
    te_term::on_ending_signal(te_chrome::end_all)?;

    let mut options = Options::new(program, resolve);
    options.colors = args.colors.unwrap_or_else(|| default_colors(&caps));
    options.mode = match args.mode {
        Some(mode) if mode != Mode::Pixel => mode,
        _ => Mode::Mosaic,
    };
    options.sextants = has_sextants(&caps);
    options.octants = caps.glyphs.octants == Some(true);
    options.mute = args.mute;
    options.sharp_text = !args.no_sharp_text;
    let pictures = matches!(args.mode, None | Some(Mode::Pixel));

    if outputs.wanted() {
        // Files hold characters, unless a real picture is asked for: then as a Sixel terminal gets it.
        let real = (args.mode == Some(Mode::Pixel)).then_some(Graphics {
            protocol: Protocol::Sixel,
            cell: (raster::CELL_WIDTH as u16, raster::CELL_HEIGHT as u16),
            colors: 256,
            max_size: None,
        });
        let mut browser = FullBrowser::launch(options, args.size.0, args.size.1)?;
        browser.set_pictures(real.map(|g| g.cell));
        if let Some(address) = &address {
            browser.open(address);
        }
        let loaded = browser.settle(DEADLINE);
        if !loaded {
            report("the page took too long");
        }
        let failed = browser
            .is_crashed()
            .then(|| "the page crashed".to_string())
            .or_else(|| browser.message().map(str::to_string));
        let mut app = Full::new(browser, false);
        outputs.save(real, |graphics, grid| {
            app.paint(graphics, grid);
            app.picture()
        })?;
        return Ok(match failed {
            Some(why) => {
                report(&why);
                ExitCode::FAILURE
            }
            None if loaded => ExitCode::SUCCESS,
            None => ExitCode::FAILURE,
        });
    }

    let mut backend = CrosstermBackend::enter()?;
    let size = backend.size();
    // Starting a browser takes a moment.
    let mut starting = CellGrid::new(size.0, size.1);
    starting.put_text(1, 0, "Starting the browser…", Style::default());
    let mut bytes = Vec::new();
    diff::encode(None, &starting, &mut bytes);
    backend.present(bytes)?;
    // Asked before the first page, so that its size does not change while it loads.
    let graphics = pictures.then(|| backend.graphics()).flatten();
    // Ctrl+C works while the browser starts. What else arrives meanwhile is for it afterwards.
    let mut early = Vec::new();
    let launched = FullBrowser::launch_unless(options, size.0, size.1, &mut || {
        while let Ok(Some(event)) = backend.poll_event(Duration::ZERO) {
            if matches!(&event, Event::Key(key) if key.is_ctrl_c()) {
                return true;
            }
            early.push(event);
        }
        false
    });
    let mut browser = match launched {
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(ExitCode::SUCCESS),
        launched => launched?,
    };
    browser.set_pictures(graphics.map(|g| g.cell));
    match &address {
        Some(address) => browser.open(address),
        None => browser.edit_address(),
    }
    for event in &early {
        if browser.handle(event) == Outcome::Quit {
            return Ok(ExitCode::SUCCESS);
        }
    }
    let options = RunOptions {
        fps: 30,
        max_frames: None,
        max_duration: None,
    };
    let mut app = Full::new(browser, pictures);
    let ran = run(&mut backend, &mut app, options);
    // The terminal is given back before the browser is waited for.
    drop(backend);
    ran?;
    if app.browser.is_closed() {
        report("the browser ended");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}
