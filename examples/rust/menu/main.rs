//! Example: an options menu inside a game. The game is drawn in pixels and the interface goes over it
//! as sharp text.
//!
//! Usage, from the root of the repository:
//!   cargo run --release --manifest-path engine/Cargo.toml -p te-examples --example menu --
//!       [--headless] [--frames N] [--snapshot FILE.png]
//!
//! Catch the coins with the arrows or WASD. Esc (or the Menu button) opens the options and pauses the
//! game; in them Tab and the arrows move, Enter and Space use a control, and the mouse works.
//!
//! `--headless` uses no terminal: a script plays, opens the menu, changes the options and fails unless
//! the game obeys. `--snapshot` implies it and leaves the menu open in the picture, and `--frames` asks
//! for at least that many frames.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use te_core::logging;
use te_gfx::encode::{EncodeOptions, Encoder, Mode};
use te_gfx::{Framebuffer, Rgba};
use te_input::Input;
use te_term::cell::{CellGrid, Color};
use te_term::{
    App, Backend, Control, CrosstermBackend, Event, FrameInfo, HeadlessBackend, Key, KeyEvent,
    KeyKind, MouseButton, MouseEvent, MouseKind, RunOptions, run,
};
use te_ui::{Align, Border, Theme, Ui, UiEvent, Widget, WidgetId};

const USAGE: &str = "Usage: menu [--headless] [--frames N] [--snapshot FILE.png]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (80, 28);
/// The drawing modes the menu offers.
const MODES: [(&str, Mode); 4] = [
    ("Half blocks", Mode::Half),
    ("Quadrants", Mode::Quadrant),
    ("Sextants", Mode::Sextant),
    ("Braille", Mode::Braille),
];

/// The widgets the program reads and changes.
struct Ids {
    hud: WidgetId,
    open: WidgetId,
    dialog: WidgetId,
    speed: WidgetId,
    trail: WidgetId,
    name: WidgetId,
    modes: WidgetId,
    light: WidgetId,
    resume: WidgetId,
    quit: WidgetId,
}

struct Game {
    ui: Ui,
    ids: Ids,
    input: Input,
    encoder: Encoder,
    canvas: Framebuffer,
    /// The player, as fractions of the screen.
    player: (f32, f32),
    coin: (f32, f32),
    trail: VecDeque<(f32, f32)>,
    score: u32,
    seed: u64,
    quit: bool,
    /// The events of a headless run, each after a number of frames.
    script: VecDeque<(u32, Event)>,
    waited: u32,
    /// Frames played while the menu was closed.
    played: u64,
}

fn build(ui: &mut Ui) -> Ids {
    let root = ui.root();
    let white = Color::Rgb(255, 255, 255);
    ui.add(
        root,
        Widget::hbox().gap(2).children([
            Widget::label("Score 0").color(white).name("hud").width(30),
            Widget::label("").grow(1.0),
            Widget::button("Menu").name("open"),
        ]),
    );
    // What there is to do and how to leave, at the bottom of the screen.
    ui.add(root, Widget::label("").grow(1.0));
    ui.add(
        root,
        Widget::label("Arrows: catch the coin  Esc: menu, Quit")
            .color(white)
            .text_align(Align::Center)
            .name("keys"),
    );
    ui.add(
        root,
        Widget::dialog("Options")
            .name("dialog")
            .border(Border::Round)
            .visible(false)
            .width(40)
            .children([Widget::vbox().gap(1).children([
                Widget::tabs()
                    .name("tabs")
                    .tab(
                        "Game",
                        Widget::vbox().gap(1).children([
                            Widget::label("Speed"),
                            Widget::slider(1.0, 10.0, 5.0).name("speed"),
                            Widget::checkbox("Leave a trail", true).name("trail"),
                            Widget::hbox().gap(1).children([
                                Widget::label("Name"),
                                Widget::text_input("Player").name("name").grow(1.0),
                            ]),
                        ]),
                    )
                    .tab(
                        "Video",
                        Widget::vbox().gap(1).children([
                            Widget::label("Drawing mode"),
                            Widget::list(MODES.map(|(name, _)| name)).name("modes"),
                            Widget::checkbox("Light theme", false).name("light"),
                        ]),
                    )
                    .height(9),
                Widget::hbox().gap(2).justify(Align::Center).children([
                    Widget::button("Resume").name("resume"),
                    Widget::button("Quit").name("quit"),
                ]),
            ])]),
    );
    // The arrows and Enter are the game's until the menu opens.
    ui.set_auto_focus(false);
    let id = |name: &str| ui.find(name).expect("just added");
    Ids {
        hud: id("hud"),
        open: id("open"),
        dialog: id("dialog"),
        speed: id("speed"),
        trail: id("trail"),
        name: id("name"),
        modes: id("modes"),
        light: id("light"),
        resume: id("resume"),
        quit: id("quit"),
    }
}

