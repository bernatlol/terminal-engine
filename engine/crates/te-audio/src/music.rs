//! Music: pieces decoded while they play, so that long ones take little memory. The file itself is
//! read whole when it is played, and not looked at again.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use rodio::{Decoder, Source};
use te_core::panic::contain;

use crate::AudioError;
use crate::clean::{Cleaned, clean};
use crate::sound::{RATES, next_frame, read_file};

/// Where the frames of a piece come from.
pub(crate) trait Stream: Send {
    /// Frames per second of the next frame.
    fn rate(&self) -> u32;
    /// The next left and right pair, or `None` at the end.
    fn frame(&mut self) -> Option<[f32; 2]>;
}

/// A looping piece shorter than this is kept in memory, so that it is not opened again and again.
const SHORT: usize = 32 * 1024;

type Reader = Box<dyn Source + Send>;

/// Opens the piece from its start. It is asked again each time a looping piece ends.
type Opener = Box<dyn Fn() -> Result<Reader, AudioError> + Send>;

/// A piece being decoded.
struct Decoded {
    reader: Reader,
    /// How to start again, for a looping piece.
    again: Option<Opener>,
    rate: u32,
    /// The frames read so far, while they are few, and where in them the piece is once all of it is
    /// there.
    kept: Vec<[f32; 2]>,
    replay: Option<usize>,
    /// Frames read in this turn, and how many of them a turn has at most.
    read: usize,
    end: usize,
}

impl Stream for Decoded {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn frame(&mut self) -> Option<[f32; 2]> {
        if let Some(at) = self.replay {
            self.replay = Some((at + 1) % self.kept.len());
            return Some(self.kept[at]);
        }
        loop {
            if self.read < self.end
                && let Some(frame) = next_frame(&mut self.reader)
            {
                // A file may change its rate on the way; an absurd one would take for ever.
                self.rate = self
                    .reader
                    .sample_rate()
                    .get()
                    .clamp(*RATES.start(), *RATES.end());
                if self.again.is_some() && self.read < SHORT {
                    self.kept.push(frame);
                } else {
                    self.kept = Vec::new();
                }
                self.read += 1;
                return Some(frame);
            }
            let again = self.again.as_ref()?;
            // Nothing was in it: opening it again would give nothing, without end.
            if self.read == 0 {
                return None;
            }
            if self.read == self.kept.len() {
                self.replay = Some(0);
                return self.frame();
            }
            self.reader = again().ok()?;
            self.read = 0;
        }
    }
}

/// A WAV, OGG Vorbis, MP3 or FLAC file decoded frame by frame, for a player that moves about in it.
pub struct FileDecoder {
    stream: Box<dyn Stream>,
    duration: Option<f64>,
}

impl std::fmt::Debug for FileDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDecoder")
            .field("rate", &self.rate())
            .field("duration", &self.duration)
            .finish()
    }
}

impl FileDecoder {
    /// Opens the file at its start. It is read whole, at most 256 MB of it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AudioError> {
        let path = path.as_ref();
        let in_file = |e: AudioError| e.in_file(path);
        let Cleaned { bytes, frames } = {
            let bytes = read_file(path)?;
            contain(|| clean(bytes))
                .unwrap_or_else(|| Err(AudioError::new("this file cannot be decoded")))
                .map_err(in_file)?
        };
        let bytes: Arc<[u8]> = bytes.into();
        let first = contain(|| decoder(bytes.clone()))
            .unwrap_or_else(|| Err(AudioError::new("this file cannot be decoded")))
            .map_err(in_file)?;
        let rate = f64::from(first.sample_rate().get().max(1));
        // An OGG says where it ends; the others are asked, and an MP3 may not know.
        let duration = frames
            .map(|frames| frames as f64 / rate)
            .or_else(|| first.total_duration().map(|d| d.as_secs_f64()));
        drop(first);
        let stream = build(
            Box::new(move || decoder(bytes.clone())),
            false,
            frames.unwrap_or(usize::MAX),
        )
        .map_err(in_file)?;
        Ok(Self { stream, duration })
    }

    /// Frames per second.
    pub fn rate(&self) -> u32 {
        self.stream.rate()
    }

    /// Length in seconds, if the file says.
    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    /// The next left and right pair, or `None` at the end. A damaged file may end early.
    pub fn frame(&mut self) -> Option<[f32; 2]> {
        contain(|| self.stream.frame()).flatten()
    }
}

fn build(open: Opener, looping: bool, end: usize) -> Result<Box<dyn Stream>, AudioError> {
    let reader =
        contain(&open).unwrap_or_else(|| Err(AudioError::new("this file cannot be decoded")))?;
    let rate = reader.sample_rate().get();
    if !RATES.contains(&rate) {
        return Err(AudioError::new(format!("a sample rate of {rate} Hz")));
    }
    Ok(Box::new(Decoded {
        reader,
        again: looping.then_some(open),
        rate,
        kept: Vec::new(),
        replay: None,
        read: 0,
        end,
    }))
}

