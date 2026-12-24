//! Time and coroutines (`docs/API.md` §6): the clock, timers, tasks, signals being awaited and tweens,
//! all counted in logic steps over `te_scene`'s scheduler.
//!
//! Order within a step: due timers, then tweens, then tasks; each in the order (due step, creation).
//! A script error stops the step; what was due and did not run is run first in the next one.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::rc::Rc;

use glam::{DVec2, DVec3, DVec4};
use te_core::color::Rgba;
use te_scene::{Due, Scheduler, Wait as Sleep};

pub use te_scene::{SignalId, TaskId, TimerId};

use crate::config::CliOptions;
use crate::engine::{Drops, Shared};
use crate::error::{ApiError, ApiResult, Result};
use crate::host::{Arg, Obj, Resumed, ScriptError, ScriptHost, TargetKey, Wait};
use crate::ledger;
use crate::math::color::color_lerp;
use crate::math::ease::Ease;

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.time", Group::Base),
    ("te.dt", Group::Base),
    ("te.frame", Group::Base),
    ("te.fps", Group::Base),
    ("te.after", Group::Base),
    ("te.every", Group::Base),
    ("te.spawn", Group::Base),
    ("te.wait", Group::Base),
    ("te.next_frame", Group::Base),
    ("te.until", Group::Base),
    ("te.tween", Group::Base),
    ("Timer.cancel", Group::Base),
    ("Task.cancel", Group::Base),
    ("Task.done", Group::Base),
    ("te.Signal", Group::Base),
    ("Signal.connect", Group::Base),
    ("Signal.disconnect", Group::Base),
    ("Signal.emit", Group::Base),
];

/// Identifies a tween.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TweenId(pub u64);

/// Identifies something the engine completes later: a request, a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExternalId(pub u64);

/// What wakes the tasks waiting for a signal: what it carried, or why what they awaited failed.
type Values = std::result::Result<Rc<[Arg]>, Rc<ApiError>>;

/// Something that the engine completes later.
struct External {
    signal: SignalId,
    /// What came of it while no task was waiting for it, for the one that will.
    outcome: Option<Values>,
}

/// Most outcomes kept that no task has asked for: past it, the oldest is forgotten.
const MOST_UNCLAIMED: usize = 1024;
/// Most times that closing what waits can leave more to close.
const MOST_ROUNDS: u32 = 16;

/// A script object's hold on its signal. When it is dropped, tasks waiting for the signal, which can
/// never wake, are forgotten.
#[derive(Debug)]
pub struct SignalHandle {
    id: SignalId,
    drops: Rc<Drops>,
}

impl SignalHandle {
    /// The signal.
    pub fn id(&self) -> SignalId {
        self.id
    }
}

impl Drop for SignalHandle {
    fn drop(&mut self) {
        self.drops.signals.borrow_mut().push(self.id);
    }
}

/// A value a tween can move.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Number(f64),
    Vec2(DVec2),
    Vec3(DVec3),
    Vec4(DVec4),
    Color(Rgba),
}

impl Value {
    fn of(arg: &Arg) -> Option<Value> {
        Some(match *arg {
            Arg::Int(i) => Value::Number(i as f64),
            Arg::Float(f) => Value::Number(f),
            Arg::Vec2(v) => Value::Vec2(v),
            Arg::Vec3(v) => Value::Vec3(v),
            Arg::Vec4(v) => Value::Vec4(v),
            Arg::Color(c) => Value::Color(c),
            _ => return None,
        })
    }

    /// The value `t` of the way to `to`, if both are of one kind.
    fn towards(self, to: Value, t: f64) -> Option<Arg> {
        Some(match (self, to) {
            (Value::Number(a), Value::Number(b)) => Arg::Float(a + (b - a) * t),
            (Value::Vec2(a), Value::Vec2(b)) => Arg::Vec2(a + (b - a) * t),
            (Value::Vec3(a), Value::Vec3(b)) => Arg::Vec3(a + (b - a) * t),
            (Value::Vec4(a), Value::Vec4(b)) => Arg::Vec4(a + (b - a) * t),
            (Value::Color(a), Value::Color(b)) => Arg::Color(color_lerp(a, b, t)),
            _ => return None,
        })
    }
}

