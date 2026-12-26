# Breakout: clear three walls of bricks without losing the ball.
# Run it with: tern run examples/tern/breakout
import math
import random

import te
from te import color, vec2

# The court is measured in its own units, so the game plays the same in any window. Only the rows of
# bricks give a little, see `fit_rows`.
COURT_W, COURT_H = 160.0, 90.0
BRICK_W, BRICK_H = 16.0, 5.0
BRICKS_TOP = 8.0
PADDLE_Y = 84.0
BALL = 1.4              # half the side of the ball
PADDLE_SPEED = 120.0

BACK = color("#0e0a1f")
EDGE = color("#3d2f6e")
PADDLE = color("#7ee8ff")
BALL_COLOR = color("#ffffff")
GOLD = color("#ffd24a")
RED = color("#ff5a6e")
DIM = color("#9d92c4")
ROWS = [color("#ff5a6e"), color("#ff9a4d"), color("#ffd24a"), color("#6fdc7a"),
        color("#4fc4ff"), color("#a684ff")]

# '.' is a gap, '1' breaks at once, '2' takes two hits.
LEVELS = [
    ["..........",
     "1111111111",
     "1111111111",
     "1111111111",
     "1111111111"],
    ["....22....",
     "...1111...",
     "..111111..",
     ".11111111.",
     "2222222222"],
    ["2.2.22.2.2",
     "1111111111",
     "11..22..11",
     "11..11..11",
     "1111111111",
     "2.2.22.2.2"],
]

cheer = te.Sound.load("assets/coin.wav")


class Brick:
    def __init__(self, col, row, hits, tint):
        self.x = col * BRICK_W
        self.row = row
        self.hits = hits
        self.tint = tint

    @property
    def y(self):
        return BRICKS_TOP + self.row * row_height


class Banner:
    """The name of the level, which slides in and out."""

    def __init__(self):
        self.y = -20.0
        self.words = ""

    def show(self, words):
        self.words = words
        self.y = -20.0
        te.tween(self, "y", 45.0, 0.6, ease="back_out")
        te.after(1.6, self.leave)

    def leave(self):
        te.tween(self, "y", 110.0, 0.4, ease="quad_in")


banner = Banner()
bricks = []
sparks = []             # [position, speed, color, time left]
capsules = []           # [x, y, kind]
state = "title"         # title, ready, play, pause, over or won
level = 0
lives = 3
score = 0
best = te.load("best", 0)
paddle_x = COURT_W / 2
ball = vec2(COURT_W / 2, PADDLE_Y - 3)
way = vec2(0, -1)       # direction of the ball, of length 1
speed = 62.0
wide_left = 0.0
slow_left = 0.0
new_best = False
row_height = BRICK_H


def beep(freq, seconds=0.04, wave="square", volume=0.22):
    te.beep(freq, seconds, wave, volume)


def paddle_width():
    return 36.0 if wide_left > 0 else 25.0


def court_pixels():
    """Where the court is on the screen: its first pixel row and its height."""
    line = te.screen.height // te.screen.rows
    return line, max(1, te.screen.height - 2 * line - 1)


def fit_rows():
    """Makes a row of bricks a whole number of pixels high, so that all rows look as thick."""
    global row_height
    high = court_pixels()[1]
    pixels = max(2, math.ceil(BRICK_H * high / COURT_H - 0.25))
    # In a very small window that would push the wall down to the paddle.
    row_height = min(10.0, pixels * COURT_H / high)


def load_level(number):
    global level, bricks, state, speed
    level = number
    bricks = []
    for row, cells in enumerate(LEVELS[number]):
        for col, kind in enumerate(cells):
            if kind != ".":
                bricks.append(Brick(col, row, int(kind), ROWS[row % len(ROWS)]))
    speed = 62.0 + 9.0 * number
    serve()
    banner.show(f"LEVEL {number + 1}")


def serve():
    global state, wide_left, slow_left
    state = "ready"
    wide_left = slow_left = 0.0
    capsules.clear()


def start():
    global lives, score, new_best, paddle_x
    lives, score, new_best = 3, 0, False
    paddle_x = COURT_W / 2
    sparks.clear()
    load_level(0)


def launch():
    global state, way
    state = "play"
    angle = random.uniform(-0.5, 0.5)
    way = vec2(math.sin(angle), -math.cos(angle))
    beep(660, 0.06)


def keep_score():
    """Saves a best score as soon as it is one, so that leaving in the middle does not lose it."""
    global best, new_best
    if score > best:
        best, new_best = score, True
        try:
            te.save("best", best)
        except OSError:
            pass            # the game goes on, and the next point tries again


def add_sparks(x, y, tint, count):
    for _ in range(count):
        sparks.append([vec2(x, y), vec2(random.uniform(-30, 30), random.uniform(-25, 20)),
                       tint, random.uniform(0.25, 0.6)])
    del sparks[:-120]


