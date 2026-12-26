//! Widgets: what each kind holds, and [`Widget`], the description from which the interface is built.

use std::sync::Mutex;

use te_core::cell::{CellGrid, Color, Style};
use te_gfx::Framebuffer;

use crate::editor::Editor;
use crate::theme::Border;
use crate::web::{Web, WebSurface};

/// A width or height.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Size {
    /// What the contents need, or what the container gives.
    #[default]
    Auto,
    /// This many cells.
    Cells(u16),
    /// A percentage of the container, from 0 to 100.
    Percent(f32),
}

impl From<u16> for Size {
    fn from(cells: u16) -> Size {
        Size::Cells(cells)
    }
}

/// Room around or inside a widget, in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Edges {
    /// Above.
    pub top: u16,
    /// On the right.
    pub right: u16,
    /// Below.
    pub bottom: u16,
    /// On the left.
    pub left: u16,
}

impl From<u16> for Edges {
    /// The same on the four sides.
    fn from(n: u16) -> Edges {
        Edges {
            top: n,
            right: n,
            bottom: n,
            left: n,
        }
    }
}

impl From<(u16, u16)> for Edges {
    /// (above and below, left and right).
    fn from((v, h): (u16, u16)) -> Edges {
        Edges {
            top: v,
            right: h,
            bottom: v,
            left: h,
        }
    }
}

/// Where things go along an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    /// Left or top.
    Start,
    /// Middle.
    Center,
    /// Right or bottom.
    End,
    /// Across the axis: fill it. Along the axis: space between the items.
    Stretch,
}

/// The flexbox-like properties of a widget.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Layout {
    /// Width.
    pub width: Size,
    /// Height.
    pub height: Size,
    /// Smallest width.
    pub min_width: Size,
    /// Smallest height.
    pub min_height: Size,
    /// Largest width.
    pub max_width: Size,
    /// Largest height.
    pub max_height: Size,
    /// Share of the free space it takes (0 = none).
    pub grow: f32,
    /// Room inside, around the children.
    pub padding: Option<Edges>,
    /// Room outside.
    pub margin: Edges,
    /// Cells between children.
    pub gap: u16,
    /// Where the children go across the container. Stretched if not set.
    pub align: Option<Align>,
    /// Where the children go along the container.
    pub justify: Option<Align>,
    /// Overrides the container's `align` for this widget.
    pub align_self: Option<Align>,
}

/// Range and value of a slider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Range {
    pub min: f64,
    pub max: f64,
    pub value: f64,
    pub step: f64,
}

impl Range {
    pub fn new(min: f64, max: f64, value: f64) -> Range {
        let finite = |v: f64, or| if v.is_finite() { v } else { or };
        let (min, max) = (finite(min, 0.0), finite(max, 1.0));
        let (min, max) = (min.min(max), min.max(max));
        let whole = min.fract() == 0.0 && max.fract() == 0.0;
        let step = if whole && max - min >= 2.0 {
            1.0
        } else {
            (max - min) / 20.0
        };
        let mut range = Range {
            min,
            max,
            value: min,
            step,
        };
        range.set(value);
        range
    }

    /// Takes the nearest step to `value`. Returns `true` if the value changed.
    pub fn set(&mut self, value: f64) -> bool {
        if value.is_nan() {
            return false;
        }
        let mut next = value.clamp(self.min, self.max);
        // The two ends can always be reached, even when the range is not a whole number of steps.
        if self.step > 0.0 && next > self.min && next < self.max {
            next = (self.min + ((next - self.min) / self.step).round() * self.step)
                .clamp(self.min, self.max);
        }
        let changed = next != self.value;
        self.value = next;
        changed
    }

    /// How far along the range the value is, from 0 to 1.
    pub fn fraction(&self) -> f64 {
        if self.max > self.min {
            (self.value - self.min) / (self.max - self.min)
        } else {
            0.0
        }
    }

    /// A value as it is shown next to the slider.
    pub fn show(&self, value: f64) -> String {
        if self.step.fract() == 0.0 && self.min.fract() == 0.0 && value.fract() == 0.0 {
            format!("{value:.0}")
        } else {
            format!("{value:.2}")
        }
    }
}

