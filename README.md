<p align="center">
  <img src="docs/readme/header.png" width="100%" alt="Terminal Engine: 3D worlds, made of text. A game engine that runs in your terminal. A door in a 3D maze, with a corridor of stone and moss beside it and a small map in the corner; a stair of cells cuts the view in two, and on one side the same door is still plain characters.">
</p>

<p align="center">
  <a href="#how-to-start"><img src="docs/readme/button-start.png" width="300" alt="How to start"></a>
  &nbsp;
  <a href="#what-works-today-and-what-does-not"><img src="docs/readme/button-today.png" width="300" alt="What works today"></a>
</p>

<p align="center">
  Terminal Engine is a game engine that runs inside your terminal, written in Rust, with its own Python-like language, Tern.<br>
  Early version · Made for Windows<br>
  <a href="docs/DEVELOPMENT.md">For developers</a> · <a href="CHANGELOG.md">What is new</a> · <a href="#help">Help</a>
</p>

<br>

## Walk around inside your terminal

Stroll through a hall of brick and pillars, or find your way out of a maze. Walk with W A S D, look with the mouse, and press 1 to 7 to change how it is drawn while you are in there. If your terminal can show real pictures, press 8 to see it in pixels.

<img src="docs/readme/walk.webp" width="100%" alt="Animation of a walk in 3D: in between stone pillars towards a golden sphere, a turn towards a blue room with a floating crate, another towards a red one, and back out.">

<br>

## Every cell is a character and two colors

That is how text works in a terminal. The engine draws in pixels, then picks for every cell the character, the ink and the paper that look most like them.

<img src="docs/readme/one-cell.webp" width="100%" alt="Animation: a cursor moves over a view of a maze with brick and mossy walls and a glowing blue orb. Beside it, the cell under the cursor is shown large, taken apart into its character, its ink color and its paper color.">

<br>

## Turn a model in your hands

Drag an `.obj` file onto `View model.bat`, in the [`play`](play) folder, and there it is, textures included. Drag with the mouse to turn it, roll the wheel to come closer, press W to see its wires.

<img src="docs/readme/models.png" width="100%" alt="A brick house with a slate roof and a wooden door, and a wooden crate, as the model viewer shows them in the terminal.">

<br>

## Open any picture

Drag a PNG, JPEG, GIF, BMP or WebP onto `View picture.bat`. Animated GIFs and PNGs move. A terminal with Sixel, Kitty or iTerm2 pictures shows the real thing; anywhere else it is drawn with characters. Keys 1 to 7 change the drawing mode, 8 goes to the real picture, C changes the number of colors and D the way they are mixed. Some modes need a terminal font that has their characters.

<img src="docs/readme/picture.png" width="100%" alt="The same picture of hot air balloons at dusk in three drawing modes: ascii, made of symbols; braille, made of dots; and mosaic, made of blocks.">

<br>

## Write it in Tern

