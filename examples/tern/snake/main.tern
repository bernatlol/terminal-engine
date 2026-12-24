# Snake: eat the apples, do not bite the walls or yourself.
# Run it with: tern run examples/tern/snake
import random

import te
from te import color

# The board, in squares. It is drawn as large as the window allows.
BOARD_W, BOARD_H = 36, 18
GOAL = 25               # apples that win
SLOW, FAST = 0.16, 0.075

BACK = color("#0d1117")
GRASS = (color("#14261b"), color("#172c1f"))
WALL = color("#5b7a5e")
HEAD = color("#d8ff7a")
BODY = color("#63d35a")
TAIL = color("#2c8a48")
APPLE = color("#ff5a54")
STALK = color("#9be26a")
GOLD = color("#ffd24a")
DIM = color("#8aa08c")

TURNS = {
    "up": (0, -1), "w": (0, -1),
    "down": (0, 1), "s": (0, 1),
    "left": (-1, 0), "a": (-1, 0),
    "right": (1, 0), "d": (1, 0),
}

state = "title"         # title, play, pause, dead or won
body = []
heading = (1, 0)
queued = []             # turns asked for and not taken yet
food = (0, 0)
bonus = None            # a golden apple, worth three, that does not stay
bonus_left = 0.0
score = 0
best = te.load("best", 0)
new_best = False
wait = 0.0
clock = 0.0


def free_square():
    taken = set(body)
    taken.add(food)
    if bonus:
        taken.add(bonus)
    free = [(x, y) for y in range(BOARD_H) for x in range(BOARD_W) if (x, y) not in taken]
    return random.choice(free) if free else None


def reset():
    global body, heading, queued, food, bonus, score, wait, state, new_best
    y = BOARD_H // 2
    body = [(8, y), (7, y), (6, y)]
    heading = (1, 0)
    queued = []
    bonus = None
    food = (BOARD_W - 10, y)
    score = 0
    new_best = False
    wait = SLOW
    state = "play"


def jingle(notes, wave="triangle"):
    for i, freq in enumerate(notes):
        te.after(0.1 * i, lambda f=freq: te.beep(f, 0.09, wave, 0.4))


def keep_score():
    """Saves a best score as soon as it is one, so that leaving in the middle does not lose it."""
    global best, new_best
    if score > best:
        best, new_best = score, True
        try:
            te.save("best", best)
        except OSError:
            pass            # the game goes on, and the next apple tries again


def finish(how):
    global state
    state = how
    if how == "won":
        jingle([523, 659, 784, 1047, 784, 1047])
    else:
        te.beep(110, 0.35, "saw", 0.4)
        te.after(0.15, lambda: te.beep(70, 0.4, "noise", 0.25))


def step():
    global heading, food, bonus, bonus_left, score
    if queued:
        heading = queued.pop(0)
    head = (body[0][0] + heading[0], body[0][1] + heading[1])
    grows = head == food or head == bonus
    # The tail square is free unless the snake grows in this step.
    blocking = body if grows else body[:-1]
    if not (0 <= head[0] < BOARD_W and 0 <= head[1] < BOARD_H) or head in blocking:
        finish("dead")
        return
    body.insert(0, head)
    if not grows:
        body.pop()
        return
    if head == bonus:
        score += 3
        bonus = None
        jingle([880, 1175, 1568], "square")
    else:
        score += 1
        te.beep(660, 0.05, "square", 0.25)
        food = free_square()
        if bonus is None and random.random() < 0.18 and food:
            bonus = free_square()
            bonus_left = 6.0
    keep_score()
    if score >= GOAL or food is None:
        finish("won")


def steer():
    for key, way in TURNS.items():
        if te.key_pressed(key):
            last = queued[-1] if queued else heading
            if way != last and way != (-last[0], -last[1]) and len(queued) < 2:
                queued.append(way)


