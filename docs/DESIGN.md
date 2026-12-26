# Design

What Terminal Engine is meant to be and how it is built. Much of it exists; some of it is still a plan, and
each part below says which is which. The order in which the rest arrives is in the [roadmap](../ROADMAP.md),
the contracts are [API.md](API.md) and [LANGUAGE.md](LANGUAGE.md), and the decisions taken along the way are in
[decisions/](decisions/).

## 0. Vision

An engine that turns any terminal into a full platform:

- **3D and 2D games** rendered inside the console.
- **Browsing websites** (a light mode of its own and a full mode with Chromium or Edge).
- **Viewing images, 3D models and video**, and playing audio.
- **Building terminal applications** with an interface (menus, forms, editors, panels).
- **Programming all of it in its own language, Tern** (`.tern` files). It reads like Python, and the same API
  is meant to be usable from real Python.

Today the engine draws pictures, 2D and 3D, plays sound and has widgets, all usable from Rust, and has the
light browser (`tern web`), a full one that drives Edge or Chrome (`tern web --full`), and plays video and sound
files (`tern view`); Tern runs as a language on its own. The API that joins the engine and Tern is built in
Rust (`te-api`, ADR 017): Tern scripts use it as `import te`, and so does Python with a package built from the
source. Networking is not built.

### Beyond ASCII

ASCII is only one of the output modes. The engine **always draws in pixels**, and an *encoder* translates
those pixels into whatever the terminal is able to show:

| Mode | Pixels per cell | What it uses | Quality |
|---|---|---|---|
| `ascii` | 1×1 | character ramp ` .:-=+*#%@` | retro |
| `half` | 1×2 | `▀ ▄ █` + background and text color | good, **default mode** |
| `quadrant` | 2×2 | `▖▗▘▝▚▞▙▛▜▟` | better |
| `sextant` | 2×3 | Unicode 13 "Symbols for Legacy Computing" (U+1FB00–1FB3B) | very good |
| `braille` | 2×4 | `⠁…⣿` (U+2800–28FF), one color per cell | fine detail, monochrome per cell |
| `octant` | 2×4 | Unicode 16 (U+1CD00–1CDE5) | the best in text, depends on the font |
| `mosaic` | 8×8 analyzed | picks the glyph and two colors with the least error (like *chafa*) | the best without graphics |
| `pixel` | real pixels | Sixel, Kitty graphics protocol, iTerm2 | real image |

Color is 24-bit, with reduction to 256, 16 or monochrome, and **dithering** (Bayer and Floyd–Steinberg) for
limited terminals. The engine detects what the terminal supports (`tern doctor`) and picks a mode, and any
mode can be forced.

## 1. Names

The engine is **Terminal Engine**. The language is **Tern** and its extension is **`.tern`**. The name comes
from TERminal ENgine: short, easy to say, and also a bird.

- Command line: `tern`.
- Engine module inside the language and in Python: `te` (`import te`).
- Python package (not published yet): `terminal-engine`, imported as `te`.
- Project manifest: `tern.toml`. Distributable package: `.ternpak` (a zip).

## 2. Architecture decisions

| Decision | Choice | Reason |
|---|---|---|
| Core language | **Rust** (edition 2024) | Speed for software 3D, safe multithreading, good cross-platform terminal libraries and a single binary. |
| Terminal | `crossterm`, and the console API on Windows | Windows and Unix. Games need real key presses and releases (ADR 003). |
| Math | `glam`, with `libm` | Fast vectors and matrices, with the same results on every system (ADR 006). |
| Parallelism | `rayon` | Tiled rasterization and encoding. |
| Layout | `taffy` | Flexbox and grid of the widgets. The browser lays pages out in cells with its own code (ADR 015). |
| Scripting language | **Tern, our own**, with a bytecode VM in Rust | Python syntax and no dependency on CPython. Meant to be integrated into the engine, with coroutines for games and permissions (planned). |
| Python compatibility | The same `te` API exposed to Python with PyO3 | A script that only uses the common syntax works in Tern **and** in CPython. |
| Scene model | A **node tree** like Godot's (`Node`, `Node2D`, `Node3D`…) plus an immediate API like PICO-8's (planned) | The tree is good for large projects and immediate mode for 20-line scripts. |
| Vectors in scripts | **Mutable objects with reference semantics** (like `pygame.Vector2`) | `self.position.x += 1` works the same in Tern and in Python. |
| Identifiers | API, configuration and exception names **in English** | What you know from Python applies directly. |
| Logs | File `logs/tern.log` (`tracing`) | **Never** to standard output: that is the screen. |

