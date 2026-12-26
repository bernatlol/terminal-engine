"""`te.ui` (`docs/API.md` §10): the widgets, which are nodes, and `shortcut`, `theme` and
`auto_focus`."""

import sys
import types

from . import _core
from ._bind import bind
from ._nodes import NODE, Node, handle, init, name_unnamed
from ._runtime import ReadOnly, overrides

__all__ = [
    "Button",
    "Checkbox",
    "Dialog",
    "Grid",
    "HBox",
    "ImageView",
    "Label",
    "List",
    "Menu",
    "Panel",
    "ProgressBar",
    "ScrollView",
    "Slider",
    "Table",
    "Tabs",
    "TextArea",
    "TextInput",
    "VBox",
    "WebView",
    "remove_shortcut",
    "shortcut",
]

_COMMON = (
    "enabled",
    "grow",
    "width",
    "height",
    "min_width",
    "min_height",
    "max_width",
    "max_height",
    "padding",
    "margin",
    "gap",
    "align",
    "justify",
    "align_self",
    "color",
    "background",
    "border",
    "shadow",
)

_CALLBACKS = ("on_click", "on_change", "on_submit", "on_select", "on_activate", "on_close")


def _value(name, settable=True):
    def get(self):
        return _core.ui_get(self._te_node, name)

    if not settable:
        return ReadOnly(get)
    return property(get, lambda self, value: _core.ui_set(self._te_node, name, value))


def _nothing(*args, **kwargs):
    """What `super().on_click()` finds in the class of a widget."""


def _called(name):
    def get(self):
        # The property is only reached past a definition of the program through `super()`: what
        # the widget keeps is that very definition, and giving it back would call itself.
        if overrides(self, name):
            return _nothing
        return _core.get_callback(self._te_node, name)

    def put(self, value):
        _core.set_callback(self._te_node, self, name, value)

    return property(get, put)


def _adopt(widget, name):
    """A method that the class of the program defines, or a function assigned over one, is what
    the widget calls."""
    _core.set_callback(widget._te_node, widget, name, getattr(widget, name))


class _Widget(Node):
    """What every widget has."""

    _te_builtin = True
    _te_widget = True
    _te_positional = ()
    _te_own = ()
    _te_holds = False

    def __init__(self, /, *args, **kwargs):
        children = kwargs.pop("children", None) if self._te_holds else None
        if children is not None:
            children = list(children)
        init(self, args, kwargs, self._te_positional, NODE + _COMMON + self._te_own)
        for child in children or ():
            self.add(child)
        for name in _core.widget_callbacks(self._te_node):
            if overrides(self, name):
                _adopt(self, name)

    def __setattr__(self, name, value):
        Node.__setattr__(self, name, value)
        if (
            name in _CALLBACKS
            and name in _core.widget_callbacks(self._te_node)
            and overrides(self, name)
        ):
            _adopt(self, name)

    def focus(self, /, *args, **kwargs):
        _core.node_do(self._te_node, "focus", *args, **kwargs)

    enabled = _value("enabled")
    focused = _value("focused", settable=False)
    grow = _value("grow")
    width = _value("width")
    height = _value("height")
    min_width = _value("min_width")
    min_height = _value("min_height")
    max_width = _value("max_width")
    max_height = _value("max_height")
    padding = _value("padding")
    margin = _value("margin")
    gap = _value("gap")
    align = _value("align")
    justify = _value("justify")
    align_self = _value("align_self")
    color = _value("color")
    background = _value("background")
    border = _value("border")
    shadow = _value("shadow")


class Panel(_Widget):
    _te_builtin = True
    _te_class = "Panel"
    _te_positional = ("title",)
    _te_own = ("title",)
    _te_holds = True
    title = _value("title")


class VBox(_Widget):
    _te_builtin = True
    _te_class = "VBox"
    _te_holds = True


class HBox(_Widget):
    _te_builtin = True
    _te_class = "HBox"
    _te_holds = True


class Grid(_Widget):
    _te_builtin = True
    _te_class = "Grid"
    _te_positional = ("columns",)
    _te_own = ("columns",)
    _te_holds = True
    columns = _value("columns")


class Label(_Widget):
    _te_builtin = True
    _te_class = "Label"
    _te_positional = ("text",)
    _te_own = ("text", "wrap", "text_align")
    text = _value("text")
    wrap = _value("wrap")
    text_align = _value("text_align")


class Button(_Widget):
    _te_builtin = True
    _te_class = "Button"
    _te_positional = ("text",)
    _te_own = ("text", "shortcut", "on_click")
    text = _value("text")
    shortcut = _value("shortcut")
    on_click = _called("on_click")


class TextInput(_Widget):
    _te_builtin = True
    _te_class = "TextInput"
    _te_positional = ("value",)
    _te_own = ("value", "text", "placeholder", "password", "on_change", "on_submit")
    value = _value("value")
    text = _value("text")
    placeholder = _value("placeholder")
    password = _value("password")
    on_change = _called("on_change")
    on_submit = _called("on_submit")


