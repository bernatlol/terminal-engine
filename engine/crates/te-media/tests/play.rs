//! The player against real files. The ones that need `ffmpeg` to make and play their files say
//! that they are skipped where it is not installed.
//!
//! Time is simulated: the sound is rendered step by step by an offline mixer and the player is
//! "stepped", so the results do not depend on how fast the machine is.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use te_audio::Audio;
use te_media::{MediaError, Player, Tools};

const RATE: u32 = 48_000;

/// `ffmpeg`, or a note that the test does nothing here.
fn tools(test: &str) -> Option<Tools> {
    let tools = Tools::find();
    if tools.is_none() {
        // Written past the capture of the test runner, so that it is seen.
        let _ = writeln!(std::io::stderr(), "SKIPPED {test}: ffmpeg is not installed");
    }
    tools
}

/// A folder of its own, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("te-media-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `ffmpeg` to make a test file.
fn make(tools: &Tools, args: &[&str], out: &Path) {
    let status = Command::new(&tools.ffmpeg)
        .args(["-nostdin", "-v", "error", "-y"])
        .args(args)
        .arg(out)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "ffmpeg could not make {}", out.display());
}

fn lavfi(source: &str) -> [&str; 4] {
    ["-f", "lavfi", "-i", source]
}

/// A clip of `seconds` whose picture gets lighter by 20 each second, with a 440 Hz tone.
fn steps(tools: &Tools, out: &Path, seconds: u32) {
    let video = format!(
        "color=black:size=64x36:rate=10:duration={seconds},\
         geq=lum='20+20*floor(T)':cb=128:cr=128"
    );
    let sound = format!("sine=frequency=440:sample_rate=48000:duration={seconds}");
    let mut args = lavfi(&video).to_vec();
    args.extend(lavfi(&sound));
    args.extend(["-c:v", "mpeg4", "-q:v", "2", "-c:a", "aac"]);
    make(tools, &args, out);
}

/// Plays a player step by step, as a program with no clock of its own does.
struct Run {
    audio: Audio,
    player: Player,
    now: Duration,
    out: Vec<f32>,
}

/// Steps per second.
const STEPS: u32 = 30;

impl Run {
    fn new(path: &Path, tools: Option<Tools>) -> Self {
        let audio = Audio::offline(RATE);
        let mut player = Player::open(path, &audio, tools, true).expect("the file opens");
        player.set_size(64, 36);
        Self {
            audio,
            player,
            now: Duration::ZERO,
            out: vec![0.0; (RATE / STEPS) as usize * 2],
        }
    }

    /// Lets one step of time go by: the sound card takes its samples, then the picture is chosen.
    fn step(&mut self) {
        self.audio.render(&mut self.out);
        self.now += Duration::from_secs(1) / STEPS;
        self.player.update(self.now);
        assert_eq!(self.player.error(), None);
    }

    fn start(&mut self) {
        self.player.play();
        self.player.update(self.now);
    }

    fn seconds(&mut self, seconds: f64) {
        for _ in 0..(seconds * f64::from(STEPS)).round() as u32 {
            self.step();
        }
    }

    /// Lets time go by without saying anything about errors, until it no longer plays.
    fn until_stopped(&mut self, most: f64) {
        for _ in 0..(most * f64::from(STEPS)) as u32 {
            if !self.player.playing() {
                return;
            }
            self.audio.render(&mut self.out);
            self.now += Duration::from_secs(1) / STEPS;
            self.player.update(self.now);
        }
        panic!("still plays at {}", self.player.position());
    }

    /// The pitch of what is heard over the next `seconds`.
    fn pitch(&mut self, seconds: f64) -> f64 {
        let mut samples = Vec::new();
        for _ in 0..(seconds * f64::from(STEPS)).round() as u32 {
            self.step();
            samples.extend(self.out.chunks_exact(2).map(|pair| pair[0]));
        }
        let crossings = samples
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count();
        crossings as f64 / (samples.len() as f64 / f64::from(RATE))
    }

    /// The lightness of the middle of the picture.
    fn light(&self) -> u8 {
        let frame = self.player.frame().expect("a picture");
        let middle = frame.get(frame.width() as i32 / 2, frame.height() as i32 / 2);
        middle.expect("a pixel").g
    }

    fn loudest(&self) -> f32 {
        self.out.iter().fold(0.0, |a, b| a.max(b.abs()))
    }
}

/// The second that a picture of [`steps`] belongs to, from its lightness.
fn second(light: u8) -> i32 {
    // The lightness of the file goes from 16 (black) to 235 (white) on the screen.
    let lum = f64::from(light) * 219.0 / 255.0 + 16.0;
    ((lum - 20.0) / 20.0).round() as i32
}

