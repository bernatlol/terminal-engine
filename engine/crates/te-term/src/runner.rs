//! Main loop: input, application frame, diff, and waiting until the next frame.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use te_core::clock::{Clock, FpsMeter};

use crate::backend::{Backend, Event};
use crate::cell::CellGrid;
use crate::graphics::Graphics;
use crate::layer::{Picture, Renderer};

/// Data the application receives on each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameInfo {
    /// Frame number. The first frame is 1.
    pub frame: u64,
    /// Seconds since the previous frame.
    pub dt: f32,
    /// fps measured over the last complete one-second window.
    pub fps: f32,
    /// Bytes sent to the terminal in the previous frame.
    pub bytes: usize,
    /// Milliseconds spent comparing the previous frame with the one before.
    pub diff_ms: f32,
    /// Milliseconds spent handing the previous frame to the terminal.
    pub output_ms: f32,
    /// Grid columns.
    pub cols: u16,
    /// Grid rows.
    pub rows: u16,
    /// Real pictures on this terminal, for the applications that ask for them with
    /// [`App::wants_pictures`].
    pub graphics: Option<Graphics>,
}

/// What the application decides after an event or a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Keep going.
    Continue,
    /// Leave the loop.
    Quit,
}

/// Logic of a terminal application.
pub trait App {
    /// Receives each input event. Does nothing by default.
    fn event(&mut self, _event: &Event) -> Control {
        Control::Continue
    }

    /// Draws the frame into `grid`. The grid keeps what was in the previous frame.
    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control;

    /// `true` if the application may show real pictures: the terminal is then asked whether it can, and
    /// the answer is in [`FrameInfo::graphics`].
    fn wants_pictures(&self) -> bool {
        false
    }

    /// The picture that goes with the frame just drawn, if any. Give the same data again while it does
    /// not change: only a new one is sent.
    fn picture(&mut self) -> Option<Picture> {
        None
    }

    /// `true` once after the application wrote to the terminal by its own means, outside
    /// [`App::frame`]: what the screen shows is then unknown, and the next frame is sent whole.
    fn take_redraw(&mut self) -> bool {
        false
    }
}

/// Longest single sleep while waiting for the next frame, so that quitting never feels slow.
const SLICE: Duration = Duration::from_millis(10);

/// Loop options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOptions {
    /// Maximum frames per second. 0 = no limit.
    pub fps: u32,
    /// Maximum number of frames. `None` = no limit.
    pub max_frames: Option<u64>,
    /// Maximum time. `None` = no limit.
    pub max_duration: Option<Duration>,
}

/// Summary of a run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunStats {
    /// Frames drawn.
    pub frames: u64,
    /// Total time.
    pub elapsed: Duration,
    /// Frames divided by total time.
    pub avg_fps: f64,
    /// Average bytes per frame.
    pub avg_bytes: f64,
    /// Average time per frame spent in the app and the diff (excluding waits), in milliseconds.
    pub avg_cpu_ms: f64,
    /// Worst time spent in the app and the diff, in milliseconds.
    pub max_cpu_ms: f64,
    /// Average time per frame spent handing the frame to the terminal. It grows when the terminal
    /// cannot keep up, because the previous frame is still being written.
    pub avg_output_ms: f64,
    /// Longest time between the start of two frames, in milliseconds.
    pub max_interval_ms: f64,
    /// Ctrl+C ended the loop.
    pub interrupted: bool,
}

