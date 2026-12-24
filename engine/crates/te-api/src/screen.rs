//! `te.screen`, `te.caps`, the drawing mode and composing a frame (`docs/API.md` §2).

use std::sync::Arc;

use te_gfx::Rgba;
use te_gfx::color::Palette;
use te_gfx::dither::Dither;
use te_gfx::encode::{ColorDepth, EncodeOptions, Mode};
use te_scene::{Composer, Screen};
use te_term::caps::{Caps, Glyphs};
use te_term::{CellGrid, Graphics, Picture};

use crate::config::{CliOptions, ColorChoice, HEADLESS_SIZE, ModeChoice, RunConfig, check_size};
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::project::Project;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.screen", Group::Base),
    ("te.screen.width", Group::Base),
    ("te.screen.height", Group::Base),
    ("te.screen.cols", Group::Base),
    ("te.screen.rows", Group::Base),
    ("te.screen.mode", Group::Base),
    ("te.screen.set_mode", Group::Base),
    ("te.screen.pixel_aspect", Group::Base),
    ("te.screen.colors", Group::Base),
    ("te.screen.dither", Group::Base),
    ("te.screen.palette", Group::Base),
    ("te.caps", Group::Base),
    ("te.caps.sixel", Group::Base),
    ("te.caps.kitty", Group::Base),
    ("te.caps.truecolor", Group::Base),
    ("te.caps.key_release", Group::Base),
    ("te.caps.glyphs", Group::Base),
];

/// The screen of a run.
pub(crate) struct State {
    /// The canvas, and the text of the frame being composed.
    pub screen: Screen,
    composer: Composer,
    mode: ModeChoice,
    colors: ColorChoice,
    /// What the script chose with `set_mode` or `.colors`, which a window that asks for nothing in
    /// particular keeps.
    chosen_mode: Option<ModeChoice>,
    chosen_colors: Option<ColorChoice>,
    /// Real pictures on the terminal, if it has them.
    graphics: Option<Graphics>,
    /// A virtual screen of this many cells, centered in the terminal.
    size: Option<(u16, u16)>,
    /// The terminal's cells.
    terminal: (u16, u16),
    /// Where the screen starts in the terminal.
    offset: (u16, u16),
    pub caps: Caps,
    /// The virtual screen's grid, when it is not the whole terminal.
    inner: CellGrid,
}

/// The terminal of a headless run: every glyph but octants, truecolor and key releases, whatever the
/// machine, so that its pictures are the same everywhere.
pub fn headless_caps() -> Caps {
    Caps {
        terminal: "headless".to_string(),
        truecolor: true,
        color256: true,
        key_release: true,
        glyphs: Glyphs {
            quadrants: Some(true),
            sextants: Some(true),
            braille: Some(true),
            octants: Some(false),
        },
        ..Caps::default()
    }
}

/// The mode to draw with: `"auto"` is `"half"`, two exact colors per cell on any terminal. A mode whose
/// glyphs the glyph test found missing gives way to the next one that looks most like it.
pub fn resolve_mode(choice: ModeChoice, caps: &Caps) -> Mode {
    let ModeChoice::Fixed(mut mode) = choice else {
        return Mode::Half;
    };
    loop {
        let (set, next) = match mode {
            Mode::Octant => (caps.glyphs.octants, Mode::Sextant),
            Mode::Sextant => (caps.glyphs.sextants, Mode::Quadrant),
            Mode::Quadrant => (caps.glyphs.quadrants, Mode::Half),
            Mode::Braille => (caps.glyphs.braille, Mode::Half),
            Mode::Ascii | Mode::Half | Mode::Mosaic | Mode::Pixel => return mode,
        };
        if set != Some(false) {
            return mode;
        }
        mode = next;
    }
}

fn resolve_colors(choice: ColorChoice, caps: &Caps) -> ColorDepth {
    match choice {
        ColorChoice::Fixed(depth) => depth,
        ColorChoice::Auto if caps.truecolor => ColorDepth::TrueColor,
        ColorChoice::Auto if caps.color256 => ColorDepth::Palette256,
        ColorChoice::Auto => ColorDepth::Ansi16,
    }
}

