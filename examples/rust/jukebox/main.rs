//! Example: music, sound effects, beeps and a little keyboard instrument, with a picture that
//! changes in the running program when its file changes on disk.
//!
//! Usage, from the `engine` folder:
//!   cargo run --release -p te-examples --example jukebox -- [--headless] [--frames N]
//!       [--seconds S] [--snapshot FILE.png]
//!
//! At start the pictures and sounds of `examples/assets/jukebox` are copied to `out/jukebox`, and the
//! program follows that copy: open `out/jukebox/picture.png` in any paint program, change it and save,
//! or press P to have the program write another picture over it.
//!
//! The music starts by itself. M music off and on · 1 2 3 effects · click the picture: an effect from that side · B beep ·
//! N noise · A S D F G H J K play notes · up/down volume of everything · left/right of the music ·
//! Q quits.
//!
//! `--headless` uses no terminal and no sound card: it plays the sounds into memory, changes the
//! picture file by itself and fails unless both can be checked. `--snapshot` implies it.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use te_assets::{Asset, Assets, Vfs};
use te_audio::{Audio, PlayOptions, Sound, Status, Voice, Wave, synth};
use te_core::logging;
use te_gfx::resample::{Filter, resize};
use te_gfx::{Framebuffer, Rgba};
use te_scene::{Game, GameOptions, Input, Screen, run_game};
use te_term::cell::{Color, Style};
use te_term::{Control, CrosstermBackend, HeadlessBackend, Key, MouseButton, RunStats};

const USAGE: &str = "Usage: jukebox [--headless] [--frames N] [--seconds S] [--snapshot FILE.png]";

/// Size of the virtual screen of a headless run, in cells.
const HEADLESS: (u16, u16) = (100, 34);
/// Samples per second of a headless run.
const RATE: u32 = 44_100;
/// The files the program plays and shows.
const FILES: [&str; 6] = [
    "picture.png",
    "picture-night.png",
    "music.ogg",
    "coin.wav",
    "jump.wav",
    "laser.wav",
];
/// The effects of keys 1 to 3, and how far to a side each sounds.
const EFFECTS: [(char, &str, f32); 3] =
    [('1', "coin", -0.8), ('2', "jump", 0.0), ('3', "laser", 0.8)];
/// Keys of the instrument and their notes, from middle C up.
const NOTES: [(char, f32); 8] = [
    ('a', 261.63),
    ('s', 293.66),
    ('d', 329.63),
    ('f', 349.23),
    ('g', 392.00),
    ('h', 440.00),
    ('j', 493.88),
    ('k', 523.25),
];

/// What a headless run hears and sees, to check itself at the end.
#[derive(Default)]
struct Heard {
    /// Loudest sample with only the music on, and with effects on top.
    peak: f32,
    music_peak: f32,
    /// A dot of the sky before and after the picture file changes.
    sky_before: Option<Rgba>,
    sky_after: Option<Rgba>,
}

struct Jukebox {
    assets: Assets,
    audio: Audio,
    folder: PathBuf,
    picture: Asset<Framebuffer>,
    effects: Vec<Asset<Sound>>,
    /// The picture at the size it is shown, and the version and size it was made from.
    shown: Option<(u64, (u32, u32), Framebuffer)>,
    /// Where the picture was last drawn: left, top, width, height.
    place: (i32, i32, u32, u32),
    instrument: synth::Voice,
    held: Vec<(char, Voice)>,
    night: bool,
    note: String,
    /// Steps of logic run.
    steps: u64,
    /// Set in a headless run.
    heard: Option<Heard>,
}

/// Copies the sample files into `folder`, the one the program follows.
fn prepare(folder: &Path) -> io::Result<()> {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/assets/jukebox");
    std::fs::create_dir_all(folder)?;
    for name in FILES {
        std::fs::copy(samples.join(name), folder.join(name))
            .map_err(|e| io::Error::other(format!("{name}: {e}")))?;
    }
    Ok(())
}

