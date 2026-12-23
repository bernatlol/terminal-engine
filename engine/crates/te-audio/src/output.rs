//! The threads behind [`crate::Audio::open`]: one opens the sound card and holds it, and one keeps
//! time when the card does not, so that sounds still start and end on a machine that has none.
//!
//! Opening a device is done away from the program because it can take long, and on a broken system
//! can hang for ever.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use te_core::panic::contain;

use crate::audio::{Shared, Status};

/// Samples per second while no device says otherwise.
const SILENT_RATE: u32 = 44_100;
/// How long the card may stay without asking for samples before time is kept without it.
const STALLED: Duration = Duration::from_millis(250);
/// The same while the device is still opening: the start of a sound should not be lost to it.
const OPENING: Duration = Duration::from_secs(3);
/// How far ahead of the clock a device may get. Real ones hold a fraction of a second.
const LEAD: Duration = Duration::from_secs(1);
/// How much faster than the clock samples are given out once a device is that far ahead. The clock
/// of a sound card is never quite the computer's, and holding a good one back would be heard.
const FASTEST: f64 = 1.02;
/// Time between attempts to get back a device that was lost.
const RETRY: Duration = Duration::from_secs(2);

/// What an open device uses to get samples.
#[derive(Clone)]
pub(crate) struct Feed {
    shared: Arc<Shared>,
    lost: Arc<AtomicBool>,
    /// Until when, in microseconds since the audio started, what has been given out lasts.
    due: Arc<AtomicU64>,
}

// Without a device backend nothing but the tests asks for samples.
#[cfg_attr(not(feature = "device"), allow(dead_code))]
impl Feed {
    /// Fills `out` with the next stereo samples.
    pub(crate) fn render(&self, out: &mut [f32], rate: u32) {
        self.hold_back(out.len() / 2, rate);
        self.shared.fed.store(self.shared.now(), Ordering::Relaxed);
        self.shared.mixer().render(out, rate);
    }

    /// Waits while the device is asking for more than it can be playing. Some never wait by
    /// themselves (the "null" device of ALSA): sounds would end at once, and a processor would do
    /// nothing but mix them.
    fn hold_back(&self, frames: usize, rate: u32) {
        let now = self.shared.elapsed().as_micros() as u64;
        let lasts = (frames as f64 * 1e6 / (f64::from(rate.max(1)) * FASTEST)) as u64;
        let due = self.due.load(Ordering::Relaxed).max(now) + lasts;
        self.due.store(due, Ordering::Relaxed);
        if let Some(early) = Duration::from_micros(due - now).checked_sub(LEAD) {
            thread::sleep(early);
        }
    }

    /// The device is gone: close it and try again later.
    pub(crate) fn lost(&self) {
        self.lost.store(true, Ordering::SeqCst);
    }
}

/// A way of playing. The tests give their own, to play the part of broken hardware.
pub(crate) trait Output: Send + 'static {
    /// Opens the device and starts asking `feed` for samples. It plays until the value returned is
    /// dropped; the text is the name of the device, for the log.
    fn open(&mut self, feed: Feed) -> Result<(Box<dyn std::any::Any>, String), String>;
}

/// The threads of one [`crate::Audio`].
pub(crate) struct Driver {
    shared: Arc<Shared>,
    clock: Option<JoinHandle<()>>,
    /// Told when the device has been closed. In a mutex only so that `Audio` can be shared.
    closed: Option<Mutex<mpsc::Receiver<()>>>,
}