impl State {
    /// The screen before any window: of the size asked for, or the terminal's, so that a script can
    /// read it.
    pub(crate) fn new(project: &Project, options: &CliOptions) -> Self {
        let headless = options.headless;
        // A size out of range is refused when a window opens; no screen is made of it before.
        let size = options
            .size
            .or(project.manifest.size)
            .filter(|&(cols, rows)| check_size(i64::from(cols), i64::from(rows)).is_ok());
        let terminal = size
            .or_else(|| (!headless).then(te_term::doctor::terminal_size).flatten())
            .unwrap_or(if headless { HEADLESS_SIZE } else { (80, 24) });
        let caps = headless_caps();
        let mode = options.mode.or(project.manifest.mode).unwrap_or_default();
        let colors = options
            .colors
            .or(project.manifest.colors)
            .unwrap_or_default();
        let mut state = State {
            screen: Screen::new(resolve_mode(mode, &caps)),
            composer: Composer::new(EncodeOptions::default()),
            mode,
            colors,
            chosen_mode: None,
            chosen_colors: None,
            graphics: None,
            size,
            terminal,
            offset: (0, 0),
            caps,
            inner: CellGrid::new(0, 0),
        };
        state.apply_options();
        state.fit(terminal.0, terminal.1, None);
        state
    }

    fn apply_options(&mut self) {
        let options = &mut self.composer.options;
        options.colors = resolve_colors(self.colors, &self.caps);
        options.mosaic_sextants = self
            .caps
            .glyphs
            .sextants
            .unwrap_or_else(|| !self.caps.terminal.contains("conhost"));
        options.mosaic_octants = self.caps.glyphs.octants == Some(true);
    }

    /// Sets up the screen of a window: what was asked for and what the terminal can do.
    pub(crate) fn open(&mut self, config: &RunConfig, caps: Caps, graphics: Option<Graphics>) {
        self.caps = caps;
        self.mode = match config.mode {
            ModeChoice::Auto => self.chosen_mode.unwrap_or_default(),
            fixed => fixed,
        };
        self.colors = match config.colors {
            ColorChoice::Auto => self.chosen_colors.unwrap_or_default(),
            fixed => fixed,
        };
        self.size = config.size;
        self.graphics = graphics;
        self.screen.set_mode(resolve_mode(self.mode, &self.caps));
        self.apply_options();
    }

    /// Fits the screen to a terminal of `cols` x `rows`, keeping the text already written. Gives the
    /// new size in cells if it changed.
    pub(crate) fn fit(
        &mut self,
        cols: u16,
        rows: u16,
        graphics: Option<Graphics>,
    ) -> Option<(u16, u16)> {
        self.terminal = (cols, rows);
        self.graphics = graphics;
        let (w, h) = self.size.unwrap_or((cols, rows));
        // A real picture cannot be cut: a screen that does not fit is drawn with characters.
        let fits = w <= cols && h <= rows;
        self.screen.set_graphics(self.graphics.filter(|_| fits));
        self.offset = (cols.saturating_sub(w) / 2, rows.saturating_sub(h) / 2);
        let changed = (w, h) != (self.screen.cols(), self.screen.rows());
        self.screen.fit(w, h);
        changed.then_some((w, h))
    }

    /// What the terminal supports, as the window was opened with.
    pub(crate) fn caps(&self) -> Caps {
        self.caps.clone()
    }

    /// The real pictures that the terminal can show.
    pub(crate) fn graphics(&self) -> Option<Graphics> {
        self.graphics
    }

    /// Where the screen starts in the terminal.
    pub(crate) fn offset(&self) -> (u16, u16) {
        self.offset
    }

    /// Fills the terminal's grid with the screen.
    pub(crate) fn compose(&mut self, grid: &mut CellGrid) {
        let (cols, rows) = (self.screen.cols(), self.screen.rows());
        if (cols, rows) == (grid.cols(), grid.rows()) {
            self.composer.compose(&self.screen, grid);
            return;
        }
        if (self.inner.cols(), self.inner.rows()) != (cols, rows) {
            self.inner.resize(cols, rows);
        }
        self.composer.compose(&self.screen, &mut self.inner);
        grid.clear();
        let (left, top) = self.offset;
        for row in 0..rows {
            for col in 0..cols {
                if let Some(&cell) = self.inner.get(col, row) {
                    grid.set(col.saturating_add(left), row.saturating_add(top), cell);
                }
            }
        }
    }

    /// The real picture of the frame just composed, placed in the terminal.
    pub(crate) fn picture(&self) -> Option<Picture> {
        let mut picture = self.composer.picture()?;
        picture.col += self.offset.0;
        picture.row += self.offset.1;
        Some(picture)
    }

