//! The game loop: logic in fixed steps, drawing once per frame, and the F3 debug overlay.
//!
//! In [`Mode::Pixel`] the pixels go to the terminal as a real picture, with the text over it; a terminal
//! that cannot show one, or only one that leaves more than a tenth of the screen out, gets
//! [`Mode::Mosaic`] instead. With Sixel and iTerm2 the picture, and so the canvas, stops one row short of
//! the bottom of the screen (see `docs/decisions/011-real-pictures.md`); that row is still there for text.

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use te_gfx::dither::Dither;
use te_gfx::encode::{ColorDepth, EncodeOptions, Encoder, Mode};
use te_gfx::pixel::{self, PictureOptions};
use te_gfx::{Framebuffer, Rgba};
use te_input::{Gamepads, Input, Key, KeyKind};
use te_term::cell::{Attrs, Cell, CellGrid, Color, Style};
use te_term::{
    App, Backend, Control, Event, FrameInfo, Graphics, Picture, PictureSize, RunOptions, RunStats,
    run,
};

/// Longest stretch of time that logic catches up with, so a pause does not turn into a burst of steps.
const MAX_CATCH_UP: f32 = 0.25;

/// What a game draws into each frame: a layer of pixels, and text on top of it.
#[derive(Debug)]
pub struct Screen {
    /// The pixel layer, in pixels of the current drawing mode. It keeps the previous frame: clear it.
    pub canvas: Framebuffer,
    /// The mode asked for.
    mode: Mode,
    /// Real pictures on the terminal, if it has them.
    graphics: Option<Graphics>,
    cols: u16,
    rows: u16,
    texts: Vec<(u16, u16, String, Style)>,
}

impl Screen {
    /// A screen of no size yet, drawing in `mode`. Give it a size with [`Screen::fit`].
    pub fn new(mode: Mode) -> Self {
        Self {
            canvas: Framebuffer::new(0, 0),
            mode,
            graphics: None,
            cols: 0,
            rows: 0,
            texts: Vec::new(),
        }
    }

    /// Fits the screen to a grid of `cols` × `rows` cells and forgets the text written on it. The
    /// canvas keeps its pixels while its size in pixels stays the same.
    pub fn fit(&mut self, cols: u16, rows: u16) {
        (self.cols, self.rows) = (cols, rows);
        self.fit_canvas();
        self.texts.clear();
    }

    /// Tells the screen what real pictures the terminal can show (`None`: only characters). The next
    /// [`Screen::fit`] or [`Screen::set_mode`] sizes the canvas accordingly.
    pub fn set_graphics(&mut self, graphics: Option<Graphics>) {
        self.graphics = graphics;
    }

    /// The mode that was asked for, which [`Screen::mode`] may replace by one the terminal can draw.
    pub fn requested_mode(&self) -> Mode {
        self.mode
    }

    /// Where the real picture goes, if this frame is one.
    fn picture_size(&self) -> Option<(Graphics, PictureSize)> {
        let graphics = self.graphics.filter(|_| self.mode == Mode::Pixel)?;
        let size = graphics.screen_picture(self.cols, self.rows);
        // The terminal, or the engine, may limit the size of a picture. One that leaves much of the
        // screen out is no screen: the text a game places over it would fall outside.
        let reachable = self.rows - u16::from(graphics.protocol.text_erases() && self.rows > 0);
        let fills = |got: u16, of: u16| u32::from(got) * 10 >= u32::from(of) * 9;
        (size.width > 0 && fills(size.cols, self.cols) && fills(size.rows, reachable))
            .then_some((graphics, size))
    }

    /// Pixels of a cell in the current mode, which is what the mouse position is measured in.
    pub fn cell_pixels(&self) -> (u32, u32) {
        match self.picture_size() {
            Some((graphics, _)) => (u32::from(graphics.cell.0), u32::from(graphics.cell.1)),
            None => self.mode().cell_pixels(),
        }
    }

    /// Gives the canvas the size that the grid has in pixels of the current mode.
    fn fit_canvas(&mut self) {
        let size = match self.picture_size() {
            Some((_, picture)) => (picture.width, picture.height),
            None => {
                let (w, h) = self.mode().cell_pixels();
                (u32::from(self.cols) * w, u32::from(self.rows) * h)
            }
        };
        if (self.canvas.width(), self.canvas.height()) != size {
            self.canvas = Framebuffer::filled(size.0, size.1, Rgba::BLACK);
        }
    }

