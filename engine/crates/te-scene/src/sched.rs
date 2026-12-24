//! Time in logic steps: timers, tasks that wait, and signals being waited for.
//!
//! The scheduler never calls anything. It says what is due ([`Scheduler::due`]) and its owner
//! runs it, so that a script can use the scheduler again while it runs. Everything is ordered by
//! due step and then by creation, so the same game runs the same way every time.

use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Identifies a timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerId(u64);

/// Identifies a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskId(u64);

/// Identifies a signal that tasks can wait for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalId(u64);

/// What a task waits for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wait<C> {
    /// A time; zero or less means the next step.
    Seconds(f64),
    /// The first step of a later frame.
    NextFrame,
    /// Until this test says yes; it is asked once per step, from the next one on.
    Until(C),
    /// The next emission of a signal.
    Signal(SignalId),
}

/// Something to run now.
#[derive(Debug, Clone, PartialEq)]
pub enum Due<C, V> {
    /// A timer has run out. Ask [`Scheduler::claim`] before running it.
    Call(TimerId, C),
    /// A task goes on; `value` is what the signal it waited for carried.
    Resume(TaskId, Option<V>),
    /// Ask this test, and run the task ([`Scheduler::take`]) if it says yes.
    Test(TaskId, C),
}

#[derive(Debug, Clone)]
struct Timer<C> {
    callee: C,
    /// Step it is due at.
    due: u64,
    /// Steps between calls of a repeating timer, which may not be whole.
    every: Option<f64>,
    /// Step it was made at, and calls so far: the next one is computed from these, so that it
    /// does not drift.
    start: u64,
    count: u64,
}

#[derive(Debug, Clone)]
enum State<C, V> {
    /// Being run, or not told what it waits for yet.
    Running,
    Sleep(u64),
    Frame(u64),
    Until(C),
    Signal(SignalId),
    /// The signal came: goes on at this step with this value.
    Woken(u64, V),
}

#[derive(Debug, Clone)]
struct Task<C, T, V> {
    task: Option<T>,
    state: State<C, V>,
}

/// Timers and tasks. `C` is what a timer calls, `T` a task and `V` what a signal carries.
#[derive(Debug, Clone)]
pub struct Scheduler<C, T, V> {
    hz: u32,
    step: u64,
    frame: u64,
    next: u64,
    timers: BTreeMap<u64, Timer<C>>,
    /// One-shot timers that are due and not yet claimed: they can still be cancelled.
    fired: BTreeSet<u64>,
    tasks: BTreeMap<u64, Task<C, T, V>>,
}

impl<C: Clone, T, V: Clone> Scheduler<C, T, V> {
    /// A scheduler for `hz` logic steps per second.
    pub fn new(hz: u32) -> Self {
        Self {
            hz: hz.max(1),
            step: 0,
            frame: 0,
            next: 0,
            timers: BTreeMap::new(),
            fired: BTreeSet::new(),
            tasks: BTreeMap::new(),
        }
    }

    /// Steps done.
    pub fn now(&self) -> u64 {
        self.step
    }

