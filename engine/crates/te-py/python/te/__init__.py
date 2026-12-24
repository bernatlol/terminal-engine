"""Terminal Engine's `te` module for Python: the same API as `import te` in Tern.

See `docs/API.md` in the repository. Coordinates are pixels for drawing and cells for text.
"""

import sys as _sys
import types as _types

from . import _core
from . import _runtime
from ._bind import bind as _bind_arguments
from ._nodes import (
    AmbientLight,
    AnimatedSprite,
    Area,
    Area3D,
    AudioSource,
    Billboard,
    Body,
    Body3D,
    Camera2D,
    Camera3D,
    DirectionalLight,
    Environment,
    GridMap,
    Label,
    MeshInstance,
    Node,
    Node2D,
    Node3D,
    Particles,
    PointLight,
    SpotLight,
    Sprite,
    TileMap,
    Timer,
)
from . import _nodes
from ._time import Signal, next_frame, tween, until, wait

# Values.
vec2 = _core.vec2
vec3 = _core.vec3
vec4 = _core.vec4
quat = _core.quat
mat4 = _core.mat4
color = _core.color
Image = _core.Image
SpriteSheet = _core.SpriteSheet
Mesh = _core.Mesh
Material = _core.Material
Sound = _core.Sound

# The named colors.
globals().update(_core.color_constants())

# Functions.
quit = _core.quit
on_resize = _core.on_resize
cls = _core.cls
pset = _core.pset
pget = _core.pget
line = _core.line
rect = _core.rect
rectfill = _core.rectfill
circ = _core.circ
circfill = _core.circfill
ellipse = _core.ellipse
tri = _core.tri
trifill = _core.trifill
poly = _core.poly
pixel_text = _core.pixel_text
clip = _core.clip
camera2d = _core.camera2d
image = _core.image
sprite = _core.sprite
text = _core.text
box = _core.box
fill_cells = _core.fill_cells
text_width = _core.text_width
key_down = _core.key_down
key_pressed = _core.key_pressed
key_released = _core.key_released
axis = _core.axis
bind = _core.bind
action_down = _core.action_down
action_pressed = _core.action_pressed
action_released = _core.action_released
text_input = _core.text_input
get_group = _core.get_group
after = _core.after
every = _core.every
spawn = _core.spawn
beep = _core.beep
save = _core.save
load = _core.load
lerp = _core.lerp
clamp = _core.clamp
remap = _core.remap
smoothstep = _core.smoothstep
deg = _core.deg
rad = _core.rad
sign = _core.sign
approach = _core.approach
noise = _core.noise
fbm = _core.fbm
ease = _core.ease


def run(*args, **kwargs):
    """`te.run(update=None, draw=None, *, title="", mode="auto", fps=60, colors="auto",
    size=None, fixed_hz=60, headless=False)`."""
    with _runtime.Window():
        _core.run(*args, **kwargs)


class App(_runtime.NotCopied):
    """`te.App(title, mode, fps, colors, fixed_hz, headless)`: a tree of nodes and its window."""

    def __init__(self, /, *args, **kwargs):
        root = Node(name="root")
        self._te_app = _core.app_new(root._te_node, root, args, kwargs)
        self._te_root = root

    def _app(self):
        app = self.__dict__.get("_te_app")
        if app is None:
            raise TypeError("this App was not initialized")
        return app

    @_runtime.ReadOnly
    def root(self):
        self._app()
        return self._te_root

    def run(self, /, *args, **kwargs):
        _bind_arguments(args, kwargs, "App.run", ())
        app = self._app()
        with _runtime.Window():
            _core.app_run(app, self._te_root)

    def quit(self, /, *args, **kwargs):
        _bind_arguments(args, kwargs, "App.quit", ())
        _core.app_quit(self._app())

    @property
    def paused(self):
        return _core.app_paused(self._app())

    @paused.setter
    def paused(self, value):
        _core.app_set_paused(self._app(), value)


# ----- The objects of `te` -----


def _of(get, name):
    return _runtime.ReadOnly(lambda self: get(name))


# These classes are named as Tern names them, for the messages; `__all__` leaves them out.
class Screen(_runtime.NotCopied):
    __slots__ = ()
    width = _of(_core.screen_get, "width")
    height = _of(_core.screen_get, "height")
    cols = _of(_core.screen_get, "cols")
    rows = _of(_core.screen_get, "rows")
    mode = _of(_core.screen_get, "mode")
    pixel_aspect = _of(_core.screen_get, "pixel_aspect")
    set_mode = staticmethod(_core.set_mode)
    colors = property(
        lambda self: _core.screen_get("colors"),
        lambda self, value: _core.screen_set("colors", value),
    )
    dither = property(
        lambda self: _core.screen_get("dither"),
        lambda self, value: _core.screen_set("dither", value),
    )
    palette = property(
        lambda self: _core.screen_get("palette"),
        lambda self, value: _core.screen_set("palette", value),
    )


