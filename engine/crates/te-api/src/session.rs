//! The loop of a window, behind `te.run` and `app.run`, on the terminal or headless.
//!
//! One frame:
//! 1. Events (between frames): keys go to the polled state and, as [`crate::input::InputEvent`]s, to
//!    the nodes. F2 and F3 are the engine's.
//! 2. The screen is fitted to the terminal; `on_resize` if its size changed.
//! 3. Zero or more logic steps of `1 / fixed_hz` seconds (at most 0.25 s of them per frame). Each:
//!    UI events, node `input(ev)`, then unless the app is paused: timers, tweens and tasks, node
//!    `fixed_update`, physics, node `update`, the engine's node behaviour; then the `update(dt)` of
//!    `te.run`, the queued nodes leave the tree, and "pressed" and "released" start over.
//! 4. Drawing: UI layout, the 3D world, node `draw`, the `draw()` of `te.run`; the pixels become
//!    cells, the text goes over them, then the UI and the engine's overlays.
//! 5. Changed files are reloaded, between frames only.
//!
//! An error in a script stops the game and shows it over the last picture until F5 restarts or Esc
//! quits, or, with a host that can reload, until the file is saved. Headless, it ends the run at
//! once.

use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use te_term::{
    App, Backend, CellGrid, Control, Event, FrameInfo, Graphics, Key, KeyKind, MouseEvent,
    MouseKind, Picture, RunOptions,
};

use crate::app::{self, AppId};
use crate::config::{HEADLESS_SIZE, RunArgs, RunConfig};
use crate::engine::{Shared, TerminalFactory};
use crate::error::{ApiError, Error, Result};
use crate::host::{Arg, Change, ErrorClass, Interrupt, Obj, ScriptError, ScriptHost, Virtual};
use crate::node::NodeHandle;
use crate::watchdog::Watchdog;
use crate::{
    assets, audio, console, debug, error_overlay, headless, input, mesh, node, physics, render3d,
    screen, time, ui, video,
};

/// Longest stretch of time that logic catches up with in a frame, at the usual rates (see
/// [`catch_up_limit`]).
const MAX_CATCH_UP: f64 = 0.25;
/// How often [`poll_ctrl_c`] reads the terminal.
const POLL_EVERY: Duration = Duration::from_millis(50);
/// Most events read by [`poll_ctrl_c`] that wait for the next frame.
const MOST_WAITING: usize = 4096;

/// The functions given to `te.run`.
#[derive(Debug, Clone, Default)]
pub struct Callbacks {
    /// `update(dt)`, once per logic step.
    pub update: Option<Obj>,
    /// `draw()`, once per frame.
    pub draw: Option<Obj>,
}

/// What a reload gives the engine to take over.
#[derive(Debug, Default)]
pub struct Reloaded {
    /// The `update` and `draw` of the running window, if the program gave them again.
    pub callbacks: Option<Callbacks>,
    /// The settings of the window, if the program changed them.
    pub args: Option<RunArgs>,
    /// There is nothing to go on with: the program has to start again, as with F5.
    pub restart: bool,
}

/// What a test or a tool does after a frame.
#[derive(Debug, Default)]
pub struct HookActions {
    /// Files that changed, given to the reload as if the watcher had seen them.
    pub changed: Vec<PathBuf>,
    /// Events for the next frame.
    pub events: Vec<Event>,
    /// Closes the window.
    pub quit: bool,
}

/// Gets control after each frame: a loop runs inside a native call, so this is how a test sees it.
pub trait RunHooks {
    /// `frame` is the number of the frame just composed into `grid`, from 0.
    fn after_frame(&mut self, frame: u64, grid: &CellGrid) -> HookActions;
}

/// The terminal, shared by the loop and whatever else has to reach it while a callback runs.
#[derive(Clone)]
pub struct SharedBackend(Rc<RefCell<Box<dyn Backend>>>);

impl Backend for SharedBackend {
    fn size(&self) -> (u16, u16) {
        self.0.borrow().size()
    }
    fn graphics(&mut self) -> Option<Graphics> {
        self.0.borrow_mut().graphics()
    }
    fn poll_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        self.0.borrow_mut().poll_event(timeout)
    }
    fn reports_key_release(&self) -> bool {
        self.0.borrow().reports_key_release()
    }
    fn take_redraw_request(&mut self) -> bool {
        self.0.borrow_mut().take_redraw_request()
    }
    fn present(&mut self, frame: Vec<u8>) -> io::Result<()> {
        self.0.borrow_mut().present(frame)
    }
}

