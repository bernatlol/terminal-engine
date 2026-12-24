# 018 · What the machine gives a host that runs an edited module again

## Context

`docs/LANGUAGE.md` §9 plans a hot reload that runs a module again and replaces the code of its functions
and classes while keeping instances and state. A program in the middle of a game holds references to the
old functions and classes everywhere: the host that calls `update`, instances, closures, containers. The
machine needs a way to move new code under those references. Which values to keep is for the program that
embeds Tern to decide, since only it knows its own objects.

## Decision

The embedding interface (`vm/reload.rs`, `fingerprint.rs`) gives primitives, not a policy.

- **A new body in the same module.** `compile_body` compiles with the module's global names, which keep
  their places, so old code goes on reading them; `run_body` runs it there. Globals can be listed, kept
  (`snapshot_globals`) and put back one by one or all at once, which also undoes a body that failed.
- **What was edited.** `fingerprints` hashes the syntax tree, without positions or comments, per top-level
  name, class attribute and function, keeps the top-level `name.attribute = value` statements apart, and has
  one for the whole module, which tells a save that changes only comments or layout.
  The usual rule: keep the live value of data whose statements did not change, take the new one if they did.
- **Functions** keep their object and get the new code (`replace_code`). The variables they closed over stay,
  so the state of a function made inside another survives. That is only possible when the new code uses no
  variable of an enclosing function that the old one did not.
- **Classes** keep their object and get the new attributes (`patch_class`), so instances and subclasses see
  the new methods. Methods are matched by qualified name and take the new closure, since the state of a
  method is in its object and `dataclass` writes what it knows about the fields into closures. Members of an
  enumeration keep their objects and take the new values. Names between two underscores that are gone are
  deleted: a decorator that is taken away takes its `__init__` and `__eq__` with it. A class whose base
  classes or kind of object changed cannot be patched, since the order in which methods are looked for is
  not rewritten. `patch_refusal` says so beforehand, for the classes written inside too, and `substitutable`
  whether one object can stand for another, so that a host can apply all of an edit or none of it.
- **For a host that keeps state** there are also: `adopt_code`, which gives a function new code and keeps the
  variables both versions use, so that a new one can be added; the cells of a function's variables, to share
  or set them; the attributes of an object and the settable properties of a native one; the ids of the objects
  that there are, to tell the ones a body makes; the local variables of a coroutine that has not started,
  which say what a task is about; and which module's body is running.
- **New objects give way to old ones** (`substitute`): every reference in the heap, the stack and the
  handles of the host to the second run's functions, classes or objects is rewritten. Dictionaries and sets
  whose keys change are built again. Weak handles are left alone: each stands for one particular object.
- **The rest of what a reload touches**: the state of `random`, so that a level made at random comes out the
  same; a permission hook that can answer `Discard`, so that code that runs twice does not write twice;
  notice of the attributes written on classes and on the host's objects, to know which methods are
  overridden; and a way to end a body early from a native function, with the interruption that no `except`
  or `finally` sees.

## Consequences

- What is running keeps its code: a suspended coroutine finishes as it was written, and a traceback of it
  shows the old lines.
- `from module import name` of plain data stays as it was; functions and classes imported that way follow,
  since their objects are the ones that changed.
- Instances do not get fields that a new `__init__` would add.
- A key that is already in a dictionary keeps the hash it was stored with when an edit changes `__hash__`.
- A file that a body opens while writes are discarded goes on discarding for as long as it is open.
  `seal_discarded_files` makes writing one an `OSError` instead, so that nothing is lost without a word.
- `substitute` walks the whole heap. It is meant for the moment of a reload, not for every frame.
- Tern has no `bytes`, so the host cannot make them either.
