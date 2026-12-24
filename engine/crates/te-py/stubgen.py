#!/usr/bin/env python3
"""Writes the type stubs of the package: `python/te/__init__.pyi` and one file per submodule.

    python engine/crates/te-py/stubgen.py [--check]

Which names there are is read from the installed package (`pip install` of the wheel first), so the
stubs cannot show what is not there; what each takes and gives is written here, once. A public name
with no line here, or a line for a name that is gone, stops it. `--check` writes nothing and fails
if the files are not what it would write.
"""

import re
import sys
import types
from pathlib import Path

import te
import te.ui

OUT = Path(__file__).resolve().parent / "python" / "te"
SUBMODULES = ("shapes", "physics", "synth", "audio", "fs", "debug", "net", "web", "media", "ui")

VECTOR = "vec2 | vec3 | vec4"
POINT = "vec2 | tuple[float, float] | list[float]"
RECT = "RectValue | tuple[float, float, float, float]"
NUMBER = "float"

# ----- Functions: "module.name" -> (parameters, result) -----

_PLACE = "x: float, y: float"
_BOX = "x: float, y: float, w: float, h: float"
_TRIANGLE = "x0: float, y0: float, x1: float, y1: float, x2: float, y2: float, c: color"
_IMAGE = (
    "w: float | None = None, h: float | None = None, rot: float = 0.0, flip_x: bool = False, "
    "flip_y: bool = False, alpha: float = 1.0, src: " + RECT + " | None = None"
)
_STYLE = "fg: color = ..., bg: color | None = None"
_KEY = "k: str"
_ACTION = "a: str"

