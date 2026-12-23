"""What the README picture scripts share: paths, running the engine, photographing HTML with Chrome.

Everything shown as the engine's output is made by the release build of this repository. Build it
first, from the `engine` folder:

    cargo build --release --workspace
    cargo build --release --workspace --examples

The scripts need Python with Pillow, Google Chrome, Chromium or Edge (set CHROME to its path if it
is not found) and the Inter and JetBrains Mono fonts.
"""

import atexit
import base64
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw

sys.dont_write_bytecode = True

import lettering  # noqa: E402  (after the line above, so that it leaves no cache)

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT = ROOT / "docs" / "readme"
RELEASE = ROOT / "engine" / "target" / "release"
EXE = ".exe" if os.name == "nt" else ""
# Where the engine runs and where the intermediate files go (the engine writes `logs/` there).
WORK = Path(tempfile.mkdtemp(prefix="te-readme-"))
atexit.register(shutil.rmtree, WORK, ignore_errors=True)

# Palette of the README.
COBALT = "#2E3CE8"
COBALT_DEEP = "#1F2AB4"
YELLOW = "#FFD12E"
INK = "#10111C"
BRICK = "#E8503A"
GREEN = "#12936A"
VIOLET = "#7B46E0"

# A snapshot of the engine draws every terminal cell 8 pixels wide and 16 tall.
CELL_W, CELL_H = 8, 16


def run(program: Path, *args: object) -> str:
    """Runs a program of the release build and returns what it printed."""
    if not program.exists():
        raise SystemExit(f"{program} is missing: see the top of scripts/readme/common.py")
    done = subprocess.run(
        [str(program), *map(str, args)],
        cwd=WORK,
        check=True,
        capture_output=True,
        timeout=120,
    )
    return done.stdout.decode("utf-8")


def tern(*args: object) -> str:
    return run(RELEASE / f"tern{EXE}", *args)


def example(name: str, *args: object) -> str:
    return run(RELEASE / "examples" / f"{name}{EXE}", *args)


def view(source: Path, name: str, size: str, mode: str, *extra: object) -> Image.Image:
    """`tern view` of a picture or model, as the snapshot it saves. Writes `name`.ans too."""
    shot = WORK / f"{name}.png"
    tern("view", source, "--mode", mode, "--size", size, "--snapshot", shot,
         "--ansi", WORK / f"{name}.ans", *(extra or ("--colors", "truecolor")))
    return Image.open(shot).convert("RGB")


def artwork() -> Path:
    """The original picture made for this README, as a PNG that `tern view` and anyone can open."""
    svg = (HERE / "balloons.svg").read_bytes()
    body = f'<img class="abs" src="data:image/svg+xml;base64,{base64.b64encode(svg).decode()}">'
    path = WORK / "balloons.png"
    shoot(body, 928, 1216).convert("RGB").save(path)
    return path


def parse_ansi(text: str) -> list:
    """The cells of colored text: rows of (character, foreground, background)."""
    rows, fg, bg = [], None, None
    for line in text.replace("\r", "").split("\n"):
        row, i = [], 0
        while i < len(line):
            if line[i] == "\x1b":
                match = re.match(r"\x1b\[([0-9;?]*)([A-Za-z])", line[i:])
                codes = [int(c or 0) for c in match.group(1).split(";")]
                k = 0
                while match.group(2) == "m" and k < len(codes):
                    if codes[k] == 0:
                        fg = bg = None
                        k += 1
                    elif codes[k] in (38, 48) and codes[k + 1] == 2:
                        color = tuple(codes[k + 2 : k + 5])
                        fg, bg = (color, bg) if codes[k] == 38 else (fg, color)
                        k += 5
                    else:
                        k += 1
                i += match.end()
            else:
                row.append((line[i], fg, bg))
                i += 1
        if row:
            rows.append(row)
    return rows


def pixels(image: Image.Image, factor: float) -> Image.Image:
    """Scales a snapshot keeping the edges of its pixels sharp, also by a factor that is not whole."""
    big = image.resize((image.width * 4, image.height * 4), Image.NEAREST)
    size = (round(image.width * factor), round(image.height * factor))
    return big.resize(size, Image.LANCZOS)


def uri(image: Image.Image) -> str:
    buffer = io.BytesIO()
    image.save(buffer, "PNG")
    return "data:image/png;base64," + base64.b64encode(buffer.getvalue()).decode()


