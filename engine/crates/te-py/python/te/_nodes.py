"""The node classes (`docs/API.md` §8). Each object holds the handle of its node in the engine; what
a node was given as an object (a picture, a sheet, a sound, a shape) is kept here, so that reading
it back gives that very object."""

import builtins

from . import _core
from ._bind import bind
from ._runtime import ReadOnly
from ._time import Signal

VIRTUALS = ("ready", "update", "fixed_update", "draw", "input", "exit")

#: The names every node takes.
NODE = ("name", "visible", "paused")
#: The names every node of the 2D tree takes.
PLACE2 = ("position", "global_position", "rotation", "scale", "z")
#: The names every node of the 3D tree takes.
PLACE3 = ("position", "global_position", "rotation", "quaternion", "scale")


def init(self, args, kwargs, positional, known):
    """The constructor of a class of the engine: `positional` names what may be given by
    position, and `known` what may be given by name."""
    kind = type(self).__name__
    if len(args) > len(positional):
        raise TypeError(
            f"{kind}() takes at most {len(positional)} positional arguments ({len(args)} given)"
        )
    settings = {name: value for name, value in zip(positional, args) if value is not None}
    for name, value in kwargs.items():
        if name not in known:
            raise TypeError(f"{kind}() got an unexpected keyword argument '{name}'")
        if name in settings:
            raise TypeError(f"{kind}() got multiple values for argument '{name}'")
        settings[name] = value
    if "name" not in settings:
        _core.node_set_name(self._te_node, kind)
    for name, value in settings.items():
        setattr(self, name, value)


def handle(value, what):
    """The handle of a node given as an argument."""
    if not isinstance(value, Node):
        raise TypeError(f"{what} must be a node")
    return value._te_node


def name_unnamed(node):
    """A class that did not call its base has the name of the class anyway."""
    if not _core.node_name(node._te_node):
        _core.node_set_name(node._te_node, type(node).__name__)


def _view(name):
    return property(
        lambda self: _core.view(self._te_node, name),
        lambda self, value: _core.assign(self._te_node, name, value),
    )


def _value2(name):
    return property(
        lambda self: _core.get2d(self._te_node, name),
        lambda self, value: _core.set2d(self._te_node, name, value),
    )


def _value3(name):
    return property(
        lambda self: _core.get3d(self._te_node, name),
        lambda self, value: _core.set3d(self._te_node, name, value),
    )


def _flag(name, settable=True):
    def get(self):
        return _core.node_flag(self._te_node, name)

    if not settable:
        return ReadOnly(get)
    return property(get, lambda self, value: _core.node_set_flag(self._te_node, name, value))


def _made(name, get, put):
    """A property that reads with `get(handle)` and writes with `put(handle, value)`."""
    result = property(
        lambda self: get(self._te_node),
        lambda self, value: put(self._te_node, value),
    )
    result.__set_name__(None, name)
    return result


