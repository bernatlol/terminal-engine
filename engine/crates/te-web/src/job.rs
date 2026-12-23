//! Work on another thread, with its result taken in later.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Stack of the threads that load and lay out, which recurse as deep as the document.
const STACK: usize = 8 << 20;

/// Work on another thread. Dropping it asks the thread to stop.
pub(crate) struct Job<T> {
    result: Receiver<Option<T>>,
    cancel: Arc<AtomicBool>,
}

impl<T: Send + 'static> Job<T> {
    pub(crate) fn start(work: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> Option<Self> {
        let (send, result) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let spawned = std::thread::Builder::new()
            .name("te-web".into())
            .stack_size(STACK)
            .spawn(move || {
                // A panic here must not restore the terminal in the middle of the browser.
                let _ = send.send(te_core::panic::contain(|| work(&flag)));
            });
        match spawned {
            Ok(_) => Some(Job { result, cancel }),
            Err(error) => {
                tracing::error!(%error, "no thread to load with");
                None
            }
        }
    }

    /// `None` while it runs; then what it made, or `None` inside if it failed.
    pub(crate) fn poll(&self) -> Option<Option<T>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(None),
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