## 3. Repository layout

```
docs/             this file, the API, the language, development notes
  decisions/      design decisions (ADR)
engine/           Cargo workspace
  crates/
    te-core       shared types: color, cell grid, input events, clock, event log
    tern-plugin   loads native plugins through the C interface of include/tern_plugin.h
    te-pak        .ternpak files, standalone programs and reading a packed game's files
    te-term       terminal backend, capabilities, frame diff, output
    te-gfx        pixel framebuffer, 2D drawing, images, encoders, dithering
    te-3d         software 3D renderer and raycaster
    te-input      keyboard, mouse, gamepad, action map
    te-audio      sound, music, simple synthesis
    te-assets     asset loading, virtual file system, hot reload
    te-scene      game loop, node tree, signals, coroutines
    te-physics    collisions, raycasts, character controller
    te-ui         widgets and layout
    te-net        networking (empty)
    te-web        light browser
    te-chrome     full browser: Edge or Chrome over the DevTools protocol
    te-media      video and audio with ffmpeg
    te-api        facade: the public API in neutral Rust types
    tern-lang     the Tern language: lexer, parser, compiler, VM, GC (no engine dependencies)
    tern-bind     exposes te-api to Tern, as the module te
    te-py         exposes te-api to Python: the package `te`
    tern-cli      the `tern` command
    tern-lsp      language server
    te-examples   builds the examples
examples/         Tern and Rust examples, and the sample models and sounds
tests/lang/       Tern scripts with expected output, most of them compared with CPython
tests/golden/     reference pictures and text grids
tests/conformance/  the same programs in Tern and in Python
tools/            the VS Code extension
scripts/          project checks, sample generators and the README pictures
assets/           the original artwork of the logo
```

`te-pak` is under all that reads files of a game, the language included.

**Dependency rule**: `tern-lang` depends on nothing from the engine; `te-api` knows no scripting language;
`tern-bind` and `te-py` are thin layers over `te-api`. The language and the engine can then be developed
independently.

The planned shape, once the facade and the bindings exist:

```
tern-cli ─┬─ tern-bind ─┬─ te-api ─┬─ te-scene ─┬─ te-3d ─── te-gfx ─── te-core
          │             │          │            ├─ te-physics
          │             └ tern-lang│            ├─ te-audio
          ├─ te-py ─────────── te-api           └─ te-input
          └─ tern-lsp ─ tern-lang  ├─ te-ui ──── taffy
                                   ├─ te-assets
                                   ├─ te-web, te-media, te-net
                                   └─ te-term ─── te-core
```

Today `tern-cli` uses `te-term`, `te-gfx`, `te-3d`, `te-web`, `te-chrome`, `tern-lang` and `tern-lsp` directly, and the Rust
examples use the engine crates directly. `te-web` uses `te-ui` to be the contents of its web views; `te-ui` does
not depend on it.

## 4. Frame pipeline

