//! Sound (`docs/API.md` §9). The mixer is opened on first use and kept moving by the loop; the calls
//! of the API are not built yet.

use te_audio::Audio;

use crate::config::CliOptions;
use crate::engine::Shared;
use crate::error::{ApiError, ApiResult};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.Sound", Group::Base),
    ("te.Sound.load", Group::Base),
    ("Sound.play", Group::Base),
    ("Voice.stop", Group::Base),
    ("Voice.volume", Group::Base),
    ("Voice.pitch", Group::Base),
    ("te.music.play", Group::Base),
    ("te.music.stop", Group::Base),
    ("te.music.volume", Group::Base),
    ("te.beep", Group::Base),
    ("te.synth.Voice", Group::Base),
    ("te.audio.bus", Group::Base),
];

/// Samples per second of the silent mixer of headless runs.
const OFFLINE_RATE: u32 = 48_000;

/// The sound of a run.
pub(crate) struct State {
    audio: Option<Audio>,
    /// `--no-audio` or a headless command line: the sound card is never opened.
    silent: bool,
}

impl State {
    pub(crate) fn new(options: &CliOptions) -> Self {
        State {
            audio: None,
            silent: options.headless || !options.audio,
        }
    }

    /// The mixer, opened now if it was not. Headless windows get one that plays into memory.
    pub(crate) fn mixer(&mut self, headless: bool) -> &Audio {
        let silent = self.silent || headless;
        self.audio.get_or_insert_with(|| {
            if silent {
                Audio::offline(OFFLINE_RATE)
            } else {
                Audio::open()
            }
        })
    }
}

/// Moves a silent mixer on by a frame of `dt` seconds, so that its sounds end.
pub(crate) fn frame(shared: &Shared, dt: f64) {
    shared.with(|e| {
        let Some(audio) = &e.audio.audio else {
            return;
        };
        if audio.offline_rate().is_some() {
            // Stereo; never more than a second in one go.
            let samples = (dt.clamp(0.0, 1.0) * f64::from(OFFLINE_RATE)) as usize * 2;
            audio.render(&mut vec![0.0; samples]);
        }
    });
}

/// `te.beep(freq, dur, wave, volume)`. Not built yet.
pub fn beep(_shared: &Shared, _freq: f64, _dur: f64, _wave: &str, _volume: f64) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.beep"))
}

/// `te.Sound.load(path)`. Not built yet.
pub fn load_sound(_shared: &Shared, _path: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.Sound"))
}

/// `te.music.play(path, loop, fade)`. Not built yet.
pub fn music_play(_shared: &Shared, _path: &str, _looping: bool, _fade: f64) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.music"))
}

/// `te.synth.Voice(wave, adsr)`. Not built yet.
pub fn synth_voice(_shared: &Shared, _wave: &str, _adsr: [f64; 4]) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.synth"))
}

/// `te.audio.bus(name)`. Not built yet.
pub fn bus(_shared: &Shared, _name: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented("te.audio"))
}

/// Whether the mixer has been opened.
pub fn is_open(shared: &Shared) -> bool {
    shared.with(|e| e.audio.audio.is_some())
}

/// Opens the mixer if it is not, and gives the number of sounds playing.
pub fn voices(shared: &Shared) -> usize {
    let headless = shared.with(|e| e.options.headless);
    shared.with(|e| e.audio.mixer(headless).voices())
}