/// Sound and picture of five minutes, compared by what comes out: a flash of the picture and a beep
/// at the start of each second.
#[test]
fn five_minutes_stay_in_sync() {
    let Some(tools) = tools("five_minutes_stay_in_sync") else {
        return;
    };
    let folder = Folder::new("sync");
    let clip = folder.file("flashes.mp4");
    let video = "color=black:size=64x36:rate=30:duration=300,\
                 drawbox=color=white:t=fill:enable='lt(mod(t+0.001,1),0.1)'";
    let sound = "aevalsrc='if(lt(mod(t,1),0.1),0.5*sin(2*PI*1000*t),0)':s=48000:d=300";
    let mut args = lavfi(video).to_vec();
    args.extend(lavfi(sound));
    args.extend(["-c:v", "mpeg4", "-q:v", "5", "-c:a", "aac", "-b:a", "96k"]);
    make(&tools, &args, &clip);

    let mut run = Run::new(&clip, Some(tools));
    let length = run.player.duration().expect("a length");
    assert!((length - 300.0).abs() < 0.2, "{length}");
    run.start();

    let (mut beeps, mut flashes) = (Vec::new(), Vec::new());
    let (mut quiet, mut dark) = (u32::MAX, true);
    let mut samples = 0u64;
    while !run.player.ended() {
        run.step();
        assert!(run.now < Duration::from_secs(310), "it never ended");
        for pair in run.out.chunks_exact(2) {
            if pair[0].abs() > 0.2 {
                // The first loud sample after a silence.
                if quiet > RATE / 2 {
                    beeps.push(samples as f64 / f64::from(RATE));
                }
                quiet = 0;
            } else {
                quiet = quiet.saturating_add(1);
            }
            samples += 1;
        }
        if run.player.frame().is_some() {
            let lit = run.light() > 128;
            if lit && dark {
                flashes.push(run.now.as_secs_f64());
            }
            dark = !lit;
        }
    }
    let stats = run.player.stats();
    assert_eq!(beeps.len(), 300, "beeps");
    assert_eq!(flashes.len(), 300, "flashes");
    let late: Vec<f64> = flashes.iter().zip(&beeps).map(|(f, b)| f - b).collect();
    let worst = late.iter().fold(0.0f64, |a, &b| a.max(b.abs()));
    let mean = |part: &[f64]| part.iter().sum::<f64>() / part.len() as f64;
    let (first, last) = (mean(&late[..30]), mean(&late[270..]));
    let _ = writeln!(
        std::io::stderr(),
        "sync over {:.1} s: picture after sound by {:.1} ms in the first 30 s and {:.1} ms in the \
         last 30 s, {:.1} ms at most; {} pictures shown, {} dropped",
        run.now.as_secs_f64(),
        first * 1000.0,
        last * 1000.0,
        worst * 1000.0,
        stats.shown,
        stats.dropped,
    );
    // Within two pictures of 30 a second, and no worse at the end than at the start.
    assert!(worst < 0.067, "{worst}");
    assert!((last - first).abs() < 0.010, "drift from {first} to {last}");
    assert!((run.player.position() - length).abs() < 0.05);
    assert!(stats.shown + stats.dropped >= 8990, "{stats:?}");
    assert!(stats.dropped < 90, "{stats:?}");
}

#[test]
fn pausing_seeking_and_changing_the_speed_keep_picture_and_sound_together() {
    let Some(tools) = tools("pausing_seeking_and_changing_the_speed") else {
        return;
    };
    let folder = Folder::new("seek");
    let clip = folder.file("steps.mp4");
    steps(&tools, &clip, 10);
    let mut run = Run::new(&clip, Some(tools));

    // Paused at the start: the first picture, and silence.
    run.player.update(run.now);
    run.step();
    assert_eq!(second(run.light()), 0);
    assert_eq!(run.loudest(), 0.0);
    assert_eq!(run.player.position(), 0.0);

    run.start();
    run.seconds(2.5);
    assert!(
        (run.player.position() - 2.5).abs() < 0.05,
        "{}",
        run.player.position()
    );
    assert_eq!(second(run.light()), 2);
    assert!(run.loudest() > 0.05);

    run.player.pause();
    let version = run.player.version();
    run.seconds(2.0);
    assert!((run.player.position() - 2.5).abs() < 0.05);
    assert_eq!(run.loudest(), 0.0);
    assert_eq!(run.player.version(), version);

    // Seeking while paused shows the picture of there.
    run.player.seek(7.3);
    run.player.update(run.now);
    run.step();
    assert_eq!(second(run.light()), 7);
    assert_eq!(run.loudest(), 0.0);
    assert_eq!(run.player.position(), 7.3);

    run.start();
    run.seconds(1.0);
    assert!(
        (run.player.position() - 8.3).abs() < 0.06,
        "{}",
        run.player.position()
    );
    assert_eq!(second(run.light()), 8);

    // Twice as fast: two seconds of the file in one, at the same tone.
    run.player.seek(1.0);
    run.player.set_speed(2.0);
    run.player.update(run.now);
    run.seconds(2.0);
    assert!(
        (run.player.position() - 5.0).abs() < 0.15,
        "{}",
        run.player.position()
    );
    assert!((4..=5).contains(&second(run.light())), "{}", run.light());
    let crossings = run
        .out
        .chunks_exact(2)
        .map(|p| p[0])
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
        .count();
    let heard = crossings as u32 * STEPS;
    assert!((390..=510).contains(&heard), "{heard} Hz");

    // Half as fast.
    run.player.set_speed(0.25);
    let at = run.player.position();
    run.player.update(run.now);
    run.seconds(2.0);
    assert!(
        (run.player.position() - at - 0.5).abs() < 0.1,
        "{}",
        run.player.position()
    );

    // To the end, and again from the start.
    run.player.set_speed(1.0);
    run.player.seek(1000.0);
    assert_eq!(run.player.position(), run.player.duration().unwrap());
    run.player.seek(9.5);
    run.player.update(run.now);
    run.seconds(1.0);
    assert!(run.player.ended() && !run.player.playing());
    assert_eq!(second(run.light()), 9);
    assert!(run.player.processes().is_empty());
    run.player.play();
    run.player.update(run.now);
    run.seconds(0.5);
    assert!(run.player.playing());
    assert_eq!(second(run.light()), 0);
}

