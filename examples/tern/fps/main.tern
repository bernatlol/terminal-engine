# Vault Run: a small first-person shooter. Walls and crates that stop you, a camera on the player, rays
# to shoot and to see, and guards whose decisions are coroutines (async and await). Beat the three
# guards, then walk out through the door.
# Run it with: tern run examples/tern/fps
import math
import random

import te
from te import (Area3D, Body3D, Camera3D, DirectionalLight, Environment, Image, Material, Mesh,
                MeshInstance, Node, Node2D, Node3D, PointLight, color, shapes, vec3)

# Squares of 2 by 2 meters, seen from above. '#' wall, 'c' crate, 'e' guard, 'S' start, 'h' health,
# 'a' ammunition, 'D' the door, 'X' the way out.
LEVEL = [
    "##############",
    "#S....#....h.#",
    "#.....#......#",
    "#..c.......e.#",
    "#.....#..c...#",
    "##.####......#",
    "#.....#..c..a#",
    "#..e.....c...#",
    "#.....#......#",
    "#.c...#...e.##",
    "#.....#....DX#",
    "##############",
]
CELL = 2.0
WALLS_HIGH = 3.0
EYES = 0.65             # above the middle of the player
SPEED = 3.8
GUARD_SPEED = 1.7
MOST_AMMO = 40

WORLD, PLAYER, GUARD = 1, 2, 4


def middle(column, row, y=0.0):
    return vec3((column + 0.5) * CELL, y, (row + 0.5) * CELL)


def squares():
    for row, line in enumerate(LEVEL):
        for column, what in enumerate(line):
            yield column, row, what


def picture(paint, size=16):
    """A square texture; `paint(x, y, noise)` gives each pixel as (red, green, blue)."""
    image = Image.new(size, size, te.BLACK)
    dice = random.Random(7)
    for y in range(size):
        for x in range(size):
            red, green, blue = paint(x, y, dice.randint(-10, 10))
            image.set(x, y, color(*(int(te.clamp(v, 0, 255)) for v in (red, green, blue))))
    return image


