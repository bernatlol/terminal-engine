# Slime Hopper: a 2D platformer made of nodes. A tile map, physics bodies, animated sprites, a camera,
# coins, slimes, spikes, a checkpoint and a flag. All the pictures are drawn in this file.
# Run it with: tern run examples/tern/platformer
import math

import te
from te import (AnimatedSprite, Area, Body, Camera2D, Image, Node, Node2D, Particles,
                SpriteSheet, TileMap, color, shapes, vec2)

TILE = 6
WALK = 38.0
JUMP = 115.0
GRAVITY = 330.0
SLIME_SPEED = 13.0
LIVES = 3
GRACE = 1.5             # seconds after a start in which a slime does no harm
SCREEN = 16             # columns of each of the screens in PARTS

GRASS, EARTH, BRICK, SPIKE = 0, 1, 2, 3
PLAYER_LAYER, SLIME_LAYER = 2, 4

# '#' ground, '=' bricks, '^' spikes, 'o' coin, 'e' slime, 'P' start, 'C' checkpoint, 'F' the goal.
# Five screens side by side, twelve rows each.
PARTS = [
    ["................", "................", "................", "................",
     "................", "................", "..........ooo...", "..........===...",
     "......oo........", ".P..............", "################", "################"],
    ["................", "................", "................", "................",
     "................", "................", "................", "................",
     "....ooo.........", ".........e......", "#############..#", "#############..#"],
    ["................", "................", "................", "................",
     "................", "................", ".....oo.........", "....====....oo..",
     "................", "............^^.C", "################", "################"],
    ["................", "................", "................", "................",
     "................", "................", ".......oo.......", "................",
     "......====......", "..............e.", "####........####", "####........####"],
    ["................", "................", "................", "................",
     "................", ".......oo.......", "................", "...........##...",
     "....ooo..####...", "....e..######.F.", "################", "################"],
]
LEVEL = ["".join(part[row] for part in PARTS) for row in range(12)]
COLUMNS, ROWS = len(LEVEL[0]), len(LEVEL)
WIDE, HIGH = COLUMNS * TILE, ROWS * TILE

COLORS = {
    "k": "#1b1424", "w": "#f6f4ea", "r": "#e0483f", "s": "#f4bc8c", "b": "#3b62c9",
    "y": "#ffd84a", "o": "#e8932f", "m": "#b05fc0", "M": "#7a3c92", "g": "#5ec45a",
    "G": "#2f8a46", "x": "#c3cbdc", "d": "#96603f", "D": "#6d4332",
}


def picture(rows):
    """An image drawn with letters; '.' is empty."""
    image = Image.new(len(rows[0]), len(rows), te.TRANSPARENT)
    for y, row in enumerate(rows):
        for x, letter in enumerate(row):
            if letter != ".":
                image.set(x, y, color(COLORS[letter]))
    return image


def sheet(*frames):
    """Frames of the same size side by side, as a sprite sheet."""
    rows = ["".join(frame[y] for frame in frames) for y in range(len(frames[0]))]
    return SpriteSheet(picture(rows), len(frames[0][0]), len(frames[0]))


HEAD = ["..rrr.", ".rrrrr", ".sksk.", ".ssss."]
HERO = sheet(
    HEAD + ["sbbbbs", ".bbbb.", ".b..b.", ".k..k."],      # standing
    HEAD + [".bbbbs", "sbbbb.", "b...b.", "k....k"],      # running, one leg
    HEAD + ["sbbbb.", ".bbbbs", "..bb..", "..kk.."],      # running, the other
    ["..rrr.", ".rrrrr", "ssksks", ".ssss.", ".bbbb.", ".bbbb.", "kb..bk", "......"],
)
SLIME = sheet(
    ["..mm..", ".mmmm.", "mwmmwm", "mkmmkm", "mMMMMm"],
    ["......", ".mmmm.", "mwmmwm", "mkmmkm", "MmmmmM"],
)
COIN = sheet(
    [".yy.", "yyoy", "yyoy", "yyoy", ".yy."],
    [".yy.", ".yo.", ".yo.", ".yo.", ".yy."],
    ["..y.", "..y.", "..y.", "..y.", "..y."],
    [".yy.", ".oy.", ".oy.", ".oy.", ".yy."],
)