impl Jukebox {
    fn new(folder: &Path, headless: bool) -> io::Result<Self> {
        prepare(folder)?;
        let mut assets = Assets::new(Vfs::new(folder));
        assets.watch();
        let picture = assets.image("picture.png").map_err(io::Error::other)?;
        let effects = EFFECTS
            .iter()
            .map(|(_, name, _)| assets.sound(&format!("{name}.wav")))
            .collect::<Result<_, _>>()
            .map_err(io::Error::other)?;
        let audio = if headless {
            Audio::offline(RATE)
        } else {
            Audio::open()
        };
        audio.bus_of(te_audio::BusName::Master).set_volume(0.8);
        audio.music().set_volume(0.7);
        Ok(Self {
            assets,
            audio,
            folder: folder.to_path_buf(),
            picture,
            effects,
            shown: None,
            place: (0, 0, 0, 0),
            instrument: synth::Voice::new(Wave::Triangle, (0.01, 0.1, 0.6, 0.2)),
            held: Vec::new(),
            night: false,
            note: "Ready".into(),
            steps: 0,
            heard: headless.then(Heard::default),
        })
    }

    fn music(&mut self) {
        let music = self.audio.music();
        if music.is_playing() {
            music.stop(1.0);
            self.note = "Music off".into();
        } else {
            match self.assets.play_music(&self.audio, "music.ogg", true, 1.0) {
                Ok(()) => self.note = "Music on".into(),
                Err(e) => self.note = e.to_string(),
            }
        }
    }

    fn effect(&mut self, index: usize, pan: f32) {
        let (_, name, _) = EFFECTS[index];
        self.effects[index].get().play_with(
            &self.audio,
            PlayOptions {
                pan,
                ..PlayOptions::default()
            },
        );
        let side = if pan < -0.2 {
            "left"
        } else if pan > 0.2 {
            "right"
        } else {
            "middle"
        };
        self.note = format!("Effect: {name}, {side}");
    }

    /// Writes the other picture over the one being shown, as a paint program would when saving.
    fn change_picture_file(&mut self) {
        self.night = !self.night;
        let source = if self.night {
            "picture-night.png"
        } else {
            "picture.png"
        };
        let samples =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/assets/jukebox");
        match std::fs::copy(samples.join(source), self.folder.join("picture.png")) {
            Ok(_) => self.note = "Wrote a new picture.png on disk".into(),
            Err(e) => self.note = format!("could not write the picture: {e}"),
        }
    }

    /// What a headless run does instead of a person, one thing at a time.
    fn pretend(&mut self) {
        match self.steps {
            30 => self.effect(0, -0.8),
            40 => self.change_picture_file(),
            50 => self.effect(1, 0.0),
            60 => self.effect(2, 0.8),
            70 => {
                self.audio.beep(880.0, 0.1, Wave::Square, 0.5);
            }
            80 => {
                self.instrument.play(&self.audio, 440.0, 0.5).stop();
            }
            _ => {}
        }
    }

    fn keys(&mut self, input: &Input) {
        if input.key_pressed(Key::Char('m')) {
            self.music();
        }
        for (i, (key, _, pan)) in EFFECTS.iter().enumerate() {
            if input.key_pressed(Key::Char(*key)) {
                self.effect(i, *pan);
            }
        }
        if input.key_pressed(Key::Char('b')) {
            self.audio.beep(880.0, 0.15, Wave::Square, 0.4);
            self.note = "Beep".into();
        }
        if input.key_pressed(Key::Char('n')) {
            self.audio.beep(600.0, 0.3, Wave::Noise, 0.5);
            self.note = "Noise".into();
        }
        for (key, freq) in NOTES {
            if input.key_pressed(Key::Char(key)) {
                let voice = self.instrument.play(&self.audio, freq, 0.5);
                self.held.push((key, voice));
                self.note = format!("Note {freq:.0} Hz");
            }
        }
        // A note lasts as long as its key is held.
        self.held.retain(|(key, voice)| {
            let down = input.key_down(Key::Char(*key));
            if !down {
                voice.stop();
            }
            down
        });
        if input.key_pressed(Key::Char('p')) {
            self.change_picture_file();
        }
        let master = self.audio.bus_of(te_audio::BusName::Master);
        if input.key_pressed(Key::Up) {
            master.set_volume(master.volume() + 0.1);
        }
        if input.key_pressed(Key::Down) {
            master.set_volume(master.volume() - 0.1);
        }
        let music = self.audio.music();
        if input.key_pressed(Key::Right) {
            music.set_volume(music.volume() + 0.1);
        }
        if input.key_pressed(Key::Left) {
            music.set_volume(music.volume() - 0.1);
        }
        let mouse = input.mouse();
        let (x, y, w, h) = self.place;
        if mouse.pressed(MouseButton::Left)
            && w > 0
            && (x as f32..(x + w as i32) as f32).contains(&mouse.x)
            && (y as f32..(y + h as i32) as f32).contains(&mouse.y)
        {
            let pan = (mouse.x - x as f32) / w as f32 * 2.0 - 1.0;
            self.effect(0, pan);
        }
    }

