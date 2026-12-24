# Ghost maze: find three crystals, then the door, before the ghost finds you.
# A new maze every time. Run it with: tern run examples/tern/maze
import math
import random

import te
from te import (Billboard, Camera3D, Environment, GridMap, Image, Node, color, vec2, vec3)

CELLS = 6                   # the maze is CELLS x CELLS rooms
SIDE = 2 * CELLS + 1        # and SIDE x SIDE squares, walls included
CRYSTALS = 3
TIME_LIMIT = 180.0
WALK, TURN = 2.2, 2.4
RADIUS = 0.22
GHOST_SPEED = 0.65
GHOST_WAKES = 6.0           # seconds it sleeps at the start
MODES = ["ascii", "half", "quadrant", "sextant", "braille", "octant", "mosaic"]

STONE, MOSS, DOOR, PORTAL = 1, 2, 3, 4


# ----- Pictures made in code -----

def bricks(base, mortar, patch=None, seed=1):
    rng = random.Random(seed)
    image = Image.new(32, 32, color(mortar))
    base = color(base)
    for row in range(4):
        shift = 0 if row % 2 == 0 else 8
        for brick in range(-1, 2):
            tone = base.lerp(te.BLACK, rng.random() * 0.25)
            for y in range(row * 8 + 1, row * 8 + 8):
                for x in range(brick * 16 + shift + 1, brick * 16 + shift + 16):
                    if 0 <= x < 32:
                        light = y == row * 8 + 1
                        image.set(x, y, tone.lerp(te.WHITE, 0.18) if light else tone)
    if patch:
        for _ in range(26):
            cx, cy = rng.randrange(32), rng.randrange(32)
            tint = color(patch).lerp(te.BLACK, rng.random() * 0.3)
            for dx, dy in ((0, 0), (1, 0), (0, 1), (-1, 0), (1, 1), (0, 2)):
                image.set(cx + dx, cy + dy, tint)
    return image


def door_picture():
    image = Image.new(32, 32, color("#7a4a22"))
    for y in range(32):
        for x in range(32):
            if x % 8 == 0:
                image.set(x, y, color("#3b2210"))
            if y in (5, 6, 25, 26):
                image.set(x, y, color("#8d939c"))
            if (x - 23) ** 2 + (y - 16) ** 2 < 7:
                image.set(x, y, color("#ffd24a"))
            if x < 2 or x > 29 or y < 2:
                image.set(x, y, color("#2c1a0c"))
    return image


def portal_picture():
    image = Image.new(32, 32, color("#0a3b26"))
    for y in range(32):
        for x in range(32):
            ring = math.sqrt((x - 15.5) ** 2 + (y - 16) ** 2)
            if ring < 15:
                wave = (math.sin(ring * 1.3) + 1) / 2
                image.set(x, y, color("#1f9b5c").lerp(color("#d8ffe0"), wave * (1 - ring / 17)))
    return image


def crystal_picture():
    image = Image.new(16, 24, te.TRANSPARENT)
    for y in range(24):
        half = 7 * (y / 9 if y < 9 else (23 - y) / 14)
        for x in range(16):
            off = x - 7.5
            if abs(off) <= half:
                tint = color("#bdfaff") if off < -half / 3 else color("#38d3ee")
                if off > half / 3:
                    tint = color("#1488b8")
                image.set(x, y, tint)
    return image


