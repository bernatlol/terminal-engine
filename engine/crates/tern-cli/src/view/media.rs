//! `tern view` with a video or a sound: a small player.

use std::io;
use std::time::{Duration, Instant};

use te_audio::Audio;
use te_gfx::encode::{ColorDepth, Mode};
use te_media::{Player, Tools};
use te_term::cell::{CellGrid, Color, Style};
use te_term::{
    App, Caps, Control, CrosstermBackend, Event, FrameInfo, Graphics, Key, KeyKind, Picture,
    RunOptions, run,
};

use super::{Painter, Settings, ViewArgs, asked_mode, fit, save, settings_for, viewer_graphics};

/// Rows under the picture: the progress bar and the keys.
const ROWS_BELOW: u16 = 2;
/// Speeds that `[` and `]` go through.
const SPEEDS: [f64; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];

fn open(args: &ViewArgs, audio: &Audio, stepped: bool) -> io::Result<Player> {
    let mut player =
        Player::open(&args.file, audio, Tools::find(), stepped).map_err(io::Error::other)?;
    if let Some(at) = args.at {
        player.seek(at);
    }
    Ok(player)
}

/// Shows the file, or writes the files asked for.
pub(super) fn run_media(args: &ViewArgs, caps: &Caps, files: bool) -> io::Result<()> {
    let settings = settings_for(args, caps, Mode::Mosaic);
    if files {
        // Nothing is heard and nothing runs on by itself: the picture of the time asked for.
        let audio = Audio::offline(0);
        let player = open(args, &audio, true)?;
        let mut screen = Screen::new(player, settings);
        let mut failed = None;
        save(args, caps, |graphics, grid| {
            screen.graphics = graphics;
            screen.draw(grid, Duration::ZERO);
            failed = screen.player.error().map(str::to_string);
            screen.picture.clone()
        })?;
        return match failed {
            Some(why) => Err(io::Error::other(why)),
            None => Ok(()),
        };
    }
    let audio = Audio::open();
    // Opened before the terminal is taken: a file that cannot be played says so as any error.
    let mut player = open(args, &audio, false)?;
    player.play();
    let mut screen = Screen::new(player, settings);
    screen.graphics = viewer_graphics(args, caps);
    screen.has_pictures = screen.graphics.is_some();
    if asked_mode(args) == Some(Mode::Pixel) && !screen.has_pictures {
        screen.settings.mode = Mode::Mosaic;
        screen.note = Some("no real pictures here");
    }
    let mut backend = CrosstermBackend::enter()?;
    let options = RunOptions {
        fps: 30,
        max_frames: None,
        max_duration: None,
    };
    run(&mut backend, &mut screen, options)?;
    Ok(())
}

/// What the picture on the screen was made from.
#[derive(PartialEq)]
struct Made {
    version: u64,
    settings: Settings,
    graphics: Option<Graphics>,
    size: (u16, u16),
}

struct Screen {
    player: Player,
    settings: Settings,
    graphics: Option<Graphics>,
    has_pictures: bool,
    painter: Painter,
    cells: CellGrid,
    picture: Option<Picture>,
    made: Option<Made>,
    /// The volume to go back to after muting.
    muted: Option<f32>,
    note: Option<&'static str>,
    start: Instant,
}