/// The picture of an image view, and the cells it was last drawn as.
#[derive(Debug)]
pub(crate) struct Picture {
    pub image: Framebuffer,
    pub cells: Mutex<Option<CellGrid>>,
}

impl Picture {
    pub fn new(image: Framebuffer) -> Picture {
        Picture {
            image,
            cells: Mutex::new(None),
        }
    }
}

impl Clone for Picture {
    fn clone(&self) -> Picture {
        Picture::new(self.image.clone())
    }
}

/// An entry of a menu.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MenuItem {
    /// The text.
    pub label: String,
    /// Shown on the right, such as the keys that do the same.
    pub hint: String,
}

impl From<&str> for MenuItem {
    fn from(label: &str) -> MenuItem {
        MenuItem {
            label: label.to_string(),
            hint: String::new(),
        }
    }
}

impl From<String> for MenuItem {
    fn from(label: String) -> MenuItem {
        MenuItem {
            label,
            hint: String::new(),
        }
    }
}

impl From<(&str, &str)> for MenuItem {
    fn from((label, hint): (&str, &str)) -> MenuItem {
        MenuItem {
            label: label.to_string(),
            hint: hint.to_string(),
        }
    }
}

/// A selectable set of rows: of a list, a menu or a table.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Rows {
    pub selected: Option<usize>,
    /// First row shown.
    pub offset: usize,
    /// The selection moved: the view has to follow it.
    pub follow: bool,
}

impl Rows {
    pub fn first(count: usize) -> Rows {
        Rows {
            selected: (count > 0).then_some(0),
            offset: 0,
            follow: true,
        }
    }

    /// Whether the selected row is one of the `height` rows shown.
    pub fn shows(&self, height: i32) -> bool {
        let height = height.max(0) as usize;
        self.selected
            .is_some_and(|s| (self.offset..self.offset + height).contains(&s))
    }

    /// Keeps the selection and the scrolling inside `count` rows shown in `height` lines.
    pub fn fit(&mut self, count: usize, height: usize) {
        self.selected = self
            .selected
            .filter(|_| count > 0)
            .map(|s| s.min(count - 1));
        if self.follow
            && height > 0
            && let Some(selected) = self.selected
        {
            if selected < self.offset {
                self.offset = selected;
            } else if selected >= self.offset + height {
                self.offset = selected + 1 - height;
            }
            self.follow = false;
        }
        self.offset = self.offset.min(count.saturating_sub(height));
    }
}

/// What a widget is, and what it holds.
#[derive(Debug, Clone)]
pub(crate) enum Kind {
    Column,
    Row,
    Grid {
        columns: u16,
    },
    Panel,
    Dialog {
        /// Rows scrolled, when it holds more than fits.
        offset: i32,
        content: i32,
    },
    Scroll {
        offset: i32,
        content: i32,
    },
    Tabs {
        titles: Vec<String>,
        selected: usize,
    },
    Label {
        text: String,
        wrap: bool,
    },
    Button {
        label: String,
    },
    Checkbox {
        label: String,
        checked: bool,
    },
    Slider(Range),
    Input {
        editor: Editor,
        placeholder: String,
        password: bool,
    },
    Area {
        editor: Editor,
        placeholder: String,
        wrap: bool,
        /// Tab writes spaces instead of moving the focus.
        tab_indents: bool,
    },
    List {
        items: Vec<String>,
        rows: Rows,
    },
    Menu {
        items: Vec<MenuItem>,
        rows: Rows,
    },
    Table {
        columns: Vec<String>,
        cells: Vec<Vec<String>>,
        rows: Rows,
    },
    Progress {
        value: f64,
        percent: bool,
    },
    Image(Picture),
    Web(Web),
}

/// The properties every kind of widget has.
#[derive(Debug, Clone)]
pub(crate) struct Props {
    pub kind: Kind,
    pub layout: Layout,
    pub name: Option<String>,
    pub title: String,
    /// The title of the page, when it is one of tabs.
    pub tab_title: String,
    pub border: Option<Border>,
    pub shadow: bool,
    pub color: Option<Color>,
    pub background: Option<Color>,
    pub text_align: Align,
    pub visible: bool,
    pub enabled: bool,
    pub shortcut: Option<String>,
}

