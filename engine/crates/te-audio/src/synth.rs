//! Chiptune-style synthesis: oscillators shaped by an attack, decay, sustain and release envelope.
//!
//! Nothing here depends on the sample rate or on the machine's maths library, so the same notes give
//! the same samples everywhere.

use crate::voice::{VoiceState, volume_of};
use crate::{Audio, PlayOptions, bounded};

/// Highest note, in Hz. The lowest is 1 Hz.
pub const MAX_FREQUENCY: f32 = 20_000.0;
/// Longest attack, decay, release or beep, in seconds.
pub const MAX_SECONDS: f32 = 600.0;

/// The shape of an oscillator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    /// Half the time up, half down.
    Square,
    /// A ramp from the bottom to the top.
    Saw,
    /// Straight up and straight down.
    Triangle,
    /// Random values, changed eight times per period of the frequency.
    Noise,
}

impl Wave {
    /// The wave called `"square"`, `"saw"`, `"triangle"` or `"noise"`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "square" => Some(Self::Square),
            "saw" => Some(Self::Saw),
            "triangle" => Some(Self::Triangle),
            "noise" => Some(Self::Noise),
            _ => None,
        }
    }

    /// The name that [`Wave::from_name`] reads.
    pub fn name(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Saw => "saw",
            Self::Triangle => "triangle",
            Self::Noise => "noise",
        }
    }
}

/// How the loudness of a note changes: up in `attack` seconds, down in `decay` seconds to the
/// `sustain` level (0 to 1), and to silence in `release` seconds once the note is stopped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Adsr {
    /// Seconds to reach full loudness.
    pub attack: f32,
    /// Seconds to fall to the sustain level.
    pub decay: f32,
    /// Level held until the note is stopped. At 0 the note ends by itself after the decay.
    pub sustain: f32,
    /// Seconds to fade out after the note is stopped.
    pub release: f32,
}

impl Default for Adsr {
    fn default() -> Self {
        Self {
            attack: 0.005,
            decay: 0.05,
            sustain: 0.7,
            release: 0.05,
        }
    }
}

impl From<(f32, f32, f32, f32)> for Adsr {
    fn from((attack, decay, sustain, release): (f32, f32, f32, f32)) -> Self {
        Self {
            attack,
            decay,
            sustain,
            release,
        }
    }
}

impl Adsr {
    fn bounded(self) -> Self {
        let time = |t| bounded(t, 0.0, MAX_SECONDS, 0.0);
        Self {
            attack: time(self.attack),
            decay: time(self.decay),
            sustain: bounded(self.sustain, 0.0, 1.0, 0.0),
            release: time(self.release),
        }
    }
}

/// An instrument: `te.synth.Voice(wave, adsr)`. It makes no sound until a note is played.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Voice {
    /// The shape of the oscillator.
    pub wave: Wave,
    /// How each note starts and ends.
    pub adsr: Adsr,
}

impl Voice {
    /// An instrument with this wave and envelope.
    pub fn new(wave: Wave, adsr: impl Into<Adsr>) -> Self {
        Self {
            wave,
            adsr: adsr.into(),
        }
    }

    /// Starts a note of `freq` Hz, which sounds until the voice it returns is stopped. Several notes
    /// of one instrument may sound at once.
    pub fn play(&self, audio: &Audio, freq: f32, volume: f32) -> crate::Voice {
        audio.note(Note::new(self.wave, self.adsr, freq, None), volume)
    }
}

/// One note that is sounding.
#[derive(Debug)]
pub(crate) struct Note {
    wave: Wave,
    adsr: Adsr,
    freq: f32,
    /// Seconds after which the note is stopped by itself.
    gate: Option<f64>,
    /// Seconds since it started.
    time: f64,
    /// Position within the period, from 0 to 1.
    phase: f64,
    /// State and last value of the noise generator.
    random: u32,
    noise: f32,
    /// When it was released, and how loud it was then.
    released: Option<(f64, f32)>,
}

impl Note {
    pub(crate) fn new(wave: Wave, adsr: Adsr, freq: f32, seconds: Option<f32>) -> Self {
        let mut note = Self {
            wave,
            adsr: adsr.bounded(),
            freq: bounded(freq, 1.0, MAX_FREQUENCY, 440.0),
            gate: seconds.map(|s| f64::from(bounded(s, 0.0, MAX_SECONDS, 0.0))),
            time: 0.0,
            phase: 0.0,
            random: 0x2545_f491,
            noise: 0.0,
            released: None,
        };
        note.noise = note.next_random();
        note
    }

    /// The note of `te.beep`: full loudness for `seconds`, with edges soft enough not to click.
    pub(crate) fn beep(wave: Wave, freq: f32, seconds: f32) -> Self {
        let seconds = bounded(seconds, 0.0, MAX_SECONDS, 0.0);
        let edge = 0.005_f32.min(seconds / 2.0);
        let adsr = Adsr {
            attack: edge,
            decay: 0.0,
            sustain: 1.0,
            release: edge,
        };
        Self::new(wave, adsr, freq, Some(seconds - edge))
    }

    /// A number between -1 and 1 (xorshift).
    fn next_random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as f32 / 8_388_608.0 - 1.0
    }

    /// Loudness of the envelope while the note is held.
    fn held_level(&self) -> f32 {
        let Adsr {
            attack,
            decay,
            sustain,
            ..
        } = self.adsr;
        let (t, attack, decay) = (self.time, f64::from(attack), f64::from(decay));
        if t < attack {
            (t / attack) as f32
        } else if t < attack + decay {
            1.0 - (1.0 - sustain) * ((t - attack) / decay) as f32
        } else {
            sustain
        }
    }

    /// The next sample at `rate` samples per second, or `None` once the note has ended.
    pub(crate) fn next(&mut self, rate: u32, pitch: f32, stop: bool) -> Option<f32> {
        if self.released.is_none() {
            if stop || self.gate.is_some_and(|gate| self.time >= gate) {
                self.released = Some((self.time, self.held_level()));
            } else if self.adsr.sustain == 0.0
                && self.time >= f64::from(self.adsr.attack + self.adsr.decay)
            {
                return None;
            }
        }
        let level = match self.released {
            Some((since, from)) => {
                let gone = self.time - since;
                let release = f64::from(self.adsr.release);
                if gone >= release {
                    return None;
                }
                from * (1.0 - (gone / release) as f32)
            }
            None => self.held_level(),
        };
        let phase = self.phase as f32;
        let value = match self.wave {
            Wave::Square => {
                if phase < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            Wave::Saw => 2.0 * phase - 1.0,
            Wave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
            Wave::Noise => self.noise,
        };
        let turn = f64::from(self.freq * pitch) / f64::from(rate);
        let next = self.phase + turn;
        if (next * 8.0) as u64 != (self.phase * 8.0) as u64 {
            self.noise = self.next_random();
        }
        self.phase = next.fract();
        self.time += 1.0 / f64::from(rate);
        Some(value * level)
    }
}

/// The options of a voice that plays a note.
pub(crate) fn note_options(volume: f32) -> std::sync::Arc<VoiceState> {
    VoiceState::new(PlayOptions {
        volume: volume_of(volume),
        ..PlayOptions::default()
    })
}
