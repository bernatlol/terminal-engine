# Roadmap

Where Terminal Engine stands and where it is going. There is no release yet. The design behind each item is in
[docs/DESIGN.md](docs/DESIGN.md).

## Works today

- **The terminal**: detection of what it can show, `tern doctor`, fast redrawing of only what changed, and the
  terminal given back as it was.
- **2D graphics**: seven character modes, dithering and reduced palettes, `tern view` for pictures and
  animated GIFs and PNGs.
- **Input and game loop**: held keys, mouse, a fixed-step loop and a performance overlay.
- **Tern, the language core**: functions, classes, exceptions, generators, `async`/`await`, `with` and the
  basic types, run with `tern run` and compared against CPython 3.14, with fast attribute and method lookups.
- **Tern modules and standard library**: `import` of files and packages, the modules listed in
  [docs/LANGUAGE.md](docs/LANGUAGE.md) behaving like CPython's, `tern repl`, stopping a script with Ctrl+C
  and a memory limit.
- **Embedding Tern in Rust**: a program can load scripts, call into them, give them its own classes and
  interrupt them. The engine uses it for its `te` module.

## Built, still being finished

These work and pass the automated tests, but are not complete or have not been tried by hand on Windows.

- **3D**: software renderer, raycaster, OBJ models. Missing: particles and glTF.
- **Sound and assets**: effects, music, synthesis, hot reload of pictures, sounds and 3D models.
- **Real pictures**: Sixel, Kitty and iTerm2. Tried on Linux only.
- **Node tree and physics**: from Rust and from Tern. Missing: pushing between bodies, platforms that carry
  their rider.
- **Widgets**: from Rust and from Tern.
- **The engine's API**: the loop behind `te.run` (also headless, with snapshots), input, time and coroutines,
  the node tree with its 2D and 3D nodes, physics, widgets, 2D drawing, images, text, math, sound, files with
  permissions and saving, and the debugging tools. Tern scripts use it as `import te` and run with `tern run`,
  also without a terminal with `--headless` and `--snapshot` ([ADR 017](docs/decisions/017-engine-api.md)).