def hit(brick):
    """One hit on a brick, which may break it and drop a capsule."""
    global score, speed
    brick.hits -= 1
    speed = min(speed + 0.6, 110.0)
    middle = (brick.x + BRICK_W / 2, brick.y + row_height / 2)
    if brick.hits > 0:
        score += 5
        keep_score()
        beep(240, 0.05, "triangle", 0.4)
        add_sparks(middle[0], middle[1], te.WHITE, 3)
        return
    bricks.remove(brick)
    score += 10 * (level + 1)
    keep_score()
    beep(440 + 60 * brick.row, 0.05)
    add_sparks(middle[0], middle[1], brick.tint, 8)
    if random.random() < 0.14:
        capsules.append([middle[0], middle[1], random.choice(["wide", "slow"])])


def overlapped():
    """The brick that the ball is in, or None."""
    for brick in bricks:
        if (brick.x - BALL < ball.x < brick.x + BRICK_W + BALL
                and brick.y - BALL < ball.y < brick.y + row_height + BALL):
            return brick
    return None


def move_ball(dt):
    global lives, state, way
    pace = speed * (0.65 if slow_left > 0 else 1.0)
    moves = max(1, math.ceil(pace * dt / 1.0))
    for _ in range(moves):
        distance = pace * dt / moves
        # One direction at a time, to know which side of a brick was hit.
        ball.x += way.x * distance
        brick = overlapped()
        if brick:
            ball.x -= way.x * distance
            way.x = -way.x
            hit(brick)
        ball.y += way.y * distance
        brick = overlapped()
        if brick:
            ball.y -= way.y * distance
            way.y = -way.y
            hit(brick)
        if ball.x < BALL or ball.x > COURT_W - BALL:
            ball.x = te.clamp(ball.x, BALL, COURT_W - BALL)
            way.x = -way.x
            beep(300, 0.02, "triangle")
        if ball.y < BALL:
            ball.y = BALL
            way.y = abs(way.y)
            beep(300, 0.02, "triangle")
        half = paddle_width() / 2
        if way.y > 0 and PADDLE_Y - BALL <= ball.y <= PADDLE_Y + 2 and abs(ball.x - paddle_x) <= half + BALL:
            # Where it lands on the paddle decides where it goes.
            angle = te.clamp((ball.x - paddle_x) / half, -1.0, 1.0) * 1.05
            way = vec2(math.sin(angle), -math.cos(angle))
            ball.y = PADDLE_Y - BALL
            beep(520, 0.04)
        if ball.y > COURT_H + 2:
            lives -= 1
            if lives <= 0:
                state = "over"
                beep(110, 0.5, "saw", 0.4)
            else:
                serve()
                beep(150, 0.3, "saw", 0.35)
            return


def cleared():
    global state
    cheer.play(volume=0.8)
    if level + 1 < len(LEVELS):
        load_level(level + 1)
    else:
        state = "won"
        for i, freq in enumerate([523, 659, 784, 1047, 1319]):
            te.after(0.12 * i, lambda f=freq: beep(f, 0.12, "triangle", 0.45))


def fall_capsules(dt):
    global wide_left, slow_left
    half = paddle_width() / 2
    for capsule in list(capsules):
        capsule[1] += 28 * dt
        if PADDLE_Y - 2 <= capsule[1] <= PADDLE_Y + 3 and abs(capsule[0] - paddle_x) <= half + 3:
            if capsule[2] == "wide":
                wide_left = 12.0
            else:
                slow_left = 8.0
            capsules.remove(capsule)
            beep(990, 0.12, "triangle", 0.4)
        elif capsule[1] > COURT_H:
            capsules.remove(capsule)


def move_paddle(dt):
    global paddle_x
    push = (int(te.key_down("right") or te.key_down("d"))
            - int(te.key_down("left") or te.key_down("a")))
    paddle_x += push * PADDLE_SPEED * dt
    if te.mouse.dx != 0 or te.mouse.pressed("left"):
        paddle_x = te.mouse.x * COURT_W / te.screen.width
    half = paddle_width() / 2
    paddle_x = te.clamp(paddle_x, half, COURT_W - half)


def update(dt):
    global state, wide_left, slow_left
    if te.key_pressed("q") or te.key_pressed("esc"):
        te.quit()
        return
    fit_rows()
    go = (te.key_pressed("space") or te.key_pressed("enter") or te.mouse.pressed("left"))
    if state in ("title", "over", "won"):
        if go:
            start()
        return
    if state == "pause":
        if go or te.key_pressed("p"):
            state = "play"
        return
    for spark in sparks:
        spark[0] += spark[1] * dt
        spark[1].y += 60 * dt
        spark[3] -= dt
    sparks[:] = [s for s in sparks if s[3] > 0]
    move_paddle(dt)
    if state == "ready":
        ball.x, ball.y = paddle_x, PADDLE_Y - BALL - 0.5
        if go:
            launch()
        return
    if te.key_pressed("p"):
        state = "pause"
        return
    wide_left = max(0.0, wide_left - dt)
    slow_left = max(0.0, slow_left - dt)
    fall_capsules(dt)
    move_ball(dt)
    if not bricks and state == "play":
        cleared()


