# Star Catcher: a small game with an options menu made of the widgets of te.ui. Catch twenty stars and
# keep clear of the rocks. Esc pauses the game and opens the menu: volume of the music and of the
# effects, difficulty, drawing mode, full screen and more. What is chosen there is kept.
# Run it with: tern run examples/tern/options
import math
import random

import te
from te import Node, color, ui, vec2

# The field is measured in its own units, so the game plays the same in any window.
WIDE, HIGH = 100.0, 60.0
GOAL = 20
SHIELDS = 3
# The corners of a round thing.
CIRCLE = [(math.cos(i * math.tau / 12), math.sin(i * math.tau / 12)) for i in range(12)]

LEVELS = ["Easy", "Normal", "Hard"]
# Seconds between rocks, between stars, and how fast they fall.
PACE = [(0.9, 0.9, 15.0), (0.55, 1.0, 21.0), (0.34, 1.1, 28.0)]
MODES = [("Half", "half"), ("Quad", "quadrant"), ("Sextant", "sextant")]

GOLD = color("#ffd84a")
PANEL = color("#1e2130")    # the background of the menu
RED = color("#ff6470")
SOFT = color("#a9a2d6")
WHITE = te.WHITE


def load_options():
    """What was chosen the last time, or the usual when there is nothing that can be read."""
    chosen = {"music": 60, "effects": 80, "level": 1, "mode": 0, "full": False, "stars": True}
    try:
        kept = te.load("options", {})
    except (OSError, ValueError):
        return chosen
    if not isinstance(kept, dict):
        return chosen
    for name, usual in chosen.items():
        value = kept.get(name)
        if type(value) is type(usual):
            chosen[name] = value
    chosen["music"] = min(100, max(0, chosen["music"]))
    chosen["effects"] = min(100, max(0, chosen["effects"]))
    chosen["level"] = chosen["level"] if 0 <= chosen["level"] < len(LEVELS) else 1
    chosen["mode"] = chosen["mode"] if 0 <= chosen["mode"] < len(MODES) else 0
    return chosen


options = load_options()


def keep_options():
    try:
        te.save("options", options)
    except OSError:
        pass            # the game goes on without remembering them


def apply_volume():
    te.audio.bus("music").volume = options["music"] / 100
    te.audio.bus("sfx").volume = options["effects"] / 100


def beep(pitch, seconds=0.08, wave="square", volume=0.3):
    te.beep(pitch, seconds, wave, volume)


class Thing:
    def __init__(self, star, x, speed):
        self.star = star
        self.at = vec2(x, -4)
        self.speed = speed
        self.radius = 2.2 if star else random.uniform(2.4, 4.6)
        self.drift = 0.0 if star else random.uniform(-5, 5)
        self.turn = random.uniform(0, 6.3)


