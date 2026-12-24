//! `te.ui` (`docs/API.md` §10) over `te_ui`. The loop has its call points; the widgets are not exposed
//! yet.

use te_term::{CellGrid, Event};
use te_ui::Ui;

use crate::engine::{Setup, Shared};
use crate::error::{ApiError, ApiResult};
use crate::host::{ScriptError, ScriptHost};

use crate::names::{Group, Name};

/// The names of `docs/API.md` that this module answers for.
pub const NAMES: &[Name] = &[
    ("te.ui", Group::Ui),
    ("te.ui.Panel", Group::Ui),
    ("te.ui.VBox", Group::Ui),
    ("te.ui.HBox", Group::Ui),
    ("te.ui.Grid", Group::Ui),
    ("te.ui.Label", Group::Ui),
    ("te.ui.Button", Group::Ui),
    ("te.ui.TextInput", Group::Ui),
    ("te.ui.TextArea", Group::Ui),
    ("te.ui.Checkbox", Group::Ui),
    ("te.ui.Slider", Group::Ui),
    ("te.ui.List", Group::Ui),
    ("te.ui.Table", Group::Ui),
    ("te.ui.Tabs", Group::Ui),
    ("te.ui.ScrollView", Group::Ui),
    ("te.ui.ImageView", Group::Ui),
    ("te.ui.ProgressBar", Group::Ui),
    ("te.ui.Dialog", Group::Ui),
    ("te.ui.Menu", Group::Ui),
    ("te.ui.WebView", Group::Ui),
    ("te.ui.theme", Group::Ui),
];

/// The interface of a run, if the program made one.
pub(crate) struct State {
    ui: Option<Ui>,
}

impl State {
    pub(crate) fn new(_setup: &Setup<'_>) -> Self {
        State { ui: None }
    }
}

/// Gives an event to the interface; true if it used it, and then the game does not see it.
pub(crate) fn handle(shared: &Shared, event: &Event) -> bool {
    shared.with(|e| e.ui.ui.as_mut().is_some_and(|ui| ui.handle(event)))
}

/// Calls the script's functions for what the user did in the interface, once per step. Not built yet.
pub(crate) fn step(
    _shared: &Shared,
    _host: &mut dyn ScriptHost,
) -> std::result::Result<(), ScriptError> {
    Ok(())
}

/// Lays the interface out before drawing. Not built yet (`te_ui` lays out when it draws).
pub(crate) fn layout(_shared: &Shared) {}

/// Draws the interface over the composed grid.
pub(crate) fn draw(shared: &Shared, grid: &mut CellGrid) {
    shared.with(|e| {
        if let Some(ui) = &mut e.ui.ui {
            ui.draw(grid);
        }
    });
}

/// Makes a widget of the class `name`. Not built yet.
pub fn create(_shared: &Shared, name: &str) -> ApiResult<()> {
    Err(ApiError::not_implemented(&format!("te.ui.{name}")))
}