class Node:
    """The base of the node tree."""

    _te_builtin = True
    #: The class of the engine that a class derives from, and whether it is a widget.
    _te_class = "Node"
    _te_widget = False

    def __new__(cls, *args, **kwargs):
        self = object.__new__(cls)
        self.__dict__["_te_node"] = _core.node_create(cls._te_class, cls._te_widget)
        return self

    def __init__(self, /, *args, **kwargs):
        (name,) = bind(args, kwargs, "Node", ("name",))
        if name is None:
            name = type(self).__name__
        elif not isinstance(name, str):
            raise TypeError(f"Node: name must be a str, not {type(name).__name__}")
        _core.node_set_name(self._te_node, name)

    def __setattr__(self, name, value):
        object.__setattr__(self, name, value)
        # The engine is told when a method it calls is replaced on a node.
        if name in VIRTUALS:
            _core.node_assigned(self._te_node, self, name)

    def __reduce_ex__(self, protocol):
        raise TypeError("a node cannot be copied or pickled")

    def add(self, /, *args, **kwargs):
        (child,) = bind(args, kwargs, "Node.add", ("n",), 1)
        node = handle(child, "Node.add: n")
        name_unnamed(child)
        _core.node_add(self._te_node, self, node, child)
        return child

    def remove(self, /, *args, **kwargs):
        (child,) = bind(args, kwargs, "Node.remove", ("n",), 1)
        _core.node_remove(self._te_node, handle(child, "Node.remove: n"))

    def find(self, /, *args, **kwargs):
        (path,) = bind(args, kwargs, "Node.find", ("path",), 1)
        if not isinstance(path, str):
            raise TypeError(f"Node.find: path must be a str, not {type(path).__name__}")
        return _core.node_find(self._te_node, path)

    def find_all(self, /, *args, **kwargs):
        (kind,) = bind(args, kwargs, "Node.find_all", ("type",), 1)
        if not isinstance(kind, builtins.type):
            raise TypeError("Node.find_all: type must be a class")
        return [node for node in _core.node_descendants(self._te_node) if isinstance(node, kind)]

    def queue_free(self, /, *args, **kwargs):
        bind(args, kwargs, "Node.queue_free", ())
        _core.node_queue_free(self._te_node)

    def add_to_group(self, /, *args, **kwargs):
        (group,) = bind(args, kwargs, "Node.add_to_group", ("g",), 1)
        if not isinstance(group, str):
            raise TypeError(f"Node.add_to_group: g must be a str, not {type(group).__name__}")
        _core.node_add_to_group(self._te_node, group)

    # The virtual methods of the base class do nothing, so that `super().update(dt)` works.
    def ready(self, /, *args, **kwargs):
        pass

    def update(self, /, *args, **kwargs):
        pass

    def fixed_update(self, /, *args, **kwargs):
        pass

    def draw(self, /, *args, **kwargs):
        pass

    def input(self, /, *args, **kwargs):
        pass

    def exit(self, /, *args, **kwargs):
        pass

    @property
    def name(self):
        return _core.node_name(self._te_node) or type(self).__name__

    @name.setter
    def name(self, value):
        _core.node_set_name(self._te_node, value)

    @ReadOnly
    def parent(self):
        return _core.node_parent(self._te_node)

    @ReadOnly
    def children(self):
        return _core.node_children(self._te_node)

    visible = _flag("visible")
    paused = _flag("paused")
    is_inside_tree = _flag("is_inside_tree", settable=False)


# ----- 2D and game nodes -----


class Node2D(Node):
    _te_builtin = True
    _te_class = "Node2D"

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("name",), NODE + PLACE2)

    position = _view("position")
    global_position = _view("global_position")
    scale = _view("scale")
    rotation = _value2("rotation")
    z = _made("z", _core.node_z, _core.node_set_z)


class Sprite(Node2D):
    _te_builtin = True
    _te_class = "Sprite"

    def __init__(self, /, *args, **kwargs):
        own = ("image", "frame", "flip_x", "flip_y", "tint", "centered")
        init(self, args, kwargs, ("image",), NODE + PLACE2 + own)

    @property
    def image(self):
        picture = _core.sprite_image(self._te_node)
        # A picture has one object; a sheet is the one that was given.
        if isinstance(picture, str):
            return self.__dict__.get("_te_image")
        return picture

    @image.setter
    def image(self, value):
        _core.set_sprite_image(self._te_node, value)
        self.__dict__["_te_image"] = value

    frame = _value2("frame")
    flip_x = _value2("flip_x")
    flip_y = _value2("flip_y")
    tint = _value2("tint")
    centered = _value2("centered")


class AnimatedSprite(Node2D):
    _te_builtin = True
    _te_class = "AnimatedSprite"
    finished = Signal()

    def __init__(self, /, *args, **kwargs):
        own = ("animations", "flip_x", "flip_y", "tint", "centered")
        init(self, args, kwargs, ("animations",), NODE + PLACE2 + own)

    @property
    def animations(self):
        """A new dict each time: changing what was read changes nothing."""
        _core.check_animations(self._te_node)
        kept = self.__dict__.get("_te_animations", {})
        return {name: (sheet, list(frames), fps) for name, (sheet, frames, fps) in kept.items()}

    @animations.setter
    def animations(self, value):
        self.__dict__["_te_animations"] = _core.set_animations(self._te_node, value)

    def play(self, /, *args, **kwargs):
        _core.play_animation(self._te_node, *args, **kwargs)

    flip_x = _value2("flip_x")
    flip_y = _value2("flip_y")
    tint = _value2("tint")
    centered = _value2("centered")