def logo(unit: int) -> Image.Image:
    """The lettering of the logo in white on nothing, `unit` pixels per block of its own grid.

    The letters are read back from the original by lettering.py, never redrawn.
    """
    source = Image.open(ROOT / "assets/source/terminal-engine-pixel.png").convert("L")
    second = round((lettering.LINES[1][0] - lettering.LINES[0][0]) / lettering.CELL * unit)
    alpha = Image.new("L", (lettering.COLUMNS * unit, second + lettering.LINES[1][1] * unit), 0)
    for (top, rows), y in zip(lettering.LINES, (0, second)):
        line = lettering.read_line(source, top, rows)
        line = line.resize((lettering.COLUMNS * unit, rows * unit), Image.NEAREST)
        alpha.paste(line, (0, y), line)
    alpha = alpha.crop(alpha.getbbox())
    white = Image.new("RGBA", alpha.size, (255, 255, 255, 0))
    white.putalpha(alpha)
    return white


def chrome() -> str:
    candidates = [os.environ.get("CHROME")]
    candidates += [
        shutil.which(name)
        for name in ("google-chrome", "chromium", "chromium-browser", "chrome", "msedge")
    ]
    for root in (os.environ.get("ProgramFiles"), os.environ.get("ProgramFiles(x86)")):
        if root:
            candidates.append(str(Path(root) / "Google/Chrome/Application/chrome.exe"))
            candidates.append(str(Path(root) / "Microsoft/Edge/Application/msedge.exe"))
    for path in candidates:
        if path and Path(path).exists():
            return path
    raise SystemExit("Chrome, Chromium or Edge was not found: set CHROME to its path")


def shoot(body: str, width: int, height: int, css: str = "") -> Image.Image:
    """Photographs a piece of HTML, `width` by `height` pixels, on a transparent background."""
    page = WORK / "page.html"
    shot = WORK / "page.png"
    page.write_text(
        '<!doctype html><meta charset="utf-8"><style>'
        "*{margin:0;padding:0;box-sizing:border-box}"
        f"html,body{{width:{width}px;height:{height}px;overflow:hidden;background:transparent}}"
        "body{font-family:'Inter Display',Inter,sans-serif;color:#fff;position:relative}"
        ".abs{position:absolute;display:block}"
        f"{css}</style>{body}",
        encoding="utf-8",
    )
    shot.unlink(missing_ok=True)
    args = [
        chrome(),
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        "--force-device-scale-factor=1",
        f"--window-size={width},{height}",
        "--default-background-color=00000000",
        f"--screenshot={shot}",
        page.as_uri(),
    ]
    if hasattr(os, "geteuid") and os.geteuid() == 0:
        args.insert(1, "--no-sandbox")  # Chrome refuses to start as root with its sandbox.
    subprocess.run(args, check=True, capture_output=True, timeout=120)
    return Image.open(shot).convert("RGBA")


def steps(width: int, height: int, unit: int) -> str:
    """A CSS polygon for a box whose corners are stairs, two steps of `unit` pixels each: the
    shape of everything on the page, since a terminal can only cut corners cell by cell."""
    u, w, h = unit, width, height
    points = [(2 * u, 0), (w - 2 * u, 0), (w - 2 * u, u), (w - u, u), (w - u, 2 * u), (w, 2 * u),
              (w, h - 2 * u), (w - u, h - 2 * u), (w - u, h - u), (w - 2 * u, h - u),
              (w - 2 * u, h), (2 * u, h), (2 * u, h - u), (u, h - u), (u, h - 2 * u),
              (0, h - 2 * u), (0, 2 * u), (u, 2 * u), (u, u), (2 * u, u)]
    return "polygon(" + ",".join(f"{x}px {y}px" for x, y in points) + ")"


def step_mask(width: int, height: int, unit: int) -> Image.Image:
    """The shape of `steps` as a mask, to paste a picture with stepped corners."""
    mask = Image.new("L", (width, height), 0)
    draw = ImageDraw.Draw(mask)
    for dx, dy in ((2 * unit, 0), (unit, unit), (0, 2 * unit)):
        draw.rectangle([dx, dy, width - dx - 1, height - dy - 1], fill=255)
    return mask


def block(x: int, y: int, width: int, height: int, color: str, unit: int, inside: str = "") -> str:
    """A box with stepped corners at (x, y)."""
    return (
        f'<div class="abs" style="left:{x}px;top:{y}px;width:{width}px;height:{height}px;'
        f'overflow:hidden;background:{color};clip-path:{steps(width, height, unit)}">{inside}</div>'
    )


