# Pong: one player against the computer, or two on one keyboard.
# Run it with: tern run examples/tern/pong
import math
import random

import te
from te import color

# The court is measured in its own units, so the game plays the same in any window.
COURT_W, COURT_H = 160.0, 90.0
PADDLE_H = 18.0
PADDLE_X = 6.0          # distance from each end
BALL = 1.5              # half the side of the ball
TARGET = 7              # points that win
PLAYER_SPEED = 85.0
AI_SPEED = 48.0
FIRST_SPEED = 68.0
TOP_SPEED = 135.0

BACK = color("#0b1020")
LINE = color("#2b3a66")
LEFT = color("#4fd1ff")
RIGHT = color("#ff7a59")
BALL_COLOR = color("#fff4c2")
DIM = color("#8fa0c8")


class Paddle:
    def __init__(self, x, tint):
        self.x = x
        self.y = COURT_H / 2
        self.tint = tint
        self.score = 0
        self.error = 0.0    # how far off the computer aims
        self.flash = 0.0

    def move(self, step):
        self.y = te.clamp(self.y + step, PADDLE_H / 2, COURT_H - PADDLE_H / 2)


class Ball:
    def __init__(self):
        self.reset(random.choice([-1, 1]))

    def reset(self, toward):
        self.x, self.y = COURT_W / 2, random.uniform(20, COURT_H - 20)
        self.speed = FIRST_SPEED
        angle = random.uniform(-0.6, 0.6)
        self.vx = toward * math.cos(angle) * self.speed
        self.vy = math.sin(angle) * self.speed
        self.trail = []


left = Paddle(PADDLE_X, LEFT)
right = Paddle(COURT_W - PADDLE_X, RIGHT)
ball = Ball()
state = "title"         # title, serve, play, pause or over
paused = "play"         # what the pause goes back to: serve or play
players = 1
wait = 0.0
winner = ""
clock = 0.0


def beep(freq, seconds=0.05, wave="square", volume=0.25):
    te.beep(freq, seconds, wave, volume)


def jingle(notes):
    for i, freq in enumerate(notes):
        te.after(0.11 * i, lambda f=freq: beep(f, 0.1, "triangle", 0.4))


def start(how_many):
    global players, state, wait
    players = how_many
    left.score = right.score = 0
    left.y = right.y = COURT_H / 2
    ball.reset(random.choice([-1, 1]))
    state, wait = "serve", 0.8
    beep(660, 0.08)


def intercept(paddle):
    """Where the ball will cross the paddle's line, bouncing on the walls."""
    if ball.vx == 0:
        return ball.y
    time = (paddle.x - ball.x) / ball.vx
    span = COURT_H - 2 * BALL
    y = (ball.y - BALL + ball.vy * time) % (2 * span)
    if y > span:
        y = 2 * span - y
    return y + BALL


def computer(paddle, dt):
    coming = (ball.vx > 0) == (paddle.x > COURT_W / 2)
    aim = intercept(paddle) + paddle.error if coming else COURT_H / 2
    step = (AI_SPEED if coming else AI_SPEED / 2) * dt
    paddle.move(te.clamp(aim - paddle.y, -step, step))


def controls(dt):
    w = te.key_down("w")
    s = te.key_down("s")
    up = te.key_down("up")
    down = te.key_down("down")
    if players == 1:
        w, s = w or up, s or down
    left.move((int(s) - int(w)) * PLAYER_SPEED * dt)
    if players == 2:
        right.move((int(down) - int(up)) * PLAYER_SPEED * dt)
    else:
        computer(right, dt)


def bounce(paddle, direction):
    offset = te.clamp((ball.y - paddle.y) / (PADDLE_H / 2 + BALL), -1.0, 1.0)
    ball.speed = min(TOP_SPEED, ball.speed * 1.05)
    angle = offset * 1.0
    ball.vx = direction * math.cos(angle) * ball.speed
    ball.vy = math.sin(angle) * ball.speed
    paddle.flash = 0.12
    # The computer aims a little differently after every hit, and sometimes misses.
    left.error = random.uniform(-12.5, 12.5)
    right.error = random.uniform(-12.5, 12.5)
    beep(520 if direction > 0 else 440)


def advance(dt):
    """Moves the ball. Returns the paddle that scored, or None."""
    old_x, old_y = ball.x, ball.y
    ball.trail.append((ball.x, ball.y))
    del ball.trail[:-7]
    ball.x += ball.vx * dt
    ball.y += ball.vy * dt
    if ball.y < BALL:
        ball.y, ball.vy = 2 * BALL - ball.y, abs(ball.vy)
        beep(300, 0.03, "triangle")
    elif ball.y > COURT_H - BALL:
        ball.y, ball.vy = 2 * (COURT_H - BALL) - ball.y, -abs(ball.vy)
        beep(300, 0.03, "triangle")
    for paddle, direction in ((left, 1), (right, -1)):
        face = paddle.x + direction * 1.5
        before = (old_x - face) * direction - BALL
        after = (ball.x - face) * direction - BALL
        if before >= 0 > after:
            share = before / (before - after)
            at = old_y + (ball.y - old_y) * share
            if abs(at - paddle.y) <= PADDLE_H / 2 + BALL:
                ball.x = face + direction * BALL
                bounce(paddle, direction)
    if ball.x < -4:
        return right
    if ball.x > COURT_W + 4:
        return left
    return None


def point(scorer):
    global state, wait, winner
    scorer.score += 1
    if scorer.score >= TARGET:
        state = "over"
        if players == 2:
            winner = "LEFT WINS" if scorer is left else "RIGHT WINS"
        else:
            winner = "YOU WIN" if scorer is left else "YOU LOSE"
        jingle([392, 523, 659, 784] if winner != "YOU LOSE" else [392, 330, 262, 196])
    else:
        ball.reset(-1 if scorer is left else 1)
        state, wait = "serve", 1.0
        beep(180, 0.25, "saw", 0.3)


