//! Frame clock and frames-per-second meter.

use std::time::{Duration, Instant};

/// Measures the time between frames.
#[derive(Debug)]
pub struct Clock {
    start: Instant,
    last: Instant,
    frame: u64,
}

impl Clock {
    /// Starts counting from now.
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            start: now,
            last: now,
            frame: 0,
        }
    }

    /// Advances one frame and returns the time elapsed since the previous one.
    pub fn tick(&mut self) -> Duration {
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.last);
        self.last = now;
        self.frame += 1;
        dt
    }

    /// Number of frames advanced so far. The first frame is 1.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Time elapsed since the clock was created.
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// Counts frames and bytes per second.
#[derive(Debug)]
pub struct FpsMeter {
    window_start: Instant,
    frames: u32,
    bytes: u64,
    fps: f32,
    bytes_per_frame: f32,
}

impl FpsMeter {
    /// An empty meter. Values appear once the first full second has passed.
    pub fn new() -> Self {
        Self {
            window_start: Instant::now(),
            frames: 0,
            bytes: 0,
            fps: 0.0,
            bytes_per_frame: 0.0,
        }
    }

    /// Records one frame sent with `bytes` bytes.
    pub fn record(&mut self, bytes: usize) {
        self.frames += 1;
        self.bytes += bytes as u64;
        let elapsed = self.window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            self.fps = self.frames as f32 / elapsed.as_secs_f32();
            self.bytes_per_frame = self.bytes as f32 / self.frames as f32;
            self.frames = 0;
            self.bytes = 0;
            self.window_start = Instant::now();
        }
    }

    /// fps of the last complete one-second window.
    pub fn fps(&self) -> f32 {
        self.fps
    }

    /// Average bytes per frame in the last complete window.
    pub fn bytes_per_frame(&self) -> f32 {
        self.bytes_per_frame
    }
}

impl Default for FpsMeter {
    fn default() -> Self {
        Self::new()
    }
}
