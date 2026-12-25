#!/usr/bin/env python3
"""Writes the type stubs of the package: `python/te/__init__.pyi` and one file per submodule.

    python engine/crates/te-py/stubgen.py [--check]

The names, their parameters, their results and the sentence of each come from the reference of `te`
(`tern-lsp/src/reference.txt`), which `tern doc` and the editors read and whose tests compare it
with the engine. Only the types of the parameters are written here. It needs the package installed
(`pip install` of the wheel), and stops if a name of the reference is not in it. `--check` writes
nothing and fails if the files are not what it would write.
"""

import re
import sys
from pathlib import Path

import te
import te.ui

HERE = Path(__file__).resolve().parent
REFERENCE = HERE.parent / "tern-lsp" / "src" / "reference.txt"
OUT = HERE / "python" / "te"

VECTOR = "vec2 | vec3 | vec4"
POINT = "vec2 | tuple[float, float] | list[float]"

# The type of a parameter, by its name; `function.name` where one name means two things. What is not
# here has no annotation.
TYPES = {
    **dict.fromkeys(
        "x y z w h x0 y0 x1 y1 x2 y2 r rx ry col row a b d t dt rot alpha edge0 edge1 value low "
        "high target step v lacunarity gain near far aspect fov_y freq dur volume pitch pan fade "
        "smooth amount radius max_dist".split(),
        "float",
    ),
    **dict.fromkeys(
        "scale index cx cy octaves seg mask frame_w frame_h fps fixed_hz n cols rows".split(), "int"
    ),
    **dict.fromkeys(
        "s text title mode colors key k neg pos action ease name path font g p url style ch "
        "wave prop group host keys".split(),
        "str",
    ),
    **dict.fromkeys("bold italic underline blink flip_x flip_y aa fill on".split(), "bool"),
    **dict.fromkeys("c fg bg emissive".split(), "color"),
    "Mesh.cube.s": "float",
    "Mesh.plane.s": "float",
    "te.action_down.a": "str",
    "te.action_pressed.a": "str",
    "te.action_released.a": "str",
    "te.save.obj": "object",
    "te.run.update": "Callable[[float], object] | None",
    "te.run.draw": "Callable[[], object] | None",
    "te.run.size": "tuple[int, int] | None",
    "te.run.headless": "bool",
    "te.App.headless": "bool",
    "te.on_resize.fn": "Callable[[int, int], object] | None",
    "Signal.connect.fn": "Callable[..., object]",
    "Signal.disconnect.fn": "Callable[..., object]",
    "te.until.fn": "Callable[[], object]",
    "te.after.fn": "Callable[[], object]",
    "te.every.fn": "Callable[[], object]",
    "te.ui.shortcut.fn": "Callable[[], object]",
    "te.bind.keys": "str | Iterable[str]",
    "te.spawn.coro": "Coroutine[Any, Any, object]",
    "te.tween.to": f"float | color | {VECTOR}",
    "te.tween.obj": "object",
    "te.poly.points": f"Iterable[{POINT}]",
    "te.image.img": "Image | media.Video",
    "te.image.src": "RectValue | tuple[float, float, float, float] | None",
    "te.sprite.src": "RectValue | tuple[float, float, float, float] | None",
    "te.sprite.sheet": "SpriteSheet",
    "te.SpriteSheet.img": "Image",
    # Where a name that means something else elsewhere is a number.
    "te.after.s": "float",
    "te.every.s": "float",
    "te.wait.s": "float",
    "Video.seek.s": "float",
    "te.remap.c": "float",
    "te.Material.color": "color | None",
    "te.Material.texture": "Image | None",
    "te.Material.shading": "str | None",
    "te.color.r": "int | str",
    "te.color.g": "int",
    "te.color.b": "int",
    "te.color.a": "int",
    "te.mouse.down.b": "str",
    "te.mouse.pressed.b": "str",
    "te.mouse.released.b": "str",
    "Gamepad.down.btn": "str",
    "Gamepad.axis.name": "str",
    "te.screen.set_mode.m": "str",
    "te.ease.t": "float",
    "te.save.key": "str",
    "te.load.key": "str",
    "te.debug.watch.value": "object",
    "te.debug.log.args": "object",
    "Signal.emit.args": "object",
    "te.debug.draw_line3d.a": "vec3",
    "te.debug.draw_line3d.b": "vec3",
    "te.debug.draw_line3d.c": "color",
    "te.fs.write_text.s": "str",
    "te.Image.load.path": "str",
    "Image.new.c": "color",
    "rect.contains.p": POINT,
    "rect.intersects.r": "RectValue | tuple[float, float, float, float]",
    "color.lerp.o": "color",
    "quat.slerp.o": "quat",
    "vec3.cross.o": "vec3",
    "vec2.dot.o": "vec2",
    "vec3.dot.o": "vec3",
    "vec4.dot.o": "vec4",
    "vec2.distance.o": "vec2",
    "vec3.distance.o": "vec3",
    "vec4.distance.o": "vec4",
    "vec2.lerp.o": "vec2",
    "vec3.lerp.o": "vec3",
    "vec4.lerp.o": "vec4",
    "quat.look_at.dir": "vec3",
    "quat.look_at.up": "vec3 | None",
    "mat4.translation.v": "vec3",
    "mat4.rotation.q": "quat",
    "te.vec2.x": "float | vec2",
    "te.vec3.x": "float | vec3",
    "te.vec4.x": "float | vec4",
    "te.Node.name": "str | None",
    "Node.add.n": "_N",
    "Node.remove.n": "Node",
    "Node.find_all.type": "type[_N]",
    "Node.input.ev": "Event",
    "Node3D.look_at.target": "vec3",
    "Camera2D.follow.node": "Node | None",
    "TileMap.set.id": "int | None",
    "GridMap.set.value": "int",
    "GridMap.slide.from": "vec3",
    "GridMap.slide.move": "vec3",
    "te.GridMap.cells": "Iterable[str] | Iterable[Iterable[int]]",
    "te.GridMap.walls": "Iterable[color | Image] | None",
    "te.GridMap.floor": "color | Image | None",
    "te.GridMap.ceiling": "color | Image | None",
    "te.GridMap.name": "str | None",
    "te.synth.Voice.adsr": "tuple[float, float, float, float] | None",
    "te.shapes.Box.size": "vec3",
    "te.physics.raycast.origin": "vec2 | vec3",
    "te.physics.raycast.dir": "vec2 | vec3",
    "te.physics.raycast.mask": "int | None",
    "te.physics.raycast.max_dist": "float | None",
    "te.physics.raycast.exclude": "Node | None",
    "te.physics.overlap.shape": "Shape",
    "te.physics.overlap.at": "vec2 | vec3",
    "te.physics.overlap.mask": "int | None",
    "te.physics.overlap.exclude": "Node | None",
    "Mesh.from_arrays.vertices": "Iterable[vec3]",
    "Mesh.from_arrays.indices": "Iterable[int]",
    "Mesh.from_arrays.uvs": "Iterable[vec2] | None",
    "Mesh.from_arrays.normals": "Iterable[vec3] | None",
    "Mesh.from_arrays.colors": "Iterable[color] | None",
    "Mesh.sphere.seg": "int",
    "te.ui.TextInput.value": "str",
    "te.ui.TextArea.value": "str",
    "Image.new.w": "int",
    "Image.new.h": "int",
    "te.ui.Slider.min": "float",
    "te.ui.Slider.max": "float",
    "te.ui.ImageView.image": "Image | None",
    "ui.Tabs.add_tab.widget": "_N",
}