    /// In a headless run, mixes the sound of one step and keeps how loud it was.
    fn listen(&mut self, dt: f32) {
        let Some(heard) = &mut self.heard else {
            return;
        };
        let mut samples = vec![0.0; (dt * RATE as f32).round() as usize * 2];
        self.audio.render(&mut samples);
        let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        heard.peak = heard.peak.max(peak);
        // Before the first effect only the music sounds.
        if self.steps < 30 {
            heard.music_peak = heard.music_peak.max(peak);
        }
    }
}

impl Game for Jukebox {
    fn update(&mut self, input: &Input, dt: f32) -> Control {
        if input.key_pressed(Key::Char('q')) || input.key_pressed(Key::Esc) {
            return Control::Quit;
        }
        self.steps += 1;
        // Loads again what changed on disk; the handles held here then give the new contents.
        for change in self.assets.poll() {
            self.note = match change.error {
                None => format!("{} changed on disk: loaded again", change.path),
                Some(error) => error,
            };
        }
        // The music starts by itself.
        if self.steps == 1 {
            self.music();
        }
        if self.heard.is_some() {
            self.pretend();
        }
        self.keys(input);
        self.listen(dt);
        Control::Continue
    }

    fn draw(&mut self, screen: &mut Screen, _input: &Input) {
        let aspect = screen.pixel_aspect();
        let (width, height) = (screen.width(), screen.height());
        screen.canvas.cls(Rgba::rgb(18, 20, 34));

        let picture = self.picture.get();
        let cell_height = height / u32::from(screen.rows().max(1));
        let (top, bottom) = (cell_height * 4, cell_height * 2);
        // As large as fits between the lines of text, keeping its shape on screen.
        let room = (width, height.saturating_sub(top + bottom));
        let ratio = picture.width() as f32 / picture.height().max(1) as f32 / aspect;
        let h = (room.0 as f32 / ratio).min(room.1 as f32).max(1.0);
        let size = ((h * ratio).round().max(1.0) as u32, h.round() as u32);
        let version = self.picture.version();
        if self
            .shown
            .as_ref()
            .is_none_or(|(v, s, _)| (*v, *s) != (version, size))
        {
            let scaled = resize(&picture, size.0, size.1, Filter::Nearest);
            self.shown = Some((version, size, scaled));
        }
        if let Some((_, _, scaled)) = &self.shown {
            let x = (width.saturating_sub(size.0) / 2) as i32;
            let y = (top + room.1.saturating_sub(size.1) / 2) as i32;
            self.place = (x, y, size.0, size.1);
            screen.canvas.blit(scaled, x, y);
        }
        if let Some(heard) = &mut self.heard {
            let (x, y, w, h) = self.place;
            let sky = screen.canvas.get(x + w as i32 / 2, y + h as i32 / 20);
            if version == 0 {
                heard.sky_before = sky;
            } else {
                heard.sky_after = sky;
            }
        }

        let style = Style {
            fg: Color::Rgb(255, 255, 255),
            ..Style::default()
        };
        let dim = Style {
            fg: Color::Rgb(150, 160, 190),
            ..Style::default()
        };
        screen.text(
            1,
            0,
            "M music · 1 2 3 effects · B beep · N noise · A-K notes · arrows volume · Q quit",
            style,
        );
        screen.text(
            1,
            1,
            "P changes the picture file · or edit out/jukebox/picture.png and save",
            style,
        );
        let device = match self.audio.status() {
            Status::Starting => "opening the sound device...".to_string(),
            Status::Playing(name) => format!("sound card, {name}"),
            Status::Silent(why) => format!("no sound: {why}"),
            Status::Offline => "no sound card used (headless)".to_string(),
        };
        screen.text(1, 2, device, dim);
        let rows = screen.rows();
        screen.text(1, rows.saturating_sub(2), self.note.clone(), style);
        let volumes = format!(
            "Volume {:.0} % · music {:.0} % · picture version {}",
            self.audio.bus_of(te_audio::BusName::Master).volume() * 100.0,
            self.audio.music().volume() * 100.0,
            version + 1,
        );
        screen.text(1, rows.saturating_sub(1), volumes, dim);
    }
}