```
 input ─► update (fixed, 60 Hz) ─► nodes / physics / coroutines
                                       │
                                       ▼
 draw layers (z order)
   1. 3D world  ──► RGBA framebuffer + depth (in pixels of the mode)
   2. 2D/sprites ─► same framebuffer
   3. encoder (half/sextant/mosaic/…) ─► cell grid {glyph, fg, bg, attributes}
   4. text/UI layer ─► composed on top of the grid (truly sharp text)
                                       │
                                       ▼
 diff against the previous frame ─► minimal ANSI sequences
   wrapped in synchronized output (CSI ?2026h … CSI ?2026l)
                                       │
                                       ▼
 writer thread ─► standard output
```

- **Loop**: fixed step for logic (60 Hz by default, with an accumulator) and variable-rate drawing, capped at
  the configured frame rate. If the terminal cannot keep up, drawn frames are skipped, not logic steps.
- **Resolution**: the terminal's columns × rows multiplied by the pixels per cell of the mode, recalculated on
  resize.
- **Aspect**: cells are not square (about 1:2). The engine computes the pixel aspect ratio from the mode and
  the cell size, and the 3D camera compensates for it so that a sphere comes out round.
- **Diff**: only the cells that change are rewritten, grouped into runs, without needless cursor moves or color
  codes.
- **Writer thread**: while one frame is being written the next one is computed.
- **Sharp text**: the interface and labels are real characters over the image, not pixels. Bitmap fonts draw
  large lettering into the picture.

## 5. Subsystems

### 5.1 te-term: the terminal

Built.

- A `Backend` trait with two implementations: `CrosstermBackend`, the real terminal, and `HeadlessBackend`, an
  in-memory screen for tests, automatic checks and looking at results without a terminal.
- **Capability detection**: color depth, synchronized output, the Kitty keyboard protocol, Sixel, Kitty and
  iTerm2 pictures and the cell size, from environment variables and by asking the terminal (ADR 001, 002, 011).
- **Glyph test**: `tern doctor` shows patterns of quadrants, sextants, braille and octants and asks which look
  right. The answer is saved in `~/.tern/caps.toml`, because it depends on the font, not on the terminal.
- Alternate screen, raw mode, hidden cursor, UTF-8. **Panic and Ctrl+C hooks always restore the terminal**;
  on Linux also signals, `abort` and `exit` (ADR 008).
- Events: resize, focus and paste.

Expected terminal support (what `tern doctor` says at run time is what counts, and most of this table has not
been confirmed in those terminals yet):

| Terminal | 24-bit | Real pictures | Key releases | Notes |
|---|---|---|---|---|
| Windows Terminal | yes | Sixel (1.22 or newer) | yes (console API) | main target |
| conhost (classic console) | yes (Windows 10+) | no | yes | slower |
| VS Code (xterm.js) | yes | Sixel if enabled | limited | |
| WezTerm, Kitty, Ghostty | yes | Kitty, iTerm2 or Sixel | Kitty protocol | |
| Alacritty | yes | no | Kitty protocol | |

### 5.2 te-gfx: 2D graphics and encoders

Built.

- An RGBA framebuffer with lines (also antialiased), rectangles, circles, ellipses, triangles, polygons,
  alpha blits, sprites and sprite sheets, nine-slice, bitmap text (a built-in font and loadable BDF fonts).
- Images: PNG (also animated), JPEG, GIF (also animated), BMP and WebP.
- **Encoders**, one per mode of the table in §0. `mosaic` picks for each cell the glyph and the two colors
  with the least error. Colors are compared in OKLab, which is closer to what the eye sees.
- Dithering: none, Bayer 4×4 and 8×8, and Floyd–Steinberg (only for still pictures, because it flickers in
  animation).
- Palettes: 24-bit, xterm-256, the 16 ANSI colors, monochrome and custom ones (PICO-8 and Game Boy included).
- Real pictures: our own Sixel encoder, and Kitty and iTerm2. How pictures and text share the screen: ADR 011.

### 5.3 te-3d: software 3D renderer

Built, except where noted.