class TextArea(_Widget):
    _te_builtin = True
    _te_class = "TextArea"
    _te_positional = ("value",)
    _te_own = ("value", "text", "placeholder", "wrap", "tab_indents", "on_change")
    value = _value("value")
    text = _value("text")
    placeholder = _value("placeholder")
    wrap = _value("wrap")
    tab_indents = _value("tab_indents")
    on_change = _called("on_change")


class Checkbox(_Widget):
    _te_builtin = True
    _te_class = "Checkbox"
    _te_positional = ("text",)
    _te_own = ("text", "checked", "value", "shortcut", "on_change")
    text = _value("text")
    checked = _value("checked")
    value = _value("value")
    shortcut = _value("shortcut")
    on_change = _called("on_change")


class Slider(_Widget):
    _te_builtin = True
    _te_class = "Slider"
    _te_positional = ("min", "max")
    _te_own = ("min", "max", "value", "step", "on_change")

    def __init__(self, /, *args, **kwargs):
        # A slider made with its ends the wrong way round would not move, so it is refused. Ends
        # that are not numbers are left to the properties to refuse.
        def end(at, name, otherwise):
            given = args[at] if at < len(args) else kwargs.get(name)
            return float(given) if type(given) in (int, float) else otherwise

        low, high = end(0, "min", 0.0), end(1, "max", 100.0)
        if high < low:
            number = "{:.0f}".format
            low, high = (number(n) if n == int(n) else str(n) for n in (low, high))
            raise ValueError(
                f"ui.Slider: max must not be less than min, and min is {low} and max is {high}"
            )
        super().__init__(*args, **kwargs)

    min = _value("min")
    max = _value("max")
    value = _value("value")
    step = _value("step")
    on_change = _called("on_change")


class ProgressBar(_Widget):
    _te_builtin = True
    _te_class = "ProgressBar"
    _te_positional = ("value",)
    _te_own = ("value",)
    value = _value("value")


class List(_Widget):
    _te_builtin = True
    _te_class = "List"
    _te_positional = ("items",)
    _te_own = ("items", "selected", "value", "on_select", "on_activate")
    items = _value("items")
    selected = _value("selected")
    value = _value("value")
    on_select = _called("on_select")
    on_activate = _called("on_activate")


class Table(_Widget):
    _te_builtin = True
    _te_class = "Table"
    _te_positional = ("columns", "rows")
    _te_own = ("columns", "rows", "selected", "value", "on_select", "on_activate")
    columns = _value("columns")
    rows = _value("rows")
    selected = _value("selected")
    value = _value("value")
    on_select = _called("on_select")
    on_activate = _called("on_activate")


class Tabs(_Widget):
    _te_builtin = True
    _te_class = "Tabs"
    _te_own = ("selected", "value", "on_change")
    _te_holds = True
    selected = _value("selected")
    value = _value("value")
    on_change = _called("on_change")

    def add_tab(self, /, *args, **kwargs):
        title, page = bind(args, kwargs, "Tabs.add_tab", ("title", "widget"), 2)
        if not isinstance(title, str):
            raise TypeError(f"Tabs.add_tab: title must be a str, not {type(title).__name__}")
        node = handle(page, "Tabs.add_tab: widget")
        name_unnamed(page)
        _core.add_tab(self._te_node, self, title, node, page)
        return page


class ScrollView(_Widget):
    _te_builtin = True
    _te_class = "ScrollView"
    _te_holds = True


class ImageView(_Widget):
    _te_builtin = True
    _te_class = "ImageView"
    _te_positional = ("image",)
    _te_own = ("image",)

    @property
    def image(self):
        return _core.view_image(self._te_node)

    @image.setter
    def image(self, value):
        _core.set_view_image(self._te_node, value)
        self.__dict__["_te_image"] = value


class Dialog(_Widget):
    _te_builtin = True
    _te_class = "Dialog"
    _te_positional = ("title",)
    _te_own = ("title", "on_close")
    _te_holds = True
    title = _value("title")
    on_close = _called("on_close")


class Menu(_Widget):
    _te_builtin = True
    _te_class = "Menu"
    _te_positional = ("items",)
    _te_own = ("items", "selected", "value", "on_activate", "on_close")
    items = _value("items")
    selected = _value("selected")
    value = _value("value")
    on_activate = _called("on_activate")
    on_close = _called("on_close")


class WebView(_Widget):
    _te_builtin = True
    _te_class = "WebView"
    _te_positional = ("url",)
    _te_own = ("url", "on_change")
    url = _value("url")
    loading = _value("loading", settable=False)
    on_change = _called("on_change")


shortcut = _core.shortcut
remove_shortcut = _core.remove_shortcut


class _Interface(types.ModuleType):
    """The module itself, so that assigning `ui.theme` reaches the engine."""

    @property
    def theme(self):
        return _core.theme()

    @theme.setter
    def theme(self, value):
        _core.set_theme(value)

    @property
    def auto_focus(self):
        return _core.auto_focus()

    @auto_focus.setter
    def auto_focus(self, value):
        _core.set_auto_focus(value)


sys.modules[__name__].__class__ = _Interface
