# 017 · The engine's public API, in Rust

**Status:** accepted (2026-12-24). Parts of it are not built yet: they are listed at the end.

## Context

[API.md](../API.md) names what a script can do, in Tern and in Python. Both must behave the same, the loop
runs inside a call that a script made (`te.run`), and a script can call the API again from any callback. The
tables of `docs/API.md` also leave many details open.

## Decision

### One crate with all the behaviour

- `te-api` holds the behaviour, the defaults, the rounding, the scheduling and the error messages in plain
  Rust. It names no scripting language. A binding only converts values and raises the errors.
- The engine calls scripts through one trait, `ScriptHost`: call a function or a virtual method, resume,
  close or throw into a coroutine, emit a signal, keep an object alive, hold it weakly, read and write an
  attribute.
- An error that the engine makes by itself in the middle of a frame (a tween of something that is no longer
  a number) keeps its exception class in `ScriptError.kind`, for the binding to raise.
- What the engine completes later (a request, a video) is awaited as an "external": it succeeds with values,
  which can be bytes or a value that only the binding can show, or fails with an error raised at the `await`.
  One that ends before anything awaits it is kept for the first that does.
- The state is one `Engine` behind a `RefCell`, with one part per area, each in the module of that area. No
  script runs while it is borrowed, and no reference to a script object is dropped while it is borrowed (in
  Python a drop can run code). Destructors only write to a queue that the engine empties between callbacks.
- Every node has one script object. The engine holds it weakly, and the object holds a handle that frees the
  node when it goes. `add` makes parent and child keep each other, so a connected tree lives or dies whole.

### The loop

- Each frame: events; the screen fitted to the terminal, with `on_resize` if it changed; then zero or more
  logic steps of `1/fixed_hz`, at most 0.25 s of them; then drawing and composing; then changed files.
- Each step: interface events, `input(ev)` of nodes; unless the app is paused, due timers, tweens, tasks,
  `fixed_update`, physics, `update` of nodes and the engine's own node behaviour; then the `update` of
  `te.run`; queued nodes leave the tree; "pressed" and "released" start over.
- The drawing callbacks have their own "pressed", "released", typed text, mouse movement and wheel, since the
  last drawn frame: with `fps` at or under `fixed_hz` every frame runs a step first, and a menu drawn from
  `draw` alone would see no key.
- Headless runs use virtual time: after `k` frames exactly `floor(k * fixed_hz / fps)` steps have run. They
  never sleep, their screen is 120 × 40 unless `size` says otherwise, and their terminal has every glyph but
  octants, so their pictures do not depend on the machine.
- A script error on a terminal stops the game and shows the traceback over the last picture, until F5
  restarts or Esc quits; `te.run` then raises it. With a language that can reload, saving the file is a third
  way out, and only then does the screen offer it ([ADR 019](019-hot-reload.md)). Headless, `te.run` raises it
  at once.
- Ctrl+C closes the window from the game and from the error screen, and `te.run` raises `KeyboardInterrupt`.
  A signal sent from outside is seen once per frame.
- After F5 the terminal is the game's while the file is read again: if it does not compile, or fails before
  opening a window, the same screen shows that and waits.
- For F5, `te.run` raises an interruption that the program cannot catch, keeping the terminal open; whoever
  runs the script then resets the engine (`Shared::restart`) and runs it again with a new machine. The
  console, the permissions given and the command line stay.
- The engine owns the terminal only while a window is open. The language is told, so that `input()` can
  refuse to read, and what is printed meanwhile goes to the log and the console.

### Files and permissions

- A project is the folder with `tern.toml` nearest above the script, else the script's folder. The script's
  links and `..` are followed first, so that the folders searched are those it is really in. The search
  stops before the user's home folder and the root of the disk: a `tern.toml` left there is only the project
  of the scripts next to it.
- Reading assets inside the project is always allowed. `te.fs`, writing pictures and reading outside the
  project need a place listed in `files`, `--allow`, or the user's yes. A listed place outside the project
  is asked about too: a program from someone else could list the whole disk.
- Reading and writing are answered apart. A yes to reading does not allow writing, which is then asked as
  "read and write". A yes to writing allows both. A no to reading covers writing; a no to writing a file
  leaves reading it to be asked. An entry of `files`, and `--allow files=`, mean both; `--allow read=` is for
  reading only.
- Paths are compared after following links (dangling ones too) and `..`, and what was checked is what is
  opened. Remembered places are compared as they were written, without following links, so that a link put
  there later is not allowed.
- A place on the network (`\\server\share`, `\??\UNC\...`, and the device paths of Windows other than
  drives) is refused before it is looked at, on every system, because on Windows looking sends the user's
  sign-in to the server. This covers what a script names, the entries of `files`, `[project] main`, and links
  to such places. The shares the user chose (where the project is, `--allow`) can be used.
