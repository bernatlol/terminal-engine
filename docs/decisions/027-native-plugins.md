# 027 · Native plugins

**Status:** accepted (2026-12-26).

## Context

[DESIGN.md](../DESIGN.md) §5.16 asks for native plugins with a C interface (`tern_plugin_init`), in any
language that makes a shared library, off unless permitted. A plugin is native code that may come from a
stranger with the rest of a project. Once loaded it runs in the process of `tern` and can do anything its
user can: no permission, memory limit, watchdog or interruption holds it. So the one thing that can be
decided is **whether it is loaded**, and that is where the care goes. The rest is kept small.

## Decision

### Consent

A plugin file is loaded only when all of this holds:

1. The project (the folder of the script or one above it with a `tern.toml`) declares `native_plugins = true`
   under `[permissions]`.
2. **The user says yes to that file as it is.** `tern.toml` comes with the project, from whoever wrote it, so
   it is not enough. Before anything of the file is loaded, `tern` asks in the terminal, naming the whole path
   and the SHA-256, saying that a plugin can do anything the user can and that the digest does not cover the
   libraries it needs. A yes is typed with four digits drawn for that question (`4821` once, `a4821` always);
   `n` refuses.
3. It is not a built game.

"Always" is kept in `~/.tern/permissions.toml` under the project folder, the name of the file and its SHA-256.
A file that changed is asked about again, and the question says that it changed; so is the same file in
another folder. "Once" is for the run. A no is not asked about again in that run. Ctrl+C at the question
stops the program.

The program that asks for the plugin also writes to the same terminal, and had it just before. The question is
asked as every question of the engine is (ADR 017): what could hide it is put back, and only what is typed
with it on the screen counts. The digits add to that for the one answer that cannot be taken back: nothing
the program says or has the user do beforehand can produce them, neither "press a and Enter again and again"
nor a picture of a question of its own. It can still tell the user, in words, to type the number that
comes next: against that there is only what the question says.

Where nobody can be asked (`--headless`, `--snapshot`, input or error output that is no terminal) the file is
not loaded, unless it was allowed for good before or the command line gives its digest:
`tern run --allow plugin=SHA256`. The digest, not a path, so that the command allows one file and no other.
The refusal says the digest. While a window is open the engine cannot ask (ADR 017), so a script loads its
plugins at its top, before the window.

Under `tern home` a program runs as a `tern run` of its own in the same terminal ([ADR 028](028-tern-home.md)),
so it asks there as it would anywhere. The script of Home itself loads nothing.

### Where a plugin file comes from

`load_plugin("name")` means `plugins/name.so` (`name.dll` on Windows, `name.dylib` on macOS) of the project,
and nothing else. The name is up to 64 small letters, digits and `_`: no path, no ending. Neither the file nor
`plugins` may be a link, so that what is loaded is where it is seen to be. The current folder, `PATH`, the
folders of the loader and the folder of the script take no part: the loader gets the whole path.

What the file needs besides is its own matter and is not covered by the digest. On Windows it is looked for in
the folder of Windows only (`LOAD_LIBRARY_SEARCH_SYSTEM32`), not beside the plugin, beside `tern`, in the
current folder or on `PATH`: a plugin is built to be self-contained (`-static-libgcc` with GCC). On Linux and
macOS the loader of the system resolves it with its usual rules and whatever run path the plugin was linked
with. A path with a `$` in it is refused on Linux and macOS, where the loader would read `$ORIGIN` or `$LIB`
in it and open another file.

The question can stay on the screen for long, so the file is read and hashed again just before it is loaded,
and nothing is loaded if it is not the one that was allowed. On Windows it is also held open, so that it
cannot be written or replaced, from the moment it is read until it is loaded. Linux and macOS have no such
lock: what can swap the file in the moment between the last hash and the load can write in the project, which
in a folder of the user's own means that it already runs as the user. In a folder that others can write to,
they could. A file is loaded once in a run; if it changes afterwards (F5, reload), it is refused, without asking,
until the program is started again.

A plugin that crashes (a bad pointer, an illegal instruction) ends the program, and the terminal is given back
first if a window is open.