#[test]
fn a_new_size_decodes_at_it_from_the_same_place() {
    let Some(tools) = tools("a_new_size_decodes_at_it_from_the_same_place") else {
        return;
    };
    let folder = Folder::new("resize");
    let clip = folder.file("steps.mp4");
    steps(&tools, &clip, 6);
    let mut run = Run::new(&clip, Some(tools));
    run.start();
    run.seconds(3.5);
    run.player.set_size(20, 12);
    run.player.update(run.now);
    run.step();
    let frame = run.player.frame().unwrap();
    assert_eq!((frame.width(), frame.height()), (20, 12));
    assert_eq!(second(run.light()), 3);
    // With no size, no pictures are decoded, and the sound goes on.
    run.player.set_size(0, 0);
    run.seconds(1.0);
    assert_eq!(run.player.processes().len(), 1);
    assert!(run.loudest() > 0.05);
}

#[test]
fn a_video_with_no_sound_and_a_sound_shorter_than_its_video_play_to_the_end() {
    let Some(tools) = tools("a_video_with_no_sound_and_a_short_sound") else {
        return;
    };
    let folder = Folder::new("silent");
    let silent = folder.file("silent.mp4");
    let video = "color=black:size=64x36:rate=10:duration=3,geq=lum='20+20*floor(T)':cb=128:cr=128";
    let mut args = lavfi(video).to_vec();
    args.extend(["-c:v", "mpeg4", "-q:v", "2"]);
    make(&tools, &args, &silent);
    let short = folder.file("short.mkv");
    let mut args = lavfi(video).to_vec();
    args.extend(lavfi("sine=frequency=440:duration=1"));
    args.extend(["-c:v", "mpeg4", "-q:v", "2", "-c:a", "pcm_s16le"]);
    make(&tools, &args, &short);

    for clip in [silent, short] {
        let mut run = Run::new(&clip, Some(tools.clone()));
        assert!((run.player.duration().unwrap() - 3.0).abs() < 0.1);
        run.start();
        run.seconds(2.5);
        assert!(
            (run.player.position() - 2.5).abs() < 0.1,
            "{}",
            run.player.position()
        );
        assert_eq!(second(run.light()), 2);
        run.seconds(1.0);
        assert!(run.player.ended(), "{}", clip.display());
    }
}

/// A file may hold more sound than pictures: past the last picture it is not an error.
#[test]
fn seeking_past_the_end_of_the_pictures_is_not_a_failure() {
    let Some(tools) = tools("seeking_past_the_end_of_the_pictures_is_not_a_failure") else {
        return;
    };
    let folder = Folder::new("longer");
    let clip = folder.file("longer.mkv");
    let mut args = lavfi("color=white:size=64x36:rate=10:duration=2").to_vec();
    args.extend(lavfi("sine=frequency=440:duration=8"));
    args.extend(["-c:v", "mpeg4", "-c:a", "pcm_s16le"]);
    make(&tools, &args, &clip);
    let mut run = Run::new(&clip, Some(tools));
    run.player.seek(5.0);
    run.start();
    run.seconds(1.0);
    assert!(run.loudest() > 0.05);
    assert!(
        (run.player.position() - 6.0).abs() < 0.1,
        "{}",
        run.player.position()
    );
    run.seconds(3.0);
    assert!(run.player.ended());
}

