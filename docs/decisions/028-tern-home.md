# 028 · Tern Home

**Status:** accepted (2026-12-26).

## Context

[DESIGN.md](../DESIGN.md) §5.16 asks for a desktop inside the terminal, written in Tern: games, apps, a file
explorer, the viewers, the browser, the music player and a code editor, all opened and closed without
leaving the terminal. Three things are not given by the engine:

- A script cannot start a program, and it should not be able to: a general "run this" would undo the
  permissions of every script that had it.
- A file explorer reads whatever folder the user walks into, while a script is limited to what its
  `tern.toml` says and to what the user answers.
- `te.fs.write_text` writes over a file in place, so a save that fails half way loses it.

## Decision

### A loop outside the script

`tern home` runs a Tern program that is kept inside the `tern` program itself (`tern-cli/home/home.tern`).
To open something, the program asks for one of a few actions on a path and closes its window. The command
then runs the matching `tern` command as a process of its own in the same terminal, waits for it, and runs
the program again, handing it back the state it left (the section, the selection, the folder, the file in the
editor).

| Action | What runs |
|---|---|
| `run` | `tern run` of a project folder or a `.tern` script |
| `view` | `tern view` of a picture, video, sound or model |
| `web` | `tern web`, at its start page or on a file |
| `music` | the music player of the examples |
| `doctor` | `tern doctor` |

The script names neither a program nor an option: the command is made in Rust, from the action and the path.

### A module for this program only

What the program needs is in the module `te_home` ([API.md](../API.md) §15). The command adds it to the one
machine that runs its own script. It is not part of `te`, no `tern.toml` key or answer gives it, and in any
other script `import te_home` raises `ModuleNotFoundError`. The program imports nothing from disk, so no
file that lies in some folder can pose as one of its modules.

### Folders, and what is opened from them

Home is a part of `tern` that shows the user's files, as any file browser does. It lists a folder when the
user goes there and reads a file when the user opens it in the editor. Nothing of this is a permission:

- **What is opened gets nothing from Home.** A program runs with its own `tern.toml`, asks its questions as
  always, and no answer is saved on its behalf.
- **One thing is granted, and only when asked for.** M on a song or a folder opens it in the music player,
  which may then read that path, this once: the same as dropping it on `Music player.bat`, without leave to
  write. On anything else, Home first asks whether to play the folder shown, and says that the player may
  read all of it. For this `tern run --allow` also takes `read=PATH` besides `files=PATH`.
- **A program that no `tern.toml` limits is asked about first.** It reaches whatever its user does, so Home
  says so before it runs one, from Files, from My projects or from the editor, once for each path while Home
  runs. Whether it is limited is decided by the code that `tern run` uses, not by the folder having a
  `tern.toml`: a `main` outside the project, a script that is a link to elsewhere or a `tern.toml` that
  leads nowhere leave it unlimited.
- A link that leads to another computer is not followed, as in scripts
  ([ADR 017](017-engine-api.md)).

The projects that the user adds are kept in `~/.tern/home.toml`: folders, not permissions.

### The editor

The text field of the interface has no carriage returns, shows tabs as spaces and drops other control
characters, so Rust keeps the file as it was read:

- Saving writes the lines that were not edited byte for byte. An edited line is put next to the line it
  was, and what was not changed of it, tabs and indentation included, is written as the file had it. It
  takes the line ending of the file. A new line is indented with tabs if most indented lines of the file
  are: a single tab in a string or on a blank line does not count. A byte order mark stays.
- A tab typed in the editor writes spaces; only indentation becomes tabs again.
- The new contents go to a file next to the old one, which then takes its place: a save that fails, for
  any reason, leaves the old file and keeps the text in the editor. A file marked read-only is not replaced.
  A link is followed, so it stays a link.
- A file that changed on the disk since it was read is not written over without asking.
- Only UTF-8 text files up to 1 MB are opened.

In the text, Tab indents (`tab_indents`, [ADR 014](014-ui-widgets.md)), so that pasted code, which arrives
as keys where the terminal does not mark a paste, presses no button. Shift+Tab leaves the text for the
buttons and Esc closes the file; a line under the buttons says so.

There is no syntax highlighting: a field is drawn in one style. There are no line numbers either.

### The terminal

- Each program gives the terminal back as under `tern run`. Home also remembers the modes of the terminal
  and puts them back, and after one that was killed or crashed it leaves the screen and the mouse reports
  that may have been left on.
- Ctrl+C belongs to what runs: the command ignores its own copy meanwhile.
- After a program that failed, and after one of the user's that never opened a window, the command waits
  for Enter, so that what was printed can be read before Home covers it. For the second case it sets
  `TERN_HOME_WAIT`, which `tern run` obeys.
- In the editor Ctrl+C does not leave: it is what many people press to copy. The window opens again with
  the text as it was.

### Where the examples are

Home looks for `examples/tern` in the folder named with `--examples`; else in the folder of the `tern`
program, in the repository whose `engine/target` folder the program is in, and where it was built. It does
not try every folder above the program, one of which may be anybody's to write in, and never the current
folder, which may be a download of anybody's.

### Logs

Home starts in whatever folder the user is in, so its log is `~/.tern/logs/tern.log`, and so is that of the
examples, the viewers, the browser and the doctor that it opens. A program of the user's own runs from its
folder and logs there, as under `tern run`.

## Consequences

- One program at a time runs, and the screen changes to the normal one for a moment between them.
- Home starts again from its state each time: the cursor of the editor goes back to the start of the file.
- Closing the terminal window loses what was not saved in the editor.
- A program that is moved away from the examples has no games or apps to offer, only files and projects,
  until `--examples` names them.
- The list of games and apps is written in the script: an example that is added needs its line there (a test
  says so).