FUNCTIONS = {
    "te.run": (
        "update: Callable[[float], object] | None = None, "
        "draw: Callable[[], object] | None = None, *, title: str = '', mode: str = 'auto', "
        "fps: int = 60, colors: str = 'auto', size: tuple[int, int] | None = None, "
        "fixed_hz: int = 60, headless: bool = False",
        "None",
    ),
    "te.quit": ("", "None"),
    "te.on_resize": ("fn: Callable[[int, int], object] | None", "None"),
    "te.cls": ("c: color = ...", "None"),
    "te.pset": (_PLACE + ", c: color", "None"),
    "te.pget": (_PLACE, "color"),
    "te.line": ("x0: float, y0: float, x1: float, y1: float, c: color, aa: bool = False", "None"),
    "te.rectfill": (_BOX + ", c: color", "None"),
    "te.circ": ("x: float, y: float, r: float, c: color", "None"),
    "te.circfill": ("x: float, y: float, r: float, c: color", "None"),
    "te.ellipse": ("x: float, y: float, rx: float, ry: float, c: color", "None"),
    "te.tri": (_TRIANGLE, "None"),
    "te.trifill": (_TRIANGLE, "None"),
    "te.poly": (f"points: Iterable[{POINT}], c: color, fill: bool = False", "None"),
    "te.pixel_text": (
        _PLACE + ", s: str, c: color, font: str | None = None, scale: int = 1",
        "None",
    ),
    "te.clip": (
        "x: float = ..., y: float = ..., w: float = ..., h: float = ...",
        "None",
    ),
    "te.camera2d": (_PLACE, "None"),
    "te.image": ("img: Image, x: float, y: float, *, " + _IMAGE, "None"),
    "te.sprite": ("sheet: SpriteSheet, index: int, x: float, y: float, *, " + _IMAGE, "None"),
    "te.text": (
        "col: float, row: float, s: str, " + _STYLE + ", bold: bool = False, "
        "italic: bool = False, underline: bool = False, blink: bool = False",
        "None",
    ),
    "te.box": (
        "col: float, row: float, w: float, h: float, style: str = 'single', "
        + _STYLE
        + ", title: str | None = None",
        "None",
    ),
    "te.fill_cells": (
        "col: float, row: float, w: float, h: float, ch: str = ' ', " + _STYLE,
        "None",
    ),
    "te.text_width": ("s: str", "int"),
    "te.key_down": (_KEY, "bool"),
    "te.key_pressed": (_KEY, "bool"),
    "te.key_released": (_KEY, "bool"),
    "te.axis": ("neg: str, pos: str", "float"),
    "te.bind": ("action: str, keys: str | Iterable[str]", "None"),
    "te.action_down": (_ACTION, "bool"),
    "te.action_pressed": (_ACTION, "bool"),
    "te.action_released": (_ACTION, "bool"),
    "te.text_input": ("", "str"),
    "te.gamepads": ("", "list[Gamepad]"),
    "te.get_group": ("g: str", "list[Node]"),
    "te.after": ("s: float, fn: Callable[[], object]", "TimerHandle"),
    "te.every": ("s: float, fn: Callable[[], object]", "TimerHandle"),
    "te.spawn": ("coro: Coroutine[Any, Any, object]", "Task"),
    "te.wait": ("s: float", "Awaitable[None]"),
    "te.next_frame": ("", "Awaitable[None]"),
    "te.until": ("fn: Callable[[], object]", "Awaitable[None]"),
    "te.tween": (
        "obj: object, prop: str, to: float | color | " + VECTOR + ", dur: float, "
        "ease: str = 'quad_out'",
        "Tween",
    ),
    "te.beep": (
        "freq: float = 440.0, dur: float = 0.1, wave: str = 'square', volume: float = 0.5",
        "None",
    ),
    "te.save": ("key: str, obj: object", "None"),
    "te.load": ("key: str, default: object = None", "Any"),
    "te.lerp": ("a: float, b: float, t: float", "float"),
    "te.clamp": ("x: float, low: float, high: float", "float"),
    "te.remap": ("x: float, a: float, b: float, c: float, d: float", "float"),
    "te.smoothstep": ("edge0: float, edge1: float, x: float", "float"),
    "te.deg": ("r: float", "float"),
    "te.rad": ("d: float", "float"),
    "te.sign": ("x: float", "int"),
    "te.approach": ("value: float, target: float, step: float", "float"),
    "te.noise": ("x: float, y: float = 0.0, z: float = 0.0", "float"),
    "te.fbm": (
        "x: float, y: float = 0.0, z: float = 0.0, octaves: int = 4, lacunarity: float = 2.0, "
        "gain: float = 0.5",
        "float",
    ),
    "te.ease": ("name: str, t: float", "float"),
    "te.physics.raycast": (
        "origin: vec2 | vec3, dir: vec2 | vec3, max_dist: float | None = None, "
        "mask: int | None = None, exclude: Node | None = None",
        "Hit | None",
    ),
    "te.physics.overlap": (
        "shape: Shape, at: vec2 | vec3, mask: int | None = None, exclude: Node | None = None",
        "list[Node]",
    ),
    "te.audio.bus": ("name: str", "Bus"),
    "te.fs.read_text": ("p: str", "str"),
    "te.fs.write_text": ("p: str, s: str", "None"),
    "te.fs.exists": ("p: str", "bool"),
    "te.fs.list": ("p: str", "list[str]"),
    "te.debug.overlay": ("on: bool = True", "None"),
    "te.debug.log": ("*args: object", "None"),
    "te.debug.draw_line3d": ("a: vec3, b: vec3, c: color", "None"),
    "te.debug.watch": ("name: str, value: object", "None"),
    "te.debug.snapshot": ("path: str", "None"),
    "te.net.get": ("url: str, headers: object = None", "NoReturn"),
    "te.net.post": ("*args: object, **kwargs: object", "NoReturn"),
    "te.net.websocket": ("url: str", "NoReturn"),
    "te.net.Server": ("port: int", "NoReturn"),
    "te.net.Client": ("host: str, port: int", "NoReturn"),
    "te.web.open": ("url: str, full: bool = False", "NoReturn"),
    "te.media.Video": ("path: str", "NoReturn"),
    "te.ui.shortcut": ("keys: str, fn: Callable[[], object]", "None"),
    "te.ui.remove_shortcut": ("keys: str", "None"),
}

# ----- Attributes: "Class.name" or "name" -> type; `!` for read only -----

_OPERAND = f"{VECTOR} | float"