/// Whether this `ffmpeg` can write with an encoder; if not, a note.
fn encodes(tools: &Tools, encoder: &str) -> bool {
    let list = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output()
        .expect("ffmpeg runs");
    let found = String::from_utf8_lossy(&list.stdout)
        .split_whitespace()
        .any(|word| word == encoder);
    if !found {
        let _ = writeln!(std::io::stderr(), "SKIPPED a part: ffmpeg has no {encoder}");
    }
    found
}

/// Pictures that tell their second by their lightness (a strip on top keeps each one different).
fn seconds_in_light(seconds: u32) -> String {
    format!(
        "color=black:size=64x36:rate=25:duration={seconds},\
         geq=lum='if(lt(Y\\,4)\\,mod(N*9+X*3\\,255)\\,20+20*mod(floor(T)\\,11))':cb=128:cr=128"
    )
}

/// The containers in which `ffmpeg` cannot go straight to a place: after every way of starting the
/// decoders again the picture and the sound are those of the place.
#[test]
fn seeking_shows_the_right_picture_and_sound_in_transport_program_and_ogg_files() {
    let Some(tools) = tools("seeking_in_transport_program_and_ogg_files") else {
        return;
    };
    let folder = Folder::new("containers");
    let video = seconds_in_light(36);
    let sound = "aevalsrc='0.5*sin(2*PI*(300+100*mod(floor(t)\\,11))*t)':s=48000:d=36";
    // Sixteen seconds between the pictures that stand on their own, in the transport stream.
    let kinds: [(&str, &str, &[&str]); 3] = [
        (
            "long.ts",
            "mpeg2video",
            &["-g", "400", "-sc_threshold", "1000000000", "-c:a", "aac"],
        ),
        (
            "film.mpg",
            "mpeg2video",
            &["-g", "250", "-sc_threshold", "1000000000", "-c:a", "mp2"],
        ),
        ("film.ogv", "libtheora", &["-q:v", "7", "-c:a", "libvorbis"]),
    ];
    for (name, encoder, rest) in kinds {
        if !encodes(&tools, encoder) {
            continue;
        }
        let clip = folder.file(name);
        let mut args = lavfi(&video).to_vec();
        args.extend(lavfi(sound));
        args.extend(["-c:v", encoder]);
        args.extend(rest);
        make(&tools, &args, &clip);

        let mut run = Run::new(&clip, Some(tools.clone()));
        let check = |run: &mut Run, at: f64, what: &str| {
            let expected = (at.floor() as i32) % 11;
            assert_eq!(second(run.light()), expected, "{name}, {what} at {at}");
        };
        let hear = |run: &mut Run, at: f64, what: &str| {
            let heard = run.pitch(0.3);
            let expected = f64::from(300 + 100 * ((at.floor() as i32) % 11));
            assert!(
                (heard - expected).abs() < 40.0,
                "{name}, {what} at {at}: {heard} Hz, not {expected}"
            );
        };
        for at in [3.2, 23.2, 33.2, 13.2] {
            run.player.seek(at);
            run.player.update(run.now);
            run.step();
            check(&mut run, at, "paused after seeking");
            run.start();
            hear(&mut run, at, "playing after seeking");
            run.seconds(1.0);
            let at = run.player.position();
            check(&mut run, at, "a while after seeking");
            run.player.pause();
        }
        // A new speed, a new size and a suspended player start the decoders again too.
        run.player.seek(20.1);
        run.start();
        run.player.set_speed(2.0);
        run.player.update(run.now);
        run.seconds(0.5);
        let at = run.player.position();
        check(&mut run, at, "after a new speed");
        run.player.set_speed(1.0);
        run.player.pause();
        run.player.seek(27.2);
        run.start();
        run.player.set_size(32, 18);
        run.player.update(run.now);
        run.step();
        let at = run.player.position();
        check(&mut run, at, "after a new size");
        run.player.suspend();
        run.player.update(run.now);
        let at = run.player.position();
        hear(&mut run, at, "after being suspended");
        let at = run.player.position();
        check(&mut run, at, "after being suspended");
    }
}

/// A bare stream says no times: a place in it is found by decoding up to it.
#[test]
fn seeking_in_a_bare_stream_shows_the_picture_of_there() {
    let Some(tools) = tools("seeking_in_a_bare_stream") else {
        return;
    };
    let folder = Folder::new("bare");
    let video = seconds_in_light(10);
    for (name, encoder, format) in [
        ("raw.h264", "libx264", "h264"),
        ("raw.m4v", "mpeg4", "m4v"),
        ("raw.m2v", "mpeg2video", "mpeg2video"),
    ] {
        if !encodes(&tools, encoder) {
            continue;
        }
        let clip = folder.file(name);
        let mut args = lavfi(&video).to_vec();
        args.extend(["-c:v", encoder, "-pix_fmt", "yuv420p", "-f", format]);
        make(&tools, &args, &clip);
        let mut run = Run::new(&clip, Some(tools.clone()));
        run.player.seek(7.2);
        run.player.update(run.now);
        run.step();
        assert_eq!(second(run.light()), 7, "{name}");
        run.start();
        run.seconds(1.0);
        assert_eq!(second(run.light()), 8, "{name}");
    }
}