# Results that the reference leaves out or writes for a reader: by name.
RESULTS = {
    "te.wait": "Awaitable[None]",
    "te.next_frame": "Awaitable[None]",
    "te.until": "Awaitable[None]",
    "te.load": "Any",
    "Video.duration": "float | None",
    "te.mouse.capture": "bool",
    "te.gamepads": "list[Gamepad]",
    "te.get_group": "list[Node]",
    "te.screen.palette": "list[color] | None",
    "te.caps.glyphs": "dict[str, bool | None]",
    "te.fs.list": "builtins.list[str]",
    "te.physics.overlap": "list[Node]",
    "te.physics.raycast": "Hit | None",
    "Node.parent": "Node | None",
    "Node.children": "list[Node]",
    "Node.add": "_N",
    "Node.find": "Any",
    "Node.find_all": "list[_N]",
    "Sprite.image": "Image | SpriteSheet | None",
    "AnimatedSprite.animations": "dict[str, tuple[SpriteSheet, list[int], float]]",
    "Label.bg": "color | None",
    "Label.pixel_font": "bool | str",
    "TileMap.tileset": "SpriteSheet | None",
    "TileMap.get": "int | None",
    "TileMap.solid_ids": "list[int]",
    "Particles.color_ramp": "list[color]",
    "AudioSource.sound": "Sound | None",
    "MeshInstance.mesh": "Mesh | None",
    "MeshInstance.material": "Material | None",
    "Billboard.texture": "Image | None",
    "Material.texture": "Image | None",
    "Environment.sky": "color | tuple[color, color, color] | tuple[Image, ...] | None",
    "Environment.fog": "dict[str, color | float] | None",
    "Area.shape": "Shape | None",
    "Area3D.shape": "Shape | None",
    "Body.shape": "Shape | None",
    "Body3D.shape": "Shape | None",
    "Hit.point": "Any",
    "Hit.normal": "Any",
    "Event.key": "str | None",
    "Event.pressed": "bool | None",
    "Event.x": "float | None",
    "Event.y": "float | None",
    "Event.col": "int | None",
    "Event.row": "int | None",
    "Event.button": "str | None",
    "Event.wheel": "int | None",
    "Event.text": "str | None",
    "ui.ImageView.image": "Image | None",
    "ui.List.items": "list[Any]",
    "ui.Menu.items": "list[Any]",
    "ui.Table.columns": "list[str]",
    "ui.Table.rows": "list[list[str]]",
    "ui.List.selected": "int | None",
    "ui.List.value": "int | None",
    "ui.Table.selected": "int | None",
    "ui.Table.value": "int | None",
    "ui.Widget.width": "int | str | None",
    "ui.Widget.height": "int | str | None",
    "ui.Widget.min_width": "int | str | None",
    "ui.Widget.min_height": "int | str | None",
    "ui.Widget.max_width": "int | str | None",
    "ui.Widget.max_height": "int | str | None",
    "ui.Widget.padding": "int | tuple[int, ...] | None",
    "ui.Widget.margin": "int | tuple[int, ...] | None",
    "ui.Widget.align": "str | None",
    "ui.Widget.justify": "str | None",
    "ui.Widget.align_self": "str | None",
    "ui.Widget.color": "color | None",
    "ui.Widget.background": "color | None",
    "ui.Widget.border": "str | None",
    "ui.Button.shortcut": "str | None",
    "ui.Checkbox.shortcut": "str | None",
}
# What the reference writes as a method and is a function that a widget keeps.
CALLBACKS = {
    "on_click": "Callable[[], object] | None",
    "on_change": "Callable[[Any], object] | None",
    "on_submit": "Callable[[str], object] | None",
    "on_select": "Callable[[int], object] | None",
    "on_activate": "Callable[[int], object] | None",
    "on_close": "Callable[[], object] | None",
}
READ_ONLY = set(
    "quat.x quat.y quat.z quat.w color.r color.g color.b color.a color.rgb rect.x rect.y rect.w "
    "rect.h Ray.origin Ray.direction Image.width Image.height Node.parent Node.children "
    "Node.is_inside_tree on_floor on_wall on_ceiling Event.type Event.key Event.pressed Event.x "
    "Event.y Event.col Event.row Event.button Event.wheel Event.text App.root Task.done Tween.done "
    "ui.Widget.focused ui.WebView.loading te.screen.width te.screen.height te.screen.cols "
    "te.screen.rows te.screen.mode te.screen.pixel_aspect te.caps.sixel te.caps.kitty "
    "te.caps.truecolor te.caps.key_release te.caps.glyphs te.mouse.x te.mouse.y te.mouse.col "
    "te.mouse.row te.mouse.dx te.mouse.dy te.mouse.wheel Video.width Video.height "
    "Video.playing Video.position Video.duration Video.ended".split()
)

