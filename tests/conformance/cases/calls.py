# The functions of `te` called wrong, and the objects it has.
import copy

import te
from te import color, vec2


def check(call):
    try:
        print(call())
    except (AttributeError, IndexError, TypeError, ValueError, FileNotFoundError, OSError,
            RuntimeError, NotImplementedError, KeyError) as e:
        print(type(e).__name__ + ":", e)


image = te.Image.new(8, 8, te.RED)
sheet = te.SpriteSheet(image, 4, 4)
print(image.width, image.height, image.get(0, 0), image.get(99, 99), image.crop(0, 0, 2, 2).width,
      image.scaled(3, 3).height, image.scaled(3, 3, smooth=False).get(1, 1))
image.set(1.9, 0, te.BLUE)
print(image.get(1, 0.5))
for wrong in [
    lambda: te.cls(1),
    lambda: te.cls(te.RED, 2),
    lambda: te.pset(1),
    lambda: te.pset(1, 2, 3),
    lambda: te.pget("a", 1),
    lambda: te.line(1, 2, 3, 4),
    lambda: te.line(1, 2, 3, "4", te.RED),
    lambda: te.rectfill(1, 2, 3, 4),
    lambda: te.circ(1, 2, 3, te.RED, 5),
    lambda: te.ellipse(1, 2, 3, 4, c=te.RED, d=1),
    lambda: te.tri(1, 2, 3, 4, 5, 6),
    lambda: te.trifill(x0=1),
    lambda: te.poly([1], te.RED),
    lambda: te.poly([(1, 2, 3)], te.RED),
    lambda: te.pixel_text(1, 2, 3, te.RED),
    lambda: te.pixel_text(1, 2, "a", te.RED, font="no.bdf"),
    lambda: te.pixel_text(1, 2, "a", te.RED, scale=0),
    lambda: te.clip(1),
    lambda: te.clip(1, 2, 3, 4),
    lambda: te.camera2d(1),
    lambda: te.text(1, 2),
    lambda: te.text(1, 2, 3),
    lambda: te.text(1, 2, "a", fg=1),
    lambda: te.box(1, 2, 3),
    lambda: te.box(1, 2, 3, 4, style="wavy"),
    lambda: te.fill_cells(1, 2, 3, 4, ch="ab"),
    lambda: te.text_width(1),
    lambda: te.text_width("a\u6f22b"),
    lambda: te.image(1, 2, 3),
    lambda: te.image(image, 1),
    lambda: te.image(image, 1, 2, src=(1, 2)),
    lambda: te.image(image, 1, 2, w="x"),
    lambda: te.sprite(image, 0, 0, 0),
    lambda: te.sprite(sheet, 99, 0, 0),
    lambda: te.sprite(sheet, "0", 0, 0),
    lambda: te.SpriteSheet(1, 2, 3),
    lambda: te.SpriteSheet(image, 0, 4),
    lambda: te.SpriteSheet(image, 9, 9),
    lambda: te.SpriteSheet(image),
    lambda: image.get(1),
    lambda: image.set(1, 2, 3),
    lambda: image.crop(1, 2, 3, "4"),
    lambda: image.scaled(0, 1),
    lambda: image.save(3),
    lambda: image.save("x.bmp"),
    lambda: te.Image.load(3),
    lambda: te.Image.new(1, 1),
    lambda: te.key_down(),
    lambda: te.key_down(1),
    lambda: te.key_pressed("a", "b"),
    lambda: te.key_released("zz"),
    lambda: te.axis("a"),
    lambda: te.axis("a", "nope"),
    lambda: te.bind("jump", 3),
    lambda: te.bind("jump", [3]),
    lambda: te.bind("jump", "nope"),
    lambda: te.bind("jump", ["space", "pad:a"]),
    lambda: te.action_down("jump"),
    lambda: te.action_pressed("missing"),
    lambda: te.mouse.down("x"),
    lambda: te.mouse.down(),
    lambda: te.mouse.capture(True),
    lambda: (te.mouse.x, te.mouse.y, te.mouse.col, te.mouse.row, te.mouse.dx, te.mouse.wheel),
    lambda: setattr(te.mouse, "x", 1),
    lambda: te.gamepads(),
    lambda: te.gamepads(1),
    lambda: te.text_input(),
    lambda: te.clipboard.set(3),
    lambda: te.clipboard.set("copied"),
    lambda: te.clipboard.get(),
    lambda: te.wait(),
    lambda: te.wait(float("nan")),
    lambda: te.next_frame(1),
    lambda: te.until(3),
    lambda: te.after(1),
    lambda: te.after("1", print),
    lambda: te.every(-1, print),
    lambda: te.spawn(3),
    lambda: te.tween(1, 2, 3),
    lambda: te.tween(1, "x", 1, 1),
    lambda: te.tween(vec2(), 1, 1, 1),
    lambda: te.tween(vec2(), "x", 1, "1"),
    lambda: te.quit(1),
    lambda: te.quit(),
    lambda: te.on_resize(3),
    lambda: te.on_resize(None),
    lambda: te.run(1, 2, 3),
    lambda: te.run(draw=3),
    lambda: te.run(title=3),
    lambda: te.run(fps=1.5),
    lambda: te.run(size=3),
    lambda: te.run(size=(1,)),
    lambda: te.run(colors="8"),
    lambda: te.run(fixed_hz=0),
    lambda: te.App(3),
    lambda: te.App(mode="hd"),
    lambda: te.App(speed=1),
    lambda: te.App("a", "half", 60, "16", 60, True, 1),
    lambda: te.screen.set_mode(),
    lambda: setattr(te.screen, "colors", "8"),
    lambda: setattr(te.screen, "dither", 1),
    lambda: setattr(te.screen, "palette", [1]),
    lambda: setattr(te.screen, "width", 3),
    lambda: te.beep("a"),
    lambda: te.beep(1, 2, 3),
    lambda: te.Sound.load(1),
    lambda: te.synth.Voice(),
    lambda: te.synth.Voice("saw", adsr=3),
    lambda: te.audio.bus(),
    lambda: te.music.play(),
    lambda: te.music.play("no.wav"),
    lambda: te.music.stop("x"),
    lambda: setattr(te.music, "volume", "x"),
    lambda: te.fs.read_text(1),
    lambda: te.fs.read_text("nothing-there.txt"),
    lambda: te.fs.write_text("a"),
    lambda: te.save(1, 2),
    lambda: te.save("k", object),
    lambda: te.save("k"),
    lambda: te.load(),
    lambda: te.load("k", 1, 2),
    lambda: te.debug.log(a=1),
    lambda: te.debug.log("a", 1, vec2(), color(1, 2, 3)),
    lambda: te.debug.watch("a"),
    lambda: te.debug.draw_line3d(1, 2, 3),
    lambda: te.debug.overlay(1, 2),
    lambda: te.debug.snapshot(1),
    lambda: te.Signal().connect(3),
    lambda: te.Signal().connect(),
    lambda: te.Signal().disconnect(print),
    lambda: te.Signal().emit(a=1),
    lambda: te.net.get("x"),
    lambda: te.web.open("x", full=True),
    lambda: te.media.Video(),
]:
    check(wrong)

app = te.App()
print(app.paused, type(app.root).__name__, app.root.name)
app.paused = 1
print(app.paused)
app.quit()
check(lambda: app.run(1))
for name in ("WHITE", "BLACK", "RED", "GREEN", "BLUE", "YELLOW", "CYAN", "MAGENTA", "GRAY",
             "ORANGE", "PURPLE", "TRANSPARENT"):
    print(name, getattr(te, name), end=" ")
print()
print(te.time, te.dt, te.frame, te.fps, te.screen.mode, te.screen.cols, te.screen.rows)

# What stands for something of the engine is not copied.
for thing in [image, sheet, te.Mesh.cube(), te.Material(), te.Signal(), te.Node(), app,
              te.screen, te.mouse, te.ui.Button()]:
    for make in (copy.copy, copy.deepcopy):
        try:
            make(thing)
            print("copied")
        except TypeError:
            print("TypeError", end=" ")
print()