/// The window of a run.
pub(crate) struct State {
    open_terminal: Option<TerminalFactory>,
    /// The open terminal. It stays open across a restart.
    backend: Option<SharedBackend>,
    caps: te_term::Caps,
    hooks: Option<Box<dyn RunHooks>>,
    /// The next frame must be sent whole.
    redraw: bool,
    /// A title was set on the terminal, to be taken back.
    titled: bool,
    /// The running window is a headless one.
    pub headless: bool,
    /// Events that [`poll_ctrl_c`] read and that the loop has not seen yet.
    waiting: Vec<Event>,
    polled: Option<Instant>,
    /// Whether Ctrl+C arrived as a signal, which is asked once per frame.
    signal: Option<Signal>,
    pub watchdog: Watchdog,
}

/// See [`on_ctrl_c_signal`].
type Signal = Rc<dyn Fn() -> bool>;

impl State {
    pub(crate) fn new(open_terminal: TerminalFactory, hooks: Option<Box<dyn RunHooks>>) -> Self {
        State {
            open_terminal: Some(open_terminal),
            backend: None,
            caps: screen::headless_caps(),
            hooks,
            redraw: false,
            titled: false,
            headless: false,
            waiting: Vec::new(),
            polled: None,
            signal: None,
            watchdog: Watchdog::default(),
        }
    }

    /// Whether the engine owns a terminal now.
    pub(crate) fn window_open(&self) -> bool {
        self.backend.is_some()
    }
}

/// Whether the engine owns a terminal now: then nothing may write to it, and `input()` cannot read.
pub fn window_open(shared: &Shared) -> bool {
    shared.with(|e| e.session.window_open())
}

/// Tells the engine how to know that Ctrl+C arrived as a signal (sent from outside: typed in the
/// terminal of a game it is a key). `taken` says whether it did since it was last asked. A window
/// asks once per frame, so that one with no script code to interrupt closes too.
pub fn on_ctrl_c_signal(shared: &Shared, taken: impl Fn() -> bool + 'static) {
    let taken: Signal = Rc::new(taken);
    let old = shared.with(|e| {
        e.permissions.watch_interrupts(taken.clone());
        e.session.signal.replace(taken)
    });
    drop(old);
}

/// For the interrupt hook of a binding, while script code runs for long: whether Ctrl+C was typed.
///
/// With the terminal in raw mode Ctrl+C is not a signal, and the loop is not reading while a callback
/// runs. This reads what has arrived, without waiting and at most every 50 ms; other events are given
/// to the game at the next frame. Without an open terminal it is always false.
pub fn poll_ctrl_c(shared: &Shared) -> bool {
    let backend = shared.with(|e| {
        let session = &mut e.session;
        if session.polled.is_some_and(|at| at.elapsed() < POLL_EVERY) {
            return None;
        }
        let backend = session.backend.clone()?;
        session.polled = Some(Instant::now());
        Some(backend)
    });
    let Some(mut backend) = backend else {
        return false;
    };
    while let Ok(Some(event)) = backend.poll_event(Duration::ZERO) {
        if matches!(&event, Event::Key(k) if k.is_ctrl_c()) {
            return true;
        }
        let full = shared.with(|e| {
            e.session.waiting.push(event);
            e.session.waiting.len() >= MOST_WAITING
        });
        if full {
            break;
        }
    }
    false
}

/// The open terminal, for what writes to it outside the loop while a callback runs (the clipboard;
/// the permission question, when it exists, which then calls [`request_redraw`]).
pub(crate) fn backend(shared: &Shared) -> Option<SharedBackend> {
    shared.with(|e| e.session.backend.clone())
}

/// Asks for the whole next frame to be sent, after writing to the terminal outside the loop: the
/// permission question asked over the window needs it, when it exists.
#[allow(dead_code)]
pub(crate) fn request_redraw(shared: &Shared) {
    shared.with(|e| e.session.redraw = true);
}

/// Gives back the terminal, if it is open. A normal return of `te.run` does it; a restart keeps it, and
/// whoever runs the script calls this at the very end.
pub fn close(shared: &Shared) {
    let (backend, titled) = shared.with(|e| {
        (
            e.session.backend.take(),
            std::mem::take(&mut e.session.titled),
        )
    });
    if let Some(mut backend) = backend {
        if titled {
            let _ = backend.present(b"\x1b[23;2t".to_vec());
        }
        drop(backend);
    }
}

/// What of a title can be sent to a terminal.
fn printable_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

/// Opens the terminal (if it is not open) and sets its title.
fn open(shared: &Shared, config: &RunConfig) -> Result<SharedBackend> {
    if let Some(backend) = shared.with(|e| e.session.backend.clone()) {
        return Ok(backend);
    }
    let mut factory = shared.with(|e| e.session.open_terminal.take());
    let opened = factory.as_mut().map(|factory| factory());
    shared.with(|e| e.session.open_terminal = factory);
    let (backend, caps) = opened
        .unwrap_or_else(|| Err(io::Error::other("there is no terminal")))
        .map_err(|e| ApiError::os(format!("te.run: cannot use the terminal: {e}")))?;
    let mut backend = SharedBackend(Rc::new(RefCell::new(backend)));
    let title = printable_title(&config.title);
    if !title.is_empty() {
        // Saved on the terminal's own stack, and set.
        let sequence = format!("\x1b[22;2t\x1b]2;{title}\x07");
        backend
            .present(sequence.into_bytes())
            .map_err(|e| ApiError::os(format!("te.run: cannot use the terminal: {e}")))?;
        shared.with(|e| e.session.titled = true);
    }
    shared.with(|e| {
        e.session.backend = Some(backend.clone());
        e.session.caps = caps;
    });
    Ok(backend)
}