    /// The drawing mode: how pixels reach the screen. Where real pictures are not possible, or cannot
    /// cover the screen, asking for [`Mode::Pixel`] gives [`Mode::Mosaic`].
    pub fn mode(&self) -> Mode {
        if self.mode == Mode::Pixel && self.picture_size().is_none() {
            Mode::Mosaic
        } else {
            self.mode
        }
    }

    /// Changes the drawing mode. The canvas takes its new size at once (black if the size changed),
    /// so call this before drawing. The mouse is reported in pixels of the new mode from the next
    /// mouse event on.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.fit_canvas();
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.canvas.width()
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.canvas.height()
    }

    /// Width in cells.
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Height in cells.
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Width divided by height of a pixel on screen.
    pub fn pixel_aspect(&self) -> f32 {
        match self.picture_size() {
            Some(_) => 1.0,
            None => self.mode().pixel_aspect(),
        }
    }

    /// Writes text at a cell, over the pixels. With a default background, the picture behind shows
    /// through.
    pub fn text(&mut self, col: u16, row: u16, text: impl Into<String>, style: Style) {
        self.texts.push((col, row, text.into(), style));
    }
}

/// Turns a [`Screen`] into a grid of cells and, in pixel mode, a real picture: the pixels are encoded
/// and the text written on the screen goes over them.
#[derive(Debug)]
pub struct Composer {
    encoder: Encoder,
    /// How pixels become characters.
    pub options: EncodeOptions,
    /// The real picture on the screen, and the pixels it was made from.
    shown: Option<(Picture, Framebuffer)>,
    /// The cells of the grid that text has been written on in the frame being composed.
    written: Vec<bool>,
}

impl Composer {
    /// A composer that encodes with `options`.
    pub fn new(options: EncodeOptions) -> Self {
        Self {
            encoder: Encoder::new(),
            options,
            shown: None,
            written: Vec::new(),
        }
    }

    /// Fills `grid`, which must have the size the screen was fitted to, with what the screen shows.
    pub fn compose(&mut self, screen: &Screen, grid: &mut CellGrid) {
        match screen.picture_size() {
            Some((graphics, size)) => {
                clear_around_picture(grid, size);
                for (col, row, text, style) in &screen.texts {
                    put_over_picture(
                        grid,
                        *col,
                        *row,
                        text,
                        *style,
                        &screen.canvas,
                        graphics,
                        size,
                    );
                }
                self.make_picture(screen, graphics, size);
            }
            None => {
                self.shown = None;
                self.encoder
                    .encode(&screen.canvas, screen.mode(), &self.options, grid);
                self.written.clear();
                let cells = usize::from(grid.cols()) * usize::from(grid.rows());
                self.written.resize(cells, false);
                for (col, row, text, style) in &screen.texts {
                    put_over(grid, &mut self.written, *col, *row, text, *style);
                }
            }
        }
    }

    /// The real picture that goes with the grid of the last [`Composer::compose`], if it had one.
    pub fn picture(&self) -> Option<Picture> {
        self.shown.as_ref().map(|(picture, _)| picture.clone())
    }

    /// Encodes the canvas as a real picture, unless it is the one already on the screen.
    fn make_picture(&mut self, screen: &Screen, graphics: Graphics, size: PictureSize) {
        let unchanged = self.shown.as_ref().is_some_and(|(picture, pixels)| {
            (picture.cols, picture.rows, picture.protocol)
                == (size.cols, size.rows, graphics.protocol)
                && (pixels.width(), pixels.height())
                    == (screen.canvas.width(), screen.canvas.height())
                && pixels.pixels() == screen.canvas.pixels()
        });
        if unchanged {
            return;
        }
        let options = PictureOptions {
            cells: (size.cols, size.rows),
            colors: graphics.colors,
            dither: Dither::None,
        };
        let mut data = Vec::new();
        pixel::encode(graphics.protocol, &screen.canvas, &options, &mut data);
        let picture = Picture {
            col: 0,
            row: 0,
            cols: size.cols,
            rows: size.rows,
            protocol: graphics.protocol,
            data: Arc::new(data),
        };
        self.shown = Some((picture, screen.canvas.clone()));
    }
}