- **Reload on save**: saving a file of a running Tern game, or a module of it, applies the change and keeps
  the game's state; a mistake shows the error screen until the next save. What it does not keep or apply is
  listed in [ADR 019](docs/decisions/019-hot-reload.md#consequences).
- **Projects and examples in Tern**: `tern new` with templates for a 2D game, a 3D scene and a program with a
  list, and pong, snake, breakout, a ghost maze, a spinning cube, a picture viewer, a platformer, a
  first-person shooter, a game with an options menu and a notes app in `examples/tern/`.
- **Standalone builds**: `tern build` makes a `.ternpak` and a single program of a Tern game, which runs
  copied alone into an empty folder with no `tern` installed
  ([ADR 025](docs/decisions/025-standalone-builds.md)). Tried on Linux; not yet by hand on Windows.
- **Packages**: `tern add <git-url>` and `tern remove` put Tern code from a git repository in a project's
  `packages/`, locked to a commit and a digest of its files in `tern.lock`
  ([ADR 026](docs/decisions/026-packages.md)). Tried on Linux, with test repositories over ssh and a local
  https server; not yet by hand on Windows or with a hosting service. It needs git.
- **Light web browser**: `tern web`, and the web view of the widgets from Rust. Pages with their text, links,
  tables, forms and pictures; tabs, history, bookmarks, find and a reader mode. No JavaScript, no downloads or
  file uploads, and real pictures only one at a time on the whole screen.
- **Full web browser**: `tern web --full` drives Edge, Chrome or Chromium: pages with their scripts and
  videos, clicking, typing, tabs, back and forward, from a new empty profile each time
  ([ADR 023](docs/decisions/023-full-browser.md)). Its automated tests pass on Linux and Windows; not yet tried by
  hand on Windows. Missing: find, bookmarks, uploads, and opening it from a script.
- **Video and sound files**: `tern view` plays them with pause, seek, speed and volume, `te.media.Video`
  in Tern, and a music player in `examples/tern/music/`. Videos need `ffmpeg`
  ([ADR 020](docs/decisions/020-multimedia.md)).
- **Tools for Tern**: `tern check`, `tern fmt`, `tern doc`, the language server, the VS Code extension and,
  on Windows, running `.tern` files with a double click.
- **Tern Home**: `tern home`, a desktop in the terminal written in Tern: the games and apps, a file
  explorer, the user's projects, the viewers, the browser, the music player and an editor, all opened and
  closed from it ([ADR 028](docs/decisions/028-tern-home.md)). The editor has no syntax highlighting or line
  numbers.

## Later

- The Python package on PyPI, with wheels for each system (today it is built from the source: see
  [DEVELOPMENT.md](docs/DEVELOPMENT.md#the-python-package)).
- Networking and multiplayer.
- More permissions for scripts. No registry of packages is planned.

Possible after that, in no order: a GPU renderer, a voxel renderer, skeletal animation, JavaScript in the
light browser, a visual scene editor, a debugger for Tern, the engine in a web page, and importing Scratch
projects.

## Known limits

- Made for Windows, with automated tests on Windows and Linux. The newer parts (3D and the model viewer,
  sound, video, widgets, the platformer and the shooter, real pictures, the web browser, `tern check`, the VS
  Code extension, the double click on `.tern` files, the examples written in Tern, reload on save and Tern
  Home) have not been tried by hand on Windows yet: reports are welcome.
- Most terminals on Linux do not say when a key is let go: there a tapped key counts as held for about half a
  second (and a second tap in that time is not noticed), which makes the paddles of pong and breakout move in
  long steps.
- On Windows, text pasted into a program arrives as typed keys: a Tab in it moves between widgets and a line
  break sends a text field.
- On Linux, what is typed while a paste is still arriving is part of the paste. If its end never arrives, the
  keys are not acted on any more, Ctrl+C among them: the program goes on running, and closing the terminal or
  `kill` ends it.
- Videos, and sounds other than WAV, OGG Vorbis, MP3 and FLAC, need `ffmpeg` installed and on the `PATH`.
  Without it a faster speed also raises the tone.
- Seeking in MPEG and OGG videos takes a moment, and shows a wrong picture for a while in the rare file whose
  complete pictures are more than 20 s apart.
- Windows cuts a name with `& = , ;` and no spaces into pieces when it is dropped on `Music player.bat` (and
  other launchers): rename the file, or drag the folder it is in.
- The light web browser shows pages that need JavaScript only as far as they go without it, and its layout is
  approximate: it is made to read pages, not to look like them.
- In the full browser drawn with characters, the words are written over the picture of the page where they are:
  narrow columns and boxes over other text can come out mixed. Some sites may refuse a browser without a
  window.
- macOS has not been tried at all.
- A built game has no icon of its own and is not signed, so a system may warn whoever downloads it. On Linux it
  needs a system as new as the one it was built on, with the ALSA and udev libraries, and `chmod +x` after a
  download. Two games of the same name share their saves and files.
- Flicker in large windows is still to be checked, and a slow terminal may stutter in full-screen 3D.
- In a window 80 columns wide, the help line of the Rust examples `cube`, `walk`, `maze` and `noise` is cut
  short.
- Some drawing modes need a font that has their characters.
- Permissions for Tern scripts are only partly there: in a project with a `tern.toml` the files a script uses
  are checked, but a script on its own can read and write whatever you can. Run only scripts you trust.
- A native plugin has no limits at all once you allow it, and built games cannot carry one.
- A package has no permissions of its own: its code may do whatever your project may, and there is no sandbox
  between it and the rest of the program. Its `tern.lock` is no signature. A package brings no packages of its
  own.
- Tern files are UTF-8 text only (there is no `bytes`), and `re` has no backreferences or lookaround.
- Tern differs from Python in a few places: integers are 64-bit, tracebacks have no `^^^^` marker lines, and
  there are no asynchronous generators. The details are in [docs/LANGUAGE.md](docs/LANGUAGE.md) and
  [docs/decisions/](docs/decisions/).