impl Driver {
    /// Starts keeping time and, if there is an `output`, opening it.
    pub(crate) fn start(shared: Arc<Shared>, output: Option<Box<dyn Output>>) -> Self {
        let clock = {
            let shared = shared.clone();
            thread::Builder::new()
                .name("te-audio-clock".into())
                .spawn(move || keep_time(&shared))
                .inspect_err(|e| tracing::warn!("no audio clock: {e}"))
                .ok()
        };
        let closed = output.and_then(|output| {
            let held = shared.clone();
            let (done, closed) = mpsc::channel();
            let spawned = thread::Builder::new()
                .name("te-audio-device".into())
                .spawn(move || {
                    play(&held, output);
                    let _ = done.send(());
                });
            match spawned {
                Ok(_) => Some(Mutex::new(closed)),
                Err(e) => {
                    shared.set_status(Status::Silent(e.to_string()));
                    None
                }
            }
        });
        Self {
            shared,
            clock,
            closed,
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(clock) = self.clock.take() {
            let _ = clock.join();
        }
        // Wait for the device to close, but not for ever: a thread stuck in the audio system is left
        // behind and ends with the program.
        if let Some(closed) = self.closed.take() {
            let closed = closed.into_inner().unwrap_or_else(PoisonError::into_inner);
            let _ = closed.recv_timeout(Duration::from_millis(500));
        }
    }
}

fn play(shared: &Arc<Shared>, mut output: Box<dyn Output>) {
    let stop = || shared.stop.load(Ordering::SeqCst);
    let mut had_one = false;
    while !stop() {
        let feed = Feed {
            shared: shared.clone(),
            lost: Arc::new(AtomicBool::new(false)),
            due: Arc::new(never()),
        };
        let lost = feed.lost.clone();
        match contain(|| output.open(feed)) {
            Some(Ok((stream, name))) => {
                tracing::info!("audio device: {name}");
                had_one = true;
                shared.set_status(Status::Playing(name));
                while !stop() && !lost.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(20));
                }
                let _ = contain(|| drop(stream));
                if !stop() {
                    shared.set_status(Status::Silent("the audio device was lost".into()));
                }
            }
            Some(Err(why)) => {
                if !had_one {
                    tracing::warn!("no audio device, the program runs without sound: {why}");
                }
                shared.set_status(Status::Silent(why));
            }
            None => shared.set_status(Status::Silent("the audio library failed".into())),
        }
        // A machine that never had a device is not asked again.
        if !had_one {
            return;
        }
        let since = Instant::now();
        while !stop() && since.elapsed() < RETRY {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Moves the mixer on, throwing the samples away, whenever nothing else does.
fn keep_time(shared: &Shared) {
    let mut out = vec![0.0; SILENT_RATE as usize / 100 * 2];
    let mut at = shared.now();
    while !shared.stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(10));
        let now = shared.now();
        let limit = match shared.status() {
            Status::Starting => OPENING,
            Status::Playing(_) => STALLED,
            Status::Silent(_) | Status::Offline => Duration::ZERO,
        };
        let fed = shared.fed.load(Ordering::Relaxed);
        if now.saturating_sub(fed) < limit.as_millis() as u64 {
            at = now;
            continue;
        }
        // Never catch up more than a second, after the computer slept for instance.
        at = at.max(now.saturating_sub(1000));
        while now.saturating_sub(at) >= 10 {
            shared.mixer().render(&mut out, SILENT_RATE);
            at += 10;
        }
    }
}

