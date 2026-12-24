"""Draws the pictures of the image viewer example, in examples/tern/viewer/images/.

They are computed here from a few formulas, so they can be made again: python scripts/make-example-pictures.py
"""

import math
import random
import struct
import zlib
from pathlib import Path

WIDTH, HEIGHT = 400, 250
OUT = Path(__file__).resolve().parent.parent / "examples" / "tern" / "viewer" / "images"


def write_png(path, width, height, pixel):
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            raw.extend(max(0, min(255, round(c))) for c in pixel(x, y))

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def mix(a, b, t):
    t = max(0.0, min(1.0, t))
    return tuple(p + (q - p) * t for p, q in zip(a, b))


def ramp(stops, t):
    for (at, color), (to, other) in zip(stops, stops[1:]):
        if t <= to:
            return mix(color, other, (t - at) / (to - at))
    return stops[-1][1]


def ridge(x, base, height, seed):
    """The outline of a row of hills."""
    rng = random.Random(seed)
    y = base
    for waves in (1.3, 3.1, 7.7):
        y += math.sin(x / WIDTH * waves * math.tau + rng.random() * math.tau) * height / waves
    return y


def sunset(x, y):
    horizon = HEIGHT * 0.66
    sky = ramp([(0, (35, 25, 80)), (0.45, (150, 55, 120)), (0.8, (240, 110, 80)),
                (1, (255, 200, 110))], y / horizon)
    sun = math.hypot(x - WIDTH * 0.62, y - HEIGHT * 0.5)
    if sun < 42 and y < horizon:
        sky = mix((255, 244, 200), (255, 190, 90), (y - HEIGHT * 0.36) / 90)
    elif sun < 110:
        sky = mix(sky, (255, 170, 100), (110 - sun) / 150)
    if y >= horizon:
        depth = (y - horizon) / (HEIGHT - horizon)
        sea = mix((200, 90, 100), (25, 20, 70), depth ** 0.6)
        shimmer = math.sin(y * 1.9 + math.sin(x * 0.07 + y * 0.3) * 2)
        near_sun = max(0.0, 1 - abs(x - WIDTH * 0.62) / (30 + 90 * depth))
        sea = mix(sea, (255, 205, 120), near_sun * max(0.0, shimmer) * (1 - depth * 0.5))
        sky = sea
    for base, height, seed, color in ((HEIGHT * 0.62, 26, 3, (92, 40, 90)),
                                      (HEIGHT * 0.66, 34, 11, (48, 22, 62))):
        left_hills = ridge(x, base, height, seed) + max(0, x - WIDTH * 0.36) * 0.9
        if left_hills < y <= horizon + 4:
            sky = color
    return sky


def night(x, y):
    sky = mix((6, 8, 28), (32, 46, 92), y / HEIGHT)
    band = math.sin(x * 0.011 + 1.2) * 40 + HEIGHT * 0.3 + (x - WIDTH / 2) * -0.18
    sky = mix(sky, (70, 60, 120), max(0.0, 1 - abs(y - band) / 55) * 0.55)
    # A star here and there, the same every time.
    star = (x * 7919 + y * 104729 + x * y * 31) % 2203
    if star < 4:
        sky = mix((150, 170, 220), (255, 255, 255), star / 3)
    moon = math.hypot(x - WIDTH * 0.2, y - HEIGHT * 0.22)
    if moon < 26:
        crater = math.sin(x * 0.45) * math.sin(y * 0.38)
        sky = mix((246, 242, 214), (198, 196, 180), crater)
    elif moon < 70:
        sky = mix(sky, (180, 190, 220), ((70 - moon) / 44) ** 2 * 0.4)
    for base, height, seed, color, snow in ((HEIGHT * 0.66, 52, 5, (38, 50, 96), True),
                                            (HEIGHT * 0.78, 36, 8, (18, 26, 56), False),
                                            (HEIGHT * 0.9, 22, 2, (6, 10, 24), False)):
        top = ridge(x, base, height, seed)
        if y > top:
            sky = color
            if snow and y - top < 14 - 6 * math.sin(x * 0.21):
                sky = (170, 190, 230)
    return sky


def spiral(x, y):
    dx, dy = x - WIDTH / 2, y - HEIGHT / 2
    far = math.hypot(dx, dy)
    turn = math.atan2(dy, dx)
    wave = math.sin(turn * 6 + far * 0.09) + math.sin(far * 0.05 - turn * 2)
    hue = (turn / math.tau + far / 260) % 1
    bright = 0.55 + 0.45 * math.sin(wave * 2.2)
    color = ramp([(0, (255, 80, 90)), (0.2, (255, 180, 60)), (0.4, (120, 220, 110)),
                  (0.6, (60, 190, 240)), (0.8, (150, 100, 240)), (1, (255, 80, 90))], hue)
    return mix((12, 10, 30), color, bright * min(1.0, far / 30 + 0.3))


def fractal(x, y):
    real = (x - WIDTH * 0.5) / (WIDTH * 0.36)
    imag = (y - HEIGHT * 0.5) / (WIDTH * 0.36)
    a, b = real, imag
    for step in range(90):
        a, b = a * a - b * b - 0.79, 2 * a * b + 0.156
        if a * a + b * b > 16:
            smooth = step + 1 - math.log2(math.log2(a * a + b * b) / 2)
            return ramp([(0, (8, 10, 34)), (0.15, (30, 60, 140)), (0.35, (60, 180, 210)),
                         (0.6, (250, 230, 150)), (0.8, (240, 120, 60)), (1, (90, 20, 60))],
                        math.sqrt(max(0.0, smooth) / 90))
    return (6, 6, 16)


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    for name, picture in (("1-sunset", sunset), ("2-night", night), ("3-spiral", spiral),
                          ("4-fractal", fractal)):
        path = OUT / f"{name}.png"
        write_png(path, WIDTH, HEIGHT, picture)
        print(path, path.stat().st_size)
