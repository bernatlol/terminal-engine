"""The "turn a model" card: `tern view` on the sample house and crate, as it first shows them.

The viewer has no option for another angle without a terminal, so these are its first views.
"""

from PIL import ImageChops

import common as c

W, H = 1600, 712
SCREEN_W, SCREEN_H = 728, 560
# In cells. The viewer leaves a wide border around a model, so more is drawn than the screen shows.
SIZE = "116x44"
MARGIN = 16


def bounds(image) -> tuple:
    """Where the model is, over a background that is a gradient from top to bottom."""
    background = image.crop((0, 0, 1, image.height)).resize(image.size, c.Image.NEAREST)
    difference = ImageChops.difference(image, background).convert("L")
    return difference.point(lambda v: 255 if v > 24 else 0).getbbox()


def model(name: str) -> c.Image.Image:
    """The part of the view around the model, as large as the screen."""
    image = c.view(c.ROOT / "examples" / "assets" / f"{name}.obj", name, SIZE, "mosaic")
    left, top, right, bottom = bounds(image)
    x = min(max((left + right - SCREEN_W) // 2, 0), image.width - SCREEN_W)
    y = min(max((top + bottom - SCREEN_H) // 2, 0), image.height - SCREEN_H)
    image = image.crop((x, y, x + SCREEN_W, y + SCREEN_H))
    check_whole(image, name)
    return image


def check_whole(image, name: str) -> None:
    """The whole model must be in sight, clear of the edges of its screen."""
    box = bounds(image)
    left, top, right, bottom = box
    if min(left, top, image.width - right, image.height - bottom) < MARGIN:
        raise SystemExit(f"{name} is cut off or touches an edge of its screen: {box}")


def build() -> None:
    inside = c.prompt("View model.bat", 56, 26)
    for i, name in enumerate(("house", "crate")):
        image = model(name)
        x = 56 + i * (SCREEN_W + 32)
        inside += c.screen(image, x, 104, SCREEN_W, SCREEN_H)
    c.save(c.shoot(c.card(c.COBALT, W, H, inside, corners="tr"), W, H), "models.png")


if __name__ == "__main__":
    build()
