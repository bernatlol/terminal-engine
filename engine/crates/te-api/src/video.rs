//! `te.media.Video` (`docs/API.md` §11) over `te_media`: a video or a sound that is played, paused
//! and moved about in, and drawn with `te.image`.
//!
//! The sound of a video is music: `te.music.volume` and the `"music"` bus apply to it. A video that
//! is playing goes on even if the script lets go of it, like a sound; [`MOST_PLAYING`] at most.
//! Decoders run only for videos that are playing or were drawn lately, [`MOST_RUNNING`] at most.
//! No more than that many have pictures at once, whatever a script draws: that bounds the memory
//! that videos take.

use std::cell::RefCell;
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use te_media::{MediaError, Player, Tools};

use crate::draw::{self, ImageOptions};
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};
use crate::image::Image;
use crate::permissions::{self, Access};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.media.Video", Group::Base),
    ("Video.play", Group::Base),
    ("Video.pause", Group::Base),
    ("Video.seek", Group::Base),
    ("Video.width", Group::Base),
    ("Video.height", Group::Base),
    ("Video.playing", Group::Base),
    ("Video.position", Group::Base),
    ("Video.duration", Group::Base),
    ("Video.ended", Group::Base),
];

/// Most videos playing at once. One more pauses the one that started first.
pub const MOST_PLAYING: usize = 8;
/// Most videos with decoders running at once.
pub const MOST_RUNNING: usize = 8;
/// A paused video that has not been drawn for this long lets go of its decoders.
const IDLE: Duration = Duration::from_secs(2);

struct Data {
    player: Player,
    /// Whether its sound goes into memory and its time comes in steps.
    headless: bool,
    /// When it was last drawn or told to play.
    used: Duration,
    /// The frame it was last drawn in, and the sizes its draws asked for in that frame and in the
    /// one before: the picture is decoded at the largest, so that drawing it at two sizes does not
    /// start the decoder again and again.
    drawn: Option<u64>,
    asked: (u32, u32),
    asked_before: (u32, u32),
    /// The last frame in which a part of it was cut out, which is done at its own size.
    cut: Option<u64>,
}

impl Data {
    fn running(&self) -> bool {
        !self.player.processes().is_empty()
    }

    /// The size to decode at, after a draw in `frame` asked for `size`.
    fn size_for(&mut self, frame: u64, size: (u32, u32)) -> (u32, u32) {
        if self.drawn != Some(frame) {
            let followed = self.drawn.is_some_and(|drawn| drawn + 1 == frame);
            self.asked_before = if followed { self.asked } else { (0, 0) };
            self.asked = (0, 0);
            self.drawn = Some(frame);
        }
        self.asked = (self.asked.0.max(size.0), self.asked.1.max(size.1));
        (
            self.asked.0.max(self.asked_before.0),
            self.asked.1.max(self.asked_before.1),
        )
    }
}

/// The videos of a run.
#[derive(Default)]
pub(crate) struct State {
    all: Vec<Weak<RefCell<Data>>>,
    /// Held while they play.
    playing: Vec<Rc<RefCell<Data>>>,
    /// Time since the first video, as the frames added it up.
    clock: Duration,
    /// Frames that have gone by.
    frames: u64,
}

/// A `te.media.Video`. Clones are the same video.
#[derive(Clone)]
pub struct Video {
    data: Rc<RefCell<Data>>,
}

impl fmt::Debug for Video {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Video({:?})", self.data.borrow().player.name())
    }
}

fn headless(shared: &Shared) -> bool {
    shared.with(|e| e.options.headless || e.session.headless)
}

impl Video {
    /// `te.media.Video(path)`: a file of the program, or one it may read.
    pub fn open(shared: &Shared, path: &str) -> ApiResult<Video> {
        let function = "te.media.Video";
        if path.starts_with("res://") {
            return Err(ApiError::value(format!(
                "{function}: a video has to be a file on the disk, not {path}"
            )));
        }
        let file = permissions::check(shared, function, path, Access::Asset)?;
        let headless = headless(shared);
        let audio = crate::audio::output(shared);
        // Looking at the file takes a moment: not while the engine is borrowed, and not against the
        // script's time.
        let _not_counted = crate::watchdog::watchdog(shared).pause();
        // A video of a packed game is played from a copy: the decoders open a file.
        let file =
            te_pak::real(&file).map_err(|e| ApiError::os(format!("{function}: {path}: {e}")))?;
        let player = Player::open(&file, &audio, Tools::find(), headless).map_err(|error| {
            let text = format!("{function}: {error}");
            match error {
                MediaError::NotFound(_) => ApiError::file_not_found(text),
                MediaError::NeedsFfmpeg(_) => ApiError::os(text),
                MediaError::Unreadable(_) => ApiError::value(text),
            }
        })?;
        let data = Rc::new(RefCell::new(Data {
            player,
            headless,
            used: shared.with(|e| e.video.clock),
            drawn: None,
            asked: (0, 0),
            asked_before: (0, 0),
            cut: None,
        }));
        shared.with(|e| e.video.all.push(Rc::downgrade(&data)));
        Ok(Video { data })
    }