/// Runs `app` on `backend` until it asks to quit, Ctrl+C arrives, or a limit is reached.
pub fn run<B: Backend, A: App>(
    backend: &mut B,
    app: &mut A,
    opts: RunOptions,
) -> io::Result<RunStats> {
    let started = Instant::now();
    let (mut cols, mut rows) = backend.size();
    let mut grid = CellGrid::new(cols, rows);
    let mut renderer = Renderer::default();
    let mut clock = Clock::new();
    let mut meter = FpsMeter::new();
    let period = (opts.fps > 0).then(|| Duration::from_secs_f64(1.0 / f64::from(opts.fps)));
    let mut deadline = started;

    let mut frames = 0u64;
    let mut bytes_total = 0u64;
    let mut cpu_total = Duration::ZERO;
    let mut cpu_max = Duration::ZERO;
    let mut output_total = Duration::ZERO;
    let mut interval_max = Duration::ZERO;
    let mut interrupted = false;
    let mut last_bytes = 0usize;
    let (mut last_diff, mut last_output) = (Duration::ZERO, Duration::ZERO);

    loop {
        if opts.max_frames.is_some_and(|n| frames >= n)
            || opts.max_duration.is_some_and(|d| started.elapsed() >= d)
        {
            break;
        }

        // Pending input before drawing.
        let mut quit = false;
        while let Some(ev) = backend.poll_event(Duration::ZERO)? {
            interrupted |= is_ctrl_c(&ev);
            if handle(app, &ev) == Control::Quit {
                quit = true;
                break;
            }
        }
        if quit {
            break;
        }

        if backend.take_redraw_request() {
            renderer.reset();
        }

        // If the screen changed size, the grid and the terminal no longer match.
        let (c, r) = backend.size();
        if (c, r) != (cols, rows) {
            cols = c;
            rows = r;
            grid = CellGrid::new(cols, rows);
            renderer.reset();
        }

        let graphics = app.wants_pictures().then(|| backend.graphics()).flatten();

        let cpu_start = Instant::now();
        let dt = clock.tick();
        let info = FrameInfo {
            frame: clock.frame(),
            dt: dt.as_secs_f32(),
            fps: meter.fps(),
            bytes: last_bytes,
            diff_ms: last_diff.as_secs_f32() * 1000.0,
            output_ms: last_output.as_secs_f32() * 1000.0,
            cols,
            rows,
            graphics,
        };
        if info.frame > 1 {
            interval_max = interval_max.max(dt);
        }
        if app.frame(&mut grid, &info) == Control::Quit {
            break;
        }
        let app_done = cpu_start.elapsed();
        if app.take_redraw() {
            renderer.reset();
        }
        let encoded = renderer.encode(&grid, app.picture().as_ref());
        let cpu = cpu_start.elapsed();
        last_diff = cpu - app_done;
        let sent = match encoded {
            Some(bytes) => {
                let len = bytes.len();
                backend.present(bytes)?;
                len
            }
            None => 0,
        };
        last_output = cpu_start.elapsed() - cpu;
        output_total += last_output;

        cpu_total += cpu;
        cpu_max = cpu_max.max(cpu);
        last_bytes = sent;
        bytes_total += sent as u64;
        meter.record(sent);
        frames += 1;

        // Wait for the next frame, handling input in the meantime.
        if let Some(period) = period {
            deadline += period;
            let now = Instant::now();
            if deadline + period < now {
                // We were very late: we do not try to catch up with a burst of frames.
                deadline = now;
            }
            if wait_until(backend, app, deadline, &mut interrupted)? == Control::Quit {
                break;
            }
        }
    }

    let elapsed = started.elapsed();
    let n = frames.max(1) as f64;
    Ok(RunStats {
        frames,
        elapsed,
        avg_fps: frames as f64 / elapsed.as_secs_f64().max(1e-9),
        avg_bytes: bytes_total as f64 / n,
        avg_cpu_ms: cpu_total.as_secs_f64() * 1000.0 / n,
        max_cpu_ms: cpu_max.as_secs_f64() * 1000.0,
        avg_output_ms: output_total.as_secs_f64() * 1000.0 / n,
        max_interval_ms: interval_max.as_secs_f64() * 1000.0,
        interrupted,
    })
}

/// Handles one event. Ctrl+C always quits, even if the application ignores it.
fn handle<A: App>(app: &mut A, ev: &Event) -> Control {
    if is_ctrl_c(ev) {
        Control::Quit
    } else {
        app.event(ev)
    }
}

fn is_ctrl_c(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.is_ctrl_c())
}

