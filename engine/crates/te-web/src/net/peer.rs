//! Where the connection of an exchange goes. Each one is marked when it is made and keeps its mark for as
//! long as it is used again, whatever its name has come to mean by then.

use std::cell::Cell;
use std::fmt;

use ureq::unversioned::transport::{Buffers, ConnectionDetails, Connector, NextTimeout, Transport};

use super::{Classifier, Space};

thread_local! {
    /// The mark of the connection this thread last sent something over. A request is sent and answered
    /// on the thread that makes it.
    static REACHED: Cell<Space> = const { Cell::new(Space::Public) };
}

/// Forgets the last connection, before a request is made.
pub(super) fn forget() {
    REACHED.set(Space::Public);
}

/// Where the connection that carried the last request goes.
pub(super) fn reached() -> Space {
    REACHED.get()
}

/// The step of connecting that marks what was connected.
pub(super) struct Mark(pub(super) Classifier);

impl fmt::Debug for Mark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Mark")
    }
}

impl<In: Transport> Connector<In> for Mark {
    type Out = Marked<In>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        // The connection went to one of these addresses, and which is not said: with a public one
        // among them it counts as public, which holds its page back the most.
        let space = details
            .addrs
            .iter()
            .map(|&address| (self.0)(address))
            .min()
            .unwrap_or(Space::Public);
        Ok(chained.map(|inner| Marked { inner, space }))
    }
}

#[derive(Debug)]
pub(super) struct Marked<T> {
    inner: T,
    space: Space,
}

impl<T: Transport> Transport for Marked<T> {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        REACHED.set(self.space);
        self.inner.transmit_output(amount, timeout)
    }

    fn maybe_await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.inner.maybe_await_input(timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.inner.await_input(timeout)
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}