/// A small panel of text on the top right corner of a grid, such as the F3 timings. Every line should
/// have the same width.
pub fn draw_panel(grid: &mut CellGrid, lines: &[String]) {
    let width = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let width = u16::try_from(width).unwrap_or(u16::MAX);
    let style = Style {
        fg: Color::Rgb(230, 230, 230),
        bg: Color::Rgb(20, 20, 20),
        ..Style::default()
    };
    let col = grid.cols().saturating_sub(width);
    for (row, line) in (0u16..).zip(lines) {
        grid.put_text(col, row, line, style);
    }
}

/// A game: fixed logic steps and drawing.
pub trait Game {
    /// Called once before the first step, to bind actions and the like.
    fn start(&mut self, _input: &mut Input) {}

    /// One step of `dt` seconds of game logic. "Pressed" and "released" input lasts one step.
    fn update(&mut self, input: &Input, dt: f32) -> Control;

    /// Draws the current state.
    fn draw(&mut self, screen: &mut Screen, input: &Input);
}

/// Settings of [`run_game`].
#[derive(Debug, Clone, Copy)]
pub struct GameOptions {
    /// Drawing mode.
    pub mode: Mode,
    /// Colors of the terminal.
    pub colors: ColorDepth,
    /// Maximum frames per second (0 = no limit).
    pub fps: u32,
    /// Logic steps per second.
    pub fixed_hz: u32,
    /// Stop after this many frames.
    pub max_frames: Option<u64>,
    /// Stop after this time.
    pub max_duration: Option<Duration>,
    /// Show the debug overlay from the start (F3 switches it).
    pub overlay: bool,
}

impl Default for GameOptions {
    fn default() -> Self {
        Self {
            mode: Mode::Half,
            colors: ColorDepth::TrueColor,
            fps: 60,
            fixed_hz: 60,
            max_frames: None,
            max_duration: None,
            overlay: false,
        }
    }
}

/// Times of the last frames, for the overlay.
#[derive(Debug, Default, Clone, Copy)]
struct Timings {
    frame_ms: f32,
    steps: u32,
    update_ms: f32,
    draw_ms: f32,
    encode_ms: f32,
    diff_ms: f32,
    output_ms: f32,
    bytes: usize,
}

/// Adapts a [`Game`] to the terminal run loop.
struct Runner<'a, G: Game> {
    game: &'a mut G,
    input: Input,
    gamepads: Gamepads,
    screen: Screen,
    composer: Composer,
    step: f32,
    pending: f32,
    overlay: bool,
    history: VecDeque<Timings>,
}

impl<G: Game> App for Runner<'_, G> {
    fn event(&mut self, event: &Event) -> Control {
        if let Event::Key(key) = event
            && key.key == Key::F(3)
            && key.kind == KeyKind::Press
        {
            self.overlay = !self.overlay;
        }
        self.input.handle(event, Instant::now());
        Control::Continue
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        self.gamepads.poll(&mut self.input);
        self.input.expire(Instant::now());

        let start = Instant::now();
        self.pending = (self.pending + info.dt).min(MAX_CATCH_UP);
        let mut steps = 0;
        while self.pending >= self.step {
            if self.game.update(&self.input, self.step) == Control::Quit {
                return Control::Quit;
            }
            self.input.advance();
            self.pending -= self.step;
            steps += 1;
        }
        let updated = Instant::now();

        self.screen.graphics = info.graphics;
        self.screen.fit(info.cols, info.rows);
        self.game.draw(&mut self.screen, &self.input);
        // The game may have changed the drawing mode, and with it the pixels of the mouse.
        self.input.set_cell_pixels(self.screen.cell_pixels());
        let drawn = Instant::now();

        self.composer.compose(&self.screen, grid);
        let encoded = Instant::now();

        let ms = |from: Instant, to: Instant| (to - from).as_secs_f32() * 1000.0;
        self.history.push_back(Timings {
            frame_ms: info.dt * 1000.0,
            steps,
            update_ms: ms(start, updated),
            draw_ms: ms(updated, drawn),
            encode_ms: ms(drawn, encoded),
            diff_ms: info.diff_ms,
            output_ms: info.output_ms,
            bytes: info.bytes,
        });
        while self.history.len() > 30 {
            self.history.pop_front();
        }
        if self.overlay {
            self.draw_overlay(grid, info);
        }
        Control::Continue
    }

    fn wants_pictures(&self) -> bool {
        true
    }

    fn picture(&mut self) -> Option<Picture> {
        self.composer.picture()
    }
}