# Objects of `te` with members of their own, and the class the stubs give each.
OBJECTS = {
    "te.screen": "Screen",
    "te.caps": "Caps",
    "te.mouse": "Mouse",
    "te.clipboard": "Clipboard",
    "te.music": "Music",
}
SUBMODULES = ("shapes", "physics", "synth", "audio", "fs", "debug", "net", "web", "media", "ui")

# Classes that `te` hands out and does not name: for annotations only.
UNNAMED = {
    "Event", "TimerHandle", "Task", "Tween", "Ray", "rect", "Voice", "Bus",
}
# What the stubs call them, and the base of the vectors: with a `_`, so that a type checker does not
# accept `te.Event` and the like, which are not there when the program runs.
TYPE_ONLY = {
    "Event": "_Event",
    "TimerHandle": "_TimerHandle",
    "Task": "_Task",
    "Tween": "_Tween",
    "Ray": "_Ray",
    "RectValue": "_Rect",
    "Voice": "_Voice",
    "Bus": "_Bus",
    "vector": "_Vector",
}

_ARITHMETIC = [
    f"    def __{name}__(self, other: {VECTOR} | float) -> Self: ..."
    for name in (
        "add", "radd", "sub", "rsub", "mul", "rmul", "truediv", "rtruediv",
        "iadd", "isub", "imul", "itruediv",
    )
]
# What a class can do that is not a name, which the reference does not list.
OPERATORS = {
    "vector": _ARITHMETIC
    + [
        "    def __neg__(self) -> Self: ...",
        "    def __pos__(self) -> Self: ...",
        "    def __len__(self) -> int: ...",
        "    def __getitem__(self, index: int) -> float: ...",
        "    def __setitem__(self, index: int, value: float) -> None: ...",
        "    # The swizzles, such as `v.xy` and `v.xz`.",
        "    def __getattr__(self, name: str) -> Any: ...",
    ],
    "quat": [
        "    def __mul__(self, other: Any) -> Any: ...",
        "    def __matmul__(self, other: Any) -> Any: ...",
    ],
    "mat4": ["    def __matmul__(self, other: Any) -> Any: ..."],
    "Ray": [
        "    def __len__(self) -> int: ...",
        "    def __getitem__(self, index: int) -> vec3: ...",
    ],
    "Tween": ["    def __await__(self) -> Generator[Any, Any, None]: ..."],
    "Signal": ["    def __await__(self) -> Generator[Any, Any, Any]: ..."],
}