    /// `.play()`: from where it is, or from the start after the end.
    pub fn play(&self, shared: &Shared) {
        if shared.with(|e| e.ledger.discards_writes()) {
            return;
        }
        follow_output(shared, &mut self.data.borrow_mut());
        let mut data = self.data.borrow_mut();
        data.used = shared.with(|e| e.video.clock);
        data.player.play();
        drop(data);
        let over = shared.with(|e| {
            let playing = &mut e.video.playing;
            if !playing.iter().any(|v| Rc::ptr_eq(v, &self.data)) {
                playing.push(self.data.clone());
            }
            (playing.len() > MOST_PLAYING).then(|| playing.remove(0))
        });
        if let Some(oldest) = over {
            oldest.borrow_mut().player.pause();
        }
    }

    /// `.pause()`.
    pub fn pause(&self, shared: &Shared) {
        self.data.borrow_mut().player.pause();
        let held = shared.with(|e| {
            let playing = &mut e.video.playing;
            let at = playing.iter().position(|v| Rc::ptr_eq(v, &self.data));
            at.map(|at| playing.remove(at))
        });
        drop(held);
    }

    /// `.seek(s)`: to `seconds` from the start, held within the video.
    pub fn seek(&self, seconds: f64) {
        self.data.borrow_mut().player.seek(seconds);
    }

    /// Width in square pixels; 0 for a file with only sound.
    pub fn width(&self) -> u32 {
        let data = self.data.borrow();
        data.player.info().video.as_ref().map_or(0, |v| v.width)
    }

    /// Height in square pixels; 0 for a file with only sound.
    pub fn height(&self) -> u32 {
        let data = self.data.borrow();
        data.player.info().video.as_ref().map_or(0, |v| v.height)
    }

    /// `.position`: where it is, in seconds from the start.
    pub fn position(&self) -> f64 {
        self.data.borrow().player.position()
    }

    /// `.duration`: how long it lasts in seconds, if the file says.
    pub fn duration(&self) -> Option<f64> {
        self.data.borrow().player.duration()
    }

    /// `.ended`: whether it got to its end.
    pub fn ended(&self) -> bool {
        self.data.borrow().player.ended()
    }

    /// The memory its pictures take, in bytes.
    pub fn picture_bytes(&self) -> usize {
        self.data.borrow().player.picture_bytes()
    }

    /// `.playing`: whether it is playing, not paused and not at its end.
    pub fn is_playing(&self) -> bool {
        self.data.borrow().player.playing()
    }

    /// The numbers the system gives to its decoders.
    pub fn processes(&self) -> Vec<u32> {
        self.data.borrow().player.processes()
    }
}

/// A video made before the window knows whether it is headless follows what the window is.
fn follow_output(shared: &Shared, data: &mut Data) {
    let headless = headless(shared);
    if data.headless != headless {
        data.headless = headless;
        let audio = crate::audio::output(shared);
        data.player.set_output(&audio, headless);
    }
}

/// The side of a picture asked for, as a whole number of pixels that a decoder takes.
fn side(value: f64) -> u32 {
    if value.is_finite() {
        value.clamp(0.0, 8192.0).round() as u32
    } else {
        0
    }
}

/// Whether `video` may have pictures: at most [`MOST_RUNNING`] do. One that was not drawn in the
/// last frame gives up its place to it, a paused one before one that plays; a paused one also gives
/// it up to one that plays.
fn room_for(shared: &Shared, video: &Video) -> bool {
    if video.data.borrow().player.holds_picture() {
        return true;
    }
    let (all, frame) = shared.with(|e| {
        let all: Vec<_> = e.video.all.iter().filter_map(Weak::upgrade).collect();
        (all, e.video.frames)
    });
    let holding: Vec<_> = all
        .iter()
        .filter(|other| !Rc::ptr_eq(other, &video.data))
        .filter(|other| other.borrow().player.holds_picture())
        .collect();
    if holding.len() < MOST_RUNNING {
        return true;
    }
    let playing = video.data.borrow().player.playing();
    let oldest = holding
        .into_iter()
        .filter(|other| {
            let data = other.borrow();
            data.drawn.is_none_or(|drawn| drawn + 1 < frame) || playing && !data.player.playing()
        })
        .min_by_key(|other| {
            let data = other.borrow();
            (data.player.playing(), data.drawn)
        });
    match oldest {
        Some(other) => {
            other.borrow_mut().player.release_picture();
            true
        }
        None => false,
    }
}