class Caps(_runtime.NotCopied):
    __slots__ = ()
    sixel = _of(_core.caps_get, "sixel")
    kitty = _of(_core.caps_get, "kitty")
    truecolor = _of(_core.caps_get, "truecolor")
    key_release = _of(_core.caps_get, "key_release")
    glyphs = _of(_core.caps_get, "glyphs")


class Mouse(_runtime.NotCopied):
    __slots__ = ()
    x = _of(_core.mouse_get, "x")
    y = _of(_core.mouse_get, "y")
    col = _of(_core.mouse_get, "col")
    row = _of(_core.mouse_get, "row")
    dx = _of(_core.mouse_get, "dx")
    dy = _of(_core.mouse_get, "dy")
    wheel = _of(_core.mouse_get, "wheel")
    down = staticmethod(_core.mouse_down)
    pressed = staticmethod(_core.mouse_pressed)
    released = staticmethod(_core.mouse_released)
    capture = staticmethod(_core.mouse_capture)


class Clipboard(_runtime.NotCopied):
    __slots__ = ()
    get = staticmethod(_core.clipboard_get)
    set = staticmethod(_core.clipboard_set)


class Gamepad(_runtime.NotCopied):
    __slots__ = ()
    axis = staticmethod(_core.gamepad_axis)
    down = staticmethod(_core.gamepad_down)
    rumble = staticmethod(_core.gamepad_rumble)


def gamepads(*args, **kwargs):
    _bind_arguments(args, kwargs, "te.gamepads", ())
    return [Gamepad() for _ in range(_core.gamepad_count())]


class Music(_runtime.NotCopied):
    __slots__ = ()
    play = staticmethod(_core.music_play)
    stop = staticmethod(_core.music_stop)
    volume = property(
        lambda self: _core.music_volume(),
        lambda self, value: _core.set_music_volume(value),
    )


screen = Screen()
caps = Caps()
mouse = Mouse()
clipboard = Clipboard()
music = Music()


# ----- Submodules -----


def _submodule(name, **members):
    module = _types.ModuleType(f"{__name__}.{name}")
    module.__dict__.update(members)
    _sys.modules[module.__name__] = module
    return module


def _not_implemented(full):
    """A part of the API that is not built yet."""

    def refuse(*args, **kwargs):
        raise NotImplementedError(f"{full} is not implemented yet")

    refuse.__name__ = full.rpartition(".")[2]
    return refuse


shapes = _submodule(
    "shapes",
    Rect=_nodes.Rect,
    Circle=_nodes.Circle,
    Box=_nodes.Box,
    Sphere=_nodes.Sphere,
    Capsule=_nodes.Capsule,
    Shape=_nodes._Shape,
)
physics = _submodule("physics", raycast=_nodes.raycast, overlap=_core.overlap, Hit=_nodes.Hit)
synth = _submodule("synth", Voice=_core.Synth)
audio = _submodule("audio", bus=_core.bus)
fs = _submodule(
    "fs",
    read_text=_core.read_text,
    write_text=_core.write_text,
    exists=_core.exists,
    list=_core.list,
)
debug = _submodule(
    "debug",
    overlay=_core.overlay,
    log=_core.log,
    draw_line3d=_core.draw_line3d,
    watch=_core.watch,
    snapshot=_core.snapshot,
)
net = _submodule(
    "net",
    get=_not_implemented("te.net.get"),
    post=_not_implemented("te.net.post"),
    websocket=_not_implemented("te.net.websocket"),
    Server=_not_implemented("te.net.Server"),
    Client=_not_implemented("te.net.Client"),
)
web = _submodule("web", open=_not_implemented("te.web.open"))
media = _submodule("media", Video=_not_implemented("te.media.Video"))

from . import ui  # noqa: E402

#: The values of `te.time`, `te.dt`, `te.frame` and `te.fps`, read each time.
_COMPUTED = ("time", "dt", "frame", "fps")


#: What `from te import *` gives: the names of the API.
__all__ = sorted(
    name
    for name in globals()
    if not name.startswith("_")
    and name not in ("Screen", "Caps", "Mouse", "Clipboard", "Gamepad", "Music")
)


def __getattr__(name):
    if name in _COMPUTED:
        return _core.clock(name)
    raise AttributeError(f"module 'te' has no attribute '{name}'")


def __dir__():
    return sorted([name for name in globals() if not name.startswith("_")] + list(_COMPUTED))