struct Args {
    options: GameOptions,
    headless: bool,
    snapshot: Option<PathBuf>,
}

fn read_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        options: GameOptions::default(),
        headless: false,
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
                let n = value()?.parse().map_err(|_| "--frames needs a number")?;
                out.options.max_frames = Some(n);
            }
            "--seconds" => {
                let s: f64 = value()?.parse().map_err(|_| "--seconds needs a number")?;
                out.options.max_duration = Duration::try_from_secs_f64(s.max(0.0)).ok();
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if out.headless && out.options.max_frames.is_none() && out.options.max_duration.is_none() {
        out.options.max_frames = Some(120);
    }
    Ok(out)
}

fn play(game: &mut Jukebox, args: &Args) -> io::Result<RunStats> {
    if !args.headless {
        let mut backend = CrosstermBackend::enter()?;
        return run_game(&mut backend, game, args.options);
    }
    let mut backend = HeadlessBackend::new(HEADLESS.0, HEADLESS.1);
    let stats = run_game(&mut backend, game, args.options)?;
    if let Some(path) = &args.snapshot {
        let picture = te_gfx::raster::render(backend.screen());
        te_gfx::io::save_png(&picture, path).map_err(io::Error::other)?;
    }
    Ok(stats)
}

/// What a headless run must have heard and seen.
fn check(game: &Jukebox) -> Result<String, String> {
    let Some(heard) = &game.heard else {
        return Ok(String::new());
    };
    if game.steps < 110 {
        return Err(format!(
            "too short to check anything: {} steps of 110",
            game.steps
        ));
    }
    if heard.music_peak < 0.05 {
        return Err("the music was not heard".into());
    }
    if heard.peak <= heard.music_peak {
        return Err("the effects were not heard".into());
    }
    let changed = game.picture.version() > 0;
    match (changed, heard.sky_before, heard.sky_after) {
        (true, Some(before), Some(after)) if before != after => Ok(format!(
            "Music peak {:.2}, with effects {:.2}. The picture changed on disk and on screen: sky \
             #{:02x}{:02x}{:02x} then #{:02x}{:02x}{:02x}.",
            heard.music_peak, heard.peak, before.r, before.g, before.b, after.r, after.g, after.b
        )),
        _ => Err("the change of the picture file did not reach the screen".into()),
    }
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
    let folder = Path::new("out/jukebox");
    let result = Jukebox::new(folder, args.headless).and_then(|mut game| {
        let stats = play(&mut game, &args)?;
        Ok((game, stats))
    });
    let (game, stats) = match result {
        Ok(done) => done,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "Frames: {}, average fps: {:.1}, sound: {:?}",
        stats.frames,
        stats.avg_fps,
        game.audio.status()
    );
    match check(&game) {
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
    fn a_headless_run_hears_the_sounds_and_sees_the_new_picture() {
        let folder = std::env::temp_dir().join(format!("te-jukebox-{}", std::process::id()));
        let args = read_args(["--headless".to_string()].into_iter()).unwrap();
        let mut game = Jukebox::new(&folder, true).unwrap();
        play(&mut game, &args).unwrap();
        check(&game).unwrap();
        drop(game);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