class Label(Node2D):
    _te_builtin = True
    _te_class = "Label"

    def __init__(self, /, *args, **kwargs):
        own = ("text", "fg", "bg", "align", "pixel_font")
        init(self, args, kwargs, ("text",), NODE + PLACE2 + own)

    text = _value2("text")
    fg = _value2("fg")
    bg = _value2("bg")
    align = _value2("align")
    pixel_font = _made("pixel_font", _core.pixel_font, _core.set_pixel_font)


class TileMap(Node2D):
    _te_builtin = True
    _te_class = "TileMap"

    def __init__(self, /, *args, **kwargs):
        own = ("tileset", "solid_ids", "layer")
        init(self, args, kwargs, ("tileset",), NODE + PLACE2 + own)

    @property
    def tileset(self):
        return self.__dict__.get("_te_tileset") if _core.has_tileset(self._te_node) else None

    @tileset.setter
    def tileset(self, value):
        _core.set_tileset(self._te_node, value)
        self.__dict__["_te_tileset"] = value

    def set(self, /, *args, **kwargs):
        _core.set_tile(self._te_node, *args, **kwargs)

    def get(self, /, *args, **kwargs):
        return _core.get_tile(self._te_node, *args, **kwargs)

    solid_ids = _made("solid_ids", _core.solid_ids, _core.set_solid_ids)
    layer = _value2("layer")


class Camera2D(Node2D):
    _te_builtin = True
    _te_class = "Camera2D"

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("name",), NODE + PLACE2 + ("zoom",))

    def follow(self, /, *args, **kwargs):
        _core.follow(self._te_node, *args, **kwargs)

    def shake(self, /, *args, **kwargs):
        _core.shake(self._te_node, *args, **kwargs)

    zoom = _value2("zoom")


class Particles(Node2D):
    _te_builtin = True
    _te_class = "Particles"

    def __init__(self, /, *args, **kwargs):
        own = ("amount", "lifetime", "velocity", "spread", "gravity", "color_ramp", "emitting")
        init(self, args, kwargs, ("name",), NODE + PLACE2 + own)

    def burst(self, /, *args, **kwargs):
        _core.burst(self._te_node, *args, **kwargs)

    amount = _value2("amount")
    lifetime = _value2("lifetime")
    velocity = _view("velocity")
    spread = _value2("spread")
    gravity = _view("gravity")
    color_ramp = _made("color_ramp", _core.color_ramp, _core.set_color_ramp)
    emitting = _value2("emitting")


class AudioSource(Node):
    _te_builtin = True
    _te_class = "AudioSource"

    def __init__(self, /, *args, **kwargs):
        own = ("sound", "volume", "pitch", "loop", "spatial")
        init(self, args, kwargs, ("sound",), NODE + own)

    @property
    def sound(self):
        return self.__dict__.get("_te_sound") if _core.has_sound(self._te_node) else None

    @sound.setter
    def sound(self, value):
        _core.set_sound(self._te_node, value)
        self.__dict__["_te_sound"] = value

    def play(self, /, *args, **kwargs):
        _core.node_do(self._te_node, "AudioSource.play", *args, **kwargs)

    def stop(self, /, *args, **kwargs):
        _core.node_do(self._te_node, "AudioSource.stop", *args, **kwargs)

    volume = _value2("volume")
    pitch = _value2("pitch")
    loop = _value2("loop")
    spatial = _value2("spatial")


class Timer(Node):
    _te_builtin = True
    _te_class = "Timer"
    timeout = Signal()

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("wait_time",), NODE + ("wait_time", "one_shot"))

    def start(self, /, *args, **kwargs):
        _core.node_do(self._te_node, "Timer.start", *args, **kwargs)

    def stop(self, /, *args, **kwargs):
        _core.node_do(self._te_node, "Timer.stop", *args, **kwargs)

    wait_time = _value2("wait_time")
    one_shot = _value2("one_shot")


# ----- 3D nodes -----


