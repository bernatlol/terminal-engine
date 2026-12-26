//! Starting the browser with its control connection on two private pipes, and making sure that it and
//! its profile are gone when the program ends.
//!
//! The browser speaks the DevTools protocol on the pipes (`--remote-debugging-pipe`), so no port is
//! opened and nothing but this program can reach it. It also ends by itself when the pipes close, as
//! they do however this program dies.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::profile;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

pub(crate) use system::alive;

/// How long a browser that has been asked to close is given before it is killed.
const PATIENCE: Duration = Duration::from_secs(3);

/// A running browser and its profile.
struct Running {
    child: system::Child,
    profile: PathBuf,
}

/// The browsers that are running, for the ways out of the program that run no destructor.
static RUNNING: Mutex<Vec<Arc<Mutex<Option<Running>>>>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The browser process. Dropping it kills the browser and deletes its profile.
pub(crate) struct Process {
    running: Arc<Mutex<Option<Running>>>,
}

/// A browser just started: the process and the two ends of its control connection.
pub(crate) struct Launched {
    pub(crate) process: Process,
    pub(crate) output: Box<dyn Read + Send>,
    pub(crate) input: Box<dyn Write + Send>,
}

/// Starts `program` with `switches` and the profile folder `profile`, which is deleted when the
/// browser ends, also if it cannot be started.
pub(crate) fn launch(program: &Path, switches: &[String], profile: &Path) -> io::Result<Launched> {
    // Held so that an ending signal waits for the browser to be on the list.
    let mut list = lock(&RUNNING);
    system::on_exit(end_all);
    let started = system::start(program, switches, profile);
    let (child, output, input) = match started {
        Ok(started) => started,
        Err(e) => {
            profile::remove(profile);
            return Err(e);
        }
    };
    let running = Arc::new(Mutex::new(Some(Running {
        child,
        profile: profile.to_path_buf(),
    })));
    list.push(running.clone());
    Ok(Launched {
        process: Process { running },
        output,
        input,
    })
}

impl Process {
    /// One whose browser has ended, to test the rest without one.
    #[cfg(test)]
    pub(crate) fn gone() -> Self {
        Self {
            running: Arc::new(Mutex::new(None)),
        }
    }

    /// The last lines the browser wrote about itself, where they are kept.
    pub(crate) fn complaints(&self) -> String {
        lock(&self.running)
            .as_ref()
            .map(|r| r.child.complaints())
            .unwrap_or_default()
    }

    /// The process number of the browser, while it runs.
    pub(crate) fn id(&self) -> Option<u32> {
        lock(&self.running).as_ref().map(|r| r.child.id())
    }

    /// Ends the browser: waits a moment for it to leave by itself, if it was asked to, then kills what
    /// is left and deletes the profile.
    pub(crate) fn end(&mut self, asked: bool) {
        end(&self.running, if asked { PATIENCE } else { Duration::ZERO });
        lock(&RUNNING).retain(|other| !Arc::ptr_eq(other, &self.running));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.end(false);
    }
}

fn end(running: &Mutex<Option<Running>>, patience: Duration) {
    let mut running = lock(running);
    let Some(mut browser) = running.take() else {
        return;
    };
    let start = Instant::now();
    while !browser.child.has_exited() && start.elapsed() < patience {
        std::thread::sleep(Duration::from_millis(20));
    }
    browser.child.kill();
    profile::remove(&browser.profile);
}

/// Kills every browser this program started and deletes their profiles. For the ways the program ends
/// that run no destructor, such as a signal. Calling it more than once does no harm.
pub fn end_all() {
    let all: Vec<_> = lock(&RUNNING).drain(..).collect();
    for running in &all {
        end(running, Duration::ZERO);
    }
}
