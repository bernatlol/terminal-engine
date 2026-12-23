"""The "open any picture" card: the original artwork in three of the seven drawing modes that look
nothing alike, each shown large."""

import common as c

W, H = 1600, 790
TILE_W, TILE_H = 464, 608
# Few cells shown large, so that the letters and the dots can be seen: 29 x 19 cells at twice the
# size of the snapshot.
SIZE = "29x19"
MODES = [("1", "ascii", "symbols"), ("5", "braille", "dots"), ("7", "mosaic", "blocks")]


def build() -> None:
    artwork = c.artwork()
    inside = c.prompt("View picture.bat", 56, 26)
    for i, (key, mode, what) in enumerate(MODES):
        image = c.pixels(c.view(artwork, f"mode-{mode}", SIZE, mode), 2)
        x = 56 + i * (TILE_W + 48)
        inside += c.screen(image, x, 104, TILE_W, TILE_H)
        inside += c.key(key, x, 728, 60, 48, style="font-size:30px;color:#10111C")
        inside += c.word(f"{mode}: {what}", x + 80, 732, "font-size:36px")
    c.save(c.shoot(c.card(c.BRICK, W, H, inside, corners="tr"), W, H, c.KEY_CSS), "picture.png")


if __name__ == "__main__":
    build()
