//! In-memory backend: the output is applied to a virtual screen.
//!
//! Used for tests, CI, and to check a frame without looking at a real terminal.

use std::collections::VecDeque;
use std::io;
use std::thread;
use std::time::Duration;

use crate::backend::{Backend, Event};
use crate::cell::CellGrid;
use crate::graphics::Graphics;
use crate::vt::{Drawn, VtScreen};

/// A backend with no real terminal. Events are queued by hand; the output is interpreted on a virtual screen.
#[derive(Debug)]
pub struct HeadlessBackend {
    screen: VtScreen,
    events: VecDeque<Event>,
    frames: u64,
    bytes: u64,
    graphics: Option<Graphics>,
}

impl HeadlessBackend {
    /// A virtual screen of `cols` × `rows`.
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            screen: VtScreen::new(cols, rows),
            events: VecDeque::new(),
            frames: 0,
            bytes: 0,
            graphics: None,
        }
    }

    /// Makes the virtual terminal one that shows real pictures, or not (the default).
    pub fn set_graphics(&mut self, graphics: Option<Graphics>) {
        self.graphics = graphics;
    }

    /// The last picture drawn on the virtual screen.
    pub fn picture(&self) -> Option<&Drawn> {
        self.screen.picture()
    }

    /// Pictures received so far.
    pub fn pictures(&self) -> u64 {
        self.screen.pictures()
    }

    /// What the virtual screen shows right now.
    pub fn screen(&self) -> &CellGrid {
        self.screen.grid()
    }

    /// Queues an event for the next `poll_event`.
    pub fn push_event(&mut self, event: Event) {
        self.events.push_back(event);
    }

    /// Changes the screen size. Like a real terminal, it clears the screen and sends a resize event.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.screen = VtScreen::new(cols, rows);
        self.push_event(Event::Resize { cols, rows });
    }

    /// Frames received so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Bytes received so far.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Backend for HeadlessBackend {
    fn size(&self) -> (u16, u16) {
        let g = self.screen.grid();
        (g.cols(), g.rows())
    }

    fn poll_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        if let Some(ev) = self.events.pop_front() {
            return Ok(Some(ev));
        }
        if !timeout.is_zero() {
            // Simulates waiting on a real terminal.
            thread::sleep(timeout);
        }
        Ok(None)
    }

    fn graphics(&mut self) -> Option<Graphics> {
        self.graphics
    }

    fn present(&mut self, frame: Vec<u8>) -> io::Result<()> {
        self.frames += 1;
        self.bytes += frame.len() as u64;
        self.screen.feed(&frame);
        Ok(())
    }
}