/// The longest stretch of time that the logic of one frame catches up with: a stall must not turn
/// into a long run of steps, but a program that asked for few frames a second still runs at its
/// speed.
fn catch_up_limit(fps: u32) -> f64 {
    match fps {
        0 => MAX_CATCH_UP,
        fps => MAX_CATCH_UP.max(2.0 / f64::from(fps)),
    }
}

/// How much time a frame brings.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Timing {
    /// Real seconds since the frame before, turned into steps.
    Real { dt: f64, fps: f64 },
    /// Exactly this many steps.
    Steps { steps: u32, dt: f64, fps: f64 },
}

/// A window being run.
pub(crate) struct Session<'a> {
    shared: Shared,
    host: &'a mut dyn ScriptHost,
    callbacks: Callbacks,
    pub config: RunConfig,
    /// Seconds of one step.
    step: f64,
    /// Time not yet turned into steps.
    pending: f64,
    /// The error on screen, with the picture it was drawn over.
    errored: Option<Box<ScriptError>>,
    /// The lines of the script around that error.
    source: Option<error_overlay::Source>,
    frozen: CellGrid,
    scroll: usize,
    /// What `te.run` raises when the window has closed.
    outcome: Option<Box<ScriptError>>,
    /// Ctrl+C closed the window.
    interrupted: bool,
    steps_last: u32,
    /// The mouse buttons that went down on the screen and have not come up, one bit each.
    held: u8,
    /// The files of the program are watched, to reload them.
    watching: bool,
    /// A frame has been played: the program is under way.
    played: bool,
    /// Frames since the files to watch were last asked for.
    unwatched: u32,
}

/// Whether an error came out of the `ready` of a node.
fn in_ready(error: &ScriptError) -> bool {
    error.frames.iter().any(|frame| frame.function == "ready")
}

/// Frames between two looks for files of the program that are not watched yet.
const WATCH_EVERY: u32 = 30;

impl<'a> Session<'a> {
    fn new(
        shared: Shared,
        host: &'a mut dyn ScriptHost,
        callbacks: Callbacks,
        config: RunConfig,
    ) -> Self {
        let step = 1.0 / f64::from(config.fixed_hz.max(1));
        Session {
            shared,
            host,
            callbacks,
            config,
            step,
            pending: 0.0,
            errored: None,
            source: None,
            frozen: CellGrid::new(0, 0),
            scroll: 0,
            outcome: None,
            interrupted: false,
            steps_last: 0,
            held: 0,
            watching: false,
            played: false,
            unwatched: 0,
        }
    }

    /// Asks to be told of changes to the modules of the program and to the models it loaded.
    fn watch_sources(&mut self) {
        let root = self.shared.with(|e| e.permissions.root.clone());
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        let mut files = self.host.sources();
        files.extend(mesh::files(&self.shared));
        for file in files {
            let file = std::fs::canonicalize(&file).unwrap_or(file);
            // Only what is in the project can be watched.
            let name = file.strip_prefix(&root).ok().and_then(|name| name.to_str());
            if let Some(name) = name
                && let Err(error) = assets::watch_file(&self.shared, &name.replace('\\', "/"))
            {
                tracing::warn!("cannot watch {name}: {error}");
            }
        }
    }

    pub(crate) fn shared(&self) -> Shared {
        self.shared.clone()
    }

    /// Whether the run has to end.
    pub(crate) fn over(&self) -> bool {
        self.outcome.is_some() || self.interrupted || app::quitting(&self.shared)
    }

    fn quit(&mut self) {
        app::quit(&self.shared);
    }

    /// What a script error does: the screen of a real run shows it; anything else ends the run.
    fn fail(&mut self, error: ScriptError) {
        let shown = matches!(
            error.class,
            ErrorClass::Error | ErrorClass::Interrupted(Interrupt::Blocked)
        );
        if shown && !self.config.headless {
            tracing::error!("{}", error.traceback);
            // The releases that come while the error is shown are not seen.
            self.shared.with(|e| {
                input::forget(&mut e.input.input);
                e.input.events.clear();
            });
            self.source = error_overlay::Source::of(&self.shared, &error);
            self.errored = Some(Box::new(error));
            self.scroll = 0;
            self.held = 0;
        } else {
            self.outcome = Some(Box::new(error));
            self.quit();
        }
    }

