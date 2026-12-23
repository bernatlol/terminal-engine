//! Example: a square moved with WASD or the arrows (held keys, diagonals) that walks to where you
//! click. F3 shows the time each part of a frame takes. `q` or Esc quit.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example square -- [--seconds S] [--headless]
//!
//! On exit it prints, and saves to `out/square-summary.txt`, where the square ended up and the most keys
//! that were held at once.

use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use te_core::logging;
use te_gfx::{Framebuffer, Rgba};
use te_scene::{Game, GameOptions, Input, Screen, run_game};
use te_term::cell::{Color, Style};
use te_term::{Control, CrosstermBackend, HeadlessBackend, Key, MouseButton, RunStats};

/// Side of the square, in pixels.
const SIDE: f32 = 6.0;
/// Speed, in pixels per second.
const SPEED: f32 = 40.0;

struct Square {
    x: f32,
    y: f32,
    /// Where a click sent it.
    target: Option<(f32, f32)>,
    /// Size of the screen in pixels, known after the first frame.
    bounds: (f32, f32),
    placed: bool,
    most_keys: usize,
}

impl Square {
    fn new() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            target: None,
            bounds: (0.0, 0.0),
            placed: false,
            most_keys: 0,
        }
    }
}

impl Game for Square {
    fn start(&mut self, input: &mut Input) {
        for (action, keys) in [
            ("go-left", ["a", "left"]),
            ("go-right", ["d", "right"]),
            ("go-up", ["w", "up"]),
            ("go-down", ["s", "down"]),
        ] {
            // The names are correct: binding them cannot fail.
            let _ = input.bind(action, &keys);
        }
    }

    fn update(&mut self, input: &Input, dt: f32) -> Control {
        if input.key_pressed(Key::Char('q')) || input.key_pressed(Key::Esc) {
            return Control::Quit;
        }
        self.most_keys = self.most_keys.max(input.keys_down().count());

        let dx = input.axis("go-left", "go-right");
        let dy = input.axis("go-up", "go-down");
        let mouse = input.mouse();
        if mouse.pressed(MouseButton::Left) || mouse.down(MouseButton::Left) {
            self.target = Some((mouse.x - SIDE / 2.0, mouse.y - SIDE / 2.0));
        }
        if dx != 0.0 || dy != 0.0 {
            // The keys win over the mouse. A diagonal is not faster than a straight line.
            self.target = None;
            let length = (dx * dx + dy * dy).sqrt().max(1.0);
            self.x += dx / length * SPEED * dt;
            self.y += dy / length * SPEED * dt;
        } else if let Some((tx, ty)) = self.target {
            let (dx, dy) = (tx - self.x, ty - self.y);
            let distance = (dx * dx + dy * dy).sqrt();
            let step = SPEED * dt;
            if distance <= step {
                (self.x, self.y, self.target) = (tx, ty, None);
            } else {
                self.x += dx / distance * step;
                self.y += dy / distance * step;
            }
        }
        if self.placed {
            self.x = self.x.clamp(0.0, (self.bounds.0 - SIDE).max(0.0));
            self.y = self.y.clamp(0.0, (self.bounds.1 - SIDE).max(0.0));
        }
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, input: &Input) {
        self.bounds = (screen.width() as f32, screen.height() as f32);
        if !self.placed {
            self.x = (self.bounds.0 - SIDE) / 2.0;
            self.y = (self.bounds.1 - SIDE) / 2.0;
            self.placed = true;
        }
        let canvas: &mut Framebuffer = &mut screen.canvas;
        canvas.cls(Rgba::rgb(14, 18, 32));
        for x in (0..canvas.width() as i32).step_by(10) {
            for y in (0..canvas.height() as i32).step_by(10) {
                canvas.pset(x, y, Rgba::rgb(70, 80, 110));
            }
        }
        if let Some((tx, ty)) = self.target {
            let center = SIDE / 2.0;
            canvas.circ(
                (tx + center) as i32,
                (ty + center) as i32,
                3,
                Rgba::rgb(255, 210, 90),
            );
        }
        canvas.rectfill(
            self.x.round() as i32,
            self.y.round() as i32,
            SIDE as u32,
            SIDE as u32,
            Rgba::rgb(80, 220, 160),
        );

        let style = Style {
            fg: Color::Rgb(255, 255, 255),
            ..Style::default()
        };
        screen.text(
            1,
            0,
            "Move: WASD or arrows · click to walk · F3 numbers · Q quit",
            style,
        );
        let mut held: Vec<String> = input.keys_down().map(Key::name).collect();
        held.sort();
        let held = if held.is_empty() {
            "none".to_string()
        } else {
            held.join(" + ")
        };
        let row = screen.rows().saturating_sub(1);
        screen.text(1, row, format!("Keys held: {held}"), style);
    }
}

fn play(options: GameOptions, headless: bool) -> io::Result<(Square, RunStats)> {
    let mut game = Square::new();
    let stats = if headless {
        let mut backend = HeadlessBackend::new(100, 30);
        run_game(&mut backend, &mut game, options)?
    } else {
        let mut backend = CrosstermBackend::enter()?;
        run_game(&mut backend, &mut game, options)?
    };
    Ok((game, stats))
}

fn main() -> ExitCode {
    let mut options = GameOptions::default();
    let mut headless = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => headless = true,
            "--seconds" => match args.next().and_then(|s| s.parse::<f64>().ok()) {
                Some(s) => options.max_duration = Duration::try_from_secs_f64(s.max(0.0)).ok(),
                None => {
                    eprintln!("--seconds needs a number");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!("unknown option: {other}\nUsage: square [--seconds S] [--headless]");
                return ExitCode::from(2);
            }
        }
    }
    if headless && options.max_duration.is_none() {
        options.max_frames = Some(120);
    }
    if let Err(e) = logging::init_file(Path::new("logs/tern.log")) {
        eprintln!("warning: no event log: {e}");
    }
    match play(options, headless) {
        Ok((square, stats)) => {
            let text = format!(
                "Position: {:.0}, {:.0}\nMost keys held at once: {}\nAverage fps: {:.1}\n",
                square.x, square.y, square.most_keys, stats.avg_fps
            );
            print!("{text}");
            let saved = std::fs::create_dir_all("out")
                .and_then(|_| std::fs::write("out/square-summary.txt", &text));
            if let Err(e) = saved {
                eprintln!("warning: could not save out/square-summary.txt: {e}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            // Not `eprintln!`, which panics if the terminal has been closed.
            let _ = writeln!(io::stderr(), "error: {e}");
            ExitCode::FAILURE
        }
    }
}
