//! Themes: the colors and borders widgets are drawn with (`ui.theme`).

use te_core::cell::{Attrs, Color, Style};

/// The lines around a panel, menu or dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Border {
    /// No border.
    None,
    /// `─│┌┐`
    #[default]
    Single,
    /// `═║╔╗`
    Double,
    /// `─│╭╮`
    Round,
    /// `━┃┏┓`
    Heavy,
}

impl Border {
    /// The border called `name` in the API: `"single"`, `"double"`, `"round"`, `"heavy"` or `"none"`.
    pub fn from_name(name: &str) -> Option<Border> {
        Some(match name {
            "none" => Border::None,
            "single" => Border::Single,
            "double" => Border::Double,
            "round" => Border::Round,
            "heavy" => Border::Heavy,
            _ => return None,
        })
    }

    /// Horizontal line, vertical line, then the top left, top right, bottom left and bottom right corners.
    pub fn chars(self) -> Option<[char; 6]> {
        Some(match self {
            Border::None => return None,
            Border::Single => ['─', '│', '┌', '┐', '└', '┘'],
            Border::Double => ['═', '║', '╔', '╗', '╚', '╝'],
            Border::Round => ['─', '│', '╭', '╮', '╰', '╯'],
            Border::Heavy => ['━', '┃', '┏', '┓', '┗', '┛'],
        })
    }
}

/// The style of each part of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Plain text on a panel. Its background fills panels, menus and dialogs.
    pub panel: Style,
    /// Border lines.
    pub border: Style,
    /// Titles of panels, dialogs and tables.
    pub title: Style,
    /// Secondary text: placeholders, shortcut hints, empty lists.
    pub muted: Style,
    /// Buttons at rest.
    pub control: Style,
    /// The widget that has the keyboard focus.
    pub focus: Style,
    /// A control under the mouse pointer.
    pub hover: Style,
    /// Text fields, lists and tables.
    pub field: Style,
    /// The selected row of a list without the focus.
    pub selected: Style,
    /// Selected text in a field.
    pub selection: Style,
    /// The filled part of sliders and progress bars, check marks and the selected tab.
    pub accent: Style,
    /// Widgets that cannot be used.
    pub disabled: Style,
    /// The border of panels that do not choose one.
    pub border_style: Border,
    /// Simulated shadows under panels, menus and dialogs.
    pub shadow: bool,
}

const fn colors(fg: (u8, u8, u8), bg: (u8, u8, u8)) -> Style {
    Style {
        fg: Color::Rgb(fg.0, fg.1, fg.2),
        bg: Color::Rgb(bg.0, bg.1, bg.2),
        attrs: Attrs::NONE,
    }
}

impl Theme {
    /// Light text on dark blue. The default.
    pub fn dark() -> Self {
        let panel = (30, 33, 48);
        let field = (18, 20, 30);
        let text = (220, 224, 235);
        let accent = (110, 190, 255);
        Self {
            panel: colors(text, panel),
            border: colors((110, 118, 150), panel),
            title: Style {
                attrs: Attrs::BOLD,
                ..colors((255, 214, 110), panel)
            },
            muted: colors((135, 142, 165), panel),
            control: colors(text, (55, 60, 85)),
            focus: Style {
                attrs: Attrs::BOLD,
                ..colors((12, 16, 28), accent)
            },
            hover: colors((255, 255, 255), (80, 88, 122)),
            field: colors(text, field),
            selected: colors((255, 255, 255), (62, 70, 100)),
            selection: colors((255, 255, 255), (60, 100, 170)),
            accent: colors(accent, panel),
            disabled: colors((100, 105, 125), panel),
            border_style: Border::Single,
            shadow: true,
        }
    }

    /// Dark text on light gray.
    pub fn light() -> Self {
        let panel = (232, 233, 238);
        let field = (255, 255, 255);
        let text = (30, 34, 45);
        let accent = (20, 95, 190);
        Self {
            panel: colors(text, panel),
            border: colors((120, 125, 145), panel),
            title: Style {
                attrs: Attrs::BOLD,
                ..colors((130, 70, 0), panel)
            },
            muted: colors((110, 114, 130), panel),
            control: colors(text, (205, 208, 218)),
            focus: Style {
                attrs: Attrs::BOLD,
                ..colors((255, 255, 255), accent)
            },
            hover: colors(text, (185, 196, 225)),
            field: colors(text, field),
            selected: colors(text, (210, 218, 238)),
            selection: colors(text, (165, 200, 250)),
            accent: colors(accent, panel),
            disabled: colors((160, 163, 175), panel),
            border_style: Border::Single,
            shadow: true,
        }
    }

    /// The terminal's own two colors, with inverted colors to mark things. For any terminal.
    pub fn mono() -> Self {
        let plain = Style::default();
        let with = |attrs| Style { attrs, ..plain };
        Self {
            panel: plain,
            border: plain,
            title: with(Attrs::BOLD),
            muted: with(Attrs::ITALIC),
            control: plain,
            focus: with(Attrs::REVERSE),
            hover: with(Attrs::UNDERLINE),
            field: plain,
            selected: with(Attrs::BOLD.with(Attrs::UNDERLINE)),
            selection: with(Attrs::REVERSE),
            accent: with(Attrs::BOLD),
            disabled: plain,
            border_style: Border::Single,
            shadow: false,
        }
    }
}

impl Theme {
    /// Whether what cannot be used needs other marks, because the theme has no color or attribute for it.
    pub(crate) fn disabled_looks_enabled(&self) -> bool {
        self.disabled == self.control
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::dark()
    }
}
