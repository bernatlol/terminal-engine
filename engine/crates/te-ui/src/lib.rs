//! User interface widgets of Terminal Engine (`te.ui`): a retained tree of widgets, laid out in cells with
//! flexbox and grid, used with the keyboard and the mouse.
//!
//! Build the widgets with [`Widget`], add them to a [`Ui`], give it every input event, read what the user
//! did with [`Ui::take_events`], and draw it over a grid of cells.
//!
//! ```
//! use te_core::cell::CellGrid;
//! use te_core::input::{Event, Key, KeyEvent};
//! use te_ui::{Ui, UiEvent, Widget};
//!
//! let mut ui = Ui::new();
//! let save = ui.add(ui.root(), Widget::button("Save"));
//! let mut screen = CellGrid::new(20, 3);
//! ui.draw(&mut screen);
//! ui.handle(&Event::Key(KeyEvent::press(Key::Enter)));
//! assert_eq!(ui.take_events(), [UiEvent::Click(save)]);
//! ```

mod canvas;
mod draw;
pub mod editor;
mod events;
mod layout;
pub mod text;
mod theme;
mod tree;
mod web;
mod widget;

pub use canvas::Rect;
pub use events::{Shortcut, UiEvent};
pub use text::text_width;
pub use theme::{Border, Theme};
pub use tree::{Ui, Value, WidgetId};
pub use web::WebSurface;
pub use widget::{Align, Edges, Layout, MenuItem, Size, Widget};
