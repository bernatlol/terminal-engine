//! Sound that arrives while it plays, from a decoder on another thread: the sound of a video.
//!
//! The mixer counts the frames it has taken, which is what keeps a picture in step with the sound.
//! A stream that runs out of frames is silent and its count stands still, so a picture that follows
//! it waits too. The queue has a fixed size: a decoder that is ahead waits for room.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::sound::{RATES, finite};
use crate::voice::volume_of;

/// Most frames a stream holds, whatever is asked for.
const MAX_CAPACITY: usize = 1 << 20;

#[derive(Debug)]
pub(crate) struct State {
    rate: u32,
    capacity: usize,
    queue: Mutex<VecDeque<[f32; 2]>>,
    /// Told when there is room again, or when nobody will listen any more.
    room: Condvar,
    taken: AtomicU64,
    volume: AtomicU32,
    paused: AtomicBool,
    /// The player let go of it.
    closed: AtomicBool,
    /// The decoder has no more to give.
    ended: AtomicBool,
}

impl State {
    fn queue(&self) -> MutexGuard<'_, VecDeque<[f32; 2]>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The listening end of a stream. Dropping it ends the sound and tells the decoder to stop.
#[derive(Debug)]
pub struct Stream {
    state: Arc<State>,
}

impl Stream {
    /// Frames per second of what is pushed into it.
    pub fn rate(&self) -> u32 {
        self.state.rate
    }

    /// Frames the mixer has taken since the start.
    pub fn taken(&self) -> u64 {
        self.state.taken.load(Ordering::Acquire)
    }

    /// Frames waiting to be played.
    pub fn queued(&self) -> usize {
        self.state.queue().len()
    }

    /// Whether the decoder has said that nothing more comes.
    pub fn ended(&self) -> bool {
        self.state.ended.load(Ordering::Acquire)
    }

    /// Whether everything that came has been taken and nothing more will.
    pub fn finished(&self) -> bool {
        self.ended() && self.queued() == 0
    }

    /// Stops taking frames, or takes them again.
    pub fn set_paused(&self, paused: bool) {
        self.state.paused.store(paused, Ordering::Release);
    }

    /// Loudness, between 0 and [`crate::MAX_VOLUME`], before the buses.
    pub fn set_volume(&self, volume: f32) {
        let bits = volume_of(volume).to_bits();
        self.state.volume.store(bits, Ordering::Relaxed);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.state.closed.store(true, Ordering::Release);
        // The frames are of no use to anyone now.
        self.state.queue().clear();
        self.state.room.notify_all();
    }
}

/// The decoding end of a stream. Dropping it says that nothing more comes.
#[derive(Debug)]
pub struct StreamWriter {
    state: Arc<State>,
}

impl StreamWriter {
    /// Adds pairs of left and right samples, waiting while there is no room. `false` once the other
    /// end is gone: there is no point in decoding any more.
    pub fn push(&self, mut frames: &[[f32; 2]]) -> bool {
        let state = &self.state;
        let mut queue = state.queue();
        while !frames.is_empty() {
            if state.closed.load(Ordering::Acquire) {
                return false;
            }
            let room = state.capacity.saturating_sub(queue.len());
            if room == 0 {
                queue = state
                    .room
                    .wait_timeout(queue, Duration::from_millis(100))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                continue;
            }
            let (now, later) = frames.split_at(room.min(frames.len()));
            queue.extend(now.iter().map(|f| [finite(f[0]), finite(f[1])]));
            frames = later;
        }
        !state.closed.load(Ordering::Acquire)
    }
}

impl Drop for StreamWriter {
    fn drop(&mut self) {
        self.state.ended.store(true, Ordering::Release);
    }
}

/// A new stream of `rate` frames per second that holds up to `capacity` of them.
pub(crate) fn stream(rate: u32, capacity: usize) -> (Stream, StreamWriter, Arc<State>) {
    let state = Arc::new(State {
        rate: rate.clamp(*RATES.start(), *RATES.end()),
        capacity: capacity.clamp(1, MAX_CAPACITY),
        queue: Mutex::new(VecDeque::new()),
        room: Condvar::new(),
        taken: AtomicU64::new(0),
        volume: AtomicU32::new(1.0f32.to_bits()),
        paused: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        ended: AtomicBool::new(false),
    });
    (
        Stream {
            state: state.clone(),
        },
        StreamWriter {
            state: state.clone(),
        },
        state,
    )
}

/// A stream as the mixer plays it.
pub(crate) struct Playing {
    state: Arc<State>,
    /// The frame being played and how far into it the mixer is.
    now: Option<[f32; 2]>,
    between: f64,
}

impl Playing {
    pub(crate) fn new(state: Arc<State>) -> Self {
        Self {
            state,
            now: None,
            between: 0.0,
        }
    }