/// Empties the grid for a real picture. What the picture does not reach, such as the row left out so
/// that a Sixel picture does not scroll the screen, is black like the rest of a cleared canvas, whatever
/// the background of the terminal is.
fn clear_around_picture(grid: &mut CellGrid, size: PictureSize) {
    grid.clear();
    let black = Cell {
        style: Style {
            bg: Color::Rgb(0, 0, 0),
            ..Style::default()
        },
        ..Cell::default()
    };
    for row in 0..grid.rows() {
        let from = if row < size.rows { size.cols } else { 0 };
        for col in from..grid.cols() {
            grid.set(col, row, black);
        }
    }
}

/// Writes text over a real picture. With a protocol where the picture is a layer under the text, it shows
/// through default backgrounds by itself. Elsewhere a character takes its whole cell, so it gets the
/// average color of the pixels behind it, and spaces with no style of their own are left out. Where the
/// picture does not reach, the background is black.
#[allow(clippy::too_many_arguments)]
fn put_over_picture(
    grid: &mut CellGrid,
    col: u16,
    row: u16,
    text: &str,
    style: Style,
    canvas: &Framebuffer,
    graphics: Graphics,
    size: PictureSize,
) {
    if style.bg != Color::Default {
        grid.put_text(col, row, text, style);
        return;
    }
    let see_through = style.attrs == Attrs::NONE;
    let mut x = col;
    let mut one = [0u8; 4];
    for ch in text.chars() {
        if x >= grid.cols() {
            break;
        }
        if ch == ' ' && see_through {
            x = x.saturating_add(1);
            continue;
        }
        let outside = x >= size.cols || row >= size.rows;
        let bg = if outside || graphics.protocol.text_erases() {
            behind(canvas, x, row, graphics.cell)
        } else {
            Color::Default
        };
        x = grid.put_text(x, row, ch.encode_utf8(&mut one), Style { bg, ..style });
    }
}

/// The average color of the pixels of a cell, or black if the picture does not reach it.
fn behind(canvas: &Framebuffer, col: u16, row: u16, cell: (u16, u16)) -> Color {
    let (cw, ch) = (u32::from(cell.0), u32::from(cell.1));
    let (x0, y0) = (u32::from(col) * cw, u32::from(row) * ch);
    let (mut sum, mut count) = ([0u32; 3], 0u32);
    for y in y0..(y0 + ch).min(canvas.height()) {
        for x in x0..(x0 + cw).min(canvas.width()) {
            let p = canvas.pixels()[(y * canvas.width() + x) as usize].over(Rgba::BLACK);
            sum = [
                sum[0] + u32::from(p.r),
                sum[1] + u32::from(p.g),
                sum[2] + u32::from(p.b),
            ];
            count += 1;
        }
    }
    if count == 0 {
        return Color::Rgb(0, 0, 0);
    }
    let [r, g, b] = sum.map(|v| (v / count) as u8);
    Color::Rgb(r, g, b)
}

/// Writes text over the picture. Where the style has a default background, each cell keeps the color
/// behind it: that of the picture, or the background of the text already there.
fn put_over(
    grid: &mut CellGrid,
    written: &mut [bool],
    col: u16,
    row: u16,
    text: &str,
    style: Style,
) {
    let width = usize::from(grid.cols());
    let at = |x: u16| usize::from(row) * width + usize::from(x);
    let mut x = col;
    let mut one = [0u8; 4];
    for ch in text.chars() {
        let Some(&Cell {
            style: under,
            ch: below,
        }) = grid.get(x, row)
        else {
            break;
        };
        let bg = if style.bg != Color::Default {
            style.bg
        } else if written.get(at(x)) == Some(&true) || below == ' ' || below == '▀' {
            // A half block shows two colors: take the lower one, which is the cell's background.
            under.bg
        } else {
            under.fg
        };
        let next = grid.put_text(x, row, ch.encode_utf8(&mut one), Style { bg, ..style });
        for x in x..next {
            if let Some(cell) = written.get_mut(at(x)) {
                *cell = true;
            }
        }
        x = next;
    }
}