impl Props {
    /// The style `base` with the colors chosen for this widget.
    pub fn paint(&self, base: Style) -> Style {
        Style {
            fg: self.color.unwrap_or(base.fg),
            bg: self.background.unwrap_or(base.bg),
            attrs: base.attrs,
        }
    }
}

/// Description of a widget and its children, to be added to a [`Ui`](crate::Ui).
///
/// ```
/// use te_ui::{Border, Ui, Widget};
///
/// let mut ui = Ui::new();
/// ui.add(
///     ui.root(),
///     Widget::panel("Options").border(Border::Round).children([
///         Widget::label("Volume"),
///         Widget::slider(0.0, 100.0, 80.0).name("volume"),
///         Widget::checkbox("Fullscreen", true),
///         Widget::hbox()
///             .gap(1)
///             .children([Widget::button("Save"), Widget::button("Quit")]),
///     ]),
/// );
/// let volume = ui.find("volume").unwrap();
/// assert_eq!(ui.number(volume), Some(80.0));
/// ```
#[derive(Debug, Clone)]
pub struct Widget {
    pub(crate) props: Props,
    pub(crate) children: Vec<Widget>,
}

impl Widget {
    fn new(kind: Kind) -> Widget {
        Widget {
            props: Props {
                kind,
                layout: Layout::default(),
                name: None,
                title: String::new(),
                tab_title: String::new(),
                border: None,
                shadow: false,
                color: None,
                background: None,
                text_align: Align::Start,
                visible: true,
                enabled: true,
                shortcut: None,
            },
            children: Vec::new(),
        }
    }

    /// A framed box with a title; its children go one below the other.
    pub fn panel(title: impl Into<String>) -> Widget {
        let mut panel = Widget::new(Kind::Panel);
        panel.props.title = title.into();
        panel
    }

    /// A panel over everything else, in the middle of the screen. While it is visible, nothing outside
    /// it can be used, and Esc closes it.
    pub fn dialog(title: impl Into<String>) -> Widget {
        let mut dialog = Widget::new(Kind::Dialog {
            offset: 0,
            content: 0,
        });
        dialog.props.title = title.into();
        dialog.props.shadow = true;
        dialog
    }

    /// Children one below the other.
    pub fn vbox() -> Widget {
        Widget::new(Kind::Column)
    }

    /// Children side by side.
    pub fn hbox() -> Widget {
        Widget::new(Kind::Row)
    }

    /// Children in rows of `columns` equally wide cells.
    pub fn grid(columns: u16) -> Widget {
        Widget::new(Kind::Grid {
            columns: columns.clamp(1, 256),
        })
    }

    /// A column that scrolls when its children do not fit.
    pub fn scroll_view() -> Widget {
        Widget::new(Kind::Scroll {
            offset: 0,
            content: 0,
        })
    }

    /// Pages, one shown at a time; add them with [`Widget::tab`].
    pub fn tabs() -> Widget {
        Widget::new(Kind::Tabs {
            titles: Vec::new(),
            selected: 0,
        })
    }

    /// Text.
    pub fn label(text: impl Into<String>) -> Widget {
        Widget::new(Kind::Label {
            text: text.into(),
            wrap: true,
        })
    }

    /// A button.
    pub fn button(label: impl Into<String>) -> Widget {
        Widget::new(Kind::Button {
            label: label.into(),
        })
    }

    /// A box to tick.
    pub fn checkbox(label: impl Into<String>, checked: bool) -> Widget {
        Widget::new(Kind::Checkbox {
            label: label.into(),
            checked,
        })
    }

    /// A value between `min` and `max`.
    pub fn slider(min: f64, max: f64, value: f64) -> Widget {
        Widget::new(Kind::Slider(Range::new(min, max, value)))
    }

    /// One line of text to write in.
    pub fn text_input(value: &str) -> Widget {
        Widget::new(Kind::Input {
            editor: Editor::new(value, false),
            placeholder: String::new(),
            password: false,
        })
    }

