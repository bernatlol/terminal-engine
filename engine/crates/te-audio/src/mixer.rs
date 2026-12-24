//! Adds everything that is sounding into one stereo stream.

use std::sync::Arc;

use te_core::panic::contain;

use crate::music::Track;
use crate::sound::Sound;
use crate::stream;
use crate::synth::Note;
use crate::voice::VoiceState;

/// Most sounds at once. One more pushes out the oldest.
pub(crate) const MAX_VOICES: usize = 64;
/// Most pieces of music at once: the one playing and those still fading out.
const MAX_TRACKS: usize = 4;
/// Most streams at once. One more pushes out the oldest.
const MAX_STREAMS: usize = 16;
/// Seconds that a stopped sound takes to fade, so that it does not click.
const STOP_FADE: f32 = 0.005;

enum Kind {
    Sample {
        sound: Sound,
        position: f64,
        looping: bool,
    },
    Note(Note),
}

struct Playing {
    state: Arc<VoiceState>,
    kind: Kind,
    /// Loudness left of a sound that was stopped.
    tail: f32,
}

impl Playing {
    /// Adds the voice into `out`. `false` once it has nothing left.
    fn mix(&mut self, out: &mut [f32], rate: u32, bus: f32) -> bool {
        let stop = self.state.stop_asked();
        let volume = self.state.volume() * bus;
        let pitch = self.state.pitch();
        let pan = self.state.pan();
        // Panning turns down the far side and leaves the near one, so the middle is as in the file.
        let sides = [(1.0 - pan).min(1.0), (1.0 + pan).min(1.0)];
        match &mut self.kind {
            Kind::Note(note) => {
                for frame in out.chunks_exact_mut(2) {
                    let Some(value) = note.next(rate, pitch, stop) else {
                        return false;
                    };
                    frame[0] += value * volume * sides[0];
                    frame[1] += value * volume * sides[1];
                }
                true
            }
            Kind::Sample {
                sound,
                position,
                looping,
            } => {
                // Stopped before a single sample was heard.
                if stop && *position == 0.0 {
                    return false;
                }
                let samples = &sound.samples;
                let frames = &samples.frames;
                let length = frames.len() as f64;
                let step = f64::from(samples.rate) / f64::from(rate) * f64::from(pitch);
                for frame in out.chunks_exact_mut(2) {
                    if *position >= length {
                        if !*looping {
                            return false;
                        }
                        *position %= length;
                    }
                    let index = *position as usize;
                    let t = (*position - index as f64) as f32;
                    let now = frames[index];
                    let next = match frames.get(index + 1) {
                        Some(next) => *next,
                        None if *looping => frames[0],
                        None => now,
                    };
                    if stop {
                        self.tail -= 1.0 / (STOP_FADE * rate as f32);
                        if self.tail <= 0.0 {
                            return false;
                        }
                    }
                    for side in 0..2 {
                        let value = now[side] + (next[side] - now[side]) * t;
                        frame[side] += value * volume * self.tail * sides[side];
                    }
                    *position += step;
                }
                *looping || *position < length
            }
        }
    }
}

pub(crate) struct Mixer {
    voices: Vec<Playing>,
    tracks: Vec<Track>,
    streams: Vec<stream::Playing>,
    pub(crate) master: f32,
    pub(crate) music_bus: f32,
    pub(crate) sfx_bus: f32,
    /// `te.music.volume`, apart from the bus: the game may turn the music down for a moment without
    /// losing what the player chose.
    pub(crate) music_volume: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            voices: Vec::new(),
            tracks: Vec::new(),
            streams: Vec::new(),
            master: 1.0,
            music_bus: 1.0,
            sfx_bus: 1.0,
            music_volume: 1.0,
        }
    }
}

impl Mixer {
    pub(crate) fn play_sound(&mut self, sound: Sound, looping: bool, state: Arc<VoiceState>) {
        self.add(
            Kind::Sample {
                sound,
                position: 0.0,
                looping,
            },
            state,
        );
    }

    pub(crate) fn play_note(&mut self, note: Note, state: Arc<VoiceState>) {
        self.add(Kind::Note(note), state);
    }

    fn add(&mut self, kind: Kind, state: Arc<VoiceState>) {
        if self.voices.len() >= MAX_VOICES {
            self.voices.remove(0).state.finish();
        }
        self.voices.push(Playing {
            state,
            kind,
            tail: 1.0,
        });
    }

    pub(crate) fn voices(&self) -> usize {
        self.voices.len()
    }

    pub(crate) fn play_stream(&mut self, stream: stream::Playing) {
        if self.streams.len() >= MAX_STREAMS {
            self.streams.remove(0);
        }
        self.streams.push(stream);
    }

    /// Starts a piece, fading out whatever was playing over the same time.
    pub(crate) fn play_music(&mut self, track: Track, fade: f32) {
        self.stop_music(fade);
        if self.tracks.len() >= MAX_TRACKS {
            self.tracks.remove(0);
        }
        self.tracks.push(track);
    }

    pub(crate) fn stop_music(&mut self, fade: f32) {
        for track in &mut self.tracks {
            track.fade_out(fade);
        }
    }

    pub(crate) fn music_playing(&self) -> bool {
        self.tracks.iter().any(|t| !t.is_leaving())
    }

    /// Fills `out`, pairs of left and right samples at `rate` per second, and moves time on.
    pub(crate) fn render(&mut self, out: &mut [f32], rate: u32) {
        out.fill(0.0);
        let rate = rate.max(1);
        let sfx = self.master * self.sfx_bus;
        let music = self.master * self.music_bus * self.music_volume;
        // A decoder that panics on a damaged file loses its own sound and nothing else.
        self.voices.retain_mut(|voice| {
            let alive = contain(|| voice.mix(out, rate, sfx)).unwrap_or(false);
            if !alive {
                voice.state.finish();
            }
            alive
        });
        self.tracks
            .retain_mut(|track| contain(|| track.mix(out, rate, music)).unwrap_or(false));
        self.streams
            .retain_mut(|stream| stream.mix(out, rate, music));
        for sample in out {
            *sample = sample.clamp(-1.0, 1.0);
        }
    }
}
