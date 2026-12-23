"""The animation of the walk: the walk example's fixed round, frame by frame as it draws itself in
mosaic mode. The round ends where it starts, so it plays in a circle."""

from PIL import Image

import common as c

W, H = 1280, 786
SCREEN_X, SCREEN_Y, SCREEN_W, SCREEN_H = 40, 102, 1200, 660
# Rows of pixels of the walk's frames that are left out at the top: plain sky.
SKY = 80
# The walk draws 12 frames a second.
FRAME_MS = 83


def build() -> None:
    frames = [c.pixels(image.crop((0, SKY, image.width, image.height)), SCREEN_W / image.width)
              for image in c.walk_tour("mosaic")]
    if frames[0].size != (SCREEN_W, SCREEN_H):
        raise SystemExit(f"the walk's frames are {frames[0].size}")
    inside = c.prompt("Walk in 3D.bat", 40, 26) + c.screen(
        Image.new("RGB", (8, 8), c.INK), SCREEN_X, SCREEN_Y, SCREEN_W, SCREEN_H)
    # Green, the color farthest from the brick that fills the walk.
    base = c.shoot(c.card(c.GREEN, W, H, inside, corners="tr"), W, H)
    mask = c.step_mask(SCREEN_W, SCREEN_H, 8)
    pictures = []
    for frame in frames:
        picture = base.copy()
        picture.paste(frame, (SCREEN_X, SCREEN_Y), mask)
        pictures.append(picture)
    c.animation(pictures, [FRAME_MS] * len(pictures), "walk.webp", quality=72)


if __name__ == "__main__":
    build()