    /// Adds the stream into `out`, at `rate` frames per second. `false` once it is of no more use.
    pub(crate) fn mix(&mut self, out: &mut [f32], rate: u32, bus: f32) -> bool {
        let state = &self.state;
        if state.closed.load(Ordering::Acquire) {
            return false;
        }
        if state.paused.load(Ordering::Acquire) {
            return true;
        }
        let volume = f32::from_bits(state.volume.load(Ordering::Relaxed)) * bus;
        let step = f64::from(state.rate) / f64::from(rate);
        let mut queue = state.queue();
        let mut taken = 0u64;
        for frame in out.chunks_exact_mut(2) {
            if self.now.is_none() {
                self.now = queue.pop_front();
            }
            let Some(now) = self.now else {
                break;
            };
            let next = queue.front().copied().unwrap_or(now);
            let t = self.between as f32;
            for side in 0..2 {
                frame[side] += (now[side] + (next[side] - now[side]) * t) * volume;
            }
            self.between += step;
            // Frames that the step went past, counted at once: the count is exact to the frame.
            while self.between >= 1.0 {
                if let Some(next) = queue.pop_front() {
                    self.now = Some(next);
                } else {
                    // Ran out. The last frame is over; more may still come.
                    self.now = None;
                    self.between = 1.0;
                }
                self.between -= 1.0;
                taken += 1;
                if self.now.is_none() {
                    break;
                }
            }
        }
        drop(queue);
        state.taken.fetch_add(taken, Ordering::AcqRel);
        state.room.notify_all();
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::Audio;

    fn render(audio: &Audio, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        assert!(audio.render(&mut out));
        out
    }

    #[test]
    fn the_count_is_of_what_was_taken_and_stands_without_frames() {
        let audio = Audio::offline(48_000);
        let (stream, writer) = audio.stream(48_000, 48_000);
        render(&audio, 100);
        assert_eq!(stream.taken(), 0);
        assert!(writer.push(&[[0.5, -0.5]; 300]));
        let out = render(&audio, 100);
        assert_eq!(&out[..2], &[0.5, -0.5]);
        assert_eq!(stream.taken(), 100);
        // Past what there is: silence, and the count stops at what came.
        let out = render(&audio, 1000);
        assert_eq!(&out[1998..], &[0.0, 0.0]);
        assert_eq!(stream.taken(), 300);
        assert!(!stream.finished());
        drop(writer);
        render(&audio, 10);
        assert_eq!(stream.taken(), 300);
        assert!(stream.finished());
    }

    #[test]
    fn another_rate_is_resampled_and_counted_in_its_own_frames() {
        let audio = Audio::offline(48_000);
        let (stream, writer) = audio.stream(24_000, 48_000);
        assert!(writer.push(&vec![[0.25, 0.25]; 24_000]));
        render(&audio, 24_000);
        assert_eq!(stream.taken(), 12_000);
    }

    #[test]
    fn a_paused_stream_waits_and_volume_and_buses_apply() {
        let audio = Audio::offline(48_000);
        let (stream, writer) = audio.stream(48_000, 1000);
        assert!(writer.push(&[[0.8, 0.8]; 500]));
        stream.set_paused(true);
        assert_eq!(render(&audio, 100)[0], 0.0);
        assert_eq!((stream.taken(), stream.queued()), (0, 500));
        stream.set_paused(false);
        stream.set_volume(0.5);
        audio.music().set_volume(0.5);
        let out = render(&audio, 10);
        assert!((out[0] - 0.2).abs() < 1e-6, "{}", out[0]);
    }

    #[test]
    fn a_decoder_waits_for_room_and_stops_when_the_player_lets_go() {
        let audio = Audio::offline(48_000);
        let (stream, writer) = audio.stream(48_000, 64);
        let thread = std::thread::spawn(move || writer.push(&[[0.1, 0.1]; 100_000]));
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!thread.is_finished());
        assert!(stream.queued() <= 64);
        render(&audio, 10);
        drop(stream);
        assert!(!thread.join().expect("the thread ends"));
        render(&audio, 10);
    }
}
