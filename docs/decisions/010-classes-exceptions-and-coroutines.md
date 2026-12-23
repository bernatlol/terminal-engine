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
    `__new__` of the program. Assigning `__class__` or `__dict__`, or the `__bases__` of a class, raises
    `NotImplementedError`: kept as one more attribute, it would change nothing and say nothing.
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

19. **Inline caches without shapes.** Each attribute name of a code object has one cache for loads, one for
    stores and one for the method of a built-in type. An entry is checked against the number of the class and an
    epoch per name that any write or delete of that name in any class advances, so no class has to know its
    subclasses. The attributes of an object stay a list of name and value, indexed by name past 16; the cache
    remembers a position and checks the name there. That is one comparison, as a shape check would be, and needs
    no transition tables. A class that keeps writing one of its attributes only spoils the caches of that name.

## The embedding interface

The engine will be the host: it keeps script objects across frames, calls into scripts and adds `te`.

20. **The host never holds a `Value`.** It holds a `HostValue`: a copy for numbers, strings and constants, and a
    `Handle` (a root, freed when its last clone is dropped) or a `WeakHandle` for objects. Using a handle with
    another machine panics, and so does the id of a module. A string is a copy, so `identical` and `unkeep` compare
    its text. `Vm::keep` makes an object keep another alive in a way the collector sees, so that cycles through it
    are still freed; a payload of Rust is not traced.
21. **Calls are re-entrant.** A native function may call into scripts while its own script runs; each host call puts
    the machine back as it was, and gives a `ScriptError` (the traceback text, the frames, the class of the error
    and the exception object). `Vm::reraise` passes it on with the same exception object. The texts are written as
    the error leaves the call, so a `__str__` of the script runs there once, even if the error is then passed on and
    caught; CPython runs none. A native function that only passes errors on calls with `Vm::call_from_native`, which
    writes nothing. `Vm::run`, which gives a `PyError`, is re-entrant too. A panic of a native function goes on to
    the host with the machine put back too, so a host that catches it can keep using it; a coroutine that was
    running is over. `Vm::throw` reaches what the coroutine awaits, as `throw()` of a script does. Of the errors that
    nobody catches, only a `SystemExit` asks the host to leave: a `KeyboardInterrupt` that a script raises is an
    ordinary one.
22. **Native classes are class objects.** Their methods bind like functions, their properties are `property`
    objects, their operators are the special methods, and scripts cannot change their attributes. Their methods and
    property functions refuse, as CPython's do, to be called on anything but an object of the class or of one
    derived from it, also when reached through the class (`Node.add(1, 2)`): a native may take its first argument
    for granted. A class says whether scripts may derive from it and whether its own instances take attributes of
    the script. `__init__` parses the arguments; the payload is made without them, so a subclass can have an
    `__init__` with other parameters. The code that makes a payload may call into scripts: `__init__` is looked up
    after it. A *bind hook* gives each object its own value for a class attribute, which a `Signal` in a class body
    needs; `super()` gives that value too.
23. **Interrupting** raises an error that no `except`, `finally` or `with` sees. It comes from a hook asked every N
    backward jumps, calls and items of native loops, or from a native function. Every turn of a loop is such a jump,
    those of a comprehension that keeps nothing too. A `__str__` that is stopped while an error is being written
    makes that error an interruption. A single long operation of a built-in on a huge value is not interrupted while
    it runs.
24. **Not here:** the operations of hot reload (running a body in an existing module aside), a macro that
    converts Rust types, and `import`, which will be connected to the module registry.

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