ATTRIBUTES = {
    # Vectors and values.
    "x": "float",
    "y": "float",
    "z": "float",
    "w": "float",
    "quat.x": "float!",
    "quat.y": "float!",
    "quat.z": "float!",
    "quat.w": "float!",
    "color.r": "int!",
    "color.g": "int!",
    "color.b": "int!",
    "color.a": "int!",
    "color.rgb": "vec3!",
    "RectValue.x": "float!",
    "RectValue.y": "float!",
    "RectValue.w": "float!",
    "RectValue.h": "float!",
    "Ray.origin": "vec3!",
    "Ray.direction": "vec3!",
    "Image.width": "int!",
    "Image.height": "int!",
    # Nodes.
    "Node.name": "str",
    "Node.parent": "Node | None!",
    "Node.children": "list[Node]!",
    "Node.visible": "bool",
    "Node.paused": "bool",
    "Node.is_inside_tree": "bool!",
    "Node2D.position": "vec2",
    "Node2D.global_position": "vec2",
    "Node2D.scale": "vec2",
    "Node2D.rotation": "float",
    "Node2D.z": "float",
    "Sprite.image": "Image | SpriteSheet | None",
    "frame": "int",
    "flip_x": "bool",
    "flip_y": "bool",
    "tint": "color",
    "centered": "bool",
    "AnimatedSprite.animations": "dict[str, tuple[SpriteSheet, list[int], float]]",
    "AnimatedSprite.finished": "Signal",
    "Label.text": "str",
    "Label.fg": "color",
    "Label.bg": "color | None",
    "Label.align": "str",
    "Label.pixel_font": "bool | str",
    "TileMap.tileset": "SpriteSheet | None",
    "TileMap.solid_ids": "list[int]",
    "TileMap.layer": "int",
    "Camera2D.zoom": "float",
    "Particles.amount": "int",
    "Particles.lifetime": "float",
    "Particles.velocity": "vec2",
    "Particles.spread": "float",
    "Particles.gravity": "vec2",
    "Particles.color_ramp": "list[color]",
    "Particles.emitting": "bool",
    "AudioSource.sound": "Sound | None",
    "AudioSource.volume": "float",
    "AudioSource.pitch": "float",
    "AudioSource.loop": "bool",
    "AudioSource.spatial": "bool",
    "Timer.wait_time": "float",
    "Timer.one_shot": "bool",
    "Timer.timeout": "Signal",
    "Node3D.position": "vec3",
    "Node3D.global_position": "vec3",
    "Node3D.rotation": "vec3",
    "Node3D.scale": "vec3",
    "Node3D.quaternion": "quat",
    "Camera3D.fov": "float",
    "Camera3D.near": "float",
    "Camera3D.far": "float",
    "Camera3D.current": "bool",
    "Camera3D.orthographic": "bool",
    "Camera3D.size": "float",
    "Camera3D.renderer": "str",
    "MeshInstance.mesh": "Mesh | None",
    "MeshInstance.material": "Material | None",
    "MeshInstance.cast_shadow": "bool",
    "DirectionalLight.color": "color",
    "PointLight.color": "color",
    "SpotLight.color": "color",
    "AmbientLight.color": "color",
    "energy": "float",
    "range": "float",
    "angle": "float",
    "direction": "vec3",
    "Billboard.size": "vec2",
    "Billboard.texture": "Image | None",
    "Billboard.upright": "bool",
    "Environment.sky": "color | tuple[color, color, color] | tuple[Image, ...] | None",
    "Environment.fog": "dict[str, color | float] | None",
    "Environment.ambient": "color",
    "shape": "Shape | None",
    "layer": "int",
    "mask": "int",
    "Body.kind": "str",
    "Body3D.kind": "str",
    "Body.velocity": "vec2",
    "Body3D.velocity": "vec3",
    "on_floor": "bool!",
    "on_wall": "bool!",
    "on_ceiling": "bool!",
    "body_entered": "Signal",
    "body_exited": "Signal",
    "Hit.node": "Node",
    "Hit.point": "Any",
    "Hit.normal": "Any",
    "Hit.distance": "float",
    # Materials, sound and the objects of `te`.
    "Material.color": "color",
    "Material.texture": "Image | None",
    "Material.shading": "str",
    "Material.emissive": "color",
    "Material.double_sided": "bool",
    "Material.wireframe": "bool",
    "Voice.volume": "float",
    "Voice.pitch": "float",
    "Bus.volume": "float",
    "Music.volume": "float",
    "Screen.width": "int!",
    "Screen.height": "int!",
    "Screen.cols": "int!",
    "Screen.rows": "int!",
    "Screen.mode": "str!",
    "Screen.pixel_aspect": "float!",
    "Screen.colors": "str",
    "Screen.dither": "str",
    "Screen.palette": "list[color] | None",
    "Caps.sixel": "bool!",
    "Caps.kitty": "bool!",
    "Caps.truecolor": "bool!",
    "Caps.key_release": "bool!",
    "Caps.glyphs": "dict[str, bool | None]!",
    "Mouse.x": "float!",
    "Mouse.y": "float!",
    "Mouse.col": "int!",
    "Mouse.row": "int!",
    "Mouse.dx": "float!",
    "Mouse.dy": "float!",
    "Mouse.wheel": "int!",
    "Event.type": "str!",
    "Event.key": "str | None!",
    "Event.pressed": "bool | None!",
    "Event.x": "float | None!",
    "Event.y": "float | None!",
    "Event.col": "int | None!",
    "Event.row": "int | None!",
    "Event.button": "str | None!",
    "Event.wheel": "int | None!",
    "Event.text": "str | None!",
    "App.root": "Node!",
    "App.paused": "bool",
    "Task.done": "bool!",
    "Tween.done": "bool!",
    # Widgets.
    "enabled": "bool",
    "focused": "bool!",
    "grow": "float",
    "width": "int | str | None",
    "height": "int | str | None",
    "min_width": "int | str | None",
    "min_height": "int | str | None",
    "max_width": "int | str | None",
    "max_height": "int | str | None",
    "padding": "int | tuple[int, ...] | None",
    "margin": "int | tuple[int, ...] | None",
    "gap": "int",
    "align": "str | None",
    "justify": "str | None",
    "align_self": "str | None",
    "background": "color | None",
    "border": "str | None",
    "shadow": "bool",
    "_Widget.color": "color | None",
    "title": "str",
    "columns": "int",
    "Table.columns": "list[str]",
    "text": "str",
    "wrap": "bool",
    "text_align": "str",
    "shortcut": "str | None",
    "TextInput.value": "str",
    "TextArea.value": "str",
    "Checkbox.value": "bool",
    "Slider.value": "float",
    "ProgressBar.value": "float",
    "List.value": "int | None",
    "Table.value": "int | None",
    "Tabs.value": "int",
    "Menu.value": "int",
    "selected": "int | None",
    "placeholder": "str",
    "password": "bool",
    "checked": "bool",
    "min": "float",
    "max": "float",
    "step": "float",
    "items": "list[Any]",
    "rows": "list[list[str]]",
    "ImageView.image": "Image | None",
    "url": "str",
    "loading": "bool!",
    "on_click": "Callable[[], object] | None",
    "on_change": "Callable[[Any], object] | None",
    "on_submit": "Callable[[str], object] | None",
    "on_select": "Callable[[int], object] | None",
    "on_activate": "Callable[[int], object] | None",
    "on_close": "Callable[[], object] | None",
}