    /// Takes in what [`poll_ctrl_c`] read, which came before anything read since.
    fn catch_up(&mut self) {
        let waiting = self.shared.with(|e| std::mem::take(&mut e.session.waiting));
        for event in &waiting {
            self.event(event);
        }
    }

    /// Takes in one event of the terminal.
    pub(crate) fn event(&mut self, event: &Event) {
        let dev = self.shared.with(|e| e.options.dev_keys);
        if let Event::Key(k) = event
            && dev
            && matches!(k.key, Key::F(2) | Key::F(3))
        {
            if k.kind == KeyKind::Press {
                if k.key == Key::F(2) {
                    console::toggle(&self.shared);
                } else {
                    debug::toggle(&self.shared);
                }
            }
            return;
        }
        // F5 restarts from the error screen and from the console.
        if let Event::Key(k) = event
            && dev
            && k.key == Key::F(5)
            && k.kind == KeyKind::Press
            && (self.errored.is_some() || console::visible(&self.shared))
        {
            self.outcome = Some(Box::new(ScriptError::interrupted(Interrupt::Restart)));
            self.quit();
            return;
        }
        if console::visible(&self.shared) && console::handle(&self.shared, event) {
            return;
        }
        if let Some(error) = &self.errored {
            let Event::Key(k) = event else {
                return;
            };
            if k.kind == KeyKind::Release {
                return;
            }
            match k.key {
                Key::Esc => {
                    self.outcome = Some(error.clone());
                    self.quit();
                }
                Key::PageUp => self.scroll = self.scroll.saturating_sub(5),
                Key::PageDown => self.scroll = self.scroll.saturating_add(5),
                _ => {}
            }
            return;
        }
        // From the terminal's cells to those of the screen.
        let event = match *event {
            Event::Mouse(mouse) => match self.on_screen(mouse) {
                Some(mouse) => Event::Mouse(mouse),
                None => return,
            },
            Event::Resize { cols, rows } => {
                let (cols, rows) = self.config.size.unwrap_or((cols, rows));
                Event::Resize { cols, rows }
            }
            ref other => other.clone(),
        };
        // What the interface takes, the game does not see.
        if !ui::handle(&self.shared, &event) {
            input::handle(&self.shared, &event, Instant::now());
        }
    }

    /// A mouse event in the cells of the screen, or `None` for one in the margin around a screen of
    /// a fixed size, which the program does not see. What began on the screen is followed outside it,
    /// held to the edge, so that a button dragged out and released is not left down.
    fn on_screen(&mut self, mut mouse: MouseEvent) -> Option<MouseEvent> {
        let (left, top, cols, rows) = self.shared.with(|e| {
            let (left, top) = e.screen.offset();
            let screen = &e.screen.screen;
            (left, top, screen.cols(), screen.rows())
        });
        let col = mouse.col.checked_sub(left).filter(|&col| col < cols);
        let row = mouse.row.checked_sub(top).filter(|&row| row < rows);
        let inside = col.is_some() && row.is_some();
        match mouse.kind {
            MouseKind::Down(button) if inside => self.held |= 1 << button as u8,
            MouseKind::Up(button) => {
                let bit = 1 << button as u8;
                if self.held & bit == 0 {
                    return None;
                }
                self.held &= !bit;
            }
            MouseKind::Moved if self.held != 0 => {}
            _ if !inside => return None,
            _ => {}
        }
        mouse.col = mouse.col.saturating_sub(left).min(cols.saturating_sub(1));
        mouse.row = mouse.row.saturating_sub(top).min(rows.saturating_sub(1));
        Some(mouse)
    }

    /// One logic step.
    fn logic(&mut self) -> std::result::Result<(), ScriptError> {
        let (shared, host, dt) = (&self.shared, &mut *self.host, self.step);
        shared.with(|e| e.time.dt = dt);
        node::flush(shared, host)?;
        ui::step(shared, host)?;
        let events = input::take_events(shared);
        node::input(shared, host, &events)?;
        let paused = shared.with(|e| e.app.paused());
        if !paused && !app::quitting(shared) {
            time::step(shared, host, dt)?;
            node::run(shared, host, Virtual::FixedUpdate, dt)?;
            if !app::quitting(shared) {
                physics::step(shared, dt);
                node::deliver(shared, host)?;
                node::run(shared, host, Virtual::Update, dt)?;
                node::step(shared, host, dt)?;
            }
        }
        if let Some(update) = &self.callbacks.update
            && !app::quitting(shared)
        {
            host.call(update, &[Arg::Float(dt)])?;
        }
        node::free_queued(shared, host)?;
        input::advance(shared);
        node::collect(shared);
        Ok(())
    }