- "Once" lasts until the program ends; "always" is remembered for that project in
  `~/.tern/permissions.toml` (`files` for reading and writing, `read` for reading), which a program whose
  files are limited may not write. (A script with no `tern.toml` has no limits: it can write that file, as it
  can any other of the user's.) If that file cannot be read it is left as it is. A refusal is not asked again in the same run.
  Headless runs ask nothing. The time the user takes to answer does not count for the watchdog. Ctrl+C at
  the question is a no, and stops the program with `KeyboardInterrupt`: in a Tern script no `except`,
  `finally` or `with` sees it; in the Python package the call raises it as Python's own.
- The program that causes a question had the terminal just before, so every question is asked in one way
  (`te-term/src/question.rs`). What the program may have left on that could hide it is ended or put back
  (a sequence cut short, output sent to a printer, synchronized output, attributes, character sets, colors,
  margins, pictures), the screen is scrolled away and the question is written in colors of its own, again
  just before the prompt. Only what is typed with the question on the screen answers it: outside Windows the
  terminal is asked where its cursor is, at two places picked at random, so that a reply to something the
  program asked is not taken for this one, and nothing counts until it replies (or for ten seconds, for a
  terminal that never does). Then the keyboard has to be left alone for a second, and what was typed until
  then is thrown away. Where it cannot be thrown away, as in mintty, which gives programs a pipe, nothing is
  asked and the access is refused.
- `te.save` writes JSON to `~/.tern/saves/<name>-<hash of the project's path>/<key>.json`, whole or not at
  all. A key has 1 to 64 letters, digits, `_` or `-`, and is not a device name of Windows. `TERN_DATA_DIR`
  replaces `~/.tern`.
- Command line `--mode`, `--colors` and `--size` beat the arguments of the call, which beat `tern.toml`.

### What the tables of the API leave open

| Point | Decision |
|---|---|
| `rect` is a drawing call and a type | `rect(x, y, w, h, c)` draws; `rect(x, y, w, h)` is a value (`.x .y .w .h`, `.contains(p)`, `.intersects(r)`). |
| `deg`, `rad` | `rad(d)` turns degrees into radians; `deg(r)` radians into degrees. |
| `mode="auto"`, `colors="auto"` | In a game, `auto` is `half`: two exact colors per cell on any terminal. Colors are what the terminal has. |
| Missing glyphs | `octant` → `sextant` → `quadrant` → `half`, and `braille` → `half`, only if the glyph test failed. `screen.mode` says what is used. |
| `set_mode` or `colors` before `te.run` | Kept, unless the window asks for something else. |
| `size` | `(cols, rows)`: a screen of that size in the middle of the terminal; without it, the whole terminal. A screen that does not fit cannot use `pixel`. |
| `fps=0` | No limit (60 in headless runs). |
| `update` and node `fixed_update` | Once per logic step with `dt = 1/fixed_hz`; `fixed_update` first. `draw` once per frame. |
| `te.time`, `dt`, `frame`, `fps` | Time of the logic (it stops while paused or on an error); the step in logic and the frame time in `draw`; frames from 0; measured (the configured ones headless). |
| `te.quit()`, `app.quit()` | The window closes after the current callback. Outside a window they do nothing; `app.quit()` closes the window of its own app only. |
| `te.run` inside a callback; a second run | `RuntimeError`; allowed. |
| Drawing outside `draw` | Pixels stay; text shows in the next frame. |
| `cls` | Fills the canvas and forgets the text written. Otherwise the canvas keeps the last frame (with nodes and no 3D camera it starts black). |
| Fractional coordinates | A position rounds down; a size is `floor(x + w) - floor(x)`; a radius rounds to the nearest; not a number, infinite or a negative size draws nothing. |
| `camera2d`, `clip` | The camera moves pixel drawing, not text; both stay until changed. |
| `image` | Sharp when enlarged, averaged when shrunk. With only `w` or only `h`, the shape is kept. |
| Text | A line break starts the next row. `bg=None` keeps the picture behind; `box` fills only with a `bg`. Characters are measured and drawn as in widgets (ADR 014). `text_width` of several lines is that of the widest. Text takes the color depth of the terminal. |
| `poly` points, `src` | `vec2` or 2-tuples; a `rect` or a 4-tuple. |
| `pixel_text(font=)` | `None`, or the path of a BDF font. |
| `Image.get` outside, `set` outside, a bad sprite index | Transparent; ignored; `IndexError`. `from_frame` copies pixels, not text. A loaded image becomes the script's own at its first write. |
| `te.screen` before `te.run` | From the settings or the terminal. `set_mode` clears the canvas. |
| `on_resize(fn)` | `fn(cols, rows)`, after the screen was fitted, before the steps. The first `ready` and `update` already see the real size. Forgotten when the window closes. |
| Few frames a second | The logic of a frame catches up with at most 0.25 s, or two frames of the `fps` asked for if that is more. |
| The mouse outside a screen of a fixed `size` | Not seen. A button pressed on the screen is followed outside it, held to the edge, until it is released. |
| Color constants | `BLACK WHITE RED GREEN BLUE YELLOW CYAN MAGENTA GRAY ORANGE PURPLE TRANSPARENT`, with the CSS values. |
| Color values | Immutable and hashable; `.r .g .b .a`, `.rgb`, `lerp`. A bare string is not a color. |
| Vectors | `f64`, mutable, unhashable; `==` is exact; `* /` work on each component; division by zero is `ZeroDivisionError`; `normalized()` of zero is zero; swizzles copy. `vec3()` is zero. |
| Reading a vector property | Gives a new live view: `is` between two reads is `False`, and both move the node. |
| `noise`, `fbm` | -1 to 1, the same on every system; `fbm(x, y=0, z=0, octaves=4, lacunarity=2.0, gain=0.5)`. |
| Number functions | `smoothstep(edge0, edge1, x)`; `sign` gives -1, 0 or 1; `clamp` with `low > high` is `ValueError`. |
| `quat`, `mat4` | `quat()` is the identity; `from_euler` turns in the order of `Camera3D` (Y, X, Z); `mat4.perspective(fov_y, aspect, near, far)`; `mat4 @ vec3` moves a point. |
| `axis` | Always a float; its names are actions or keys. |
| Unknown key or binding; unknown action | `ValueError`; `False`. `bind(action, [])` unbinds. |
| F2, F3 | Reserved for the console and the timings. |
| `mouse.capture(b)` | Returns `False`: `dx` and `dy` come from the movement over cells. |
| `gamepads()` | Empty, or one pad that joins them all; `rumble` does nothing. |
| `clipboard` | `set` sends OSC 52; `get` returns what the script last set. |
| `ev.type == "paste"` | On Linux, by the bracketed paste of the terminal (ADR 008). Not on Windows, where the console input is read record by record and a paste cannot be told from typing. |
| Event routing and fields | Deepest and last sibling first; `consume()` stops it, and polling is not affected; fields that do not apply are `None`. |
| `app.paused`, `node.paused` | `app.paused` stops time, timers, tasks, tweens, physics and the nodes' updates, but `input(ev)` still arrives (a game of nodes can unpause itself), drawing goes on and the `update` of `te.run` runs. A paused node's subtree gets neither updates nor input. |
| `after` | Returns a timer handle (not the `Timer` node). `every` runs at most once per step and does not drift; 0 or less is `ValueError`. |
| `spawn` | Takes a coroutine, not a function (`TypeError`). It first runs in the next step. `cancel` closes it. |
| A script error among timers | What was due and did not run, runs first in the next step. A repeating timer that fails is cancelled. |
| `tween` | Starts at the call, which checks the name and the type; reads the start value at its first step; the last step writes exactly the target. A new one on the same attribute replaces the old one, whose waiters go on; one that fails ends the same way. Eases: `linear`, and `quad cubic sine expo back elastic bounce` with `_in`, `_out`, `_in_out`. |
| When the window closes | Timers, tweens and tasks are cancelled, and the tasks closed; then `exit` runs, and what it or a `finally` started is cancelled too. |
| Node names | Without a `name`, the name of the class. |
| `add` of a node with a parent; `visible` | `ValueError`; `visible = False` hides the subtree. |
| `ready` | When the node first enters a running tree (children first); at once for `add` during play. A node taken out before its turn gets neither `ready` nor `exit`, and is ready when it next enters. |
| `ready` that adds a node whose `ready` adds one... | `RuntimeError` at 100 deep. |
| A method assigned to a node object after `add` | Called from the next step or frame: the binding tells the engine (`node::assigned`) when an attribute with the name of a virtual method is assigned, and reads all nodes again (`refresh_virtuals`) when a class changes. |
| `queue_free` | The node leaves its parent at the end of the step (`exit` runs); it goes on as a loose node while the script holds it. |
| Cameras | The last one given `current=True`, else the first in the tree; with none there is no 3D. |
| `rotation`, `quaternion` | The last one assigned wins; the other is derived. |
| `basis()`, directions, `look_at` | `basis()` is the rotation as a `mat4`; directions are in the parent's space; forward is -Z; `look_at` takes a point of the world. |
| Raycaster map | A node `GridMap(cells, walls=[colors or images], floor=, ceiling=None)`; `cells` are strings (a space or `.` is empty, digits are walls) or lists of integers; `get`, `set`, `slide(from, move, radius)`. |
| `Environment` | A node; `sky` is a color, `(top, horizon, bottom)` or six images; `fog` a dict (`color`, `start`, `end` or `density`) or `None`. |
| `voxel`, `gpu`, glTF | `NotImplementedError`; a load error. |
| Primitive shapes | `cube(s=1)`, `sphere(r=0.5, seg=24)` (3 to 512 segments), `plane(s=1)`, `cylinder(r=0.5, h=1)`. |
| Files that a model names | Read if in the project or in a place already allowed, else left out; the user is not asked about them. |
| Defaults of 3D nodes | Lights: white, energy 1, range 10, spot half-angle 30°. Billboard: 1 × 1, a square of its tint without a texture. Environment: ambient (56, 56, 64), no sky (black), no fog. |
| `Camera3D.current` | Reads what the script set. Of those set and in the running tree, the one set last is used. |
| Properties out of range | A number that is not finite is `ValueError`; `renderer` other than the four names too. |
| `GridMap` details | Cells 0 to 255; `"0"` is empty too; `get` outside the map gives 1 and `set` there is ignored; `slide` keeps the height, and a movement longer than the map is cut. |
| `fog` dict | Defaults: gray, `start` 0, `end` 100. A `density` above 0 makes it exponential. |
| Sound numbers | A volume stays in 0 to 4, a pitch in 0.01 to 100, a pan in -1 to 1; not a number is silence, 1 or the middle. |
| `debug.snapshot` | `.png`, `.txt` or `.ans`, written when the frame is composed, overlays included; with no window, at once. |
| `sound.play` with no sound device | A voice that works and is not heard. |
| `debug.draw_line3d`, `watch` | A line lasts one frame (one asked for in `update` stays until the next logic step; the raycaster draws none); `watch` keeps the last value of each name. |
| `fs.list`, `load` | Names sorted; a damaged file is `ValueError`; a missing one gives `default`. |

### Names added to the API

- `direction` of `DirectionalLight` and `SpotLight` (API.md already used it in an example): the node's forward
  as turned by its rotation, in the parent's space. Assigning it turns the node.
- `Ray`, what `screen_to_ray` returns: `.origin`, `.direction` (of length 1), `.at(t)`; it unpacks as
  `origin, direction`.
- `GridMap`, above.

## The Tern binding

`tern-bind` is the module `te`, and `tern run` runs every script with it.

| Point | Decision |
|---|---|
| A script without `te` | Behaves as before: arguments, streams, exit status, memory limit and Ctrl+C. |
| `open`, `os` | Checked against the permissions only in a project with a `tern.toml`; a script on its own reaches what its user does. |
| Vectors, `+=` and the like | Change the vector itself, so a property changed that way (`node.position += v`) moves. `q = p` then `p += v` changes both. |
| `color.rgb` | A `vec3` of 0 to 255. |
| `is_inside_tree` | A property, not a method. |
| `te.tween` | Also has `.cancel()` and `.done`. |
| Constructors of 2D nodes, bodies and widgets | As those of 3D nodes: the main thing by position, any property by name (`docs/API.md` §8 and §10). |
| Objects given to a node | A picture, sheet, sound or shape reads back as the object that was given. |
| Lists and tuples as properties | Read as new copies: `items.append(...)` on what was read changes nothing. |
| `body_entered`, `body_exited`, `finished`, `timeout` | Class attributes that are signals, one per object, as a `te.Signal()` written in a class body. |
| Functions of widgets as methods | A method called `on_click` (or another of the widget's) of a class of the script is what the widget calls; a class with an `__init__` of its own must call `super().__init__()`. |
| `te.ui` | An object, so that assigning `ui.theme` reaches the engine. It is entered in `sys.modules`, so that `import te.ui` and `from te.ui import Button` work. |
| `te.Timer` and `te.after` | Both are called `Timer`: the node, and the handle of `te.after` with `.cancel()`. |
| Memory limit | The pixels of images, the arrays of meshes, the samples of sounds and the cells of grid maps count, a shared file once. What a node, a material or a sprite sheet uses stays, and counts, while it uses it. |
| Reading back a picture, mesh or material | `material`, `texture`, `mesh` and the pictures of `sky` give the object that was assigned, not a copy. |

## Not built yet

Networking, the web (`te.web.open`; `ui.WebView` works) and video answer `NotImplementedError` in Tern.
`tern repl` does not have `te`. The permission question is only asked before the
window opens (with it open the access is refused), and network access is not asked about at all. The `voxel`
and `gpu` renderers and glTF do not exist, and `rumble` does nothing.

## Consequences

- A binding is thin: it wraps its object references, implements `ScriptHost` and converts values.
- `te-scene`, `te-term`, `te-input` and `te-3d` got a few public functions for this: composing a screen,
  taking timers out of the scheduler, asking for a full repaint, reading gamepads, and a filter for the files
  that a model names.
- The watchdog is a deadline that the binding sets around each call into its language and checks from its
  interrupt hook.
