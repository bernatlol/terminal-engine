//! Settings of a run, from four places: the call (`te.run(...)`, `te.App(...)`), the command line,
//! `tern.toml` and the defaults.

use std::path::PathBuf;
use std::time::Duration;

use te_gfx::encode::{ColorDepth, Mode};

use crate::error::{ApiError, ApiResult};
use crate::project::Manifest;

/// Cells of a headless run when nothing says otherwise.
pub const HEADLESS_SIZE: (u16, u16) = (120, 40);
/// Widest screen that can be asked for, in cells.
pub const MAX_COLS: u16 = 1000;
/// Tallest screen that can be asked for, in cells.
pub const MAX_ROWS: u16 = 500;
/// How long a script may run without coming back, unless `tern.toml` says otherwise.
pub const WATCHDOG: Duration = Duration::from_millis(2000);

/// A value of `mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModeChoice {
    /// `"auto"`: the engine chooses.
    #[default]
    Auto,
    /// A mode by name.
    Fixed(Mode),
}

impl ModeChoice {
    /// Reads `"auto"` or the name of a mode.
    pub fn parse(name: &str) -> ApiResult<Self> {
        if name == "auto" {
            return Ok(ModeChoice::Auto);
        }
        Mode::from_name(name).map(ModeChoice::Fixed).ok_or_else(|| {
            ApiError::value(format!(
                "mode must be \"auto\", \"ascii\", \"half\", \"quadrant\", \"sextant\", \"braille\", \
                 \"octant\", \"mosaic\" or \"pixel\", not {name:?}"
            ))
        })
    }
}

/// A value of `colors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorChoice {
    /// `"auto"`: what the terminal can show.
    #[default]
    Auto,
    /// A depth by name.
    Fixed(ColorDepth),
}

impl ColorChoice {
    /// Reads `"auto"`, `"truecolor"`, `"256"`, `"16"` or `"mono"`.
    pub fn parse(name: &str) -> ApiResult<Self> {
        if name == "auto" {
            return Ok(ColorChoice::Auto);
        }
        ColorDepth::ALL
            .into_iter()
            .find(|depth| depth.name() == name)
            .map(ColorChoice::Fixed)
            .ok_or_else(|| {
                ApiError::value(format!(
                    "colors must be \"auto\", \"truecolor\", \"256\", \"16\" or \"mono\", not {name:?}"
                ))
            })
    }
}

/// Checks a value of `fps`: 0 (no limit) to 1000.
pub fn check_fps(fps: i64) -> ApiResult<u32> {
    u32::try_from(fps)
        .ok()
        .filter(|&f| f <= 1000)
        .ok_or_else(|| ApiError::value(format!("fps must be from 0 to 1000, not {fps}")))
}

/// Checks a value of `fixed_hz`: 1 to 1000.
pub fn check_fixed_hz(hz: i64) -> ApiResult<u32> {
    u32::try_from(hz)
        .ok()
        .filter(|&h| (1..=1000).contains(&h))
        .ok_or_else(|| ApiError::value(format!("fixed_hz must be from 1 to 1000, not {hz}")))
}

/// Checks a value of `size`, in cells.
pub fn check_size(cols: i64, rows: i64) -> ApiResult<(u16, u16)> {
    let side = |v: i64, max: u16| u16::try_from(v).ok().filter(|&v| v >= 1 && v <= max);
    side(cols, MAX_COLS)
        .zip(side(rows, MAX_ROWS))
        .ok_or_else(|| {
            ApiError::value(format!(
                "size must be from (1, 1) to ({MAX_COLS}, {MAX_ROWS}) cells, not ({cols}, {rows})"
            ))
        })
}

/// The settings given in a call. `None` is "not given".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunArgs {
    /// `title=`.
    pub title: Option<String>,
    /// `mode=`.
    pub mode: Option<ModeChoice>,
    /// `fps=`, checked with [`check_fps`].
    pub fps: Option<u32>,
    /// `colors=`.
    pub colors: Option<ColorChoice>,
    /// `size=(cols, rows)`, checked with [`check_size`].
    pub size: Option<(u16, u16)>,
    /// `fixed_hz=`, checked with [`check_fixed_hz`].
    pub fixed_hz: Option<u32>,
    /// `headless=`.
    pub headless: Option<bool>,
}

impl RunArgs {
    /// These arguments, with what they do not give taken from `other`: `app.run` under `te.App(...)`.
    pub fn or(self, other: &RunArgs) -> RunArgs {
        RunArgs {
            title: self.title.or_else(|| other.title.clone()),
            mode: self.mode.or(other.mode),
            fps: self.fps.or(other.fps),
            colors: self.colors.or(other.colors),
            size: self.size.or(other.size),
            fixed_hz: self.fixed_hz.or(other.fixed_hz),
            headless: self.headless.or(other.headless),
        }
    }
}