#[test]
fn a_file_that_is_cut_short_says_so() {
    let Some(tools) = tools("a_file_that_is_cut_short_says_so") else {
        return;
    };
    let folder = Folder::new("cut");
    let whole = folder.file("whole.mp4");
    let video = seconds_in_light(20);
    let mut args = lavfi(&video).to_vec();
    args.extend(lavfi("sine=frequency=440:duration=20"));
    args.extend(["-c:v", "mpeg4", "-q:v", "2", "-c:a", "aac"]);
    args.extend(["-movflags", "+faststart"]);
    make(&tools, &args, &whole);
    let bytes = std::fs::read(&whole).unwrap();
    let clip = folder.file("cut.mp4");
    std::fs::write(&clip, &bytes[..bytes.len() * 2 / 5]).unwrap();

    let mut run = Run::new(&clip, Some(tools));
    run.start();
    run.until_stopped(30.0);
    let at = run.player.position();
    assert!(run.player.ended());
    assert!((3.0..12.0).contains(&at), "{at}");
    let why = run.player.error().expect("a message").to_string();
    assert!(why.contains("cut short"), "{why}");
    // Past the cut there is nothing at all.
    run.player.seek(17.0);
    run.start();
    run.until_stopped(10.0);
    assert!(run.player.ended());
    assert!(run.player.error().is_some());
    // From the start it plays again as far as it goes.
    run.player.play();
    assert_eq!((run.player.position(), run.player.error()), (0.0, None));
}

/// Needs no `ffmpeg`: the same with the engine's own decoders.
#[test]
fn a_cut_sound_says_so_without_ffmpeg() {
    let folder = Folder::new("cut-sound");
    let clip = folder.file("cut.wav");
    let samples: u32 = 8000 * 10;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + samples * 2).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    for part in [16u32, 0x0001_0001, 8000, 16000, 0x0010_0002] {
        bytes.extend(part.to_le_bytes());
    }
    bytes.extend(b"data");
    bytes.extend((samples * 2).to_le_bytes());
    bytes.resize(bytes.len() + samples as usize, 0);
    std::fs::write(&clip, &bytes).unwrap();
    let mut run = Run::new(&clip, None);
    run.start();
    run.until_stopped(20.0);
    assert!(run.player.ended());
    assert!(run.player.position() < 8.0, "{}", run.player.position());
    let why = run.player.error().expect("a message");
    assert!(why.contains("cut short"), "{why}");
}

/// A decoder that dies is not taken for the end of the file: both stop, and play starts them again.
#[cfg(unix)]
#[test]
fn a_decoder_that_dies_stops_the_player_and_says_so() {
    let Some(tools) = tools("a_decoder_that_dies_stops_the_player_and_says_so") else {
        return;
    };
    let folder = Folder::new("dies");
    let clip = folder.file("steps.mp4");
    steps(&tools, &clip, 30);
    // The sound decoder is the first, the picture decoder the second.
    for which in [0, 1] {
        let mut run = Run::new(&clip, Some(tools.clone()));
        run.start();
        run.seconds(1.0);
        let id = run.player.processes()[which];
        let killed = Command::new("kill")
            .args(["-9", &id.to_string()])
            .status()
            .expect("kill runs");
        assert!(killed.success());
        run.until_stopped(15.0);
        assert!(!run.player.ended(), "{which}");
        let at = run.player.position();
        assert!((1.0..8.0).contains(&at), "{which}: {at}");
        let why = run.player.error().expect("a message").to_string();
        assert!(why.contains("decoder stopped"), "{why}");
        assert!(run.player.processes().is_empty());
        // The picture of the place may be decoded again, but nothing moves.
        run.now += Duration::from_secs(1);
        run.player.update(run.now);
        assert_eq!(run.player.position(), at);
        run.start();
        assert_eq!(run.player.error(), None);
        run.seconds(1.0);
        assert!(run.player.playing() && run.loudest() > 0.05);
        let position = run.player.position();
        assert!(
            (position - at - 1.0).abs() < 0.05,
            "{which}: {position} from {at}"
        );
        // Where it stopped depends on how much the decoder had given when it was killed, and within
        // half a picture of a whole second the picture shown is already that of the next one. So the
        // picture is looked at in the middle of a second.
        let middle = position.floor() + 1.5;
        run.seconds(middle - position);
        assert_eq!(second(run.light()), middle.floor() as i32, "{which}: {at}");
    }
}

