//! Playing one file: decoders started where they are needed, and a clock that picks the picture.

use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use te_audio::{Audio, FileDecoder, Stream};
use te_gfx::{Framebuffer, Rgba};

use crate::clock::Clock;
use crate::decode::{self, RawPicture, SAMPLE_RATE};
use crate::probe::{Info, Seeking, probe};
use crate::process::Process;
use crate::{AudioInfo, MediaError, Tools, printable};

/// Most pixels of a decoded picture: more than any terminal shows.
const MOST_SHOWN: u64 = 3840 * 2160;
/// Most pictures per second that are asked for.
const MOST_FPS: f64 = 30.0;
/// Sound decoded ahead of time, in seconds.
const AHEAD: f64 = 2.0;
/// Sound that a stepped player waits for before going on: more than one step can take.
const STEP_AHEAD: f64 = 1.2;
/// How long a stepped player waits for a decoder.
const PATIENCE: Duration = Duration::from_secs(30);
/// Pictures this many seconds late have their decoder started again, further on.
const TOO_LATE: f64 = 2.0;
/// Time between two such restarts.
const BETWEEN_RESTARTS: Duration = Duration::from_secs(5);
/// How long a new size must stay before the pictures are decoded at it.
const SETTLE: Duration = Duration::from_millis(150);
/// Lowest and highest speed.
const SPEEDS: (f64, f64) = (0.25, 4.0);
/// How far before its length a file may stop without being taken for cut short: this part of the
/// length, and a second at least. Some files only say about how long they are.
const SHORT: f64 = 0.05;

/// What a player has done so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// Pictures shown.
    pub shown: u64,
    /// Pictures that came too late and were never shown.
    pub dropped: u64,
    /// Where in the file the picture shown belongs, in seconds.
    pub picture_time: f64,
}

#[derive(Debug)]
struct Sound {
    stream: Stream,
    /// `None` for a file decoded here.
    process: Option<Process>,
    /// The time in the file of the first frame.
    start: f64,
    /// Seconds of the file that each frame stands for.
    step: f64,
    clock: Clock,
}

impl Sound {
    fn time(&mut self, now: Duration, stepped: bool) -> f64 {
        let taken = self.stream.taken();
        let frames = if stepped {
            taken as f64
        } else {
            self.clock.frames(taken, now, self.stream.rate())
        };
        self.start + frames * self.step
    }
}

#[derive(Debug)]
struct Pictures {
    // Before the process, so that it goes first: the thread that fills it then lets go of the pipe.
    coming: Receiver<RawPicture>,
    process: Process,
    next: Option<RawPicture>,
    size: (u32, u32),
    start: f64,
    fps: f64,
    received: u64,
    over: bool,
    since: Option<Duration>,
}

impl Pictures {
    fn time(&self, number: u64) -> f64 {
        self.start + number as f64 / self.fps
    }

    fn fetch(&mut self, wait: bool) {
        if self.next.is_some() || self.over {
            return;
        }
        let got = if wait {
            self.coming.recv_timeout(PATIENCE).map_err(|e| match e {
                RecvTimeoutError::Timeout => TryRecvError::Empty,
                RecvTimeoutError::Disconnected => TryRecvError::Disconnected,
            })
        } else {
            self.coming.try_recv()
        };
        match got {
            Ok(picture) => {
                self.received += 1;
                self.next = Some(picture);
            }
            Err(TryRecvError::Disconnected) => self.over = true,
            Err(TryRecvError::Empty) => {}
        }
    }
}

/// A file being played. It starts paused at its beginning; call [`Player::update`] every frame.
///
/// The programs it starts end when it is dropped.
#[derive(Debug)]
pub struct Player {
    path: PathBuf,
    name: String,
    info: Info,
    tools: Option<Tools>,
    audio: Audio,
    stepped: bool,

    playing: bool,
    ended: bool,
    speed: f64,
    volume: f32,
    /// Where it is while paused, and where the decoders start.
    position: f64,
    /// Where the clock without sound was, and when.
    wall: Option<(f64, Duration)>,
    now: Duration,