    /// Several lines of text to write in.
    pub fn text_area(value: &str) -> Widget {
        Widget::new(Kind::Area {
            editor: Editor::new(value, true),
            placeholder: String::new(),
            wrap: true,
            tab_indents: false,
        })
    }

    /// Items to choose one from.
    pub fn list<S: Into<String>>(items: impl IntoIterator<Item = S>) -> Widget {
        let items: Vec<String> = items.into_iter().map(Into::into).collect();
        let rows = Rows::first(items.len());
        Widget::new(Kind::List { items, rows })
    }

    /// A framed list of commands.
    pub fn menu<S: Into<MenuItem>>(items: impl IntoIterator<Item = S>) -> Widget {
        let items: Vec<MenuItem> = items.into_iter().map(Into::into).collect();
        let rows = Rows::first(items.len());
        let mut menu = Widget::new(Kind::Menu { items, rows });
        menu.props.shadow = true;
        menu
    }

    /// Rows of values under column names.
    pub fn table<S: Into<String>>(
        columns: impl IntoIterator<Item = S>,
        cells: Vec<Vec<String>>,
    ) -> Widget {
        let columns = columns.into_iter().map(Into::into).collect();
        let rows = Rows::first(cells.len());
        Widget::new(Kind::Table {
            columns,
            cells,
            rows,
        })
    }

    /// A bar filled from 0 to 1.
    pub fn progress_bar(value: f64) -> Widget {
        Widget::new(Kind::Progress {
            value: if value.is_nan() {
                0.0
            } else {
                value.clamp(0.0, 1.0)
            },
            percent: true,
        })
    }

    /// A picture, scaled to fit, drawn with half blocks.
    pub fn image_view(image: Framebuffer) -> Widget {
        Widget::new(Kind::Image(Picture::new(image)))
    }

    /// The place of a web page, without a browser in it: it only shows its address. To browse, use
    /// [`Widget::web_view_with`].
    pub fn web_view(url: impl Into<String>) -> Widget {
        Widget::new(Kind::Web(Web::new(url.into())))
    }

    /// A web page at `url`, shown and used through `surface`. It takes the focus; what the surface has no
    /// use for moves it on. [`Ui::text`](crate::Ui::text) reads the address,
    /// [`Ui::set_text`](crate::Ui::set_text) goes to another one, and
    /// [`UiEvent::Change`](crate::UiEvent::Change) says that the address changed by itself or by what the
    /// user did.
    pub fn web_view_with(url: impl Into<String>, surface: Box<dyn WebSurface>) -> Widget {
        Widget::new(Kind::Web(Web::with(url.into(), surface)))
    }

    /// Adds a child.
    pub fn child(mut self, child: Widget) -> Widget {
        self.children.push(child);
        self
    }

    /// Adds children.
    pub fn children(mut self, children: impl IntoIterator<Item = Widget>) -> Widget {
        self.children.extend(children);
        self
    }

    /// Adds a page to [`Widget::tabs`].
    pub fn tab(mut self, title: impl Into<String>, mut page: Widget) -> Widget {
        if let Kind::Tabs { titles, .. } = &mut self.props.kind {
            let title = title.into();
            page.props.tab_title.clone_from(&title);
            titles.push(title);
            self.children.push(page);
        }
        self
    }

    /// The name it can be found by.
    pub fn name(mut self, name: impl Into<String>) -> Widget {
        self.props.name = Some(name.into());
        self
    }

    /// Width in cells, or a [`Size`].
    pub fn width(mut self, width: impl Into<Size>) -> Widget {
        self.props.layout.width = width.into();
        self
    }

    /// Height in cells, or a [`Size`].
    pub fn height(mut self, height: impl Into<Size>) -> Widget {
        self.props.layout.height = height.into();
        self
    }

    /// Smallest width.
    pub fn min_width(mut self, width: impl Into<Size>) -> Widget {
        self.props.layout.min_width = width.into();
        self
    }

    /// Smallest height.
    pub fn min_height(mut self, height: impl Into<Size>) -> Widget {
        self.props.layout.min_height = height.into();
        self
    }

    /// Largest width.
    pub fn max_width(mut self, width: impl Into<Size>) -> Widget {
        self.props.layout.max_width = width.into();
        self
    }

