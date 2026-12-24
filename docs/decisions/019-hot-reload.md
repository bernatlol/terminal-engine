# 019 · Reload on save

**Status:** accepted (2026-12-24).

## Context

Saving a `.tern` file of a running game should apply the change without starting the game again and without
losing where the player was. [ADR 018](018-hot-reload-primitives.md) gives the machine the means to move new
code under the references that there are; what to keep and what to take is a decision about the engine.

The difficulty is telling an edit from what the game did. After a minute of play a color may differ from what
the script says because the script was edited, or because the game changed it.

## Decision

### Compare what two runs of the body made

The edited module runs again. What it makes this time is compared with what it made the last time, both as
its body left them, not with what is there now. **What differs was edited and is taken; everything else is
left as the game has it.**

- The main module runs up to the `te.run` or `app.run` that opened the window, where it is stopped with an
  interruption that no `except` or `finally` sees. Calls of `te.run` before that one return at once. Code
  after it is not run.
- `random` starts from the state it had the first time, so a level made at random comes out the same, and
  gets the game's state back afterwards.
- While it runs, timers, tasks, bindings, `on_resize` and connections to signals that there already were are
  only noted. Sounds, saves, the clipboard and writes to files are thrown away. `te.quit()` does nothing.
- If it raises, or does not compile, nothing changes: the error screen shows, and saving again tries again.

### What happens to each thing

| Thing | Rule |
|---|---|
| Function | The function that there was gets the new code. Its variables of enclosing functions stay; new ones come with it. |
| Class | Patched in place, so its objects get the new methods. A class whose base changed is replaced, with a warning. |
| Global with data | Kept, unless its statements were edited. A mesh, material, picture or sound (or a list of them) is also taken when the new run made a different one. |
| Attribute of a class | As a global. |
| Variable of a function that `update`, `draw`, a timer or a signal reaches | Kept, unless the body now leaves something else in it. |
| Object of a class of the script, and node | The one that there was stays, and every reference to the new one is turned to it. Each attribute, and each property of a node, is taken only if the body left it different from the last time. |
| `GridMap` cells and `TileMap` tiles | As a property. |
| New node in the body | Added to the running tree (`ready` runs). |
| Node no longer in the body | Taken out of the tree (`exit` runs). |
| Node that the game took out or freed | Stays out. |
| List that the body filled with nodes | Gets the added nodes and loses the removed ones. |
| Timer of the body | Goes on. One whose time was edited starts again; one that ended with an error is made again; one that the game cancelled stays cancelled; a new one starts; one no longer written is cancelled. |
| Task of the body | Goes on, unless its function was edited or it failed: then it starts again. |
| Binding, connection, `on_resize` | Applied if the body asks for something else than the last time, and taken away if it no longer asks. |
| Settings of `te.run` and `te.App` | Applied if they changed (`fps` only on a restart). |

Nodes are paired with those of the last run by the variables that hold them, then by class, name and
properties, then by class and name.

### Modules, models and errors

- Every imported module of the program is watched. Only the edited one runs again. Its globals follow the
  rules above; what its body registers is added or replaced, never taken away.
- A model loaded with `Mesh.load` is read again when it, a material file or a texture of it changes. A file
  that cannot be read keeps the old shape.
- When a script error is on screen, saving a script applies it and the game goes on. When the program failed
  before it opened a window (after F5), saving starts it again.
- A saved file that runs to its end without reaching its window call (an empty one, for one) only gives its
  functions and classes: nothing else can be told of it.
- `--no-reload` turns all of this off. Headless runs watch nothing; tests say which files changed.

## Consequences

What a reload does **not** keep or apply:

- What the game built while running (in `ready`, in `update`, in a timer) is not built again: it keeps what it
  was made with. Methods it calls are the new ones.
- Code that is already running keeps its old code: a task that goes on, and a lambda or a bound function that
  the game stored while running.
- A statement of the body that was edited gives its global the new value, so whatever state the old one had is
  lost (`score = 0` edited to `score = 10` sets the score). For a node the state stays, as above.
- A global computed from an edited constant (`cells = W * H`) keeps its value unless its own line was edited.
- A list or dictionary that the body fills with plain data or plain objects keeps what it has.
- `from module import NAME` of data keeps the old value; functions and classes follow.
- A body that changes what an imported module holds (appends to its list) does it again.
- A value that depends on the clock, on the size of the screen or on a file that the game writes differs
  between runs, so it is taken as if it had been edited.
- Settings that a body gives the engine itself (screen, theme, physics) are applied again.
- Among nodes of the same class and name that no variable holds, inserting or deleting one can give the state
  of one to its neighbor. A renamed node that no variable holds is replaced. An added node goes last among
  its siblings.
- A `ui.shortcut` that is no longer written stays until a restart.
- Nodes made by the body of an imported module, and what the main module built by calling one, are not built
  again when that module is edited.
- A file outside the project folder is not watched, and neither is a file of a model that did not exist when
  the model was read.

F5 (from the error screen, or with the console open) starts the program again from nothing.