# ----- Methods: "Class.name" -> (parameters after self, result); `static ` before the name -----

_ARITHMETIC = {
    f"vector.__{name}__": (f"other: {_OPERAND}", "Self")
    for name in (
        "add", "radd", "sub", "rsub", "mul", "rmul", "truediv", "rtruediv",
        "iadd", "isub", "imul", "itruediv",
    )
}

_CONSTRUCTOR = {
    "vec2": "x: float | vec2 = ..., y: float = ...",
    "vec3": "x: float | vec3 = ..., y: float = ..., z: float = ...",
    "vec4": "x: float | vec4 = ..., y: float = ..., z: float = ..., w: float = ...",
    "quat": "x: float = ..., y: float = ..., z: float = ..., w: float = ...",
    "mat4": "",
    "color": "r: int | str, g: int = ..., b: int = ..., a: int = 255",
    "SpriteSheet": "img: Image, frame_w: int, frame_h: int",
    "Material": (
        "color: color | None = None, texture: Image | None = None, shading: str | None = None, "
        "emissive: color | None = None, double_sided: bool = False, wireframe: bool = False"
    ),
    "Synth": "wave: str, adsr: tuple[float, float, float, float] | None = None",
    "Signal": "",
    "App": (
        "title: str = '', mode: str = 'auto', fps: int = 60, colors: str = 'auto', "
        "fixed_hz: int = 60, headless: bool = False"
    ),
    "Node": "name: str | None = None",
    "GridMap": (
        "cells: Iterable[str] | Iterable[Iterable[int]], walls: Iterable[color | Image] = ..., "
        "floor: color | Image | None = None, ceiling: color | Image | None = None, "
        "name: str | None = None"
    ),
    "Rect": "w: float, h: float",
    "Circle": "r: float",
    "Box": "size: vec3",
    "Sphere": "r: float",
    "Capsule": "r: float, h: float",
}