def flag(cloth, pole):
    top = [".x....", ".x" + cloth + "..", ".x" + cloth * 2, ".x" + cloth * 2, ".x" + cloth + "..", ".x...."]
    return sheet(top + [".x....", ".x....", ".x....", ".x....", ".x....", pole],
                 [".x....", ".x" + cloth * 2, ".x" + cloth + "..", ".x" + cloth + "..",
                  ".x" + cloth * 2, ".x....", ".x....", ".x....", ".x....", ".x....",
                  ".x....", pole])


GOAL_FLAG = flag("gg", "kkkk..")
RED_FLAG = flag("rr", "kkkk..")
YELLOW_FLAG = flag("yy", "kkkk..")

TILES = sheet(
    ["gggggg", "ggGggG", "GddGdd", "ddddDd", "dDdddd", "dddddd"],
    ["dddddd", "dDdddd", "ddddDd", "dddddd", "Dddddd", "dddDdd"],
    ["oooDoo", "oooDoo", "DDDDDD", "Dooooo", "Dooooo", "DDDDDD"],
    ["......", "......", "......", ".w..w.", ".x..x.", "xxxxxx"],
)

coin_sound = te.Sound.load("assets/coin.wav")
jump_sound = te.Sound.load("assets/jump.wav")


def keys_walk():
    walk = 0
    if te.key_down("right") or te.key_down("d"):
        walk += 1
    if te.key_down("left") or te.key_down("a"):
        walk -= 1
    return walk


def jump_keys():
    return ("space", "w", "up")


