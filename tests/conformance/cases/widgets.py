# Every widget with its properties as it is made, what setting them takes, and the errors.
import te
from te import color, ui

common = ("enabled focused grow width height min_width min_height max_width max_height padding "
          "margin gap align justify align_self color background border shadow")


def check(call):
    try:
        print(type(call()).__name__)
    except (AttributeError, IndexError, PermissionError, TypeError, ValueError) as e:
        print(type(e).__name__ + ":", e)


def show(widget, names):
    print(type(widget).__name__, widget.name, end=" ")
    for name in names.split():
        value = getattr(widget, name)
        if name == "image" and value is not None:
            value = type(value).__name__
        if callable(value):
            value = "callable"
        print(f"{name}={value!r}", end=" ")
    print()


show(ui.Panel(), common + " title")
show(ui.VBox(), "gap children")
show(ui.HBox(), "gap")
show(ui.Grid(), "columns")
show(ui.Grid(3), "columns")
show(ui.Label(), "text wrap text_align")
show(ui.Button(), "text shortcut on_click")
show(ui.TextInput(), "value text placeholder password on_change on_submit")
show(ui.TextArea(), "value text placeholder wrap on_change")
show(ui.Checkbox(), "text checked value shortcut on_change")
show(ui.Slider(), "min max value step on_change")
show(ui.ProgressBar(), "value")
show(ui.List(), "items selected value on_select on_activate")
show(ui.Table(), "columns rows selected value on_select on_activate")
show(ui.Tabs(), "selected value on_change")
show(ui.ScrollView(), "enabled")
show(ui.ImageView(), "image")
show(ui.Dialog(), "title on_close visible")
show(ui.Menu(), "items selected value on_activate on_close")

menu = ui.Menu([("Open", "ctrl+o"), "Quit"], selected=1, on_close=te.quit)
print(menu.items, menu.selected, menu.value, menu.on_close is te.quit)
table = ui.Table(("a", "b"), (("1", "2"), ["3", "4"]))
print(table.columns, table.rows)
box = ui.VBox(padding=(1, 2, 3, 4), margin=(1, 2), width="50%", height=7, grow=2.5,
              color=color("red"), background=None, shadow=True, enabled=False, name="box")
show(box, common)
picture = te.Image.new(2, 2, te.RED)
view = ui.ImageView(picture)
print(view.image is picture)
tabs = ui.Tabs()
page = tabs.add_tab("One", ui.Label("x"))
print(page.name, len(tabs.children), page.parent is tabs)
log = []
button = ui.Button("b", on_click=log.append)
print(button.on_click == log.append)
button.on_click = None
print(button.on_click)
ui.shortcut("ctrl+k", print)
ui.remove_shortcut("ctrl+k")
print(ui.theme, ui.auto_focus)
ui.auto_focus = 0
ui.theme = "mono"
print(ui.theme, ui.auto_focus)

for wrong in [
    lambda: ui.Panel(1),
    lambda: ui.Panel("a", "b"),
    lambda: ui.Panel(children=3),
    lambda: ui.Panel(children=[3]),
    lambda: ui.Label(children=[]),
    lambda: ui.Button(on_click=1),
    lambda: ui.Button(colour=1),
    lambda: ui.Slider(value="x"),
    lambda: ui.Slider(5, 1),
    lambda: ui.Slider(step=-1),
    lambda: ui.VBox(shadow=1),
    lambda: ui.VBox(enabled=0),
    lambda: ui.Grid(0),
    lambda: ui.Grid("two"),
    lambda: ui.TextInput(3),
    lambda: ui.Checkbox(checked="yes"),
    lambda: ui.ProgressBar(2),
    lambda: ui.ImageView(3),
    lambda: ui.List(items=3),
    lambda: ui.Table(rows=3),
    lambda: ui.VBox(padding=(1, 2, 3, 4, 5)),
    lambda: ui.VBox(padding="1"),
    lambda: ui.VBox(width=1.5),
    lambda: ui.VBox(color="red"),
    lambda: ui.VBox().focus(1),
    lambda: ui.shortcut("ctrl+k", 3),
    lambda: ui.shortcut(3, print),
    lambda: ui.remove_shortcut(3),
    lambda: setattr(ui, "theme", "pink"),
    lambda: setattr(ui, "theme", 1),
    lambda: tabs.add_tab(1, ui.Label()),
    lambda: tabs.add_tab("x"),
    lambda: tabs.add_tab("x", 3),
    lambda: ui.WebView(network=True),
]:
    check(wrong)
