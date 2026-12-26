# Engine API — `te` module

> The same API in **Tern** (`import te`) and in **Python** (`import te`, from a package that is built from this
> repository and is not published: see [DEVELOPMENT.md](DEVELOPMENT.md#the-python-package)).
> Single source (planned): the `te-api` crate. This document is the contract; names may be added, but
> **not changed** without an ADR.
>
> **Status:** Tern scripts can use `te` with `tern run`, and Python programs with the package. What is not
> built raises `NotImplementedError`: networking and the web (§11). Parts of those exist in the Rust crates
> (see the [roadmap](../ROADMAP.md)).

Conventions:

- Coordinates are **in pixels** of the current mode for drawing (`te.rect`, sprites, 2D nodes) and **in
  cells** for text (`te.text`, UI). Origin at the top left, Y down in 2D. In 3D, Y
  up and right-handed.
- Angles in **radians** (with the helpers `te.deg()` and `te.rad()`).
- Colors: `color("#rrggbb")`, `color("#rrggbbaa")`, `color(r, g, b, a=255)`, CSS names
  (`color("tomato")`) and the constants `te.BLACK`, `te.WHITE`, `te.RED`, `te.GREEN`, `te.BLUE`, `te.YELLOW`,
  `te.CYAN`, `te.MAGENTA`, `te.GRAY`, `te.ORANGE`, `te.PURPLE` and `te.TRANSPARENT`.
- Vectors: **mutable** objects; assigning them to a property **copies** the values; reading a property
  gives the live object (`node.position.x += 1` works). For an independent copy, `.copy()`.
- What the tables below leave open is decided in [ADR 017](decisions/017-engine-api.md).

---

## 1. Two ways to program

### 1.1 Immediate mode (quick scripts, PICO-8 style)

```python
import te

x = 10
def update(dt):
    global x
    x += te.axis("left", "right") * 60 * dt

def draw():
    te.cls()
    te.circfill(x, 20, 6, te.color("gold"))
    te.text(1, 1, "Hello terminal")

te.run(update, draw, title="Demo", mode="auto", fps=60)
```

`te.run(update=None, draw=None, *, title="", mode="auto", fps=60, colors="auto", size=None,
fixed_hz=60, headless=False)`

### 1.2 Node tree (large projects, Godot style)

```python
import te
from te import Node3D, Camera3D, MeshInstance, Mesh, Material, DirectionalLight, vec3, color

class Player(Node3D):
    def ready(self):
        self.speed = 5.0
        self.camera = self.add(Camera3D(position=vec3(0, 1.7, 0)))

    def update(self, dt):
        move = vec3(te.axis("a", "d"), 0, te.axis("w", "s"))
        if move.length() > 0:
            self.position += self.basis() @ move.normalized() * self.speed * dt
        self.rotation.y -= te.mouse.dx * 0.003

app = te.App(title="World", mode="mosaic")
world = app.root
world.add(DirectionalLight(direction=vec3(-1, -2, -1)))
world.add(MeshInstance(Mesh.plane(50), Material(color=color("#33aa55"))))
world.add(MeshInstance(Mesh.load("assets/house.obj"), position=vec3(0, 0, -8)))
world.add(Player(name="Player"))
app.run()
```

### 1.3 Reload on save

Saving a `.tern` file of a running game applies the change, and the game goes on where it was: the score, the
positions and everything it has made stay. The edited file runs again up to `te.run` or `app.run`, and what
it makes differently from the last time is taken:

- functions and methods get the new code, also those written inside `main()`;
- a global takes the new value if its line was edited, and keeps the game's otherwise;
- a node the script makes takes the properties that were edited (a color, a position); new ones are added and
  those no longer written are removed;
- what it registers (timers, tasks, bindings, connections) follows the file.

Models loaded with `Mesh.load` are read again too, as pictures and sounds are. A mistake shows the error
screen and changes nothing; saving again applies it. So does a change that cannot be made while the game
runs, such as giving a class another base class: the screen says so, and F5 starts the game with it. F5 starts the program from nothing, and `tern run
--no-reload` turns reloading off. What a reload does not keep or apply is listed in
[ADR 019](decisions/019-hot-reload.md): for one, what the game built while running (in `ready()`, say) is not
built again.

---

## 2. Application and screen

| Name | Description |
|---|---|
| `te.App(title, mode, fps, colors, fixed_hz, headless)` | `.root` (Node), `.run()`, `.quit()`, `.paused`. |
| `te.run(...)` / `te.quit()` | Immediate-mode shortcuts. |
| `te.screen` | `.width`, `.height` (px), `.cols`, `.rows` (cells), `.mode`, `.set_mode(m)`, `.pixel_aspect`, `.colors` (`"truecolor"`, `"256"`, `"16"`, `"mono"`), `.dither` (`"none"`, `"bayer4"`, `"bayer8"`, `"fs"`), `.palette` (list of colors or `None`). |
| `te.caps` | Detected capabilities (read only): `sixel`, `kitty`, `truecolor`, `key_release`, `glyphs`… |
| `te.on_resize(fn)` | Called on resize. |

Ctrl+C closes the window, and `te.run` or `app.run` raises `KeyboardInterrupt`.

Modes: `"auto" "ascii" "half" "quadrant" "sextant" "braille" "octant" "mosaic" "pixel"`.

- `"pixel"` shows the pixels themselves (Sixel, Kitty or iTerm2). `.width` and `.height` are then the
  terminal's own pixels and `.pixel_aspect` is 1. With Sixel and iTerm2 the picture stops one row short of the
  bottom of the screen, which is still there for text. Where the terminal cannot show pictures, or only one
  that leaves more than a tenth of the screen out (xterm stops at 1000 pixels unless configured otherwise),
  the mode is drawn as `"mosaic"`, and `.mode` says `"mosaic"`.
- `"auto"` lets the engine choose: real pixels for a still picture (`tern view`), a character mode for a game,
  which asks for `"pixel"` by name.

## 3. 2D drawing (pixel layer)

`cls(c=BLACK)`, `pset(x, y, c)`, `pget(x, y)`, `line(x0, y0, x1, y1, c, aa=False)`,
`rect(x, y, w, h, c)`, `rectfill(...)`, `circ(x, y, r, c)`, `circfill(...)`, `ellipse(...)`,
`tri(x0, y0, x1, y1, x2, y2, c)`, `trifill(...)`, `poly(points, c, fill=False)`,
`image(img, x, y, *, w=None, h=None, rot=0, flip_x=False, flip_y=False, alpha=1.0, src=None)`,
`sprite(sheet, index, x, y, **kw)`, `pixel_text(x, y, s, c, font=None, scale=1)`,
`clip(x, y, w, h)` / `clip()`, `camera2d(x, y)` (offsets all immediate drawing).

`te.Image`: `Image.load(path)`, `Image.new(w, h, c)`, `.width`, `.height`, `.get(x, y)`, `.set(...)`,
`.crop(...)`, `.scaled(w, h, smooth=True)`, `.save(path)`, `Image.from_frame()` (screen capture).
`te.SpriteSheet(img, frame_w, frame_h)`.

## 4. Text (cell layer, sharp)

`text(col, row, s, fg=WHITE, bg=None, bold=False, italic=False, underline=False, blink=False)`,
`box(col, row, w, h, style="single"|"double"|"round"|"heavy", fg, bg, title=None)`,
`fill_cells(col, row, w, h, ch=" ", fg, bg)`, `text_width(s)` (in cells, correct Unicode).

## 5. Input

| Name | Description |
|---|---|
| `key_down(k)` / `key_pressed(k)` / `key_released(k)` | Names: `"a"`…`"z"`, `"0"`…`"9"`, `"space"`, `"enter"`, `"esc"`, `"tab"`, `"backspace"`, `"up"`, `"down"`, `"left"`, `"right"`, `"shift"`, `"ctrl"`, `"alt"`, `"f1"`…`"f12"`, `"home"`, `"end"`, `"pageup"`, `"pagedown"`, `"insert"`, `"delete"`. |
| `axis(neg, pos)` | −1, 0 or 1 (or analog if it is a gamepad). |
| `bind(action, keys)`, `action_down(a)`, `action_pressed(a)`, `action_released(a)` | Action map; gamepad keys are `"pad:a"`, `"pad:lx+"`… |
| `te.mouse` | `.x`, `.y` (px), `.col`, `.row`, `.dx`, `.dy`, `.wheel`, `.down(b)`, `.pressed(b)`, `.released(b)` (`"left"`, `"right"`, `"middle"`), `.capture(bool)` (relative mouse for FPS if the terminal allows it). |
| `te.gamepads()` | List of gamepads: `.axis(name)` (`"lx"`, `"ly"`, `"rx"`, `"ry"`), `.down(btn)` (`"a"`, `"b"`, `"x"`, `"y"`, `"lb"`, `"rb"`, `"lt"`, `"rt"`, `"back"`, `"start"`, `"ls"`, `"rs"`, `"up"`, `"down"`, `"left"`, `"right"`), `.rumble(...)`. |
| `te.text_input()` | Text typed this frame (for your own text boxes). |
| `te.clipboard` | `.get()`, `.set(s)` (OSC 52 or system API). |

"Pressed", "released", the typed text, `.dx`, `.dy` and `.wheel` say what happened since the last step in
`update` and in the other code of a step, and since the last frame in `draw`, so that both see each press
once. A terminal that does not say when a key is let go (most, outside Windows and the kitty protocol) keeps
it "down" until its automatic repeat stops, and a second tap within that time is not a new press. The kitty
protocol does not say it for `"enter"`, `"tab"` and `"backspace"`, so they behave like that there too. A
`"key"` event still comes for each repeat or tap.

Nodes: method `input(self, ev)` with `ev.type` (`"key"`, `"mouse"`, `"wheel"`, `"text"`, `"resize"`,
`"paste"`), `ev.key`, `ev.pressed`, `ev.x`, `ev.y`, `ev.col`, `ev.row`, `ev.button`, `ev.wheel`, `ev.text` and
`ev.consume()`.

Text pasted into the terminal comes all at once, as one `"paste"` event whose `ev.text` holds it, with `\n`
between its lines. It presses no keys: a Tab or Enter in it moves no focus and sends nothing. A text field of
`te.ui` that has the keyboard takes it (in a field of one line the line breaks become spaces); otherwise the
program gets it, also through `te.text_input()`, where its tabs and line breaks are spaces. On Windows, and in a
terminal that does not tell a paste apart from typing, what is pasted still arrives as keys.

## 6. Time and coroutines

`te.time` (seconds since start), `te.dt`, `te.frame`, `te.fps`,
`te.after(s, fn)`, `te.every(s, fn)` (returns a `Timer` with `.cancel()`),
`te.spawn(coro)` (returns a `Task` with `.cancel()` and `.done`),
awaitables: `await te.wait(s)`, `await te.next_frame()`, `await te.until(fn)`, `await signal`,
`await te.tween(obj, "prop", to, dur, ease="quad_out")` (what it returns has `.cancel()` and `.done`). An
attribute that holds a whole number and takes no other, such as a widget's `width` or `gap` or a sprite's
`frame`, gets the values rounded.

## 7. Math

`vec2`, `vec3`, `vec4`, `quat`, `mat4`, `color`, `rect`:

- Operators `+ - * /` (with scalars and between vectors), `-v`, `==`, `@` (matrix × vector,
  matrix × matrix, quat × vec).
- Methods: `.length()`, `.length_sq()`, `.normalized()`, `.dot(o)`, `.cross(o)` (vec3),
  `.distance(o)`, `.lerp(o, t)`, `.angle()` (vec2), `.rotated(a)` (vec2), `.copy()`.
- Read-only *swizzle* attributes: `v.xy`, `v.xz`, `c.rgb`.
- `rect`: `.x`, `.y`, `.w`, `.h`, `.contains(point)`, `.intersects(rect)`.
- `quat.from_euler(x, y, z)`, `quat.look_at(dir, up)`, `.slerp(o, t)`;
  `mat4.perspective(...)`, `mat4.translation(v)`, `mat4.rotation(q)`, `.inverse()`.
- Functions: `lerp`, `clamp`, `remap`, `smoothstep`, `deg`, `rad`, `sign`, `approach`,
  `noise(x, y=0, z=0)` (Perlin/simplex), `fbm(...)`, `ease(name, t)`.
  `clamp` of three ints gives an int; with a float among them, a float.

## 8. Nodes

Base `te.Node`:
`name`, `parent`, `children`, `visible`, `paused`, `add(n) -> n`, `remove(n)`, `find(path)`,
`find_all(type)`, `queue_free()`, `add_to_group(g)`, `te.get_group(g)`, `is_inside_tree`,
virtual methods `ready`, `update(dt)`, `fixed_update(dt)`, `draw`, `input(ev)`, `exit`.

Signals: `te.Signal()` as a class or instance attribute → `.connect(fn)`, `.disconnect(fn)`,
`.emit(*args)`, `await signal`.

| Node | Main properties |
|---|---|
| `Node2D` | `position` (vec2), `rotation`, `scale` (vec2), `z`, `global_position`. |
| `Sprite` | `image` (an image or a sprite sheet), `frame`, `flip_x`, `flip_y`, `tint`, `centered` (default `true`). |
| `AnimatedSprite` | `animations = {"run": (sheet, [0,1,2,3], fps)}`, `.play(name)`, `finished` signal, `flip_x`, `flip_y`, `tint`, `centered`. |
| `Label` | `text`, `fg`, `bg`, `align` (`"left"`, `"center"`, `"right"`), cells or `pixel_font` (`true` for the built-in font, or the path of a BDF font). |
| `TileMap` | `tileset` (a sprite sheet), `set(cx, cy, id)` (`None` empties the cell), `get(...)`, `solid_ids`, `layer`. |
| `Camera2D` | `zoom`, `follow(node, smooth=0)` (`None` stops following), `shake(amount, dur)`. |
| `Node3D` | `position` (vec3), `rotation` (vec3 euler) or `quaternion`, `scale`, `look_at(target)`, `forward()`, `right()`, `up()`, `basis()`, `global_position`. |
| `Camera3D` | `fov`, `near`, `far`, `current`, `orthographic`, `size` (height of the orthographic view in world units, default 10), `screen_to_ray(x, y)` (returns a `Ray`: `.origin`, `.direction`, `.at(t)`; unpacks as `origin, direction`), `renderer` (`"raster"`, `"raycaster"`, `"voxel"`, `"gpu"`). |
| `MeshInstance` | `mesh`, `material`, `cast_shadow` (future). |
| `Mesh` | `Mesh.cube(s)`, `sphere(r, seg)`, `plane(s)`, `cylinder(r, h)`, `Mesh.load("x.obj"/"x.gltf")`, `Mesh.from_arrays(vertices, indices, uvs, normals, colors)`. |
| `Material` | `color`, `texture`, `shading` (`"unlit"`, `"flat"`, `"gouraud"`, `"phong"`), `emissive`, `double_sided`, `wireframe`. |
| `DirectionalLight`, `PointLight`, `SpotLight`, `AmbientLight` | `color`, `energy`, `range`, `angle` (spot: half-angle of the cone in radians, see ADR 006), `direction` (directional and spot: where the light goes, turning the node). |
| `GridMap` | `GridMap(cells, walls=[...], floor=, ceiling=None)` for the raycaster, `get`, `set`, `slide(from, move, radius)`. |
| `Billboard` | `position`, `size` (vec2, world units), `texture`, `tint`, `upright` (default `true`: turns only around Y, like a tree; `false` tilts with the camera). Always faces the camera. |
| `Environment` | `sky` (color, gradient or cubemap), `fog` (`color`, `start`, `end`, `density`), `ambient`. |
| `Particles` | `amount`, `lifetime`, `velocity`, `spread`, `gravity`, `color_ramp`, `emitting`, `.burst(n)`. |
| `Area` / `Area3D` | `shape`, `layer`, `mask`, signals `body_entered`, `body_exited`. |
| `Body` / `Body3D` | `shape`, `kind` (`"static"`, `"kinematic"` by default, `"dynamic"`), `layer`, `mask`, `velocity`, `move_and_slide()`, `on_floor`, `on_wall`, `on_ceiling`. |
| `AudioSource` | `sound` (a `te.Sound`), `volume`, `pitch`, `loop`, `spatial`, `.play()`, `.stop()`. |
| `Timer` | `wait_time` (default 1), `one_shot`, `.start()`, `.stop()`, `timeout` signal. |

3D notes (see ADR 006): a scene with no lights is drawn at full brightness; adding any light turns lighting on.
The `"raycaster"` renderer turns exactly with yaw, slides the picture for pitch (limited to about 69 degrees)
and ignores roll. Sample models are in `examples/assets/` (`crate.obj`, `house.obj`, with `.mtl` and `.png`);
`scripts/make-sample-models.py` regenerates them and checks their normals. `Mesh.load` reads models of up to
2 million triangles, and does not follow names in a model that point to the network.

Without arguments the shapes are one unit across: `Mesh.cube(1)`, `sphere(0.5, 24)`, `plane(1)`,
`cylinder(0.5, 1)`. A file that a model names (a material, a texture) is read only if the program may already
read it; otherwise it is left out.

Node and physics notes (see ADR 013): collision shapes are centered on their node and are not turned or scaled
with it; `Capsule(r, h)` stands along Y and `h` is its total height. `find("A/B")` follows direct children, a bare
name searches the whole subtree. `add` refuses a node that already has a parent. `AnimatedSprite` animations repeat,
emitting `finished` after each pass.

2D notes: a node's own picture is drawn just before its `draw` method, and nodes go by `z` and then tree order,
so a node with a higher `z` covers both of one with a lower. Inside `draw`, coordinates are those of the screen:
neither the node's place nor a `Camera2D` moves them (`te.camera2d` does). A `Label` in cells stays sharp and
over the pixels; with `pixel_font` it is made of pixels and grows with the node and the camera's zoom.

A constructor of a node takes what the node is mostly made of by position (a name for `Node2D`, `Camera2D` and
`Particles`; `Sprite(image)`, `AnimatedSprite(animations)`, `Label(text)`, `TileMap(tileset)`,
`AudioSource(sound)`, `Timer(wait_time)`, `Body(shape)` and `Area(shape)`) and any property by name, such as
`Sprite(img, position=vec2(8, 8))`. A picture, sheet, sound or shape given to a node is read back as that very
object; `animations`, `solid_ids` and `color_ramp` are read as new copies, so change them by assigning them.

Shapes: `te.shapes.Rect(w, h)`, `Circle(r)`, `Box(vec3)`, `Sphere(r)`, `Capsule(r, h)`. `Rect` and `Circle` are
2D, `Box` and `Sphere` 3D, and `Capsule` both. A body or area with no shape meets nothing. `layer` and `mask`
are bits (32 of them, both 1 by default); a body or area sees the layers of its `mask`. An area that leaves the
tree or loses its shape sends `body_exited` for each body that was in it.

Areas look at where the bodies are after each logic step, not at the way they took there: a body that moves more
in one step than its own size and the area's together can cross the area unnoticed. Make triggers thick enough
for what goes through them, or look along the way with `te.physics.raycast` (walls have no such limit: moving a
body never goes through a solid).

Queries: `te.physics.raycast(origin, dir, max_dist=None, mask=None, exclude=None) -> Hit | None`,
`te.physics.overlap(shape, at, mask=None, exclude=None)` (a list of nodes). `vec2`s ask the 2D world and `vec3`s
the 3D one. They find bodies, and in 2D the tiles of a `TileMap`; not areas. `Hit` has `.node`, `.point`,
`.normal` and `.distance`. A ray that starts inside a body can meet it: pass that body as `exclude`.

## 9. Audio

`te.Sound.load(path)` → `.play(volume=1, pitch=1, loop=False, pan=0) -> Voice` (`.stop()`,
`.volume`, `.pitch`); `te.music.play(path, loop=True, fade=0.5)`, `te.music.stop(fade=0.5)`,
`te.music.volume`; `te.beep(freq=440, dur=0.1, wave="square", volume=0.5)`;
`te.synth.Voice(wave, adsr=(a, d, s, r))` → `.play(freq, volume=1) -> Voice` (`.stop()` starts the
release); buses `te.audio.bus("master"|"music"|"sfx").volume`. Waves: `"square"`, `"saw"`,
`"triangle"`, `"noise"`. Effects and music are WAV, OGG Vorbis, MP3 or FLAC files. Without a working
sound device everything runs the same, in silence (ADR 009).

## 10. Interface (`te.ui`)

```python
import te
from te import ui

app = te.App(title="Options")

def save(): pass

panel = ui.Panel(title="Options", border="round", children=[
    ui.VBox(gap=1, children=[
        ui.Label("Volume"),
        ui.Slider(0, 100, value=80, name="volume"),   # later: panel.find("volume").value
        ui.Checkbox("Fullscreen", checked=True),
        ui.HBox(children=[ui.Button("Save", on_click=save),
                          ui.Button("Quit", on_click=te.quit)]),
    ])
])
app.root.add(panel)
```

Widgets: `Panel`, `VBox`, `HBox`, `Grid`, `Label`, `Button`, `TextInput`, `TextArea`, `Checkbox`,
`Slider`, `List`, `Table`, `Tabs`, `ScrollView`, `ImageView`, `ProgressBar`, `Dialog`, `Menu`,
`WebView`. Style: flexbox-like properties (`grow`, `width`, `height`, `padding`, `margin`, `align`,
`justify`) and a global `ui.theme`.

A constructor takes what the widget is mostly made of by position (`Panel(title)`, `Dialog(title)`,
`Label(text)`, `Button(text)`, `Checkbox(text)`, `TextInput(value)`, `TextArea(value)`, `Slider(min, max)`,
`ProgressBar(value)`, `Grid(columns)`, `List(items)`, `Menu(items)`, `Table(columns, rows)`, `ImageView(image)`
and `WebView(url)`), and any property or function of the widget by name; those that hold others take
`children`. A class of the script that derives from a widget can define `on_click` and the others as methods
(`super().on_click()` does nothing there).
Properties that are lists or tuples (`items`, `rows`, `columns`, `padding`) are read as new copies, so change
them by assigning them: `notes.items = notes.items + [text]`.

A widget is a node: `add`, `remove`, `find`, `name`, `visible`, `queue_free` and the rest of §8 work on it. It is
inside the nearest widget above it in the tree, and one with no widget above it is on the screen. A paused widget
is disabled.

| Widget | Properties and functions it calls |
|---|---|
| All | `enabled`, `grow`, `width`, `height`, `min_width`, `min_height`, `max_width`, `max_height` (cells or `"50%"`), `padding`, `margin` (cells, `(v, h)` or `(top, right, bottom, left)`), `gap`, `align`, `justify`, `align_self` (`"start"`, `"center"`, `"end"`, `"stretch"`), `color`, `background`, `border` (`"none"`, `"single"`, `"double"`, `"round"`, `"heavy"`), `shadow`, `.focus()`, `focused`. |
| `Panel`, `Dialog` | `title`. A `Dialog` also calls `on_close()`. |
| `Grid` | `columns`. |
| `Label` | `text`, `wrap`, `text_align` (`"left"`, `"center"`, `"right"`). |
| `Button` | `text`, `shortcut`, `on_click()`. |
| `TextInput` | `value` (also `text`), `placeholder`, `password`, `on_change(value)`, `on_submit(value)`. |
| `TextArea` | `value` (also `text`), `placeholder`, `wrap`, `tab_indents`, `on_change(value)`. |
| `Checkbox` | `text`, `checked` (also `value`), `shortcut`, `on_change(value)`. |
| `Slider` | `value`, `min` (0), `max` (100), `step`, `on_change(value)`. Making one with `max` below `min` is a `ValueError`. |
| `ProgressBar` | `value`, from 0 to 1. |
| `List` | `items`, `selected` (also `value`), `on_select(index)`, `on_activate(index)`. |
| `Table` | `columns` (names), `rows`, `selected` (also `value`), `on_select(index)`, `on_activate(index)`. |
| `Tabs` | `.add_tab(title, widget)` (a page added with `add` takes its name as title), `selected`, `on_change(index)`. |
| `Menu` | `items` (labels or `(label, hint)`), `selected`, `on_activate(index)`, `on_close()`. |
| `ImageView` | `image`. |
| `WebView` | `url`, `loading`, `on_change(url)`. It needs `network = true` under `[permissions]` in `tern.toml`, and an address of this computer or the local network also `local_network = true` (ADR 015). |

Widgets call their functions in the next logic step, also while the app is paused. Several changes of one widget
before that step are one call of `on_change`, with the value there is then. A widget that has been removed by
then calls nothing, and one that has been hidden or disabled calls no `on_click`, `on_submit` or `on_activate`.

The order in which properties are set does not matter: a `value` past the end of a slider's range, or a
`selected` row or page that is not there yet, is asked for again when the range, the rows or the pages change,
unless the user chose something in between.

`ui.shortcut(keys, fn)` calls `fn` when keys such as `"ctrl+s"` or `"f1"` are pressed and no widget used them;
`ui.remove_shortcut(keys)` forgets it, and so does closing the window. `ui.theme` is `"dark"`, `"light"` or
`"mono"`. With `ui.auto_focus = False` no control takes the keyboard until Tab or a click, so a game keeps its
arrows.

Widgets more than 48 deep inside one another are not shown. Sizes are in cells, and wide characters (CJK, most emoji) take two. Tab, Shift+Tab and the arrows move the
focus (in a `TextArea` with
`tab_indents = True`, `False` unless set, Tab writes spaces up to the next multiple of four columns, or indents
the selected lines, and Shift+Tab still moves on); Enter and Space press the focused control; the mouse hovers, clicks, drags and scrolls with the wheel;
Esc closes a dialog (its `visible` becomes `false`), which takes all input while it is visible (ADR 014).

## 11. Networking, web and multimedia

- `await te.net.get(url, headers=None) -> Response` (`.status`, `.text`, `.json()`, `.bytes`),
  `te.net.post(...)`, `te.net.websocket(url)` (`await ws.recv()`, `ws.send(x)`),
  `te.net.Server(port)` / `te.net.Client(host, port)` for multiplayer, and nodes with
  `replicated = ["position", "health"]`.
- `te.web.open(url, full=False)` opens the browser full screen; `ui.WebView(url)` embeds it
  in an interface. How the light browser behaves, alone and embedded, is in ADR 015. The full browser
  (`full=True`) is not reachable from scripts yet, only as `tern web --full` (ADR 023).
- `te.media.Video(path)` → `.play()`, `.pause()`, `.seek(s)`, `.width`, `.height`, `.playing`,
  `.position`, `.duration`, `.ended`, drawable with `te.image(video, ...)` (ADR 020).

`Video` plays a video or a sound file. It starts paused at its beginning; `.play()` goes on from where it is,
or from the start once it has ended, and `.seek(s)` goes to `s` seconds from the start, held within the file.
`.width` and `.height` are its size in square pixels, 0 for a file with only sound. `te.image(video, x, y)`
draws the picture of the moment and takes the keywords of an image; give `w` or `h` to fit it to the screen
(one of the two keeps the proportions). `te.music.volume` and the `"music"` bus apply to its sound. A video
that is playing goes on if the script lets go of it, so pause it first; 8 can play at once. A video moves on
while a window is open.

Four attributes, which cannot be assigned, say how it goes: `.playing` is `True` while it plays (not paused,
not at its end); `.position` is where it is, in seconds from the start; `.duration` is its length in seconds,
or `None` if the file does not say; `.ended` is `True` once it got to its end, until `.play()` or `.seek(s)`.
If a decoder stops half way, `.playing` becomes `False` while `.ended` stays `False`, and `.play()` tries again
from there. A sound file, or a video that is being drawn, that is cut short or damaged ends with `.position`
before `.duration`.

At most 8 videos have pictures at once. A ninth takes the place of one that was not drawn in the last frame
(or of a paused one, if it is playing), and otherwise draws nothing. The memory of the pictures counts against
the memory limit of the script, so drawing many large videos raises `MemoryError`. A video with pictures of
more than 40 million pixels raises `ValueError`.

Videos need `ffmpeg` installed; without it, WAV, OGG Vorbis, MP3 and FLAC files still play, and other files
raise `OSError` saying what to install. A file that is not there raises `FileNotFoundError`, and one that
cannot be played `ValueError`. Playlists and other files that name further files or addresses are not
played.

## 12. Files and saving

`te.fs.read_text(p)`, `write_text(p, s)`, `exists(p)`, `list(p)` (subject to permissions);
`te.save("save1", obj)` / `te.load("save1", default=None)` store JSON data in the game's data
folder (always allowed).

A permission that is not given by `tern.toml` or `--allow` is asked about in the terminal, before a window is
open: `o` once, `a` always, `n` no, and Enter. Ctrl+C at the question is a no and stops the program: no `except`, `finally` or `with`
of a Tern script sees it, and in the Python package the call raises `KeyboardInterrupt`. The question takes
over the screen (what was there can be read above), and `Allow?` appears once the keyboard has been left alone
for a second: nothing typed before counts.
Outside Windows that second starts when the terminal has said that the question is on its screen; a terminal
that never says so is waited for ten seconds first.
In mintty, the window of Git Bash, typed keys cannot be thrown away, so nothing is asked and the access is
refused: use Windows Terminal or the console, or pass `--allow`.

### In a built game

`tern build` packs a project into a `.ternpak` and into a standalone program
([ADR 025](decisions/025-standalone-builds.md)). The API is the same there, with these differences:

- The files of the project are inside the program. Names that are relative, in `te` and in `open` and `os`,
  are of the game folder, `~/.tern/games/NAME-HASH/`, which is where the game writes: what it has written
  there wins over what it shipped with. Code is only ever run from inside the program.
- `HASH` is made from the name and the `id` of the game (below). Saves and written files stay across new
  versions and moves of the program as long as both do.
- A file that the game shipped with cannot be removed or renamed (`OSError`).
- Native plugins are not packed, and `te_tern.load_plugin` raises `PermissionError` (§16).
- `[permissions]` apply as under `tern run`, also without a `tern.toml`. A place of `files` that climbs out of
  the project with `..` is left out.
- `sys.argv[0]` is the program, and reload on save is off.

In `tern.toml`:

```toml
[project]
name = "notes"
id = "5e0c2a9f7b1d4c63a8e4f10b9d27c6a5"

[build]
exclude = ["*.psd", "drafts/"]
```

`id` is any text that is not empty; `tern new` writes one drawn at random. It keeps the folder and the saves of
your game apart from those of another game of the same name. It does not protect them from a game that is
made to take them: whoever has your game can read its `id`, and nothing is signed. Without an `id` the name
alone counts, and `tern build` warns. `exclude` says what to leave out of the build.

### Packages

A package is a git repository of Tern code with a `tern-package.toml` and an `__init__.tern` at its top. It
is added to a project (a folder with `tern.toml`), and imported by its name
([ADR 026](decisions/026-packages.md)). Tern only: the Python package does not import Tern code.

```
tern add https://example.com/particles.git            # into packages/particles
tern add git@example.com:me/particles.git --ref v1.0  # a tag, a branch or a whole commit id
tern add                                              # fetch what tern.lock lists and is not there
tern remove particles
```

```toml
# tern-package.toml, in the repository of the package
[package]
name = "particles"              # small letters, digits and _
version = "1.0"                 # optional
description = "Sparks, smoke"   # optional
```

- `tern.lock` holds the address, the commit and a digest of the files of each. Keep it with the project.
  `tern run`, `tern repl` and `tern build` refuse to start when a package is missing or was changed.
- Nothing of a package runs when it is added. When the program imports it, its code **runs with everything the
  project may do**: its `files`, `network` and what you answered "always" to. A package cannot add
  permissions. Add only packages you trust.
- `tern run` refuses a script that would import the packages and is not limited by the project's `tern.toml`:
  one reached through a link that leads out of the project, or, when the project is your home folder, one in a
  folder of it.
- `tern repl` limits nothing: a package imported at the prompt may use any file that you can.
- A program in a project with packages cannot write into `packages/`, nor write a `tern.toml`, `tern.lock` or
  `.git` anywhere in the project. It cannot move or remove its project folder, a folder above it, or a folder
  that holds one of those files either, even where it may write.
- Only `tern add` needs git and the network. Addresses are `https://`, `ssh://` or `user@host:path`, with no
  password in them; nothing is asked at the keyboard, so a private repository needs ssh-agent or a stored
  password.

## 13. Debugging

`te.debug.overlay(True)`, `te.debug.log(*args)`, `te.debug.draw_line3d(a, b, c)`,
`te.debug.watch("name", value)` (shown in the F3 overlay) and `te.debug.snapshot(path)`.

`snapshot(path)` writes what is on the screen as a picture (`.png`), plain text (`.txt`) or colored text
(`.ans`), once the frame being made is ready; under `out/` of the project it needs no permission. F2 shows
what was printed (PageUp and PageDown move through it).

## 14. Allowed differences between Tern and Python

None in the `te` API. The language differences are in `LANGUAGE.md`. If a function can only
exist in one of the two runtimes, **it does not go into `te`**: it goes in a separate module
(`te_python`, `te_tern`) and is documented here.

Native plugins are one of those: they are in `te_tern` (§16), and Python has its own ways to load native code.

What surrounds `te` is not the same, because CPython is not the engine's to change
([ADR 022](decisions/022-python-package.md)):

- **Permissions** (`tern.toml`) cover what goes through `te`. In Tern they also cover the script's own `open`
  and `os`; in Python those are not limited. `tern.toml` is read when `tern run` starts a program, and F5
  does not read it again: a change to it, adding or removing it included, counts from the next `tern run`.
  So a program that may write its project folder can lift its own limits for that next run.
- **Threads.** A Python program may start its own, and `te` belongs to the thread that used it first: from
  another one it raises `RuntimeError`.
- **Processes.** A process forked after `te` was used (`os.fork`, or `multiprocessing` with `"fork"`) cannot
  use it: it raises `RuntimeError`. A fork made inside a callback ends when the callback comes back.
- **The watchdog** (`watchdog_ms`) and Ctrl+C typed while a callback goes on act between two instructions of
  Python. The exception of the watchdog is a `BaseException`, so `except Exception` does not catch it, but
  `finally` and a bare `except:` run; it is raised again while the callback goes on. To a callback that waits
  in one call (`time.sleep`, `Event.wait`) the watchdog sends `SIGINT` (Linux and macOS, on the main thread,
  with Python's own handler). A callback that goes on 5 seconds past its time all the same ends the program,
  with the terminal given back. Ctrl+C typed during such a wait is seen only when the wait ends.
- **Starting it.** `python game.py` opens the window. `python -m te run game.py` takes the options of
  `tern run` (all but `--memory-limit`), such as `--headless --frames 120 --snapshot out`; without it,
  `random` is not seeded in a headless run.

## 15. Tern Home (`te_home`)

The module of the script of `tern home` ([ADR 028](decisions/028-tern-home.md)), which is a part of `tern`.
No other script has it: `import te_home` raises `ModuleNotFoundError`, and nothing in `tern.toml` gives it.
It is not part of `te`, and Python does not have it.

| Name | Description |
|---|---|
| `state()`, `message()` | What `open` kept the last time (`""` at first), and what to say about what was opened then, or `None`. |
| `open(action, path="", *, title="", state="")` | Asks for `"run"`, `"view"`, `"web"`, `"music"` or `"doctor"` to be opened once the window has closed. `ValueError` for another action, `OSError` with the reason if it cannot be opened. |
| `examples()`, `start()` | The folder of the examples and the folder named on the command line, or `None`. |
| `places()` | `(name, path)` of folders to jump to. |
| `list(folder, hidden=False)` | `(folder, parent, entries, left_out, hidden)`: links followed, the parent or `None`, `(name, shown, kind, size)` for each entry (`kind` being `"project"`, `"folder"` or `"file"`), how many are not shown, and how many hidden ones were not asked for. |
| `kind(path)` | `"project"`, `"folder"`, `"file"`, or `None` if there is nothing there. |
| `limited(path)` | Whether running a script or a project folder is limited to what a `tern.toml` says, decided as `tern run` does. |
| `shown(text)` | A name with the characters that could disguise it replaced. |
| `projects()`, `add_project(folder)`, `remove_project(folder)` | The user's projects, kept in `~/.tern/home.toml`. |
| `load(path)` | The text of a file, to edit it. `OSError` with the reason if it cannot be. |
| `save(text, *, overwrite=False)` | Writes the loaded file: `"saved"`, or `"changed"`, writing nothing, if it changed on disk and `overwrite` is false. `OSError` with the reason; the old file stays. |
| `file()` | The path of the loaded file, links followed. |
| `create(folder, name)` | Makes an empty file and gives its path. It never writes over one. |
| `ffmpeg()` | Whether videos can be played. |

## 16. Native plugins (`te_tern`)

A plugin is a shared library in C or any language that can make one, loaded by a Tern script. It is native
code: once loaded it can do anything you can, whatever `tern.toml` says
([ADR 027](decisions/027-native-plugins.md)). Tern only: the Python package has no `te_tern`.

```toml
# tern.toml
[permissions]
native_plugins = true
```

```python
import te_tern

mathx = te_tern.load_plugin("mathx")   # plugins/mathx.so (.dll, .dylib) of the project
print(mathx.shout("hello"))
```

`load_plugin(name)` gives an object whose attributes are the functions of the plugin. Before it loads a file it
**asks you**, with the path and the SHA-256 of the file: `native_plugins` alone is not enough, since it comes
with the project. A yes is typed with four digits that the question draws, so that a program cannot have had
you press it beforehand: for `4821`, type `4821` to allow it once, `a4821` to allow it always, or `n` to
refuse. "Always" is for that file as it is in that folder; one that changed is asked about again. Call it at
the top of the script: the engine cannot ask while the window is open. Ctrl+C at the question stops the
program.

The SHA-256 is of that one file. **It does not cover the libraries that the plugin needs or loads**: those are
whatever the system finds when it is loaded (on Windows only those of Windows).

- Without a terminal (`--headless`) nothing is asked: pass `tern run --allow plugin=SHA256`, with the digest
  that the refusal says.
- The file is one of the `plugins` folder of the project and no link; the name has no path or ending. A program
  of the project cannot write into that folder.
- A function takes None, `bool`, `int`, `float`, `str`, and lists and tuples of these, and gives one of these
  or a list. There are no keyword arguments. A function that fails raises `RuntimeError`, `ValueError` or
  `TypeError`. It cannot be interrupted.
- `load_plugin` raises `PermissionError` when it may not load (always in a built game), `FileNotFoundError`,
  `ImportError` for what is not a plugin of this version, and `ValueError` for a wrong name.
- A plugin file is loaded once in a run. One that is replaced while you are asked about it is not loaded, and
  one that changes after it was loaded raises `PermissionError` until the program is started again.

To write one, include [`include/tern_plugin.h`](../include/tern_plugin.h), which says the rules, and see
[`examples/plugin`](../examples/plugin):

```bash
cd examples/plugin
mkdir -p plugins
cc -shared -fPIC -O2 -I ../../include mathx.c -o plugins/mathx.so     # Windows: gcc -shared -static-libgcc ... -o plugins/mathx.dll
tern run .
```