/// `te.image(video, x, y, ...)`: the picture of the moment, at its own size or at `w` and `h`. With
/// one of the two the other keeps the proportions.
pub fn draw(shared: &Shared, video: &Video, x: f64, y: f64, options: &ImageOptions) {
    let (width, height) = (video.width(), video.height());
    if width == 0 || height == 0 {
        return;
    }
    let ratio = f64::from(height) / f64::from(width);
    let (w, h) = match (options.w, options.h) {
        (None, None) => (f64::from(width), f64::from(height)),
        (Some(w), None) => (w, w * ratio),
        (None, Some(h)) => (h / ratio, h),
        (Some(w), Some(h)) => (w, h),
    };
    let size = match options.src {
        // A part is cut out of the picture at its own size.
        Some(_) => (width, height),
        None => (side(w), side(h)),
    };
    if size.0 == 0 || size.1 == 0 || !room_for(shared, video) {
        return;
    }
    let frame = {
        let mut data = video.data.borrow_mut();
        follow_output(shared, &mut data);
        let (clock, number) = shared.with(|e| (e.video.clock, e.video.frames));
        let headless = data.headless;
        data.used = clock;
        if options.src.is_some() {
            data.cut = Some(number);
        }
        let mut decoded = data.size_for(number, size);
        if data.cut.is_some_and(|cut| cut + 1 >= number) {
            decoded = (width, height);
        }
        data.player.set_size(decoded.0, decoded.1);
        // A stepped player waits for the picture, which is then drawn in this very frame.
        if headless {
            let _not_counted = crate::watchdog::watchdog(shared).pause();
            data.player.update(clock);
        }
        data.player.frame().cloned()
    };
    let Some(frame) = frame else {
        return;
    };
    let mut options = *options;
    if options.src.is_none() {
        // A picture decoded for an earlier size is stretched to this one.
        (options.w, options.h) = (Some(w), Some(h));
    }
    draw::image(shared, &Image::from_pixels(frame), x, y, &options);
}

/// Once per frame of `dt` seconds, after the mixer: moves every video on.
pub(crate) fn frame(shared: &Shared, dt: f64) {
    let (clock, mut all) = shared.with(|e| {
        let state = &mut e.video;
        state.frames += 1;
        if state.all.is_empty() {
            return (state.clock, Vec::new());
        }
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 1.0)
        } else {
            0.0
        };
        state.clock += Duration::from_secs_f64(dt);
        state.all.retain(|v| v.strong_count() > 0);
        let all: Vec<_> = state.all.iter().filter_map(Weak::upgrade).collect();
        (state.clock, all)
    });
    // Those that play first, then those drawn most recently.
    all.sort_by_key(|v| {
        let data = v.borrow();
        std::cmp::Reverse((data.player.playing(), data.used))
    });
    for (i, video) in all.iter().enumerate() {
        let mut data = video.borrow_mut();
        follow_output(shared, &mut data);
        let idle = !data.player.playing() && clock.saturating_sub(data.used) > IDLE;
        if idle || i >= MOST_RUNNING {
            if data.running() {
                data.player.suspend();
            }
            continue;
        }
        data.player.update(clock);
    }
    let ended = shared.with(|e| {
        let playing = std::mem::take(&mut e.video.playing);
        let (on, ended): (Vec<_>, Vec<_>) = playing
            .into_iter()
            .partition(|v| v.borrow().player.playing());
        e.video.playing = on;
        ended
    });
    drop(ended);
}