/// Past its last picture, a file with more sound keeps showing that picture.
#[test]
fn seeking_past_the_pictures_shows_the_last_one() {
    let Some(tools) = tools("seeking_past_the_pictures_shows_the_last_one") else {
        return;
    };
    let folder = Folder::new("last");
    for name in ["longer.mp4", "longer.mkv", "longer.ts"] {
        let clip = folder.file(name);
        let mut args = lavfi("color=white:size=64x36:rate=10:duration=2").to_vec();
        args.extend(lavfi("sine=frequency=440:duration=8"));
        args.extend(["-c:v", "mpeg4", "-c:a", "aac"]);
        make(&tools, &args, &clip);
        let mut run = Run::new(&clip, Some(tools.clone()));
        run.player.seek(5.0);
        run.player.update(run.now);
        run.step();
        assert!(run.light() > 200, "{name}: {}", run.light());
        run.start();
        run.seconds(1.0);
        assert!(run.light() > 200 && run.loudest() > 0.05, "{name}");
    }
}

/// Pictures too large to decode are said to be so, not left out in silence.
#[test]
fn a_video_of_over_forty_million_pixels_is_not_played_as_a_sound() {
    let Some(tools) = tools("a_video_of_over_forty_million_pixels") else {
        return;
    };
    let folder = Folder::new("large");
    let clip = folder.file("large.mkv");
    let mut args = lavfi("color=white:size=8000x5100:rate=1:duration=1").to_vec();
    args.extend(lavfi("sine=frequency=440:duration=1"));
    args.extend(["-c:v", "mjpeg", "-pix_fmt", "yuvj420p", "-c:a", "aac"]);
    make(&tools, &args, &clip);
    let audio = Audio::offline(RATE);
    let error = Player::open(&clip, &audio, Some(tools), true).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("large.mkv: its pictures are 8000 x 5100: more than 40 million"),
        "{error}"
    );
}

/// The same against a clock that runs by itself, as on a terminal.
#[test]
fn with_a_real_clock_it_takes_as_long_as_it_lasts() {
    let Some(tools) = tools("with_a_real_clock_it_takes_as_long_as_it_lasts") else {
        return;
    };
    let folder = Folder::new("real");
    let clip = folder.file("steps.mp4");
    steps(&tools, &clip, 3);
    let audio = Audio::silent("a test");
    let mut player = Player::open(&clip, &audio, Some(tools), false).unwrap();
    player.set_size(64, 36);
    player.play();
    let start = std::time::Instant::now();
    while !player.ended() {
        player.update(start.elapsed());
        std::thread::sleep(Duration::from_millis(10));
        assert!(start.elapsed() < Duration::from_secs(20), "it never ended");
    }
    let took = start.elapsed().as_secs_f64();
    assert!((2.8..6.0).contains(&took), "{took}");
    assert!(player.stats().shown > 15, "{:?}", player.stats());
}

/// Needs no `ffmpeg`: the engine's own decoders.
#[test]
fn sound_files_play_without_ffmpeg() {
    let folder = Folder::new("builtin");
    let music =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/assets/jukebox/music.ogg");
    let clip = folder.file("song.ogg");
    std::fs::copy(music, &clip).unwrap();
    let mut run = Run::new(&clip, None);
    let length = run.player.duration().expect("a length");
    run.start();
    run.seconds(1.0);
    assert!(
        (run.player.position() - 1.0).abs() < 0.05,
        "{}",
        run.player.position()
    );
    assert!(run.loudest() > 0.01);
    assert!(run.player.frame().is_none() && run.player.processes().is_empty());
    run.player.seek(length - 0.5);
    run.player.update(run.now);
    run.seconds(1.0);
    assert!(run.player.ended());
    assert!((run.player.position() - length).abs() < 0.01);
    run.player.set_speed(2.0);
    run.player.play();
    run.player.update(run.now);
    run.seconds(1.0);
    assert!(
        (run.player.position() - 2.0).abs() < 0.1,
        "{}",
        run.player.position()
    );
    // The fastest: more of the file goes by than a buffer of its own rate would hold.
    run.player.seek(0.0);
    run.player.set_speed(4.0);
    let since = std::time::Instant::now();
    run.player.update(run.now);
    run.seconds(1.0);
    assert!(
        (run.player.position() - 4.0).abs() < 0.2,
        "{}",
        run.player.position()
    );
    assert!(
        since.elapsed() < Duration::from_secs(10),
        "{:?}",
        since.elapsed()
    );
}

