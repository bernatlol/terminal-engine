# A picture viewer: the sample pictures, or the files and folders named after the script.
# Run it with: tern run examples/tern/viewer
# Your own:    tern run --allow files=C:\photos examples/tern/viewer C:\photos
import os.path
import sys

import te
from te import color

KINDS = (".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp")
MODES = ["ascii", "half", "quadrant", "sextant", "braille", "octant", "mosaic", "pixel"]
DITHERS = ["none", "bayer4", "bayer8", "fs"]
COLORS = ["truecolor", "256", "16", "mono"]

BACK = color("#101014")
BAR = color("#24242e")
DIM = color("#b4b4c8")


def pictures_in(folder):
    names = sorted(te.fs.list(folder))
    return [os.path.join(folder, name) for name in names if name.lower().endswith(KINDS)]


def gather(wanted):
    """The pictures to show, those named and those in the folders named, and what to say about
    the names that gave none."""
    if not wanted:
        return pictures_in("images"), []
    found, complaints = [], []
    for name in wanted:
        # What is typed is read from where the program was started.
        path = os.path.abspath(name)
        short = os.path.basename(path) or path
        if len(short) > 40:
            short = short[:37] + "..."
        if path.lower().endswith(KINDS) and not os.path.isdir(path):
            found.append(path)
            continue
        # Listing is what asks for the right to read, when it was not given.
        try:
            inside = pictures_in(path)
        except PermissionError:
            complaints.append(f"not allowed to read {short}")
        except FileNotFoundError:
            complaints.append(f"{short} was not found")
        except OSError:
            what = "is not a picture" if os.path.isfile(path) else "cannot be read"
            complaints.append(f"{short} {what}")
        else:
            if not inside:
                complaints.append(f"there are no pictures in {short}")
            found.extend(inside)
    # One picture alone would leave nothing to turn to.
    if len(found) == 1:
        found += pictures_in("images")
    return found, complaints


files, complaints = gather(sys.argv[1:])
note = ""           # about names that gave no picture, until the first change of picture
if complaints:
    note = complaints[0]
    if len(complaints) > 1:
        note += f" (and {len(complaints) - 1} more)"
index = 0
picture = None
problem = ""
zoom = 1.0
look_x, look_y = 0.5, 0.5       # the point of the picture in the middle of the screen


def show(number):
    global index, picture, problem, zoom, look_x, look_y
    zoom, look_x, look_y = 1.0, 0.5, 0.5
    picture, problem = None, ""
    if not files:
        problem = note or "there are no pictures here"
        return
    index = number % len(files)
    try:
        picture = te.Image.load(files[index])
    except PermissionError:
        problem = "not allowed to read this file (see --allow at the top of main.tern)"
    except Exception as error:
        # The message names the whole path first: what went wrong is at its end.
        problem = "cannot open this picture: " + str(error).split(": ")[-1]


def update(dt):
    global zoom, look_x, look_y, note
    if te.key_pressed("q") or te.key_pressed("esc"):
        te.quit()
        return
    if te.key_pressed("right") or te.key_pressed("space") or te.mouse.pressed("left"):
        note = ""
        show(index + 1)
    if te.key_pressed("left") or te.key_pressed("backspace") or te.mouse.pressed("right"):
        note = ""
        show(index - 1)
    if te.key_pressed("+") or te.key_pressed("=") or te.mouse.wheel > 0:
        zoom = min(8.0, zoom * 1.25)
    if te.key_pressed("-") or te.mouse.wheel < 0:
        zoom = max(1.0, zoom / 1.25)
    if te.key_pressed("0"):
        zoom, look_x, look_y = 1.0, 0.5, 0.5
    step = 0.6 * dt / zoom
    look_x = te.clamp(look_x + (int(te.key_down("d")) - int(te.key_down("a"))) * step, 0.0, 1.0)
    look_y = te.clamp(look_y + (int(te.key_down("s")) - int(te.key_down("w"))) * step, 0.0, 1.0)
    for i, mode in enumerate(MODES):
        if te.key_pressed(str(i + 1)):
            te.screen.set_mode(mode)
    if te.key_pressed("c"):
        te.screen.colors = COLORS[(COLORS.index(te.screen.colors) + 1) % len(COLORS)]
    if te.key_pressed("x"):
        te.screen.dither = DITHERS[(DITHERS.index(te.screen.dither) + 1) % len(DITHERS)]


def centered(row, words, fg, bg=None):
    cols = te.screen.cols
    te.text(max(0, (cols - te.text_width(words)) // 2), row, words[:cols], fg=fg, bg=bg)


def draw():
    te.cls(BACK)
    cols, rows = te.screen.cols, te.screen.rows
    width, height = te.screen.width, te.screen.height
    line = height // rows
    space = height - 2 * line       # between the two rows of text
    if picture:
        # A pixel of a character mode is not square: its shape goes into the sum.
        aspect = te.screen.pixel_aspect
        tall = picture.height / picture.width * aspect      # height per pixel of width
        wide = min(width, space / tall) * zoom
        high = wide * tall
        x = (width - wide) / 2 if wide <= width else te.clamp(width / 2 - look_x * wide,
                                                            width - wide, 0)
        y = line + ((space - high) / 2 if high <= space else te.clamp(space / 2 - look_y * high,
                                                                     space - high, 0))
        te.clip(0, line, width, space)
        te.image(picture, x, y, w=wide, h=high)
        te.clip()

    te.fill_cells(0, 0, cols, 1, bg=BAR)
    te.fill_cells(0, rows - 1, cols, 1, bg=BAR)
    if files:
        name = os.path.basename(files[index])
        counter = f"{index + 1}/{len(files)}"
        size = f"{picture.width} x {picture.height}" if picture else ""
        te.text(1, 0, name[:cols - 40], fg=te.WHITE, bg=BAR, bold=True)
        details = f"{size}   {counter}   {te.screen.mode}   x{zoom:.1f}"
        te.text(cols - len(details) - 1, 0, details, fg=DIM, bg=BAR)
    if problem:
        centered(rows // 2, problem, color("#ff8080"))
        if not files:
            centered(rows // 2 + 2, "Pictures can be PNG, JPG, GIF, BMP or WebP.", DIM)
    elif note:
        centered(rows - 2, f" {note} ", color("#ff8080"), BAR)
    keys = "Arrows: next  +/-: zoom  WASD: move  1-8: mode  C: colors  X: dither  Q: quit"
    centered(rows - 1, keys, DIM, BAR)


# The first picture is loaded before the window opens: there the engine can still ask for the
# right to read a file that is outside the project.
show(0)
te.run(update, draw, title="Picture viewer", mode="pixel", fps=30)
