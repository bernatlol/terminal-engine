//! Sound of Terminal Engine: effects, streamed music, buses and chiptune synthesis.
//!
//! The names follow `te` in `docs/API.md` §9:
//!
//! | `te` | here |
//! |---|---|
//! | `te.Sound.load(path)` | [`Sound::load`] |
//! | `sound.play(volume, pitch, loop, pan)` | [`Sound::play_with`] and [`PlayOptions`] |
//! | `voice.stop()`, `.volume`, `.pitch` | [`Voice`] |
//! | `te.music.play/stop/volume` | [`Audio::music`] and [`Music`] |
//! | `te.beep(freq, dur, wave, volume)` | [`Audio::beep`] |
//! | `te.synth.Voice(wave, adsr)` | [`synth::Voice`] |
//! | `te.audio.bus("sfx").volume` | [`Audio::bus`] and [`Bus`] |
//! | the sound of `te.media.Video` | [`Audio::stream`], [`Stream`] and [`FileDecoder`] |
//!
//! Everything is mixed by this crate into stereo samples. [`Audio::open`] sends them to the sound
//! card, from threads of its own: it returns at once, and a machine with no working audio device
//! gives a program that runs the same and is silent. [`Audio::offline`] sends them nowhere until the
//! caller asks for them with [`Audio::render`], which is how the tests and headless runs listen.

mod audio;
mod clean;
mod mixer;
mod music;
mod output;
mod sound;
pub mod spatial;
mod stream;
pub mod synth;
mod voice;

pub use audio::{Audio, Bus, BusName, Music, Status};
pub use music::FileDecoder;
pub use sound::Sound;
pub use stream::{Stream, StreamWriter};
pub use synth::{Adsr, Wave};
pub use voice::{MAX_VOLUME, PITCH_RANGE, PlayOptions, Voice};

/// An error while reading a sound or a piece of music.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioError(String);

impl AudioError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// The same error, naming the file it came from.
    fn in_file(self, path: &std::path::Path) -> Self {
        Self(format!("{}: {}", path.display(), self.0))
    }
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AudioError {}

/// `value` kept between `low` and `high`, with anything that is not a number taken as `otherwise`.
fn bounded(value: f32, low: f32, high: f32, otherwise: f32) -> f32 {
    if value.is_nan() {
        otherwise
    } else {
        value.clamp(low, high)
    }
}
