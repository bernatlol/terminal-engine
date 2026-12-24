//! `te.media.Video` (`docs/API.md` §11) over `te_media`: a video or a sound that is played, paused
//! and moved about in, and drawn with `te.image`.
//!
//! The sound of a video is music: `te.music.volume` and the `"music"` bus apply to it. A video that
//! is playing goes on even if the script lets go of it, like a sound; [`MOST_PLAYING`] at most.
//! Decoders run only for videos that are playing or were drawn lately, [`MOST_RUNNING`] at most.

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
}

impl Data {
    fn running(&self) -> bool {
        !self.player.processes().is_empty()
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

    /// Where it is, in seconds from the start.
    pub fn position(&self) -> f64 {
        self.data.borrow().player.position()
    }

    /// Whether it is playing: not paused and not at its end.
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
    if size.0 == 0 || size.1 == 0 {
        return;
    }
    let frame = {
        let mut data = video.data.borrow_mut();
        follow_output(shared, &mut data);
        let (clock, headless) = (shared.with(|e| e.video.clock), data.headless);
        data.used = clock;
        data.player.set_size(size.0, size.1);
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

    #[test]
    fn only_so_many_play_and_run_decoders_and_none_after_the_window() {
        let Some(tools) = Tools::find() else {
            // Written past the capture of the test runner, so that it is seen.
            let _ = writeln!(
                std::io::stderr(),
                "SKIPPED only_so_many_play_and_run_decoders: ffmpeg is not installed"
            );
            return;
        };
        let folder = std::env::temp_dir().join(format!("te-api-video-{}", std::process::id()));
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
