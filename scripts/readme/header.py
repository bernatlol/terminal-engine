"""The header: one view of the maze example, a slice of it still in plain characters and the rest
the finished picture, cut along a stair of cells."""

import common as c

W, H = 1600, 640
# Which maze and where in it (`maze --seed`, `--at`): beside the way out, whose door is the brightest
# thing in a maze, with a corridor of stone and moss going on past it. No other picture of the page
# shows this place.
SEED, POSE = 7, "12.5,5.5,-1.45"
SCREEN_X, SCREEN_Y = 624, 40
# Both views are 1056 pixels wide on the header; this much of them is left of the screen.
LEFT, TOP = 8, 60
# How much the finished picture is enlarged.
PICTURE = 1.1
# The stair: where its top step is, and one step of it, one cell of the picture across by two down.
SEAM_X, STEP_X, STEP_Y = 1076, 26, 42


def view(mode: str, size: str, factor: float):
    """The view as `size` cells in `mode`, and how far up it has to move so that all the views
    lie on top of each other. All sizes used here give the same geometry, but the row of text
    that was cut off the top is not as tall in all of them."""
    up = TOP + round(c.CELL_H * (PICTURE - factor))
    return c.pixels(c.maze_still(mode, size, SEED, POSE), factor), up


def stair() -> list:
    x, y = SEAM_X, -STEP_Y // 2
    points = [(x, y)]
    while y < H + STEP_Y:
        y += STEP_Y
        points.append((x, y))
        x -= STEP_X
        points.append((x, y))
    return points


def stair_x(line: list, y: int) -> int:
    """Where the upright part of the stair is at height `y`."""
    return line[0][0] - STEP_X * ((y - line[0][1]) // STEP_Y)


def check_door(picture, line: list) -> None:
    """The door, the thing to look at, must be large and cut in two by the stair: the same door in
    characters on one side and in solid color on the other."""
    pixels = picture.load()
    # Where each of its pixels is on the header: the yellow frame and the green of the planks, which
    # is bluer than the moss.
    door = [
        (x - LEFT + SCREEN_X, y - TOP + SCREEN_Y)
        for y in range(picture.height)
        for x in range(picture.width)
        if (lambda r, g, b: (r > 170 and 130 < g < 210 and b < 110)
            or (g > 120 and r < 0.4 * g and 0.47 * g < b < 0.75 * g))(*pixels[x, y])
        if 0 <= y - TOP + SCREEN_Y < H
    ]
    if len(door) < 40000:
        raise SystemExit(f"the header's door is too small to see: {len(door)} pixels")
    share = sum(x >= stair_x(line, y) for x, y in door) / len(door)
    if not 0.35 < share < 0.65:
        raise SystemExit(f"the stair does not halve the header's door: {share:.0%} is solid")


def check_characters(characters, up: int, line: list) -> None:
    """The slice of characters must show a lit view, not a black slab with a few dashes on it."""
    pixels = characters.load()
    total = count = 0
    for y in range(H - SCREEN_Y):
        for x in range(stair_x(line, y + SCREEN_Y) - SCREEN_X):
            total += max(pixels[x + LEFT, y + up])
            count += 1
    if total / count < 46:
        raise SystemExit(f"the header's characters are too dark: {total / count:.0f} on average")


def build() -> None:
    characters, up = view("ascii", "90x30", 22 / 15)  # fewer, larger characters
    picture, picture_up = view("mosaic", "120x40", PICTURE)
    line = stair()
    check_door(picture, line)
    check_characters(characters, up, line)

    path = "M" + " L".join(f"{x} {y}" for x, y in line)
    clip = ",".join(f"{x}px {y}px" for x, y in [(0, line[0][1]), *line, (0, line[-1][1])])
    width, height = W - SCREEN_X, H - SCREEN_Y
    window = (
        c.screen(picture, SCREEN_X, SCREEN_Y, width + 40, height + 40, LEFT, picture_up,
                 c.COBALT_DEEP)
        # The characters, cut along the stair.
        + f'<div class="abs" style="left:0;top:0;width:{W}px;height:{H}px;clip-path:polygon({clip})">'
        + c.block(SCREEN_X, SCREEN_Y, width + 40, height + 40, c.INK, 8,
                  f'<img class="abs" src="{c.uri(characters)}" style="left:{-LEFT}px;top:{-up}px">')
        + "</div>"
        f'<svg class="abs" style="left:0;top:0" width="{W}" height="{H}" fill="none">'
        f'<path d="{path}" stroke="{c.INK}" stroke-width="16"/>'
        f'<path d="{path}" stroke="#fff" stroke-width="9"/></svg>'
    )
    title = (
        f'<img class="abs" style="left:52px;top:52px" src="{c.uri(c.logo(8))}">'
        '<h1>3D worlds,<br><span>made of text.</span></h1>'
        "<p>A game engine that<br>runs in your terminal</p>"
    )
    css = (
        "h1{position:absolute;left:50px;top:328px;font-size:72px;font-weight:800;"
        "letter-spacing:-2px;line-height:1.06}"
        f"h1 span{{color:{c.YELLOW}}}"
        "p{position:absolute;left:52px;top:502px;font-size:42px;font-weight:600;line-height:1.24;"
        "color:#DDE0FF}"
    )
    body = c.card(c.COBALT, W, H, title + window, corners="")
    c.save(c.shoot(body, W, H, css), "header.png")


if __name__ == "__main__":
    build()