- Right-handed, Y up, column vectors.
- Model, world, view and clip space, clipping against the near plane, back-face culling, rasterization with
  edge functions and the top-left rule, perspective-correct interpolation, depth test and shading.
- Shading: unlit, flat, Gouraud and Phong. Ambient, directional, point and spot lights. Fog, emissive
  materials, textures with nearest or bilinear sampling, wrapping and mipmaps.
- Wireframe, billboards, sky and 3D lines. Triangles are binned into tiles drawn in parallel, with frustum
  culling by bounding spheres. The same picture comes out on one thread or many, and on Windows and Linux.
- OBJ and MTL, with our own reader (ADR 006).
- A **raycaster** in the style of Wolfenstein 3D for grid maps, with the same camera.
- Planned: particles, glTF 2.0 (skeletal animation later), and optionally a voxel renderer and a GPU renderer
  (`wgpu`) that draws off screen and passes the result to the same encoders.

### 5.4 te-input: input

Built.

- Per-key state: held, pressed in this frame and released. On Windows the console gives real presses and
  releases (ADR 003). Elsewhere the Kitty keyboard protocol is used if the terminal has it; if not, "held" is
  emulated from auto-repeat with a timeout.
- Mouse buttons, wheel, motion and position.
- Gamepads (`gilrs`).
- An action map: names bound to keys and pad buttons, axes, stackable contexts and remapping that can be saved.

### 5.5 te-audio: sound

Built. Sound effects, streamed music, volume per bus (master, music, effects), pitch, looping, panning by the
position of a listener, and chiptune synthesis (`beep`, square, saw, triangle and noise waves with an
envelope). The design is in ADR 009.

### 5.6 te-assets: assets

Built in part.

- A virtual file system: the project folder, mounted `.ternpak` archives and `res://` for built-in files.
- A cache of shared assets.
- **Hot reload** of pictures, sounds and 3D models when their files change. Tern scripts are reloaded too, by
  the binding, which keeps the state of the game (ADR 019).

### 5.7 te-scene: node tree and loop

Built. Scripts reach the loop, the nodes of 2D and 3D and coroutines through `te`.

- Nodes in an arena with generational identifiers, so that no script can hold a dangling one.
- Node types: `Node2D`, `Node3D`, `Camera2D`, `Camera3D`, `Sprite`, `AnimatedSprite`, `Label`, `MeshInstance`,
  lights, `Billboard`, `Particles`, `TileMap`, `Body`, `Area`, `AudioSource` and `Timer`.
- Lifecycle: `ready`, `update`, `fixed_update`, `draw`, `input` and `exit`. Signals as in Godot.
- **Coroutines**: the scheduler of the engine runs them and wakes them by time, by frame or by signal, without
  `asyncio`.
- Groups, lookup by path (`find("Player/Weapon")`) and pausing by subtree. Details in ADR 013.
- Planned: tweens, a 3D grid map, and later a `.tscene` data format written by an editor.

### 5.8 te-physics: collisions

Built (ADR 013): boxes, circles, spheres, capsules, ramps and tile maps, rays, overlap queries, collision
layers and masks, and a character controller with slopes and steps (`move_and_slide`). Not there: forces and
pushing between bodies, rotated boxes, mesh colliders, moving platforms that carry their rider. `rapier` may
come later behind the same API.

### 5.9 te-ui: interface

Built. Scripts reach it as `te.ui`.

- Retained widgets: panels, boxes and grids, labels, buttons, text fields (one line and several), checkboxes,
  sliders, lists, tables, tabs, scroll views, images, progress bars, dialogs and menus. `WebView` shows the
  light browser of §5.10, or anything else that implements `te_ui::WebSurface`.
- Layout in cells with `taffy`. Wide characters (CJK, most emoji) take two cells.
- Focus and keyboard navigation, mouse and shortcuts.
- Themes: colors, borders and shadows. How it behaves is in ADR 014.

### 5.10 te-web: browser