    /// The drawing callbacks, in order.
    fn draw(&mut self, frame_dt: f64) -> std::result::Result<(), ScriptError> {
        let (shared, host) = (&self.shared, &mut *self.host);
        shared.with(|e| e.time.dt = frame_dt);
        ui::layout(shared);
        render3d::draw(shared);
        input::begin_draw(shared);
        let mut drawn = node::draw(shared, host);
        if drawn.is_ok()
            && let Some(draw) = &self.callbacks.draw
            && !app::quitting(shared)
        {
            drawn = host.call(draw, &[]);
        }
        input::end_draw(shared);
        drawn
    }

    /// Fits the screen to the terminal and tells the program if it changed size.
    fn fit(
        &mut self,
        cols: u16,
        rows: u16,
        graphics: Option<Graphics>,
    ) -> std::result::Result<(), ScriptError> {
        let (resized, callback) = self.shared.with(|e| {
            let resized = e.screen.fit(cols, rows, graphics);
            (resized, e.app.on_resize.clone())
        });
        match (resized, callback) {
            (Some((cols, rows)), Some(callback)) => self.host.call(
                &callback,
                &[Arg::Int(i64::from(cols)), Arg::Int(i64::from(rows))],
            ),
            _ => Ok(()),
        }
    }

    fn play(
        &mut self,
        timing: Timing,
        cols: u16,
        rows: u16,
        graphics: Option<Graphics>,
    ) -> std::result::Result<(), ScriptError> {
        self.fit(cols, rows, graphics)?;
        node::collect(&self.shared);
        time::collect(&self.shared);
        let (steps, frame_dt) = match timing {
            Timing::Real { dt, .. } => {
                self.pending = (self.pending + dt).min(catch_up_limit(self.config.fps));
                // A step is due a rounding error early rather than a frame late.
                let steps = ((self.pending + 1.0e-6) / self.step).floor();
                self.pending -= steps * self.step;
                (steps as u32, dt)
            }
            Timing::Steps { steps, dt, .. } => (steps, dt),
        };
        self.steps_last = 0;
        for _ in 0..steps {
            if app::quitting(&self.shared) {
                return Ok(());
            }
            self.logic()?;
            self.steps_last += 1;
        }
        if !app::quitting(&self.shared) {
            self.draw(frame_dt)?;
        }
        Ok(())
    }

    /// Turns the canvas and the text into the terminal's cells, with the UI and the overlays.
    fn compose(&mut self, grid: &mut CellGrid) {
        self.shared.with(|e| {
            let depth = e.screen.depth();
            e.text.flush(&mut e.screen.screen, depth);
            e.screen.compose(grid);
        });
        ui::draw(&self.shared, grid);
        console::overlay(&self.shared, grid);
        debug::overlay(&self.shared, grid, self.steps_last, self.host.memory());
    }

    /// Applies the files that changed. `grid` is what is on screen now.
    fn reload(&mut self, mut changes: Vec<Change>, grid: &CellGrid) {
        changes.extend(assets::poll(&self.shared));
        if changes.is_empty() {
            return;
        }
        mesh::reload(&self.shared, &changes);
        // A `ready` that failed is not run again for its node, so saving cannot mend it: before the
        // first frame the program starts again, and later only F5 does.
        if self.errored.as_deref().is_some_and(in_ready) {
            let script = |change: &Change| change.path.extension().is_some_and(|e| e == "tern");
            if !self.played && changes.iter().any(script) && self.host.reloads() {
                self.outcome = Some(Box::new(ScriptError::interrupted(Interrupt::Restart)));
                self.quit();
            }
            return;
        }
        match self.host.poll_reload(&changes, self.errored.is_some()) {
            Some(Ok(reloaded)) if reloaded.restart => {
                self.outcome = Some(Box::new(ScriptError::interrupted(Interrupt::Restart)));
                self.quit();
            }
            Some(Ok(reloaded)) => {
                self.take_over(reloaded);
                self.errored = None;
                self.pending = 0.0;
                node::refresh_virtuals(&self.shared, self.host);
            }
            Some(Err(error)) => {
                if self.errored.is_none() {
                    self.frozen.copy_from(grid);
                }
                self.fail(error);
            }
            None => {}
        }
    }