impl Game {
    fn new(releases: bool) -> Game {
        let mut ui = Ui::new();
        let ids = build(&mut ui);
        let mut input = Input::new();
        input.set_release_events(releases);
        Game {
            ui,
            ids,
            input,
            encoder: Encoder::new(),
            canvas: Framebuffer::new(0, 0),
            player: (0.25, 0.5),
            coin: (0.7, 0.5),
            trail: VecDeque::new(),
            score: 0,
            seed: 0x2545_F491_4F6C_DD1D,
            quit: false,
            script: VecDeque::new(),
            waited: 0,
            played: 0,
        }
    }

    fn paused(&self) -> bool {
        self.ui.is_visible(self.ids.dialog)
    }

    fn mode(&self) -> Mode {
        let chosen = self.ui.selected(self.ids.modes).unwrap_or(0);
        MODES.get(chosen).map_or(Mode::Half, |&(_, mode)| mode)
    }

    fn open_menu(&mut self) {
        // The keys held now are released where the game does not see it.
        self.input.release_all();
        self.input.advance();
        self.ui.set_visible(self.ids.dialog, true);
    }

    fn close_menu(&mut self) {
        self.ui.set_visible(self.ids.dialog, false);
        self.ui.set_focus(None);
    }

    fn act(&mut self) {
        for event in self.ui.take_events() {
            match event {
                UiEvent::Click(id) if id == self.ids.open => self.open_menu(),
                UiEvent::Click(id) if id == self.ids.resume => self.close_menu(),
                UiEvent::Click(id) if id == self.ids.quit => self.quit = true,
                // Esc hides the dialog by itself.
                UiEvent::Close(id) if id == self.ids.dialog => self.close_menu(),
                UiEvent::Change(id) if id == self.ids.light => {
                    let light = self.ui.checked(id) == Some(true);
                    self.ui
                        .set_theme(if light { Theme::light() } else { Theme::dark() });
                }
                _ => {}
            }
        }
    }

    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed % 1000) as f32 / 1000.0
    }

    fn update(&mut self, dt: f32) {
        let speed = self.ui.number(self.ids.speed).unwrap_or(5.0) as f32 * 0.08;
        let dx = self.input.axis("left", "right") + self.input.axis("a", "d");
        let dy = self.input.axis("up", "down") + self.input.axis("w", "s");
        self.player.0 = (self.player.0 + dx.clamp(-1.0, 1.0) * speed * dt).clamp(0.02, 0.98);
        // The last row is the line of keys.
        self.player.1 = (self.player.1 + dy.clamp(-1.0, 1.0) * speed * dt).clamp(0.08, 0.88);
        self.trail.push_back(self.player);
        let keep = if self.ui.checked(self.ids.trail) == Some(true) {
            30
        } else {
            1
        };
        while self.trail.len() > keep {
            self.trail.pop_front();
        }
        let (x, y) = (self.player.0 - self.coin.0, self.player.1 - self.coin.1);
        if x.abs() < 0.05 && y.abs() < 0.08 {
            self.score += 1;
            self.coin = (0.1 + self.random() * 0.8, 0.15 + self.random() * 0.7);
        }
        self.input.advance();
        self.played += 1;
    }

    fn picture(&mut self, grid: &mut CellGrid) {
        let mode = self.mode();
        let (w, h) = mode.cell_pixels();
        let size = (u32::from(grid.cols()) * w, u32::from(grid.rows()) * h);
        if (self.canvas.width(), self.canvas.height()) != size {
            self.canvas = Framebuffer::filled(size.0, size.1, Rgba::BLACK);
        }
        let (width, height) = (size.0 as f32, size.1 as f32);
        self.canvas.cls(Rgba::rgb(16, 40, 52));
        let step = (size.0 / 10).max(1);
        for x in (0..size.0).step_by(step as usize) {
            self.canvas
                .rectfill(x as i32, 0, 1, size.1, Rgba::rgb(26, 56, 70));
        }
        // Round things stay round on pixels that are not square.
        let aspect = mode.pixel_aspect().max(0.1);
        let radius = (height / 14.0).max(2.0);
        let dot = |canvas: &mut Framebuffer, at: (f32, f32), r: f32, color: Rgba| {
            let (cx, cy) = ((at.0 * width) as i32, (at.1 * height) as i32);
            let rx = (r / aspect).round().max(1.0) as u32;
            canvas.ellipsefill(cx, cy, rx, r.round().max(1.0) as u32, color);
        };
        let count = self.trail.len().max(1) as f32;
        for (i, &at) in self.trail.iter().enumerate() {
            let fade = (i as f32 + 1.0) / count;
            let color = Rgba::rgb(
                40,
                (90.0 + 110.0 * fade) as u8,
                (120.0 + 120.0 * fade) as u8,
            );
            dot(&mut self.canvas, at, radius * fade * 0.6, color);
        }
        dot(
            &mut self.canvas,
            self.coin,
            radius * 0.8,
            Rgba::rgb(250, 204, 60),
        );
        dot(
            &mut self.canvas,
            self.player,
            radius,
            Rgba::rgb(240, 110, 90),
        );
        self.encoder
            .encode(&self.canvas, mode, &EncodeOptions::default(), grid);
    }
}

