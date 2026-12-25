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
  only noted; a signal of an object that there was counts as one that there was, even if it is met for the
  first time. Sounds, saves, the clipboard and writes to files are thrown away, and a file that the body
  leaves open for writing cannot be written afterwards (`OSError`). `te.quit()` does nothing.
- If it raises, or does not compile, nothing changes: the error screen shows, and saving again tries again.
- **A file is applied whole or not at all.** If a class of the new body cannot take the place of the one
  there is (its base classes changed, its objects would be of another kind, as when it becomes an exception,
  or the fields of a named tuple changed), nothing is applied. The screen says so: F5 starts the program
  again with the change, or taking the change back and saving goes on.

When it is not sure what a thing is, a reload keeps what the game has. A save that changes only comments or
layout takes nothing from the run but the new functions and methods: no data, no node and nothing registered
changes.

### What happens to each thing

| Thing | Rule |
|---|---|
| Function | The function that the body made the last time gets the new code, whatever the game has put in the global since. Its variables of enclosing functions stay; new ones come with it. |
| Class | Patched in place, so its objects get the new methods. One that cannot be refuses the whole file, as above. |
| Global with data | Kept, unless its statements were edited. A mesh, material, picture or sound (or a list of them) is also taken when the new run made a different one. |
| Object that an edited statement made otherwise | It takes the place of the old one wherever the program still has what the body put there, such as another global or a list. Where the game has put something else, that stays. |
| File that the program has open | It stays the one it was, even if its line was edited; the console says so. |
| Attribute of a class | As a global. |
| Variable of a function that `update`, `draw`, a timer or a signal reaches | Kept, unless the body now leaves something else in it. |
| Object of a class of the script, and node | The one that there was stays, and every reference to the new one is turned to it. Each attribute, and each property of a node, is taken only if the body left it different from the last time. |
| `GridMap` cells and `TileMap` tiles | As a property. |
| New node in the body | Added to the running tree (`ready` runs). |
| Node no longer in the body | Taken out of the tree (`exit` runs). |
| Node that the game took out or freed | Stays out. |
| List that the body filled with nodes | Gets the added nodes and loses the removed ones. |
| Timer of the body | Goes on, as the timer of the same function and the same objects (that of its method, those its function or coroutine holds). One whose time was edited starts again; one that ended with an error is made again; one that the game cancelled stays cancelled; a new one starts; one no longer written is cancelled. |
| Task of the body | Goes on, unless its function, written in the same file, was edited or it failed: then it starts again. |
| Handle of a timer or a task that the program keeps | It goes on standing for what takes the place of its timer or task, so that `cancel()` still stops it. |
| Binding, connection, `on_resize` | Applied if the body asks for something else than the last time, and taken away if it no longer asks. |
| Settings of `te.run` and `te.App` | Applied if they changed (`fps` only on a restart). |

Nodes are paired with those of the last run by class, name, properties and attributes, then by class and
name; the variables and list places that hold them decide between those that are alike. A node that a global
holds itself may also have been renamed. Objects of a list are paired by what they are made of, then by
their place unless their `name` differs. The objects of a set, which has no order to go by, are paired by what
they are made of.

### Modules, models and errors

- A task whose `async def` is in another file than the `te.spawn` that started it goes on with its old code
  after that file is edited, until F5; the console says so.
- Every imported module of the program is watched, and so is the file of a module that an edit imports and
  that is not there yet. Only the edited one runs again. Its globals follow the
  rules above; what its body registers is added or replaced, never taken away.
- A model loaded with `Mesh.load` is read again when it, a material file or a texture of it changes. A file
  that cannot be read keeps the old shape.
- When a script error is on screen, saving a script applies it and the game goes on. When the program failed
  before it opened a window (after F5), saving starts it again.
- A `ready` that failed is not run again for its node, so saving cannot mend it. If it failed before the
  first frame, saving starts the program again; later, the screen offers only F5. (This goes by the name: it
  is the same for any function called `ready`.)
- A body that runs again is stopped as blocked after three times the watchdog's time (six seconds unless
  the project says otherwise).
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
  between runs, so it is taken as if it had been edited. So do the values that come from `random` after a
  call of it that an edit adds or removes: a node placed with them goes back to where the body puts it.
- A timer, task or connection whose objects no global or node holds is told apart by what they are made of.
  If that was edited, it starts again with a new object.
- Lambdas that hold nothing and are registered alike are told apart by the order they are written in: adding
  one before another can leave the handle of the old timer with the new one.
- A module that is no longer imported stays watched, and a mistake saved in it still shows.
- Settings that a body gives the engine itself (screen, theme, physics) are applied again.
- Among nodes of the same class and name that were made alike, inserting or deleting one can give the state
  of one to its neighbor. A renamed node that no global holds is replaced. An added node goes last among its
  siblings, and last in a list that the body fills: the order of the list the game has is not changed.
- Editing the line of a list, or renaming a list that was filled with `append`, builds it again as written: a
  node that the game had removed and freed can then be in the list once more, though not in the tree. F5 starts
  again.
- Renaming a function or a class while the body still calls the old name is not noticed until that call runs
  or the game starts again.
- A `ui.shortcut` that is no longer written stays until a restart.
- Nodes made by the body of an imported module, and what the main module built by calling one, are not built
  again when that module is edited.
- A file outside the project folder is not watched, and neither is a file of a model that did not exist when
  the model was read.

F5 (from the error screen, or with the console open) starts the program again from nothing.
