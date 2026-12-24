# 022 · The Python package

**Status:** accepted (2026-12-24).

## Context

[API.md](../API.md) promises the same `import te` from real Python. The behaviour is already in `te-api`
(ADR 017), which calls scripts through one trait, `ScriptHost`. CPython differs from the Tern machine where a
binding meets it: its collector runs on whatever thread triggers it, it has one lock for all threads, signals
are handled between bytecodes, and nothing can stop a running function from outside without its help.

## Decision

### Build

- `te-py` is a PyO3 extension, `te._core`, plus a package `te` written in Python. `maturin` builds the wheel
  (`engine/crates/te-py/pyproject.toml`); the package is called `terminal-engine`.
- The crate is empty without its feature `python`, which only `maturin` turns on, so that
  `cargo build --workspace` and `cargo test --workspace` need no Python. Checking the binding itself needs
  one: `cargo clippy -p te-py --features python`.
- One binary per system for CPython 3.10 and later (the stable ABI). Free-threaded builds are not covered.
- The wheel is made for the machine that builds it: on Linux it uses the system's ALSA and udev.

### What is in Rust and what in Python

- Rust converts arguments and calls `te-api`, with the messages that Tern gives.
- Node classes, widgets, signals, awaitables and the runner are Python. So every reference that a program
  makes between its objects is one that Python's collector sees: no class of the extension holds a Python
  object, and there is no `__traverse__` to get wrong. The engine holds strong references only to what it was
  given to call, and weak ones to node objects.
- What the engine counts without atomics (node handles, pictures, sounds) belongs to the thread that first
  used `te`. Using `te` from another thread raises `RuntimeError`; vectors and colors of one's own work
  anywhere. A value that the collector frees on another thread waits until the engine's thread takes it.

### Running

- The loop runs with the interpreter released, so that the program's other threads go on. Each call into the
  program takes it again.
- While the engine owns the terminal, `sys.stdout`, `sys.stderr` and the logging handlers on them write to the
  engine's console (F2), and `input()` and `sys.stdin` raise `RuntimeError`. What a C extension writes straight
  to the file descriptor is not caught.
- A thread watches the callback that runs. After a tenth of a second it asks the main thread to look for a
  typed Ctrl+C (`Py_AddPendingCall`), and after `watchdog_ms` it raises `ScriptBlocked`, a `BaseException`, in
  it. Both are delivered between bytecodes. While the callback goes on, the exception is sent again every
  half second, so that a bare `except:` does not defeat it, and from the second time the main thread is also
  sent a `SIGINT`, which ends a wait such as `time.sleep` (only on Unix, with Python's own handler); what
  comes out then is raised as `ScriptBlocked`.
- A second thread, which never takes the interpreter, gives up on a callback that goes on 5 seconds past its
  time: it gives the terminal back and ends the process with status 1. This loses what the program had not
  saved, and is preferred to a terminal left in raw mode that only `kill` ends.
- The child of a fork has none of the engine's threads. If `te` had been used, the child gets a
  `RuntimeError` from it, the engine is left as it is (not dropped), and the streams are the real ones again.
- In the stubs, the classes that `te` hands out without naming are called `_Event`, `_Task`, `_Rect` and so
  on, so that a type checker does not accept `te.Event`, which is not there when the program runs.
- `python -m te run` takes the options of `tern run`, all but `--memory-limit`; a folder means its `main.py`. A program run as `python game.py` opens the terminal
  too; after F5 on the error screen it is read and run again in the same process.
- There is no reload on save.

### One source for what is checked twice

- `tests/conformance/run.py` runs each script in Tern and in CPython without a terminal and compares what they
  print and every picture, byte by byte. It takes the scripts of `tests/engine/`, probes of the whole API in
  `tests/conformance/cases/`, and every example, whose `main.py` sits next to its `main.tern`.
- The type stubs are written by `engine/crates/te-py/stubgen.py` from the reference of `te` that `tern doc`
  and the editors read (`tern-lsp/src/reference.txt`, ADR 021): names, parameters, defaults, results and one
  sentence each. Only the types of the parameters are written in the generator, and it stops if a name of the
  reference is not in the installed package.

## Consequences

- A program that only uses the common syntax and `te` runs the same in both. What differs is the language and
  what surrounds it, listed in §14 of [API.md](../API.md).
- A new name of the API has to be added to `tern-bind`, to `reference.txt` and to the package, and the stubs
  written again; `engine/crates/te-py/tests/test_names.py` fails when the package or the stubs lack one.
- Publishing to PyPI is not done. It needs wheels built on each system (on Linux in a `manylinux` image), and
  `LICENSE` and `NOTICE.md` inside them: neither maturin nor Cargo takes a file from outside the workspace.