def ghost_picture():
    image = Image.new(24, 28, te.TRANSPARENT)
    pale, shade = color("#eef2ff"), color("#aab4e6")
    for y in range(28):
        for x in range(24):
            dx = x - 11.5
            inside = dx * dx + (y - 11) ** 2 <= 121 if y < 11 else abs(dx) <= 11
            if y > 22:
                inside = inside and ((x // 4) % 2 == 0 or y < 25)
            if inside:
                image.set(x, y, shade if dx > 5 or y > 20 else pale)
    for eye in (7, 16):
        for y in range(8, 14):
            for x in range(eye - 2, eye + 2):
                image.set(x, y, color("#14102e"))
        image.set(eye - 1, 9, color("#ff5a6e"))
        image.set(eye - 1, 10, color("#ff5a6e"))
    for x in range(9, 15):
        image.set(x, 17, color("#14102e"))
        image.set(x, 18, color("#14102e"))
    return image


# ----- The maze -----

def carve():
    """A maze with one way between any two rooms, then a few more openings."""
    squares = [[STONE] * (SIDE + 2) for _ in range(SIDE)]
    squares[1][1] = 0
    seen = {(0, 0)}
    path = [(0, 0)]
    while path:
        cx, cy = path[-1]
        ways = [(cx + dx, cy + dy) for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1))]
        ways = [(x, y) for x, y in ways
                if 0 <= x < CELLS and 0 <= y < CELLS and (x, y) not in seen]
        if not ways:
            path.pop()
            continue
        nx, ny = random.choice(ways)
        squares[cy + ny + 1][cx + nx + 1] = 0
        squares[2 * ny + 1][2 * nx + 1] = 0
        seen.add((nx, ny))
        path.append((nx, ny))
    # Some walls go, so that there is a way around the ghost.
    opened = 0
    while opened < 2 * CELLS:
        x, y = random.randrange(1, SIDE - 1), random.randrange(1, SIDE - 1)
        if (x + y) % 2 == 1 and squares[y][x] == STONE:
            squares[y][x] = 0
            opened += 1
    for y in range(SIDE):
        for x in range(SIDE + 2):
            if squares[y][x] == STONE and random.random() < 0.18:
                squares[y][x] = MOSS
    return squares


def steps_from(start):
    """How many steps each open square is from `start`."""
    far = {start: 0}
    queue = [start]
    for x, z in queue:
        for nx, nz in ((x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)):
            if (nx, nz) not in far and open_square(nx, nz):
                far[(nx, nz)] = far[(x, z)] + 1
                queue.append((nx, nz))
    return far


def open_square(x, z):
    return 0 <= x < SIDE and 0 <= z < SIDE and grid.get(x, z) == 0


def square_of(position):
    return (math.floor(position.x), math.floor(position.z))


