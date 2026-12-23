//! `tern web`: the light browser in the terminal, or a page rendered to files.

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use te_gfx::encode::ColorDepth;
use te_term::cell::CellGrid;
use te_term::{App, Control, CrosstermBackend, Event, FrameInfo, RunOptions, caps, probe, run};
use te_web::{Browser, Config, Outcome};

use crate::output::{Outputs, default_colors, parse_colors, parse_size};

/// Longest wait for a page rendered to files.
const DEADLINE: Duration = Duration::from_secs(60);

/// Arguments of `tern web`.
#[derive(clap::Args)]
pub struct WebArgs {
    /// Address, file or words to search [default: the start page]
    url: Option<String>,
    /// Colors: truecolor, 256, 16 or mono [default: what the terminal supports]
    #[arg(long, value_parser = parse_colors)]
    colors: Option<ColorDepth>,
    /// Save what would be shown as a PNG picture, without using the terminal
    #[arg(long, value_name = "FILE")]
    snapshot: Option<PathBuf>,
    /// Save the characters (no colors) to a text file, without using the terminal
    #[arg(long, value_name = "FILE")]
    text: Option<PathBuf>,
    /// Save the screen as colored text (ANSI), without using the terminal
    #[arg(long, value_name = "FILE")]
    ansi: Option<PathBuf>,
    /// Size in cells for --snapshot, --text and --ansi
    #[arg(long, value_name = "COLSxROWS", value_parser = parse_size, default_value = "120x40")]
    size: (u16, u16),
    /// Rows of the page to skip, for --snapshot, --text and --ansi
    #[arg(long, value_name = "ROWS", default_value_t = 0)]
    scroll: u32,
}

/// The browser as an application of the terminal.
struct Web(Browser);

impl App for Web {
    fn event(&mut self, event: &Event) -> Control {
        match self.0.handle(event) {
            Outcome::Quit => Control::Quit,
            Outcome::Used | Outcome::Ignored => Control::Continue,
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, _info: &FrameInfo) -> Control {
        self.0.draw(grid);
        Control::Continue
    }
}

/// An error message for the terminal: nothing in it can move the cursor.
fn report(message: &str) {
    let clean: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    // Nothing to do if even that fails.
    let _ = writeln!(io::stderr(), "error: {clean}");
}

fn show(args: &WebArgs) -> io::Result<ExitCode> {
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
    let mut browser = Browser::new(Config {
        depth: args.colors.unwrap_or_else(|| default_colors(&caps)),
        ..Config::default()
    });
    let url = args.url.as_deref().unwrap_or("about:home");

    if outputs.wanted() {
        browser.set_size(args.size.0, args.size.1);
        browser.open(url);
        if !browser.wait_idle(DEADLINE) {
            report("the page took too long");
            return Ok(ExitCode::FAILURE);
        }
        browser.scroll_to(args.scroll);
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
    run(&mut backend, &mut Web(browser), options)?;
    Ok(ExitCode::SUCCESS)
}

/// Runs the command.
pub fn run_web(args: &WebArgs) -> ExitCode {
    match show(args) {
        Ok(code) => code,
        Err(e) => {
            report(&e.to_string());
            ExitCode::FAILURE
        }
    }
}