class Game(Node):
    def __init__(self):
        super().__init__(name="Game")
        self.sky = [(random.uniform(0, 1), random.uniform(0, 1), random.uniform(0, 6.3))
                    for _ in range(70)]
        self.time = 0.0
        self.restart()
        self.state = "title"

    def restart(self):
        self.ship = vec2(WIDE / 2, HIGH - 7)
        self.things = []
        self.sparks = []
        self.stars = 0
        self.shields = SHIELDS
        self.safe = 0.0         # seconds left in which a rock does no harm
        self.rock_in = 0.6
        self.star_in = 0.3
        self.state = "play"

    def burst(self, at, tint, count):
        for _ in range(count):
            self.sparks.append([at.copy(), vec2(random.uniform(-22, 22), random.uniform(-22, 22)),
                                tint, random.uniform(0.2, 0.55)])

    def field(self):
        """Where the field is on the screen, in pixels: left, top, width and height."""
        width, height = te.screen.width, te.screen.height
        line = height // te.screen.rows
        room = height - 2 * line
        if options["full"]:
            return 0, line, width, room
        high = room - 4
        wide = min(width - 6, int(high * 1.5 / te.screen.pixel_aspect))
        return (width - wide) // 2, line + 2, wide, high

    def update(self, dt):
        self.time += dt
        if te.key_pressed("q"):
            te.quit()
        elif te.key_pressed("esc"):
            open_menu()
        elif te.mouse.pressed("left") and te.mouse.row == 0 and te.mouse.col >= te.screen.cols - 14:
            open_menu()
        elif self.state != "play":
            if te.key_pressed("space") or te.key_pressed("enter"):
                self.restart()
        else:
            self.play(dt)

    def play(self, dt):
        ship = self.ship
        push = vec2(te.axis("left", "right") + te.axis("a", "d"),
                    te.axis("up", "down") + te.axis("w", "s"))
        ship.x += te.clamp(push.x, -1, 1) * 42 * dt
        ship.y += te.clamp(push.y, -1, 1) * 30 * dt
        if te.mouse.dx != 0 or te.mouse.dy != 0:
            left, top, wide, high = self.field()
            ship.x = (te.mouse.x - left) * WIDE / wide
            ship.y = (te.mouse.y - top) * HIGH / high
        ship.x = te.clamp(ship.x, 3, WIDE - 3)
        ship.y = te.clamp(ship.y, HIGH * 0.45, HIGH - 5)
        rock_every, star_every, speed = PACE[options["level"]]
        self.rock_in -= dt
        self.star_in -= dt
        if self.rock_in <= 0:
            self.rock_in = rock_every * random.uniform(0.6, 1.4)
            self.things.append(Thing(False, random.uniform(4, WIDE - 4),
                                     speed * random.uniform(0.8, 1.4)))
        if self.star_in <= 0:
            self.star_in = star_every * random.uniform(0.7, 1.3)
            self.things.append(Thing(True, random.uniform(5, WIDE - 5), speed * 0.8))
        self.safe = max(0.0, self.safe - dt)
        for thing in list(self.things):
            thing.at.y += thing.speed * dt
            thing.at.x += thing.drift * dt
            thing.turn += dt * 3
            if thing.at.y > HIGH + 5:
                self.things.remove(thing)
            elif thing.star and thing.at.distance(ship) < thing.radius + 3.2:
                self.things.remove(thing)
                self.stars += 1
                self.burst(thing.at, GOLD, 8)
                coin.play(volume=0.7)
                if self.stars >= GOAL:
                    self.state = "won"
                    for i, pitch in enumerate([523, 659, 784, 1047]):
                        te.after(0.13 * i, lambda p=pitch: beep(p, 0.13, "triangle", 0.5))
                    return
            elif not thing.star and self.safe <= 0 and thing.at.distance(ship) < thing.radius + 2.0:
                self.things.remove(thing)
                self.shields -= 1
                self.safe = 1.2
                self.burst(ship, RED, 16)
                beep(120, 0.3, "saw", 0.45)
                if self.shields <= 0:
                    self.state = "lost"
                    beep(80, 0.6, "noise", 0.35)
                    return
        for spark in self.sparks:
            spark[0] += spark[1] * dt
            spark[3] -= dt
        self.sparks = [s for s in self.sparks if s[3] > 0]

    def draw(self):
        cols, rows = te.screen.cols, te.screen.rows
        left, top, wide, high = self.field()
        sx, sy = wide / WIDE, high / HIGH
        round_x = 1 / te.screen.pixel_aspect

        te.cls(color("#05060f") if options["full"] else color("#151233"))
        te.rectfill(left, top, wide, high, color("#090c22"))
        if not options["full"]:
            te.rect(left - 1, top - 1, wide + 2, high + 2, color("#6258a8"))
        te.clip(left, top, wide, high)

        if options["stars"]:
            for x, y, phase in self.sky:
                glow = 0.5 + 0.5 * math.sin(self.time * 2 + phase)
                down = (y + self.time * 0.04) % 1
                te.pset(left + x * wide, top + down * high,
                        color("#2b3060").lerp(color("#9aa6e8"), glow))

        def disc(at, radius, tint):
            # Round on pixels that are not square too, so it is a polygon of its own.
            ry = max(1, radius * sy)
            rx = max(1, ry * round_x)
            x, y = left + at.x * sx, top + at.y * sy
            te.poly([vec2(x + rx * cos, y + ry * sin) for cos, sin in CIRCLE], tint, fill=True)

        for thing in self.things:
            x, y = left + thing.at.x * sx, top + thing.at.y * sy
            if thing.star:
                arm = max(2, thing.radius * sy)
                wing = max(2, arm * round_x)
                te.trifill(x - wing, y, x, y - arm, x + wing, y, GOLD)
                te.trifill(x - wing, y, x, y + arm, x + wing, y, GOLD)
                te.pset(x, y, WHITE)
            else:
                disc(thing.at, thing.radius, color("#8a6550"))
                crater = thing.at + vec2(math.cos(thing.turn), math.sin(thing.turn)) * (thing.radius * 0.4)
                disc(crater, thing.radius * 0.35, color("#5d4034"))

        for at, _, tint, _ in self.sparks:
            te.pset(left + at.x * sx, top + at.y * sy, tint)

        # The ship blinks while a rock cannot harm it.
        if self.state != "lost" and int(self.safe * 10) % 2 == 0:
            x, y = left + self.ship.x * sx, top + self.ship.y * sy
            flame = 2 + (int(self.time * 16) % 2)
            te.trifill(x - 2 * sx, y + 3 * sy, x + 2 * sx, y + 3 * sy, x, y + (3 + flame) * sy,
                       color("#ff9a3c"))
            te.trifill(x - 4 * sx, y + 3 * sy, x + 4 * sx, y + 3 * sy, x, y - 4 * sy,
                       color("#66d9ff"))
            te.rectfill(x - 1, y - 1, 2, max(1, int(2 * sy)), color("#1b3a66"))
        te.clip()

        back = color("#171232")
        te.fill_cells(0, 0, cols, 1, bg=back)
        te.text(1, 0, f"Stars {self.stars}/{GOAL}", fg=GOLD, bg=back, bold=True)
        shields = f"Shields {self.shields}"
        if cols >= 50:
            shields += f"  {LEVELS[options['level']]}"
        centered(0, shields, RED if self.shields == 1 else SOFT, back)
        te.text(cols - 13, 0, "Esc: options", fg=WHITE, bg=back)
        te.fill_cells(0, rows - 1, cols, 1, bg=back)
        help_line = "Arrows/WASD or mouse: fly   Esc: options   Q: quit"
        if te.text_width(help_line) > cols:
            help_line = "Arrows: fly  Esc: options  Q: quit"
        centered(rows - 1, help_line, SOFT, back)

        if menu.visible:
            mark_rows()
            return
        if self.state == "title":
            panel([("STAR CATCHER", GOLD), ("", WHITE),
                   (f"Catch {GOAL} stars. Dodge the rocks.", WHITE),
                   ("", WHITE), ("Space: start    Esc: options", GOLD)])
        elif self.state == "won":
            panel([("YOU WIN!", GOLD), ("", WHITE),
                   (f"{GOAL} stars on {LEVELS[options['level']]}.", WHITE),
                   ("", WHITE), ("Space: play again   Q: quit", GOLD)])
        elif self.state == "lost":
            panel([("THE SHIP IS LOST", RED), ("", WHITE),
                   (f"You caught {self.stars} of {GOAL} stars.", WHITE),
                   ("", WHITE), ("Space: try again   Q: quit", GOLD)])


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