def centered(row, words, fg=te.WHITE, bg=None, bold=False):
    col = (te.screen.cols - te.text_width(words)) // 2
    te.text(col, row, words, fg=fg, bg=bg, bold=bold)


def big(y, words, tint):
    """Large letters with a shadow from pixel row `y` down, or plain ones where those do not fit.
    Returns the first row of text below them."""
    width = te.screen.width
    line = te.screen.height // te.screen.rows
    if 8 * len(words) > width:
        centered(y // line, words, tint, bold=True)
        return y // line + 1
    scale = max(1, min(width // (8 * len(words) + 8), te.screen.height // 30))
    x = (width - 8 * scale * len(words)) // 2
    te.pixel_text(x + scale, y + scale, words, te.BLACK, scale=scale)
    te.pixel_text(x, y, words, tint, scale=scale)
    return (y + 9 * scale - 1) // line + 1


def draw():
    te.cls(BACK)
    cols, rows = te.screen.cols, te.screen.rows
    width, height = te.screen.width, te.screen.height
    fit_rows()
    top, high = court_pixels()
    sx, sy = width / COURT_W, high / COURT_H

    def box(x, y, w, h, tint, gap=0):
        left, up = round(x * sx), top + round(y * sy)
        te.rectfill(left, up, max(1, round((x + w) * sx) - left - gap),
                    max(1, top + round((y + h) * sy) - up - gap), tint)

    te.rectfill(0, top - 1, width, 1, EDGE)

    # When the game has ended, the court gives way to the result.
    if state not in ("over", "won"):
        for brick in bricks:
            tint = brick.tint.lerp(te.WHITE, 0.55) if brick.hits > 1 else brick.tint
            box(brick.x, brick.y, BRICK_W, row_height, tint, gap=1)

        for spark in sparks:
            te.pset(spark[0].x * sx, top + spark[0].y * sy, spark[2])

        for x, y, kind in capsules:
            tint = GOLD if kind == "wide" else PADDLE
            box(x - 3, y - 1.5, 6, 3, tint)
            if width >= 120:
                te.pset(x * sx, top + y * sy, BACK)

        if state != "title":
            half = paddle_width() / 2
            box(paddle_x - half, PADDLE_Y, 2 * half, 2.5, GOLD if wide_left > 0 else PADDLE)
            side = max(2, round(2 * BALL * sx))
            te.rectfill(round(ball.x * sx) - side // 2, top + round(ball.y * sy) - side // 2,
                        side, side, BALL_COLOR)

    te.text(1, 0, f"Score {score}", bold=True)
    centered(0, f"Level {level + 1}/{len(LEVELS)}", DIM)
    hearts = "Balls " + "o " * max(0, lives)
    te.text(cols - 13, 0, hearts, fg=RED, bold=True)
    centered(rows - 1, "Arrows, A/D or mouse: move  Space: launch  P: pause  Q: quit", DIM)

    if state in ("ready", "play") and -20 < banner.y < 100:
        big(top + round(banner.y * sy), banner.words, GOLD)
    middle = rows // 2
    if state == "title":
        wall_end = top + round((BRICKS_TOP + len(LEVELS[0]) * row_height) * sy)
        below = big(max(top + round(42 * sy), wall_end), "BREAKOUT", GOLD)
        row = max(rows - 8, below)
        centered(row, " Space or click to start ", bold=True)
        centered(row + 2, f" Best score: {best} ", DIM)
    elif state == "ready":
        # Near the paddle, under the place where the name of the level rests.
        row = (top + round(73 * sy)) // (height // rows)
        if middle < row < rows - 1:
            centered(row, "Space or click to launch", DIM)
    elif state == "pause":
        centered(middle, "  PAUSED  ", GOLD, bold=True)
    elif state in ("over", "won"):
        words = "YOU WIN!" if state == "won" else "GAME OVER"
        big(height // 2 - height // 5, words, GOLD if state == "won" else RED)
        centered(middle + 2, f" Score: {score}   Best: {best} ", bold=True)
        if new_best:
            centered(middle + 3, " A new best! ", GOLD)
        centered(min(middle + 5, rows - 2), " Space or click: play again ", DIM)


# The title screen shows the first wall.
for row, cells in enumerate(LEVELS[0]):
    for col, kind in enumerate(cells):
        if kind != ".":
            bricks.append(Brick(col, row, 1, ROWS[row]))
te.run(update, draw, title="Breakout")