/// The settings of the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOptions {
    /// `--mode`, which beats the call: it is there to try things.
    pub mode: Option<ModeChoice>,
    /// `--colors`, which beats the call.
    pub colors: Option<ColorChoice>,
    /// `--size`, which beats the call.
    pub size: Option<(u16, u16)>,
    /// `--headless` (also set by `--snapshot`).
    pub headless: bool,
    /// `--frames N`: stop after this many frames.
    pub frames: Option<u64>,
    /// `--snapshot DIR`.
    pub snapshot: Option<PathBuf>,
    /// `--every N`: also snapshot every N frames.
    pub every: Option<u64>,
    /// `--keys SPEC`, read by [`crate::headless::parse_keys`].
    pub keys: Option<String>,
    /// `--seed N`, for the language's random numbers.
    pub seed: Option<u64>,
    /// Hot reload, off with `--no-reload`.
    pub reload: bool,
    /// Sound, off with `--no-audio`.
    pub audio: bool,
    /// `--allow files=PATH`: files and folders allowed without asking.
    pub allow_files: Vec<PathBuf>,
    /// `--allow read=PATH`: files and folders allowed to be read, not written, without asking.
    pub allow_read: Vec<PathBuf>,
    /// `--allow plugin=`: the SHA-256 (64 hex digits, small letters) of native plugins that may be
    /// loaded without asking.
    pub allow_plugins: Vec<String>,
    /// `--overlay-on-error`: a headless run draws the error screen into the snapshot.
    pub overlay_on_error: bool,
    /// F2 and F3 are the engine's (the console and the timings), as under `tern run`.
    pub dev_keys: bool,
    /// What follows `--`, for the program.
    pub args: Vec<String>,
}

impl Default for CliOptions {
    fn default() -> Self {
        CliOptions {
            mode: None,
            colors: None,
            size: None,
            headless: false,
            frames: None,
            snapshot: None,
            every: None,
            keys: None,
            seed: None,
            reload: true,
            audio: true,
            allow_files: Vec::new(),
            allow_read: Vec::new(),
            allow_plugins: Vec::new(),
            overlay_on_error: false,
            dev_keys: true,
            args: Vec::new(),
        }
    }
}

/// The settings a window runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunConfig {
    /// Title of the terminal window; empty leaves it alone.
    pub title: String,
    /// Drawing mode.
    pub mode: ModeChoice,
    /// Colors.
    pub colors: ColorChoice,
    /// Frames per second at most; 0 is no limit.
    pub fps: u32,
    /// A fixed screen of this many cells, centered; `None` fills the terminal.
    pub size: Option<(u16, u16)>,
    /// Logic steps per second.
    pub fixed_hz: u32,
    /// No terminal, virtual time.
    pub headless: bool,
    /// Longest a script may run without coming back; `None` is no limit.
    pub watchdog: Option<Duration>,
}

impl RunConfig {
    /// Refuses values out of range, whoever gave them.
    pub fn check(&self) -> ApiResult<()> {
        check_fps(i64::from(self.fps))?;
        check_fixed_hz(i64::from(self.fixed_hz))?;
        if let Some((cols, rows)) = self.size {
            check_size(i64::from(cols), i64::from(rows))?;
        }
        Ok(())
    }

    /// Puts the four sources together: for `mode`, `colors` and `size`, the command line, then the
    /// call, then `tern.toml`; for the rest, the call, then `tern.toml`; then the defaults.
    pub fn resolve(args: &RunArgs, cli: &CliOptions, manifest: &Manifest) -> RunConfig {
        let watchdog = match manifest.watchdog_ms {
            None => Some(WATCHDOG),
            Some(0) => None,
            Some(ms) => Some(Duration::from_millis(ms)),
        };
        RunConfig {
            title: args
                .title
                .clone()
                .or_else(|| manifest.title.clone())
                .unwrap_or_default(),
            mode: cli.mode.or(args.mode).or(manifest.mode).unwrap_or_default(),
            colors: cli
                .colors
                .or(args.colors)
                .or(manifest.colors)
                .unwrap_or_default(),
            fps: args.fps.or(manifest.fps).unwrap_or(60),
            size: cli.size.or(args.size).or(manifest.size),
            fixed_hz: args.fixed_hz.or(manifest.fixed_hz).unwrap_or(60),
            // A headless command line cannot be turned into a window by the program.
            headless: cli.headless || args.headless.unwrap_or(false),
            watchdog,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_beats_the_call_and_the_call_beats_the_file() {
        let manifest = Manifest::parse(
            "[window]\nmode = \"ascii\"\nfps = 20\ntitle = \"file\"\nsize = [10, 5]\n",
        )
        .unwrap();
        let defaults = RunConfig::resolve(
            &RunArgs::default(),
            &CliOptions::default(),
            &Manifest::default(),
        );
        assert_eq!(defaults.mode, ModeChoice::Auto);
        assert_eq!((defaults.fps, defaults.fixed_hz), (60, 60));
        assert_eq!(defaults.watchdog, Some(WATCHDOG));
        assert!(!defaults.headless && defaults.title.is_empty());

        let call = RunArgs {
            mode: Some(ModeChoice::Fixed(Mode::Braille)),
            fps: Some(30),
            headless: Some(false),
            ..RunArgs::default()
        };
        let cli = CliOptions {
            mode: Some(ModeChoice::Fixed(Mode::Half)),
            headless: true,
            ..CliOptions::default()
        };
        let config = RunConfig::resolve(&call, &cli, &manifest);
        assert_eq!(config.mode, ModeChoice::Fixed(Mode::Half));
        assert_eq!(config.fps, 30);
        assert_eq!(config.title, "file");
        assert_eq!(config.size, Some((10, 5)));
        assert!(config.headless);
    }

    #[test]
    fn values_are_checked() {
        assert!(ModeChoice::parse("pixel").is_ok() && ModeChoice::parse("Half").is_err());
        assert_eq!(
            ColorChoice::parse("16"),
            Ok(ColorChoice::Fixed(ColorDepth::Ansi16))
        );
        assert!(check_fps(0).is_ok() && check_fps(1001).is_err());
        assert!(check_fixed_hz(0).is_err() && check_fixed_hz(1000).is_ok());
        assert_eq!(check_size(80, 30), Ok((80, 30)));
        for (cols, rows) in [(0, 1), (1, 0), (-1, 5), (1001, 5), (5, 501)] {
            assert!(check_size(cols, rows).is_err(), "{cols} {rows}");
        }
    }
}