    sound: Option<Sound>,
    sound_over: bool,
    pictures: Option<Pictures>,
    pictures_over: bool,
    size: (u32, u32),
    resize: Option<((u32, u32), Duration)>,

    /// The furthest into the file that the decoders got, and the last place gone to.
    reached: f64,
    sought: f64,
    /// A decoder stopped half way: nothing is decoded until it is told to play or to move.
    broken: bool,

    frame: Option<Framebuffer>,
    version: u64,
    stats: Stats,
    error: Option<String>,
    logged: Duration,
    /// The programs end with the thread that starts them, so a player does not change threads.
    here: PhantomData<*const ()>,
}

impl Player {
    /// Looks at the file and gets ready to play it through `audio`.
    ///
    /// With `tools` set to `None` only the sound files that the engine decodes itself can be
    /// played. A `stepped` player is for runs that have no clock of their own, such as headless
    /// ones and tests: it waits for its decoders, so that the same calls show the same pictures.
    pub fn open(
        path: &Path,
        audio: &Audio,
        tools: Option<Tools>,
        stepped: bool,
    ) -> Result<Self, MediaError> {
        let name = printable(
            &path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy(),
        );
        // Asked first: opening a pipe or a device would never end.
        let file = std::fs::metadata(path).map_err(|_| MediaError::NotFound(name.clone()))?;
        if !file.is_file() {
            return Err(MediaError::Unreadable(format!("{name}: not a file")));
        }
        let path = std::path::absolute(path)
            .map_err(|e| MediaError::Unreadable(format!("{name}: {e}")))?;
        let info = match &tools {
            Some(tools) => probe(tools, &path, &name)?,
            None => without_ffmpeg(&path, &name)?,
        };
        Ok(Self {
            path,
            name,
            info,
            tools,
            audio: audio.clone(),
            stepped,
            playing: false,
            ended: false,
            speed: 1.0,
            volume: 1.0,
            position: 0.0,
            wall: None,
            now: Duration::ZERO,
            sound: None,
            sound_over: false,
            pictures: None,
            pictures_over: false,
            size: (0, 0),
            resize: None,
            reached: 0.0,
            sought: 0.0,
            broken: false,
            frame: None,
            version: 0,
            stats: Stats::default(),
            error: None,
            logged: Duration::ZERO,
            here: PhantomData,
        })
    }

    /// Plays through another mixer from here on, stepped or not.
    pub fn set_output(&mut self, audio: &Audio, stepped: bool) {
        self.stop_decoders();
        self.audio = audio.clone();
        self.stepped = stepped;
    }

    /// The name of the file, fit to be shown.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What the file holds.
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// Length in seconds, if the file says.
    pub fn duration(&self) -> Option<f64> {
        self.info.duration
    }

    /// Where in the file it is, in seconds.
    pub fn position(&self) -> f64 {
        self.position
    }

    /// Whether it is playing: not paused and not at its end.
    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Whether it got to the end.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// How fast it plays.
    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// How loud, 1 being as loud as the file.
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Why something could not be decoded, if it could not.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Counts of the pictures.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Whether pictures are decoded or one is kept.
    pub fn holds_picture(&self) -> bool {
        self.info.video.is_some() && (self.size.0 > 0 && self.size.1 > 0 || self.frame.is_some())
    }

    /// The memory that its pictures take at the size asked for, in bytes: the one kept and the
    /// ones decoded ahead.
    pub fn picture_bytes(&self) -> usize {
        if self.info.video.is_none() || self.tools.is_none() {
            return 0;
        }
        let pixels = self.size.0 as usize * self.size.1 as usize;
        pixels * (4 + 3 * (decode::AHEAD + 2))
    }

    /// Lets go of the picture and of its decoder, until a size is asked for again. The sound goes
    /// on.
    pub fn release_picture(&mut self) {
        if self.holds_picture() {
            self.apply_size((0, 0));
            self.frame = None;
            self.version += 1;
        }
    }