In a project that declares `native_plugins`, the program cannot write into `plugins/` with `open`, `os` or
`te`, whatever `files` lists. This does not replace the question, which is what guards the file.

### In Tern

```python
import te_tern

mathx = te_tern.load_plugin("mathx")
print(mathx.shout("hello"))
```

The module is `te_tern`, not `te`: what only one of the two languages has does not go into `te` (API.md §14).
Loading is a call and not an `import`, so that the place where native code enters is plain to see. It gives an
object with the functions of the plugin as attributes. The errors are `PermissionError` (not allowed),
`FileNotFoundError` (no such file), `ImportError` (not a library, not a plugin, another version) and
`ValueError` (a wrong name).

### The C interface

The header is [`include/tern_plugin.h`](../../include/tern_plugin.h), and
[`examples/plugin`](../../examples/plugin) is a plugin in C with the script that uses it. The library exports
`const tern_plugin *tern_plugin_init(uint32_t abi)`, which gives the version it was built for, and a table of
names and functions.

- **Version.** The first field of what `tern_plugin_init` gives is the version, in every version. `tern` reads
  nothing else of a description with another one and refuses the plugin. The version changes when a plugin
  built before would stop working. (A library can run code as soon as it is loaded, before its version is
  known: the yes of the user covers that.)
- **Values.** None, bool, 64-bit int, double, UTF-8 string (with its length), bytes and list, in a tagged
  union. A script passes None, `bool`, `int`, `float`, `str`, and lists and tuples of these, which arrive as
  lists; anything else is a `TypeError` and the function is not called. Tern has no `bytes` type, so bytes
  never arrive: a plugin may return them, and the script gets a list of ints. No dictionaries, objects,
  keyword arguments or calls back into the script.
- **Errors.** A function returns 0, or the kind of exception (`RuntimeError`, `ValueError`, `TypeError`) with
  the message as its result.
- **Memory.** The arguments are of `tern` and valid during the call. What a result points at must stay valid
  until the function returns: `tern` copies it at once. It is static data, data of the arguments or memory
  from `call->alloc`, which `tern` frees after the copy. Nothing allocated on one side is freed by the other.
- **Unwinding.** No C++ exception, Rust panic or `longjmp` may leave a function. One that unwinds out ends the
  program.
- **Checks and limits.** A result of an unknown kind, a length with no data, text that is not UTF-8, lists
  more than 32 deep (which a list that holds itself is), more than a million items (bytes count as items) or
  64 MB of text is a `RuntimeError`; a table of functions with a wrong name, a name twice or a missing
  function is an `ImportError`. Arguments have the same limits, as a `ValueError`. This catches mistakes of a
  plugin; a pointer to the wrong place still crashes the program.
- **Threads.** Functions are called on the thread of the script, one at a time. A plugin is never unloaded,
  and keeps what it holds across F5.

### Built games

`tern build` does not put plugins in a game, and a built game, the `.ternpak` or the program, loads none.
Loading a library out of a pak means writing a program to the disk and running it, which ADR 025 rules out
(antivirus programs rightly dislike it), and a file beside the game would be code that did not come with it.
The build leaves the libraries in `plugins/` out and says so, and warns when `tern.toml` declares
`native_plugins`. A game that can do without can catch the `PermissionError`.

### Packages

A package cannot turn plugins on, since it brings no `tern.toml`, and a library inside a package is never
loaded: only `plugins/` of the project is. The code of a package can call `load_plugin` as the code of the
project can, under the same two conditions, and the functions of a loaded plugin are there for all the code of
the program (ADR 026).

### Python and the prompt

The Python package has no plugins: Python loads native code with its own tools (`ctypes`, extension modules),
which `tern.toml` does not govern. `tern repl` has neither `te` nor `te_tern`.

## Consequences

- A project that uses a plugin cannot be played as a built game with it, and its user is asked once per file
  and folder, and again after every rebuild of the plugin.
- Someone who answers yes, or copies an `--allow plugin=` from somewhere, runs that code with no limit. There
  are no signatures.
- `tern` does not build plugins: the project, or its author, does.
- macOS has not been tried.
