# 025 · Standalone builds

## Context

A game has to reach people who have no Rust, no `tern` and no idea what a project folder is. The design asks
for a `.ternpak` (a zip of the project) and for a standalone program, the runtime with the pak appended to it,
that works copied alone into an empty folder. Whoever runs it did not write it.

## Decision

### What `tern build` writes

`tern build PROJECT` writes into `PROJECT/dist/` (or `--out`):

- `NAME.ternpak`, which `tern run` plays;
- `NAME` (`NAME.exe` on Windows), the `tern` program followed by a 16-byte header, the pak, its length and a
  16-byte footer. Systems run a program and pay no attention to what follows it. The header tells a program
  that was cut short, as a download that stopped, from the plain `tern`.

`NAME` is `[project] name`, else the name of the folder. The same files give the same bytes. The program is
made from the `tern` that builds, so for the system it runs on; `--runtime` takes the `tern` of another system
instead (the pak is the same everywhere). `--pak-only` writes no program.

### What goes in

Every file of the project, except hidden files and folders (`.git`, `.env`), the folders `dist`, `out`, `logs`,
`saves` and `target` at the top of the project, Python caches, `.ternpak` files, programs that `tern build`
made, the output folder, and links that lead outside the project or to something left out. More is left out
with `--exclude` or in `tern.toml`:

```toml
[build]
exclude = ["*.psd", "drafts/", "art/raw/**"]
```

A pattern without `/` is for a file or folder of that name anywhere; one with `/` is a path from the project
folder; one that ends in `/` is only for folders. `*` and `?` stay within a name, `**` crosses folders.

The build lists what went in, what was left out and why, and the sizes. It fails on a script that does not
compile, when the main script is not among the files, and on names that do not mean the same everywhere (a
character or a device name that Windows does not allow, two names that differ only in capital letters).

### Reading, without unpacking

Nothing is unpacked when a game starts. The pak is read where it is, inside the program, and stands for the
files of one folder, the game folder (crate `te-pak`):

- **Code** (the main script, what it imports, `tern.toml`) comes from the pak and from nowhere else. A file in
  the game folder never takes its place.
- **Any other file** that is in the game folder is one the game wrote, and it wins over the one of the same
  name in the pak. Writing to a file of the pak copies it to the game folder first.
- What has to be a file of its own (a video or song for `te.media.Video`, a model and its textures, a file
  that `open` reads) is copied to `.cache/` in the game folder. Only data is written: never a program.

A file that only the pak has cannot be removed or renamed (`OSError`). Removing a file the game wrote over one
of the pak brings the shipped one back.

### Where a game writes

The game folder is `~/.tern/games/NAME-HASH/` (under `TERN_DATA_DIR` if set). It is the current folder while
the game runs, so that relative names in `open` and `os` are of the game, as they are when a project is run from
its own folder. What it writes, `logs/tern.log` and snapshots go there. `te.save` goes where it always does.
Nothing is written beside the program. An argument that names a file or folder of the player's current folder
is given to the game as its whole path.

`tern run NAME.ternpak` does all of this too, and shares the folder and the saves with the program.

### Permissions

The `[permissions]` of the `tern.toml` in the pak apply as under `tern run`, and no looser:

- A packed game is held to them also when it has no `tern.toml` (`tern run` does not hold back a script
  without one).
- A place of `files` inside the game is free. An absolute one is asked about, with its whole path. A relative
  one that climbs out of the project (`..`) has no meaning in a game, and is left out with a warning rather than
  taken to be somewhere in the user's folder.
- A question names the program file, and an "always" is remembered for that file, not for the name of the game.
- `--allow` is the player's to give.

### A pak from a stranger

No entry of a pak is ever written under a path it chooses, and the whole pak is refused if a name is not safe
(absolute, with `..`, a drive, a backslash, a device or a character that Windows does not allow), if it has more
than 20,000 files, a file over 256 MB or more than 2 GB unpacked, or is encrypted. A file is never read past
the size the pak declares for it, and its checksum is checked.

### Running it

The options of `tern run` for testing (`--headless`, `--frames`, `--size`, `--keys`, `--snapshot`, `--seed`,
`--allow` and the others) may come first on the command line; the game gets what follows the first argument
that is not one of them, or what follows `--`. Reload on save is off.

A double click must not lose an error. When the console was opened for the game (on Windows, no other program
is on it; on Linux, the game leads its session) and it ends with an error, or without ever having opened a
window, so that what it printed can be read, it waits for Enter; errors are also written to `logs/tern.log`. A file manager of Linux starts programs
with no terminal: then, if there is a display, the game opens one.

On Windows `tern` is built with the C runtime linked into it (`.cargo/config.toml`), so that neither it nor
what it builds needs anything installed.

## Consequences

- The program is as large as `tern` plus the pak. It has no icon of its own and is not signed; signing it after
  the build appends data after the footer, which is not supported.
- On Linux it runs on systems with the same C library as the one it was built on or a newer one, and with the
  libraries of ALSA and udev (`libasound.so.2`, `libudev.so.1`), which desktop systems have. Videos still need
  `ffmpeg`.
- Two games with the same name share a game folder and saves. That keeps a player's saves across new versions
  and moves of the program, but a game can read what another one of its name has kept, and leave data files
  that the other then reads (never code).
- What is in a pak is not hidden: it is a zip file.
- The engine inside the program stays under its license ([NOTICE.md](../../NOTICE.md)); the game's own content
  is its author's.
- Old copies in `.cache/` stay until the game folder is removed.
- Packages and native plugins are not part of this decision.