    /// The last picture decoded, at the size asked for (or the size asked for before).
    pub fn frame(&self) -> Option<&Framebuffer> {
        self.frame.as_ref()
    }

    /// Goes up each time the picture changes.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The numbers the system gives to the programs running now.
    pub fn processes(&self) -> Vec<u32> {
        let sound = self.sound.as_ref().and_then(|s| s.process.as_ref());
        let pictures = self.pictures.as_ref().map(|p| &p.process);
        sound.into_iter().chain(pictures).map(Process::id).collect()
    }

    /// The size the pictures are decoded at, in pixels. Until it is given (and with 0 on a side)
    /// no pictures are decoded.
    pub fn set_size(&mut self, width: u32, height: u32) {
        let (mut width, mut height) = (width.min(8192), height.min(8192));
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MOST_SHOWN {
            let shrink = (MOST_SHOWN as f64 / pixels as f64).sqrt();
            width = (f64::from(width) * shrink) as u32;
            height = (f64::from(height) * shrink) as u32;
        }
        let size = (width, height);
        if size == self.size {
            self.resize = None;
            return;
        }
        // While it is being dragged a window has many sizes: the decoder waits for the last.
        if self.pictures.is_some() && !self.stepped {
            if self.resize.is_none_or(|(asked, _)| asked != size) {
                self.resize = Some((size, self.now));
            }
            return;
        }
        self.apply_size(size);
    }

    fn apply_size(&mut self, size: (u32, u32)) {
        self.size = size;
        self.resize = None;
        self.pictures = None;
        self.pictures_over = false;
    }

    /// Plays from where it is, or from the beginning after the end.
    pub fn play(&mut self) {
        if self.ended {
            self.seek(0.0);
        }
        if self.broken {
            self.stop_decoders();
            self.error = None;
        }
        if self.playing {
            return;
        }
        self.playing = true;
        self.wall = None;
        if let Some(sound) = &self.sound {
            sound.stream.set_paused(false);
        }
    }

    /// Stays where it is.
    pub fn pause(&mut self) {
        self.playing = false;
        self.wall = None;
        if let Some(sound) = &self.sound {
            sound.stream.set_paused(true);
        }
    }

    /// Goes to `seconds` from the start, keeping on playing or staying paused.
    pub fn seek(&mut self, seconds: f64) {
        let mut to = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        if let Some(duration) = self.info.duration {
            to = to.min(duration);
        }
        self.stop_decoders();
        self.position = to;
        self.sought = to;
        self.ended = false;
        self.error = None;
    }

    /// Plays `speed` times as fast, between 0.25 and 4. With `ffmpeg` the tone stays.
    pub fn set_speed(&mut self, speed: f64) {
        if !speed.is_finite() {
            return;
        }
        let speed = speed.clamp(SPEEDS.0, SPEEDS.1);
        if speed != self.speed {
            self.speed = speed;
            let at = self.position;
            let ended = self.ended;
            self.seek(at);
            self.ended = ended;
        }
    }