METHODS = {
    **_ARITHMETIC,
    "vector.__neg__": ("", "Self"),
    "vector.__pos__": ("", "Self"),
    "vector.__len__": ("", "int"),
    "vector.__getitem__": ("index: int", "float"),
    "vector.__setitem__": ("index: int, value: float", "None"),
    "vector.copy": ("", "Self"),
    "vector.length": ("", "float"),
    "vector.length_sq": ("", "float"),
    "vector.normalized": ("", "Self"),
    "vector.dot": ("o: Self", "float"),
    "vector.distance": ("o: Self", "float"),
    "vector.lerp": ("o: Self, t: float", "Self"),
    "vec2.angle": ("", "float"),
    "vec2.rotated": ("a: float", "vec2"),
    "vec3.cross": ("o: vec3", "vec3"),
    "quat.from_euler": ("static x: float, y: float, z: float", "quat"),
    "quat.look_at": ("static dir: vec3, up: vec3 | None = None", "quat"),
    "quat.slerp": ("o: quat, t: float", "quat"),
    "quat.__matmul__": ("other: Any", "Any"),
    "quat.__mul__": ("other: Any", "Any"),
    "quat.__rmatmul__": ("other: Any", "Any"),
    "quat.__rmul__": ("other: Any", "Any"),
    "mat4.perspective": ("static fov_y: float, aspect: float, near: float, far: float", "mat4"),
    "mat4.translation": ("static v: vec3", "mat4"),
    "mat4.rotation": ("static q: quat", "mat4"),
    "mat4.inverse": ("", "mat4"),
    "mat4.__matmul__": ("other: Any", "Any"),
    "mat4.__rmatmul__": ("other: Any", "Any"),
    "color.lerp": ("o: color, t: float", "color"),
    "RectValue.contains": (f"p: {POINT}", "bool"),
    "RectValue.intersects": (f"r: {RECT}", "bool"),
    "Ray.at": ("t: float", "vec3"),
    "Ray.__getitem__": ("index: int", "vec3"),
    "Ray.__len__": ("", "int"),
    "Image.load": ("static path: str", "Image"),
    "Image.new": ("static w: int, h: int, c: color", "Image"),
    "Image.from_frame": ("static", "Image"),
    "Image.get": ("x: int, y: int", "color"),
    "Image.set": ("x: int, y: int, c: color", "None"),
    "Image.crop": ("x: int, y: int, w: int, h: int", "Image"),
    "Image.scaled": ("w: int, h: int, smooth: bool = True", "Image"),
    "Image.save": ("path: str", "None"),
    "Mesh.cube": ("static s: float = ...", "Mesh"),
    "Mesh.sphere": ("static r: float = ..., seg: int = ...", "Mesh"),
    "Mesh.plane": ("static s: float = ...", "Mesh"),
    "Mesh.cylinder": ("static r: float = ..., h: float = ...", "Mesh"),
    "Mesh.load": ("static path: str", "Mesh"),
    "Mesh.from_arrays": (
        "static vertices: Iterable[vec3], indices: Iterable[int], "
        "uvs: Iterable[vec2] | None = None, normals: Iterable[vec3] | None = None, "
        "colors: Iterable[color] | None = None",
        "Mesh",
    ),
    "Sound.load": ("static path: str", "Sound"),
    "Sound.play": (
        "volume: float = 1.0, pitch: float = 1.0, loop: bool = False, pan: float = 0.0",
        "Voice",
    ),
    "Voice.stop": ("", "None"),
    "Synth.play": ("freq: float, volume: float = 1.0", "Voice"),
    "Music.play": ("path: str, loop: bool = True, fade: float = 0.5", "None"),
    "Music.stop": ("fade: float = 0.5", "None"),
    "Screen.set_mode": ("m: str", "None"),
    "Mouse.down": ("b: str", "bool"),
    "Mouse.pressed": ("b: str", "bool"),
    "Mouse.released": ("b: str", "bool"),
    "Mouse.capture": ("on: bool", "bool"),
    "Clipboard.get": ("", "str"),
    "Clipboard.set": ("s: str", "None"),
    "Gamepad.axis": ("name: str", "float"),
    "Gamepad.down": ("btn: str", "bool"),
    "Gamepad.rumble": ("*args: object", "None"),
    "Event.consume": ("", "None"),
    "TimerHandle.cancel": ("", "None"),
    "Task.cancel": ("", "None"),
    "Tween.cancel": ("", "None"),
    "Tween.__await__": ("", "Generator[Any, Any, None]"),
    "Signal.connect": ("fn: Callable[..., object]", "None"),
    "Signal.disconnect": ("fn: Callable[..., object]", "None"),
    "Signal.emit": ("*args: object", "None"),
    "Signal.__await__": ("", "Generator[Any, Any, Any]"),
    "App.run": ("", "None"),
    "App.quit": ("", "None"),
    "Node.add": ("n: _N", "_N"),
    "Node.remove": ("n: Node", "None"),
    "Node.find": ("path: str", "Any"),
    "Node.find_all": ("type: type[_N]", "list[_N]"),
    "Node.queue_free": ("", "None"),
    "Node.add_to_group": ("g: str", "None"),
    "Node.ready": ("", "None"),
    "Node.update": ("dt: float", "None"),
    "Node.fixed_update": ("dt: float", "None"),
    "Node.draw": ("", "None"),
    "Node.input": ("ev: Event", "None"),
    "Node.exit": ("", "None"),
    "AnimatedSprite.play": ("name: str", "None"),
    "TileMap.set": ("cx: int, cy: int, id: int | None", "None"),
    "TileMap.get": ("cx: int, cy: int", "int | None"),
    "Camera2D.follow": ("node: Node | None, smooth: float = 0.0", "None"),
    "Camera2D.shake": ("amount: float, dur: float", "None"),
    "Particles.burst": ("n: int", "None"),
    "AudioSource.play": ("", "None"),
    "AudioSource.stop": ("", "None"),
    "Timer.start": ("", "None"),
    "Timer.stop": ("", "None"),
    "Node3D.look_at": ("target: vec3", "None"),
    "Node3D.forward": ("", "vec3"),
    "Node3D.right": ("", "vec3"),
    "Node3D.up": ("", "vec3"),
    "Node3D.basis": ("", "mat4"),
    "Camera3D.screen_to_ray": ("x: float, y: float", "Ray"),
    "GridMap.get": ("x: int, z: int", "int"),
    "GridMap.set": ("x: int, z: int, value: int", "None"),
    "GridMap.slide": ("from_: vec3, move: vec3, radius: float", "vec3"),
    "Body.move_and_slide": ("", "None"),
    "Body3D.move_and_slide": ("", "None"),
    "_Widget.focus": ("", "None"),
    "Tabs.add_tab": ("title: str, widget: _N", "_N"),
}

