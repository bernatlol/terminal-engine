//! The handle that a program keeps: everything that is played goes through it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::mixer::Mixer;
use crate::music::{self, Track};
use crate::output::{Driver, Output, millis_since, never};
use crate::stream::{self, Stream, StreamWriter};
use crate::synth::{Note, Wave, note_options};
use crate::voice::{VoiceState, volume_of};
use crate::{AudioError, PlayOptions, Sound, Voice};

/// Samples per second of an offline audio that is not told otherwise.
const DEFAULT_RATE: u32 = 44_100;

/// Where the sound is going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The device is still being opened. Sounds may already be started.
    Starting,
    /// Playing on the sound card.
    Playing(String),
    /// Nothing is heard, and why. Sounds start and end as usual.
    Silent(String),
    /// [`Audio::offline`]: samples come out of [`Audio::render`].
    Offline,
}

/// What the program, the device and the clock share.
pub(crate) struct Shared {
    mixer: Mutex<Mixer>,
    status: Mutex<Status>,
    pub(crate) stop: AtomicBool,
    start: Instant,
    /// When the device last asked for samples, in milliseconds since `start`.
    pub(crate) fed: AtomicU64,
}

impl Shared {
    /// The mixer is used again even if a thread panicked while holding it: it has no state that a
    /// half-done change can break.
    pub(crate) fn mixer(&self) -> MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_status(&self, status: Status) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }

    pub(crate) fn now(&self) -> u64 {
        millis_since(self.start)
    }

    /// Time since the audio started.
    pub(crate) fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

struct Inner {
    shared: Arc<Shared>,
    /// Rate of an offline audio.
    offline: Option<u32>,
    _driver: Option<Driver>,
}

/// Sound of a program. Clones share it, and the device closes when the last one is dropped.
#[derive(Clone)]
pub struct Audio {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio")
            .field("status", &self.status())
            .field("voices", &self.voices())
            .finish()
    }
}

fn shared(status: Status) -> Arc<Shared> {
    Arc::new(Shared {
        mixer: Mutex::new(Mixer::default()),
        status: Mutex::new(status),
        stop: AtomicBool::new(false),
        start: Instant::now(),
        fed: never(),
    })
}

impl Audio {
    /// Sound through the default device of the system. It returns at once, never fails, and never
    /// waits for the device: without one the program runs the same, in silence.
    ///
    /// With the environment variable `TE_AUDIO` set to `off`, no device is opened.
    pub fn open() -> Self {
        if std::env::var_os("TE_AUDIO").is_some_and(|v| v.eq_ignore_ascii_case("off")) {
            return Self::silent("TE_AUDIO is off");
        }
        #[cfg(feature = "device")]
        {
            Self::with_output(Box::new(crate::output::SoundCard))
        }
        #[cfg(not(feature = "device"))]
        {
            Self::silent("built without the audio device")
        }
    }

    /// Sound that is timed like the real one and heard by nobody.
    pub fn silent(why: &str) -> Self {
        Self::live(Status::Silent(why.into()), None)
    }

    // Without a device backend only the tests have an output to give.
    #[cfg_attr(not(any(feature = "device", test)), allow(dead_code))]
    pub(crate) fn with_output(output: Box<dyn Output>) -> Self {
        Self::live(Status::Starting, Some(output))
    }

    fn live(status: Status, output: Option<Box<dyn Output>>) -> Self {
        let shared = shared(status);
        let driver = Driver::start(shared.clone(), output);
        Self {
            inner: Arc::new(Inner {
                shared,
                offline: None,
                _driver: Some(driver),
            }),
        }
    }

    /// Sound that only moves when [`Audio::render`] asks for it, at `rate` samples per second (0 gives
    /// 44,100). The same calls give the same samples, on any machine.
    pub fn offline(rate: u32) -> Self {
        Self {
            inner: Arc::new(Inner {
                shared: shared(Status::Offline),
                offline: Some(if rate == 0 { DEFAULT_RATE } else { rate }),
                _driver: None,
            }),
        }
    }

    /// Where the sound is going now.
    pub fn status(&self) -> Status {
        self.inner.shared.status()
    }

    /// Of an offline audio, fills `out` with the next samples, left and right in turn, and gives
    /// `true`. Any other audio has its own listener: `out` becomes silence.
    pub fn render(&self, out: &mut [f32]) -> bool {
        match self.inner.offline {
            Some(rate) => {
                self.inner.shared.mixer().render(out, rate);
                true
            }
            None => {
                out.fill(0.0);
                false
            }
        }
    }

    /// Samples per second of an offline audio.
    pub fn offline_rate(&self) -> Option<u32> {
        self.inner.offline
    }

    /// How many sounds and notes are in the mixer. Music is not counted.
    pub fn voices(&self) -> usize {
        self.inner.shared.mixer().voices()
    }