**Light mode**, built (`tern web`, and `WebView` from Rust), without external programs: `ureq` and `rustls`
for the network with cookies and a cache, `html5ever` for HTML, a subset of CSS with our own cascade and layout
in cells, images drawn with characters (or on the whole screen with real pixels), numbered links, forms, tabs,
history, bookmarks, find in page and a reader mode. No JavaScript. Everything a server sends is untrusted:
it is bounded in size and time, a public page cannot by itself make the browser reach the local machine or
network (ADR 015 says how far that goes, with a proxy above all), and certificates are always verified. How
it behaves is in ADR 015.

**Full mode**, built (`tern web --full`, crate `te-chrome`, from the command line only): starts Edge or Chrome
without a window and controls it through the Chrome DevTools Protocol, over two private pipes. Its screencast
frames are shown as real pictures or go through the encoders, with the page's words written over them as
characters; mouse and keyboard are forwarded; there are tabs, an address bar, back and forward. It uses a new
temporary profile each time, so that the user's own is not touched. A full browser reaches the local network,
as any browser does. How it behaves is in ADR 023.

### 5.11 te-media: video and audio

Built ([ADR 020](decisions/020-multimedia.md)). `ffmpeg` as an external program, if installed, decodes video to
raw frames at the size drawn and audio to PCM for `te-audio`; the player follows the audio and drops late
frames. Without it, WAV, OGG Vorbis, MP3 and FLAC files still play through `te-audio`. `tern view` is the
player, and scripts have `te.media.Video`.

### 5.12 te-net: networking

Planned: asynchronous HTTP for scripts, WebSocket, TCP and UDP, and multiplayer with an authoritative server
(`tern serve`) that synchronizes the properties of replicated nodes.

### 5.13 te-api, tern-bind and te-py: one API, two languages

[API.md](API.md) is the contract they follow. `te-api` exists in part
([ADR 017](decisions/017-engine-api.md)), and `tern-bind` over it, and `te-py`
([ADR 022](decisions/022-python-package.md)).

- `te-api` defines the whole public API with neutral Rust types (handles, vectors, enums).
- `tern-bind` exposes it as the `te` module of Tern.
- `te-py` exposes it as the Python module `te` (PyO3, built with `maturin`).
- Type stubs of the package are generated for completion and type checks in Python.
- A **conformance suite** runs each script in Tern and in CPython with `te-py`, without a terminal, and both
  must produce the same text and the same screens.

### 5.14 Security and permissions

Scripts may come from other people, so access is granted by capability, declared in `tern.toml`:

```toml
[permissions]
network = false            # HTTP, WebSocket, browser
local_network = false      # addresses of this computer and the local network given by the program
files   = ["./data"]       # paths with read and write access; everything else is denied
browser = false            # start Chromium or Edge
process = false            # run programs (ffmpeg is handled separately)
native_plugins = false
```

A script that asks for a file it was not given gets a question that can be accepted once or always. A watchdog
interrupts a callback that takes too long and shows the traceback instead of hanging the terminal. `files`
must also cover what a model names: `Mesh.load` follows absolute paths and `..` in its material and texture
names (it refuses network paths, ADR 006).

What is checked today: `files`, in a project with a `tern.toml` and in a built game; `network` and
`local_network`, for the web view; and `native_plugins`, with a yes of the user for each file. `browser` and
`process` are read, and nothing a script can do needs them yet. **A script with no `tern.toml` can read and write
whatever you can: run only scripts you trust.**

### 5.15 Tools

- Built: `tern doctor`, `view`, `run` (also without a terminal, with snapshots), `new`, `build` (a `.ternpak`
  and a standalone program, ADR 025), `add`, `remove` (packages, ADR 026), `repl`, `web` (also `--full`),
  `check`, `fmt`, `doc` and `lsp` (diagnostics, completion, hover, go to definition and formatting), and the VS Code
  extension with its grammar.
  `home` opens Tern Home (ADR 028).
