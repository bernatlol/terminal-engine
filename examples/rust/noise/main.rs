//! Example: full-screen color noise, with fps and bytes per frame.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example noise -- [--fps N] [--seconds S] [--frames N] [--headless] [--panic]
//!
//! `q`, Esc or Ctrl+C quit. `--fps 0` removes the limit. `--headless` does not use the terminal: it applies the
//! output to a 200x60 virtual screen and checks that it matches the last frame.
//! `--panic` panics on frame 60 to test that the terminal is restored.

use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use te_core::logging;
use te_term::{
    App, Attrs, Cell, CellGrid, Color, Control, CrosstermBackend, Event, FrameInfo,
    HeadlessBackend, Key, KeyKind, RunOptions, RunStats, Style, run,
};

/// Options read from the command line.
struct Options {
    fps: u32,
    seconds: Option<f64>,
    frames: Option<u64>,
    headless: bool,
    panic: bool,
}

const USAGE: &str = "Usage: noise [--fps N] [--seconds S] [--frames N] [--headless] [--panic]";

/// Screen size of the performance target (`docs/DESIGN.md`, section 6).
const TARGET: (u16, u16) = (200, 60);

fn main() -> ExitCode {
    let opts = match read_options(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = logging::init_file(Path::new("logs/tern.log")) {
        eprintln!("warning: no event log: {e}");
    }
    let result = if opts.headless {
        run_headless(&opts)
    } else {
        run_terminal(&opts)
    };
    match result {
        Ok((stats, (cols, rows))) => {
            let check = (!opts.headless && opts.fps == 60).then(|| verdict(&stats, cols, rows));
            print_summary(&stats, cols, rows, check.as_deref());
            ExitCode::SUCCESS
        }
        Err(e) => {
            // Not `eprintln!`, which panics if the terminal has been closed.
            let _ = writeln!(io::stderr(), "error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn read_options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        fps: 60,
        seconds: None,
        frames: None,
        headless: false,
        panic: false,
    };
    let mut it = args;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--fps" => o.fps = value(&mut it, &a)?,
            "--seconds" => o.seconds = Some(value(&mut it, &a)?),
            "--frames" => o.frames = Some(value(&mut it, &a)?),
            "--headless" => o.headless = true,
            "--panic" => o.panic = true,
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(o)
}

fn value<T: std::str::FromStr>(
    it: &mut impl Iterator<Item = String>,
    option: &str,
) -> Result<T, String> {
    let text = it
        .next()
        .ok_or_else(|| format!("missing value for {option}"))?;
    text.parse()
        .map_err(|_| format!("invalid value for {option}: {text}"))
}

fn loop_options(o: &Options) -> RunOptions {
    RunOptions {
        fps: o.fps,
        max_frames: o.frames,
        max_duration: o
            .seconds
            .map(|s| Duration::try_from_secs_f64(s.max(0.0)).unwrap_or(Duration::MAX)),
    }
}

/// Runs in the real terminal. Returns the stats and the grid size.
fn run_terminal(o: &Options) -> io::Result<(RunStats, (u16, u16))> {
    let mut backend = CrosstermBackend::enter()?;
    let mut app = Noise::new(o.panic, false);
    let stats = run(&mut backend, &mut app, loop_options(o))?;
    // Dropping the backend restores the terminal. The summary is printed only after this returns.
    Ok((stats, (app.cols, app.rows)))
}

/// Runs on a virtual 200x60 screen and checks that it matches the last frame.
fn run_headless(o: &Options) -> io::Result<(RunStats, (u16, u16))> {
    let mut backend = HeadlessBackend::new(TARGET.0, TARGET.1);
    let mut app = Noise::new(o.panic, true);
    let stats = run(&mut backend, &mut app, loop_options(o))?;
    let last = app
        .last
        .as_ref()
        .ok_or_else(|| io::Error::other("no frame was drawn"))?;
    if backend.screen() != last {
        return Err(io::Error::other(
            "the virtual screen does not match the last frame",
        ));
    }
    println!(
        "Check: the virtual screen matches the last frame ({} bytes total).",
        backend.bytes()
    );
    Ok((stats, (app.cols, app.rows)))
}

/// Whether this run shows that the target (60 fps at 200x60) is met. Flicker has to be judged by eye.
fn verdict(s: &RunStats, cols: u16, rows: u16) -> String {
    if cols < TARGET.0 || rows < TARGET.1 {
        format!(
            "Target check: NOT VALID, the screen is smaller than {} x {} cells.",
            TARGET.0, TARGET.1
        )
    } else if s.avg_fps >= 59.0 {
        "Target check: OK, 60 fps reached at this size. Flicker is judged by eye.".to_string()
    } else {
        "Target check: NOT REACHED, fewer than 60 fps.".to_string()
    }
}

/// Prints the summary and saves it to `out/noise-summary.txt`, so it can be read after the window closes.
fn print_summary(s: &RunStats, cols: u16, rows: u16, check: Option<&str>) {
    let mut text = format!(
        "Frames: {} in {:.2} s\n\
         Screen size: {cols} x {rows} cells\n\
         Average fps: {:.1}\n\
         Average bytes per frame: {:.0}\n\
         Calculation time per frame: {:.2} ms (max {:.2} ms)\n\
         Time waiting for the terminal per frame: {:.2} ms\n\
         Longest gap between two frames: {:.1} ms\n",
        s.frames,
        s.elapsed.as_secs_f64(),
        s.avg_fps,
        s.avg_bytes,
        s.avg_cpu_ms,
        s.max_cpu_ms,
        s.avg_output_ms,
        s.max_interval_ms
    );
    if let Some(check) = check {
        text.push_str(check);
        text.push('\n');
    }
    print!("{text}");
    let saved =
        std::fs::create_dir_all("out").and_then(|_| std::fs::write("out/noise-summary.txt", &text));
    if let Err(e) = saved {
        eprintln!("warning: could not save out/noise-summary.txt: {e}");
    }
}

/// Noise screen: every cell gets a random background color, plus a line of text with fps and bytes.
struct Noise {
    seed: u64,
    panic_at: Option<u64>,
    keep_last: bool,
    last: Option<CellGrid>,
    cols: u16,
    rows: u16,
}

impl Noise {
    fn new(panic: bool, keep_last: bool) -> Self {
        Self {
            seed: 0x9E37_79B9_7F4A_7C15,
            panic_at: panic.then_some(60),
            keep_last,
            last: None,
            cols: 0,
            rows: 0,
        }
    }

    /// Xorshift generator: fast and without dependencies.
    fn next_random(&mut self) -> u64 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed = x;
        x
    }
}

impl App for Noise {
    fn event(&mut self, ev: &Event) -> Control {
        match ev {
            Event::Key(k)
                if k.kind == KeyKind::Press && matches!(k.key, Key::Char('q') | Key::Esc) =>
            {
                Control::Quit
            }
            _ => Control::Continue,
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        if self.panic_at == Some(info.frame) {
            panic!("panic test requested with --panic");
        }
        self.cols = info.cols;
        self.rows = info.rows;
        for y in 0..grid.rows() {
            for x in 0..grid.cols() {
                let r = self.next_random();
                let bg = Color::Rgb(r as u8, (r >> 8) as u8, (r >> 16) as u8);
                let style = Style {
                    bg,
                    ..Style::default()
                };
                grid.set(x, y, Cell { ch: ' ', style });
            }
        }
        let mut text = format!(
            "fps {:.1} · bytes/frame {} · {} x {} · q = quit",
            info.fps, info.bytes, info.cols, info.rows
        );
        if info.cols < TARGET.0 || info.rows < TARGET.1 {
            text.push_str(" · for the test press Ctrl and - until 200 x 60");
        }
        let bar = Style {
            fg: Color::Rgb(255, 255, 255),
            bg: Color::Rgb(0, 0, 0),
            attrs: Attrs::BOLD,
        };
        grid.put_text(0, 0, &text, bar);
        if self.keep_last {
            self.last = Some(grid.clone());
        }
        Control::Continue
    }
}
