//! A sound effect: a whole file decoded into memory, ready to be played many times at once.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;

use rodio::{Decoder, Source};
use te_core::panic::contain;

use crate::clean::{Cleaned, clean};
use crate::{Audio, AudioError, PlayOptions, Voice};

/// Largest sound file that is read, in bytes.
const MAX_FILE: u64 = 256 * 1024 * 1024;
/// Longest sound kept in memory, in frames: a bit over six minutes at 44,100 Hz, 128 MB. Longer
/// pieces are music, which is read as it plays.
const MAX_FRAMES: usize = 16 * 1024 * 1024;
/// Sample rates a sound or a piece may have.
pub(crate) const RATES: std::ops::RangeInclusive<u32> = 1000..=384_000;

#[derive(Debug)]
pub(crate) struct Samples {
    pub(crate) rate: u32,
    /// Left and right of each moment.
    pub(crate) frames: Vec<[f32; 2]>,
}

/// A decoded sound. Cloning it is cheap: the samples are shared.
#[derive(Debug, Clone)]
pub struct Sound {
    pub(crate) samples: Arc<Samples>,
}

/// Reads a file that is going to be decoded, refusing what is not an ordinary file (a device or a
/// pipe would never end) and what is too large.
pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>, AudioError> {
    let fail = |what: String| AudioError::new(what).in_file(path);
    // Asked before opening: opening a pipe waits for someone to write to it.
    let metadata = std::fs::metadata(path).map_err(|e| fail(e.to_string()))?;
    if !metadata.is_file() {
        return Err(fail("not a file".into()));
    }
    if metadata.len() > MAX_FILE {
        return Err(fail(format!("larger than {} MB", MAX_FILE >> 20)));
    }
    let file = File::open(path).map_err(|e| fail(e.to_string()))?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_FILE)
        .read_to_end(&mut bytes)
        .map_err(|e| fail(e.to_string()))?;
    Ok(bytes)
}

impl Sound {
    /// Loads a WAV, OGG Vorbis, MP3 or FLAC file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, AudioError> {
        let path = path.as_ref();
        Self::from_bytes(read_file(path)?).map_err(|e| e.in_file(path))
    }

    /// Decodes the contents of a sound file.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, AudioError> {
        contain(|| decode(bytes))
            .unwrap_or_else(|| Err(AudioError::new("this file cannot be decoded")))
    }

    /// A sound made by the program: `samples` has one value per channel and moment, between -1 and 1.
    /// Of more than two channels, the first two are kept.
    pub fn from_samples(rate: u32, channels: u16, samples: &[f32]) -> Result<Self, AudioError> {
        let channels = usize::from(channels);
        if channels == 0 {
            return Err(AudioError::new("a sound needs at least one channel"));
        }
        if samples.len() / channels > MAX_FRAMES {
            return Err(too_long());
        }
        let frames = samples
            .chunks_exact(channels)
            .map(|c| [finite(c[0]), finite(c[1.min(channels - 1)])])
            .collect();
        Self::from_frames(rate, frames)
    }

    fn from_frames(rate: u32, frames: Vec<[f32; 2]>) -> Result<Self, AudioError> {
        if !RATES.contains(&rate) {
            return Err(AudioError::new(format!("a sample rate of {rate} Hz")));
        }
        if frames.is_empty() {
            return Err(AudioError::new("there is no sound in it"));
        }
        Ok(Self {
            samples: Arc::new(Samples { rate, frames }),
        })
    }

    /// The bytes that the decoded samples take.
    pub fn bytes(&self) -> usize {
        size_of_val(&self.samples.frames[..])
    }

    /// Length in seconds at pitch 1.
    pub fn duration(&self) -> f32 {
        (self.samples.frames.len() as f64 / f64::from(self.samples.rate)) as f32
    }

    /// Plays the sound once, at its own volume and pitch.
    pub fn play(&self, audio: &Audio) -> Voice {
        audio.play(self, PlayOptions::default())
    }

    /// Plays the sound with a volume, pitch, loop and pan.
    pub fn play_with(&self, audio: &Audio, options: PlayOptions) -> Voice {
        audio.play(self, options)
    }
}

fn too_long() -> AudioError {
    AudioError::new("too long for a sound: play it as music")
}

/// A damaged file may hold values that are not numbers, or enormous ones.
pub(crate) fn finite(sample: f32) -> f32 {
    crate::bounded(sample, -4.0, 4.0, 0.0)
}

fn decode(bytes: Vec<u8>) -> Result<Sound, AudioError> {
    let Cleaned { bytes, frames: end } = clean(bytes)?;
    let end = end.unwrap_or(usize::MAX);
    let len = bytes.len() as u64;
    let mut decoder = Decoder::builder()
        .with_data(Cursor::new(bytes))
        .with_byte_len(len)
        .build()
        .map_err(|e| AudioError::new(format!("not a sound this engine reads ({e})")))?;
    let rate = decoder.sample_rate().get();
    let mut frames = Vec::new();
    while frames.len() < end {
        let Some(frame) = next_frame(&mut decoder) else {
            break;
        };
        if frames.len() >= MAX_FRAMES {
            return Err(too_long());
        }
        frames.push(frame);
    }
    Sound::from_frames(rate, frames)
}

/// The next left and right pair of a decoder, whatever its number of channels.
pub(crate) fn next_frame(source: &mut (impl Source + ?Sized)) -> Option<[f32; 2]> {
    let left = finite(source.next()?);
    let channels = source.channels().get();
    if channels == 1 {
        return Some([left, left]);
    }
    let right = finite(source.next()?);
    for _ in 2..channels {
        source.next()?;
    }
    Some([left, right])
}