/// `1:05`, or `1:02:03` from an hour on.
fn clock(seconds: f64) -> String {
    let all = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A bar of `width` cells filled up to `done` of it.
fn bar(done: f64, width: usize) -> String {
    let full = (done.clamp(0.0, 1.0) * width as f64).round() as usize;
    "━".repeat(full) + &"─".repeat(width - full)
}

impl Screen {
    fn new(player: Player, settings: Settings) -> Self {
        Self {
            player,
            settings,
            graphics: None,
            has_pictures: false,
            painter: Painter::default(),
            cells: CellGrid::new(0, 0),
            picture: None,
            made: None,
            muted: None,
            note: None,
            start: Instant::now(),
        }
    }

    /// The size in pixels that the pictures are wanted at, to fill `cols` x `rows` cells.
    fn wanted(&self, cols: u16, rows: u16) -> (u32, u32) {
        let Some(video) = &self.player.info().video else {
            return (0, 0);
        };
        let picture = (video.width, video.height);
        match self.graphics {
            Some(graphics) if self.settings.mode == Mode::Pixel => {
                let area = graphics.picture(cols, rows);
                fit(picture, (area.width, area.height), 1.0)
            }
            _ => {
                // Where there are no real pictures, pixel mode is drawn as mosaic.
                let mode = match self.settings.mode {
                    Mode::Pixel => Mode::Mosaic,
                    mode => mode,
                };
                let (cw, ch) = mode.cell_pixels();
                let area = (u32::from(cols) * cw, u32::from(rows) * ch);
                fit(picture, area, mode.pixel_aspect())
            }
        }
    }

    fn draw(&mut self, grid: &mut CellGrid, now: Duration) {
        let (cols, rows) = (grid.cols(), grid.rows());
        let above = rows.saturating_sub(ROWS_BELOW);
        let (width, height) = self.wanted(cols, above);
        self.player.set_size(width, height);
        self.player.update(now);
        let made = Made {
            version: self.player.version(),
            settings: self.settings,
            graphics: self.graphics,
            size: (cols, above),
        };
        if self.made.as_ref() != Some(&made) {
            self.cells = CellGrid::new(cols, above);
            self.picture = match self.player.frame() {
                Some(frame) if self.settings.mode == Mode::Pixel && self.graphics.is_some() => self
                    .painter
                    .paint(frame, self.settings, self.graphics, &mut self.cells),
                // Decoded for the pixels of this mode, which may not be square: not fitted again.
                Some(frame) => {
                    let mut settings = self.settings;
                    if settings.mode == Mode::Pixel {
                        settings.mode = Mode::Mosaic;
                    }
                    self.painter
                        .paint_sized(frame, (width, height), settings, &mut self.cells);
                    None
                }
                None => None,
            };
            self.made = Some(made);
        }
        grid.clear();
        for row in 0..above {
            for col in 0..cols {
                if let Some(&cell) = self.cells.get(col, row) {
                    grid.set(col, row, cell);
                }
            }
        }
        if self.player.info().video.is_none() {
            self.title(grid, above);
        }
        if let Some(why) = self.player.error() {
            let style = Style {
                fg: Color::Indexed(9),
                bg: Color::Indexed(0),
                ..Style::default()
            };
            grid.put_text(1, above / 2 + 2, why, style);
        }
        self.controls(grid);
    }

    /// The middle of the screen for a file with no pictures.
    fn title(&self, grid: &mut CellGrid, rows: u16) {
        let codec = self.player.info().audio.as_ref().map(|a| a.codec.as_str());
        let lines = [
            self.player.name().to_string(),
            codec.map_or_else(String::new, |codec| match codec {
                "built-in" => "sound".to_string(),
                codec => format!("sound, {codec}"),
            }),
        ];
        for (i, line) in lines.iter().enumerate() {
            let width = width_of(line).min(usize::from(grid.cols()));
            let col = (usize::from(grid.cols()) - width) / 2;
            let row = (rows / 2).saturating_sub(1) + i as u16;
            grid.put_text(col as u16, row, line, Style::default());
        }
    }

    fn controls(&self, grid: &mut CellGrid) {
        let style = Style {
            fg: Color::Indexed(15),
            bg: Color::Indexed(0),
            ..Style::default()
        };
        let (cols, rows) = (grid.cols(), grid.rows());
        let blank = " ".repeat(usize::from(cols));
        for row in rows.saturating_sub(ROWS_BELOW)..rows {
            grid.put_text(0, row, &blank, style);
        }
        let player = &self.player;
        let state = if player.ended() {
            "ended  "
        } else if player.playing() {
            "playing"
        } else {
            "paused "
        };
        let volume = match self.muted {
            Some(_) => "muted".to_string(),
            None => format!("vol {:.0}%", f64::from(player.volume()) * 100.0),
        };
        let left = format!(" {state} {} ", clock(player.position()));
        let duration = player.duration().map_or_else(|| "?".into(), clock);
        let right = format!(" {duration}  {}x  {volume} ", player.speed());
        let room = usize::from(cols).saturating_sub(left.chars().count() + right.chars().count());
        let done = player
            .duration()
            .map_or(0.0, |d| player.position() / d.max(1e-9));
        let row = rows.saturating_sub(2);
        grid.put_text(0, row, &format!("{left}{}{right}", bar(done, room)), style);
        let video = player.info().video.is_some();
        let full = format!(
            " Space pause  Left/Right 5s  Up/Down volume  [ ] speed  {}  Q quit",
            if video { "1-7 mode" } else { "M mute" }
        );
        let keys = match self.note {
            Some(note) => format!(" {note}"),
            // In a narrow window, how to leave still shows.
            None if width_of(&full) > usize::from(cols) => {
                " Q quit  Space pause  arrows: seek, volume".to_string()
            }
            None if video => format!("{full}  · {}", player.name()),
            None => full,
        };
        grid.put_text(0, rows.saturating_sub(1), &keys, style);
    }

    fn seek_by(&mut self, seconds: f64) {
        let to = self.player.position() + seconds;
        self.player.seek(to);
    }

    fn change_volume(&mut self, by: f32) {
        self.muted = None;
        let volume = ((self.player.volume() + by) * 10.0).round() / 10.0;
        self.player.set_volume(volume.clamp(0.0, 2.0));
    }

    fn key(&mut self, key: Key) -> Control {
        self.note = None;
        match key {
            Key::Esc | Key::Char('q' | 'Q') => return Control::Quit,
            Key::Char(' ') => {
                if self.player.playing() {
                    self.player.pause();
                } else {
                    self.player.play();
                }
            }
            Key::Left => self.seek_by(-5.0),
            Key::Right => self.seek_by(5.0),
            Key::PageUp => self.seek_by(-60.0),
            Key::PageDown => self.seek_by(60.0),
            Key::Home | Key::Char('0') => self.player.seek(0.0),
            Key::Up => self.change_volume(0.1),
            Key::Down => self.change_volume(-0.1),
            Key::Char('m' | 'M') => match self.muted.take() {
                Some(volume) => self.player.set_volume(volume),
                None => {
                    self.muted = Some(self.player.volume());
                    self.player.set_volume(0.0);
                }
            },
            Key::Char(c @ ('[' | ']')) => {
                let now = self.player.speed();
                let next = if c == ']' {
                    SPEEDS.iter().find(|&&s| s > now)
                } else {
                    SPEEDS.iter().rev().find(|&&s| s < now)
                };
                if let Some(&speed) = next {
                    self.player.set_speed(speed);
                }
            }
            Key::Char(c @ '1'..='7') => {
                self.settings.mode = Mode::ALL[(c as usize) - ('1' as usize)];
            }
            Key::Char('8') => {
                if self.has_pictures {
                    self.settings.mode = Mode::Pixel;
                } else {
                    self.note = Some("8: this terminal cannot show real pictures");
                }
            }
            Key::Char('d' | 'D') => {
                self.settings.dither =
                    super::Viewer::next(&te_gfx::dither::Dither::ALL, self.settings.dither);
            }
            Key::Char('c' | 'C') => {
                self.settings.colors = super::Viewer::next(&ColorDepth::ALL, self.settings.colors);
            }
            _ => {}
        }
        Control::Continue
    }
}

/// Cells that a text takes.
fn width_of(text: &str) -> usize {
    text.chars()
        .map(|c| usize::from(te_core::cell::char_width(c)))
        .sum()
}

impl App for Screen {
    fn event(&mut self, event: &Event) -> Control {
        match event {
            Event::Key(k) if k.kind != KeyKind::Release && !k.ctrl && !k.alt => self.key(k.key),
            _ => Control::Continue,
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        self.graphics = info.graphics.or(self.graphics);
        self.has_pictures = self.graphics.is_some();
        let now = self.start.elapsed();
        self.draw(grid, now);
        Control::Continue
    }

    fn wants_pictures(&self) -> bool {
        true
    }

    fn picture(&mut self) -> Option<Picture> {
        self.picture.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_bars_are_written() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(65.9), "1:05");
        assert_eq!(clock(3723.0), "1:02:03");
        assert_eq!(bar(0.5, 4), "━━──");
        assert_eq!(bar(7.0, 2), "━━");
        assert_eq!(bar(0.0, 0), "");
    }

    /// A video of 16 x 9 keeps its shape in modes whose pixels are not square.
    #[test]
    fn a_video_keeps_its_proportions_in_every_mode() {
        let Some(tools) = Tools::find() else {
            let _ = io::Write::write_all(
                &mut io::stderr(),
                b"SKIPPED a_video_keeps_its_proportions_in_every_mode: ffmpeg is not installed\n",
            );
            return;
        };
        let clip = std::env::temp_dir().join(format!("tern-view-{}.mp4", std::process::id()));
        let made = std::process::Command::new(&tools.ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("color=white:size=160x90:rate=5:duration=1")
            .args(["-c:v", "mpeg4"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let audio = Audio::offline(48_000);
        for mode in Mode::ALL {
            let player = Player::open(&clip, &audio, Some(tools.clone()), true).unwrap();
            let settings = Settings {
                mode,
                colors: ColorDepth::TrueColor,
                dither: te_gfx::dither::Dither::None,
                sextants: true,
                octants: true,
            };
            let mut screen = Screen::new(player, settings);
            let mut grid = CellGrid::new(64, 40);
            screen.draw(&mut grid, Duration::ZERO);
            let image = te_gfx::raster::render(&grid);
            let lit = |x: u32, y: u32| image.get(x as i32, y as i32).is_some_and(|p| p.g > 128);
            let above = (40 - u32::from(ROWS_BELOW)) * te_gfx::raster::CELL_HEIGHT;
            let height = (0..above).filter(|&y| lit(image.width() / 2, y)).count() as f64;
            let width = (0..image.width()).filter(|&x| lit(x, above / 2)).count() as f64;
            for (cols, rows) in [(0, 0), (1, 1), (5, 2), (3, 30), (200, 3)] {
                screen.draw(&mut CellGrid::new(cols, rows), Duration::ZERO);
                assert_eq!(screen.player.error(), None, "{cols} x {rows}");
            }
            // ASCII draws with characters that have holes: only their reach is measured.
            if mode != Mode::Ascii && mode != Mode::Braille {
                let shape = width / height;
                assert!(
                    (1.6..1.95).contains(&shape),
                    "{}: {width} x {height}",
                    mode.name()
                );
            }
        }
        std::fs::remove_file(clip).unwrap();
    }

    #[test]
    fn a_sound_is_shown_and_the_keys_move_about_in_it() {
        let song = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../examples/assets/jukebox/music.ogg");
        let audio = Audio::offline(48_000);
        let mut player = Player::open(&song, &audio, None, true).unwrap();
        player.play();
        let settings = Settings {
            mode: Mode::Mosaic,
            colors: ColorDepth::TrueColor,
            dither: te_gfx::dither::Dither::None,
            sextants: true,
            octants: false,
        };
        let mut screen = Screen::new(player, settings);
        let mut grid = CellGrid::new(80, 24);
        screen.draw(&mut grid, Duration::ZERO);
        let text = te_gfx::raster::to_text(&grid);
        assert!(
            text.contains("music.ogg") && text.contains("sound"),
            "{text}"
        );
        assert!(
            text.contains("playing 0:00") && text.contains("Q quit"),
            "{text}"
        );
        screen.key(Key::Right);
        screen.key(Key::Char(' '));
        screen.key(Key::Down);
        screen.key(Key::Char(']'));
        screen.draw(&mut grid, Duration::ZERO);
        let text = te_gfx::raster::to_text(&grid);
        assert!(text.contains("paused  0:05"), "{text}");
        assert!(text.contains("1.25x  vol 90%"), "{text}");
        screen.key(Key::Char('m'));
        screen.draw(&mut grid, Duration::ZERO);
        assert!(te_gfx::raster::to_text(&grid).contains("muted"));
        screen.key(Key::Char('m'));
        assert_eq!(screen.player.volume(), 0.9);
        screen.key(Key::Home);
        assert_eq!(screen.player.position(), 0.0);
        screen.draw(&mut CellGrid::new(40, 10), Duration::ZERO);
        let mut narrow = CellGrid::new(40, 10);
        screen.draw(&mut narrow, Duration::ZERO);
        assert!(te_gfx::raster::to_text(&narrow).contains("Q quit"));
        // A window of hardly any size.
        for (cols, rows) in [(0, 0), (1, 1), (5, 2), (3, 30), (200, 1)] {
            screen.draw(&mut CellGrid::new(cols, rows), Duration::ZERO);
        }
        assert_eq!(screen.key(Key::Char('q')), Control::Quit);
    }
}