    /// Whether pictures made of characters can use sextants and octants.
    pub(crate) fn caps_of_mosaic(&self) -> (bool, bool) {
        let options = &self.composer.options;
        (options.mosaic_sextants, options.mosaic_octants)
    }

    /// The depth of the colors in use.
    pub(crate) fn depth(&self) -> ColorDepth {
        self.composer.options.colors
    }
}

/// `te.screen.width`, in pixels.
pub fn width(shared: &Shared) -> u32 {
    shared.with(|e| e.screen.screen.width())
}

/// `te.screen.height`, in pixels.
pub fn height(shared: &Shared) -> u32 {
    shared.with(|e| e.screen.screen.height())
}

/// `te.screen.cols`.
pub fn cols(shared: &Shared) -> u16 {
    shared.with(|e| e.screen.screen.cols())
}

/// `te.screen.rows`.
pub fn rows(shared: &Shared) -> u16 {
    shared.with(|e| e.screen.screen.rows())
}

/// `te.screen.mode`: the mode really used.
pub fn mode(shared: &Shared) -> &'static str {
    shared.with(|e| e.screen.screen.mode().name())
}

/// `te.screen.set_mode(m)`: the canvas starts black in the new mode.
pub fn set_mode(shared: &Shared, name: &str) -> ApiResult<()> {
    let choice = ModeChoice::parse(name)?;
    shared.with(|e| {
        let screen = &mut e.screen;
        screen.mode = choice;
        screen.chosen_mode = Some(choice);
        screen.screen.set_mode(resolve_mode(choice, &screen.caps));
        screen.screen.canvas.clear(Rgba::BLACK);
    });
    Ok(())
}

/// `te.screen.pixel_aspect`: width divided by height of a pixel.
pub fn pixel_aspect(shared: &Shared) -> f64 {
    shared.with(|e| f64::from(e.screen.screen.pixel_aspect()))
}

/// `te.screen.colors`.
pub fn colors(shared: &Shared) -> &'static str {
    shared.with(|e| e.screen.depth().name())
}

/// `te.screen.colors = ...`.
pub fn set_colors(shared: &Shared, name: &str) -> ApiResult<()> {
    let choice = ColorChoice::parse(name)?;
    shared.with(|e| {
        e.screen.colors = choice;
        e.screen.chosen_colors = Some(choice);
        e.screen.apply_options();
    });
    Ok(())
}

/// `te.screen.dither`.
pub fn dither(shared: &Shared) -> &'static str {
    shared.with(|e| e.screen.composer.options.dither.name())
}

/// `te.screen.dither = ...`: `"none"`, `"bayer4"`, `"bayer8"` or `"fs"`.
pub fn set_dither(shared: &Shared, name: &str) -> ApiResult<()> {
    let dither = [
        Dither::None,
        Dither::Bayer4,
        Dither::Bayer8,
        Dither::FloydSteinberg,
    ]
    .into_iter()
    .find(|d| d.name() == name)
    .ok_or_else(|| {
        ApiError::value(format!(
            "dither must be \"none\", \"bayer4\", \"bayer8\" or \"fs\", not {name:?}"
        ))
    })?;
    shared.with(|e| e.screen.composer.options.dither = dither);
    Ok(())
}

/// `te.screen.palette`: the colors of a palette of the program's own, or `None`.
pub fn palette(shared: &Shared) -> Option<Vec<Rgba>> {
    shared.with(|e| {
        let palette = e.screen.composer.options.palette.as_ref();
        palette.map(|p| p.colors().to_vec())
    })
}

/// `te.screen.palette = ...`: 1 to 256 colors, or `None`.
pub fn set_palette(shared: &Shared, colors: Option<&[Rgba]>) -> ApiResult<()> {
    let palette = match colors {
        None => None,
        Some(colors) => Some(Arc::new(Palette::custom(colors).ok_or_else(|| {
            ApiError::value("te.screen.palette takes from 1 to 256 colors, or None")
        })?)),
    };
    shared.with(|e| e.screen.composer.options.palette = palette);
    Ok(())
}

/// `te.caps`: what the terminal was found to support. Before a window opens on a real terminal, what
/// a headless one has.
pub fn caps(shared: &Shared) -> Caps {
    shared.with(|e| e.screen.caps.clone())
}