/// Needs no `ffmpeg`: what is said when it is missing.
#[test]
fn without_ffmpeg_a_video_says_how_to_get_it() {
    let folder = Folder::new("missing");
    let audio = Audio::offline(RATE);
    let open = |name: &str| {
        std::fs::write(folder.file(name), [0u8, 1, 2, 3]).unwrap();
        Player::open(&folder.file(name), &audio, None, true).unwrap_err()
    };
    for name in ["clip.mp4", "clip.MKV", "song.m4a"] {
        let error = open(name);
        assert!(matches!(error, MediaError::NeedsFfmpeg(_)), "{error}");
        assert!(
            error.to_string().contains("winget install ffmpeg"),
            "{error}"
        );
    }
    // A damaged sound is named as the others are, without the folders it is in.
    for name in ["broken.wav", "broken.mp3", "broken.ogg", "broken.flac"] {
        let said = open(name).to_string();
        assert!(said.starts_with(&format!("{name}: ")), "{said}");
        assert!(!said.contains("ffmpeg"), "{said}");
        assert!(!said.contains(&*folder.0.to_string_lossy()), "{said}");
    }
    assert!(
        open("notes.txt")
            .to_string()
            .contains("winget install ffmpeg")
    );
    let gone = Player::open(&folder.file("gone.mp4"), &audio, None, true).unwrap_err();
    assert!(matches!(gone, MediaError::NotFound(_)));
    let folder_itself = Player::open(&folder.0, &audio, None, true).unwrap_err();
    assert!(folder_itself.to_string().contains("not a file"));
}

#[test]
fn names_are_only_names_and_playlists_are_refused() {
    let Some(tools) = tools("names_are_only_names_and_playlists_are_refused") else {
        return;
    };
    let folder = Folder::new("names");
    let clip = folder.file("real.mp4");
    steps(&tools, &clip, 2);
    let audio = Audio::offline(RATE);
    let open = |path: &Path| Player::open(path, &audio, Some(tools.clone()), true);

    #[cfg(unix)]
    let odd = [
        "-i.mp4",
        "-y",
        "concat:real.mp4",
        "http:%03d.mp4",
        "a|b;$(x) 'y'.mp4",
        "pipe:0",
    ];
    // Windows has no ':' or '|' in names.
    #[cfg(not(unix))]
    let odd = ["-i.mp4", "-y", "%03d.mp4", "a;$(x) 'y'.mp4"];
    for name in odd {
        let path = folder.file(name);
        std::fs::copy(&clip, &path).unwrap();
        let mut run = Run::new(&path, Some(tools.clone()));
        run.start();
        run.seconds(0.2);
        assert_eq!(second(run.light()), 0, "{name}");
        assert!(run.loudest() > 0.01, "{name}");
    }

    // Files that name other files, or the network: whatever they are called, nothing is opened.
    let real = clip.display().to_string().replace('\\', "/");
    let playlists = [
        ("list.ffconcat", format!("ffconcat version 1.0\nfile '{real}'\n")),
        (
            "list.m3u8",
            format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\n{real}\n#EXT-X-ENDLIST\n"),
        ),
        (
            "far.m3u8",
            "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nhttp://127.0.0.1:1/a.ts\n".into(),
        ),
        (
            "session.sdp",
            "v=0\no=- 0 0 IN IP4 127.0.0.1\ns=x\nc=IN IP4 127.0.0.1\nt=0 0\nm=video 5004 RTP/AVP 96\n"
                .into(),
        ),
        (
            "manifest.mpd",
            format!("<?xml version=\"1.0\"?><MPD><Period><AdaptationSet><Representation><BaseURL>{real}</BaseURL></Representation></AdaptationSet></Period></MPD>"),
        ),
    ];
    for (name, text) in &playlists {
        for name in [name.to_string(), format!("{name}.mp4")] {
            std::fs::write(folder.file(&name), text).unwrap();
            let error = open(&folder.file(&name)).unwrap_err();
            assert!(
                matches!(error, MediaError::Unreadable(_)),
                "{name}: {error}"
            );
        }
    }
    // A pattern that would stand for other files is one file, which does not exist.
    let error = open(&folder.file("frame%03d.png")).unwrap_err();
    assert!(matches!(error, MediaError::NotFound(_)), "{error}");
}

