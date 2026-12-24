# Every node class with its properties as it is made, what setting them takes, and the errors.
import te
from te import color, shapes, vec2, vec3


def check(call):
    try:
        print(type(call()).__name__)
    except (AttributeError, IndexError, TypeError, ValueError, FileNotFoundError, KeyError) as e:
        print(type(e).__name__ + ":", e)


def show(node, names):
    print(type(node).__name__, node.name, end=" ")
    for name in names.split():
        value = getattr(node, name)
        if name in ("mesh", "material") and value is not None:
            value = type(value).__name__
        print(f"{name}={value}", end=" ")
    print()


common = "visible paused is_inside_tree parent children"
flat = "position global_position rotation scale z"
deep = "position global_position rotation quaternion scale"
show(te.Node(), common)
show(te.Node("given"), "name")
show(te.Node2D(), flat)
show(te.Sprite(), "image frame flip_x flip_y tint centered")
show(te.AnimatedSprite(), "animations flip_x flip_y tint centered")
show(te.Label(), "text fg bg align pixel_font")
show(te.TileMap(), "tileset solid_ids layer")
show(te.Camera2D(), "zoom")
show(te.Particles(), "amount lifetime velocity spread gravity color_ramp emitting")
show(te.AudioSource(), "sound volume pitch loop spatial")
show(te.Timer(), "wait_time one_shot")
show(te.Node3D(), deep)
show(te.Camera3D(), "fov near far current orthographic size renderer")
show(te.MeshInstance(), "mesh material cast_shadow")
show(te.DirectionalLight(), "color energy direction")
show(te.PointLight(), "color energy range")
show(te.SpotLight(), "color energy range angle direction")
show(te.AmbientLight(), "color energy")
show(te.Billboard(), "size texture tint upright")
show(te.Environment(), "sky fog ambient")
show(te.GridMap(["11", "1."], name="grid"), "name")
show(te.Area(), "shape layer mask")
show(te.Area3D(), "shape layer mask")
show(te.Body(), "shape kind layer mask velocity on_floor on_wall on_ceiling")
show(te.Body3D(), "shape kind layer mask velocity on_floor on_wall on_ceiling")

node = te.Node3D()
node.rotation = vec3(0.1, 0.2, 0.3)
node.position.x += 2
node.scale *= 2
node.global_position = vec3(1, 2, 3)
node.quaternion = te.quat.from_euler(0, 1, 0)
print(node.position, node.rotation, node.scale, node.quaternion)
node.look_at(vec3(0, 0, 0))
print(node.forward(), node.right(), node.up(), node.basis())

sky = te.Environment(sky=color("navy"), fog={"color": te.GRAY, "start": 1, "end": 5})
print(sky.sky, sky.fog)
sky.sky = (te.BLACK, te.WHITE, te.RED)
print(sky.sky)
sky.sky = None
sky.fog = None
sky.ambient = color(1, 2, 3)
print(sky.sky, sky.fog, sky.ambient)

mesh = te.MeshInstance(te.Mesh.cube(), te.Material(color=te.RED))
material = mesh.material
material.color = te.BLUE
material.emissive = te.GREEN
material.shading = "flat"
material.double_sided = 1
material.wireframe = True
print(mesh.material is material, material.color, material.emissive, material.texture,
      material.shading, material.double_sided, material.wireframe)
image = te.Image.new(4, 4, te.RED)
material.texture = image
billboard = te.Billboard(texture=image, size=vec2(2, 3))
print(material.texture is image, billboard.texture is image, billboard.size)
for made in [te.Mesh.sphere(), te.Mesh.plane(2), te.Mesh.cylinder(1, 2),
             te.Mesh.from_arrays([vec3(), vec3(1, 0, 0), vec3(0, 1, 0)], [0, 1, 2])]:
    mesh.mesh = made
    print(mesh.mesh is made, type(made).__name__)

grid = te.GridMap([[1, 1], [0, 2]], walls=[te.RED, te.BLUE], floor=te.GRAY)
print(grid.get(1, 1), grid.get(9, 9))
grid.set(0, 1, 1)
print(grid.get(0, 1), grid.slide(vec3(1.5, 0, 1.5), vec3(1, 0, 0), 0.2))