impl App for Game {
    fn event(&mut self, event: &Event) -> Control {
        // The interface goes first; what it leaves is the game's.
        if !self.ui.handle(event) {
            match event {
                Event::Key(k) if k.key == Key::Esc && k.kind == KeyKind::Press => self.open_menu(),
                _ => self.input.handle(event, Instant::now()),
            }
        }
        self.act();
        if self.quit {
            Control::Quit
        } else {
            Control::Continue
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        // A scripted run advances by the same amount every frame.
        let scripted = !self.script.is_empty() || self.waited > 0;
        if let Some(&(wait, _)) = self.script.front() {
            self.ui.layout(grid.cols(), grid.rows());
            if self.waited < wait {
                self.waited += 1;
            } else if let Some((_, event)) = self.script.pop_front() {
                self.waited = 0;
                if self.event(&event) == Control::Quit {
                    return Control::Quit;
                }
            }
        }
        if !self.paused() {
            self.input.expire(Instant::now());
            self.update(if scripted {
                1.0 / 60.0
            } else {
                info.dt.min(0.1)
            });
        }
        let name = self.ui.text(self.ids.name).unwrap_or_default();
        let score = format!("{name}: {}", self.score);
        self.ui.set_text(self.ids.hud, &score);
        self.picture(grid);
        self.ui.draw(grid);
        Control::Continue
    }
}

fn press(key: Key) -> Event {
    Event::Key(KeyEvent::press(key))
}

fn release(key: Key) -> Event {
    Event::Key(KeyEvent::release(key))
}

/// What a headless run saw along the way.
#[derive(Default)]
struct Seen {
    score: u32,
    player_at_pause: (f32, f32),
    player_after_pause: (f32, f32),
}

/// Runs `events` and then a few frames. Returns how many frames that took.
fn play(
    game: &mut Game,
    backend: &mut HeadlessBackend,
    events: Vec<(u32, Event)>,
) -> io::Result<u64> {
    let frames = events
        .iter()
        .map(|(wait, _)| u64::from(*wait) + 1)
        .sum::<u64>()
        + 2;
    game.script = events.into();
    Ok(run(backend, game, unlimited(frames))?.frames)
}

fn unlimited(frames: u64) -> RunOptions {
    RunOptions {
        fps: 0,
        max_frames: Some(frames),
        max_duration: None,
    }
}

fn click(game: &Game, id: WidgetId) -> Result<[(u32, Event); 2], String> {
    let r = game.ui.rect(id);
    if r.is_empty() {
        return Err("a widget to click is not on screen".into());
    }
    let (col, row) = ((r.x + r.w / 2) as u16, (r.y + r.h / 2) as u16);
    Ok([
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ]
    .map(|kind| (0, Event::Mouse(MouseEvent { col, row, kind }))))
}

/// The script of a headless run, of at least `frames` frames.
fn headless(snapshot: Option<&Path>, frames: u64) -> Result<String, String> {
    let mut game = Game::new(true);
    let mut backend = HeadlessBackend::new(HEADLESS.0, HEADLESS.1);
    let mut seen = Seen::default();
    let failed = |e: io::Error| e.to_string();

    // Walk right to the coin, then open the menu with the key held.
    let walk = vec![
        (1, press(Key::Right)),
        (70, release(Key::Right)),
        (2, press(Key::Up)),
        (12, press(Key::Esc)),
    ];
    let mut played = play(&mut game, &mut backend, walk).map_err(failed)?;
    seen.score = game.score;
    seen.player_at_pause = game.player;
    if !game.paused() {
        return Err("Esc did not open the menu".into());
    }

    // In the menu: faster with the keyboard, no trail, a name.
    let mut events = vec![
        // The tabs have the focus; down to the slider, then to the check box.
        (1, press(Key::Down)),
        (1, press(Key::Right)),
        (1, press(Key::Right)),
        (1, press(Key::Right)),
        (1, press(Key::Down)),
        (1, press(Key::Char(' '))),
        (1, press(Key::Down)),
        (1, press(Key::Backspace)),
    ];
    events.extend([(0, press(Key::Backspace))]);
    for c in "漢 🎮".chars() {
        let mut event = KeyEvent::press(Key::Char(c));
        event.text = Some(c);
        events.push((0, Event::Key(event)));
    }
    played += play(&mut game, &mut backend, events).map_err(failed)?;
    seen.player_after_pause = game.player;
    if seen.player_after_pause != seen.player_at_pause {
        return Err("the game did not pause".into());
    }
    let speed = game.ui.number(game.ids.speed);
    if speed != Some(8.0) {
        return Err(format!("the speed is {speed:?}, not 8"));
    }
    if game.ui.checked(game.ids.trail) != Some(false) {
        return Err("the trail is still on".into());
    }
    let name = game.ui.text(game.ids.name).unwrap_or_default().to_string();
    if name != "Play漢 🎮" {
        return Err(format!("the name is {name:?}"));
    }

    // Resume with the mouse: the game goes on, and the released arrow does not stick.
    let resume = click(&game, game.ids.resume)?;
    played += play(&mut game, &mut backend, resume.to_vec()).map_err(failed)?;
    if game.paused() {
        return Err("Resume did not close the menu".into());
    }
    if game.player != seen.player_at_pause {
        return Err("a key stayed held after the menu".into());
    }
    played += play(&mut game, &mut backend, vec![(1, press(Key::Char('s')))]).map_err(failed)?;
    if game.player.1 <= seen.player_at_pause.1 {
        return Err("the game did not go on".into());
    }
    played += play(&mut game, &mut backend, vec![(1, release(Key::Char('s')))]).map_err(failed)?;

    // Open it again with its button and leave it open for the picture.
    let open = click(&game, game.ids.open)?;
    played += play(&mut game, &mut backend, open.to_vec()).map_err(failed)?;
    if !game.paused() {
        return Err("the Menu button did not open the menu".into());
    }
    if frames > played {
        run(&mut backend, &mut game, unlimited(frames - played)).map_err(failed)?;
        played = frames;
    }
    if let Some(path) = snapshot {
        let picture = te_gfx::raster::render(backend.screen());
        te_gfx::io::save_png(&picture, path).map_err(|e| e.to_string())?;
    }
    // Quit ends the run.
    let quit = click(&game, game.ids.quit)?;
    played += play(&mut game, &mut backend, quit.to_vec()).map_err(failed)?;
    if !game.quit {
        return Err("Quit did not quit".into());
    }
    if seen.score == 0 {
        return Err("no coin was caught".into());
    }
    Ok(format!(
        "Frames: {played}. Coins: {}. Menu opened with Esc and with its button, the game paused, speed, trail and name \
         changed, resumed with the mouse.",
        seen.score
    ))
}

struct Args {
    headless: bool,
    frames: Option<u64>,
    snapshot: Option<PathBuf>,
}

fn read_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        headless: false,
        frames: None,
        snapshot: None,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--headless" => out.headless = true,
            "--snapshot" => {
                out.snapshot = Some(PathBuf::from(value()?));
                out.headless = true;
            }
            "--frames" => {
                out.frames = Some(value()?.parse().map_err(|_| "--frames needs a number")?);
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(out)
}

fn interactive(frames: Option<u64>) -> io::Result<()> {
    let mut backend = CrosstermBackend::enter()?;
    let mut game = Game::new(backend.reports_key_release());
    let options = RunOptions {
        fps: 60,
        max_frames: frames,
        max_duration: None,
    };
    run(&mut backend, &mut game, options)?;
    Ok(())
}

fn main() -> ExitCode {
    let args = match read_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = logging::init_file(Path::new("logs/tern.log")) {
        eprintln!("warning: no event log: {e}");
    }
    let result = if args.headless {
        headless(args.snapshot.as_deref(), args.frames.unwrap_or(0))
    } else {
        interactive(args.frames)
            .map(|()| String::new())
            .map_err(|e| e.to_string())
    };
    match result {
        Ok(report) => {
            if !report.is_empty() {
                println!("{report}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headless_script_plays_and_uses_the_menu() {
        headless(None, 0).unwrap();
    }

    #[test]
    fn the_game_says_its_keys_and_how_to_leave() {
        let mut backend = HeadlessBackend::new(80, 24);
        play(
            &mut Game::new(true),
            &mut backend,
            vec![(1, press(Key::Right))],
        )
        .unwrap();
        let last: String = backend.screen().cells()[80 * 23..]
            .iter()
            .map(|cell| cell.ch)
            .collect();
        assert!(last.contains("catch the coin"), "{last:?}");
        assert!(last.contains("Quit"), "{last:?}");
    }

    #[test]
    fn the_keys_fit_in_40_columns() {
        let mut backend = HeadlessBackend::new(40, 24);
        play(
            &mut Game::new(true),
            &mut backend,
            vec![(1, press(Key::Right))],
        )
        .unwrap();
        let last: String = backend.screen().cells()[40 * 23..]
            .iter()
            .map(|cell| cell.ch)
            .collect();
        assert!(last.contains("catch the coin"), "{last:?}");
        assert!(last.contains("Quit"), "{last:?}");
    }
}