def update(dt):
    global state, wait, clock, bonus, bonus_left
    clock += dt
    if te.key_pressed("q") or te.key_pressed("esc"):
        te.quit()
        return
    start = te.key_pressed("space") or te.key_pressed("enter")
    if state in ("title", "dead", "won"):
        if start:
            reset()
        return
    if state == "pause":
        if start or te.key_pressed("p"):
            state = "play"
        return
    if te.key_pressed("p"):
        state = "pause"
        return
    steer()
    if bonus:
        bonus_left -= dt
        if bonus_left <= 0:
            bonus = None
    wait -= dt
    if wait <= 0:
        wait += max(FAST, SLOW - 0.004 * score)
        step()


def centered(row, words, fg=te.WHITE, bg=None, bold=False):
    col = (te.screen.cols - te.text_width(words)) // 2
    te.text(col, row, words, fg=fg, bg=bg, bold=bold)


def panel(lines, edge):
    """A box in the middle of the screen with a line of text in each row."""
    wide = max(te.text_width(words) for words, _ in lines) + 6
    high = len(lines) + 2
    col = (te.screen.cols - wide) // 2
    row = (te.screen.rows - high) // 2
    te.box(col, row, wide, high, style="round", fg=edge, bg=BACK)
    for i, (words, tint) in enumerate(lines):
        centered(row + 1 + i, words, tint, BACK)


def draw():
    te.cls(BACK)
    cols, rows = te.screen.cols, te.screen.rows
    width, height = te.screen.width, te.screen.height
    line = height // rows
    # A row of text above the board and another below it.
    size = max(1, min((width - 2) // BOARD_W, (height - 2 * line - 2) // BOARD_H))
    left = (width - BOARD_W * size) // 2
    top = line + max(1, (height - 2 * line - BOARD_H * size) // 2)

    te.rectfill(left - 1, top - 1, BOARD_W * size + 2, BOARD_H * size + 2, WALL)
    for y in range(BOARD_H):
        for x in range(BOARD_W):
            te.rectfill(left + x * size, top + y * size, size, size, GRASS[(x + y) % 2])

    def square(at, tint):
        te.rectfill(left + at[0] * size, top + at[1] * size, size, size, tint)

    length = len(body)
    for i in range(length - 1, 0, -1):
        square(body[i], BODY.lerp(TAIL, i / length))
    if body:
        dead = state == "dead" and int(clock * 6) % 2 == 0
        square(body[0], APPLE if dead else HEAD)

    if state != "title":
        square(food or (0, 0), APPLE)
        if size >= 3:
            te.rectfill(left + food[0] * size + size // 2, top + food[1] * size, 1, 1, STALK)
    if bonus and (bonus_left > 2 or int(clock * 8) % 2 == 0):
        square(bonus, GOLD)

    te.text(1, 0, f"Apples: {score}/{GOAL}", bold=True)
    record = f"Best: {max(best, score)}"
    te.text(cols - len(record) - 1, 0, record, fg=GOLD)
    centered(rows - 1, "Arrows or WASD: turn   P: pause   Q or Esc: quit", DIM)

    if state == "title":
        panel([("S N A K E", HEAD),
               ("", DIM),
               (f"Eat {GOAL} apples to win. Gold ones count triple.", te.WHITE),
               ("Press Space to start", DIM)], BODY)
    elif state == "pause":
        panel([("PAUSED", GOLD), ("Space to go on", DIM)], GOLD)
    elif state == "dead":
        lines = [("GAME OVER", APPLE), (f"You ate {score}", te.WHITE)]
        if new_best:
            lines.append(("A new best!", GOLD))
        lines.append(("Space: again", DIM))
        panel(lines, APPLE)
    elif state == "won":
        panel([("YOU WIN!", HEAD), (f"{score} apples", te.WHITE), ("Space: again", DIM)], GOLD)


body = [(20, 9), (19, 9), (18, 9), (17, 9), (16, 9)]
te.run(update, draw, title="Snake")