def stone(x, y, n):
    if y % 8 == 0 or (x + y // 8 * 4) % 8 == 0:
        return 52 + n, 54 + n, 70 + n
    return 126 + n, 132 + n, 162 + n


def wood(x, y, n):
    if x < 2 or x > 13 or y < 2 or y > 13 or abs(x - y) < 2:
        return 120 + n, 76 + n, 38 + n
    return 196 + n, 140 + n, 70 + n


def stripes(x, y, n):
    if (x + y) // 4 % 2 == 0:
        return 240 + n, 190 + n, 40 + n
    return 58 + n, 48 + n, 40 + n


def textured(paint):
    return Material(texture=picture(paint), shading="flat")


def plain(tint, shading="flat", emissive=None):
    if emissive is None:
        return Material(color=color(tint), shading=shading)
    return Material(color=color(tint), shading=shading, emissive=color(emissive))


SKIN = color("#e07a5f")
SHIRT = color("#c0394b")

pew = te.synth.Voice("square", adsr=(0.002, 0.09, 0.0, 0.05))


class Solid(Body3D):
    """A box that stops bodies and rays."""

    def __init__(self, center, size):
        super().__init__(shapes.Box(size), kind="static", position=center, layer=WORLD)


class Player(Body3D):
    def __init__(self, at):
        super().__init__(shapes.Capsule(0.35, 1.7), position=at, layer=PLAYER, mask=WORLD | GUARD)
        self.rotation.y = -math.pi * 3 / 4
        self.eyes = self.add(Camera3D(position=vec3(0, EYES, 0), fov=te.rad(70), near=0.08,
                                      current=True))
        self.rest = 0.0         # time left before the next shot
        self.recharge = 0.0

    def fixed_update(self, dt):
        if game.state != "play":
            return
        keys = te.key_down
        # A terminal that does not say when a key is let go turns more gently, to be able to aim.
        turn = 2.4 if te.caps.key_release else 1.5
        turning = int(keys("left")) - int(keys("right"))
        self.rotation.y += turning * turn * dt - te.mouse.dx * 0.05
        ahead = int(keys("w") or keys("up")) - int(keys("s") or keys("down"))
        aside = int(keys("d")) - int(keys("a"))
        walk = self.forward() * ahead + self.right() * aside
        if walk.length() > 1:
            walk = walk.normalized()
        self.velocity.x = walk.x * SPEED
        self.velocity.z = walk.z * SPEED
        self.velocity.y -= 18.0 * dt
        self.move_and_slide()

        self.rest -= dt
        fire = (te.key_pressed("space") or te.key_pressed("f") or te.key_pressed("enter")
                or te.mouse.pressed("left"))
        if fire and self.rest <= 0:
            self.shoot()
        # Never stuck without ammunition: a few rounds come back by themselves.
        if game.ammo < 4:
            self.recharge += dt
            if self.recharge >= 1.5:
                self.recharge = 0.0
                game.ammo += 1

    def shoot(self):
        if game.ammo <= 0:
            te.beep(90, 0.05, "square", 0.3)
            return
        self.rest = 0.3
        game.ammo -= 1
        game.flash = 0.1
        pew.play(330, 0.35)
        te.beep(120, 0.08, "noise", 0.3)
        # Straight through the middle of the screen.
        ray = self.eyes.screen_to_ray(te.screen.width / 2, te.screen.height / 2)
        hit = te.physics.raycast(ray.origin, ray.direction, 40.0, mask=WORLD | GUARD, exclude=self)
        if hit and isinstance(hit.node, Guard):
            hit.node.hit()


class Guard(Body3D):
    """One of the guards. What it does is told in `think`; `fixed_update` only walks."""

    def __init__(self, at):
        super().__init__(shapes.Capsule(0.4, 1.6), position=at, layer=GUARD,
                         mask=WORLD | PLAYER | GUARD)
        self.health = 3
        self.goal = None
        self.alert = False
        self.shirt = plain("#c0394b", emissive="#380a10")
        self.face = plain("#e07a5f")
        self.add(MeshInstance(Mesh.cylinder(0.34, 1.0), self.shirt, position=vec3(0, -0.3, 0)))
        self.add(MeshInstance(Mesh.sphere(0.34, 10), self.face, position=vec3(0, 0.48, 0)))
        eye = plain("#201800", "unlit", emissive="#ffe63c")
        for side in (-0.14, 0.14):
            self.add(MeshInstance(Mesh.cube(0.13), eye, position=vec3(side, 0.54, -0.31)))
        self.task = None

    def ready(self):
        self.task = te.spawn(self.think())

    def gap(self):
        return self.position.distance(game.level.player.position)

    def sees(self):
        """Whether nothing solid is between its eyes and those of the player."""
        start = self.position + vec3(0, 0.5, 0)
        line = game.level.player.position + vec3(0, 0.5, 0) - start
        far = line.length()
        return far < 14 and te.physics.raycast(start, line, far, mask=WORLD) is None

    async def think(self):
        # Keeps watch, looking one way and another, until it sees the player or is shot.
        home = self.rotation.y
        since = 0.0
        while not self.alert:
            since += te.dt
            self.rotation.y = home + math.sin(since * 0.9) * 0.9
            if game.state == "play" and self.gap() < 9 and self.sees():
                self.alert = True
            await te.next_frame()
        te.beep(520, 0.08, "saw", 0.25)
        # A moment of surprise.
        await te.wait(0.5)
        while game.state == "play":
            if self.gap() < 1.5:
                self.goal = None
                await self.strike()
            else:
                # It goes to where the player was last seen.
                if self.sees():
                    self.goal = game.level.player.position.copy()
                await te.wait(0.2)
        self.goal = None

    async def strike(self):
        # It glows before it hits: time to step back.
        self.shirt.color = color("#ffe0a0")
        await te.wait(0.5)
        self.shirt.color = SHIRT
        if game.state == "play" and self.gap() < 1.7:
            game.damage(14)
        await te.wait(0.7)

    def fixed_update(self, dt):
        self.velocity.x = self.velocity.z = 0
        if self.goal is not None and game.state == "play" and self.health > 0:
            line = self.goal - self.position
            line.y = 0
            if line.length() > 0.2:
                way = line.normalized()
                self.velocity.x = way.x * GUARD_SPEED
                self.velocity.z = way.z * GUARD_SPEED
                self.rotation.y = math.atan2(-way.x, -way.z)
        self.velocity.y -= 18.0 * dt
        if self.health > 0:
            self.move_and_slide()

    def hit(self):
        if self.health <= 0:
            return
        self.health -= 1
        self.alert = True
        self.goal = game.level.player.position.copy()
        self.face.color = te.WHITE
        te.after(0.12, lambda: setattr(self.face, "color", SKIN))
        te.beep(200, 0.07, "saw", 0.3)
        if self.health == 0:
            self.task.cancel()
            self.shape = None
            te.spawn(self.fall())

    async def fall(self):
        te.beep(140, 0.3, "saw", 0.35)
        await te.tween(self, "scale", vec3(1.2, 0.05, 1.2), 0.45, ease="quad_in")
        # A new game may have started in the meantime.
        if self.is_inside_tree:
            self.queue_free()
            game.guard_down()


class Pickup(Area3D):
    """A turning cube that does something for whoever walks into it."""

    def __init__(self, at, tint, take):
        super().__init__(shapes.Sphere(0.6), position=at, mask=PLAYER)
        self.cube = self.add(MeshInstance(Mesh.cube(0.4), plain(tint, emissive="#303010")))
        self.take = take
        self.taken = False
        self.body_entered.connect(self.entered)

    def update(self, dt):
        self.cube.rotation.y += dt * 2
        self.cube.position.y = math.sin(te.time * 3) * 0.12

    def entered(self, body):
        # It stays where it is when it would give nothing.
        if not self.taken and game.state == "play" and self.take():
            self.taken = True
            te.beep(880, 0.07, "triangle", 0.45)
            te.after(0.08, lambda: te.beep(1320, 0.09, "triangle", 0.45))
            self.queue_free()


def heal():
    """Gives health, and says whether any was missing."""
    if game.health >= 100:
        return False
    game.health = min(100, game.health + 40)
    return True


def reload():
    if game.ammo >= MOST_AMMO:
        return False
    game.ammo = min(MOST_AMMO, game.ammo + 12)
    return True


class Level(Node3D):
    """One try: the walls, the things and the guards."""

    def __init__(self):
        super().__init__(name="Level")
        wall = textured(stone)
        crate = textured(wood)
        floors = [plain("#5d5248"), plain("#736656")]
        block = Mesh.cube(CELL)
        tile = Mesh.plane(CELL)
        box = Mesh.cube(1.1)
        self.guards = []
        self.door = None
        start = middle(1, 1, 0.86)
        wide, deep = len(LEVEL[0]) * CELL, len(LEVEL) * CELL
        self.add(Solid(vec3(wide / 2, -0.5, deep / 2), vec3(wide, 1.0, deep)))
        for column, row, what in squares():
            if what != "#":
                self.add(MeshInstance(tile, floors[(column + row) % 2],
                                      position=middle(column, row)))
            center = middle(column, row, WALLS_HIGH / 2)
            full = vec3(CELL, WALLS_HIGH, CELL)
            if what == "#" or what == "D":
                solid = self.add(Solid(center, full))
                skin = wall if what == "#" else textured(stripes)
                solid.add(MeshInstance(block, skin, scale=vec3(1, WALLS_HIGH / CELL, 1)))
                if what == "D":
                    self.door = solid
            elif what == "c":
                solid = self.add(Solid(middle(column, row, 0.55), vec3(1.1, 1.1, 1.1)))
                solid.add(MeshInstance(box, crate))
            elif what == "e":
                guard = Guard(middle(column, row, 0.81))
                self.guards.append(guard)
            elif what == "h":
                self.add(Pickup(middle(column, row, 0.8), "#5ae66e", heal))
            elif what == "a":
                self.add(Pickup(middle(column, row, 0.8), "#ffd23c", reload))
            elif what == "X":
                way_out = self.add(Area3D(shapes.Box(vec3(1.2, 2, 1.2)),
                                          position=middle(column, row, 1.0), mask=PLAYER))
                way_out.add(MeshInstance(Mesh.plane(1.6), plain("#39d98a", emissive="#1c8a50"),
                                         position=vec3(0, -0.98, 0)))
                way_out.body_entered.connect(lambda body: game.win())
            elif what == "S":
                start = middle(column, row, 0.86)
        for column, row, tint in ((3, 2, "#ffbe78"), (10, 2, "#78b4ff"), (3, 8, "#ff7864"),
                                  (10, 8, "#a0ffaa")):
            self.add(PointLight(position=middle(column, row, 2.6), color=color(tint), energy=0.9,
                                range=8.0))
        self.player = self.add(Player(start))
        for guard in self.guards:
            self.add(guard)

    def exit(self):
        for guard in self.guards:
            if guard.task:
                guard.task.cancel()


def centered(row, words, fg=te.WHITE, bg=None, bold=False):
    te.text((te.screen.cols - te.text_width(words)) // 2, row, words, fg=fg, bg=bg, bold=bold)


def panel(lines):
    back = color("#171232")
    wide = min(te.screen.cols, max(te.text_width(words) for words, _ in lines) + 6)
    column = (te.screen.cols - wide) // 2
    row = max(1, (te.screen.rows - len(lines) - 2) // 2)
    te.box(column, row, wide, len(lines) + 2, style="round", fg=color("#9a8fd8"), bg=back)
    for i, (words, tint) in enumerate(lines):
        centered(row + 1 + i, words, tint, back, bold=i == 0)


class Hud(Node2D):
    """Everything flat over the 3D picture: the gun, the map and the words."""

    def draw(self):
        width, height = te.screen.width, te.screen.height
        line = height // te.screen.rows
        cx, cy = width // 2, height // 2
        floor = height - line           # the top of the help line
        kick = 2 if game.flash > 0.04 else 0
        unit = max(2, height // 24)
        if game.flash > 0:
            te.circfill(cx, floor - unit * 6 + kick, unit + 1, color("#ffd23c"))
            te.circfill(cx, floor - unit * 6 + kick, max(1, unit // 2), te.WHITE)
        te.trifill(cx - unit * 3, floor, cx + unit * 3, floor, cx, floor - unit * 4 + kick,
                   color("#3b3f52"))
        te.rectfill(cx - unit // 2, floor - unit * 5 + kick, unit + 1, unit * 4, color("#9aa0b8"))
        aim = color("#ffffff")
        for dx, dy in ((-2, 0), (2, 0), (0, -2), (0, 2)):
            te.pset(cx + dx, cy + dy, aim)
        if game.pain > 0:
            red = color("#e0303c")
            for inset in range(2):
                te.rect(inset, line + inset, width - 2 * inset, height - 2 * line - 2 * inset, red)
        if game.map:
            self.map(width, line)

        cols, rows = te.screen.cols, te.screen.rows
        back = color("#171232")
        te.fill_cells(0, 0, cols, 1, bg=back)
        health = color("#5ae66e") if game.health > 40 else color("#ff6470")
        te.text(1, 0, f"Health {game.health}", fg=health, bg=back, bold=True)
        ammo = f"Ammo {game.ammo}"
        centered(0, ammo, color("#ffd23c"), back)
        left = f"Guards {game.left}" if game.left else "Door open!"
        te.text(cols - len(left) - 1, 0, left, fg=color("#8fd3ff"), bg=back)
        te.fill_cells(0, rows - 1, cols, 1, bg=back)
        help_line = "W/S walk  A/D strafe  Arrows turn  Space shoot  M map  R new  Q/Esc quit"
        if te.text_width(help_line) > cols:
            help_line = "WASD move  Space shoot  Q quit"
        centered(rows - 1, help_line, color("#9d92c4"), back)

        gold, soft = color("#ffd23c"), color("#c9c3ee")
        white = te.WHITE
        if game.state == "title":
            panel([("VAULT RUN", gold), ("", white),
                   ("Three guards hold the vault.", white),
                   ("Beat them and find the way out.", white),
                   ("Green heals, yellow is ammunition.", soft),
                   ("", white), ("Space: start", gold)])
        elif game.state == "won":
            panel([("YOU GOT OUT!", gold), ("", white),
                   (f"In {int(game.seconds)} s with {game.health} health left.", white),
                   ("", white), ("R: play again   Q: quit", gold)])
        elif game.state == "lost":
            panel([("THE GUARDS GOT YOU", color("#ff6470")), ("", white),
                   (f"{game.left} of them were left.", white),
                   ("", white), ("R: try again   Q: quit", gold)])

    def map(self, width, line):
        size = 1 if width < 110 else max(2, te.screen.height // 40)
        left = width - len(LEVEL[0]) * size - 2
        top = line + 2

        def dot(position, tint):
            x = left + int(position.x / CELL * size)
            y = top + int(position.z / CELL * size)
            te.rectfill(x - size // 2, y - size // 2, max(1, size), max(1, size), tint)

        for column, row, what in squares():
            tint = color("#20243a")
            if what == "#" or (what == "D" and game.left):
                tint = color("#8a90b0")
            elif what == "c":
                tint = color("#a9773f")
            elif what == "X":
                tint = color("#39d98a")
            te.rectfill(left + column * size, top + row * size, size, size, tint)
        for guard in game.level.guards:
            if guard.health > 0:
                dot(guard.position, color("#ff5a6e"))
        player = game.level.player
        dot(player.position, color("#ffe14a"))
        nose = player.position + player.forward() * 1.6
        te.pset(left + nose.x / CELL * size, top + nose.z / CELL * size, color("#ffe14a"))


class Game(Node):
    def __init__(self):
        super().__init__(name="Game")
        self.level = None
        self.map = True

    def start(self, state):
        if self.level:
            self.level.queue_free()
        self.state = state
        self.health = 100
        self.ammo = 24
        self.left = 3
        self.seconds = 0.0
        self.flash = 0.0
        self.pain = 0.0
        self.level = Level()
        world.add(self.level)

    def damage(self, amount):
        if self.state != "play":
            return
        self.health = max(0, self.health - amount)
        self.pain = 0.3
        te.beep(130, 0.18, "saw", 0.45)
        if self.health == 0:
            self.state = "lost"
            te.after(0.25, lambda: te.beep(90, 0.6, "saw", 0.4))

    def guard_down(self):
        self.left -= 1
        if self.left == 0:
            te.spawn(self.open_door())

    async def open_door(self):
        door = self.level.door
        te.beep(180, 0.8, "triangle", 0.4)
        down = door.position - vec3(0, WALLS_HIGH - 0.02, 0)
        await te.tween(door, "position", down, 1.2, ease="quad_in_out")
        door.queue_free()

    def win(self):
        if self.state == "play":
            self.state = "won"
            for i, pitch in enumerate([523, 659, 784, 1047]):
                te.after(0.13 * i, lambda p=pitch: te.beep(p, 0.13, "triangle", 0.45))

    def update(self, dt):
        self.flash = max(0.0, self.flash - dt)
        self.pain = max(0.0, self.pain - dt)
        if te.key_pressed("q") or te.key_pressed("esc"):
            te.quit()
        elif te.key_pressed("r"):
            self.start("play")
        elif te.key_pressed("m"):
            self.map = not self.map
        elif self.state == "title":
            if te.key_pressed("space") or te.key_pressed("enter") or te.mouse.pressed("left"):
                self.state = "play"
        elif self.state == "play":
            self.seconds += dt


app = te.App(title="Vault Run", mode="half", fps=30)
world = app.root
haze = color("#2c2a48")
world.add(Environment(sky=(color("#080a1e"), haze, haze), ambient=color(116, 112, 128),
                      fog={"color": haze, "start": 6.0, "end": 24.0}))
world.add(DirectionalLight(direction=vec3(-0.5, -1.0, -0.3), color=color("#dce1ff"), energy=0.6))
game = world.add(Game())
world.add(Hud(z=10))
game.start("title")
app.run()