Tern is the engine's own language, and it reads like Python. `tern run` runs scripts that print, such as [this one](scripts/readme/mandelbrot.tern), which draws the Mandelbrot set, and games that use the engine through `import te` ([the API](docs/API.md)). It has classes, exceptions, modules and a good part of Python's standard library, and `tern repl` is a prompt to try things at. `tern check` finds mistakes without running a script, `tern fmt` tidies it, `tern doc` explains every name of `te`, and `play\Install VS Code extension.bat` brings colors, live errors and completion to VS Code. Save a file while its game runs and the change shows without starting again: the score, the positions and the rest of the game stay ([what does not](docs/decisions/019-hot-reload.md#consequences)).

`tern view` also plays videos and sound files (`cargo run --release --manifest-path engine/Cargo.toml -p tern-cli -- view my-video.mp4`): Space pauses, the arrows seek and change the volume, and [ and ] the speed. Videos need [ffmpeg](https://ffmpeg.org), which you can install with `winget install ffmpeg`; WAV, OGG, MP3 and FLAC play without it.

`tern new my-game` makes a project to start from (`--template 3d` for a 3D scene, `--template app` for a program with a list), and `tern run my-game` runs it. `tern build my-game` makes it into a single program that you can give to someone who has none of this: they double-click it. A Windows game needs nothing installed; a Linux one needs a system as recent as the one you built on, with ALSA and udev ([how](docs/DEVELOPMENT.md#standalone-builds)). `tern add <git-url>` brings Tern code from a git repository into a project, locked to a commit, and `tern remove` takes it out; there is no registry, and a package's code may do whatever your project may, so add only what you trust ([how](docs/API.md#packages)). A script can also call a [plugin written in C](examples/plugin): it asks you before loading one, because a plugin can do anything you can ([how](docs/API.md#16-native-plugins-te_tern)). The games written in Tern are in [`examples/tern/`](examples/tern): each is one script, meant to be read and changed.

<img src="docs/readme/tern.png" width="100%" alt="The function at the heart of a short Python-like script, next to what the script prints in the terminal: the Mandelbrot set, black inside, with bands of white, blue, yellow and orange around it.">

<br>

## A desktop in the terminal

`tern home`, or `play\Terminal Engine.bat`, opens a screen with the games and apps written in Tern, a file explorer, your own projects (folders with a `tern.toml` that you add) and an editor for scripts and text files. Pictures, videos, songs, 3D models and web pages open from the explorer, each closes back to where you were, and it works with the keyboard and the mouse. It is itself written in Tern. The editor keeps your line endings and never leaves a half-written file, but it has no syntax colors or line numbers. A program opened from Home has the permissions it would have on its own, and Home asks before running a program that no `tern.toml` limits, since such a program can do what you can ([how](docs/decisions/028-tern-home.md)).

## How to start

On Windows 10 or 11, with [Windows Terminal](https://aka.ms/terminal):

1. Install [Git](https://git-scm.com/downloads/win), [Rust](https://rustup.rs) (1.88 or newer) and the Visual Studio 2022 Build Tools with the C++ tools. You do this once.
2. Get the code: `git clone https://github.com/bernatlol/terminal-engine.git`
3. Open its [`play`](play) folder and double-click one of these. The first time, it builds the engine, which takes a minute or two.

- **`Terminal Engine.bat`**: Tern Home, a desktop inside the terminal. Everything below that is written in Tern opens from it, and so do your own files and projects; what you close leads back to it.
- **`Walk in 3D.bat`**: the hall with pillars.
- **`Maze.bat`**: a new maze every time.
- **`Platformer.bat`**: jump on enemies, dodge the spikes, reach the flag.
- **`Shooter in 3D.bat`**: beat three enemies and find the way out.
- **`View model.bat`**: a sample house, or your own model.
- **`View picture.bat`**: your wallpaper, or your own picture.
- **`Music and sounds.bat`**: music, sound effects and a little keyboard to play.
- **`Web browser.bat`**: a light browser with tabs, forms, bookmarks and pictures. It runs no JavaScript.
- **`Full web browser.bat`**: Edge or Chrome inside the terminal, for sites that need JavaScript and videos.

And these are written in Tern:

- **`Pong.bat`**: against the computer, or two on one keyboard.
- **`Snake.bat`**: eat 25 apples without biting a wall or yourself.
- **`Breakout.bat`**: three walls of bricks, with the keys or the mouse.
- **`Ghost maze.bat`**: find three crystals and the door before the ghost finds you.
- **`Tern cube.bat`**: a spinning cube to turn and zoom.
- **`Tern picture viewer.bat`**: sample pictures, or the files and folders you drag onto it.
- **`Music player.bat`**: sample songs, or your own music dragged onto it.
- **`Tern platformer.bat`**: coins, slimes and spikes on the way to the flag.
- **`Tern shooter.bat`**: a small first-person shooter: beat three guards and get out.
- **`Tern options menu.bat`**: catch stars and dodge rocks, with volume, difficulty and drawing modes in a menu.
- **`Tern notes.bat`**: a list of notes and an editor that saves by itself.

On Windows 10, a double click usually opens the old, slower console. Open Windows Terminal in the project folder instead and type the path of the file, such as `.\play\Maze.bat`.

Q quits each of them, and Esc too in the ones written in Tern, with two exceptions: in the options game Esc opens the menu, and the notes, where Q is just a letter, are left with Ctrl+Q, or with Esc from the list. There are more in `play`, and [all their keys](docs/DEVELOPMENT.md#windows-launchers) are written down.

To run a Tern script, or make a project of your own, type this in a terminal opened in the project folder:

```
cargo run --release --manifest-path engine/Cargo.toml -p tern-cli -- run scripts/readme/mandelbrot.tern
cargo run --release --manifest-path engine/Cargo.toml -p tern-cli -- new my-game
cargo run --release --manifest-path engine/Cargo.toml -p tern-cli -- run my-game
cargo run --release --manifest-path engine/Cargo.toml -p tern-cli -- home
```

<br>

## What works today, and what does not

You can walk through the hall and the maze, play platformers and first-person shooters, pong, snake, breakout and a ghost maze, open pictures and 3D models, play a little keyboard with music behind it, read and use simple web pages with `tern web`, use sites with JavaScript with `tern web --full`, and run Tern scripts with functions, classes, exceptions, numbers, text, lists and dictionaries, split into modules and using parts of Python's standard library such as `math`, `random`, `json` and `re`. There are menus and buttons too: try a notes editor (`Notes.bat`) and a small game with an options menu (`Options menu.bat`).

This is an early version, made for Windows. The newer parts have not been tried by hand there yet: see the [known limits](ROADMAP.md#known-limits).

From Tern, `te.web.open` and networking are not there yet. The same `import te` works from real Python with a package that you build yourself ([how](docs/DEVELOPMENT.md#the-python-package)); reload on save is for Tern only. The [roadmap](ROADMAP.md) says what comes next.

<br>

## How it is made

The engine and the language are written in Rust.

| Folder | What is in it |
|---|---|
| [`play/`](play) | What you double-click on Windows |
| [`engine/`](engine) | The engine, the language and the `tern` command |
| [`examples/`](examples) | The example programs in Tern and Rust, and the sample models and sounds |
| [`docs/`](docs) | The design, the scripting API, the language and the decision records |
| [`scripts/`](scripts) | The project checks, and [what draws the pictures on this page](scripts/readme) |

To build it, test it or change it, read [**docs/DEVELOPMENT.md**](docs/DEVELOPMENT.md). [docs/DESIGN.md](docs/DESIGN.md) explains how it is designed, and [ROADMAP.md](ROADMAP.md) says what works, what comes next and what its limits are.

## Help

Something fails, or you have an idea? [Open an issue](https://github.com/bernatlol/terminal-engine/issues/new/choose); you do not need to know how to program. To change the code, start with [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Free software under the [GPL-3.0](LICENSE), with a few [additional terms](NOTICE.md). You can use it, change it and share it. In return, keep the author's name and the link to this project, say what you changed, and share your version under the same license. The games and scripts you make with it are yours.

<sub>The pictures show what the engine and <code>tern</code> print, saved without a terminal window, then framed or enlarged for this page; in your window the look depends on your terminal and your font. The balloons, the house and the crate were made for this project.</sub>
