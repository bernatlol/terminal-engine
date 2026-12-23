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