fn decoder(bytes: Arc<[u8]>) -> Result<Reader, AudioError> {
    let len = bytes.len() as u64;
    let built = Decoder::builder()
        .with_data(Cursor::new(bytes))
        .with_byte_len(len)
        .build()
        .map_err(|e| AudioError::new(format!("not music this engine reads ({e})")))?;
    Ok(Box::new(built))
}

pub(crate) fn from_file(path: &Path, looping: bool) -> Result<Box<dyn Stream>, AudioError> {
    from_bytes(read_file(path)?, looping).map_err(|e| e.in_file(path))
}

pub(crate) fn from_bytes(bytes: Vec<u8>, looping: bool) -> Result<Box<dyn Stream>, AudioError> {
    let Cleaned { bytes, frames } = contain(|| clean(bytes))
        .unwrap_or_else(|| Err(AudioError::new("this file cannot be decoded")))?;
    let bytes: Arc<[u8]> = bytes.into();
    build(
        Box::new(move || decoder(bytes.clone())),
        looping,
        frames.unwrap_or(usize::MAX),
    )
}

/// A piece that is playing, fading in or fading out.
pub(crate) struct Track {
    stream: Box<dyn Stream>,
    /// The two frames around the current moment, and how far between them it is.
    now: [f32; 2],
    next: Option<[f32; 2]>,
    between: f64,
    started: bool,
    /// Loudness of the fade, from 0 to 1, and how much it changes each second.
    fade: f32,
    speed: f32,
}

impl Track {
    pub(crate) fn new(stream: Box<dyn Stream>, fade: f32) -> Self {
        let speed = fade_speed(fade);
        Self {
            stream,
            now: [0.0; 2],
            next: None,
            between: 0.0,
            started: false,
            fade: if speed.is_infinite() { 1.0 } else { 0.0 },
            speed,
        }
    }

    /// Starts fading out over `seconds`, from however loud it is now.
    pub(crate) fn fade_out(&mut self, seconds: f32) {
        let speed = fade_speed(seconds);
        if speed.is_infinite() {
            self.fade = 0.0;
        }
        // A piece already on its way out does not take longer for being asked again.
        self.speed = if self.speed < 0.0 {
            self.speed.min(-speed)
        } else {
            -speed
        };
    }

    pub(crate) fn is_leaving(&self) -> bool {
        self.speed < 0.0
    }

    /// Adds the piece into `out`. `false` when it has ended or faded away.
    pub(crate) fn mix(&mut self, out: &mut [f32], rate: u32, volume: f32) -> bool {
        if self.is_leaving() && self.fade <= 0.0 {
            return false;
        }
        if !self.started {
            self.started = true;
            let Some(first) = self.stream.frame() else {
                return false;
            };
            self.now = first;
            self.next = self.stream.frame();
        }
        let change = self.speed / rate as f32;
        for frame in out.chunks_exact_mut(2) {
            while self.between >= 1.0 {
                let Some(next) = self.next else {
                    return false;
                };
                self.now = next;
                self.next = self.stream.frame();
                self.between -= 1.0;
            }
            let after = self.next.unwrap_or(self.now);
            let t = self.between as f32;
            for side in 0..2 {
                let value = self.now[side] + (after[side] - self.now[side]) * t;
                frame[side] += value * self.fade * volume;
            }
            self.fade = (self.fade + change).clamp(0.0, 1.0);
            if self.speed < 0.0 && self.fade <= 0.0 {
                return false;
            }
            self.between += f64::from(self.stream.rate()) / f64::from(rate);
        }
        self.next.is_some() || self.between < 1.0
    }
}

/// Change of loudness per second of a fade that lasts `seconds`.
fn fade_speed(seconds: f32) -> f32 {
    if seconds > 0.0 {
        1.0 / seconds.min(crate::synth::MAX_SECONDS)
    } else {
        f32::INFINITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_decoded_frame_by_frame_to_its_end() {
        let jukebox =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/assets/jukebox");
        for name in ["music.ogg", "coin.wav"] {
            let mut file = FileDecoder::open(jukebox.join(name)).expect(name);
            let length = file.duration().expect("a length");
            let mut frames = 0u64;
            while file.frame().is_some() {
                frames += 1;
            }
            let played = frames as f64 / f64::from(file.rate());
            assert!(
                (played - length).abs() < 0.05,
                "{name}: {played} of {length}"
            );
        }
        assert!(FileDecoder::open(jukebox.join("picture.png")).is_err());
        assert!(FileDecoder::open(jukebox.join("missing.ogg")).is_err());
    }
}
