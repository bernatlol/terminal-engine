"""Read the lettering of the logo back from its original picture.

The logo is "terminal engine" in white pixel lettering on black. `assets/source/terminal-engine-pixel.png`
is the design as exported, without its metadata: a large picture of a small grid. This module reads the
grid back, so that the README pictures can draw the letters at any size with sharp edges.
"""

from PIL import Image

# The grid of the original, in its own pixels (6912 x 3456). Each line of text has its own top,
# because the two lines are not a whole number of grid cells apart.
LEFT, CELL, COLUMNS = 934, 5045 / 63, 63
LINES = ((286, 14), (1424, 17))  # (top, rows) of "terminal" and of "engine"


def read_line(source: Image.Image, top: float, rows: int) -> Image.Image:
    line = Image.new("L", (COLUMNS, rows), 0)
    for row in range(rows):
        for column in range(COLUMNS):
            # The middle of the cell only, so that the edges between cells do not count.
            box = (
                int(LEFT + (column + 0.2) * CELL),
                int(top + (row + 0.2) * CELL),
                int(LEFT + (column + 0.8) * CELL),
                int(top + (row + 0.8) * CELL),
            )
            low, high = source.crop(box).getextrema()
            if low <= 127 < high:
                raise ValueError(f"the grid does not match the original at {column}, {row}")
            line.putpixel((column, row), 255 if low > 127 else 0)
    return line