    /// Takes what a reload gave.
    fn take_over(&mut self, reloaded: Reloaded) {
        if let Some(callbacks) = reloaded.callbacks {
            let old = std::mem::replace(&mut self.callbacks, callbacks);
            drop(old);
        }
        let Some(args) = reloaded.args else {
            return;
        };
        let app = self.shared.with(|e| {
            let running = e.app.running?;
            e.app.apps.get(&running).map(|app| app.args.clone())
        });
        let args = args.or(&app.unwrap_or_default());
        let config = self
            .shared
            .with(|e| RunConfig::resolve(&args, &e.options, &e.project.manifest));
        if let Err(error) = config.check() {
            tracing::warn!("keeping the settings of the window: {error}");
            return;
        }
        if (config.mode, config.colors, config.size)
            != (self.config.mode, self.config.colors, self.config.size)
        {
            self.shared.with(|e| {
                let (caps, graphics) = (e.screen.caps(), e.screen.graphics());
                e.screen.open(&config, caps, graphics);
            });
            (self.config.mode, self.config.colors, self.config.size) =
                (config.mode, config.colors, config.size);
        }
        if config.fixed_hz != self.config.fixed_hz {
            self.config.fixed_hz = config.fixed_hz;
            self.step = 1.0 / f64::from(config.fixed_hz.max(1));
            time::set_rate(&self.shared, config.fixed_hz);
        }
        if config.title != self.config.title {
            self.config.title = config.title.clone();
            if let Some(mut backend) = backend(&self.shared) {
                let title = printable_title(&config.title);
                if !title.is_empty() {
                    let sequence = format!("\x1b]2;{title}\x07");
                    if let Err(error) = backend.present(sequence.into_bytes()) {
                        tracing::warn!("cannot set the title: {error}");
                    }
                }
            }
        }
        if config.fps != self.config.fps {
            tracing::warn!("a new fps takes effect when the program is started again");
        }
    }

    /// One frame into `grid`, which has the size of the terminal.
    pub(crate) fn frame(
        &mut self,
        grid: &mut CellGrid,
        timing: Timing,
        graphics: Option<Graphics>,
    ) -> Control {
        let (dt, fps) = match timing {
            Timing::Real { dt, fps } | Timing::Steps { dt, fps, .. } => (dt, fps),
        };
        self.shared.with(|e| e.time.fps = fps);
        let signal = self.shared.with(|e| e.session.signal.clone());
        if signal.is_some_and(|taken| taken()) {
            self.interrupted = true;
            return Control::Quit;
        }
        audio::frame(&self.shared, dt);
        video::frame(&self.shared, dt);
        input::frame(&self.shared);
        // A headless run has all its releases, and no clock of its own.
        if let Timing::Real { .. } = timing {
            input::expire(&self.shared, Instant::now());
        }
        if self.errored.is_none() {
            let (cols, rows) = (grid.cols(), grid.rows());
            let played = self.play(timing, cols, rows, graphics);
            if self.outcome.is_none() {
                self.compose(grid);
            }
            match played {
                Ok(_) => self.played = true,
                Err(error) => {
                    self.frozen.copy_from(grid);
                    self.fail(error);
                }
            }
        }
        if let Some(error) = &self.errored {
            if (self.frozen.cols(), self.frozen.rows()) != (grid.cols(), grid.rows()) {
                self.frozen.resize(grid.cols(), grid.rows());
            }
            let reloads = self.host.reloads() && !(self.played && in_ready(error));
            let source = self.source.as_ref();
            error_overlay::draw(grid, &self.frozen, error, source, self.scroll, reloads);
            console::overlay(&self.shared, grid);
        }
        time::end_frame(&self.shared);
        if self.watching {
            if self.unwatched == 0 {
                self.watch_sources();
            }
            self.unwatched = (self.unwatched + 1) % WATCH_EVERY;
        }
        if !self.over() {
            self.reload(Vec::new(), grid);
        }
        if self.over() {
            Control::Quit
        } else {
            Control::Continue
        }
    }

    /// Draws the error screen of the run's error into `grid`, for `--overlay-on-error`.
    pub(crate) fn error_picture(&self, grid: &mut CellGrid) -> bool {
        let Some(error) = &self.outcome else {
            return false;
        };
        let shown = matches!(
            error.class,
            ErrorClass::Error | ErrorClass::Interrupted(Interrupt::Blocked)
        );
        if shown {
            let behind = grid.clone();
            let source = error_overlay::Source::of(&self.shared, error);
            let reloads = self.host.reloads();
            error_overlay::draw(grid, &behind, error, source.as_ref(), 0, reloads);
        }
        shown
    }

    /// Runs the hooks after a frame; gives the events for the next one.
    pub(crate) fn hooks(&mut self, grid: &CellGrid) -> Vec<Event> {
        let Some(mut hooks) = self.shared.with(|e| e.session.hooks.take()) else {
            return Vec::new();
        };
        let frame = time::frame(&self.shared).saturating_sub(1);
        let actions = hooks.after_frame(frame, grid);
        self.shared.with(|e| e.session.hooks = Some(hooks));
        if !actions.changed.is_empty() {
            let changes = actions.changed.into_iter();
            let changes = changes.map(|path| Change { path, error: None }).collect();
            self.reload(changes, grid);
        }
        if actions.quit {
            self.quit();
        }
        actions.events
    }
}

/// The session as the application of `te_term`'s loop.
struct Live<'s, 'a> {
    session: &'s mut Session<'a>,
    picture: Option<Picture>,
}

