//! A screen to try the interface on.
#![allow(dead_code)]

use te_core::cell::CellGrid;
use te_core::input::{Event, Key, KeyEvent, MouseButton, MouseEvent, MouseKind};
use te_ui::{Ui, UiEvent, WidgetId};

/// An interface and the grid it is drawn on.
pub struct Screen {
    pub ui: Ui,
    pub grid: CellGrid,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        let mut ui = Ui::new();
        ui.layout(cols, rows);
        Screen {
            ui,
            grid: CellGrid::new(cols, rows),
        }
    }

    pub fn draw(&mut self) -> &CellGrid {
        self.grid.clear();
        self.ui.draw(&mut self.grid);
        &self.grid
    }

    /// The screen as text, one line for each row.
    pub fn text(&mut self) -> String {
        te_gfx::raster::to_text(self.draw())
    }

    /// Row `y` as text.
    pub fn row(&mut self, y: usize) -> String {
        self.text().lines().nth(y).unwrap_or_default().to_string()
    }

    pub fn event(&mut self, event: Event) -> bool {
        self.ui.handle(&event)
    }

    pub fn key(&mut self, key: Key) -> bool {
        self.event(Event::Key(KeyEvent::press(key)))
    }

    /// A key with Ctrl.
    pub fn ctrl(&mut self, c: char) -> bool {
        let mut event = KeyEvent::press(Key::Char(c));
        event.ctrl = true;
        event.text = None;
        self.event(Event::Key(event))
    }

    pub fn shift(&mut self, key: Key) -> bool {
        let mut event = KeyEvent::press(key);
        event.shift = true;
        self.event(Event::Key(event))
    }

    pub fn typed(&mut self, text: &str) {
        for c in text.chars() {
            let mut event = KeyEvent::press(Key::Char(te_core::input::lower(c)));
            event.text = Some(c);
            self.event(Event::Key(event));
        }
    }

    pub fn mouse(&mut self, col: i32, row: i32, kind: MouseKind) -> bool {
        self.event(Event::Mouse(MouseEvent {
            col: col.max(0) as u16,
            row: row.max(0) as u16,
            kind,
        }))
    }

    pub fn click(&mut self, col: i32, row: i32) -> bool {
        let down = self.mouse(col, row, MouseKind::Down(MouseButton::Left));
        self.mouse(col, row, MouseKind::Up(MouseButton::Left));
        down
    }

    /// Clicks the middle of a widget.
    pub fn click_on(&mut self, id: WidgetId) {
        self.draw();
        let r = self.ui.rect(id);
        assert!(!r.is_empty(), "the widget is not on screen");
        self.click(r.x + r.w / 2, r.y + r.h / 2);
    }

    pub fn events(&mut self) -> Vec<UiEvent> {
        self.ui.take_events()
    }
}