class Entry:
    def __init__(self, kind, name, params, base, result, static, doc):
        self.kind, self.name, self.params = kind, name, params
        self.base, self.result, self.static, self.doc = base, result, static, doc
        self.owner, _, self.member = name.rpartition(".")


def reference():
    """The entries of the reference, as `tern-lsp` reads them."""
    entries = []
    for line in REFERENCE.read_text("utf-8").splitlines():
        if not line or line.startswith(("#", "section ")) or " :: " not in line:
            continue
        head, doc = line.split(" :: ", 1)
        kind = static = None
        for prefix in ("module ", "class ", "static "):
            if head.startswith(prefix):
                head = head[len(prefix) :]
                if prefix == "static ":
                    static = True
                else:
                    kind = prefix.strip()
        found = re.match(r"([\w.]+)(\(.*\))?(.*)$", head)
        name, params, rest = found.group(1), found.group(2), found.group(3).strip()
        entries.append(
            Entry(
                kind or ("function" if params is not None else "value"),
                name,
                None if params is None else params[1:-1],
                rest[2:] if rest.startswith("< ") else None,
                rest[3:] if rest.startswith("-> ") else None,
                bool(static),
                doc,
            )
        )
    return entries


def split(params):
    """The parameters of a declaration, minding the commas inside brackets."""
    parts, depth, start = [], 0, 0
    for at, char in enumerate(params):
        depth += char in "([{"
        depth -= char in ")]}"
        if char == "," and not depth:
            parts.append(params[start:at])
            start = at + 1
    parts.append(params[start:])
    return [part.strip() for part in parts if part.strip()]