/// Milliseconds since `start`.
pub(crate) fn millis_since(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

/// Nothing has been asked for yet.
pub(crate) fn never() -> AtomicU64 {
    AtomicU64::new(0)
}

#[cfg(feature = "device")]
pub(crate) use device::SoundCard;

#[cfg(feature = "device")]
mod device {
    use std::any::Any;

    use rodio::cpal::ErrorKind;
    use rodio::stream::DeviceSinkBuilder;
    use rodio::{ChannelCount, SampleRate, Source};

    use super::{Feed, Output};

    /// Frames mixed at a time.
    const BLOCK: usize = 256;

    /// The default output device of the system.
    pub(crate) struct SoundCard;

    impl Output for SoundCard {
        fn open(&mut self, feed: Feed) -> Result<(Box<dyn Any>, String), String> {
            // ALSA writes its complaints to the error output, which is the screen. Those of this
            // thread are collected instead, for the log.
            #[cfg(target_os = "linux")]
            let complaints = alsa::Output::local_error_handler().ok();
            let opened = open(feed);
            #[cfg(target_os = "linux")]
            if let Some(complaints) = complaints {
                complaints.borrow().buffer_string(|bytes| {
                    if !bytes.is_empty() {
                        tracing::info!("ALSA: {}", String::from_utf8_lossy(bytes).trim_end());
                    }
                });
            }
            opened
        }
    }

    fn open(feed: Feed) -> Result<(Box<dyn Any>, String), String> {
        let lost = feed.clone();
        let mut sink = DeviceSinkBuilder::from_default_device()
            .map_err(|e| e.to_string())?
            .with_error_callback(move |e: rodio::cpal::Error| {
                tracing::warn!("audio device: {e}");
                if matches!(
                    e.kind(),
                    ErrorKind::DeviceNotAvailable
                        | ErrorKind::StreamInvalidated
                        | ErrorKind::HostUnavailable
                ) {
                    lost.lost();
                }
            })
            .open_sink_or_fallback()
            .map_err(|e| format!("{e}"))?;
        // Otherwise closing it prints a line.
        sink.log_on_drop(false);
        let rate = sink.config().sample_rate();
        let name = format!("{rate} Hz, {} channels", sink.config().channel_count());
        sink.mixer().add(Mixed {
            feed,
            rate,
            block: vec![0.0; BLOCK * 2],
            next: BLOCK * 2,
        });
        Ok((Box::new(sink), name))
    }

    /// Our mixer as an endless source of the device's.
    struct Mixed {
        feed: Feed,
        rate: SampleRate,
        block: Vec<f32>,
        next: usize,
    }

    impl Iterator for Mixed {
        type Item = f32;

        fn next(&mut self) -> Option<f32> {
            if self.next >= self.block.len() {
                self.feed.render(&mut self.block, self.rate.get());
                self.next = 0;
            }
            let sample = self.block[self.next];
            self.next += 1;
            Some(sample)
        }
    }

    impl Source for Mixed {
        fn current_span_len(&self) -> Option<usize> {
            None
        }

        fn channels(&self) -> ChannelCount {
            ChannelCount::new(2).unwrap_or(ChannelCount::MIN)
        }

        fn sample_rate(&self) -> SampleRate {
            self.rate
        }

        fn total_duration(&self) -> Option<std::time::Duration> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::{Audio, Wave};

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn beeps_end(audio: &Audio) {
        let voice = audio.beep(440.0, 0.05, Wave::Square, 0.5);
        wait_until("the beep never ended", || !voice.is_playing());
    }

    struct Broken;

    impl Output for Broken {
        fn open(&mut self, _feed: Feed) -> Result<(Box<dyn std::any::Any>, String), String> {
            Err("no such device".into())
        }
    }

    #[test]
    fn a_device_that_fails_leaves_the_program_running_in_silence() {
        let audio = Audio::with_output(Box::new(Broken));
        wait_until("no status", || {
            audio.status() == Status::Silent("no such device".into())
        });
        beeps_end(&audio);
    }

    struct Panics;

    impl Output for Panics {
        fn open(&mut self, _feed: Feed) -> Result<(Box<dyn std::any::Any>, String), String> {
            panic!("expected by the test: a driver that panics")
        }
    }

    #[test]
    fn a_driver_that_panics_leaves_the_program_running() {
        let audio = Audio::with_output(Box::new(Panics));
        wait_until("no status", || matches!(audio.status(), Status::Silent(_)));
        beeps_end(&audio);
    }

    /// Never comes back from opening, like a hung sound server.
    struct Hangs;

    impl Output for Hangs {
        fn open(&mut self, _feed: Feed) -> Result<(Box<dyn std::any::Any>, String), String> {
            loop {
                thread::park();
            }
        }
    }

    #[test]
    fn a_device_that_never_opens_blocks_nothing() {
        let started = Instant::now();
        let audio = Audio::with_output(Box::new(Hangs));
        let voice = audio.beep(440.0, 0.05, Wave::Square, 0.5);
        assert!(started.elapsed() < Duration::from_millis(200));
        assert_eq!(audio.status(), Status::Starting);
        // After a while time goes on without it.
        wait_until("the beep never ended", || !voice.is_playing());
        let closing = Instant::now();
        drop(audio);
        assert!(closing.elapsed() < Duration::from_secs(2), "{closing:?}");
    }

    /// Asks for samples like a sound card, until it is dropped.
    struct Card {
        opened: Arc<AtomicUsize>,
        /// Samples heard with some sound in them.
        heard: Arc<AtomicUsize>,
        /// The first device is lost after this long.
        lose_after: Option<Duration>,
        /// It opens but never asks for anything.
        stalled: bool,
    }

    struct Running(Arc<AtomicBool>, Option<JoinHandle<()>>);

    impl Drop for Running {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            if let Some(thread) = self.1.take() {
                let _ = thread.join();
            }
        }
    }

    impl Output for Card {
        fn open(&mut self, feed: Feed) -> Result<(Box<dyn std::any::Any>, String), String> {
            let first = self.opened.fetch_add(1, Ordering::SeqCst) == 0;
            let lose_after = self.lose_after.filter(|_| first);
            let (heard, stalled) = (self.heard.clone(), self.stalled);
            let end = Arc::new(AtomicBool::new(false));
            let ended = end.clone();
            let thread = thread::spawn(move || {
                let started = Instant::now();
                let mut block = [0.0; 882];
                while !ended.load(Ordering::SeqCst) {
                    if lose_after.is_some_and(|t| started.elapsed() > t) {
                        feed.lost();
                    }
                    if !stalled {
                        feed.render(&mut block, 44_100);
                        let loud = block.iter().filter(|s| **s != 0.0).count();
                        heard.fetch_add(loud, Ordering::SeqCst);
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            });
            let running = Running(end, Some(thread));
            Ok((Box::new(running), "test card".into()))
        }
    }

    #[test]
    fn a_working_device_gets_the_samples() {
        let (opened, heard) = (Arc::default(), Arc::<AtomicUsize>::default());
        let audio = Audio::with_output(Box::new(Card {
            opened,
            heard: heard.clone(),
            lose_after: None,
            stalled: false,
        }));
        wait_until("never opened", || {
            audio.status() == Status::Playing("test card".into())
        });
        beeps_end(&audio);
        assert!(heard.load(Ordering::SeqCst) > 1000);
    }

    #[test]
    fn a_device_that_stops_asking_does_not_hold_the_program() {
        let audio = Audio::with_output(Box::new(Card {
            opened: Arc::default(),
            heard: Arc::default(),
            lose_after: None,
            stalled: true,
        }));
        beeps_end(&audio);
    }

    /// Asks again as soon as it has been answered, like the "null" device of ALSA.
    struct Greedy(Arc<AtomicUsize>);

    impl Output for Greedy {
        fn open(&mut self, feed: Feed) -> Result<(Box<dyn std::any::Any>, String), String> {
            let taken = self.0.clone();
            let end = Arc::new(AtomicBool::new(false));
            let ended = end.clone();
            let thread = thread::spawn(move || {
                let mut block = [0.0; 882];
                while !ended.load(Ordering::SeqCst) {
                    feed.render(&mut block, 44_100);
                    taken.fetch_add(block.len() / 2, Ordering::SeqCst);
                }
            });
            let running = Running(end, Some(thread));
            Ok((Box::new(running), "greedy card".into()))
        }
    }

    #[test]
    fn a_device_that_never_waits_is_held_to_the_clock() {
        let taken = Arc::<AtomicUsize>::default();
        let started = Instant::now();
        let audio = Audio::with_output(Box::new(Greedy(taken.clone())));
        wait_until("never opened", || {
            matches!(audio.status(), Status::Playing(_))
        });
        let voice = audio.beep(440.0, 10.0, Wave::Square, 0.5);
        thread::sleep(Duration::from_millis(500));
        assert!(voice.is_playing(), "ten seconds went by in half of one");
        // What a real device may hold, and then the pace of the clock.
        let most = (started.elapsed() + LEAD).as_secs_f64() * 1.1 * 44_100.0;
        let taken = taken.load(Ordering::SeqCst) as f64;
        assert!(taken < most, "{taken} frames, {most} at most");
        // It still moves on, at that pace.
        assert!(taken > 0.5 * 44_100.0, "{taken} frames");
        let closing = Instant::now();
        drop(audio);
        assert!(closing.elapsed() < Duration::from_secs(2), "{closing:?}");
    }

    #[test]
    fn a_lost_device_is_opened_again() {
        let opened = Arc::<AtomicUsize>::default();
        let audio = Audio::with_output(Box::new(Card {
            opened: opened.clone(),
            heard: Arc::default(),
            lose_after: Some(Duration::from_millis(50)),
            stalled: false,
        }));
        wait_until("never lost", || matches!(audio.status(), Status::Silent(_)));
        beeps_end(&audio);
        wait_until("never opened again", || {
            opened.load(Ordering::SeqCst) == 2 && matches!(audio.status(), Status::Playing(_))
        });
    }
}