root = te.Node(name="root")
a = root.add(te.Node(name="a"))
b = a.add(te.Node2D(name="b"))
print(root.find("a/b") is b, root.find("b") is b, root.find("a/..") is root, root.find("x"))
print([n.name for n in root.find_all(te.Node)], [n.name for n in root.find_all(te.Node2D)])
print(b.parent is a, a.parent is root, root.parent, [n.name for n in root.children])
a.remove(b)
print(b.parent, a.children)

for wrong in [
    lambda: te.Node(1),
    lambda: te.Node("a", "b"),
    lambda: te.Node(title="x"),
    lambda: te.Node2D(1, 2),
    lambda: te.Sprite(position=1),
    lambda: te.Sprite(frame="x"),
    lambda: te.Label(text=3),
    lambda: te.Camera3D(fov="wide"),
    lambda: te.Camera3D(renderer="voxel2"),
    lambda: te.MeshInstance(mesh=1),
    lambda: te.MeshInstance(material=te.RED),
    lambda: te.PointLight(color="red"),
    lambda: te.Billboard(texture=1),
    lambda: te.Billboard(size=vec3()),
    lambda: te.Environment(sky=1),
    lambda: te.Environment(sky=(te.RED, te.RED)),
    lambda: te.Environment(fog={"nope": 1}),
    lambda: te.Environment(fog=3),
    lambda: te.Node3D(rotation=vec2()),
    lambda: te.Node3D(quaternion=vec3()),
    lambda: te.Node3D().look_at(vec2()),
    lambda: te.Camera3D().screen_to_ray(1),
    lambda: root.add(root),
    lambda: root.add(a),
    lambda: a.add(root),
    lambda: a.remove(root),
    lambda: root.remove(3),
    lambda: root.find(3),
    lambda: root.add_to_group(3),
    lambda: te.get_group(),
    lambda: te.get_group(1),
    lambda: setattr(root, "name", 3),
    lambda: setattr(root, "parent", a),
    lambda: setattr(root, "children", []),
    lambda: setattr(root, "is_inside_tree", True),
    lambda: setattr(te.Body(), "on_floor", True),
    lambda: setattr(te.App(), "root", root),
    lambda: te.TileMap().set(0, 0, 0),
    lambda: te.TileMap().get(0),
    lambda: te.Camera2D().follow(3),
    lambda: te.Camera2D().shake(1),
    lambda: te.Particles(amount=-1),
    lambda: te.Particles(color_ramp=[1]),
    lambda: te.Particles().burst(),
    lambda: te.AudioSource(sound=3),
    lambda: te.AudioSource(volume="x"),
    lambda: te.Timer(wait_time=0),
    lambda: te.Timer().start(1),
    lambda: te.AnimatedSprite(animations=1),
    lambda: te.AnimatedSprite(animations={1: 2}),
    lambda: te.AnimatedSprite(animations={"a": (1, [0], 1)}),
    lambda: te.AnimatedSprite(animations={"a": 1}),
    lambda: te.AnimatedSprite().play(1),
    lambda: te.Area(shape=1),
    lambda: te.Area(layer="x"),
    lambda: te.Area(mask=-1),
    lambda: te.Body(kind=1),
    lambda: te.Body().move_and_slide(1),
    lambda: shapes.Rect(1),
    lambda: shapes.Circle("r"),
    lambda: shapes.Box(1),
    lambda: shapes.Capsule(2, 1),
    lambda: te.physics.raycast(vec2()),
    lambda: te.physics.raycast(1, 2),
    lambda: te.physics.raycast(vec2(), vec2(1, 0), mask="x"),
    lambda: te.physics.raycast(vec2(), vec2(1, 0), exclude=3),
    lambda: te.physics.overlap(shapes.Circle(1), 1),
    lambda: te.GridMap([[1], "a"]),
    lambda: te.GridMap(cells=["#"], walls=[1]),
    lambda: te.GridMap(cells=["1"], walls=[1]),
    lambda: te.GridMap().get(0),
    lambda: te.Mesh.cube("a"),
    lambda: te.Mesh.sphere(1, 2.5),
    lambda: te.Mesh.from_arrays([1], [0]),
    lambda: te.Mesh.load("nothing.obj"),
    lambda: te.Mesh.load(3),
    lambda: te.Material(shading="shiny"),
    lambda: te.Material(color=1),
    lambda: te.Material(1, 2, 3, 4, 5, 6, 7),
]:
    check(wrong)