def parameters(key, params):
    """The parameters of the function `key` with their types."""
    out = []
    for part in split(params or ""):
        name, equals, default = part.partition("=")
        if name == "**properties":
            out.append("**properties: Any")
            continue
        stars = name[: len(name) - len(name.lstrip("*"))]
        name = name.lstrip("*")
        if not name:
            out.append("*")
            continue
        # A default that is not a plain literal is left to the engine.
        if not re.fullmatch(r"-?[\d.]+|True|False|None|\"[^\"]*\"", default):
            default = "..."
        kind = TYPES.get(f"{key}.{name}", TYPES.get(name))
        if key in ("te.Node", "te.ui.Grid") and name in ("name", "columns"):
            kind = TYPES.get(f"{key}.{name}", "int")
        # `from` is a word of Python: it cannot be passed by name.
        name = "from_" if name == "from" else name
        if kind and default == "None" and "None" not in kind:
            kind = f"{kind} | None"
        text = stars + name + (f": {kind}" if kind else "")
        if equals:
            text += f" = {default}" if kind else f"={default}"
        out.append(text)
    return ", ".join(out)


def result_type(key, written, otherwise):
    if key in RESULTS:
        return RESULTS[key]
    if written is None:
        return otherwise
    written = written.removeprefix("te.")
    return {"rect": "RectValue", "list": "list[Any]", "dict": "dict[str, Any]"}.get(written, written)


def doc_line(doc, indent):
    return f'{indent}"""{doc.replace(chr(92), chr(92) * 2)}"""'


def planned(entry):
    return "Not built yet" in entry.doc


def function(entry, key, indent="", method=False, result=None):
    text = parameters(key, entry.params)
    if method and not entry.static:
        text = f"self, {text}" if text else "self"
    head = f"{indent}def {entry.member or entry.name}({text})"
    lines = [f"{indent}@staticmethod"] if entry.static else []
    if result is None:
        result = "NoReturn" if planned(entry) else result_type(key, entry.result, "None")
    lines.append(f"{head} -> {result}:")
    lines.append(doc_line(entry.doc, indent + "    "))
    return lines


def attribute(entry, key, indent=""):
    kind = result_type(key, entry.result, "Any")
    if key in READ_ONLY or entry.member in READ_ONLY:
        return [
            f"{indent}@property",
            f"{indent}def {entry.member}(self) -> {kind}:",
            doc_line(entry.doc, indent + "    "),
        ]
    return [f"{indent}{entry.member}: {kind}", doc_line(entry.doc, indent)]


def klass(name, entry, members, base=None, unnamed=False, final=False):
    """One class with the members that the reference gives it."""
    out = []
    if unnamed:
        out.append("@type_check_only")
    if final:
        out.append("@final")
    out.append(f"class {name}({base}):" if base else f"class {name}:")
    if entry is not None:
        out.append(doc_line(entry.doc, "    "))
    if entry is not None and entry.params is not None:
        key = entry.name
        text = parameters(key, entry.params)
        if name in ("Panel", "VBox", "HBox", "Grid", "Tabs", "ScrollView", "Dialog"):
            text = text.replace("**properties", "children: Iterable[Node] = ..., **properties")
            if "*, " not in text:
                text = text.replace("children:", "*, children:")
        out.append(f"    def __init__(self, {text}) -> None: ..." if text
                   else "    def __init__(self) -> None: ...")
    for member in members:
        key = member.name
        if member.member in CALLBACKS and member.params is not None and name not in ("Node",):
            out.append(f"    {member.member}: {CALLBACKS[member.member]}")
            out.append(doc_line(member.doc, "    "))
        elif member.params is None:
            out += attribute(member, key, "    ")
        else:
            out += function(member, key, "    ", method=True)
    out += OPERATORS.get(name if name != "RectValue" else "rect", [])
    return "\n".join(out) + "\n"


