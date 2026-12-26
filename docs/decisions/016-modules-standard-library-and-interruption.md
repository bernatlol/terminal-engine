# 016 · Modules, the standard library, the prompt and the limits of a script

## Context

Tern scripts have to import their own files, use a part of Python's standard library that behaves like
CPython 3.14's, and run inside a program (the engine) that must be able to say what a script reaches, stop
one that does not end and keep it from taking all the memory.

## Decision

**Modules.** A name is looked for in the folders that the host sets (the script's and the project's), then in
the standard library, then among the native modules of the host, then in the `packages/` of the project
([ADR 026](026-packages.md) moved it from before the standard library to last). `sys`, `math`,
`time`, `itertools` and `__future__` are never taken from a file, as CPython builds them in. Names of files
must match letter for letter, so that a project that works on Windows works elsewhere. There are no
namespace packages and no `sys.path`: the host decides the folders. For the same reason the folder of a
package is remembered by the interpreter and not read from `__path__`, which a script can set to anything.

A module is collected like any object once nothing reaches it: not `sys.modules`, a function or a
generator of its code, or the host that loaded it. This matters beyond reloading, since `dataclass` and
`__annotations__` compile code in modules of their own.

**Standard library.** Each module is native Rust, a source written in Tern and compiled in the binary, or
both. The frames of the Tern part are marked hidden: they do not show in tracebacks and do not count
towards the recursion limit, so that a script sees what it would see of a function written in C. What
CPython does in C and a script can tell (the Mersenne Twister, the order of a heap, `json`'s text) is
reproduced, and compared with CPython by the tests.

**Regular expressions** run on `regex-automata`, behind our own reading of Python's syntax and its error
messages. It matches in linear time, so backreferences, lookaround, possessive repeats and atomic groups
are not there: they raise `PatternError`.

**Objects.** The library needs a few things the language core did not have, kept as narrow as it can:
named tuples are tuples that carry their class; `defaultdict`, `OrderedDict` and `Counter` are kinds of
`dict`; a class may carry a second class that answers for it (what `enum` and `typing.Generic` use, not
metaclasses that scripts can write); members of an `IntEnum` hold the int they stand for; and `dataclass`
compiles the `__init__` of a class from source, as CPython does.

**Interruption.** The hook of the host is also asked while native loops run, in proportion to the items or
bytes they work over, while `time.sleep` waits and while `input` waits for a line. A tuple keeps its hash
once computed, as in CPython, so that hashing shared structures takes no more than their size. What it raises passes every `except`, `finally` and `with`, so that a script
cannot hold on. `tern run` and `tern repl` use it for Ctrl+C: the traceback ends in `KeyboardInterrupt`,
`tern run` exits with 130 and the prompt goes on. A third Ctrl+C with nothing stopping ends the process.

**Memory.** The host may set a limit for the estimated size of the objects of a script. When what survives
a collection is over it, or one allocation would go over it, the script gets a `MemoryError`, which it can
handle with a quarter of the limit more to do so. If what survives is over that quarter too, the
`MemoryError` passes every `except`, `finally` and `with`, as an interruption does: a script that catches
the error and goes on filling memory would otherwise have no bound. Native code that builds many objects at
once (`split`, `findall`, `json.loads`) stops by itself at the same point. It is not a limit for the
process: the memory of the interpreter and of the engine is not counted, and what the script has not yet
dropped or the collector not yet freed can pass it by a margin. `tern run` and `tern repl` set 1 GB; the
library sets none.

**The host** sets the folders of `import`, registers native modules and classes, gives `sys.argv` and the
seed of `random`, replaces `sys.stdout` and `sys.stderr`, reads the lines of `input` itself or makes it
raise, may refuse any path that `open`, `os` and `os.path` are asked for, and may say which variables of
the environment `os.environ` holds (`os.getenv` and `os.path.expanduser` read that dictionary, and
changing it does not change the environment of the process). The permission hook does not
hold back `import`, which only reads the folders that the host set.

## Consequences

Known differences from CPython:

- A module has only the names of the table in LANGUAGE.md §10. What is missing raises `AttributeError`.
- Files are UTF-8 text. There is no `bytes`, so no binary files.
- On Windows a failed call of `os` says `[Errno N]`, where CPython says `[WinError N]` and the words of
  Windows, and an `OSError` has no `winerror`. For what is not found, denied, already there, a directory, not a
  directory or a directory that is not empty, N and the words are those of the C library of Windows; any other
  failure has the number of Windows in N and its message, ending in `(os error N)`.
- What is written to a file that is not closed reaches the disk when the script next opens or looks at a
  path or imports a file, when it ends, or when the collector frees the file: not, as in CPython, at the
  moment its last reference goes.
- `json` reads and writes only 64-bit integers (`OverflowError` beyond) and has no `cls=`.
- Most of what `itertools` gives are generators, so their type and `repr` are not CPython's.
- `int | None` and `list[int]` are made by `typing`: their type is a class of that module, not
  `types.UnionType` or `types.GenericAlias`. Of the built-in classes and those of `collections`, only `list`,
  `dict`, `set`, `tuple`, `frozenset`, `type`, `deque`, `defaultdict`, `Counter` and `OrderedDict` can be
  subscripted.
- `deque`, `Counter`, `defaultdict` and `OrderedDict` cannot be subclassed.
- Annotations are evaluated with the globals of their module: in a `dataclass` inside a function, a type
  or an alias of `ClassVar` that is local to the function is not seen.
- There is no `typing.NamedTuple`, no `Flag` or `StrEnum`, no `slots` or `InitVar` in `dataclass`, and no
  `functools.cached_property` or `cmp_to_key`.
- A script cannot catch the interruption of its host, where CPython's `KeyboardInterrupt` can be caught,
  nor a `MemoryError` once far over the limit.
- A single search of a regular expression is not interrupted in the middle.

The permissions that `tern.toml` will declare are a permission hook away, but are not built.