impl<G: Game> Runner<'_, G> {
    /// Averages of the last half second, on the top right corner.
    fn draw_overlay(&self, grid: &mut CellGrid, info: &FrameInfo) {
        let count = self.history.len().max(1) as f32;
        let mean = |value: fn(&Timings) -> f32| self.history.iter().map(value).sum::<f32>() / count;
        let frame = mean(|t| t.frame_ms);
        let fps = if frame > 0.0 { 1000.0 / frame } else { 0.0 };
        let lines = [
            format!(" fps     {fps:6.1}    "),
            format!(" frame   {frame:6.2} ms "),
            format!(" steps   {:6.2}    ", mean(|t| t.steps as f32)),
            format!(" update  {:6.2} ms ", mean(|t| t.update_ms)),
            format!(" draw    {:6.2} ms ", mean(|t| t.draw_ms)),
            format!(" encode  {:6.2} ms ", mean(|t| t.encode_ms)),
            format!(" diff    {:6.2} ms ", mean(|t| t.diff_ms)),
            format!(" output  {:6.2} ms ", mean(|t| t.output_ms)),
            format!(" sent    {:6.1} KB ", mean(|t| t.bytes as f32) / 1024.0),
            format!(" {:>4} x {:<4}      ", info.cols, info.rows),
        ];
        draw_panel(grid, &lines);
    }
}

/// Runs `game` on `backend` until it quits, Ctrl+C arrives, or a limit is reached.
pub fn run_game<B: Backend, G: Game>(
    backend: &mut B,
    game: &mut G,
    options: GameOptions,
) -> io::Result<RunStats> {
    let mut input = Input::new();
    input.set_release_events(backend.reports_key_release());
    input.set_cell_pixels(options.mode.cell_pixels());
    game.start(&mut input);
    let mut runner = Runner {
        game,
        input,
        gamepads: Gamepads::open(),
        screen: Screen::new(options.mode),
        composer: Composer::new(EncodeOptions {
            colors: options.colors,
            ..EncodeOptions::default()
        }),
        step: 1.0 / options.fixed_hz.max(1) as f32,
        pending: 0.0,
        overlay: options.overlay,
        history: VecDeque::new(),
    };
    let run_options = RunOptions {
        fps: options.fps,
        max_frames: options.max_frames,
        max_duration: options.max_duration,
    };
    run(backend, &mut runner, run_options)
}

#[cfg(test)]
mod tests {
    use te_gfx::pixel::decode;
    use te_term::{HeadlessBackend, KeyEvent, Protocol};

    use super::*;

    /// Counts steps and remembers what it saw.
    #[derive(Default)]
    struct Probe {
        steps: u32,
        pressed_steps: u32,
        held_steps: u32,
        frames: u32,
    }

    impl Game for Probe {
        fn update(&mut self, input: &Input, _dt: f32) -> Control {
            self.steps += 1;
            self.pressed_steps += u32::from(input.key_pressed(Key::Char('w')));
            self.held_steps += u32::from(input.key_down(Key::Char('w')));
            Control::Continue
        }

        fn draw(&mut self, screen: &mut Screen, _input: &Input) {
            self.frames += 1;
            screen.canvas.clear(Rgba::rgb(0, 0, 200));
            screen.text(1, 0, "hi", Style::default());
        }
    }

    fn options(frames: u64) -> GameOptions {
        GameOptions {
            fps: 0,
            fixed_hz: 1000,
            max_frames: Some(frames),
            ..GameOptions::default()
        }
    }

    #[test]
    fn steps_follow_time_and_pressed_lasts_one_step() {
        let mut backend = HeadlessBackend::new(20, 6);
        backend.push_event(te_term::Event::Key(KeyEvent::press(Key::Char('w'))));
        let mut game = Probe::default();
        let mut slow = GameOptions {
            fps: 100,
            ..options(10)
        };
        slow.fixed_hz = 1000;
        run_game(&mut backend, &mut game, slow).unwrap();
        assert_eq!(game.frames, 10);
        // Nine waits of 10 ms: about 90 steps of 1 ms.
        assert!(game.steps >= 60, "{}", game.steps);
        assert_eq!(game.pressed_steps, 1);
        assert_eq!(game.held_steps, game.steps);
    }

    /// Writes a text, then switches to braille.
    #[derive(Default)]
    struct Switcher {
        sizes: Vec<(u32, u32)>,
    }

    impl Game for Switcher {
        fn update(&mut self, _input: &Input, _dt: f32) -> Control {
            Control::Continue
        }