    /// How loud, between 0 and 4. The music volume and its bus apply too.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = if volume.is_finite() {
            volume.clamp(0.0, te_audio::MAX_VOLUME)
        } else {
            0.0
        };
        if let Some(sound) = &self.sound {
            sound.stream.set_volume(self.volume);
        }
    }

    /// Ends the programs, keeping the place. The next [`Player::update`] starts what it needs.
    pub fn suspend(&mut self) {
        self.stop_decoders();
    }

    fn stop_decoders(&mut self) {
        self.sound = None;
        self.sound_over = false;
        self.pictures = None;
        self.pictures_over = false;
        self.wall = None;
        self.broken = false;
    }

    fn fail(&mut self, why: String) {
        // What ffmpeg says may hold the whole path of the file: its name is enough.
        let why = without_path(&why, &self.path, &self.name);
        tracing::warn!("media: {}: {why}", self.name);
        self.error = Some(why);
    }

    /// A decoder ended with an error, or was ended, half way through the file: both stop where the
    /// file is, and playing again starts them again.
    fn stopped(&mut self, complaint: Option<String>) {
        let at = self.position;
        self.playing = false;
        self.stop_decoders();
        self.broken = true;
        self.pictures_over = true;
        let why = complaint.map_or_else(String::new, |why| format!(" ({why})"));
        self.fail(format!(
            "the decoder stopped at {at:.1} s{why}: play again to go on from there"
        ));
    }

    /// Whether `seconds` is as far as the end, as nearly as the length of a file is known.
    fn near_end(&self, seconds: f64) -> bool {
        self.info
            .duration
            .is_some_and(|d| seconds >= d - (d * SHORT).max(1.0))
    }

    /// A decoder that started at `start` gave nothing. That is a failure if it said why, or if it
    /// started at the beginning; further on, one part of a file may just be over before the other.
    fn nothing_came(&mut self, start: f64, complaint: Option<String>, otherwise: &str) {
        match complaint {
            Some(why) => self.fail(why),
            None if start < 0.5 => self.fail(otherwise.into()),
            None => {}
        }
    }

    fn start_sound(&mut self) {
        let Some(audio) = &self.info.audio else {
            return;
        };
        let start = self.position;
        let started = match &self.tools {
            Some(tools) => {
                let seeking = self.info.seeking;
                let args = decode::sound_args(&self.path, audio.stream, start, seeking, self.speed);
                let capacity = (AHEAD * f64::from(SAMPLE_RATE)) as usize;
                let (stream, writer) = self.audio.stream(SAMPLE_RATE, capacity);
                decode::sound(tools, &args, writer)
                    .map(|process| (stream, Some(process), self.speed / f64::from(SAMPLE_RATE)))
                    .map_err(|e| format!("ffmpeg could not be run: {e}"))
            }
            None => FileDecoder::open(&self.path)
                .map_err(|e| e.to_string())
                .and_then(|file| {
                    let rate = f64::from(file.rate());
                    // Without ffmpeg a faster sound is also a higher one.
                    let heard = (rate * self.speed).round() as u32;
                    let capacity = (AHEAD * f64::from(heard)) as usize;
                    let (stream, writer) = self.audio.stream(heard, capacity);
                    decode::built_in(file, start, writer)
                        .map_err(|e| e.to_string())
                        .map(|()| (stream, None, 1.0 / rate))
                }),
        };
        match started {
            Ok((stream, process, step)) => {
                stream.set_volume(self.volume);
                stream.set_paused(!self.playing);
                self.sound = Some(Sound {
                    stream,
                    process,
                    start,
                    step,
                    clock: Clock::default(),
                });
            }
            Err(why) => {
                self.sound_over = true;
                self.fail(why);
            }
        }
    }

    fn start_pictures(&mut self, start: f64) {
        let (Some(video), Some(tools)) = (&self.info.video, &self.tools) else {
            return;
        };
        // No more than are shown: at a higher speed the file goes by faster.
        let fps = (video.fps.min(MOST_FPS) / self.speed.max(1.0)).max(1.0);
        // Past the last picture of a file with more sound, that picture is still the one to show.
        let start = video.end.map_or(start, |end| {
            start.min((end - (1.0 / fps).max(0.1)).max(0.0))
        });
        let seeking = self.info.seeking;
        let args = decode::picture_args(&self.path, video.stream, start, seeking, fps, self.size);
        match decode::pictures(tools, &args, self.size) {
            Ok((process, coming)) => {
                self.pictures = Some(Pictures {
                    coming,
                    process,
                    next: None,
                    size: self.size,
                    start,
                    fps,
                    received: 0,
                    over: false,
                    since: None,
                });
            }
            Err(e) => {
                self.pictures_over = true;
                self.fail(format!("ffmpeg could not be run: {e}"));
            }
        }
    }

    /// Moves on to `now`, the time passed since any fixed moment, and says whether the picture
    /// changed.
    pub fn update(&mut self, now: Duration) -> bool {
        self.now = self.now.max(now);
        let now = self.now;
        if let Some((size, since)) = self.resize
            && now.saturating_sub(since) >= SETTLE
        {
            self.apply_size(size);
        }
        if self.playing && self.sound.is_none() && !self.sound_over {
            self.start_sound();
        }
        self.follow_clock(now);
        let wanted = self.size.0 > 0 && self.size.1 > 0;
        if wanted && self.pictures.is_none() && !self.pictures_over && !self.ended {
            // A moment before the end, so that there is a last picture to show.
            let last = self.info.duration.map_or(f64::MAX, |d| (d - 0.1).max(0.0));
            self.start_pictures(self.position.min(last));
        }
        let changed = self.show_due(now);
        self.check_end();
        if self.stepped {
            self.wait_for_sound();
        }
        if self.playing && now.saturating_sub(self.logged) >= Duration::from_secs(10) {
            self.logged = now;
            tracing::info!(
                "media: at {:.3} s, picture of {:.3} s, {} shown, {} dropped",
                self.position,
                self.stats.picture_time,
                self.stats.shown,
                self.stats.dropped,
            );
        }
        changed
    }

    /// Sets `position` from the sound, or from the caller's clock when there is none.
    fn follow_clock(&mut self, now: Duration) {
        if !self.playing {
            return;
        }
        if let Some(sound) = &mut self.sound {
            let time = sound.time(now, self.stepped);
            self.position = self.position.max(time);
            if !sound.stream.finished() {
                return;
            }
            // The sound is over, or never came: from here on the clock is the caller's.
            let silent = sound.stream.taken() == 0;
            let start = sound.start;
            let end = sound.start + sound.stream.taken() as f64 * sound.step;
            self.position = self.position.max(end);
            let (failed, why) = sound
                .process
                .as_mut()
                .map_or((false, None), Process::finish);
            self.sound = None;
            self.sound_over = true;
            self.wall = Some((self.position, now));
            if silent {
                let why = why.or_else(|| failed.then(|| "the sound decoder stopped".into()));
                self.nothing_came(start, why, "no sound could be decoded");
            } else {
                self.reached = self.reached.max(end);
                if failed && !self.near_end(end) {
                    self.stopped(why);
                }
            }
            return;
        }
        match self.wall {
            Some((at, then)) => {
                self.position = at + now.saturating_sub(then).as_secs_f64() * self.speed;
            }
            None => self.wall = Some((self.position, now)),
        }
    }

    /// Takes the pictures whose time has come, and keeps the newest of them.
    fn show_due(&mut self, now: Duration) -> bool {
        let time = self.position;
        let Some(pictures) = &mut self.pictures else {
            return false;
        };
        let mut due: Option<RawPicture> = None;
        loop {
            pictures.fetch(self.stepped);
            match &pictures.next {
                Some((number, _)) if pictures.time(*number) <= time + 1e-6 => {
                    if due.is_some() {
                        self.stats.dropped += 1;
                    }
                    due = pictures.next.take();
                }
                _ => break,
            }
        }
        // Counted from the first picture: finding the place may take a while.
        if pictures.received > 0 {
            pictures.since.get_or_insert(now);
            let got = pictures.time(pictures.received);
            self.reached = self.reached.max(got);
        }
        let size = pictures.size;
        let mut changed = false;
        if let Some((number, rgb)) = due {
            self.stats.shown += 1;
            self.stats.picture_time = pictures.time(number);
            changed = true;
            let pixels = rgb
                .chunks_exact(3)
                .map(|p| Rgba::rgb(p[0], p[1], p[2]))
                .collect();
            self.frame = Framebuffer::from_pixels(size.0, size.1, pixels);
            self.version += 1;
        }
        if pictures.over && pictures.next.is_none() {
            let none = pictures.received == 0;
            let start = pictures.start;
            let got = pictures.time(pictures.received);
            let (failed, why) = pictures.process.finish();
            self.pictures = None;
            self.pictures_over = true;
            if none {
                let why = why.or_else(|| failed.then(|| "the picture decoder stopped".into()));
                self.nothing_came(start, why, "no picture could be decoded");
            } else if failed && !self.near_end(got) {
                self.stopped(why);
            }
        } else if self.playing
            && !self.stepped
            // One that has not given its first picture yet is still finding its place.
            && pictures.received > 0
            && time - pictures.time(pictures.received) > TOO_LATE
            && pictures
                .since
                .is_some_and(|t| now.saturating_sub(t) >= BETWEEN_RESTARTS)
        {
            tracing::warn!("media: the pictures are late, decoding from {time:.1} s on");
            self.pictures = None;
        }
        changed
    }

    fn check_end(&mut self) {
        if !self.playing {
            return;
        }
        let sound_done = self.info.audio.is_none() || self.sound_over;
        let time = self.position;
        let past = self.info.duration.is_some_and(|d| time >= d - 1e-3);
        let no_pictures_left = self.info.video.is_none() || self.pictures_over;
        // With no sound, the length of the file or the last picture says when it ends.
        let done = sound_done && (past || (no_pictures_left && self.info.video.is_some()))
            || (self.info.video.is_none() && self.sound_over);
        if done {
            self.playing = false;
            self.ended = true;
            // A file that was cut, or damaged, gives less than it says: known once every stream
            // it has was decoded to where it stops.
            let decoded = (self.info.video.is_none() || self.pictures_over) && sound_done;
            if let Some(duration) = self.info.duration
                && decoded
                && !self.near_end(self.reached)
                && !self.near_end(self.sought)
            {
                self.position = self.reached.max(self.sought);
                if self.error.is_none() {
                    self.fail(format!(
                        "stopped at {:.1} of {duration:.1} s: the file may be cut short or damaged",
                        self.position
                    ));
                }
            } else if let Some(duration) = self.info.duration {
                self.position = duration;
            }
            self.sound = None;
            self.pictures = None;
        }
    }

    fn wait_for_sound(&mut self) {
        let Some(sound) = &self.sound else {
            return;
        };
        let wanted = (STEP_AHEAD * self.speed.max(1.0) * f64::from(sound.stream.rate())) as usize;
        let wanted = wanted.min((AHEAD * f64::from(sound.stream.rate())) as usize / 2);
        let since = Instant::now();
        while sound.stream.queued() < wanted && !sound.stream.ended() {
            if since.elapsed() > PATIENCE {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}

/// `text` with the name of the file where it holds its path.
fn without_path(text: &str, path: &Path, name: &str) -> String {
    let path = path.display().to_string();
    printable(
        &text
            .replace(&format!("file:{path}"), name)
            .replace(&path, name),
    )
}

/// What can be said about a file without `ffprobe`.
fn without_ffmpeg(path: &Path, name: &str) -> Result<Info, MediaError> {
    match FileDecoder::open(path) {
        Ok(file) => Ok(Info {
            duration: file.duration().filter(|&d| d > 0.0),
            video: None,
            audio: Some(AudioInfo {
                stream: 0,
                codec: "built-in".into(),
            }),
            seeking: Seeking::Direct,
        }),
        Err(error) => {
            let kind = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase());
            Err(match kind.as_deref() {
                Some("wav" | "mp3" | "ogg" | "flac") => {
                    MediaError::Unreadable(without_path(&error.to_string(), path, name))
                }
                Some(
                    "mp4" | "m4v" | "m4a" | "mkv" | "webm" | "mov" | "avi" | "flv" | "mpg" | "mpeg"
                    | "ts" | "wmv" | "wma" | "ogv" | "opus" | "aac" | "aiff" | "3gp",
                ) => MediaError::NeedsFfmpeg(name.into()),
                _ => MediaError::Unreadable(format!(
                    "{name}: not a picture, or a sound that plays without ffmpeg; for videos and \
                     other sounds {}",
                    crate::INSTALL_HELP
                )),
            })
        }
    }
}