class Node3D(Node):
    _te_builtin = True
    _te_class = "Node3D"

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("name",), NODE + PLACE3)

    position = _view("position")
    global_position = _view("global_position")
    rotation = _view("rotation")
    scale = _view("scale")
    quaternion = _made("quaternion", _core.quaternion, _core.set_quaternion)

    def look_at(self, /, *args, **kwargs):
        _core.look_at(self._te_node, *args, **kwargs)

    def forward(self):
        return _core.direction(self._te_node, "forward")

    def right(self):
        return _core.direction(self._te_node, "right")

    def up(self):
        return _core.direction(self._te_node, "up")

    def basis(self):
        return _core.basis(self._te_node)


class Camera3D(Node3D):
    _te_builtin = True
    _te_class = "Camera3D"

    def __init__(self, /, *args, **kwargs):
        own = ("fov", "near", "far", "current", "orthographic", "size", "renderer")
        init(self, args, kwargs, ("name",), NODE + PLACE3 + own)

    def screen_to_ray(self, /, *args, **kwargs):
        return _core.screen_to_ray(self._te_node, *args, **kwargs)

    fov = _value3("fov")
    near = _value3("near")
    far = _value3("far")
    current = _value3("current")
    orthographic = _value3("orthographic")
    size = _value3("size")
    renderer = _made("renderer", _core.renderer, _core.set_renderer)


class MeshInstance(Node3D):
    _te_builtin = True
    _te_class = "MeshInstance"

    def __init__(self, /, *args, **kwargs):
        own = ("mesh", "material", "cast_shadow")
        init(self, args, kwargs, ("mesh", "material"), NODE + PLACE3 + own)

    @property
    def mesh(self):
        return _core.mesh_get(self._te_node)

    @mesh.setter
    def mesh(self, value):
        _core.mesh_set(self._te_node, value)
        self.__dict__["_te_mesh"] = value

    @property
    def material(self):
        return _core.material_get(self._te_node)

    @material.setter
    def material(self, value):
        _core.material_set(self._te_node, value)
        self.__dict__["_te_material"] = value

    cast_shadow = _value3("cast_shadow")


class DirectionalLight(Node3D):
    _te_builtin = True
    _te_class = "DirectionalLight"

    def __init__(self, /, *args, **kwargs):
        own = ("color", "energy", "direction")
        init(self, args, kwargs, ("name",), NODE + PLACE3 + own)

    color = _value3("color")
    energy = _value3("energy")
    direction = _view("direction")


class PointLight(Node3D):
    _te_builtin = True
    _te_class = "PointLight"

    def __init__(self, /, *args, **kwargs):
        own = ("color", "energy", "range")
        init(self, args, kwargs, ("name",), NODE + PLACE3 + own)

    color = _value3("color")
    energy = _value3("energy")
    range = _value3("range")


class SpotLight(Node3D):
    _te_builtin = True
    _te_class = "SpotLight"

    def __init__(self, /, *args, **kwargs):
        own = ("color", "energy", "range", "angle", "direction")
        init(self, args, kwargs, ("name",), NODE + PLACE3 + own)

    color = _value3("color")
    energy = _value3("energy")
    range = _value3("range")
    angle = _value3("angle")
    direction = _view("direction")


class AmbientLight(Node3D):
    _te_builtin = True
    _te_class = "AmbientLight"

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("name",), NODE + PLACE3 + ("color", "energy"))

    color = _value3("color")
    energy = _value3("energy")


class Billboard(Node3D):
    _te_builtin = True
    _te_class = "Billboard"

    def __init__(self, /, *args, **kwargs):
        own = ("size", "texture", "tint", "upright")
        init(self, args, kwargs, ("name",), NODE + PLACE3 + own)

    size = _view("size")

    @property
    def texture(self):
        return _core.texture_get(self._te_node)

    @texture.setter
    def texture(self, value):
        _core.texture_set(self._te_node, value)
        self.__dict__["_te_texture"] = value

    tint = _value3("tint")
    upright = _value3("upright")


class Environment(Node):
    _te_builtin = True
    _te_class = "Environment"

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("name",), NODE + ("sky", "fog", "ambient"))

    @property
    def sky(self):
        return _core.sky_get(self._te_node)

    @sky.setter
    def sky(self, value):
        if value is not None and not isinstance(value, _core.color):
            # An iterable is read once.
            try:
                value = tuple(value)
            except TypeError:
                pass
        _core.sky_set(self._te_node, value)
        self.__dict__["_te_sky"] = value

    fog = _made("fog", _core.fog_get, _core.fog_set)
    ambient = _value3("ambient")