        fn draw(&mut self, screen: &mut Screen, _input: &Input) {
            screen.text(0, 0, "x", Style::default());
            screen.set_mode(Mode::Braille);
            assert_eq!(screen.mode(), Mode::Braille);
            self.sizes.push((screen.width(), screen.height()));
        }
    }

    #[test]
    fn the_game_can_change_the_drawing_mode() {
        let mut backend = HeadlessBackend::new(20, 6);
        let mut game = Switcher::default();
        run_game(&mut backend, &mut game, options(2)).unwrap();
        assert_eq!(game.sizes, [(40, 24), (40, 24)]);
        let text = te_gfx::raster::to_text(backend.screen());
        assert!(
            text.starts_with('x'),
            "text written before the switch stays: {text}"
        );
    }

    fn graphics(protocol: Protocol) -> Graphics {
        Graphics {
            protocol,
            cell: (6, 12),
            colors: 256,
            max_size: None,
        }
    }

    /// Asks for real pictures: a blue screen with a red corner, text on both, and a count of what it saw.
    #[derive(Default)]
    struct Pixels {
        frame: u32,
        /// The square moves every frame.
        moving: bool,
        seen: Vec<(Mode, u32, u32)>,
    }

    impl Game for Pixels {
        fn update(&mut self, _input: &Input, _dt: f32) -> Control {
            Control::Continue
        }

        fn draw(&mut self, screen: &mut Screen, _input: &Input) {
            screen.set_mode(Mode::Pixel);
            self.seen
                .push((screen.mode(), screen.width(), screen.height()));
            screen.canvas.clear(Rgba::rgb(0, 0, 255));
            let at = if self.moving { self.frame as i32 } else { 0 };
            self.frame += 1;
            screen.canvas.rectfill(at, 0, 12, 12, Rgba::rgb(255, 0, 0));
            screen.text(0, 0, "a b", Style::default());
        }
    }

    fn read(protocol: Protocol, data: &[u8]) -> Framebuffer {
        match protocol {
            Protocol::Sixel => decode::sixel(data).unwrap(),
            Protocol::Kitty => decode::kitty(data).unwrap().0,
            Protocol::Iterm2 => decode::iterm2(data).unwrap().0,
        }
    }

    #[test]
    fn a_game_in_pixel_mode_shows_real_pixels_with_text_over_them() {
        for protocol in Protocol::ALL {
            let mut backend = HeadlessBackend::new(20, 6);
            backend.set_graphics(Some(graphics(protocol)));
            let mut game = Pixels::default();
            run_game(&mut backend, &mut game, options(5)).unwrap();
            // Of the 6 rows, the last is left out where reaching it could scroll the screen.
            let height = if protocol.text_erases() { 60 } else { 72 };
            assert_eq!(game.seen, [(Mode::Pixel, 120, height); 5]);
            // A picture that does not change is sent once.
            assert_eq!(backend.pictures(), 1, "{}", protocol.name());
            let drawn = backend.picture().unwrap();
            assert_eq!((drawn.col, drawn.row), (0, 0));
            let image = read(protocol, &drawn.data);
            assert_eq!((image.width(), image.height()), (120, height));
            assert_eq!(image.get(0, 0), Some(Rgba::rgb(255, 0, 0)));
            assert_eq!(image.get(50, 50), Some(Rgba::rgb(0, 0, 255)));
            // Letters over the picture; the space between them is left to it.
            let screen = backend.screen();
            let at = |x| *screen.get(x, 0).unwrap();
            assert_eq!((at(0).ch, at(1), at(2).ch), ('a', Cell::default(), 'b'));
            let expected = if protocol.text_erases() {
                Color::Rgb(255, 0, 0)
            } else {
                Color::Default
            };
            assert_eq!(at(0).style.bg, expected, "{}", protocol.name());
        }
    }

    /// Writes on the last row, which a Sixel or iTerm2 picture leaves out.
    struct StatusLine;

    impl Game for StatusLine {
        fn update(&mut self, _input: &Input, _dt: f32) -> Control {
            Control::Continue
        }

        fn draw(&mut self, screen: &mut Screen, _input: &Input) {
            screen.set_mode(Mode::Pixel);
            screen.canvas.clear(Rgba::rgb(0, 0, 255));
            screen.text(0, 5, "a b", Style::default());
        }
    }