    /// Changes the number of steps per second. Waiting timers keep the seconds they had left, and
    /// repeating ones their interval, counted from now. Tasks that are already asleep keep their step.
    pub fn set_rate(&mut self, hz: u32) {
        let hz = hz.max(1);
        if hz == self.hz {
            return;
        }
        let ratio = f64::from(hz) / f64::from(self.hz);
        self.hz = hz;
        let steps = |old: f64| ((old * ratio - 1.0e-9).ceil() as u64).max(1);
        for timer in self.timers.values_mut() {
            timer.every = timer.every.map(|every| every * ratio);
            let left = match timer.every {
                // From now on, so that the next ones are counted from the same place.
                Some(every) => ((every - 1.0e-9).ceil() as u64).max(1),
                None => steps(timer.due.saturating_sub(self.step) as f64),
            };
            timer.due = self.step.saturating_add(left);
            (timer.start, timer.count) = (self.step, 0);
        }
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Whole steps that `seconds` takes: at least one.
    fn steps(&self, seconds: f64) -> u64 {
        let steps = (seconds * f64::from(self.hz) - 1.0e-9).ceil();
        // `as` saturates, and turns a number that is none into 0.
        (steps as u64).max(1)
    }

    /// An identifier for a timer that is made later, with [`Scheduler::after_as`].
    pub fn reserve_timer(&mut self) -> TimerId {
        TimerId(self.id())
    }

    /// An identifier for a task that is started later, with [`Scheduler::spawn_as`].
    pub fn reserve_task(&mut self) -> TaskId {
        TaskId(self.id())
    }

    /// Whether a timer is still to be called.
    pub fn has_timer(&self, id: TimerId) -> bool {
        self.timers.contains_key(&id.0) || self.fired.contains(&id.0)
    }

    /// Calls `callee` once after `seconds`.
    pub fn after(&mut self, seconds: f64, callee: C) -> TimerId {
        let id = self.reserve_timer();
        self.after_as(id, seconds, callee);
        id
    }

    /// As [`Scheduler::after`], for a reserved timer.
    pub fn after_as(&mut self, TimerId(id): TimerId, seconds: f64, callee: C) {
        let due = self.step.saturating_add(self.steps(seconds));
        let timer = Timer {
            callee,
            due,
            every: None,
            start: self.step,
            count: 0,
        };
        self.timers.insert(id, timer);
    }

    /// Calls `callee` every `seconds`, at most once per step. `None` if `seconds` is not above
    /// zero.
    pub fn every(&mut self, seconds: f64, callee: C) -> Option<TimerId> {
        if seconds.is_nan() || seconds <= 0.0 {
            return None;
        }
        let id = self.reserve_timer();
        self.every_as(id, seconds, callee);
        Some(id)
    }

    /// As [`Scheduler::every`], for a reserved timer; `seconds` must be above zero.
    pub fn every_as(&mut self, id: TimerId, seconds: f64, callee: C) {
        self.after_as(id, seconds, callee);
        if let Some(timer) = self.timers.get_mut(&id.0) {
            timer.every = Some(seconds * f64::from(self.hz));
        }
    }

    /// Stops a timer and gives back what it was to call, if it was still waiting. An owner whose
    /// callees run code when they are dropped drops it where that is safe.
    pub fn cancel(&mut self, id: TimerId) -> Option<C> {
        self.fired.remove(&id.0);
        self.timers.remove(&id.0).map(|timer| timer.callee)
    }

    /// Ask just before running a due timer: false if it was cancelled since [`Scheduler::due`]
    /// returned it, by something that ran earlier in the same step.
    pub fn claim(&mut self, id: TimerId) -> bool {
        self.fired.remove(&id.0) || self.timers.contains_key(&id.0)
    }

    /// Starts a task. It first runs at the next step.
    pub fn spawn(&mut self, task: T) -> TaskId {
        let id = self.reserve_task();
        self.spawn_as(id, task);
        id
    }

    /// As [`Scheduler::spawn`], for a reserved task.
    pub fn spawn_as(&mut self, TaskId(id): TaskId, task: T) {
        let state = State::Sleep(self.step + 1);
        self.tasks.insert(
            id,
            Task {
                task: Some(task),
                state,
            },
        );
    }

    /// Takes a due task out, to run it. Give it back with [`Scheduler::suspend`], or call
    /// [`Scheduler::cancel_task`] if it finished.
    pub fn take(&mut self, id: TaskId) -> Option<T> {
        self.tasks.get_mut(&id.0)?.task.take()
    }

    /// Gives a task back with what it waits for now. If it was cancelled while it ran, it is
    /// returned to be dropped.
    pub fn suspend(&mut self, id: TaskId, task: T, wait: Wait<C>) -> Option<T> {
        let state = match wait {
            Wait::Seconds(s) => State::Sleep(self.step.saturating_add(self.steps(s))),
            Wait::NextFrame => State::Frame(self.frame),
            Wait::Until(test) => State::Until(test),
            Wait::Signal(signal) => State::Signal(signal),
        };
        let Some(slot) = self.tasks.get_mut(&id.0) else {
            return Some(task);
        };
        *slot = Task {
            task: Some(task),
            state,
        };
        None
    }

    /// Forgets a task and returns it, if it was not running.
    pub fn cancel_task(&mut self, id: TaskId) -> Option<T> {
        self.tasks.remove(&id.0)?.task
    }

    /// Forgets the tasks that wait for one of `signals`, which will not be emitted any more, and
    /// returns them. One that was already woken goes on.
    pub fn cancel_waiting(&mut self, signals: &[SignalId]) -> Vec<T> {
        let signals: HashSet<SignalId> = signals.iter().copied().collect();
        let mut dropped = Vec::new();
        self.tasks.retain(|_, task| {
            let waits = matches!(task.state, State::Signal(s) if signals.contains(&s));
            if waits {
                dropped.extend(task.task.take());
            }
            !waits
        });
        dropped
    }

    /// Whether the task has not finished or been cancelled.
    pub fn is_alive(&self, id: TaskId) -> bool {
        self.tasks.contains_key(&id.0)
    }

    /// Number of tasks and of timers.
    pub fn pending(&self) -> (usize, usize) {
        (self.tasks.len(), self.timers.len())
    }

    /// A new signal to wait for.
    pub fn new_signal(&mut self) -> SignalId {
        SignalId(self.id())
    }

    /// Wakes the tasks waiting for `signal`: they go on in the next step. Gives how many there were.
    pub fn emit(&mut self, signal: SignalId, value: V) -> usize {
        let at = self.step + 1;
        let mut woken = 0;
        for task in self.tasks.values_mut() {
            if matches!(task.state, State::Signal(s) if s == signal) {
                task.state = State::Woken(at, value.clone());
                woken += 1;
            }
        }
        woken
    }

    /// Starts a new drawn frame.
    pub fn new_frame(&mut self) {
        self.frame += 1;
    }

    /// Advances one step and returns what is due in it.
    pub fn due(&mut self) -> Vec<Due<C, V>> {
        self.step += 1;
        let now = self.step;
        // Ordered by (due step, creation number).
        let mut due: BTreeMap<(u64, u64), Due<C, V>> = BTreeMap::new();
        let mut done = Vec::new();
        for (&id, timer) in &mut self.timers {
            if timer.due > now {
                continue;
            }
            due.insert(
                (timer.due, id),
                Due::Call(TimerId(id), timer.callee.clone()),
            );
            match timer.every {
                Some(steps) => {
                    timer.count += 1;
                    let next = ((timer.count + 1) as f64 * steps - 1.0e-9).ceil() as u64;
                    timer.due = timer.start.saturating_add(next).max(now + 1);
                }
                None => done.push(id),
            }
        }
        self.fired.clear();
        for id in done {
            self.timers.remove(&id);
            self.fired.insert(id);
        }
        for (&id, task) in &mut self.tasks {
            if task.task.is_none() {
                continue;
            }
            let (at, value) = match &task.state {
                State::Sleep(at) if *at <= now => (*at, None),
                State::Frame(frame) if *frame < self.frame => (now, None),
                State::Woken(at, value) if *at <= now => (*at, Some(value.clone())),
                State::Until(test) => {
                    due.insert((now, id), Due::Test(TaskId(id), test.clone()));
                    continue;
                }
                _ => continue,
            };
            task.state = State::Running;
            due.insert((at, id), Due::Resume(TaskId(id), value));
        }
        due.into_values().collect()
    }

    /// Drops all timers and tasks.
    pub fn clear(&mut self) {
        drop(self.drain());
    }

    /// Clones of what the wait of a task holds: the test of an `until`, or the value that woke it.
    /// An owner for which dropping one runs code keeps them while it cancels the task.
    pub fn held(&self, id: TaskId) -> (Option<C>, Option<V>) {
        match self.tasks.get(&id.0).map(|task| &task.state) {
            Some(State::Until(test)) => (Some(test.clone()), None),
            Some(State::Woken(_, value)) => (None, Some(value.clone())),
            _ => (None, None),
        }
    }

    /// Takes all timers and tasks out, for an owner that drops or closes them itself: the callees of
    /// the timers and the tests of the tasks, the tasks, and the values that had not reached theirs.
    /// Each list is in creation order.
    pub fn drain(&mut self) -> (Vec<C>, Vec<T>, Vec<V>) {
        self.fired.clear();
        let timers = std::mem::take(&mut self.timers);
        let mut callees: Vec<C> = timers.into_values().map(|timer| timer.callee).collect();
        let (mut tasks, mut values) = (Vec::new(), Vec::new());
        for task in std::mem::take(&mut self.tasks).into_values() {
            tasks.extend(task.task);
            match task.state {
                State::Until(test) => callees.push(test),
                State::Woken(_, value) => values.push(value),
                _ => {}
            }
        }
        (callees, tasks, values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Sched = Scheduler<&'static str, &'static str, u32>;

    fn run(sched: &mut Sched, steps: u32) -> Vec<(u64, &'static str)> {
        let mut seen = Vec::new();
        for _ in 0..steps {
            for due in sched.due() {
                match due {
                    Due::Call(_, name) => seen.push((sched.now(), name)),
                    other => panic!("{other:?}"),
                }
            }
        }
        seen
    }

    #[test]
    fn timers_run_in_order_and_do_not_drift() {
        let mut sched = Sched::new(60);
        sched.after(0.1, "late");
        sched.after(0.05, "early");
        sched.after(0.05, "second");
        sched.every(0.025, "tick").unwrap();
        assert!(sched.every(0.0, "never").is_none());
        let seen = run(&mut sched, 6);
        // 0.025 s is 1.5 steps: due at 2, 3, 5, 6.
        assert_eq!(
            seen,
            [
                (2, "tick"),
                (3, "early"),
                (3, "second"),
                (3, "tick"),
                (5, "tick"),
                (6, "late"),
                (6, "tick"),
            ]
        );
    }

    #[test]
    fn cancelled_timers_do_not_run_and_fast_ones_run_once_per_step() {
        let mut sched = Sched::new(60);
        let timer = sched.every(0.001, "fast").unwrap();
        assert_eq!(run(&mut sched, 3).len(), 3);
        sched.cancel(timer);
        assert!(run(&mut sched, 3).is_empty());
    }

    #[test]
    fn a_timer_cancelled_in_the_step_it_is_due_does_not_run() {
        let mut sched = Sched::new(60);
        let first = sched.after(0.0, "first");
        let second = sched.after(0.0, "second");
        let repeating = sched.every(0.001, "third").unwrap();
        assert_eq!(sched.due().len(), 3);
        assert!(sched.claim(first));
        sched.cancel(second);
        sched.cancel(repeating);
        assert!(!sched.claim(second) && !sched.claim(repeating));
        assert!(!sched.claim(first));
    }

    #[test]
    fn a_task_waits_for_time_frames_tests_and_signals() {
        let mut sched = Sched::new(10);
        let id = sched.spawn("task");
        assert!(
            sched
                .take(id)
                .is_some_and(|t| sched.suspend(id, t, Wait::Seconds(0.0)).is_none())
        );
        assert_eq!(sched.due(), [Due::Resume(id, None)]);
        let task = sched.take(id).unwrap();
        sched.suspend(id, task, Wait::NextFrame);
        assert_eq!(sched.due(), []);
        sched.new_frame();
        assert_eq!(sched.due(), [Due::Resume(id, None)]);
        let task = sched.take(id).unwrap();
        sched.suspend(id, task, Wait::Until("test"));
        assert_eq!(sched.due(), [Due::Test(id, "test")]);
        let signal = sched.new_signal();
        let task = sched.take(id).unwrap();
        sched.suspend(id, task, Wait::Signal(signal));
        assert_eq!(sched.due(), []);
        sched.emit(signal, 7);
        assert_eq!(sched.due(), [Due::Resume(id, Some(7))]);
        // Cancelled while running: handed back.
        let task = sched.take(id).unwrap();
        sched.cancel_task(id);
        assert!(!sched.is_alive(id));
        assert_eq!(sched.suspend(id, task, Wait::Seconds(1.0)), Some("task"));
    }

    #[test]
    fn what_is_cancelled_or_drained_is_given_back() {
        let mut sched = Sched::new(60);
        let timer = sched.after(1.0, "a");
        sched.every(1.0, "b").unwrap();
        sched.spawn("task");
        assert_eq!(sched.cancel(timer), Some("a"));
        assert_eq!(sched.cancel(timer), None);
        assert_eq!(sched.drain(), (vec!["b"], vec!["task"], vec![]));
        let id = sched.spawn("other");
        assert_eq!(sched.held(id), (None, None));
        let task = sched.take(id).unwrap();
        sched.suspend(id, task, Wait::Until("test"));
        assert_eq!(sched.held(id), (Some("test"), None));
        assert_eq!(sched.drain(), (vec!["test"], vec!["other"], vec![]));
        assert_eq!(sched.pending(), (0, 0));
    }

    #[test]
    fn changing_the_rate_keeps_the_seconds() {
        let mut sched = Sched::new(60);
        sched.after(0.1, "once");
        sched.every(0.05, "tick").unwrap();
        sched.set_rate(120);
        let seen = run(&mut sched, 24);
        assert_eq!(
            seen,
            [
                (6, "tick"),
                (12, "once"),
                (12, "tick"),
                (18, "tick"),
                (24, "tick")
            ]
        );
    }
}
