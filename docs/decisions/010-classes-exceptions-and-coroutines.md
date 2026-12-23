# 010 · Exceptions, classes, generators and coroutines in Tern

**Status:** accepted (2026-12-23)

This record covers classes, exceptions, generators and coroutines.

## Context

The goal is exceptions whose tracebacks "match Python's format", and `docs/LANGUAGE.md` §1 for scripts
that print the same as in CPython 3.14. CPython 3.14 writes under each line of a traceback a line of `^` and `~`
that marks the expression, and keeps a traceback object that scripts can walk. The built-ins of the VM that call
back into Tern (`sorted`, `map`, ...) use the Rust stack, and the first VM stopped them at 500 nested calls.

## Decision

1. **Tracebacks without marker lines.** Tern prints what `python -X no_debug_ranges` prints: the same files,
   lines, names, chaining sentences and messages, without the `^^^^` lines. The tests in `tests/lang/traceback/`
   compare the whole standard error and the exit status with that. The bytecode already keeps the byte range of
   every instruction, so the markers can be added later.
2. **No traceback objects.** There is no `__traceback__` attribute and no `with_traceback`, and `__exit__` gets
   `None` as its third argument. The traceback is kept inside the exception object, so raising it again adds to it,
   as in CPython.
3. **One recursion limit.** Recursion through built-ins reaches 1000 levels like plain calls, as in CPython. A
   script runs on a thread with a stack of 32 MiB (`tern_lang::SCRIPT_STACK_SIZE`), which is reserved address
   space until it is used. Whoever embeds the VM must give it that much. A debug build needs between 16 and
   24 MiB for the deepest case. 64 MiB was tried and left the allocator of glibc too little room under
   `ulimit -v`: a script that filled the memory then often aborted instead of raising `MemoryError`. A new
   kind of recursion (special methods) has to be measured against this stack.
4. **Every type is a class object**, built-in types and built-in exceptions among them. Instances of exception
   classes hold `args`, `__cause__`, `__context__` and `__suppress_context__`.
5. **Exception objects are built when something needs them.** An error that the VM raises is a kind and a message
   until a handler catches it or it has to take a `__context__`, so the errors that `hasattr` or `next` catch
   and drop cost no object.
6. **`try` compiles to a handler table** (`CodeObject.handlers`) and costs nothing when nothing is raised. The
   `finally` clause is compiled once for each way out of its `try`, as CPython does.
7. **Uncaught errors.** `Vm::run` writes the report before it returns, while it can still run Tern code, and the
   error displays it. An uncaught `SystemExit` prints no traceback: `PyError::exit_status` gives the status and
   `tern run` exits with it.

8. **What a class may derive from.** `object`, another class of the program or an exception class. The other
   built-in types cannot be subclassed: it raises `TypeError`, as CPython does for `bool`. `type()` with three
   arguments is not there, and neither are keyword arguments in the class line: the front end
   refuses them, so `__init_subclass__` gets none.
9. **`super()` takes no arguments**, as `docs/LANGUAGE.md` §4 says. It works in methods, class methods,
   functions inside them that have their own first parameter, and comprehensions. The front end refuses
   `super(C, obj)` with a `SyntaxError`; calling `super` with arguments under another name raises
   `NotImplementedError`.
10. **`NotImplemented` is a built-in.** `docs/LANGUAGE.md` did not list it, and a class cannot write `__eq__`
    or `__add__` the way Python does without it.
11. **Special methods are those of `docs/LANGUAGE.md` §6**, looked up on the class and never on the object.
    The others are ordinary methods: there are none for the operators on bits (`&`, `|`, `^`, `<<`, `>>`,
    `~`), and `__reversed__`, `__int__`, `__index__` and `__getattribute__` are not called. `reversed()` of an
    object uses `__len__` and `__getitem__`, and iteration falls back to `__getitem__`, as in Python.
12. **No object internals.** There is no `__dict__`, `__slots__`, `__mro__`, `__bases__`, metaclass or
    `__new__` of the program.
13. **Special methods recurse on the Rust stack** (all but plain calls and the `__init__` that a call of a
    class runs, which use a Tern frame only). The limit of 3 covers them: each path was run 1000 deep in a
    debug build, with 24 MiB to spare out of the 32.
14. **Dictionaries and sets** hold a mark once a key is an object, or holds one. Without it a lookup stays
    inside the heap; with it the machine calls `__eq__` and starts again if the table changed meanwhile.
15. **A suspended generator is a slice of the value stack** moved into its object. `for`, `yield from` and `await`
    resume it on a frame of the machine, so chains of them do not recurse in Rust; built-ins (`list`, `sum`,
    `next`, `send`) resume it recursively, within the limit of 3.
16. **`GeneratorExit` is a built-in**, which `docs/LANGUAGE.md` did not list: `close()` cannot work without it.
17. **A generator is never closed for the program.** When the last reference to a suspended generator or coroutine
    goes, or when the script ends, its `finally` and `with` clauses do not run: the collector has no finalisers.
    CPython runs them. Call `close()` where that matters.
18. **No asynchronous generators.** `docs/LANGUAGE.md` does not list them: `yield` in an `async def`, and a
    generator expression with `await` or `async for`, raise `NotImplementedError` when the script is compiled.
    `async for` and `async with` work with objects of classes. Comprehensions may await.

## Consequences

- There is no `asyncio`: coroutines are driven with `send()`, as the scheduler of the engine does. The
  `RuntimeWarning` for a coroutine that is never awaited is not printed, and generators have no `gi_*` or `cr_*`
  attributes.
- Differences from CPython that remain, besides the marker lines: the `SyntaxWarning` that 3.14 prints for
  `return`, `break` or `continue` inside `finally` is not printed; `add_note`, `except*` and the exception groups
  are not there; a suggestion ("Did you mean") only looks at the names that Tern has, so it can differ when
  CPython would pick a built-in or a method that Tern lacks.
- `finally` clauses copied inside one another, by a `return`, `break` or `continue` in a clause,
  stop at 500 with `SyntaxError: too many statically nested blocks`. CPython has no such limit of
  its own, but takes exponential time on such code and can crash.
- The tuples and slices around an object that is hashed add up across the calls of `__hash__`, to
  the same 1000 as nested comparisons.
- A name that is stored as an attribute stays known to the machine for as long as it lives: a script
  that makes up new attribute names without end grows. A dictionary is the place for such keys.
- `MemoryError` is best effort: the small allocations inside objects and strings are not fallible,
  so a script that fills the memory with them can abort instead.
- Where CPython frees an object as its last reference goes, Tern waits for the collector: identity hashes and
  `repr` addresses differ, and so does the order of a set of objects without a `__hash__` of their own.
- `docs/LANGUAGE.md` §3, §6 and §11 are updated in the same change.