    #[test]
    fn the_row_without_picture_is_black_like_a_cleared_canvas() {
        for protocol in Protocol::ALL.into_iter().filter(|p| p.text_erases()) {
            let mut backend = HeadlessBackend::new(20, 6);
            backend.set_graphics(Some(graphics(protocol)));
            run_game(&mut backend, &mut StatusLine, options(2)).unwrap();
            let screen = backend.screen();
            assert_eq!(screen.get(0, 5).unwrap().ch, 'a');
            // White text on the default background of a light theme would not be seen.
            for col in 0..20 {
                let bg = screen.get(col, 5).unwrap().style.bg;
                assert_eq!(bg, Color::Rgb(0, 0, 0), "{} column {col}", protocol.name());
            }
            // Under the picture the cells stay blank.
            assert_eq!(screen.get(0, 0), Some(&Cell::default()));
        }
    }

    /// A game's canvas, cells and text go together: a picture in a corner would tear them apart.
    #[test]
    fn a_picture_that_would_fill_only_a_corner_gives_way_to_mosaic() {
        // The largest picture the terminal takes is 100 x 996, on a screen of 6 x 12 cells.
        let limited = Graphics {
            max_size: Some((100, 1000)),
            ..graphics(Protocol::Sixel)
        };
        let mode_on = |cols, rows| {
            let mut backend = HeadlessBackend::new(cols, rows);
            backend.set_graphics(Some(limited));
            let mut game = Pixels::default();
            run_game(&mut backend, &mut game, options(1)).unwrap();
            (game.seen[0], backend.pictures())
        };
        // 16 columns of 24, and 83 rows of 99.
        assert_eq!(mode_on(24, 6), ((Mode::Mosaic, 192, 48), 0));
        assert_eq!(mode_on(16, 100), ((Mode::Mosaic, 128, 800), 0));
        // All but one column of 17 is close enough: the picture stands.
        assert_eq!(mode_on(17, 6), ((Mode::Pixel, 96, 60), 1));
    }

    #[test]
    fn a_moving_picture_is_sent_every_time() {
        let mut backend = HeadlessBackend::new(20, 6);
        backend.set_graphics(Some(graphics(Protocol::Sixel)));
        let mut game = Pixels {
            moving: true,
            ..Pixels::default()
        };
        run_game(&mut backend, &mut game, options(4)).unwrap();
        assert_eq!(backend.pictures(), 4);
    }

    #[test]
    fn without_real_pictures_pixel_mode_is_mosaic() {
        let mut backend = HeadlessBackend::new(20, 6);
        let mut game = Pixels::default();
        run_game(&mut backend, &mut game, options(2)).unwrap();
        assert_eq!(game.seen, [(Mode::Mosaic, 160, 48); 2]);
        assert_eq!(backend.pictures(), 0);
        let screen = backend.screen();
        assert_eq!(screen.get(10, 3).unwrap().style.bg, Color::Rgb(0, 0, 255));
        assert_eq!(screen.get(0, 0).unwrap().ch, 'a');
    }

    #[test]
    fn a_resized_terminal_gets_a_picture_of_the_new_size() {
        let mut backend = HeadlessBackend::new(20, 6);
        backend.set_graphics(Some(graphics(Protocol::Sixel)));
        backend.resize(30, 8);
        let mut game = Pixels::default();
        run_game(&mut backend, &mut game, options(3)).unwrap();
        assert_eq!(game.seen.last(), Some(&(Mode::Pixel, 180, 84)));
        let image = read(Protocol::Sixel, &backend.picture().unwrap().data);
        assert_eq!((image.width(), image.height()), (180, 84));
    }

    #[test]
    fn text_sits_on_the_picture_and_f3_shows_timings() {
        let mut backend = HeadlessBackend::new(30, 12);
        backend.push_event(te_term::Event::Key(KeyEvent::press(Key::F(3))));
        let mut game = Probe::default();
        run_game(&mut backend, &mut game, options(2)).unwrap();
        let screen = backend.screen();
        let text = te_gfx::raster::to_text(screen);
        assert!(text.contains("hi"), "{text}");
        assert!(text.contains("fps") && text.contains("encode"), "{text}");
        let h = screen.get(1, 0).unwrap();
        assert_eq!(h.style.bg, Color::Rgb(0, 0, 200));
    }
}