# Classes of objects that `te` hands out, under the names the stubs give them.
HANDED_OUT = {
    "Screen": type(te.screen),
    "Caps": type(te.caps),
    "Mouse": type(te.mouse),
    "Clipboard": type(te.clipboard),
    "Gamepad": te.Gamepad,
    "Music": type(te.music),
    "Voice": te._core.Voice,
    "Bus": te._core.Bus,
    "Event": te._core.Event,
    "TimerHandle": te._core.Timer,
    "Task": te._core.Task,
    "Tween": te._time.Tween,
    "Ray": te._core.Ray,
    "rect": type(te.rect(0, 0, 0, 0)),
    "vector": te._core.vector,
}
OBJECTS = {
    "screen": "Screen",
    "caps": "Caps",
    "mouse": "Mouse",
    "clipboard": "Clipboard",
    "music": "Music",
}
OPERATORS = (
    "__add__", "__radd__", "__iadd__", "__sub__", "__rsub__", "__isub__", "__mul__", "__rmul__",
    "__imul__", "__truediv__", "__rtruediv__", "__itruediv__", "__neg__", "__pos__", "__len__",
    "__getitem__", "__setitem__", "__getattr__", "__matmul__", "__rmatmul__", "__await__",
)

used = set()


def lookup(table, owner, name):
    """The entry of a member: of the class that declares it, else of the name alone."""
    for key in (f"{owner}.{name}", name):
        if key in table:
            used.add((id(table), key))
            return table[key]
    raise SystemExit(f"stubgen: there is no line for {owner}.{name}")


def members(cls):
    """The public names that a class declares itself, in an order that does not change between
    builds."""
    for name, value in sorted(cls.__dict__.items()):
        if name.startswith("_") and name not in OPERATORS:
            continue
        yield name, value


def signature(owner, name):
    parameters, result = lookup(METHODS, owner, name)
    if parameters == "static" or parameters.startswith("static "):
        parameters = parameters[len("static ") :] if parameters != "static" else ""
        return f"    @staticmethod\n    def {name}({parameters}) -> {result}: ..."
    parameters = f"self, {parameters}" if parameters else "self"
    return f"    def {name}({parameters}) -> {result}: ..."