impl App for Live<'_, '_> {
    fn event(&mut self, event: &Event) -> Control {
        self.session.catch_up();
        self.session.event(event);
        if self.session.over() {
            Control::Quit
        } else {
            Control::Continue
        }
    }

    fn frame(&mut self, grid: &mut CellGrid, info: &FrameInfo) -> Control {
        self.session.catch_up();
        let timing = Timing::Real {
            dt: f64::from(info.dt),
            fps: f64::from(info.fps),
        };
        let control = self.session.frame(grid, timing, info.graphics);
        self.picture = match self.session.errored {
            Some(_) => None,
            None => self.session.shared.with(|e| e.screen.picture()),
        };
        if control == Control::Quit {
            return control;
        }
        for event in self.session.hooks(grid) {
            self.session.event(&event);
        }
        if self.session.over() {
            Control::Quit
        } else {
            Control::Continue
        }
    }

    fn wants_pictures(&self) -> bool {
        true
    }

    fn picture(&mut self) -> Option<Picture> {
        self.picture.clone()
    }

    fn take_redraw(&mut self) -> bool {
        self.session
            .shared
            .with(|e| std::mem::take(&mut e.session.redraw))
    }
}

/// Sets up the screen and the input of a window before any of its code runs, so that the first
/// `ready` already sees the real size. Gives the terminal, unless the window is headless.
fn prepare(shared: &Shared, config: &RunConfig) -> Result<Option<SharedBackend>> {
    let (backend, caps, releases, graphics, (cols, rows)) = if config.headless {
        let size = config.size.unwrap_or(HEADLESS_SIZE);
        (None, screen::headless_caps(), true, None, size)
    } else {
        let mut backend = open(shared, config)?;
        let releases = backend.reports_key_release();
        let graphics = backend.graphics();
        let size = backend.size();
        let caps = shared.with(|e| e.session.caps.clone());
        (Some(backend), caps, releases, graphics, size)
    };
    shared.with(|e| {
        // Nothing is held from a window before.
        // Nor is it pressed: what closed that window is not news to this one.
        input::forget(&mut e.input.input);
        e.input.input.set_release_events(releases);
        e.session.waiting.clear();
        e.screen.open(config, caps, graphics);
        e.screen.fit(cols, rows, graphics);
        e.session.redraw = true;
        e.session.headless = config.headless;
    });
    Ok(backend)
}

/// Runs the frames on the real terminal until the window closes.
fn live(session: &mut Session<'_>, mut backend: SharedBackend) -> Result<()> {
    let options = RunOptions {
        fps: session.config.fps,
        max_frames: session.shared.with(|e| e.options.frames),
        max_duration: None,
    };
    // The first frame has its step, so that `update` runs before the first `draw` as headless.
    session.pending = session.step;
    let mut app = Live {
        session,
        picture: None,
    };
    let stats = te_term::run(&mut backend, &mut app, options)
        .map_err(|e| ApiError::os(format!("te.run: the terminal failed: {e}")))?;
    session.interrupted |= stats.interrupted;
    Ok(())
}

/// The window from start to end, with the app's root attached.
fn window(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    root: node::NodeId,
    callbacks: Callbacks,
    config: RunConfig,
    given_up: &mut Option<Box<ScriptError>>,
) -> Result<()> {
    let backend = prepare(shared, &config)?;
    if backend.is_some() {
        host.terminal_owned(true);
    }
    time::start(shared, config.fixed_hz);
    let reload = shared.with(|e| e.options.reload);
    if reload && !config.headless {
        assets::watch(shared);
    }
    shared
        .with(|e| {
            let top = e.node.tree.root();
            e.node.tree.add(top, root)
        })
        .map_err(|e| ApiError::runtime(format!("te.run: the root cannot run: {e}")))?;
    let started = node::flush(shared, host);
    let watching = reload && !config.headless;
    let mut session = Session::new(shared.clone(), host, callbacks, config);
    session.watching = watching;
    if let Err(error) = started {
        session.fail(error);
    }
    let ran = match backend {
        Some(backend) => live(&mut session, backend),
        None => headless::drive(&mut session),
    };
    // Ctrl+C on the error screen leaves as anywhere else: the error is only reported.
    *given_up = session.errored.take().filter(|_| session.interrupted);
    let outcome = session.outcome.take().or_else(|| session.errored.take());
    let interrupted = session.interrupted;
    drop(session);

    time::cancel_all(shared, host);
    audio::window_closed(shared);
    video::window_closed(shared);
    ui::window_closed(shared);
    drop(input::take_events(shared));
    shared.with(|e| {
        let top = e.node.tree.root();
        // It is the root's child, so this cannot fail unless it was freed.
        let _ = e.node.tree.remove(top, root);
        e.session.headless = false;
    });
    // `exit` runs when a window closes normally.
    let left = if outcome.is_none() && ran.is_ok() {
        node::flush(shared, host)
    } else {
        Ok(())
    };
    debug::window_closed(shared);
    // Nothing of this window goes on in the next one, what `exit` started included.
    time::cancel_all(shared, host);
    let on_resize = shared.with(|e| e.app.on_resize.take());
    drop(on_resize);
    // Calls still queued after a failure are not made in another window.
    node::forget_events(shared);
    node::collect(shared);
    ran?;
    if let Some(error) = outcome {
        return Err(Error::Script(error));
    }
    left?;
    // A script that opens a window again after each one must be able to leave.
    if interrupted {
        return Err(ApiError::keyboard_interrupt().into());
    }
    Ok(())
}