# A member called `color` hides the class of that name in the lines of its class.
def unhide(text):
    if not re.search(r"^    (def )?color[:(]", text, re.M):
        return text
    lines = []
    for line in text.split("\n"):
        if '"""' not in line:
            line = re.sub(r"(?<![\w.])color(?=$| \||\]|,|\))", "_color", line)
            line = line.replace("def _color(", "def color(")
        lines.append(line)
    return "\n".join(lines)


def private(text, keep=()):
    """The stub with the names of TYPE_ONLY in its code, not in its sentences, but those in `keep`."""
    names = "|".join(name for name in TYPE_ONLY if name not in keep)
    name = re.compile(rf"(?<![\w.])({names})(?!\w)")
    lines = []
    for line in text.split("\n"):
        # `from .synth import Voice` is the instrument, which is there.
        if '"""' not in line and not line.startswith("from .synth "):
            line = name.sub(lambda found: TYPE_ONLY[found[1]], line)
        lines.append(line)
    return "\n".join(lines)


HEADER = """# Generated by engine/crates/te-py/stubgen.py from the reference of te: do not edit.
import builtins
from typing import (
    Any,
    Awaitable,
    Callable,
    Coroutine,
    Generator,
    Iterable,
    NoReturn,
    TypeVar,
    final,
    overload,
    type_check_only,
)

from typing_extensions import Self
"""

#: The extension module is not for type checkers to read into.
CORE = """# Generated by engine/crates/te-py/stubgen.py: do not edit.
from typing import Any

def __getattr__(name: str) -> Any: ...
"""

RECT = '''@overload
def rect(x: float, y: float, w: float, h: float) -> RectValue:
    """{doc}"""
@overload
def rect(x: float, y: float, w: float, h: float, c: color) -> None:
    """{doc}"""'''


CLAMP = '''@overload
def clamp(x: int, low: int, high: int) -> int:
    """{doc}"""
@overload
def clamp(x: float, low: float, high: float) -> float:
    """{doc}"""'''