def stub_class(name, cls, base):
    out = [f"class {name}({base}):" if base else f"class {name}:"]
    constructor = _CONSTRUCTOR.get(name)
    if constructor is None and isinstance(cls, type) and issubclass(cls, te.Node):
        constructor = node_constructor(name, cls)
    if constructor is not None:
        parameters = f"self, {constructor}" if constructor else "self"
        out.append(f"    def __init__({parameters}) -> None: ...")
    for member, value in members(cls):
        if f"{name}.{member}" in METHODS:
            out.append(signature(name, member))
            continue
        if member in OPERATORS:
            out.append(signature(name, member))
            continue
        is_value = isinstance(value, (property, types.GetSetDescriptorType, te.Signal))
        if not is_value:
            out.append(signature(name, member))
            continue
        kind = lookup(ATTRIBUTES, name, member)
        if kind.endswith("!"):
            out.append(f"    @property\n    def {member}(self) -> {kind[:-1]}: ...")
        else:
            out.append(f"    {member}: {kind}")
    if name == "Hit":
        out += [f"    {m}: {lookup(ATTRIBUTES, 'Hit', m)}" for m in
                ("node", "point", "normal", "distance")]
    if name == "vector":
        # The swizzles, such as `v.xy` and `v.xz`.
        out.append("    def __getattr__(self, name: str) -> Any: ...")
    # A member called `color` hides the class of that name in the lines of its class.
    if any(line.strip().startswith(("color:", "def color(")) for line in out):
        out = [re.sub(r"(?<![\w.])color(?=$| \||\]|,|\))", "_color", line) for line in out]
        out = [line.replace("    _color: ", "    color: ") for line in out]
    if len(out) == 1:
        out[0] += " ..."
    return "\n".join(out)


def node_constructor(name, cls):
    """The constructor of a node: what it takes by position, then any property by name."""
    if cls.__module__ == "te.ui":
        positional = cls._te_positional
    else:
        positional = {
            "Sprite": ("image",),
            "AnimatedSprite": ("animations",),
            "Label": ("text",),
            "TileMap": ("tileset",),
            "AudioSource": ("sound",),
            "Timer": ("wait_time",),
            "MeshInstance": ("mesh", "material"),
            "Area": ("shape",),
            "Area3D": ("shape",),
            "Body": ("shape",),
            "Body3D": ("shape",),
        }.get(name, ("name",))
    parts = []
    for given in positional:
        kind = "str" if given == "name" else attribute_type(cls, given)
        parts.append(f"{given}: {kind} = ...")
    if cls._te_holds if hasattr(cls, "_te_holds") else False:
        parts.append("*, children: Iterable[Node] = ...")
    parts.append("**properties: Any")
    return ", ".join(parts)


def attribute_type(cls, name):
    for klass in cls.__mro__:
        for key in (f"{klass.__name__}.{name}", name):
            if key in ATTRIBUTES:
                used.add((id(ATTRIBUTES), key))
                return ATTRIBUTES[key].rstrip("!")
    raise SystemExit(f"stubgen: there is no type for {cls.__name__}.{name}")


_RECT_OR_OUTLINE = """@overload
def rect(x: float, y: float, w: float, h: float) -> rect: ...
@overload
def rect(x: float, y: float, w: float, h: float, c: color) -> None: ..."""


def function(module, name):
    if (module, name) == ("te", "rect"):
        # A value without a color, an outline with one. The class of the value is `RectValue`
        # here, so that the function can have the name that both have at run time.
        return _RECT_OR_OUTLINE.replace("-> rect:", "-> RectValue:")
    parameters, result = FUNCTIONS[f"{module}.{name}"]
    used.add((id(FUNCTIONS), f"{module}.{name}"))
    return f"def {name}({parameters}) -> {result}: ..."


HEADER = '''# Generated by engine/crates/te-py/stubgen.py: do not edit.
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
'''

ORDER = [
    "vector", "vec2", "vec3", "vec4", "quat", "mat4", "color", "rect", "Ray", "Image",
    "SpriteSheet", "Mesh", "Material", "Sound", "Voice", "Synth", "Bus", "Event", "TimerHandle",
    "Task", "Tween", "Signal", "App", "Screen", "Caps", "Mouse", "Clipboard", "Gamepad", "Music",
]


def class_of(name):
    if name in HANDED_OUT:
        return HANDED_OUT[name]
    if name == "Synth":
        return te.synth.Voice
    return getattr(te, name)


# Types of what `te` hands out: they are for annotations, and are not names of `te`.
_UNNAMED = (
    "vector", "RectValue", "Ray", "Voice", "Synth", "Bus", "Event", "TimerHandle", "Task",
    "Tween",
)