struct Tween {
    object: Obj,
    property: String,
    key: TargetKey,
    /// Read at the first step.
    from: Option<Value>,
    /// Whether what was read is a whole number, and whether the attribute then refused one with
    /// decimals: from then on it is given rounded.
    whole: bool,
    rounds: bool,
    to: Arg,
    /// Where `te.tween` was called, for the traceback of an error at a later step.
    site: Option<Obj>,
    /// Steps done, and in all.
    done: u64,
    steps: u64,
    ease: Ease,
    /// Emitted when it ends or is cancelled, which wakes who awaits it.
    signal: SignalId,
}

/// The clock and everything that waits.
pub(crate) struct State {
    sched: Scheduler<Obj, Obj, Values>,
    hz: u32,
    /// Seconds of logic since the window opened.
    pub time: f64,
    /// Steps of logic since the window opened.
    steps: u64,
    /// Frames drawn since the window opened.
    pub frame: u64,
    /// `te.dt` now: the step in logic, the frame time while drawing.
    pub dt: f64,
    /// Frames per second, measured (the configured ones in headless runs).
    pub fps: f64,
    tweens: BTreeMap<TweenId, Tween>,
    externals: BTreeMap<ExternalId, External>,
    next: u64,
    /// What was due and has not run.
    due: VecDeque<Due<Obj, Values>>,
    /// The timers and tasks that ended with a script error.
    failed_timers: HashSet<TimerId>,
    failed_tasks: HashSet<TaskId>,
}