class Game(Node):
    def __init__(self):
        super().__init__(name="Game")
        self.crystals = []
        self.ghost = None
        self.grid = None
        self.state = "title"        # title, play, won, caught or late
        self.show_map = True
        self.clock = 0.0
        self.best = te.load("best", 0)
        self.task = None
        self.heart = 0.0

    def ready(self):
        self.new_maze()

    def new_maze(self):
        global grid
        if self.task:
            self.task.cancel()
        for thing in self.crystals + [self.ghost, self.grid]:
            if thing:
                thing.queue_free()
        squares = carve()
        self.door = (SIDE - 1, SIDE - 2)
        squares[SIDE - 2][SIDE - 1] = DOOR
        squares[SIDE - 2][SIDE] = 0
        squares[SIDE - 2][SIDE + 1] = PORTAL
        grid = world.add(GridMap(squares, walls=WALLS, floor=color("#3a342c"),
                                 ceiling=color("#14121c")))
        self.grid = grid
        far = steps_from((1, 1))
        rooms = [(x, z) for x, z in far if x % 2 == 1 and z % 2 == 1 and far[(x, z)] > 4]
        chosen = random.sample(rooms, CRYSTALS)
        self.crystals = []
        for x, z in chosen:
            crystal = world.add(Billboard(position=vec3(x + 0.5, 0.35, z + 0.5),
                                          size=vec2(0.28, 0.45), texture=CRYSTAL))
            self.crystals.append(crystal)
        lair = max(far, key=far.get)
        self.ghost = world.add(Billboard(position=vec3(lair[0] + 0.5, 0.45, lair[1] + 0.5),
                                         size=vec2(0.6, 0.72), texture=GHOST))
        self.target = lair
        # Look down a corridor, not at a wall.
        self.yaw = -math.pi / 2 if open_square(2, 1) else math.pi
        camera.position = vec3(1.5, 0.5, 1.5)
        camera.rotation = vec3(0, self.yaw, 0)
        self.found = 0
        self.left = TIME_LIMIT
        self.seen = set()
        self.state = "title"

    def update(self, dt):
        self.clock += dt
        if te.key_pressed("q") or te.key_pressed("esc"):
            app.quit()
            return
        if te.key_pressed("n"):
            self.new_maze()
            return
        if te.key_pressed("m"):
            self.show_map = not self.show_map
        for i, name in enumerate(MODES):
            if te.key_pressed(str(i + 1)):
                te.screen.set_mode(name)
        go = te.key_pressed("space") or te.key_pressed("enter")
        if self.state == "title":
            if go:
                self.state = "play"
                te.beep(440, 0.1, "triangle", 0.4)
            return
        if self.state != "play":
            if go:
                self.new_maze()
                self.state = "play"
            return
        self.walk(dt)
        self.collect(dt)
        self.haunt(dt)
        self.left -= dt
        if self.left <= 0 and self.state == "play":
            self.lose("late")

    def walk(self, dt):
        self.yaw -= te.axis("left", "right") * TURN * dt
        self.yaw -= te.mouse.dx * 0.04 * 80 / te.screen.width
        ahead = (int(te.key_down("up") or te.key_down("w"))
                 - int(te.key_down("down") or te.key_down("s")))
        aside = int(te.key_down("d")) - int(te.key_down("a"))
        camera.rotation = vec3(0, self.yaw, 0)
        forward = vec3(-math.sin(self.yaw), 0, -math.cos(self.yaw))
        right = vec3(math.cos(self.yaw), 0, -math.sin(self.yaw))
        move = forward * ahead + right * aside
        if move.length() > 0:
            step = move.normalized() * WALK * dt
            camera.position = grid.slide(camera.position, step, RADIUS)
        x, z = square_of(camera.position)
        for dx in (-1, 0, 1):
            for dz in (-1, 0, 1):
                self.seen.add((x + dx, z + dz))
        if x >= SIDE:
            self.win()

    def collect(self, dt):
        for crystal in self.crystals:
            crystal.position.y = 0.35 + 0.05 * math.sin(self.clock * 3 + crystal.position.x)
        for crystal in list(self.crystals):
            flat = vec2(crystal.position.x - camera.position.x,
                        crystal.position.z - camera.position.z)
            if flat.length() < 0.45:
                self.crystals.remove(crystal)
                crystal.queue_free()
                self.found += 1
                te.beep(988, 0.08, "square", 0.3)
                te.after(0.09, lambda: te.beep(1319, 0.18, "square", 0.3))
                if self.found == CRYSTALS:
                    self.task = te.spawn(self.open_door())

    async def open_door(self):
        """The door flashes and goes."""
        for i in range(8):
            grid.set(self.door[0], self.door[1], PORTAL if i % 2 == 0 else DOOR)
            te.beep(200 + 60 * i, 0.08, "saw", 0.3)
            await te.wait(0.15)
        grid.set(self.door[0], self.door[1], 0)

    def haunt(self, dt):
        here = self.ghost.position
        here.y = 0.45 + 0.04 * math.sin(self.clock * 4)
        if TIME_LIMIT - self.left < GHOST_WAKES:
            return
        goal = vec2(self.target[0] + 0.5, self.target[1] + 0.5)
        way = goal - vec2(here.x, here.z)
        pace = (GHOST_SPEED + 0.1 * self.found) * dt
        if way.length() <= pace:
            # At the middle of a square: on to the next one towards the player.
            far = steps_from(square_of(camera.position))
            x, z = self.target
            around = [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)]
            around = [square for square in around if square in far]
            if around:
                # Now and then it loses the scent and wanders.
                if random.random() < 0.3:
                    self.target = random.choice(around)
                else:
                    self.target = min(around, key=lambda square: far[square])
        else:
            way = way.normalized() * pace
            here.x += way.x
            here.z += way.y
        near = vec2(here.x - camera.position.x, here.z - camera.position.z).length()
        if near < 0.4:
            self.lose("caught")
            return
        # A heartbeat that hurries as the ghost comes.
        self.heart -= dt
        if near < 4.5 and self.heart <= 0:
            self.heart = 0.2 + near * 0.18
            te.beep(62, 0.09, "triangle", min(1.0, 1.2 - near / 5))

    def win(self):
        self.state = "won"
        score = int(self.left)
        if score > self.best:
            self.best = score
            te.save("best", score)
        for i, freq in enumerate([523, 659, 784, 1047]):
            te.after(0.13 * i, lambda f=freq: te.beep(f, 0.14, "triangle", 0.45))

    def lose(self, how):
        self.state = how
        te.beep(140, 0.5, "saw", 0.4)
        te.after(0.2, lambda: te.beep(80, 0.7, "noise", 0.3))

    # ----- What is written and drawn over the view -----

    def draw(self):
        cols, rows = te.screen.cols, te.screen.rows
        te.text(1, 0, f" Crystals {self.found}/{CRYSTALS} ", fg=color("#7ff0ff"),
                bg=color("#101018"), bold=True)
        clock = f" Time {max(0, int(self.left))} "
        te.text(cols - len(clock) - 1, 0, clock,
                fg=color("#ff6b6b") if self.left < 30 else te.WHITE, bg=color("#101018"), bold=True)
        if self.state == "play" and self.found == CRYSTALS:
            centered(1, " The door is open! ", color("#8dffb0"))
        if self.show_map and self.state == "play":
            self.draw_map()
        keys = "Arrows/WS: walk, turn  AD: sideways  M: map  N: new  1-7: mode  Q: quit"
        centered(rows - 1, keys, color("#c9c2b0"), color("#101018"))
        if self.state == "title":
            panel([("G H O S T   M A Z E", color("#aab8ff")),
                   ("", te.WHITE),
                   (f"Find the {CRYSTALS} crystals, then walk out of the door.", te.WHITE),
                   ("The ghost is slow, but it never stops.", te.WHITE),
                   ("", te.WHITE),
                   ("Press Space to go in", color("#ffd24a"))])
        elif self.state == "won":
            panel([("YOU ESCAPED!", color("#8dffb0")),
                   (f"{int(self.left)} seconds to spare. Best: {self.best}", te.WHITE),
                   ("Space: a new maze", color("#ffd24a"))])
        elif self.state == "caught":
            panel([("THE GHOST GOT YOU", color("#ff6b6b")),
                   ("Space: try a new maze", color("#ffd24a"))])
        elif self.state == "late":
            panel([("OUT OF TIME", color("#ff6b6b")),
                   ("Space: try a new maze", color("#ffd24a"))])

    def draw_map(self):
        cell_w = te.screen.width // te.screen.cols
        cell_h = te.screen.height // te.screen.rows
        size = max(1, min((te.screen.height - 2 * cell_h - 4) // (2 * SIDE),
                          te.screen.width // (4 * SIDE)))
        left = te.screen.width - (SIDE + 2) * size - cell_w
        top = cell_h + 1
        te.rectfill(left - 1, top - 1, (SIDE + 2) * size + 2, SIDE * size + 2, color("#0c0c14"))
        for x, z in self.seen:
            if 0 <= x < SIDE + 2 and 0 <= z < SIDE:
                value = grid.get(x, z)
                if value == 0:
                    tint = color("#3f3d55")
                elif value == DOOR:
                    tint = color("#c8782e")
                elif value == PORTAL:
                    tint = color("#3ce08a")
                else:
                    tint = color("#a9a4bd")
                te.rectfill(left + x * size, top + z * size, size, size, tint)

        def dot(at, tint):
            x, z = square_of(at)
            te.rectfill(left + x * size, top + z * size, size, size, tint)

        for crystal in self.crystals:
            if square_of(crystal.position) in self.seen:
                dot(crystal.position, color("#38d3ee"))
        dot(self.ghost.position, color("#ff5a6e"))
        dot(camera.position, color("#ffe14a"))


def centered(row, words, fg, bg=None):
    te.text((te.screen.cols - te.text_width(words)) // 2, row, words, fg=fg, bg=bg)


def panel(lines):
    back = color("#12101f")
    wide = max(te.text_width(words) for words, _ in lines) + 6
    col = (te.screen.cols - wide) // 2
    row = (te.screen.rows - len(lines) - 2) // 2
    te.box(col, row, wide, len(lines) + 2, style="round", fg=color("#7d74b8"), bg=back)
    for i, (words, tint) in enumerate(lines):
        centered(row + 1 + i, words, tint, back)


WALLS = [bricks("#8a8f9c", "#3a3d46"), bricks("#7d8578", "#353a30", "#4f8f3a", seed=2),
         door_picture(), portal_picture()]
CRYSTAL = crystal_picture()
GHOST = ghost_picture()
grid = None

app = te.App(title="Ghost maze", mode="half", fps=30)
world = app.root
world.add(Environment(fog={"color": color("#07060d"), "start": 1.5, "end": 9.0}))
camera = world.add(Camera3D(position=vec3(1.5, 0.5, 1.5), renderer="raycaster",
                            fov=te.rad(70), current=True))
world.add(Game())
app.run()