class Stubs:
    def __init__(self):
        self.entries = reference()
        self.members = {}
        for entry in self.entries:
            if entry.kind not in ("module", "class"):
                owner = entry.owner
                if not owner.startswith("te"):
                    owner = self.full(owner)
                self.members.setdefault(owner, []).append(entry)

    def full(self, short):
        """The full name of the class that the reference calls `short`."""
        classes = {e.name for e in self.entries if e.kind == "class"}
        for name in (f"te.{short}", short, short.rpartition(".")[2]):
            if name in classes:
                return name
        # A class of a submodule, such as `te.media.Video`.
        found = [name for name in classes if name.endswith(f".{short}")]
        if len(found) == 1:
            return found[0]
        raise SystemExit(f"stubgen: the reference has no class {short}")

    def classes(self, module):
        """The classes declared in `te` (`module` empty) or in a submodule."""
        for entry in self.entries:
            if entry.kind != "class":
                continue
            prefix, _, short = entry.name.rpartition(".")
            if module == "ui" and entry.name == "Widget":
                yield "_Widget", entry
            elif module == "" and prefix in ("", "te") and entry.name != "Widget":
                if entry.name == "Hit":
                    continue
                yield short, entry
            elif module == "physics" and entry.name == "Hit":
                yield short, entry
            elif module and prefix == f"te.{module}":
                yield short, entry

    def main(self):
        shown = [HEADER]
        shown.append(f"from . import {', '.join(f'{m} as {m}' for m in SUBMODULES)}")
        shown.append("from .shapes import Shape\nfrom .synth import Voice as Synth\n")
        shown.append('_N = TypeVar("_N", bound="Node")\n')
        shown.append("@type_check_only")
        vectors = OPERATORS["vector"]
        shown.append("\n".join(["class vector:", "    x: float", "    y: float", *vectors]) + "\n")
        classes = list(self.classes(""))
        # A class after the one it derives from.
        classes.sort(key=lambda item: item[1].base is not None)
        classes.sort(key=lambda item: self.depth(item[1]))
        for name, entry in classes:
            unnamed = entry.name in UNNAMED
            base = entry.base.removeprefix("te.") if entry.base else None
            members = self.members.get(entry.name, [])
            shown_name = "RectValue" if name == "rect" else name
            if name in ("vec2", "vec3", "vec4"):
                base = "vector"
                members = [m for m in members if m.member not in ("x", "y")]
            final = base in (None, "vector") and name not in ("Node", "App", "Signal") or unnamed
            text = klass(shown_name, entry, members, base, unnamed, final)
            shown.append(unhide(text))
            if name == "color":
                shown.append("_color = color\n")
        for full, name in OBJECTS.items():
            text = klass(name, None, self.members.get(full, []))
            module = next(e for e in self.entries if e.name == full)
            text = text.replace(f"class {name}:\n", f'class {name}:\n    """{module.doc}"""\n')
            shown.append(text)
            shown.append(f"{full.removeprefix('te.')}: {name}\n")
        for entry in self.members["te"]:
            if entry.name == "te.rect":
                shown.append(RECT.format(doc=entry.doc))
            elif entry.name == "te.clamp":
                shown.append(CLAMP.format(doc=entry.doc))
            elif entry.params is None:
                shown += attribute(entry, entry.name)
            else:
                shown += function(entry, entry.name)
        return "\n".join(shown) + "\n"

    def depth(self, entry):
        depth = 0
        while entry.base:
            base = entry.base.removeprefix("te.")
            found = [e for e in self.entries if e.kind == "class" and e.name in (entry.base, base)]
            depth += 1
            if not found:
                break
            entry = found[0]
        return depth

    def submodule(self, module):
        shown = [HEADER]
        shown.append(
            "from . import (\n    _Bus,\n    Image,\n    Node,\n    _Voice,\n    _color,\n"
            "    color,\n    mat4,\n    vec2,\n    vec3,\n)\n"
        )
        shown.append('_N = TypeVar("_N", bound="Node")\n')
        if module == "shapes":
            shown.append("class Shape: ...\n")
        if module == "physics":
            shown.append("from .shapes import Shape\n")
        for name, entry in self.classes(module):
            members = self.members.get(entry.name, [])
            base = "Shape" if module == "shapes" else None
            if module == "ui":
                base = "Node" if name == "_Widget" else "_Widget"
            if planned(entry):
                # What is not built is a function that says so, whatever it will be.
                shown += function(entry, entry.name, result="NoReturn")
                continue
            text = klass(name, entry, members, base, final=module in ("media", "synth"))
            # In `te.synth` the name `Voice` is that of the instrument; a note is another class.
            if module == "synth":
                text = text.replace("-> Voice:", "-> _Voice:")
            shown.append(unhide(text))
        for entry in self.members.get(f"te.{module}", []):
            if entry.params is None:
                shown += attribute(entry, entry.name)
            else:
                shown += function(entry, entry.name)
        return "\n".join(shown) + "\n"

    def missing(self):
        """The names of the reference that the installed package does not have."""
        missing = []
        for entry in self.entries:
            parts = entry.name.split(".")
            if parts[0] != "te" or entry.name in ("te.time", "te.dt", "te.frame", "te.fps"):
                continue
            found = te
            for part in parts[1:]:
                holder = found if isinstance(found, (type, type(te))) else type(found)
                if not hasattr(holder, part):
                    missing.append(entry.name)
                    break
                found = getattr(holder, part)
        return missing

    def files(self):
        missing = self.missing()
        if missing:
            raise SystemExit(f"stubgen: not in the package: {', '.join(missing)}")
        files = {"__init__.pyi": private(self.main()), "_core.pyi": CORE}
        for module in SUBMODULES:
            # In `te.synth` the name `Voice` is that of the instrument.
            keep = ("Voice",) if module == "synth" else ()
            files[f"{module}.pyi"] = private(self.submodule(module), keep)
        return files


def main():
    check = "--check" in sys.argv[1:]
    stale = []
    for name, text in Stubs().files().items():
        path = OUT / name
        if check:
            if not path.is_file() or path.read_text("utf-8").replace("\r\n", "\n") != text:
                stale.append(name)
        else:
            path.write_text(text, "utf-8", newline="\n")
    if stale:
        sys.exit(f"stubgen: not up to date: {', '.join(stale)}")


if __name__ == "__main__":
    main()