impl State {
    pub(crate) fn new(_options: &CliOptions) -> Self {
        State {
            sched: Scheduler::new(60),
            hz: 60,
            time: 0.0,
            steps: 0,
            frame: 0,
            dt: 0.0,
            fps: 0.0,
            tweens: BTreeMap::new(),
            externals: BTreeMap::new(),
            next: 0,
            due: VecDeque::new(),
            failed_timers: HashSet::new(),
            failed_tasks: HashSet::new(),
        }
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

/// `te.time`: seconds of logic since the window opened; it stops while paused.
pub fn time(shared: &Shared) -> f64 {
    shared.with(|e| e.time.time)
}

/// `te.dt`: the length of a step in logic, of the last frame while drawing.
pub fn dt(shared: &Shared) -> f64 {
    shared.with(|e| e.time.dt)
}

/// `te.frame`: the number of the frame, from 0.
pub fn frame(shared: &Shared) -> u64 {
    shared.with(|e| e.time.frame)
}

/// `te.fps`.
pub fn fps(shared: &Shared) -> f64 {
    shared.with(|e| e.time.fps)
}

/// Starts the clock of a window with `hz` steps per second. Timers made before keep their seconds.
pub(crate) fn start(shared: &Shared, hz: u32) {
    shared.with(|e| {
        let time = &mut e.time;
        time.sched.set_rate(hz);
        time.hz = hz;
        (time.time, time.frame, time.dt, time.fps) = (0.0, 0, 0.0, 0.0);
        time.steps = 0;
    });
}

/// Changes the number of logic steps per second of a running window; `te.time` goes on.
pub(crate) fn set_rate(shared: &Shared, hz: u32) {
    shared.with(|e| {
        let time = &mut e.time;
        time.sched.set_rate(hz);
        time.steps = (time.time * f64::from(hz)).round() as u64;
        time.hz = hz;
    });
}

fn seconds_of(function: &str, seconds: f64) -> ApiResult<f64> {
    if seconds.is_nan() {
        return Err(ApiError::value(format!(
            "{function}: the time is not a number"
        )));
    }
    Ok(seconds)
}

/// Makes a timer, or during a reload only reserves it.
fn timer(shared: &Shared, seconds: f64, repeats: bool, function: Obj) -> TimerId {
    let copy = function.clone();
    let reloading = ledger::reloading(shared);
    let id = shared.with(|e| e.time.sched.reserve_timer());
    if !reloading {
        install_timer(shared, id, seconds, repeats, function);
    }
    ledger::note(shared, || ledger::Entry::Timer {
        id,
        callee: copy,
        seconds,
        repeats,
    });
    id
}

/// Installs a timer that a reload had only reserved.
pub fn install_timer(shared: &Shared, id: TimerId, seconds: f64, repeats: bool, function: Obj) {
    shared.with(|e| {
        if repeats {
            e.time.sched.every_as(id, seconds, function);
        } else {
            e.time.sched.after_as(id, seconds, function);
        }
    });
}

/// Whether a timer ended because what it called raised.
pub fn timer_failed(shared: &Shared, timer: TimerId) -> bool {
    shared.with(|e| e.time.failed_timers.contains(&timer))
}

/// `te.after(s, fn)`.
pub fn after(shared: &Shared, seconds: f64, function: Obj) -> ApiResult<TimerId> {
    let seconds = seconds_of("te.after", seconds)?;
    Ok(timer(shared, seconds, false, function))
}

/// `te.every(s, fn)`: at most once per step, without drifting.
pub fn every(shared: &Shared, seconds: f64, function: Obj) -> ApiResult<TimerId> {
    if seconds.is_nan() || seconds <= 0.0 {
        return Err(ApiError::value("te.every: the time must be above zero"));
    }
    Ok(timer(shared, seconds, true, function))
}

/// `timer.cancel()`.
pub fn cancel_timer(shared: &Shared, timer: TimerId) {
    let callee = shared.with(|e| e.time.sched.cancel(timer));
    drop(callee);
}

/// `te.spawn(coro)`: it first runs in the next step.
pub fn spawn(shared: &Shared, host: &mut dyn ScriptHost, coroutine: Obj) -> Result<TaskId> {
    if !host.is_coroutine(&coroutine) {
        return Err(ApiError::type_error(
            "te.spawn takes a coroutine: call the async def function, as in spawn(f())",
        )
        .into());
    }
    let reloading = ledger::reloading(shared);
    let copy = coroutine.clone();
    let task = shared.with(|e| e.time.sched.reserve_task());
    if !reloading {
        install_task(shared, task, coroutine);
    }
    ledger::note(shared, || ledger::Entry::Task {
        id: task,
        coroutine: copy,
    });
    Ok(task)
}

/// Starts a task that a reload had only reserved.
pub fn install_task(shared: &Shared, task: TaskId, coroutine: Obj) {
    shared.with(|e| e.time.sched.spawn_as(task, coroutine));
}

/// Whether a task ended with a script error.
pub fn task_failed(shared: &Shared, task: TaskId) -> bool {
    shared.with(|e| e.time.failed_tasks.contains(&task))
}

/// `task.cancel()`: the coroutine is closed, so its `finally` runs. A task that cancels itself is
/// closed when it next awaits.
pub fn cancel_task(shared: &Shared, host: &mut dyn ScriptHost, task: TaskId) -> Result<()> {
    // Held so that what the wait refers to is not dropped while the engine is borrowed.
    let _held = shared.with(|e| e.time.sched.held(task));
    if let Some(coroutine) = shared.with(|e| e.time.sched.cancel_task(task)) {
        host.close(&coroutine)?;
    }
    Ok(())
}

/// `task.done`.
pub fn task_done(shared: &Shared, task: TaskId) -> bool {
    !shared.with(|e| e.time.sched.is_alive(task))
}

/// A new signal, for a script's `Signal` object.
pub fn new_signal(shared: &Shared) -> Rc<SignalHandle> {
    let id = shared.with(|e| e.time.sched.new_signal());
    Rc::new(SignalHandle {
        id,
        drops: shared.drops(),
    })
}

/// Wakes the tasks awaiting a signal, in the next step. The binding calls the connections itself,
/// before this.
pub fn emit(shared: &Shared, signal: SignalId, values: &[Arg]) {
    wake(shared, signal, Ok(values.into()));
}

fn wake(shared: &Shared, signal: SignalId, values: Values) {
    // A clone for the scheduler, so that nothing is dropped while the engine is borrowed.
    let copy = values.clone();
    shared.with(|e| e.time.sched.emit(signal, copy));
    drop(values);
}

/// A new thing to be completed later with [`complete_external`] or [`fail_external`].
pub fn new_external(shared: &Shared) -> ExternalId {
    shared.with(|e| {
        let id = ExternalId(e.time.id());
        let signal = e.time.sched.new_signal();
        let external = External {
            signal,
            outcome: None,
        };
        e.time.externals.insert(id, external);
        id
    })
}

/// Wakes who awaits it, with these values. If no task awaits it yet, the first one that does gets
/// them.
pub fn complete_external(shared: &Shared, external: ExternalId, values: &[Arg]) {
    settle(shared, external, Ok(values.into()));
}

/// Makes the `await` of it raise `error`, now or when a task gets there.
pub fn fail_external(shared: &Shared, external: ExternalId, error: ApiError) {
    settle(shared, external, Err(Rc::new(error)));
}

/// The first outcome is the one that counts.
fn settle(shared: &Shared, id: ExternalId, outcome: Values) {
    // Both clones stay until the engine is free again.
    let (for_tasks, to_keep) = (outcome.clone(), outcome.clone());
    let forgotten = shared.with(|e| {
        let time = &mut e.time;
        let external = time.externals.get_mut(&id)?;
        if external.outcome.is_some() {
            return None;
        }
        if time.sched.emit(external.signal, for_tasks) > 0 {
            return time.externals.remove(&id);
        }
        external.outcome = Some(to_keep);
        let mut unclaimed = time.externals.iter().filter(|(_, x)| x.outcome.is_some());
        let oldest = *unclaimed.next()?.0;
        if unclaimed.count() < MOST_UNCLAIMED {
            return None;
        }
        time.externals.remove(&oldest)
    });
    drop((forgotten, outcome));
}

/// Ends a tween where it is; who awaits it goes on.
pub fn cancel_tween(shared: &Shared, tween: TweenId) {
    let ended = shared.with(|e| e.time.tweens.remove(&tween));
    if let Some(ended) = ended {
        emit(shared, ended.signal, &[]);
    }
}

/// `tween.done`.
pub fn tween_done(shared: &Shared, tween: TweenId) -> bool {
    !shared.with(|e| e.time.tweens.contains_key(&tween))
}

/// `te.tween(obj, "prop", to, dur, ease="quad_out")`: moves a number, vector or color attribute. It
/// replaces a tween of the same attribute.
pub fn tween(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    object: Obj,
    property: &str,
    to: Arg,
    duration: f64,
    ease: &str,
) -> Result<TweenId> {
    if Value::of(&to).is_none() {
        return Err(ApiError::type_error("te.tween moves numbers, vectors and colors").into());
    }
    let ease = Ease::from_name(ease)?;
    if !(duration.is_finite() && duration >= 0.0) {
        return Err(ApiError::value("te.tween: the duration must be zero or more seconds").into());
    }
    let key = host.target_key(&object);
    // Looked at now, so that a wrong name or type fails at the call. The value to start from is read
    // at the first step.
    let now = host.get_attr(&object, property)?;
    let compatible = Value::of(&now)
        .zip(Value::of(&to))
        .is_some_and(|(from, to)| from.towards(to, 0.0).is_some());
    if !compatible {
        return Err(ApiError::type_error(format!(
            "te.tween: {property} and the value to reach must both be numbers, colors, or vectors \
             of one length"
        ))
        .into());
    }
    // A module body that a reload runs again does not move what is on screen.
    if ledger::reloading(shared) {
        return Ok(shared.with(|e| TweenId(e.time.id())));
    }
    let replaced: Vec<TweenId> = shared.with(|e| {
        e.time
            .tweens
            .iter()
            .filter(|(_, t)| t.key == key && t.property == property)
            .map(|(&id, _)| id)
            .collect()
    });
    for id in replaced {
        cancel_tween(shared, id);
    }
    let site = host.call_site();
    Ok(shared.with(|e| {
        let hz = f64::from(e.time.hz);
        let tween = Tween {
            object,
            property: property.to_string(),
            key,
            from: None,
            whole: false,
            rounds: false,
            to,
            site,
            done: 0,
            // `as` saturates.
            steps: ((duration * hz - 1.0e-9).ceil() as u64).max(1),
            ease,
            signal: e.time.sched.new_signal(),
        };
        let id = TweenId(e.time.id());
        e.time.tweens.insert(id, tween);
        id
    }))
}

/// Moves one tween a step. One that fails ends there, or it would fail again at every step.
fn step_tween(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    id: TweenId,
) -> std::result::Result<(), ScriptError> {
    let site = shared.with(|e| e.time.tweens.get(&id).and_then(|t| t.site.clone()));
    let moved = move_tween(shared, host, id);
    let Err(error) = moved else {
        return Ok(());
    };
    cancel_tween(shared, id);
    Err(match site {
        Some(site) => host.add_call_site(&site, error),
        None => error,
    })
}

fn move_tween(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    id: TweenId,
) -> std::result::Result<(), ScriptError> {
    let Some((object, property, to, from)) = shared.with(|e| {
        let t = e.time.tweens.get(&id)?;
        Some((t.object.clone(), t.property.clone(), t.to.clone(), t.from))
    }) else {
        return Ok(());
    };
    let from = match from {
        Some(from) => from,
        None => {
            let now = host.get_attr(&object, &property)?;
            if matches!(now, Arg::Int(_)) {
                shared.with(|e| {
                    if let Some(t) = e.time.tweens.get_mut(&id) {
                        t.whole = true;
                    }
                });
            }
            Value::of(&now).ok_or_else(|| {
                ScriptError::from(ApiError::type_error(format!(
                    "te.tween: {property} is not a number, a vector or a color"
                )))
            })?
        }
    };
    let Some((fraction, last)) = shared.with(|e| {
        let t = e.time.tweens.get_mut(&id)?;
        t.from = Some(from);
        t.done += 1;
        let fraction = t.done as f64 / t.steps as f64;
        Some((t.ease.at(fraction), t.done >= t.steps))
    }) else {
        return Ok(());
    };
    let value = if last {
        Some(to.clone())
    } else {
        Value::of(&to).and_then(|goal| from.towards(goal, fraction))
    };
    let value = value.ok_or_else(|| {
        ScriptError::from(ApiError::type_error(format!(
            "te.tween: {property} and the value to reach are of different types"
        )))
    })?;
    set(shared, host, id, (&object, &property), value)?;
    if last {
        cancel_tween(shared, id);
    }
    Ok(())
}

/// Writes the value of a step. An attribute that holds a whole number and refuses one with
/// decimals, such as the width of a widget, gets them rounded.
fn set(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    id: TweenId,
    (object, property): (&Obj, &str),
    value: Arg,
) -> std::result::Result<(), ScriptError> {
    let Some((whole, rounds)) =
        shared.with(|e| e.time.tweens.get(&id).map(|t| (t.whole, t.rounds)))
    else {
        return host.set_attr(object, property, value);
    };
    let Arg::Float(number) = value else {
        return host.set_attr(object, property, value);
    };
    // `as` saturates.
    let rounded = Arg::Int(number.round() as i64);
    if rounds {
        return host.set_attr(object, property, rounded);
    }
    match host.set_attr(object, property, value) {
        Err(error) if whole && host.is_type_error(&error) => {
            host.set_attr(object, property, rounded)?;
            shared.with(|e| {
                if let Some(t) = e.time.tweens.get_mut(&id) {
                    t.rounds = true;
                }
            });
            Ok(())
        }
        set => set,
    }
}

/// Puts a task back to sleep, or closes it if it was cancelled while it ran.
fn suspend(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    task: TaskId,
    coroutine: Obj,
    wait: Wait,
) -> std::result::Result<(), ScriptError> {
    // Cancelled by itself while it ran. What it waits for may hold a script object, which must not
    // be dropped while the engine is borrowed.
    if !shared.with(|e| e.time.sched.is_alive(task)) {
        drop(wait);
        return host.close(&coroutine);
    }
    let external = match wait {
        Wait::External(id) => Some(id),
        _ => None,
    };
    // What it waited for before, to be dropped outside.
    let before = shared.with(|e| e.time.sched.held(task));
    let (cancelled, settled) = shared.with(|e| {
        let sleep = match wait {
            Wait::Seconds(s) => Sleep::Seconds(s),
            Wait::NextFrame => Sleep::NextFrame,
            Wait::Until(test) => Sleep::Until(test),
            Wait::Signal(signal) => Sleep::Signal(signal),
            // Finished already: it goes on in the next step.
            Wait::Tween(id) => e
                .time
                .tweens
                .get(&id)
                .map_or(Sleep::Seconds(0.0), |t| Sleep::Signal(t.signal)),
            Wait::External(id) => e
                .time
                .externals
                .get(&id)
                .map_or(Sleep::Seconds(0.0), |x| Sleep::Signal(x.signal)),
        };
        let cancelled = e.time.sched.suspend(task, coroutine, sleep);
        // It came before the task got here: it is woken at once.
        let settled = external.and_then(|id| {
            e.time.externals.get(&id)?.outcome.as_ref()?;
            let settled = e.time.externals.remove(&id)?;
            let outcome = settled.outcome.clone()?;
            e.time.sched.emit(settled.signal, outcome);
            Some(settled)
        });
        (cancelled, settled)
    });
    drop((before, settled));
    match cancelled {
        Some(coroutine) => host.close(&coroutine),
        None => Ok(()),
    }
}

fn resume(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    task: TaskId,
    values: Option<&Values>,
) -> std::result::Result<(), ScriptError> {
    let Some(coroutine) = shared.with(|e| e.time.sched.take(task)) else {
        return Ok(());
    };
    let resumed = match values {
        Some(Err(error)) => host.throw(&coroutine, error),
        Some(Ok(values)) => host.resume(&coroutine, values),
        None => host.resume(&coroutine, &[]),
    };
    match resumed {
        Ok(Resumed::Await(wait)) => suspend(shared, host, task, coroutine, wait),
        finished => {
            if finished.is_err() {
                shared.with(|e| e.time.failed_tasks.insert(task));
            }
            let left = shared.with(|e| e.time.sched.cancel_task(task));
            drop(left);
            finished.map(|_| ())
        }
    }
}

fn run_due(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    due: Due<Obj, Values>,
) -> std::result::Result<(), ScriptError> {
    match due {
        Due::Call(timer, function) => {
            if !shared.with(|e| e.time.sched.claim(timer)) {
                return Ok(());
            }
            let result = host.call(&function, &[]);
            if result.is_err() {
                // A repeating timer that fails would fail again at once.
                cancel_timer(shared, timer);
                shared.with(|e| e.time.failed_timers.insert(timer));
            }
            result
        }
        Due::Resume(task, values) => resume(shared, host, task, values.as_ref()),
        Due::Test(task, test) => {
            if !shared.with(|e| e.time.sched.is_alive(task)) {
                return Ok(());
            }
            match host.call_truthy(&test) {
                Ok(true) => resume(shared, host, task, None),
                Ok(false) => Ok(()),
                Err(error) => {
                    let _held = shared.with(|e| e.time.sched.held(task));
                    let dead = shared.with(|e| {
                        e.time.failed_tasks.insert(task);
                        e.time.sched.cancel_task(task)
                    });
                    drop(dead);
                    Err(error)
                }
            }
        }
    }
}

fn run_queued(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    tasks: bool,
) -> std::result::Result<(), ScriptError> {
    loop {
        let next = shared.with(|e| {
            let at = e
                .time
                .due
                .iter()
                .position(|d| tasks || matches!(d, Due::Call(..)))?;
            e.time.due.remove(at)
        });
        match next {
            Some(due) if !crate::app::quitting(shared) => run_due(shared, host, due)?,
            _ => return Ok(()),
        }
    }
}

/// One logic step of `dt` seconds: the time moves and what is due runs.
pub(crate) fn step(
    shared: &Shared,
    host: &mut dyn ScriptHost,
    dt: f64,
) -> std::result::Result<(), ScriptError> {
    collect(shared);
    // What an error left from the step before, while its timers can still be claimed.
    run_queued(shared, host, true)?;
    shared.with(|e| {
        // Counted, not added up: 60 steps at 60 are exactly 1 second.
        e.time.steps += 1;
        e.time.time = e.time.steps as f64 / f64::from(e.time.hz);
        e.time.dt = dt;
        let due = e.time.sched.due();
        e.time.due.extend(due);
    });
    run_queued(shared, host, false)?;
    let tweens: Vec<TweenId> = shared.with(|e| e.time.tweens.keys().copied().collect());
    for id in tweens {
        if crate::app::quitting(shared) {
            break;
        }
        step_tween(shared, host, id)?;
    }
    run_queued(shared, host, true)
}

/// A frame has been drawn.
pub(crate) fn end_frame(shared: &Shared) {
    shared.with(|e| {
        e.time.frame += 1;
        e.time.sched.new_frame();
    });
}

/// Forgets the signals whose objects are gone, and the tasks that waited for them.
pub fn collect(shared: &Shared) {
    let drops = shared.drops();
    let dead: Vec<SignalId> = drops.signals.borrow_mut().drain(..).collect();
    if dead.is_empty() {
        return;
    }
    let tasks = shared.with(|e| e.time.sched.cancel_waiting(&dead));
    drop(tasks);
}

/// Cancels every timer, task and tween, when a window closes. The coroutines are closed, and what
/// their `finally` clauses start is cancelled too.
pub(crate) fn cancel_all(shared: &Shared, host: &mut dyn ScriptHost) {
    for _ in 0..MOST_ROUNDS {
        let ((callees, tasks, values), tweens, due, externals) = shared.with(|e| {
            (
                e.time.sched.drain(),
                std::mem::take(&mut e.time.tweens),
                std::mem::take(&mut e.time.due),
                std::mem::take(&mut e.time.externals),
            )
        });
        let nothing = callees.is_empty() && tasks.is_empty() && tweens.is_empty();
        drop((callees, values, tweens, due, externals));
        if nothing {
            return;
        }
        for task in tasks {
            if let Err(error) = host.close(&task) {
                tracing::warn!("closing a task: {error}");
            }
        }
    }
    tracing::warn!("closing tasks keeps starting more: they are left");
}
