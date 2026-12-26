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
instead (the pak is the same everywhere). It must be of the same version: each `tern` that can carry a game
holds a mark that says so, and a program without it is refused rather than made into a game that does not
play. `--pak-only` writes no program.

A build writes over nothing but what an earlier build wrote: a program with a pak at its end, or a
`.ternpak` with the note of the build. `dist` may be a link, but not one that leads outside the project: a
project from someone else does not choose where on the disk `tern build` writes. A folder of `--out` inside
the project may hold no file of the game, which would be left out of the build without a word.

### What goes in

Every file of the project, except (but in an installed package only hidden files, [ADR 026](026-packages.md)):

- hidden files and folders (`.git`, `.env`);
- the folders `dist`, `out`, `logs`, `saves` and `target` at the top of the project;
- Python caches and environments (a folder named `venv`, or with a `pyvenv.cfg`) and `node_modules`;
- private keys: `id_rsa` and the other names of SSH, `*.pfx`, `*.p12`, `*.ppk`, and a `*.pem`, `*.key` or
  file without an ending that says it holds a private key (a certificate, or a `.key` of the game's own data,
  goes in);
- `.ternpak` files and programs that `tern build` made;
- links that lead outside the project, and links to something left out. The rules apply to where a file
  really is, through links to folders too.

A folder with nothing to pack is in the game all the same, empty, and so are `saves`, `logs` and `out`
without what they hold: a game can write into them as it does in the project.

Capital letters do not matter in any of this, on any system. More is left out with `--exclude` or in
`tern.toml`:

```toml
[build]
exclude = ["*.psd", "drafts/", "art/raw/**"]
```

A pattern without `/` is for a file or folder of that name anywhere; one with `/` is a path from the project
folder; one that ends in `/` is only for folders. `*` and `?` stay within a name, `**` crosses folders.
The `tern.toml` of the project always goes in: without it the game would have no name, `id` or permissions.

The build lists what went in, what was left out and why, and the sizes. It fails on a script that does not
compile, when the main script is not among the files, and on names that do not mean the same everywhere (a
character or a device name that Windows does not allow, two names that differ only in capital letters) or
that a pak cannot have (more than 32 folders deep, or more than 2 MB of names in all).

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

The game folder is `~/.tern/games/NAME-HASH/` (under `TERN_DATA_DIR` if set). `HASH` is made from the name
and from the `id` of `[project]`, which `tern new` draws at random:

```toml
[project]
name = "notes"
id = "5e0c2a9f7b1d4c63a8e4f10b9d27c6a5"
```

So two games that are both called `notes` have a folder and saves each, and a new version of a game, or the
program moved elsewhere, goes on with what the player had, as long as the name and the `id` stay. `tern
build` warns about a project without an `id`, with a line to add, and then the name alone counts.

The `id` keeps apart games that do not mean to meet. It is not a protection against one that does: it is in
the pak, which anyone who has the game can read, and nothing is signed. A game made to use the name and `id`
of another reads what that one kept, and can write over it.

The game folder is the current folder while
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
- A question names the program file. An "always" is remembered for what is in the pak (its SHA-256), not for
  the name of the game or of the file: another game put where this one was is asked again, and so is a new
  version of this one. A copy of the game, or the `.ternpak` it was made with, is the same game.
- `--allow` is the player's to give.

### A pak from a stranger

No entry of a pak is ever written under a path it chooses, and the whole pak is refused if a name is not safe
(absolute, with `..`, a drive, a backslash, a device or a character that Windows does not allow, or more than
32 folders deep), if it has more than 20,000 files, names of more than 2 MB in all, a file over 256 MB or more
than 2 GB unpacked, or is encrypted. The list of what is in a zip is kept in memory before any of this can be
looked at, so one of more than 16 MB is refused while it is read. A file is never read past
the size the pak declares for it, and its checksum is checked.

### Running it

The options of `tern run` for testing (`--headless`, `--frames`, `--size`, `--keys`, `--snapshot`, `--seed`,
`--allow` and the others) may come first on the command line; the game gets what follows the first argument
that is not one of them, or what follows `--`. Reload on save is off.

A double click must not lose an error. When the console was opened for the game (on Windows, no other program
is on it; on Linux, the game leads its session) and it ends with an error, or without ever having opened a
window, so that what it printed can be read, it waits for Enter; errors are also written to `logs/tern.log`. A file manager of Linux starts programs
with no terminal: then, if there is a display, the game opens one. It does not when its output was sent to a
file, where it then stays (a session log that already has lines, where errors go too, is not taken for that).

On Windows `tern` is built with the C runtime linked into it (`.cargo/config.toml`), so that neither it nor
what it builds needs anything installed.

## Consequences

- The program is as large as `tern` plus the pak. It has no icon of its own and is not signed; signing it after
  the build appends data after the footer, which is not supported.
- On Linux it needs the C library (glibc) of the system that `tern` was built on, or a newer one, and the
  libraries of ALSA and udev (`libasound.so.2`, `libudev.so.1`), which desktop systems have. Videos still need
  `ffmpeg`.
- Two games share a game folder and saves only when they have the same name and `id`, or the same name and
  neither has an `id`. Adding or changing either after a game is out starts its players with an empty folder.
- `tern` as Cargo builds it holds the paths of the sources it was built from, the user folder of who built it
  among them, and so does every game made from it. Cargo has no stable setting to leave them out that does not
  name that folder, so [DEVELOPMENT.md](../DEVELOPMENT.md#standalone-builds) gives the command.
- What is in a pak is not hidden: it is a zip file.
- The engine inside the program stays under its license ([NOTICE.md](../../NOTICE.md)); the game's own content
  is its author's.
- Old copies in `.cache/` stay until the game folder is removed.
- A build takes the `packages/` of the project with it, once they are what `tern.lock` says
  ([ADR 026](026-packages.md)). Native plugins are not
  packed, and a built game loads none ([ADR 027](027-native-plugins.md)).