def update(dt):
    global state, paused, wait, clock
    clock += dt
    if te.key_pressed("q") or te.key_pressed("esc"):
        te.quit()
        return
    left.flash = max(0.0, left.flash - dt)
    right.flash = max(0.0, right.flash - dt)
    if state == "title":
        # The computer plays both sides behind the title.
        computer(left, dt)
        computer(right, dt)
        scorer = advance(dt)
        if scorer:
            ball.reset(1 if scorer is right else -1)
        if te.key_pressed("2"):
            start(2)
        elif te.key_pressed("1") or te.key_pressed("space") or te.key_pressed("enter"):
            start(1)
    elif state == "over":
        if te.key_pressed("space") or te.key_pressed("enter"):
            start(players)
        elif te.key_pressed("1"):
            start(1)
        elif te.key_pressed("2"):
            start(2)
    elif state == "pause":
        if te.key_pressed("p") or te.key_pressed("space"):
            state = paused
    elif te.key_pressed("p"):
        paused, state = state, "pause"
    else:
        controls(dt)
        if state == "serve":
            wait -= dt
            if wait <= 0:
                state = "play"
        else:
            scorer = advance(dt)
            if scorer:
                point(scorer)


def centered(row, words, fg=te.WHITE, bold=False):
    col = (te.screen.cols - te.text_width(words)) // 2
    te.text(col, row, words, fg=fg, bold=bold)


def big(y, words, tint, scale):
    if 8 * len(words) > te.screen.width:
        centered(y * te.screen.rows // te.screen.height, words, tint, True)
        return
    x = (te.screen.width - 8 * scale * len(words)) // 2
    te.pixel_text(x + scale, y + scale, words, color("#000000"), scale=scale)
    te.pixel_text(x, y, words, tint, scale=scale)


def draw():
    te.cls(BACK)
    cols, rows = te.screen.cols, te.screen.rows
    width, height = te.screen.width, te.screen.height
    line = height // rows
    # The court is between the score at the top and the help at the bottom.
    top, high = line, height - 2 * line - 1
    sx, sy = width / COURT_W, high / COURT_H

    def box(x, y, w, h, tint):
        te.rectfill(round(x * sx), top + round(y * sy), max(1, round(w * sx)),
                    max(1, round(h * sy)), tint)

    # Once the match is over the net and the paddles go, to leave the result clear.
    dash = 0.0
    while state != "over" and dash < COURT_H:
        box(COURT_W / 2 - 0.5, dash + 1.5, 1, 3, LINE)
        dash += 7.5
    te.rectfill(0, top - 1, width, 1, LINE)
    te.rectfill(0, top + high, width, 1, LINE)

    digits = max(1, height // 40)
    scores = [] if state == "title" else [(left, width // 4), (right, width * 3 // 4)]
    for paddle, middle in scores:
        words = str(paddle.score)
        te.pixel_text(middle - 4 * digits * len(words), top + 2, words,
                      paddle.tint.lerp(BACK, 0.45), scale=digits)

    if state != "over":
        for paddle in (left, right):
            tint = te.WHITE if paddle.flash > 0 else paddle.tint
            box(paddle.x - 1.5, paddle.y - PADDLE_H / 2, 3, PADDLE_H, tint)

    side = max(2, round(2 * BALL * sx))
    if state != "over":
        for i, (x, y) in enumerate(ball.trail):
            fade = BACK.lerp(BALL_COLOR, (i + 1) / 16)
            te.rectfill(round(x * sx) - side // 2, top + round(y * sy) - side // 2,
                        side, side, fade)
        if state != "serve" or int(wait * 8) % 2 == 0:
            te.rectfill(round(ball.x * sx) - side // 2, top + round(ball.y * sy) - side // 2,
                        side, side, BALL_COLOR)

    if players == 2 and state != "title":
        te.text(1, 0, "LEFT", fg=LEFT, bold=True)
        te.text(cols - 6, 0, "RIGHT", fg=RIGHT, bold=True)
    elif state != "title":
        te.text(1, 0, "YOU", fg=LEFT, bold=True)
        te.text(cols - 4, 0, "CPU", fg=RIGHT, bold=True)

    middle = rows // 2
    if state == "title":
        scale = max(1, min(width // 40, height // 20))
        big(height // 2 - 8 * scale - 2, "PONG", BALL_COLOR, scale)
        centered(middle + 2, " 1  one player     2  two players ", bold=True)
        if clock % 1.0 < 0.7:
            centered(middle + 4, f" Press Space to play: first to {TARGET} wins ", DIM)
    elif state == "pause":
        centered(middle, "  PAUSED  ", BALL_COLOR, True)
    elif state == "over":
        scale = max(1, min(width // (8 * len(winner) + 8), height // 24))
        tint = LEFT if left.score > right.score else RIGHT
        big(height // 2 - 8 * scale - 1, winner, tint, scale)
        centered(middle + 2, f" {left.score} - {right.score} ", bold=True)
        centered(min(middle + 4, rows - 3), " Space: play again ", DIM)
        centered(min(middle + 5, rows - 2), " 1: one player   2: two players ", DIM)

    if players == 2 and state != "title":
        keys = "W/S: left paddle  Up/Down: right paddle  P: pause  Q: quit"
    else:
        keys = "W/S or Up/Down: move   P: pause   Q or Esc: quit"
    centered(rows - 1, keys, DIM)


te.run(update, draw, title="Pong")
