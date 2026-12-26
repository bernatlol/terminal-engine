# Development

How to build, check and run Terminal Engine from its source. What the engine is and how to try it is in the
[README](../README.md).

The engine draws in pixels first, then picks one character and two colors for each terminal cell. The goal
is one engine for 2D and 3D games, websites, video and apps, with its own Python-like language, **Tern**
(`.tern`), and the same API from Python. Much of that is still to be built: see the [roadmap](../ROADMAP.md),
and [DESIGN.md](DESIGN.md) for how it all fits together.

## Requirements

- **Git**, to get the code. `tern add` also uses it, and so do the tests of packages, which need no network.
- **Rust 1.88 or newer** (edition 2024), installed with [rustup](https://rustup.rs).
- **Windows 10/11**, with Windows Terminal recommended: the **Visual Studio 2022 Build Tools** with the C++
  tools (the MSVC linker).
- **Linux**: a C toolchain, `pkg-config`, and the development files of ALSA and udev. On Ubuntu:
  `build-essential pkg-config libasound2-dev libudev-dev`.
- **CPython 3.14** to run the tests that compare Tern with Python.
- **GCC or Clang** for the tests of native plugins, which build them in C. On Linux the C toolchain above has
  one. On Windows, without one (such as MinGW-w64 on the `PATH`; `TERN_TEST_CC` names another) those tests
  are skipped, and say so.
- **Edge, Chrome or Chromium** for the full browser and its tests; without one they are skipped, and say so.
- **ffmpeg** (with `ffprobe`), to play videos: `winget install ffmpeg` on Windows, `apt install ffmpeg` on
  Ubuntu. Everything else works without it, and the tests that need it say that they are skipped.

## Build and check

On Windows, from the project root:

```powershell
git clone https://github.com/bernatlol/terminal-engine.git
cd terminal-engine
powershell -ExecutionPolicy Bypass -File scripts\check.ps1
```

On Linux:

```bash
bash scripts/check.sh
```

Both scripts run formatting, Clippy with warnings as errors, the tests (which include the comparison of
Tern with CPython), the release build of `tern`, and every example without a terminal. `check.ps1` also runs
that comparison once more on the release build, with `scripts\diff_python.ps1`. Both must finish with
`OK: everything is green.` On Windows, `check.ps1` adds `~\.cargo\bin` to the PATH when needed. The same two
scripts run on every push to `main` and on every pull request (`.github/workflows/checks.yml`).

Speed checks run in release with `scripts\bench.ps1`.

No test needs the internet: the tests of the browsers serve their own pages from a small server on this machine.
Those of the full browser use the one installed in the usual place; `TE_BROWSER` gives the full path of another,
and `TE_REQUIRE_BROWSER=1` makes a missing browser a failure. They never add `--no-sandbox`: where Chromium's
sandbox cannot start (as root, for one), they are skipped unless `TE_BROWSER` names a script that passes it,
for test pages only.
The reference pictures and text grids in `tests/golden/` are written again with `TE_UPDATE_GOLDEN=1` in the
environment; look at the pictures before committing them.

### Tests that compare Tern with CPython

The scripts in `tests/lang/compat/` must print the same in `tern` and in CPython 3.14. Some things differ
between patch releases of CPython or between Windows and Linux, such as `sum()` of mixed lists, `OSError` with
four or more arguments, the depth reached through built-ins before `RecursionError` and compile warnings on
standard error. A script that depends on one of them can pass on one machine and fail on another: move that
part to `tests/lang/tern_only/`, which compares with expected output. `diff_python.ps1` can also be run by
hand on Linux, with PowerShell 7.

## The Python package

`te-py` is the same API for real Python: CPython 3.10 or later (not the free-threaded builds). It is not on
PyPI; it is built from the source, with the Rust toolchain and the system libraries above.

```bash
pip install maturin
cd engine/crates/te-py
maturin build --release                          # writes engine/target/wheels/
pip install ../../target/wheels/terminal_engine-*.whl
```

In PowerShell the last line is `pip install (Get-ChildItem ..\..\target\wheels\terminal_engine-*.whl)`.
`pip install ./engine/crates/te-py`, from the root of the repository, does both at once. Then:

```bash
python examples/tern/pong/main.py                # a game, as any Python program
python -m te run examples/tern/pong --headless --frames 120 --snapshot out
```

Each example has a `main.py` next to its `main.tern`, with the same source; a test keeps the two equal.

The extension is only compiled by `maturin` (the feature `python` of the crate), so the check scripts need no
Python headers and do not test it. The checks on GitHub do, on both systems, after the check script. With the
wheel installed, check it with:

```bash
cargo clippy --manifest-path engine/Cargo.toml -p te-py --features python -- -D warnings
python -m unittest discover -s engine/crates/te-py/tests
cargo build --manifest-path engine/Cargo.toml --release -p tern-cli
python tests/conformance/run.py                  # the same programs in Tern and in Python
```

One of the tests checks the type stubs with mypy, and is skipped where mypy is not installed.

The tests of a real terminal (`test_terminal.py`) use pseudo terminals and run on Linux. After a change of
the API or of `tern-lsp/src/reference.txt`, `python engine/crates/te-py/stubgen.py` writes the type stubs
again from that reference.

## Rules that the code relies on

- The terminal is always given back, also after a panic, Ctrl+C or an error, and nothing is written to
  standard output while the engine draws: log with `tracing`.
- The scripting API and the language are a contract: names and syntax come from [API.md](API.md) and
  [LANGUAGE.md](LANGUAGE.md). If one must change, add a record in [decisions/](decisions/) and update the
  document.
- `te-3d` takes sines, cosines, tangents and powers from `libm`, never from `f32::sin` and friends, so that
  the reference pictures are the same on every system (ADR 006).
- In the Tern VM, a native loop over an iterator takes its items with `next_in_loop` and roots what it holds
  across it, and whatever grows a container calls `Heap::grew` (ADR 007). Regenerate
  `vm/unicode_tables.rs` only with `tern-lang/tools/gen_unicode.py` on CPython 3.14.
- A new built-in or exception of the VM also goes into `BUILTINS` in `tern-lsp/src/names.rs` and into the
  grammar of the VS Code extension. A new name of [API.md](API.md) gets its line in
  `tern-lsp/src/reference.txt`, which `tern doc`, completion and hover read; the tests of `tern-lsp` say
  which are missing or do not match what a script finds.
- A decoder that may panic on a damaged file runs inside `te_core::panic::contain` (ADR 009).
- Everything a web page sends is untrusted: its size and time stay inside `te-web/src/limits.rs`, and its text
  reaches the screen only through the cell grid (ADR 015). The same holds for the titles, addresses, messages
  and words that the full browser takes from a page (ADR 023).

## Commands

| Command | What it does |
|---|---|
| `tern --version` | Shows the version. |
| `tern doctor` | Terminal diagnostic: type, size, color, images and a glyph test. |
| `tern doctor --glyphs` | Repeats the glyph test even if the answers are already saved. |
| `tern view FILE` | Shows a picture (PNG, JPEG, GIF, BMP, WebP) or an OBJ model, or plays a video or a sound file. |
| `tern view clip.mp4` | Plays a video or a sound file. Space pauses, left and right seek 5 s (Page Up and Down 60 s), up and down set the volume, `[` and `]` the speed, M mutes, 1-8 the drawing mode, D dithering, C colors, Q quits. |
| `tern view FILE --mode half --size 160x40 --snapshot out/shot.png` | Saves what would be shown as a PNG, without a terminal. `--text` and `--ansi` save the characters. `--at SECONDS` picks the moment of a video. |
| `tern run SCRIPT.tern [ARGS]` | Runs a Tern script. What follows the script is its `sys.argv`; options of `tern`, such as `--memory-limit 2G`, go before it. `--allow files=PATH` lets it read and write a place without asking, `--allow read=PATH` only read it. |
| `tern run --headless --frames 60 --snapshot out game.tern` | Runs a game without a terminal and writes the last frame as `out/frame.png`, `.txt` and `.ans`. `--keys`, `--size`, `--mode`, `--colors` and `--seed` also go before the script; `tern run --help` lists them. `--keys` takes modifiers too, as `ctrl+s`, or held with `+ctrl` and `-ctrl`. With no script, or a folder, it runs `main.tern`. While a game runs, saving one of its files applies the change and keeps its state ([how](decisions/019-hot-reload.md)); F5 on an error screen or in the console (F2) starts it again, and `--no-reload` turns reloading off. |
| `tern new NAME` | Makes the project `NAME/` to start from: `tern.toml`, `main.tern` and `assets/`. `--template` is `2d` (the usual one), `3d` or `app`. It writes nothing over. |
| `tern build [PROJECT]` | Packs a project into `dist/NAME.ternpak` and into a standalone program, `dist/NAME` (`NAME.exe` on Windows), which runs with no `tern` installed. `--out DIR`, `--pak-only`, `--exclude PATTERN` and `--runtime FILE` ([below](#standalone-builds)). |
| `tern add [GIT-URL]` | Adds a package from a git repository to the project's `packages/`, or with no address fetches what `tern.lock` lists. `--ref NAME` picks a tag, a branch or a commit, `--project DIR` the project ([how](API.md#packages)). |
| `tern remove NAME` | Removes a package that `tern add` put there. |
| `tern repl` | A prompt to type Tern at, with history and completion. It does not have `te`. |
| `tern home [FOLDER]` | Tern Home, the desktop in the terminal: games, apps, projects, files and an editor. A folder starts it in Files. `--examples DIR` says where the examples are; `--headless`, `--keys`, `--size`, `--frames` and `--snapshot` work as for `tern run`, and print what would be opened instead of opening it ([how it works](decisions/028-tern-home.md)). |
| `tern web [ADDRESS]` | The light web browser: an address, a host name, a file or words to search. |
| `tern web ADDRESS --size 100x40 --snapshot out/page.png` | Loads a page and saves what would be shown, without a terminal. `--text` and `--ansi` save the characters, `--scroll N` skips rows. |
| `tern web --full [ADDRESS]` | The full browser: Edge, Chrome or Chromium shown in the terminal. `--snapshot`, `--text`, `--ansi` and `--size` work as above. |
| `tern check FILE.tern` | Finds errors without running the file: syntax, undefined names, modules that are not there, names that `te` does not have and annotated types. A folder checks every `.tern` file in it. |
| `tern fmt FILE.tern` | Rewrites a file, or every `.tern` file of a folder, with four-space indentation and PEP 8 spacing. `--check` changes nothing and exits with 1 if a file would change. |
| `tern doc [NAME]` | The reference of `te`: every name, or one, such as `tern doc ui.Button`. `--markdown FILE` writes it as Markdown. |
| `tern lsp` | The language server that editors use. |

`TE_AUDIO=off` in the environment opens no sound device.

`tern` is not on the PATH: it is `engine\target\release\tern.exe` after a release build, or run it with
`cargo run --release -p tern-cli -- view FILE` from the `engine` folder.

### Web browser

`tern web` also takes `--reader` (only the main text), `--mode` (the characters pictures are drawn with, as
below, but `pixel`), `--colors`, `--no-images` and `--private` (read and keep no history, bookmarks or cookies,
which otherwise are in `~/.tern/web/`).

| Keys | What they do |
|---|---|
| arrows, `j` `k`, PageUp, PageDown, Space, `g` `G`, wheel | Scroll |
| `o` or Ctrl+L | Write an address or words to search |
| `f` or a digit, `F` | Number the links and fields; `F` opens in a new tab |
| Tab, Shift+Tab, Enter, click | Choose a link or field |
| Backspace or `H`, `L`, Alt+arrows | Back and forward |
| `r` or F5, Esc | Load again, stop |
| `t`, `x`, `u`, `J` `K` | New tab, close, reopen, change |
| `/`, `n`, `N` | Find in the page |
| `R`, `m` | Reader mode, jump to the main text |
| `d`, `b`, `v` | Bookmark the page, list bookmarks, history |
| `i`, `c` | A picture on the whole screen, colors of the page or of the terminal |
| `?`, `q` or Ctrl+C | All the keys, quit |

### Full web browser

`tern web --full` runs the pages in Edge (on Windows the one tried first), Chrome or Chromium, without a window,
with a new profile that is deleted on leaving ([ADR 023](decisions/023-full-browser.md)). It runs whatever the
pages send and can reach this computer and the local network, as any browser does. It also takes `--browser`
(the full path of another browser program), `--mode` (also `pixel`, a real picture, which is the default where
the terminal shows them), `--colors`, `--mute` and `--no-sharp-text` (in character modes, do not write the
page's words over its picture).

Keys and the mouse go to the page. The browser's own:

| Keys | What they do |
|---|---|
| Ctrl+L or F6, or a click on the address | Write an address or words to search |
| Alt+Left, Alt+Right, or the arrows of the bar | Back and forward |
| Ctrl+R or F5, Esc | Load again, stop |
| Ctrl+T, Ctrl+W | New tab, close the tab |
| Ctrl+PageUp, Ctrl+PageDown, Alt+1 to 9 | Change tab |
| Alt+=, Alt+-, Alt+0 | Larger, smaller, as at the start |
| Alt+S | Sharp text on or off |
| F1 | These keys |
| Ctrl+Q or Ctrl+C | Quit |

Some terminals keep a few of these for themselves.

Terminal capabilities are saved in `~/.tern/caps.toml`. The event log goes to `logs/tern.log`; the engine
**never writes logs to the screen** while it draws.

### Drawing modes

| Viewer key | Mode | Pixels per cell | What it uses |
|---|---|---|---|
| 1 | `ascii` | 1×1 | Characters from spaces to `@` |
| 2 | `half` | 1×2 | Half blocks such as `▀ ▄` |
| 3 | `quadrant` | 2×2 | Quarter blocks such as `▖ ▚ ▟` |
| 4 | `sextant` | 2×3 | Six-part blocks |
| 5 | `braille` | 2×4 | Dot patterns such as `⠁ ⡇ ⣿` |
| 6 | `octant` | 2×4 | Eight-part blocks |
| 7 | `mosaic` | 8×8 | Best matching block and two colors per cell (viewer default for pictures without real pixels) |
| 8 | `pixel` | the terminal's own | Sixel, Kitty or iTerm2 pictures (viewer default for pictures where the terminal has them) |

`TERN_GRAPHICS` (`sixel`, `kitty`, `iterm2`, `none`) overrides the choice of picture protocol. Details and
what was tried are in [ADR 011](decisions/011-real-pictures.md).

`tern fmt` keeps the comments, blank lines, parentheses and literals as written, and the layout of what spans
several lines. Before it writes a file it checks that the result is the same program with the same names,
literals and comments in the same order; if it is not (a name written with compatibility letters such as `ﬁ`
is one case) the file is left as it is.

Given a folder, `tern fmt` and `tern check` leave out what is in hidden folders and in `target`, `node_modules`,
`logs` and `out`, and say so for one of the last four that has scripts. Name such a folder to include it.

### Standalone builds

```
cargo build --release --manifest-path engine/Cargo.toml -p tern-cli
engine\target\release\tern.exe build my-game
```

`dist\my-game.exe` is the whole game: copy it anywhere and double-click it. It reads its files from inside
itself and keeps what it writes (saves aside, its logs and files) in `%USERPROFILE%\.tern\games\`. On Linux
the program is `dist/my-game`; whoever downloads it may have to make it runnable (`chmod +x my-game`). What
goes in, where the game writes and what it may touch is in [ADR 025](decisions/025-standalone-builds.md).

Read the list that the build prints: it names every file that went in. Hidden files, private keys, `venv`,
`node_modules` and the folders that the engine writes are left out; anything else that should stay yours goes
in `exclude`. Give the project an `id` before you give the game to anyone (`tern new` does): it keeps your
game's saves apart from those of another game of the same name. It is not a secret and nothing is signed, so
it does not protect them from a game made to take them.

**What a Linux game needs** on the player's machine: the C library (glibc) of the system you built `tern` on,
or a newer one (built on Ubuntu 24.04, that is glibc 2.39), and the libraries of ALSA and udev
(`libasound.so.2`, `libudev.so.1`), which desktop systems have. To support older systems, build `tern` on the
oldest one you mean to support. Videos need `ffmpeg`. A Windows game needs nothing installed.

**Your user name is in the program.** `tern` holds the paths of the sources it was built from, such as
`/home/you/.cargo/registry/...`, and every game made from it does too. To leave your folder out of them,
build the `tern` you make games with like this (the setting replaces the one of the project on Windows, so it
repeats it):

```
RUSTFLAGS="--remap-path-prefix=$HOME=~" cargo build --release --manifest-path engine/Cargo.toml -p tern-cli
```

```powershell
$env:CARGO_ENCODED_RUSTFLAGS = "-Ctarget-feature=+crt-static$([char]0x1f)--remap-path-prefix=$env:USERPROFILE=~"
cargo build --release --manifest-path engine\Cargo.toml -p tern-cli
```

The program is made from the `tern` that builds it, so it is for that system; `--runtime` takes the `tern` of
another one (for a Windows game built on Linux, a `tern.exe`), built from the same version. Build `tern` with `--release`: a debug build
makes a game several times as large.

To test a built game, the options of `tern run` go first on its command line, and its own arguments after
them: `dist/my-game --headless --frames 60 --snapshot out`.

The game is yours. The engine inside the program stays under the GPL-3.0 with the terms of
[NOTICE.md](../NOTICE.md), which apply to you when you hand the program out.

## VS Code

`play\Install VS Code extension.bat` installs the extension of [`tools/vscode-tern/`](../tools/vscode-tern): colors,
live errors, completion after a dot, hover help, go to definition and formatting. It follows
[API.md](API.md), which also lists parts that are not built yet.

## Examples

The Rust examples live in [`examples/rust/`](../examples/rust) and are built through the `te-examples`
crate. From the `engine` folder:

```
cargo run --release -p te-examples --example walk
```

The names are `walk`, `maze`, `cube`, `square`, `jukebox`, `notes`, `menu`, `platformer`, `arena`, `web` and
`noise`. The top of each `main.rs` lists its keys and
options; most take `--headless` and `--snapshot FILE.png`.

### Speed test without a frame limit

```
cargo run --release -p te-examples --example noise -- --fps 0 --seconds 10
```

When it ends it prints frames, average fps, bytes per frame and calculation time. `noise` options:
`--fps N` (default 60, `0` means no limit), `--seconds S`, `--frames N`, `--headless` (no terminal, checks
the virtual screen) and `--panic` (restore test). Quit with `q`, `Esc` or `Ctrl+C`.

## Examples in Tern

They live in [`examples/tern/`](../examples/tern), each a project with a `main.tern` and a `tern.toml`. From
the `engine` folder:

```
cargo run --release -p tern-cli -- run ../examples/tern/pong
```

The names are `pong`, `snake`, `breakout`, `cube`, `maze`, `viewer`, `platformer`, `fps`, `options` and
`notes`. All run without a sound device and quit with Q or Esc, with two exceptions: in `options` Esc opens the
menu, and in `notes`, where Q is only a letter, Ctrl+Q quits and Esc goes from the editor to the list before it
does. `snake`, `breakout` and `maze` keep a best
score with `te.save`, `platformer` a best time, `options` what was chosen in the menu and `notes` the notes.
`cargo test` runs each one without a terminal. The pictures of the viewer are computed by
`scripts/make-example-pictures.py`; the sounds of `platformer` and `options` are copies of those in
`examples/assets/jukebox`.

The templates of `tern new` are in `engine/crates/tern-cli/templates/`.

## Windows launchers

They are in [`play/`](../play). Each one builds what it needs the first time (and says so if Rust is
missing), and runs from the project root, so what it writes there goes to `out\` and `logs\`. What the
programs in Tern keep with `te.save`, such as a best score, goes to the user's folder instead:
`%USERPROFILE%\.tern\saves`, in a folder named after the program and where it is. So a project folder that is
moved or renamed starts with nothing kept: what there was is still in the old folder, and copying its files to
the new one brings it back.

| Double-click | What you get | Keys |
|---|---|---|
| `Walk in 3D.bat` | The hall with pillars | W A S D or up and down arrows, mouse or side arrows, V level view, 1-8, F3, Q |
| `Maze.bat` | A new maze every time | W A S D or up and down arrows, mouse or side arrows, M map, P walks alone, N new maze, 1-8, F3, Q |
| `Spinning cube.bat` | A textured cube | drag, arrows or W A S D, wheel, Space pause, F wires, 1-8, F3, Q |
| `View model.bat` | A sample house, or your `.obj` | drag, wheel, W wires, Space spin, R first view, 1-8, C, D, Q |
| `View picture.bat` | Your wallpaper, or your picture | 1-8, C, D, Q |
| `Platformer.bat` | A 2D platformer | A D or side arrows, Space, W or up (jump), R, Q |
| `Shooter in 3D.bat` | A small first-person shooter | W A S D or up and down arrows, mouse or side arrows, Space, F, Enter or click (shoot), 1-7, R, Q |
| `Move the square.bat` | The smallest game: a square that goes where you click | W A S D or arrows, click, F3, Q |
| `Music and sounds.bat` | Music, effects and a little keyboard to play | M music, 1-3, click on the picture, B beep, N noise, A-K notes, up and down (volume), left and right (music volume), P new picture, Q |
| `Notes.bat` | A notes editor made of the widgets. The notes are saved in `out\notes\` | Tab, arrows, mouse, Ctrl+S, Ctrl+N, Ctrl+Q |
| `Options menu.bat` | A small game with an options menu | W A S D or arrows, Esc (menu), Tab, Enter, Space, mouse |
| `Web browser.bat` | The light web browser; drag an HTML file onto it to open it | o (address), f (links), ? (all keys), Q |
| `Full web browser.bat` | Edge or Chrome inside the terminal; drag an HTML file onto it to open it | Ctrl+L (address), F1 (all keys), Ctrl+Q |
| `Pong.bat` | Pong, in Tern | 1 or 2 (players), W S or up and down arrows, P, Q or Esc |
| `Snake.bat` | Snake, in Tern | Space, arrows or W A S D, P, Q or Esc |
| `Breakout.bat` | Breakout, in Tern | arrows, A D or mouse, Space or click, P, Q or Esc |
| `Ghost maze.bat` | A 3D maze with a ghost, in Tern | up and down or W S, left and right or mouse, A D (sideways), M map, N new maze, 1-7, Q or Esc |
| `Tern cube.bat` | A spinning cube, in Tern | drag or arrows, W S or wheel, Space, F wires, 1-7, Q or Esc |
| `Tern picture viewer.bat` | The sample pictures, or the files and folders dragged onto it | arrows, + and -, W A S D, 0, 1-8, C colors, X dithering, Q or Esc |
| `Music player.bat` | A music player, in Tern: the sample songs, or the files and folders dragged onto it; the next song starts by itself | Enter or Space (play or pause), N, B, R, + and -, Tab, Q or Esc |
| `Tern platformer.bat` | A 2D platformer, in Tern | A D or side arrows, Space, W or up (jump), R, Q or Esc |
| `Tern shooter.bat` | A small first-person shooter, in Tern | W S or up and down arrows, A D (sideways), side arrows or mouse (turn), Space, F, Enter or click (shoot), M map, R, Q or Esc |
| `Tern options menu.bat` | A small game with an options menu, in Tern | arrows, W A S D or mouse, Space, Esc (menu), Q. In the menu: up and down (choose), left and right (change), Tab, Enter |
| `Tern notes.bat` | Notes with a list and an editor, in Tern. They are saved in `%USERPROFILE%\.tern\saves` | Tab, arrows, Enter, mouse, Ctrl+N, Ctrl+D, Ctrl+S, Esc (list, then quit), Ctrl+Q |
| `Terminal Engine.bat` | Tern Home: games, apps, your projects and files and an editor; what your terminal can show is in Apps. Drag a folder onto it to start there | 1-4 (sections), Enter, Tab, arrows, mouse; in Files Backspace, E, N, R, A, M, G, H (hidden files); in the editor Tab (indent), Shift+Tab (to the buttons), Ctrl+S, F5, Esc; Q leaves |
| `Check it all.bat` | A guided check of what only eyes can judge. It saves the answers to `out\screen-check.txt` | |
| `Noise demo.bat` | 20 seconds of full-screen color at 60 frames per second. It saves the numbers to `out\` | |
| `Install VS Code extension.bat` | The Tern extension for VS Code. Close VS Code first | |
| `Open .tern files with Tern.bat` | A double click on a `.tern` file runs it, for your Windows user. It asks first and says what it changes | |
| `Stop opening .tern files with Tern.bat` | Undoes the one above | |

Launchers keep CRLF line endings and ASCII text.

A Tern script runs like this, from the project root:

```
cargo run --release --manifest-path engine/Cargo.toml -p tern-cli -- run scripts/readme/mandelbrot.tern
```

## Pictures

The pictures of the README are in [`docs/readme/`](readme) and are made by the scripts in
[`scripts/readme/`](../scripts/readme). What they show as the engine's output is made by the release build
when they run. They need Python with Pillow, Chrome or Edge, and the
[Inter](https://rsms.me/inter/) and [JetBrains Mono](https://www.jetbrains.com/lp/mono/) fonts.

```
cd engine
cargo build --release --workspace
cargo build --release --workspace --examples
cd ..
python scripts/readme/make_all.py
```

Each script can also run alone. The walk is recorded with `walk --tour FOLDER`, in equal steps of time,
and the header and the cell explainer are still views taken with `maze --seed N --at X,Z,YAW`. A script
stops if what it drew breaks its own rules (a model cut off, the header's door not halved by the stair,
a Mandelbrot picture too tall for a new terminal window);
after making the pictures, run the checks of the page and look at them:

```
python scripts/readme/check.py
```

The lettering of the logo is read from the
[original design](../assets/source/terminal-engine-pixel.png) by
[lettering.py](../scripts/readme/lettering.py).

## Layout

```
play/             the Windows launchers
engine/           Rust workspace: te-* and tern-* crates, and the tern CLI
examples/         Tern and Rust examples, and the sample models and sounds
docs/             design, API, language, decision records (ADR) and this file
scripts/          project checks, sample generators and the README pictures
tests/            Tern scripts and reference pictures
tools/            the VS Code extension
assets/           the original artwork of the logo
```

## Documents

- [DESIGN.md](DESIGN.md): what the engine is meant to be and how it is built.
- [ROADMAP.md](../ROADMAP.md): what works, what comes next and the known limits.
- [API.md](API.md): scripting API (Tern and Python).
- [LANGUAGE.md](LANGUAGE.md): Tern syntax and semantics.
- [decisions/](decisions/): design decisions (ADR).