/// How the user left the screen of [`show_error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterError {
    /// F5: the program is to run again.
    Restart,
    /// Esc.
    Quit,
    /// Ctrl+C, typed or sent from outside.
    Interrupted,
}

/// The error screen for an error that came with the terminal open and no window running, as when the
/// file does not compile after F5 or its top level fails: it stays until F5, Esc or Ctrl+C. Gives
/// `None` at once when the engine has no terminal; then the error is the caller's to report.
pub fn show_error(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    error: ScriptError,
) -> Result<Option<AfterError>> {
    let Some(backend) = backend(shared) else {
        return Ok(None);
    };
    tracing::error!("{}", error.traceback);
    let config = shared.with(|e| {
        input::forget(&mut e.input.input);
        e.input.events.clear();
        e.session.waiting.clear();
        e.session.redraw = true;
        RunConfig::resolve(&RunArgs::default(), &e.options, &e.project.manifest)
    });
    let reload = shared.with(|e| e.options.reload) && host.reloads();
    if reload {
        assets::watch(shared);
    }
    let mut session = Session::new(shared.clone(), host, Callbacks::default(), config);
    session.watching = reload;
    session.source = error_overlay::Source::of(shared, &error);
    session.errored = Some(Box::new(error));
    live(&mut session, backend)?;
    let restart = session
        .outcome
        .as_ref()
        .is_some_and(|outcome| outcome.class == ErrorClass::Interrupted(Interrupt::Restart));
    Ok(Some(if restart {
        AfterError::Restart
    } else if session.interrupted {
        AfterError::Interrupted
    } else {
        AfterError::Quit
    }))
}

/// Runs one app: its settings, its root and the loop.
fn run_window(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    app: AppId,
    callbacks: Callbacks,
    args: RunArgs,
) -> Result<()> {
    if app::running(shared) {
        return Err(ApiError::runtime("te.run: a window is already running").into());
    }
    let (root, args) = shared
        .with(|e| e.app.apps.get(&app).map(|a| (a.root, args.or(&a.args))))
        .ok_or_else(|| ApiError::runtime("this app does not exist"))?;
    let config = shared.with(|e| RunConfig::resolve(&args, &e.options, &e.project.manifest));
    config.check()?;
    shared.with(|e| {
        e.app.running = Some(app);
        e.app.quit = false;
        e.session.watchdog.set_budget(config.watchdog);
    });
    let watchdog = crate::watchdog::watchdog(shared);
    let _not_counted = watchdog.pause();
    let mut given_up = None;
    let result = window(shared, host, root, callbacks, config, &mut given_up);
    shared.with(|e| {
        e.app.running = None;
        e.app.quit = false;
    });
    let restart = matches!(
        &result,
        Err(Error::Script(e)) if e.class == ErrorClass::Interrupted(Interrupt::Restart)
    );
    // A restart keeps the terminal for the next run.
    if !restart && window_open(shared) {
        close(shared);
        host.terminal_owned(false);
    }
    if let Some(error) = given_up {
        console::write_error(shared, &format!("{}\n", error.traceback.trim_end()));
    }
    result
}

/// `te.run(update, draw, ...)`: an app with an empty root and these two functions. It returns when the
/// window closes; a script error that the user did not recover from comes out of it.
pub fn run(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    callbacks: Callbacks,
    args: RunArgs,
) -> Result<()> {
    let root: Rc<NodeHandle> = node::create(shared, "Node", Some("root"), te_scene::Plain);
    let app = app::new_app(shared, root.id(), RunArgs::default());
    let result = run_window(shared, host, app, callbacks, args);
    let gone = shared.with(|e| e.app.apps.remove(&app));
    drop(gone);
    drop(root);
    node::collect(shared);
    result
}

/// `app.run()`. `root_object` is the root node's script object, kept alive while it runs.
pub fn run_app(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    app: AppId,
    root_object: Obj,
) -> Result<()> {
    if let Some(root) = app::root(shared, app) {
        node::bind(shared, host, root, &root_object);
    }
    let result = run_window(shared, host, app, Callbacks::default(), RunArgs::default());
    drop(root_object);
    result
}