- Planned: `test` and `serve`.
- `--snapshot` (in `tern view`, `tern web` and the examples) saves the screen as a PNG, with block characters drawn by
  their shape and text in a built-in bitmap font (ADR 004).
- The F3 overlay shows frame rate, time per stage and bytes per frame.
- An error screen pauses the game, shows the traceback and continues when the file is saved (ADR 019).

### 5.16 Extensibility

1. **Tern scripts** and packages (`tern add <git-url>`, [ADR 026](decisions/026-packages.md)).
2. **Python** with the same API, and with it the whole Python ecosystem.
3. **Native plugins** with a C ABI (`tern_plugin_init`), off unless permitted. Built for Tern scripts:
   [ADR 027](decisions/027-native-plugins.md).
4. **The engine as a Rust library** (`te-api`).
5. **Tern Home**: a desktop in the terminal, written in Tern, with a launcher, browser, file explorer, viewer,
   music player, code editor and game library.

## 6. Performance targets

| Scenario | Target (release build, Windows Terminal) |
|---|---|
| Full screen of 200×60 cells, full-color noise | ≥ 60 fps without flicker |
| 3D scene of 20,000 textured triangles, 240×136 pixels (`half`) | ≥ 60 fps |
| Raycaster at 320×180 pixels | ≥ 60 fps |
| `mosaic` encoder at 200×60 cells | ≤ 4 ms |
| Diff of a typical game frame | ≤ 1 ms and < 60 KB written |
| Tern: recursive `fib(30)` | < 1.5 s; in the long run, close to CPython |
| `tern run`, start to first frame | < 150 ms |

`scripts/bench.ps1` measures the encoder, the 3D renderer and `fib(30)` in release. Where they stand: those
three are met. A full-screen 3D camera in motion writes 65 to 100 KB per frame, above the target. The noise
screen has not been confirmed free of flicker at 200×60 in Windows Terminal. The start-up time waits for
games written in Tern.

## 7. Testing strategy

- **Unit and integration tests** in each crate (`cargo test`).
- **Reference pictures and grids** in `tests/golden/`: encoders, renderer and widgets. They are compared
  exactly, so drawing code must be deterministic.
- **Language**: scripts in `tests/lang/`. Those in `compat/` must print exactly the same in `tern` and in
  CPython 3.14 (`scripts/diff_python.ps1`); those in `tern_only/` and `traceback/` have expected output.
- **Conformance** of Tern and Python through `te` (`tests/conformance/run.py`, §5.13).
- **Without a terminal**: every example runs 120 frames headless in `scripts/check.ps1` and `scripts/check.sh`.
- Both check scripts also run formatting and Clippy with warnings as errors.

## 8. Risks and mitigations

| Risk | Mitigation |
|---|---|
| The terminal cannot keep up with large frames | Diff, synchronized output, writer thread, a visible bytes metric and a lower mode. |
| The font has no sextants or octants | The `tern doctor` glyph test and a fallback to `quadrant` or `half`. |
| No key releases outside Windows | The Kitty keyboard protocol, and emulation where there is none. |
| The language grows out of control | [LANGUAGE.md](LANGUAGE.md) is closed: nothing is added without a decision record. |
| Tern drifts away from Python | Differential tests against CPython. |
| The full browser mode depends on Edge or Chrome | The light mode always works. |
| Sixel on every frame is heavy | Real pixels for viewers and menus; character modes for fast games. |

## 9. Glossary

- **Cell**: one character position of the terminal (column, row).
- **Encoder**: converts pixels into cells (glyph and colors).
- **Glyph**: the character drawn (`▀`, `⣿`, `A`…).
- **Headless**: running without a real terminal, into memory.
- **SGR**: the ANSI sequence that changes color or attributes.
- **CDP**: Chrome DevTools Protocol.
- **ADR**: architecture decision record.