def tile_of(x, y):
    """The square of the level under a point."""
    return int(x // TILE), int(y // TILE)


def middle(column, row):
    return vec2(column * TILE + TILE / 2, row * TILE + TILE / 2)


class Player(Body):
    def __init__(self, level, start):
        super().__init__(shapes.Rect(4, 8), position=start, layer=PLAYER_LAYER, mask=1, z=3)
        self.level = level
        self.spawn = start.copy()
        self.coyote = 0.0       # time in which a jump still works after walking off a ledge
        self.buffer = 0.0       # time in which a jump pressed early is remembered
        self.picture = self.add(AnimatedSprite({
            "stand": (HERO, [0], 1), "run": (HERO, [1, 0, 2, 0], 12), "jump": (HERO, [3], 1)}))
        self.picture.play("stand")

    def fixed_update(self, dt):
        if game.state == "won":
            # The player lands and stands still.
            self.velocity.x = 0
            self.velocity.y = min(self.velocity.y + GRAVITY * dt, 150.0)
            self.move_and_slide()
            self.picture.play("stand" if self.on_floor else "jump")
        if game.state != "play":
            return
        walk = keys_walk()
        # Most terminals outside Windows do not say when a key is let go, and they stop repeating a
        # held arrow as soon as another key is pressed: in the air the speed is kept there.
        if walk or self.on_floor or te.caps.key_release:
            self.velocity.x = walk * WALK
        self.velocity.y = min(self.velocity.y + GRAVITY * dt, 150.0)
        self.coyote = 0.1 if self.on_floor else self.coyote - dt
        pressed = any(te.key_pressed(k) for k in jump_keys())
        self.buffer = 0.12 if pressed else self.buffer - dt
        if self.buffer > 0 and self.coyote > 0:
            self.velocity.y = -JUMP
            self.buffer = self.coyote = 0.0
            jump_sound.play(volume=0.5)
        # Letting go of the key cuts the jump short.
        if self.velocity.y < -JUMP * 0.5 and not any(te.key_down(k) for k in jump_keys()):
            self.velocity.y = -JUMP * 0.5
        falling = self.velocity.y
        self.move_and_slide()
        self.position.x = te.clamp(self.position.x, 2, WIDE - 2)
        if walk:
            self.picture.flip_x = walk < 0
        if not self.on_floor:
            self.picture.play("jump")
        else:
            self.picture.play("run" if walk else "stand")
        self.touch(falling)

    def touch(self, falling):
        x, y = self.position.x, self.position.y
        for slime in list(self.level.slimes):
            at = slime.position
            if abs(at.x - x) < 5 and abs(at.y - y) < 6.5:
                if falling > 0 and y < at.y - 2:
                    self.level.squash(slime)
                    self.velocity.y = -JUMP * 0.65
                elif game.safe <= 0:
                    game.hurt()
                    return
        # Spikes take the lower half of their square.
        if y > HIGH + 8:
            game.hurt()
            return
        for side in (-1.5, 1.5):
            column, row = tile_of(x + side, y + 3.5)
            if self.level.tiles.get(column, row) == SPIKE and (y + 4) % TILE > 3:
                game.hurt()
                return


class Slime(Body):
    def __init__(self, level, start):
        super().__init__(shapes.Rect(6, 5), position=start, layer=SLIME_LAYER, mask=1, z=2)
        self.level = level
        self.direction = -1
        # A slime stays on the screen it starts on, so none ever walks to where the player starts.
        self.left = start.x // (SCREEN * TILE) * SCREEN * TILE
        self.right = self.left + SCREEN * TILE
        picture = self.add(AnimatedSprite({"crawl": (SLIME, [0, 1], 4)}))
        picture.play("crawl")

    def fixed_update(self, dt):
        # They wait while the title is up, so that every game starts the same way.
        if game.state not in ("play", "dead"):
            return
        self.velocity.x = self.direction * SLIME_SPEED
        self.velocity.y = min(self.velocity.y + GRAVITY * dt, 150.0)
        self.move_and_slide()
        # Turn at walls, at the end of the ground and before spikes.
        ahead = self.position.x + self.direction * 4
        column, row = tile_of(ahead, self.position.y)
        below = self.level.tiles.get(column, row + 1)
        if self.on_wall or (self.on_floor and below not in (GRASS, EARTH, BRICK)) \
                or self.level.tiles.get(column, row) == SPIKE:
            self.direction = -self.direction
        elif ahead < self.left:
            self.direction = 1
        elif ahead >= self.right:
            self.direction = -1


class Coin(Area):
    def __init__(self, level, at):
        super().__init__(shapes.Circle(2.5), position=at, mask=PLAYER_LAYER, z=1)
        self.level = level
        picture = self.add(AnimatedSprite({"spin": (COIN, [0, 1, 2, 3], 8)}))
        picture.play("spin")
        self.taken = False
        self.body_entered.connect(self.take)

    def take(self, body):
        if not self.taken:
            self.taken = True
            game.coins += 1
            coin_sound.play(volume=0.6)
            self.level.burst(self.position, te.color("#ffe46a"))
            self.queue_free()


class Marker(Area):
    """A flag that does something the first time the player gets to it."""

    def __init__(self, sheet, at, reached, tall=12):
        super().__init__(shapes.Rect(4, tall), position=at, mask=PLAYER_LAYER, z=1)
        self.reached = reached
        self.done = False
        self.picture = self.add(AnimatedSprite({"wave": (sheet, [0, 1], 3)}))
        self.picture.play("wave")
        self.body_entered.connect(self.arrive)

    def arrive(self, body):
        if not self.done and game.state == "play":
            self.done = True
            self.reached(self)


class Level(Node):
    """One try at the level: everything in it is below this node."""

    def __init__(self):
        super().__init__(name="Level")
        self.tiles = TileMap(TILES, solid_ids=[GRASS, EARTH, BRICK])
        self.slimes = []
        self.coin_count = 0
        start = vec2(8, 56)
        nodes = []
        for row, line in enumerate(LEVEL):
            for column, what in enumerate(line):
                if what == "#":
                    above = row > 0 and LEVEL[row - 1][column] == "#"
                    self.tiles.set(column, row, EARTH if above else GRASS)
                elif what == "=":
                    self.tiles.set(column, row, BRICK)
                elif what == "^":
                    self.tiles.set(column, row, SPIKE)
                elif what == "o":
                    nodes.append(Coin(self, middle(column, row)))
                    self.coin_count += 1
                elif what == "e":
                    slime = Slime(self, middle(column, row))
                    self.slimes.append(slime)
                    nodes.append(slime)
                elif what == "C":
                    at = vec2(column * TILE + 3, (row + 1) * TILE - 6)
                    nodes.append(Marker(RED_FLAG, at, self.checkpoint))
                elif what == "F":
                    at = vec2(column * TILE + 3, (row + 1) * TILE - 6)
                    # As tall as the sky: a jump over the flag counts too.
                    nodes.append(Marker(GOAL_FLAG, at, lambda marker: game.win(), tall=200))
                elif what == "P":
                    start = vec2(column * TILE + 3, (row + 1) * TILE - 4)
        self.add(self.tiles)
        for node in nodes:
            self.add(node)
        self.sparks = self.add(Particles(amount=60, lifetime=0.45, velocity=vec2(0, -18), spread=3.14,
                                         gravity=vec2(0, 60), emitting=False, z=4))
        self.player = self.add(Player(self, start))

    def burst(self, at, tint):
        self.sparks.position = at
        self.sparks.color_ramp = [tint, tint]
        self.sparks.burst(10)

    def squash(self, slime):
        self.slimes.remove(slime)
        self.burst(slime.position, color(COLORS["m"]))
        te.beep(190, 0.08, "square", 0.3)
        slime.queue_free()

    def checkpoint(self, marker):
        self.player.spawn = vec2(marker.position.x, marker.position.y + 2)
        # The flag of a checkpoint turns yellow.
        marker.picture.animations = {"wave": (YELLOW_FLAG, [0, 1], 3)}
        marker.picture.play("wave")
        te.beep(760, 0.12, "triangle", 0.4)


class Backdrop(Node2D):
    """The sky, two clouds and two rows of hills that move more slowly than the level."""

    def draw(self):
        width, height = te.screen.width, te.screen.height
        top, bottom = color("#27325f"), color("#86bede")
        for y in range(0, height, 2):
            te.rectfill(0, y, width, 2, top.lerp(bottom, y / height))
        scroll = camera.position.x
        for i in range(8):
            x = (i * 67 - scroll * 0.15) % (width + 40) - 20
            y = 6 + (i * 29) % max(8, height // 3)
            white = color("#b8d4ee")
            te.circfill(x, y, 3, white)
            te.circfill(x + 5, y + 1, 2, white)
            te.circfill(x - 5, y + 1, 2, white)
            te.rectfill(x - 5, y + 1, 11, 3, white)
        ground = 10 * TILE - (camera.position.y - height / 2)
        for depth, tall, spacing, tint in ((0.3, 26, 55, "#557fa4"), (0.55, 16, 37, "#3f7a68")):
            tint = color(tint)
            shift = scroll * depth
            for x in range(width):
                wave = math.sin((x + shift) * math.pi / spacing)
                top_y = int(ground - tall * abs(wave) - 2)
                if top_y < height:
                    te.rectfill(x, top_y, 1, height - top_y, tint)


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
    def draw(self):
        cols, rows = te.screen.cols, te.screen.rows
        back = color("#171232")
        te.fill_cells(0, 0, cols, 1, bg=back)
        te.text(1, 0, f"Coins {game.coins}/{game.level.coin_count}", fg=color("#ffd84a"), bg=back)
        centered(0, f"Time {int(game.seconds)}", color("#c9c3ee"), back)
        lives = f"Lives {game.lives}"
        te.text(cols - len(lives) - 1, 0, lives, fg=color("#ff6470"), bg=back)
        te.fill_cells(0, rows - 1, cols, 1, bg=back)
        help_line = "A/D or arrows: walk  Space: jump  R: restart  Q/Esc: quit"
        if te.text_width(help_line) > cols:
            help_line = "Arrows: walk  Space: jump  Q: quit"
        centered(rows - 1, help_line, color("#9d92c4"), back)
        white, gold = te.WHITE, color("#ffd84a")
        red, soft = color("#ff6470"), color("#c9c3ee")
        if game.state == "title":
            panel([("SLIME HOPPER", gold), ("", white),
                   ("Reach the green flag.", white),
                   ("Jump on slimes, never on spikes.", soft),
                   ("", white), ("Space: start", gold)])
        elif game.state == "won":
            record = "A new best time!" if game.new_best else f"Best time: {game.best} s"
            panel([("YOU MADE IT!", gold), ("", white),
                   (f"Coins {game.coins} of {game.level.coin_count} in {int(game.seconds)} s", white),
                   (record, soft), ("", white), ("R: play again   Q: quit", gold)])
        elif game.state == "over":
            panel([("GAME OVER", red), ("", white),
                   (f"Coins {game.coins} of {game.level.coin_count}", white),
                   ("", white), ("R: try again   Q: quit", gold)])


class Game(Node):
    def __init__(self):
        super().__init__(name="Game")
        self.best = te.load("best_time")
        self.level = None
        self.size = None        # of the screen the camera was aimed for
        self.safe = 0.0

    def start(self, state):
        if self.level:
            self.level.queue_free()
        self.coins = 0
        self.lives = LIVES
        self.seconds = 0.0
        self.new_best = False
        self.safe = GRACE
        self.state = state
        self.level = world.add(Level())
        self.aim(snap=True)

    def hurt(self):
        if self.state != "play":
            return
        player = self.level.player
        self.lives -= 1
        self.level.burst(player.position, color(COLORS["r"]))
        camera.shake(2, 0.25)
        te.beep(150, 0.35, "saw", 0.35)
        player.visible = False
        if self.lives <= 0:
            self.state = "over"
        else:
            self.state = "dead"
            te.after(0.8, self.revive)

    def revive(self):
        if self.state == "dead":
            player = self.level.player
            player.position = player.spawn
            player.velocity = vec2(0, 0)
            player.visible = True
            self.safe = GRACE
            self.state = "play"
            self.aim(snap=True)

    def win(self):
        self.state = "won"
        took = int(self.seconds)
        if self.best is None or took < self.best:
            self.best, self.new_best = took, True
            try:
                te.save("best_time", took)
            except OSError:
                pass            # the game goes on without a record
        for i, pitch in enumerate([523, 659, 784, 1047]):
            te.after(0.13 * i, lambda p=pitch: te.beep(p, 0.13, "triangle", 0.45))

    def aim(self, snap=False):
        """Where the camera wants to be: on the player, without leaving the level."""
        width, height = te.screen.width, te.screen.height
        line = height // te.screen.rows
        player = self.level.player.position
        x = te.clamp(player.x, width / 2, max(width / 2, WIDE - width / 2))
        # The bottom of the level sits on the help line; a high jump pulls the view up.
        y = min(HIGH + line - height / 2, player.y - line - 14 + height / 2)
        if not snap:
            x = te.lerp(camera.position.x, x, 0.2)
            y = te.lerp(camera.position.y, y, 0.15)
        camera.position = vec2(x, y)

    def update(self, dt):
        if te.key_pressed("q") or te.key_pressed("esc"):
            te.quit()
        elif te.key_pressed("r"):
            self.start("play")
        elif self.state == "title":
            if te.key_pressed("space") or te.key_pressed("enter"):
                self.state = "play"
        else:
            if self.state == "play":
                self.seconds += dt
                self.safe = max(0.0, self.safe - dt)
                # The player blinks while the slimes can do no harm.
                self.level.player.picture.visible = int(self.safe * 10) % 2 == 0
            if self.state != "over":
                self.aim()
        # In a window of another size the camera goes to its place at once, on the title too.
        size = (te.screen.width, te.screen.height)
        if size != self.size:
            self.size = size
            self.aim(snap=True)


app = te.App(title="Slime Hopper", mode="half")
world = app.root
game = world.add(Game())
world.add(Backdrop(z=-10))
camera = world.add(Camera2D())
world.add(Hud(z=20))
game.start("title")
app.run()