#[test]
fn damaged_files_are_an_error_and_nothing_worse() {
    let Some(tools) = tools("damaged_files_are_an_error_and_nothing_worse") else {
        return;
    };
    let folder = Folder::new("damaged");
    let clip = folder.file("real.mkv");
    let mut args = lavfi("testsrc=size=64x36:rate=10:duration=4").to_vec();
    args.extend(["-c:v", "mpeg4"]);
    make(&tools, &args, &clip);
    let whole = std::fs::read(&clip).unwrap();
    let audio = Audio::offline(RATE);

    let noise: Vec<u8> = (0..100_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    for (name, bytes) in [("empty.mp4", &[][..]), ("noise.mp4", &noise[..])] {
        std::fs::write(folder.file(name), bytes).unwrap();
        let got = Player::open(&folder.file(name), &audio, Some(tools.clone()), true);
        assert!(got.is_err(), "{name}");
    }
    // Cut short, or with its insides overwritten: it may open; playing it must end.
    let mut holes = whole.clone();
    for (i, byte) in holes.iter_mut().enumerate().skip(500) {
        if i % 7 == 0 {
            *byte = 0xff;
        }
    }
    for (name, bytes) in [
        ("cut.mkv", &whole[..whole.len() / 2]),
        ("holes.mkv", &holes[..]),
    ] {
        std::fs::write(folder.file(name), bytes).unwrap();
        let Ok(mut player) = Player::open(&folder.file(name), &audio, Some(tools.clone()), true)
        else {
            continue;
        };
        player.set_size(64, 36);
        player.play();
        for step in 0..300 {
            player.update(Duration::from_millis(100 * step));
        }
        assert!(
            !player.playing(),
            "{name} still plays at {}",
            player.position()
        );
    }
}

/// A picture that says it is enormous is refused before anything is decoded.
#[test]
fn enormous_pictures_are_refused() {
    let Some(tools) = tools("enormous_pictures_are_refused") else {
        return;
    };
    let folder = Folder::new("huge");
    // The smallest possible header of uncompressed video, saying 60000 x 60000.
    let header = b"YUV4MPEG2 W60000 H60000 F25:1 Ip A1:1 C420jpeg\nFRAME\n";
    std::fs::write(folder.file("huge.y4m"), header).unwrap();
    let audio = Audio::offline(RATE);
    let got = Player::open(&folder.file("huge.y4m"), &audio, Some(tools), true);
    assert!(got.is_err(), "{got:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn the_programs_end_with_the_player() {
    let Some(tools) = tools("the_programs_end_with_the_player") else {
        return;
    };
    let folder = Folder::new("kill");
    let clip = folder.file("steps.mp4");
    steps(&tools, &clip, 30);
    let runs = |id: u32| Path::new("/proc").join(id.to_string()).exists();
    let command = |id: u32| {
        std::fs::read(format!("/proc/{id}/cmdline"))
            .map(|c| String::from_utf8_lossy(&c).contains("ffmpeg"))
            .unwrap_or(false)
    };
    let mut run = Run::new(&clip, Some(tools.clone()));
    run.start();
    run.seconds(0.5);
    let ids = run.player.processes();
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|&id| runs(id) && command(id)));
    drop(run);
    assert!(ids.iter().all(|&id| !command(id)), "{ids:?}");

    // Also when a panic unwinds past it.
    let mut ids = Vec::new();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut run = Run::new(&clip, Some(tools));
        run.start();
        run.seconds(0.2);
        ids = run.player.processes();
        panic!("expected by the test");
    }));
    assert!(caught.is_err());
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|&id| !command(id)), "{ids:?}");
}

/// Some installers put a small program or a script in the `PATH` that starts the real one. Letting
/// go of a player must not wait for it, and the real one ends when nobody takes what it writes.
#[cfg(unix)]
#[test]
fn an_ffmpeg_started_through_a_script_does_not_hold_the_player() {
    use std::os::unix::fs::PermissionsExt;

    let Some(tools) = tools("an_ffmpeg_started_through_a_script") else {
        return;
    };
    let folder = Folder::new("wrapper");
    let clip = folder.file("steps.mp4");
    steps(&tools, &clip, 30);
    let script = folder.file("ffmpeg");
    // Not `exec`: the real one is a child of the script.
    let text = format!("#!/bin/sh\n'{}' \"$@\"\nexit $?\n", tools.ffmpeg.display());
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let through = Tools {
        ffmpeg: script,
        ffprobe: tools.ffprobe,
    };
    let mut run = Run::new(&clip, Some(through));
    run.start();
    run.seconds(0.5);
    assert_eq!(second(run.light()), 0);
    let since = std::time::Instant::now();
    run.player.seek(7.0);
    run.player.update(run.now);
    run.seconds(0.5);
    assert_eq!(second(run.light()), 7);
    drop(run);
    assert!(
        since.elapsed() < Duration::from_secs(10),
        "{:?}",
        since.elapsed()
    );
    // Nothing that was started for the clip stays.
    let left = || {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                std::fs::read(entry.path().join("cmdline"))
                    .is_ok_and(|c| String::from_utf8_lossy(&c).contains(&*clip.to_string_lossy()))
            })
    };
    let since = std::time::Instant::now();
    while cfg!(target_os = "linux") && left() {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "a program was left running"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