    /// Plays a sound. [`Sound::play`] and [`Sound::play_with`] do the same.
    pub fn play(&self, sound: &Sound, options: PlayOptions) -> Voice {
        let state = VoiceState::new(options);
        self.inner
            .shared
            .mixer()
            .play_sound(sound.clone(), options.looping, state.clone());
        Voice::new(state)
    }

    /// `te.beep`: a tone of `freq` Hz for `seconds`. The defaults in the scripting API are 440 Hz,
    /// 0.1 s, a square wave and volume 0.5.
    pub fn beep(&self, freq: f32, seconds: f32, wave: Wave, volume: f32) -> Voice {
        self.note(Note::beep(wave, freq, seconds), volume)
    }

    pub(crate) fn note(&self, note: Note, volume: f32) -> Voice {
        let state = note_options(volume);
        self.inner.shared.mixer().play_note(note, state.clone());
        Voice::new(state)
    }

    /// A sound that arrives while it plays, such as that of a video: `rate` frames per second, and
    /// room for `capacity` of them. It is heard at the volume of the music and its bus.
    pub fn stream(&self, rate: u32, capacity: usize) -> (Stream, StreamWriter) {
        let (stream, writer, state) = stream::stream(rate, capacity);
        self.inner
            .shared
            .mixer()
            .play_stream(stream::Playing::new(state));
        (stream, writer)
    }

    /// The music: one piece at a time.
    pub fn music(&self) -> Music<'_> {
        Music { audio: self }
    }

    /// The bus called `"master"`, `"music"` or `"sfx"`.
    pub fn bus(&self, name: &str) -> Option<Bus<'_>> {
        BusName::from_name(name).map(|name| self.bus_of(name))
    }

    /// A bus, without looking it up by name.
    pub fn bus_of(&self, name: BusName) -> Bus<'_> {
        Bus { audio: self, name }
    }

    fn mixer(&self) -> MutexGuard<'_, Mixer> {
        self.inner.shared.mixer()
    }
}

/// `te.music`.
#[derive(Debug, Clone, Copy)]
pub struct Music<'a> {
    audio: &'a Audio,
}

impl Music<'_> {
    /// Plays a file, decoding it as it goes. Whatever was playing fades out while this fades in, over
    /// `fade` seconds. The defaults in the scripting API are `loop=True` and `fade=0.5`.
    ///
    /// If the file cannot be played, the music that was on stays on.
    pub fn play(&self, path: impl AsRef<Path>, looping: bool, fade: f32) -> Result<(), AudioError> {
        let stream = music::from_file(path.as_ref(), looping)?;
        self.audio
            .mixer()
            .play_music(Track::new(stream, fade), fade);
        Ok(())
    }

    /// Like [`Music::play`], for a file that is already in memory.
    pub fn play_bytes(&self, bytes: Arc<[u8]>, looping: bool, fade: f32) -> Result<(), AudioError> {
        let stream = music::from_bytes(bytes.to_vec(), looping)?;
        self.audio
            .mixer()
            .play_music(Track::new(stream, fade), fade);
        Ok(())
    }

    /// Fades the music out over `fade` seconds (0.5 by default in the scripting API).
    pub fn stop(&self, fade: f32) {
        self.audio.mixer().stop_music(fade);
    }

    /// Whether a piece is playing and has not been told to stop.
    pub fn is_playing(&self) -> bool {
        self.audio.mixer().music_playing()
    }

    /// `te.music.volume`.
    pub fn volume(&self) -> f32 {
        self.audio.mixer().music_volume
    }

    /// Sets `te.music.volume`, which applies along with the `"music"` and `"master"` buses.
    pub fn set_volume(&self, volume: f32) {
        self.audio.mixer().music_volume = volume_of(volume);
    }
}

/// The three volume controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusName {
    /// Everything.
    Master,
    /// The music.
    Music,
    /// Sounds and notes.
    Sfx,
}

impl BusName {
    /// The bus called `"master"`, `"music"` or `"sfx"`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "master" => Some(Self::Master),
            "music" => Some(Self::Music),
            "sfx" => Some(Self::Sfx),
            _ => None,
        }
    }
}

/// `te.audio.bus(name)`.
#[derive(Debug, Clone, Copy)]
pub struct Bus<'a> {
    audio: &'a Audio,
    name: BusName,
}

impl Bus<'_> {
    /// The volume of the bus, 1 at the start.
    pub fn volume(&self) -> f32 {
        let mixer = self.audio.mixer();
        match self.name {
            BusName::Master => mixer.master,
            BusName::Music => mixer.music_bus,
            BusName::Sfx => mixer.sfx_bus,
        }
    }

    /// Sets the volume of the bus.
    pub fn set_volume(&self, volume: f32) {
        let mut mixer = self.audio.mixer();
        let slot = match self.name {
            BusName::Master => &mut mixer.master,
            BusName::Music => &mut mixer.music_bus,
            BusName::Sfx => &mut mixer.sfx_bus,
        };
        *slot = volume_of(volume);
    }
}
