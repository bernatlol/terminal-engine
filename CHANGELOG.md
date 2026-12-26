# Changes

What is new in Terminal Engine. There is no release yet: the version is 0.0.1 and it can change a lot from
one day to the next.

## Not released yet · December 2026

- **Native plugins.** A Tern script can call a library written in C, or any language that makes one, that is in
  the `plugins` folder of its project: `te_tern.load_plugin("name")`. A plugin can do anything you can, so the
  project must declare `native_plugins` and you are asked about each file, by its SHA-256, before it is loaded;
  a yes is typed with digits that the question shows, and a file that changed is asked about again. Built games and the Python package have none.
  A plugin may have any license ([NOTICE.md](NOTICE.md)). See
  `examples/plugin` and [ADR 027](docs/decisions/027-native-plugins.md).
- **Safer permission questions.** A program could hide the question about a file (with colors or effects it
  left on), or have you type its answer before it was there. Now the terminal is put back and the screen
  scrolled before the question, what was typed before it shows does not count (it takes a second before
  `Allow?` appears, and about ten in a terminal that does not say when the question is on its screen), and
  in terminals where that cannot be done, such as mintty (the window of Git Bash), nothing is asked: use
  Windows Terminal or `--allow`. Control characters in a `tern.toml` no longer reach the terminal through
  what `tern` says about the file. Ctrl+C at a question stops the program: no `except` or `finally` of a
  Tern script runs.
- **Tern Home.** `tern home` (and `play\Terminal Engine.bat`, which now opens it) is a desktop inside the
  terminal, written in Tern: the example games and apps, a file explorer, your own projects, the picture,
  video and model viewers, the web browser, the music player and a small editor that keeps a file as it was
  where you did not edit it and never leaves it half written. Close anything and you are back where you
  were. The terminal diagnostic is one of its apps. `tern run --allow read=PATH` allows reading only, and a
  `ui.TextArea` with `tab_indents = True` indents with Tab, as the editor of Home does.
- **Games in Tern.** `import te` gives a script the engine: drawing, text, images, sprites, keys and mouse,
  timers and coroutines, a node tree, 3D, sound, files and saving. `tern run game.tern` opens the window, and
  `--headless --snapshot out` runs it without a terminal and writes what it would show. Scripts have the 2D
  nodes, tile maps, physics and the widgets of `te.ui` too.
- **Hand your game to anyone.** `tern build my-game` makes one program that is the whole game: it runs from
  an empty folder with no `tern` installed, reads its pictures, sounds, models and scripts from inside itself,
  writes only in a folder of its own and asks before it touches anything else. It also makes a `.ternpak`,
  which `tern run` plays. A Windows game needs nothing installed; a Linux one needs the glibc of the system
  `tern` was built on or a newer one, `libasound.so.2` and `libudev.so.1`. `tern new` gives each project an
  `id`, which keeps its saves apart from those of another game of the same name.
- **Packages.** `tern add <git-url>` puts Tern code from a git repository in your project's `packages/`, and
  `tern remove` takes it out. `tern.lock` records the commit and what the files are, and the program does not
  start with a package that was changed. Nothing of a package runs when it is added; when your program imports
  it, it may do whatever your program may (at `tern repl`, whatever you can). It needs git. There is no
  registry.
- **`import` looks in `packages/` last**, after the standard library and `te`, so that nothing there takes
  their place. A module of yours in `packages/` with the name of a standard one no longer replaces it.
- **Reload on save.** Edit a game while it runs: the new code and the new values apply when you save, and the
  score, the positions and the rest of the game stay. A mistake shows on screen until you save it right.
  3D models are loaded again when their files change.
- **The same API from Python.** A package built from the source gives CPython 3.10 or later `import te`:
  `python game.py` opens the window, `python -m te run` takes the options of `tern run`, and each example has
  its `main.py`. A test runs the same programs in Tern and in Python and compares every picture.
- **`tern new`** makes a project to start from: a 2D game, a 3D scene or a program with a list.
- **Eleven examples written in Tern**, each with its launcher in `play`: pong, snake, breakout, a ghost maze in
  3D, a spinning cube, a picture viewer, a platformer, a first-person shooter, a game with an options menu, a
  notes app that saves by itself and a music player.
- **Video and music.** `tern view` plays videos and sound files, with pause, seek, speed and volume, and
  keeps sound and picture together. Videos need `ffmpeg`; WAV, OGG, MP3 and FLAC do not. Tern has
  `te.media.Video`, which says where it is and when it ends, and there is a music player written in Tern
  (`play\Music player.bat`). `tern view` also moves animated PNGs.
- **A full web browser.** `tern web --full` (or `play\Full web browser.bat`) shows Edge or Chrome inside the
  terminal: sites with JavaScript and videos, with clicks, typing, tabs and an address bar, with a
  profile of its own that is deleted afterwards.
- **A light web browser.** `tern web` (or `play\Web browser.bat`) reads web pages in the terminal: links
  you choose by number, forms, pictures, tabs, history, bookmarks, find and a reader mode, with no
  JavaScript. Programs written in Rust can put it inside their menus.
- **Pictures in the terminal.** `tern view` opens PNG, JPEG, GIF (also animated), BMP and WebP files in seven
  drawing modes.
- **3D.** OBJ models with textures in `tern view`, a spinning cube, a walk through a hall and a maze.
- **Real pictures.** Terminals with Sixel, Kitty or iTerm2 pictures show pixels instead of characters: in
  `tern view`, and with key 8 in the cube, the walk and the maze.
- **Nodes and physics.** A platformer and a small 3D shooter, written in Rust.
- **A small game loop** with keyboard and mouse, and the square that walks where you click.
- **Sound.** Music, effects and beeps, and pictures and sounds that change in a running program when their
  files change.
- **Menus and buttons.** A notes editor and a small game with an options menu, written in Rust.
- **Tern, first steps.** `tern run` runs scripts with functions, classes, exceptions, generators,
  `async`/`await` and the basic types.
- **Tern modules and standard library.** `import` of your own files and packages, and `math`, `random`,
  `json`, `re`, `collections`, `itertools`, `dataclasses`, `os` and others as in Python. `tern repl` is a
  prompt with history and completion, Ctrl+C stops a script that loops, and its memory is limited.
  Text sent by somebody else cannot be chosen to slow down a dictionary or a set: as in Python, the order
  of a set of strings differs from run to run, but not in headless test runs without the network.
- **Tools for Tern.** `tern check` finds mistakes without running a script, `tern fmt` tidies files without
  touching what they say, `tern doc` explains every name of `te`, `tern lsp` serves editors (errors,
  completion, hover, go to definition, formatting), and there is a VS Code extension. On Windows,
  `.tern` files can be set to run on a double click.
- **`tern doctor`** tells you what your terminal can show.
- **Pasting.** On Linux, text pasted into the terminal comes as one `"paste"` event and presses no keys: a text
  field takes it, and the Tabs and line breaks in it move nowhere and send nothing. On Windows it still arrives
  as keys.
- **F5 keeps the limits.** A script of a project with a `tern.toml` that removed that file, or
  moved it, is no longer free to use any file after F5.
- **Annotations with the classes themselves.** `int | None` and `list[int]` in annotations and type aliases are
  evaluated as in Python; `deque`, `defaultdict`, `Counter` and `OrderedDict` take the brackets too.
- **`te.clamp` of three ints** gives an int.
- **On Linux** the terminal is also given back when the program is ended by a signal or suspended.

This is an early version: see the [known limits](ROADMAP.md#known-limits).