    /// Largest height.
    pub fn max_height(mut self, height: impl Into<Size>) -> Widget {
        self.props.layout.max_height = height.into();
        self
    }

    /// Share of the free space it takes.
    pub fn grow(mut self, grow: f32) -> Widget {
        self.props.layout.grow = grow;
        self
    }

    /// Room around the children.
    pub fn padding(mut self, padding: impl Into<Edges>) -> Widget {
        self.props.layout.padding = Some(padding.into());
        self
    }

    /// Room outside.
    pub fn margin(mut self, margin: impl Into<Edges>) -> Widget {
        self.props.layout.margin = margin.into();
        self
    }

    /// Cells between children.
    pub fn gap(mut self, gap: u16) -> Widget {
        self.props.layout.gap = gap;
        self
    }

    /// Where the children go across the container.
    pub fn align(mut self, align: Align) -> Widget {
        self.props.layout.align = Some(align);
        self
    }

    /// Where the children go along the container.
    pub fn justify(mut self, justify: Align) -> Widget {
        self.props.layout.justify = Some(justify);
        self
    }

    /// Where this widget goes across its container.
    pub fn align_self(mut self, align: Align) -> Widget {
        self.props.layout.align_self = Some(align);
        self
    }

    /// The lines around a panel, dialog or menu.
    pub fn border(mut self, border: Border) -> Widget {
        self.props.border = Some(border);
        self
    }

    /// Whether a panel, dialog or menu casts a shadow (when the theme has them).
    pub fn shadow(mut self, shadow: bool) -> Widget {
        self.props.shadow = shadow;
        self
    }

    /// Color of its text.
    pub fn color(mut self, color: Color) -> Widget {
        self.props.color = Some(color);
        self
    }

    /// Color behind it.
    pub fn background(mut self, color: Color) -> Widget {
        self.props.background = Some(color);
        self
    }

    /// Where the text of a label goes in its width.
    pub fn text_align(mut self, align: Align) -> Widget {
        self.props.text_align = align;
        self
    }

    /// Whether it is shown.
    pub fn visible(mut self, visible: bool) -> Widget {
        self.props.visible = visible;
        self
    }

    /// Whether it can be used.
    pub fn enabled(mut self, enabled: bool) -> Widget {
        self.props.enabled = enabled;
        self
    }

    /// Keys that press this button or tick this box from anywhere, such as `"ctrl+s"`. Keys that
    /// [`Shortcut::parse`](crate::Shortcut::parse) does not know do nothing.
    pub fn shortcut(mut self, keys: impl Into<String>) -> Widget {
        self.props.shortcut = Some(keys.into());
        self
    }

    /// Grey text of an empty field.
    pub fn placeholder(mut self, text: impl Into<String>) -> Widget {
        if let Kind::Input { placeholder, .. } | Kind::Area { placeholder, .. } =
            &mut self.props.kind
        {
            *placeholder = text.into();
        }
        self
    }

    /// Shows dots instead of what is written in a [`Widget::text_input`].
    pub fn password(mut self) -> Widget {
        if let Kind::Input { password, .. } = &mut self.props.kind {
            *password = true;
        }
        self
    }

    /// Whether a label or text area continues long lines below (they do unless told otherwise).
    pub fn wrap(mut self, on: bool) -> Widget {
        if let Kind::Label { wrap, .. } | Kind::Area { wrap, .. } = &mut self.props.kind {
            *wrap = on;
        }
        self
    }

    /// Makes Tab indent in a [`Widget::text_area`] instead of moving the focus, as in a code editor.
    /// Shift+Tab still leaves it.
    pub fn tab_indents(mut self, on: bool) -> Widget {
        if let Kind::Area { tab_indents, .. } = &mut self.props.kind {
            *tab_indents = on;
        }
        self
    }

    /// How much one key press moves a slider.
    pub fn step(mut self, step: f64) -> Widget {
        if let Kind::Slider(range) = &mut self.props.kind
            && step.is_finite()
            && step >= 0.0
        {
            range.step = step;
            let value = range.value;
            range.set(value);
        }
        self
    }
}
