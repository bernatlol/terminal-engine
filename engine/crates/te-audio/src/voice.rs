//! The handle of one sound that is playing, and how to start it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::bounded;

/// Highest volume of a voice, a bus or the music: four times as loud as the file.
pub const MAX_VOLUME: f32 = 4.0;
/// Lowest and highest pitch: a sound at pitch 0 would never end.
pub const PITCH_RANGE: (f32, f32) = (0.01, 100.0);

pub(crate) fn volume_of(value: f32) -> f32 {
    bounded(value, 0.0, MAX_VOLUME, 0.0)
}

pub(crate) fn pitch_of(value: f32) -> f32 {
    bounded(value, PITCH_RANGE.0, PITCH_RANGE.1, 1.0)
}

pub(crate) fn pan_of(value: f32) -> f32 {
    bounded(value, -1.0, 1.0, 0.0)
}

/// How to play a sound. The defaults are those of `Sound.play` in `docs/API.md`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayOptions {
    /// 0 is silent and 1 is as loud as the file.
    pub volume: f32,
    /// Speed and tone: 2 is an octave up and half as long.
    pub pitch: f32,
    /// Start again at the end, until stopped. `loop` in the scripting API.
    pub looping: bool,
    /// -1 is left only, 0 the middle and 1 right only.
    pub pan: f32,
}

impl Default for PlayOptions {
    fn default() -> Self {
        Self {
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            pan: 0.0,
        }
    }
}

/// What a voice shares with the mixer. Numbers are kept as the bits of an `f32`.
#[derive(Debug)]
pub(crate) struct VoiceState {
    volume: AtomicU32,
    pitch: AtomicU32,
    pan: AtomicU32,
    stop: AtomicBool,
    finished: AtomicBool,
}

impl VoiceState {
    pub(crate) fn new(options: PlayOptions) -> Arc<Self> {
        Arc::new(Self {
            volume: AtomicU32::new(volume_of(options.volume).to_bits()),
            pitch: AtomicU32::new(pitch_of(options.pitch).to_bits()),
            pan: AtomicU32::new(pan_of(options.pan).to_bits()),
            stop: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        })
    }

    pub(crate) fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub(crate) fn pitch(&self) -> f32 {
        f32::from_bits(self.pitch.load(Ordering::Relaxed))
    }

    pub(crate) fn pan(&self) -> f32 {
        f32::from_bits(self.pan.load(Ordering::Relaxed))
    }

    pub(crate) fn stop_asked(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub(crate) fn finish(&self) {
        self.finished.store(true, Ordering::Relaxed);
    }
}

/// One sound that was started. Changes are heard within a few milliseconds.
///
/// Dropping the handle does not stop the sound.
#[derive(Debug, Clone)]
pub struct Voice {
    state: Arc<VoiceState>,
}

impl Voice {
    pub(crate) fn new(state: Arc<VoiceState>) -> Self {
        Self { state }
    }

    /// Stops the sound, with a very short fade so that it does not click. A synth voice plays the
    /// release of its envelope.
    pub fn stop(&self) {
        self.state.stop.store(true, Ordering::Relaxed);
    }

    /// Whether the sound is still going: not stopped, not ended and not pushed out by newer ones.
    pub fn is_playing(&self) -> bool {
        !self.state.stop_asked() && !self.state.finished.load(Ordering::Relaxed)
    }

    /// The volume of this voice, before the buses.
    pub fn volume(&self) -> f32 {
        self.state.volume()
    }

    /// Sets the volume, between 0 and [`MAX_VOLUME`].
    pub fn set_volume(&self, volume: f32) {
        let bits = volume_of(volume).to_bits();
        self.state.volume.store(bits, Ordering::Relaxed);
    }

    /// The pitch of this voice.
    pub fn pitch(&self) -> f32 {
        self.state.pitch()
    }

    /// Sets the pitch, within [`PITCH_RANGE`].
    pub fn set_pitch(&self, pitch: f32) {
        let bits = pitch_of(pitch).to_bits();
        self.state.pitch.store(bits, Ordering::Relaxed);
    }

    /// Where the voice sounds, from -1 (left) to 1 (right).
    pub fn pan(&self) -> f32 {
        self.state.pan()
    }

    /// Moves the voice between left and right.
    pub fn set_pan(&self, pan: f32) {
        let bits = pan_of(pan).to_bits();
        self.state.pan.store(bits, Ordering::Relaxed);
    }
}