/// Waits until `deadline`, handling the input that arrives in the meantime.
///
/// It sleeps instead of blocking on the input: on Windows, waiting on the console with a timeout is only
/// accurate to about 16 ms, which would make the frames uneven.
fn wait_until<B: Backend, A: App>(
    backend: &mut B,
    app: &mut A,
    deadline: Instant,
    interrupted: &mut bool,
) -> io::Result<Control> {
    loop {
        while let Some(ev) = backend.poll_event(Duration::ZERO)? {
            *interrupted |= is_ctrl_c(&ev);
            if handle(app, &ev) == Control::Quit {
                return Ok(Control::Quit);
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Control::Continue);
        }
        thread::sleep(left.min(SLICE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Key, KeyEvent};
    use crate::cell::Style;
    use crate::headless::HeadlessBackend;

    /// Test application: writes the frame number and keeps the last thing it drew.
    struct Counter {
        last: Option<CellGrid>,
    }

    impl App for Counter {
        fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
            grid.clear();
            let text = format!("frame {}", info.frame);
            grid.put_text(0, 0, &text, Style::default());
            self.last = Some(grid.clone());
            Control::Continue
        }
    }

    fn options(max_frames: u64) -> RunOptions {
        RunOptions {
            fps: 0,
            max_frames: Some(max_frames),
            max_duration: None,
        }
    }

    #[test]
    fn what_is_drawn_ends_up_on_the_virtual_screen() {
        let mut backend = HeadlessBackend::new(20, 5);
        let mut app = Counter { last: None };
        let stats = run(&mut backend, &mut app, options(3)).unwrap();
        assert_eq!(stats.frames, 3);
        assert_eq!(backend.screen(), app.last.as_ref().unwrap());
        assert_eq!(backend.frames(), 3);
    }

    #[test]
    fn ctrl_c_quits_without_drawing() {
        let mut backend = HeadlessBackend::new(10, 2);
        backend.push_event(Event::Key(KeyEvent {
            ctrl: true,
            ..KeyEvent::press(Key::Char('c'))
        }));
        let mut app = Counter { last: None };
        let stats = run(&mut backend, &mut app, options(100)).unwrap();
        assert_eq!(stats.frames, 0);
        assert!(stats.interrupted);
    }

    /// Writes over the screen by itself on its second frame and asks for a repaint.
    struct Intruder {
        shared: std::rc::Rc<std::cell::RefCell<HeadlessBackend>>,
        frames: u32,
        redraw: bool,
    }

    struct Shared(std::rc::Rc<std::cell::RefCell<HeadlessBackend>>);

    impl Backend for Shared {
        fn size(&self) -> (u16, u16) {
            self.0.borrow().size()
        }
        fn poll_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
            self.0.borrow_mut().poll_event(timeout)
        }
        fn present(&mut self, frame: Vec<u8>) -> io::Result<()> {
            self.0.borrow_mut().present(frame)
        }
    }

    impl App for Intruder {
        fn frame(&mut self, grid: &mut CellGrid, _info: &FrameInfo) -> Control {
            self.frames += 1;
            grid.clear();
            grid.put_text(0, 0, "mine", Style::default());
            if self.frames == 2 {
                let other = b"\x1b[1;1Hother".to_vec();
                self.shared.borrow_mut().present(other).unwrap();
                self.redraw = true;
            }
            Control::Continue
        }

        fn take_redraw(&mut self) -> bool {
            std::mem::take(&mut self.redraw)
        }
    }

    #[test]
    fn a_redraw_request_repaints_what_the_application_overwrote() {
        let backend = std::rc::Rc::new(std::cell::RefCell::new(HeadlessBackend::new(10, 2)));
        let mut app = Intruder {
            shared: backend.clone(),
            frames: 0,
            redraw: false,
        };
        run(&mut Shared(backend.clone()), &mut app, options(2)).unwrap();
        let shown = backend.borrow().screen().clone();
        let text: String = (0..5)
            .filter_map(|x| shown.get(x, 0))
            .map(|c| c.ch)
            .collect();
        assert_eq!(text, "mine ");
    }

    #[test]
    fn resize_rebuilds_the_grid() {
        let mut backend = HeadlessBackend::new(10, 2);
        backend.resize(30, 8);
        let mut app = Counter { last: None };
        run(&mut backend, &mut app, options(2)).unwrap();
        let last = app.last.as_ref().unwrap();
        assert_eq!((last.cols(), last.rows()), (30, 8));
        assert_eq!(backend.screen(), last);
    }
}
