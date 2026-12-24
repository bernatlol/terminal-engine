# A textured cube that spins, with two moons around it. The textures are made here, in code.
# Run it with: tern run examples/tern/cube
import math

import te
from te import (Camera3D, DirectionalLight, Environment, Material, Mesh, MeshInstance, Node,
                PointLight, color, vec3)

MODES = ["ascii", "half", "quadrant", "sextant", "braille", "octant", "mosaic"]


def crate_texture():
    """A wooden crate: planks, a frame and two braces that cross."""
    size = 32
    image = te.Image.new(size, size, color("#c8772f"))
    for y in range(size):
        for x in range(size):
            edge = min(x, y, size - 1 - x, size - 1 - y)
            brace = min(abs(x - y), abs(x + y - size + 1))
            if edge < 5:
                shade = "#ffd27a" if edge in (1, 2) else "#8a4b1f"
                image.set(x, y, color(shade))
            elif brace < 3:
                image.set(x, y, color("#f4b254" if brace < 2 else "#7a3f18"))
            elif y % 7 == 0:
                image.set(x, y, color("#9a551f"))
    for x in (2, 29):
        for y in (2, 29):
            image.set(x, y, color("#5b2f10"))
    return image


def floor_texture():
    image = te.Image.new(64, 64, color("#1d2a4a"))
    for y in range(64):
        for x in range(64):
            if (x // 8 + y // 8) % 2 == 0:
                image.set(x, y, color("#34497a"))
    return image


class Cube(MeshInstance):
    def __init__(self):
        super().__init__(Mesh.cube(1.5), Material(texture=crate_texture()), name="Cube")
        self.turn = 0.7             # radians a second, around Y
        self.tumble = 0.45          # and around X
        self.spinning = True

    def update(self, dt):
        if self.spinning:
            self.rotation.y += self.turn * dt
            self.rotation.x += self.tumble * dt


class Moon(MeshInstance):
    def __init__(self, size, tint, distance, speed, phase, tilt):
        super().__init__(Mesh.sphere(size, 16), Material(color=color(tint), shading="gouraud"))
        self.distance = distance
        self.speed = speed
        self.angle = phase
        self.tilt = tilt
        self.place()

    def place(self):
        x = math.cos(self.angle) * self.distance
        z = math.sin(self.angle) * self.distance
        self.position = vec3(x, math.sin(self.angle) * self.tilt, z)

    def update(self, dt):
        self.angle += self.speed * dt
        self.place()


class Controls(Node):
    """Reads the keys and the mouse, and writes the text over the picture."""

    def __init__(self, cube, camera):
        super().__init__()
        self.cube = cube
        self.camera = camera
        self.distance = 4.4

    def update(self, dt):
        if te.key_pressed("q") or te.key_pressed("esc"):
            app.quit()
            return
        cube = self.cube
        if te.key_pressed("space"):
            cube.spinning = not cube.spinning
            te.beep(520 if cube.spinning else 300, 0.06, "triangle", 0.3)
        if te.key_pressed("f"):
            cube.material.wireframe = not cube.material.wireframe
            te.beep(700, 0.05, "square", 0.2)
        for i, name in enumerate(MODES):
            if te.key_pressed(str(i + 1)):
                te.screen.set_mode(name)
        cube.rotation.y += te.axis("left", "right") * 2.2 * dt
        cube.rotation.x += te.axis("up", "down") * 2.2 * dt
        if te.mouse.down("left"):
            cube.rotation.y += te.mouse.dx * 0.03 * 80 / te.screen.width
            cube.rotation.x += te.mouse.dy * 0.03 * 80 / te.screen.width
        self.distance += te.axis("w", "s") * 3.0 * dt - te.mouse.wheel * 0.4
        self.distance = te.clamp(self.distance, 2.6, 9.0)
        self.camera.position = vec3(0, self.distance * 0.32, self.distance)
        self.camera.look_at(vec3(0, -0.15, 0))

    def draw(self):
        cols, rows = te.screen.cols, te.screen.rows
        te.text(1, 0, "SPINNING CUBE", fg=color("#ffd27a"), bold=True)
        mode = te.screen.mode
        te.text(cols - len(mode) - 7, 0, f"mode: {mode}", fg=color("#9fb4e8"))
        keys = "Arrows/drag: turn  W/S: zoom  Space: stop  F: wires  1-7: mode  Q: quit"
        te.text((cols - len(keys)) // 2, rows - 1, keys, fg=color("#c8d4f8"))


app = te.App(title="Spinning cube", mode="half")
world = app.root
world.add(Environment(sky=(color("#0a0f24"), color("#24345e"), color("#0a0f24")),
                      ambient=color(70, 70, 90)))
world.add(DirectionalLight(direction=vec3(-0.6, -1.0, -0.7), energy=1.0))
world.add(PointLight(position=vec3(-2.5, 1.0, 2.0), color=color("#5aa0ff"), energy=1.2, range=7))
floor = world.add(MeshInstance(Mesh.plane(14), Material(texture=floor_texture())))
floor.position.y = -1.5
cube = world.add(Cube())
cube.rotation.x = 0.35
cube.rotation.y = 0.6
world.add(Moon(0.22, "#ff6b8a", 2.1, 0.9, 0.3, 0.6))
world.add(Moon(0.14, "#7ee8ff", 1.7, -1.5, 2.6, -0.5))
camera = world.add(Camera3D(position=vec3(0, 1.4, 4.4), fov=te.rad(55), current=True))
camera.look_at(vec3(0, -0.15, 0))
world.add(Controls(cube, camera))
app.run()