class GridMap(Node):
    _te_builtin = True
    _te_class = "GridMap"

    def __init__(self, /, *args, **kwargs):
        # The node made with the object gives way to the one with the map.
        self.__dict__["_te_node"] = _core.grid_create(type(self).__name__, args, kwargs)
        # The pictures of the map stay while it uses them.
        self.__dict__["_te_surfaces"] = (args, kwargs)

    def get(self, /, *args, **kwargs):
        return _core.grid_get(self._te_node, *args, **kwargs)

    def set(self, /, *args, **kwargs):
        _core.grid_set(self._te_node, *args, **kwargs)

    def slide(self, /, *args, **kwargs):
        return _core.grid_slide(self._te_node, *args, **kwargs)


# ----- Shapes, areas, bodies and queries -----


class _Shape:
    """A shape of `te.shapes`, which cannot change."""

    _te_kind = ""

    def __init__(self, /, *args, **kwargs):
        self._te_shape = _core.shape(self._te_kind, *args, **kwargs)

    def __repr__(self):
        return repr(self._te_shape)

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        return self


class Rect(_Shape):
    _te_kind = "Rect"


class Circle(_Shape):
    _te_kind = "Circle"


class Box(_Shape):
    _te_kind = "Box"


class Sphere(_Shape):
    _te_kind = "Sphere"


class Capsule(_Shape):
    _te_kind = "Capsule"


def _shape_property():
    def get(self):
        return self.__dict__.get("_te_shape_given") if _core.has_shape(self._te_node) else None

    def put(self, value):
        _core.set_shape(self._te_node, value)
        self.__dict__["_te_shape_given"] = value

    return property(get, put)


def _body(name, settable=True):
    def get(self):
        return _core.body_get(self._te_node, name)

    if not settable:
        return ReadOnly(get)
    return property(get, lambda self, value: _core.body_set(self._te_node, name, value))


_AREA = ("shape", "layer", "mask")
_BODY = ("shape", "kind", "layer", "mask", "velocity")


class Area(Node2D):
    _te_builtin = True
    _te_class = "Area"
    body_entered = Signal()
    body_exited = Signal()

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("shape",), NODE + PLACE2 + _AREA)

    shape = _shape_property()
    layer = _body("layer")
    mask = _body("mask")


class Area3D(Node3D):
    _te_builtin = True
    _te_class = "Area3D"
    body_entered = Signal()
    body_exited = Signal()

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("shape",), NODE + PLACE3 + _AREA)

    shape = _shape_property()
    layer = _body("layer")
    mask = _body("mask")


class Body(Node2D):
    _te_builtin = True
    _te_class = "Body"

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("shape",), NODE + PLACE2 + _BODY)

    def move_and_slide(self, /, *args, **kwargs):
        _core.node_do(self._te_node, "Body.move_and_slide", *args, **kwargs)

    shape = _shape_property()
    layer = _body("layer")
    mask = _body("mask")
    kind = _body("kind")
    velocity = _view("velocity")
    on_floor = _body("on_floor", settable=False)
    on_wall = _body("on_wall", settable=False)
    on_ceiling = _body("on_ceiling", settable=False)


class Body3D(Node3D):
    _te_builtin = True
    _te_class = "Body3D"

    def __init__(self, /, *args, **kwargs):
        init(self, args, kwargs, ("shape",), NODE + PLACE3 + _BODY)

    def move_and_slide(self, /, *args, **kwargs):
        _core.node_do(self._te_node, "Body.move_and_slide", *args, **kwargs)

    shape = _shape_property()
    layer = _body("layer")
    mask = _body("mask")
    kind = _body("kind")
    velocity = _view("velocity")
    on_floor = _body("on_floor", settable=False)
    on_wall = _body("on_wall", settable=False)
    on_ceiling = _body("on_ceiling", settable=False)


class Hit:
    """What `te.physics.raycast` gives."""

    def __init__(self, node, point, normal, distance):
        self.node = node
        self.point = point
        self.normal = normal
        self.distance = distance


def raycast(*args, **kwargs):
    found = _core.raycast(*args, **kwargs)
    return None if found is None else Hit(*found)