/// The window closed: its videos stop and their decoders end.
pub(crate) fn window_closed(shared: &Shared) {
    let (all, playing) = shared.with(|e| {
        let playing = std::mem::take(&mut e.video.playing);
        let all: Vec<_> = e.video.all.iter().filter_map(Weak::upgrade).collect();
        (all, playing)
    });
    for video in &all {
        let player = &mut video.borrow_mut().player;
        player.pause();
        player.suspend();
    }
    drop(playing);
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::Launch;
    use crate::project::Project;

    /// A headless run over a folder with `clip.mp4`, 32 x 18 and 20 s; `None` without `ffmpeg`.
    fn run_with_a_clip(test: &str) -> Option<(Shared, std::path::PathBuf)> {
        let Some(tools) = Tools::find() else {
            // Written past the capture of the test runner, so that it is seen.
            let _ = writeln!(std::io::stderr(), "SKIPPED {test}: ffmpeg is not installed");
            return None;
        };
        let folder =
            std::env::temp_dir().join(format!("te-api-video-{}-{test}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let made = std::process::Command::new(&tools.ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=size=32x18:rate=10:duration=20")
            .args(["-c:v", "mpeg4"])
            .arg(folder.join("clip.mp4"))
            .status()
            .unwrap();
        assert!(made.success());
        let folder = std::fs::canonicalize(folder).unwrap();
        let shared = Shared::new(Launch::headless(Project::bare(folder.clone())));
        Some((shared, folder))
    }

    #[test]
    fn however_many_are_drawn_only_so_many_have_pictures() {
        let Some((shared, folder)) = run_with_a_clip("many") else {
            return;
        };
        let videos: Vec<Video> = (0..MOST_RUNNING * 3)
            .map(|_| Video::open(&shared, "clip.mp4").unwrap())
            .collect();
        let holding = |videos: &[Video]| -> Vec<bool> {
            videos
                .iter()
                .map(|v| v.data.borrow().player.holds_picture())
                .collect()
        };
        for video in &videos {
            draw(&shared, video, 0.0, 0.0, &ImageOptions::default());
        }
        let first: Vec<bool> = (0..videos.len()).map(|i| i < MOST_RUNNING).collect();
        assert_eq!(holding(&videos), first);
        let decoders: usize = videos.iter().map(|v| v.processes().len()).sum();
        assert_eq!(decoders, MOST_RUNNING);
        // Others drawn later take the places of those that no longer are.
        for _ in 0..2 {
            frame(&shared, 0.1);
        }
        for video in &videos[MOST_RUNNING..] {
            draw(&shared, video, 0.0, 0.0, &ImageOptions::default());
        }
        let second: Vec<bool> = (0..videos.len())
            .map(|i| (MOST_RUNNING..MOST_RUNNING * 2).contains(&i))
            .collect();
        assert_eq!(holding(&videos), second);
        let decoders: usize = videos.iter().map(|v| v.processes().len()).sum();
        assert_eq!(decoders, MOST_RUNNING);
        window_closed(&shared);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn two_sizes_in_a_frame_do_not_start_the_decoder_again() {
        let Some((shared, folder)) = run_with_a_clip("sizes") else {
            return;
        };
        let video = Video::open(&shared, "clip.mp4").unwrap();
        video.play(&shared);
        let at = |w: f64| ImageOptions {
            w: Some(w),
            ..ImageOptions::default()
        };
        let part = ImageOptions {
            src: Some(crate::math::Rect::new(0.0, 0.0, 8.0, 8.0)),
            ..ImageOptions::default()
        };
        for second in [at(64.0), part] {
            let mut decoders = Vec::new();
            for _ in 0..10 {
                frame(&shared, 0.1);
                draw(&shared, &video, 0.0, 0.0, &at(16.0));
                draw(&shared, &video, 0.0, 0.0, &second);
                draw(&shared, &video, 0.0, 0.0, &at(16.0));
                decoders.push(video.processes());
            }
            assert!(
                decoders[2..].iter().all(|d| *d == decoders[2]),
                "{decoders:?}"
            );
        }
        window_closed(&shared);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_so_many_play_and_run_decoders_and_none_after_the_window() {
        let Some((shared, folder)) = run_with_a_clip("playing") else {
            return;
        };
        let videos: Vec<Video> = (0..MOST_PLAYING + 2)
            .map(|_| Video::open(&shared, "clip.mp4").unwrap())
            .collect();
        for video in &videos {
            video.play(&shared);
        }
        // The first two made room for the last two.
        let playing: Vec<bool> = videos.iter().map(Video::is_playing).collect();
        assert!(!playing[0] && !playing[1], "{playing:?}");
        assert!(playing[2..].iter().all(|&p| p), "{playing:?}");

        for video in &videos {
            draw(&shared, video, 0.0, 0.0, &ImageOptions::default());
        }
        frame(&shared, 0.1);
        let running =
            |videos: &[Video]| videos.iter().filter(|v| !v.processes().is_empty()).count();
        assert_eq!(running(&videos), MOST_RUNNING);
        // Paused and not drawn for a while: the decoders go.
        for video in &videos[2..6] {
            video.pause(&shared);
        }
        for _ in 0..30 {
            frame(&shared, 0.1);
        }
        assert!(videos[2..6].iter().all(|v| v.processes().is_empty()));

        let numbers: Vec<u32> = videos.iter().flat_map(Video::processes).collect();
        assert!(!numbers.is_empty());
        window_closed(&shared);
        assert_eq!(running(&videos), 0);
        assert!(videos.iter().all(|v| !v.is_playing()));
        #[cfg(target_os = "linux")]
        for number in numbers {
            let command = std::fs::read(format!("/proc/{number}/cmdline")).unwrap_or_default();
            assert!(!String::from_utf8_lossy(&command).contains("clip.mp4"));
        }
        // A video that the script lets go of while paused goes away whole.
        drop(videos);
        frame(&shared, 0.1);
        assert!(shared.with(|e| e.video.all.is_empty()));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