# The menu.

def open_menu():
    app.paused = True
    menu.visible = True
    resume.focus()


def close_menu():
    menu.visible = False
    app.paused = False
    keep_options()


def play_again():
    game.restart()
    close_menu()


def chose(name, value):
    options[name] = value
    apply_volume()
    if name == "mode":
        te.screen.set_mode(MODES[value][1])
    keep_options()


# The rows of the menu that hold a setting: (title, label, control).
rows = []


def row(title, widget):
    label = ui.Label(" " + title, width=13)
    rows.append((title, label, widget))
    return ui.HBox(children=[label, widget])


def choice(names, selected, on_change):
    """One of a few, shown side by side. Left and Right change it; Up and Down only pass over it."""
    pages = [ui.Label("", name=name) for name in names]
    return ui.Tabs(selected=selected, on_change=on_change, grow=1, height=1, children=pages)


def switch(name):
    return choice(["Off", "On"], int(options[name]), lambda i: chose(name, i == 1))


def volume(name):
    return ui.Slider(0, 100, value=options[name], step=10, grow=1,
                     on_change=lambda v: chose(name, int(v)))


def mark_rows():
    """Lights the title of the row that has the keyboard, and the track of its slider."""
    for title, label, widget in rows:
        lit = widget.focused
        label.text = ("▸" if lit else " ") + title
        label.color = color("#171232") if lit else WHITE
        label.background = GOLD if lit else PANEL
        if isinstance(widget, ui.Slider):
            # The knob of a slider with the keyboard is dark, so it needs a lighter track to be seen.
            widget.background = color("#7d83b4") if lit else PANEL


def hint(words):
    return ui.Label(words, wrap=False, height=1, text_align="center", color=SOFT)


resume = ui.Button("Resume", on_click=close_menu)
menu = ui.Dialog("Options", visible=False, width=48, border="round", on_close=close_menu, children=[
    ui.VBox(children=[
        row("Music", volume("music")),
        row("Effects", volume("effects")),
        ui.Label(""),
        row("Difficulty", choice(LEVELS, options["level"], lambda i: chose("level", i))),
        row("Graphics", choice([name for name, _ in MODES], options["mode"],
                               lambda i: chose("mode", i))),
        ui.Label(""),
        row("Full screen", switch("full")),
        row("Star field", switch("stars")),
        ui.Label(""),
        ui.HBox(gap=2, justify="center", children=[
            resume, ui.Button("Restart", on_click=play_again),
            # While the menu is open the keys are its own, so Q is a shortcut of this button.
            ui.Button("Quit", shortcut="q", on_click=te.quit)]),
        ui.Label(""),
        hint("Up/Down: choose   Left/Right: change"),
        hint("Enter: press   Esc: resume"),
    ])])

coin = te.Sound.load("assets/coin.wav")
app = te.App(title="Star Catcher", mode=MODES[options["mode"]][1])
# The arrows fly the ship until the menu is open.
ui.auto_focus = False
game = app.root.add(Game())
app.root.add(menu)
apply_volume()
te.music.play("assets/music.ogg", loop=True)
app.run()
keep_options()