def main_stub():
    nodes = [
        value for value in vars(te).values() if isinstance(value, type) and issubclass(value, te.Node)
    ]
    nodes.sort(key=lambda cls: (len(cls.__mro__), cls.__name__))
    shown = [HEADER, f"from . import {', '.join(f'{m} as {m}' for m in SUBMODULES)}", ""]
    shown.append("from .shapes import Shape\n")
    shown.append('_N = TypeVar("_N", bound="Node")\n')
    classes = [(name, class_of(name)) for name in ORDER] + [(cls.__name__, cls) for cls in nodes]
    for name, cls in classes:
        base = None
        name = "RectValue" if name == "rect" else name
        if name in ("vec2", "vec3", "vec4"):
            base = "vector"
        elif isinstance(cls, type) and issubclass(cls, te.Node) and cls is not te.Node:
            base = cls.__bases__[0].__name__
        text = stub_class(name, cls, base) + "\n"
        # Which classes cannot be derived from, and which `te` hands out but does not name.
        if name != "vector" and not (isinstance(cls, type) and issubclass(cls, te.Node)):
            if cls.__module__ != "te._time" and name not in ("App", "Signal"):
                text = "@final\n" + text
        if name in _UNNAMED:
            text = "@type_check_only\n" + text
        shown.append(text)
        if name == "color":
            shown.append("_color = color\n")
    for name, value in vars(te).items():
        if name.startswith("_"):
            continue
        if isinstance(value, type):
            if value not in [cls for _, cls in classes]:
                raise SystemExit(f"stubgen: the class te.{name} is not listed")
        elif name in OBJECTS:
            shown.append(f"{name}: {OBJECTS[name]}")
        elif isinstance(value, te._core.color):
            shown.append(f"{name}: color")
        elif isinstance(value, types.ModuleType):
            if name not in SUBMODULES and name != "annotations":
                raise SystemExit(f"stubgen: the module te.{name} is not listed")
        elif callable(value):
            shown.append(function("te", name))
    shown.append("")
    for name in te._COMPUTED:
        shown.append(f"{name}: {'int' if name == 'frame' else 'float'}")
    return "\n".join(shown) + "\n"


def sub_stub(module_name):
    module = sys.modules[f"te.{module_name}"]
    shown = [HEADER]
    shown.append(
        "from . import (\n    _color,\n    Bus,\n    Image,\n    Node,\n    Synth,\n    color,\n    mat4,\n"
        "    vec2,\n    vec3,\n)\n"
    )
    shown.append('_N = TypeVar("_N", bound="Node")\n')
    if module_name == "shapes":
        shown.append("class Shape: ...\n")
        for name in ("Rect", "Circle", "Box", "Sphere", "Capsule"):
            parameters = _CONSTRUCTOR[name]
            shown.append(
                f"class {name}(Shape):\n    def __init__(self, {parameters}) -> None: ...\n"
            )
    elif module_name == "physics":
        shown.append("from .shapes import Shape\n")
        shown.append(stub_class("Hit", te._nodes.Hit, None) + "\n")
        shown += [function("te.physics", n) for n in ("raycast", "overlap")]
    elif module_name == "synth":
        shown.append("Voice = Synth")
    elif module_name == "ui":
        widgets = [te.ui._Widget] + [
            value
            for value in vars(module).values()
            if isinstance(value, type) and issubclass(value, te.ui._Widget)
            and value is not te.ui._Widget
        ]
        for cls in widgets:
            base = "Node" if cls is te.ui._Widget else "_Widget"
            shown.append(stub_class(cls.__name__, cls, base) + "\n")
        shown += [function("te.ui", n) for n in ("shortcut", "remove_shortcut")]
        shown.append("theme: str\nauto_focus: bool")
    else:
        for name in vars(module):
            if not name.startswith("_"):
                shown.append(function(f"te.{module_name}", name))
    text = "\n".join(shown) + "\n"
    if module_name == "fs":
        # `te.fs.list` hides the builtin.
        text = text.replace("-> list[str]", "-> builtins.list[str]")
        text = text.replace("from typing import (", "import builtins\nfrom typing import (")
    return text


#: The extension module and the private modules are not for type checkers to read into.
_CORE = """# Generated by engine/crates/te-py/stubgen.py: do not edit.
from typing import Any

def __getattr__(name: str) -> Any: ...
"""


def stubs():
    out = {"__init__.pyi": main_stub(), "_core.pyi": _CORE}
    for name in SUBMODULES:
        out[f"{name}.pyi"] = sub_stub(name)
    for table in (FUNCTIONS, ATTRIBUTES, METHODS):
        unused = [key for key in table if (id(table), key) not in used]
        # The operators of a vector are listed all at once.
        unused = [key for key in unused if key not in _ARITHMETIC]
        if unused:
            raise SystemExit(f"stubgen: lines for names that are not there: {unused}")
    return out


def main():
    check = "--check" in sys.argv[1:]
    stale = []
    for name, text in stubs().items():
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
