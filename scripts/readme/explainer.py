"""The animation that explains a cell: a block cursor walks over a view of the maze, and beside it
stands what the cell under it is made of: one character, its ink and its paper.

The view is one place of the maze example, shown by `tern view`, whose colored text output says
which character and colors every cell has.
"""

import common as c

W, H = 1600, 920
# The part of the view that is shown, in cells, and where. Each cell is 16 x 32 pixels here.
FIRST_COL, FIRST_ROW, COLS, ROWS = 30, 10, 60, 24
SCREEN_X, SCREEN_Y = 56, 112
# The cells the cursor stops at, in cells of the whole view.
STOPS = [(61, 23), (74, 20), (77, 12), (37, 28)]
GLIDE, GLIDE_MS, HOLD_MS = 7, 90, 1700
BIG_X, BIG_Y, BIG_W, BIG_H = 1180, 112, 208, 416
TILE_W, TILE_H, TILE_Y = 132, 260, 590
TILE_X = [1064, 1242, 1420]


# Where it stands: facing a glowing orb in a dead end, to one side of the middle of the corridor, so
# that no joint of the floor tiles runs straight down the picture.
SEED, POSE = 1, "3.1,5.25,-1.65"


def view():
    """The snapshot and the cells of that view of the maze."""
    shot = c.WORK / "maze.png"
    c.example("maze", "--mode", "mosaic", "--seed", SEED, "--at", POSE, "--frames", 1,
              "--snapshot", shot)
    image = c.view(shot, "explainer", "120x40", "mosaic")
    cells = c.parse_ansi((c.WORK / "explainer.ans").read_text(encoding="utf-8"))
    return image, cells


def cell_picture(image, col: int, row: int):
    return image.crop((col * 8, row * 16, col * 8 + 8, row * 16 + 16))


def shape(real, ink):
    """The character alone: its own pixels, dark, on nothing."""
    out = c.Image.new("RGBA", real.size, (0, 0, 0, 0))
    for y in range(real.height):
        for x in range(real.width):
            if real.getpixel((x, y)) == ink:
                out.putpixel((x, y), (16, 17, 28, 255))
    return out


def big(image, x: int, y: int, width: int, height: int) -> str:
    picture = image.resize((width, height), c.Image.NEAREST)
    return f'<img class="abs" src="{c.uri(picture)}" style="left:{x}px;top:{y}px">'


def label(text: str, x: int, y: int, width: int, style: str) -> str:
    return (f'<div class="abs" style="left:{x}px;top:{y}px;width:{width}px;text-align:center;'
            f'white-space:nowrap;{style}">{text}</div>')


def frame(background: str, image, cells: list, col: int, row: int):
    char, ink, paper = cells[row][col]
    if ink is None or char == " ":
        ink = paper
    real = cell_picture(image, col, row)
    x = SCREEN_X + (col - FIRST_COL) * 16
    y = SCREEN_Y + (row - FIRST_ROW) * 32
    name = "font:800 36px 'Inter Display',Inter,sans-serif"
    hexa = lambda rgb: "#%02X%02X%02X" % rgb

    inside = background
    # The lens: from the cell under the cursor to the same cell, thirteen times its size.
    lens = f"M{x + 16} {y}L{BIG_X} {BIG_Y}M{x + 16} {y + 32}L{BIG_X} {BIG_Y + BIG_H}"
    inside += (
        f'<svg class="abs" style="left:0;top:0" width="{W}" height="{H}" fill="none">'
        f'<path d="{lens}" stroke="{c.INK}" stroke-width="10"/>'
        f'<path d="{lens}" stroke="{c.YELLOW}" stroke-width="4"/>'
        f'<rect x="{x - 5}" y="{y - 5}" width="26" height="42" stroke="{c.INK}" stroke-width="12"/>'
        f'<rect x="{x - 5}" y="{y - 5}" width="26" height="42" stroke="{c.YELLOW}" stroke-width="7"/>'
        "</svg>"
    )
    inside += c.block(BIG_X - 12, BIG_Y - 12, BIG_W + 24, BIG_H + 24, c.YELLOW, 8)
    inside += big(real, BIG_X, BIG_Y, BIG_W, BIG_H)
    inside += label("one<br>cell", BIG_X + BIG_W + 30, BIG_Y + 150, 150,
                    name + f";color:{c.YELLOW};line-height:1.15")
    # What it is made of.
    for left, color in zip(TILE_X, ("#FFFFFF", hexa(ink), hexa(paper))):
        inside += c.block(left - 6, TILE_Y - 6, TILE_W + 12, TILE_H + 12, c.INK, 8)
        inside += c.block(left, TILE_Y, TILE_W, TILE_H, color, 6)
    # The character as it would be typed: dark, on a key.
    inside += c.block(TILE_X[0] + 26, TILE_Y + 50, 80, 160, "#E2E1F0", 4)
    if ink != paper:
        inside += big(shape(real, ink), TILE_X[0] + 26, TILE_Y + 50, 80, 160)
    for sign, left in zip("++", TILE_X[1:]):
        inside += label(sign, left - 46, TILE_Y + 88, 46,
                        f"font:800 64px 'Inter Display',Inter,sans-serif;color:{c.YELLOW}")
    for left, word in zip(TILE_X, ("character", "ink", "paper")):
        inside += label(word, left - 20, TILE_Y + TILE_H + 20, TILE_W + 40, name)
    return c.shoot(c.card(c.VIOLET, W, H, inside, corners=""), W, H)


def build() -> None:
    image, cells = view()
    for col, row in STOPS:
        char, ink, paper = cells[row][col]
        if char == " " or ink == paper:
            raise SystemExit(f"the cell at {col}, {row} has nothing to show: the view changed")

    part = image.crop((FIRST_COL * 8, FIRST_ROW * 16,
                       (FIRST_COL + COLS) * 8, (FIRST_ROW + ROWS) * 16))
    part = part.resize((COLS * 16, ROWS * 32), c.Image.NEAREST)
    width, height = part.size
    ruled = "".join(f"M{x} 0V{height}" for x in range(16, width, 16))
    ruled += "".join(f"M0 {y}H{width}" for y in range(32, height, 32))
    background = (
        c.prompt("1 character + 2 colors", 56, 30)
        + c.screen(part, SCREEN_X, SCREEN_Y, width, height)
        + f'<svg class="abs" style="left:{SCREEN_X}px;top:{SCREEN_Y}px" width="{width}" '
        f'height="{height}"><path d="{ruled}" stroke="#000" stroke-width="1" opacity=".2"/></svg>'
    )

    frames, times = [], []
    for stop, (col, row) in enumerate(STOPS):
        frames.append(frame(background, image, cells, col, row))
        times.append(HOLD_MS)
        next_col, next_row = STOPS[(stop + 1) % len(STOPS)]
        for n in range(1, GLIDE):
            frames.append(frame(background, image, cells,
                                round(col + (next_col - col) * n / GLIDE),
                                round(row + (next_row - row) * n / GLIDE)))
            times.append(GLIDE_MS)
    c.animation(frames, times, "one-cell.webp", lossless=True, quality=90)


if __name__ == "__main__":
    build()