def shade(width: int, height: int, corners: str = "tr bl") -> str:
    """Stairs of shade characters in the corners of a card: dense at the corner, thinner further
    in, like a terminal's own three shades of block."""
    cell_w, cell_h, dot = 32, 64, 8
    # Which dots of each little square of four are lit, from the densest shade to the lightest.
    shades = (((0, 0), (1, 0), (0, 1)), ((0, 0), (1, 1)), ((0, 0),))
    dots = []
    for corner in corners.split():
        for row, count in enumerate((9, 6, 3)):
            for column in range(count):
                left = column * cell_w
                top = row * cell_h
                x = width - left - cell_w if "r" in corner else left
                y = height - top - cell_h if "b" in corner else top
                for dx, dy in shades[max(0, column - count + 3)]:
                    for px in range(x, x + cell_w, 2 * dot):
                        for py in range(y, y + cell_h, 2 * dot):
                            dots.append(f"M{px + dx * dot} {py + dy * dot}h{dot}v{dot}h-{dot}z")
    return (f'<svg class="abs" style="left:0;top:0" width="{width}" height="{height}">'
            f'<path d="{"".join(dots)}" fill="#fff" opacity=".2"/></svg>')


def card(color: str, width: int, height: int, inside: str, corners: str = "tr bl") -> str:
    """A picture of the README: one flat color, shaded stairs and stepped transparent corners."""
    return block(0, 0, width, height, color, 16, shade(width, height, corners) + inside)


def screen(image: Image.Image, x: int, y: int, width: int, height: int,
           left: int = 0, top: int = 0, shadow: str = "rgba(0,0,0,.3)") -> str:
    """A dark screen at (x, y) that shows the engine's output, moved by (-left, -top) inside it."""
    picture = f'<img class="abs" src="{uri(image)}" style="left:{-left}px;top:{-top}px">'
    return (
        block(x - 26, y + 26, width + 20, height + 20, shadow, 12)
        + block(x - 8, y - 8, width + 16, height + 16, INK, 12)
        + block(x, y, width, height, INK, 8, picture)
    )


def prompt(text: str, x: int, y: int, color: str = "#fff", size: int = 40) -> str:
    """A line typed in a terminal, with its block cursor: the title of a card."""
    return (
        f'<div class="abs" style="left:{x}px;top:{y}px;color:{color};white-space:nowrap;'
        f"font:800 {size}px/1.2 'JetBrains Mono',monospace\">&gt; {text}"
        f'<span style="display:inline-block;width:{size * 6 // 10}px;height:{size}px;'
        f'margin-left:14px;vertical-align:-{size // 6}px;background:{color}"></span></div>'
    )


KEY_CSS = (
    ".key{position:absolute;display:flex;align-items:center;justify-content:center;"
    "border-radius:14px;background:#fff;color:#10111C;box-shadow:0 9px 0 rgba(0,0,0,.34);"
    "font:800 34px 'JetBrains Mono',monospace;white-space:nowrap}"
    ".word{position:absolute;font:700 34px 'Inter Display',Inter,sans-serif;white-space:nowrap}"
)


def key(label: str, x: int, y: int, width: int = 72, height: int = 68, style: str = "") -> str:
    """A key cap. Needs KEY_CSS."""
    return (
        f'<div class="key" style="left:{x}px;top:{y}px;width:{width}px;height:{height}px;{style}">'
        f"{label}</div>"
    )


def word(text: str, x: int, y: int, style: str = "") -> str:
    """A word beside the keys. Needs KEY_CSS."""
    return f'<div class="word" style="left:{x}px;top:{y}px;{style}">{text}</div>'


def walk_tour(mode: str, size: str = "120x40") -> list:
    """The frames of the walk example's fixed round, without its two rows of text."""
    folder = WORK / f"tour-{mode}-{size}"
    if not folder.exists():
        example("walk", "--tour", folder, "--mode", mode, "--size", size)
    return [game_view(path) for path in sorted(folder.glob("*.png"))]


def maze_still(mode: str, size: str, seed: int, pose: str) -> Image.Image:
    """The maze example standing at `pose` (X,Z,YAW), without its two rows of text."""
    path = WORK / f"still-{mode}-{size}.png"
    example("maze", "--seed", seed, "--at", pose, "--frames", "1", "--mode", mode,
            "--size", size, "--snapshot", path)
    return game_view(path)


def game_view(path: Path) -> Image.Image:
    image = Image.open(path).convert("RGB")
    return image.crop((0, CELL_H, image.width, image.height - CELL_H))


def save(image: Image.Image, name: str) -> None:
    """Saves a picture of the README, no larger than 3 MB."""
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / name
    image.save(path, "PNG", optimize=True)
    check_size(path)


def animation(frames: list, times: list, name: str, **options: object) -> None:
    """Saves a looping animated WebP of the README, no larger than 3 MB."""
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / name
    frames[0].save(path, save_all=True, append_images=frames[1:], duration=times, loop=0,
                   method=4, **options)
    check_size(path)
    print(f"{len(frames)} frames, {sum(times) / 1000:.1f} s")


def check_size(path: Path) -> None:
    size = path.stat().st_size
    if size > 3_000_000:
        raise SystemExit(f"{path} is {size} bytes, over 3 MB")
    print(f"{path.relative_to(ROOT)}: {size // 1024} KB")
