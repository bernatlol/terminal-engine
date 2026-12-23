"""The Tern card: the heart of mandelbrot.tern and, large, what `tern run` prints for it, drawn
cell by cell.

The same file is also run with CPython and both outputs must be the same, byte for byte.
"""

import html
import io
import keyword
import os
import subprocess
import sys
import tokenize

from PIL import Image, ImageDraw

import common as c

W, H = 1600, 784
CELL_W, CELL_H = 11, 22
# A new Windows Terminal window is 120 x 30: the picture must fit under the command that was typed,
# with a row left for the next prompt.
MOST_ROWS, MOST_COLUMNS = 28, 120
INSIDE = (8, 6, 20)  # the color the script gives to the points of the set
SCRIPT = c.HERE / "mandelbrot.tern"


def output() -> Image.Image:
    printed = c.tern("run", SCRIPT)
    python = subprocess.run([sys.executable, "-B", "-c", SCRIPT.read_text(encoding="utf-8")],
                            capture_output=True, check=True,
                            env={**os.environ, "PYTHONIOENCODING": "utf-8"})
    if python.stdout.decode("utf-8").replace("\r", "") != printed.replace("\r", ""):
        raise SystemExit("Tern and CPython print different things")
    cells = c.parse_ansi(printed)
    if len(cells) > MOST_ROWS or max(map(len, cells)) > MOST_COLUMNS:
        raise SystemExit(f"the Mandelbrot picture does not fit in a new window: {len(cells[0])} "
                         f"columns by {len(cells)} rows")
    check_no_scratch(cells)
    image = Image.new("RGB", (len(cells[0]) * CELL_W, len(cells) * CELL_H))
    draw = ImageDraw.Draw(image)
    for row, line in enumerate(cells):
        for col, (char, ink, paper) in enumerate(line):
            assert char == "\u2580", "the script prints upper half blocks only"
            x, y = col * CELL_W, row * CELL_H
            draw.rectangle([x, y, x + CELL_W - 1, y + CELL_H // 2 - 1], fill=ink)
            draw.rectangle([x, y + CELL_H // 2, x + CELL_W - 1, y + CELL_H - 1], fill=paper)
    return image


def check_no_scratch(cells: list) -> None:
    """No long line one pixel thick in the color of the set: it reads as a fault of the engine."""
    rows = [[cell[half] for cell in line] for line in cells for half in (1, 2)]
    for above, row, below in zip(rows, rows[1:], rows[2:]):
        length = 0
        for up, color, down in zip(above, row, below):
            alone = color == INSIDE and up != INSIDE and down != INSIDE
            length = length + 1 if alone else 0
            if length > 4:
                raise SystemExit("the Mandelbrot picture has a thin black line across it")


def excerpt() -> str:
    """The function that does the work, as it stands in the script."""
    lines = SCRIPT.read_text(encoding="utf-8").split("\n")
    first = next(i for i, line in enumerate(lines) if line.startswith("def "))
    return "\n".join(lines[first:lines.index("", first)])


def highlighted(source: str) -> str:
    """A piece of code as HTML, colored by its tokens."""
    lines = source.split("\n")
    colors = {}  # (line, column) -> color of that character

    def paint(start, end, color):
        for row in range(start[0], end[0] + 1):
            first = start[1] if row == start[0] else 0
            last = end[1] if row == end[0] else len(lines[row - 1])
            for column in range(first, last):
                colors[row, column] = color

    fstring = 0
    for token in tokenize.generate_tokens(io.StringIO(source).readline):
        kind = tokenize.tok_name[token.type]
        if kind == "FSTRING_START":
            fstring += 1
        if kind == "COMMENT":
            paint(token.start, token.end, "#7D83A8")
        elif kind == "STRING" or kind.startswith("FSTRING"):
            paint(token.start, token.end, "#7EE0A8")
        elif kind == "NUMBER":
            paint(token.start, token.end, "#FF9E6B")
        elif kind == "NAME" and keyword.iskeyword(token.string):
            paint(token.start, token.end, "#FFD12E")
        elif fstring and kind in ("NAME", "OP"):
            paint(token.start, token.end, "#FFFFFF")
        if kind == "FSTRING_END":
            fstring -= 1

    out = []
    for row, line in enumerate(lines, 1):
        pieces, column = "", 0
        while column < len(line):
            color = colors.get((row, column), "#E6E8F5")
            end = column
            while end < len(line) and colors.get((row, end), "#E6E8F5") == color:
                end += 1
            pieces += f'<span style="color:{color}">{html.escape(line[column:end])}</span>'
            column = end
        out.append(pieces)
    return "\n".join(out)


def build() -> None:
    picture = output()
    note = "font:700 30px 'JetBrains Mono',monospace;white-space:nowrap"
    code = (
        "<pre style=\"position:absolute;left:28px;top:42px;font:500 32px/54px 'JetBrains Mono',"
        f'monospace;color:#E6E8F5">{highlighted(excerpt())}</pre>'
    )
    inside = (
        c.prompt("tern run mandelbrot.tern", 56, 28, color=c.INK)
        + c.block(56, 112, 728, 552, c.INK, 8, code)
        + f'<div class="abs" style="left:56px;top:700px;{note};color:{c.INK}">'
        "Python prints the very same.</div>"
        + c.screen(picture, 840, 104, picture.width, picture.height, shadow="rgba(0,0,0,.2)")
    )
    c.save(c.shoot(c.card(c.YELLOW, W, H, inside, corners=""), W, H), "tern.png")


if __name__ == "__main__":
    build()
