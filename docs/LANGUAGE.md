# Tern — language specification

> Name: **Tern**, extension `.tern` (see [DESIGN.md](DESIGN.md) §1).
> This specification is **closed**: what does not appear here is not implemented without an ADR in
> `docs/decisions/`.
> Not all of it is built yet: parts of the `te` module are still missing, and smaller parts that are not built are
> marked as planned (see the [roadmap](../ROADMAP.md)).

## 1. Goal

Tern **is a subset of Python 3**, with the same behavior, plus a game runtime.

- Golden rule: **a Tern script that does not use `te` must print exactly the same in CPython.**
  The version followed is CPython 3.14, its Unicode data included. This is checked with differential
  tests (`cargo test` and `scripts/diff_python.ps1`).
- A script that uses `te` must work the same in CPython with the `te` package (planned, not published yet).
- No new syntax is added. Everything specific to the engine goes in the `te` module (see `API.md`).

## 2. Lexical structure

- UTF-8 encoding. Unicode identifiers (you can write `Δt`, `café`).
- Significant indentation: INDENT/DEDENT tokens. Mixing tabs and spaces in an ambiguous way raises
  `TabError`, as in Python.
- Comments with `#`. Docstrings: a string as the first statement.
- Lines are joined implicitly inside `()`, `[]` and `{}`, and with `\` at the end.
- Literals:
  - Integers: `123`, `1_000`, `0x1F`, `0o17`, `0b101`.
  - Floats: `1.5`, `.5`, `1e-3`, `1_000.5`; `inf` and `nan` only via `float("inf")`.
  - Strings: `'…'`, `"…"`, `'''…'''`, `"""…"""`, prefixes `r` and `f` (and `rf`). Python escapes,
    including `\u`, `\U` and `\N{...}` (the last one optional in the first version).
  - Full **f-strings**: expressions, `!r`/`!s`, format specifiers (`{x:>8.2f}`) and
    nesting.
  - `True`, `False`, `None`.
- **Left out**: `bytes` (`b''`), complex numbers (`1j`) and the `u` prefix.

## 3. Built-in types

| Type | Notes |
|---|---|
| `NoneType`, `bool` | `bool` inherits from `int` as in Python (`True + 1 == 2`). |
| `int` | **Signed 64-bit**. On overflow, `OverflowError` (this would not happen in Python; documented as a difference, and the differential tests avoid it). Optional: big integers in the future. |
| `float` | f64. `repr` identical to Python's (the shortest representation algorithm). |
| `str` | Immutable, UTF-8 internally, indexed by **code points** like Python. |
| `list`, `tuple`, `dict`, `set`, `frozenset` | `dict` keeps insertion order. |
| `range`, `slice`, `enumerate`, `zip`, `map`, `filter`, `reversed` | Lazy, as in Python. |
| `function`, `method`, `builtin_function`, `type`, `module`, `generator`, `coroutine` | |
| `object` | Base of all classes. |
| `Exception` and its hierarchy | `BaseException` › `Exception` › `ArithmeticError` (`ZeroDivisionError`, `OverflowError`), `LookupError` (`IndexError`, `KeyError`), `ValueError`, `TypeError`, `NameError` (`UnboundLocalError`), `AttributeError`, `ImportError` (`ModuleNotFoundError`), `RuntimeError` (`RecursionError`, `NotImplementedError`), `StopIteration`, `StopAsyncIteration`, `AssertionError`, `OSError` (`FileNotFoundError`, `FileExistsError`, `IsADirectoryError`, `NotADirectoryError`, `PermissionError`), `SyntaxError` (`IndentationError`, `TabError`), `EOFError`, `MemoryError`, `KeyboardInterrupt`, `SystemExit`, `GeneratorExit`, `TimeoutError`. |

The engine types (`vec2`, `vec3`, `color`, nodes…) live in the `te` module; they are not built-ins.

As in CPython, the hash of a `str` is keyed with a number that each process draws for itself, so that nobody
can choose keys that all collide: the order of a set of strings differs from run to run. A run that has to be
repeatable (headless, or with `--seed`, of a program whose `tern.toml` does not ask for the network) uses a
fixed key instead. Numbers, tuples and frozensets hash as in CPython, except in a program that asks for the
network: there tuples, slices and frozensets are mixed with a secret too, since what is in them may come from
somebody else.

Two more differences from CPython, both in corners:

- A NaN is a value and not an object of its own: `float("nan") is float("nan")` is `True`, so sets,
  dictionaries and `==` on containers treat two NaNs as one.
- Recursion stops at 1000 frames, as in CPython, also when it goes through a built-in (the `key` of
  `sorted`, the function of `map`…).

## 4. Statements

All with Python semantics:

- Expression, assignment (including multiple `a = b = 0`, unpacking `a, *rest = xs`, assignment
  to an attribute, index or slice), augmented assignment (`+=`, `-=`, `*=`, `/=`, `//=`, `%=`, `**=`, `&=`,
  `|=`, `^=`, `<<=`, `>>=`, `@=`) and annotations (`x: int = 3`; the annotation is stored but not
  checked at run time). `tern check` does a basic static check: it reports a literal that does not fit
  `int`, `float`, `str`, `bool`, `list`, `dict`, `set`, `tuple`, `object`, `None` or a `|` union of
  them, in an annotated assignment, a parameter default, a `return`, or an argument of a module
  function. `None` as a value and every other annotation are left alone. When an annotation is evaluated,
  `int | None` is a union, which `isinstance` accepts, and `list[int]` is allowed for `list`, `dict`, `set`,
  `frozenset`, `tuple`, `type`, `deque`, `defaultdict`, `Counter` and `OrderedDict`, as in CPython.
- `if`/`elif`/`else`, `while`/`else`, `for`/`else`, `break`, `continue`, `pass`.
- `def` (positional parameters, defaults, `*args`, keyword-only after `*`, `**kwargs`,
  positional-only with `/`, annotations), `return`, `lambda`, decorators.
- `class` (**single** inheritance, `super()` without arguments), class decorators.
- `try`/`except` (with a tuple of types and `as`)/`else`/`finally`, `raise`, `raise X from Y`.
- `with` (`__enter__`/`__exit__` protocol) and `async with` (`__aenter__`/`__aexit__`).
- `import a.b`, `import a as b`, `from a import b, c as d`, `from . import x` (relative inside a
  package). `from x import *` is **not** supported (it is ambiguous for the LSP).
- `global`, `nonlocal`, `del`, `assert`.
- `async def`, `await`, `async for` (for engine coroutines, see §8).
- `yield`, `yield from` (generators).
- `match`/`case`: **not in the first version** (optional later with an ADR).

## 5. Expressions and operators

Python 3 precedence and associativity:
`lambda` < `if-else` < `or` < `and` < `not` < comparisons (chained: `0 < x < 10`; `in`,
`not in`, `is`, `is not`) < `|` < `^` < `&` < `<<` `>>` < `+` `-` < `*` `@` `/` `//` `%` < unary
`+` `-` `~` < `**` < `await` < primaries (call, index, slice, attribute).

- List, dict and set comprehensions, and generator expressions (with their own scope).
- Slicing with a step (`xs[::-1]`).
- The `@` operator is reserved for multiplying `te` matrices and vectors.
- Walrus operator `:=`: **yes** (it is cheap and people use it).

## 6. Classes and special methods

Single inheritance; instance attributes go in a per-object dictionary (hidden *shapes* in the future
to speed things up). A class derives from `object`, another class of the program, an exception class or the
classes of the standard library made for it (a `namedtuple`, `Enum`, `IntEnum`, `random.Random`,
`typing.Generic`, `typing.Protocol`); the other built-in types cannot be subclassed. The built-in `NotImplemented` is there for the methods that
cannot answer. Special methods are looked up on the class, not on the object. Supported special methods
(all others are ignored):

`__init__`, `__new__` (only for native classes), `__repr__`, `__str__`, `__format__`, `__eq__`,
`__ne__`, `__lt__`, `__le__`, `__gt__`, `__ge__`, `__hash__`, `__bool__`, `__len__`,
`__getitem__`, `__setitem__`, `__delitem__`, `__contains__`, `__iter__`, `__next__`, `__call__`,
`__getattr__` (not `__getattribute__`), `__setattr__`, `__delattr__`, `__enter__`, `__exit__`, `__aenter__`,
`__aexit__`, `__aiter__`, `__anext__`, `__add__`,
`__sub__`, `__mul__`, `__matmul__`, `__truediv__`, `__floordiv__`, `__mod__`, `__pow__`, `__neg__`,
`__pos__`, `__abs__`, their `__r*__` and `__i*__` versions, `__await__` and `__init_subclass__`
(optional). The functions of `math` and `float()` also ask `__float__` and `__index__`, and `floor`,
`ceil` and `trunc` ask `__floor__`, `__ceil__` and `__trunc__`.

Built-in decorators: `property` (with `.setter` and `.deleter`), `staticmethod`, `classmethod`.
`dict` and `set` use `__hash__` and `__eq__`. There are no methods for the operators on bits, and
`__reversed__`, `__dict__` and `super()` with arguments are not supported (ADR 010).
`dataclasses.dataclass` is included in the stdlib (very useful for games).

**Left out**: multiple inheritance, metaclasses, `__slots__`, custom descriptors (beyond
`property`), `__getattribute__` and keyword arguments in the class line (`class B(A, key=1)` is a
`SyntaxError`, so `__init_subclass__` gets none).

## 7. Built-in functions

`abs all any bin bool callable chr delattr dict dir divmod enumerate filter float format frozenset
getattr hasattr hash hex id input int isinstance issubclass iter len list map max min next object oct
open ord pow print range repr reversed round set setattr slice sorted str sum super tuple type zip`

Planned, not built yet: `dir`. In a project with a `tern.toml`, `tern run` lets `open` and `os` reach only
what its `files` permission lists, `--allow files=PATH`, or what the user allows when asked (ADR 017). A
script on its own reaches whatever the user who runs it can. A game made with `tern build` is always held to
its permissions (ADR 025). In a project with packages, the program does not write into `packages/`, nor
a `tern.toml`, `tern.lock` or `.git` anywhere in the project, nor moves or removes a folder that holds one of
them (ADR 026).

`open` works with text files in UTF-8. There are no binary files (Tern has no `bytes`) and no other
encodings: asking for one raises `NotImplementedError`.

`print` supports `sep`, `end`, `flush` and `file`. While the engine has the terminal, `print` goes to the game's
**debug console** (an overlay opened with F2) and to the log, never directly to the screen, and `input()`
raises `RuntimeError`.

## 8. Coroutines and execution model

> `async def`, `await` and generators work today. The engine scheduler, `te.spawn` and the awaitable objects
> are planned, not built yet.

- The engine runs the code on **a single script thread**, with no race conditions.
- `async def` creates coroutines. The engine scheduler advances them once per frame (or when their
  wait is over):

  ```python
  async def blink(node):
      while True:
          node.visible = not node.visible
          await te.wait(0.5)

  te.spawn(blink(player))
  ```
- Awaitable objects: `te.wait(seconds)`, `te.next_frame()`, `te.until(lambda: condition)`,
  a `Signal` and network requests (`te.net.get`). In Python they are implemented the same way (with `send()`
  on the coroutine; **asyncio is not used**).
- Generators (`yield`) as in Python, useful for state machines.

## 9. Modules and importing

- Search order: script folder → project root (the closest folder with a `tern.toml`, from the script's
  folder upwards) → stdlib → native modules (`te`, `te_tern`) → the `packages/` of the project. `sys`, `math`,
  `time`, `itertools` and `__future__` are built in, as in CPython: no file takes their place. A file of the
  script folder or the project root may take the name of another module of the stdlib, and the program then
  imports it; the modules of the stdlib still import their own. Nothing in `packages/` takes the name of a
  module of the stdlib or of `te`. A game made with `tern build` imports only the files that are inside it
  (ADR 025).
- `tern add` puts packages from git repositories in `packages/` and `tern remove` takes them out. `tern.lock`
  records them, and `tern run`, `tern repl` and `tern build` refuse to start when one is not what was added
  ([ADR 026](decisions/026-packages.md)). A package imports its own modules with relative imports.
- Native plugins are not imported: `te_tern.load_plugin` loads them, after the user says yes
  ([API.md](API.md) §16, [ADR 027](decisions/027-native-plugins.md)).
- A module is a file `name.tern`; a package is a folder with `__init__.tern`. A folder without it is not
  a package. Capital letters count, also on systems whose file names ignore them.
- `import a.b`, `import a as b`, `from a import b`, and relative imports inside a package.
- Each module is executed only once (cached in `sys.modules`). One that fails leaves `sys.modules`, and a
  circular import finds the names that are set by then, with CPython's message when one is not.
- A module has `__name__`, `__file__`, `__package__` and `__doc__`, a package `__path__` too. The script
  that was run is `__main__`. A file that does not parse raises `SyntaxError`.
- There is no `sys.path`. The submodules of a package are looked for in the folder it was loaded from:
  changing its `__path__` does not change that, as it would let a script run files outside the folders
  that the host set.
- In a game run with `tern run`, saving a file runs its module again and **replaces the code** of the
  functions and classes there were, keeping instances. A global keeps its value unless the statements that
  set it were edited. The rules are in [ADR 019](decisions/019-hot-reload.md).

## 10. Standard library (Python-compatible subset)

What a module has here behaves like CPython 3.14. A module has the names of this table, and not the rest
of CPython's.

| Module | Contents |
|---|---|
| `math` | constants and functions of Python's `math` (`sqrt`, `sin`, `floor`, `isclose`, `pi`, `tau`, `inf`…). |
| `random` | `random`, `randint`, `randrange`, `uniform`, `choice`, `choices`, `shuffle`, `sample`, `seed`, `gauss`, `getrandbits` and the `Random` class. No other distributions. **The same generator (Mersenne Twister) as Python**, so that the same seed gives the same numbers. |
| `time` | `time`, `perf_counter`, `monotonic` (and their `_ns` forms), `sleep` (in games, `te.wait` will be better). |
| `json` | `loads`, `dumps`, `load`, `dump`, with `indent`, `sort_keys`, `separators`, `ensure_ascii`, `default` and the hooks of the decoder. No `cls=`. |
| `re` | `match`, `search`, `fullmatch`, `findall`, `finditer`, `sub`, `subn`, `split`, `compile`, `escape`, the flags, match objects and named groups. Rust `regex` engine: **no backreferences, lookaround, possessive repeats or atomic groups** (`PatternError`). |
| `string` | constants (`ascii_letters`, `digits`…) and `capwords`. No `Template` or `Formatter`. |
| `collections` | `deque`, `Counter`, `defaultdict`, `namedtuple`, `OrderedDict`. |
| `itertools` | `count`, `cycle`, `repeat`, `chain`, `islice`, `product`, `permutations`, `combinations`, `groupby`, `accumulate`, `zip_longest`. |
| `functools` | `partial`, `reduce`, `lru_cache`, `cache`, `wraps`, `total_ordering`. |
| `dataclasses` | `dataclass`, `field`, `fields`, `asdict`, `astuple`, `replace`, `is_dataclass`. No `slots` or `InitVar`. |
| `enum` | `Enum`, `IntEnum`, `auto`. |
| `typing` | the names that annotations use (`List`, `Optional`, `Any`, `TypeVar`, `Generic`, `Protocol`…). No `NamedTuple` or `TypedDict`. |
| `os` / `os.path` | files and folders (`listdir`, `mkdir`, `makedirs`, `remove`, `rename`, `getcwd`, `environ`…) and paths (`join`, `exists`, `splitext`, `relpath`…). |
| `sys` | `argv`, `exit`, `version`, `version_info`, `modules`, `platform`, `stdin`, `stdout`, `stderr` (the last three can be replaced), `maxsize`. |
| `copy` | `copy`, `deepcopy`. |
| `heapq`, `bisect` | complete. |
| `textwrap` | `wrap`, `fill`, `shorten`, `dedent`, `indent`, `TextWrapper`. |

`__future__` can be imported, with no effect.

## 11. Implementation

- **Lexer** → tokens with `Span { file, start, end }`.
- **Parser**: recursive descent for statements and Pratt for expressions → AST (`enum Stmt`,
  `enum Expr`) with spans.
- **Resolver**: decides whether each name is local, global, cell (captured) or free, following Python's
  LEGB rules (including `UnboundLocalError`).
- **Compiler**: AST → `Program { code: CodeObject, globals }`. A `CodeObject` holds
  `instrs: Vec<Instr>` (a typed enum, `Copy`, in `tern-lang/src/bytecode.rs`), with `spans`, `consts`,
  `names`, `kwnames`, `children`, `signature`, `slot_names`, `free`, `cells` and `handlers`. The
  instructions are stack-based and similar to CPython's (`LoadFast`, `StoreAttr`, `Call`, `ForIter`…).
  Every instruction, with its operands and stack effect, is documented in
  `engine/crates/tern-lang/OPCODES.md`. The design is recorded in `docs/decisions/007-tern-vm-design.md`.
  Asynchronous generators (`yield` inside `async def`,
  and a generator expression that awaits) are not part of Tern (ADR 010): they give a
  `NotImplementedError` at compile time.
- **VM**: frame stack, exception handler table by instruction range, iteration protocol and calls with
  keyword arguments.
- **Values**: `enum Value { Undefined, None, Bool(bool), Int(i64), Float(f64), Native(&'static Native),
  Obj(ObjRef) }` (16 bytes). `ObjRef` is an index into the heap, not a pointer. Later,
  *NaN-boxing* if needed.
- **GC**: our own heap (`vm/heap.rs`) with non-incremental *mark & sweep*. Allocating never collects;
  the interpreter collects between two instructions, and native loops over iterators between two items. Roots: the stack, frames, globals, modules and the
  VM's `roots` list, which native code uses to keep new objects alive across a call into Tern. A suspended
  generator or coroutine keeps its frame in its own object. What the engine holds is in a **handle table**
  (`vm/host.rs`), which is a root; weak handles are cleared when their object is collected. Later the collector
  may become generational or incremental if pauses exceed 1 ms.
- **Native functions**: `fn(&mut Vm, Args) -> VmResult<Value>`, gathered in tables by name. `Args::bind`
  matches the arguments to parameters as Python does, with its messages. A macro that converts Rust types ↔
  `Value` to write bindings quickly will come with the engine bindings.
- **Embedding interface** (`vm/host.rs`, `vm/native.rs`, ADR 010): handles instead of values, loading a module
  and calling into it, errors with traceback and frames, native modules and classes, coroutines resumed from
  Rust and interrupting a script. It also has what a hot reload is built from (`vm/reload.rs`, ADR 018): running
  a new body in a module, moving new code into functions and classes, and telling what was edited.
- **Errors**: traceback in Python's format (`Traceback (most recent call last):` …, without the
  `^^^^` marker lines and with no traceback objects, ADR 010) and, planned, a version with the
  source underlined in the game's error overlay.
- **Standard library**: native code (`vm/stdlib/`), with parts written in Tern whose frames do not show in
  tracebacks (ADR 016).
- **Interruption**: a hook of the host, asked every so many steps (backward jumps, calls and items of native
  loops; native work over a whole string or container counts in proportion to its size), and during
  `time.sleep` and `input` (Ctrl+C and *watchdog*). The error it raises is seen by no `except`,
  `finally` or `with`. A single operation on data that is already in memory, such as one regular expression
  search, is not cut in the middle: the script stops when it ends. In `tern run` and `tern repl`, Ctrl+C shows a `KeyboardInterrupt` traceback; the
  script exits with 130, the prompt goes on.
- **Memory limit**: the host sets how much the objects of a script may take, 1 GB in `tern run` and
  `tern repl` (`--memory-limit`). Going over it raises `MemoryError`, which the script can catch once to let
  things go: what it keeps may grow to a quarter more than the limit, and past that the `MemoryError` is seen
  by no `except`, `finally` or `with` and ends the run (at the prompt, the entry). The script is told again
  only after it has been back under seven eighths of the limit. The limit is an estimate of the heap, not of
  the whole process, and it is looked at between instructions and by the native loops that build much, so
  the heap can pass it by a margin before the script hears.
- **Prompt** (`tern repl`): entries of one or more lines, the value of an expression shown and kept in `_`,
  history (`~/.tern_history`, or the file in `TERN_HISTORY`) and completion with Tab. `exit()` and `quit()`
  end it.
- **Performance**: inline caches for attributes and methods (`vm/cache.rs`), string *interning* of constants
  and attribute names, direct indexing and iteration of lists and tuples, and a fast path for `int` in
  operators.

## 12. Complete example

```python
# snake.tern — run it with: tern run snake.tern
import te
from te import vec2, color
import random

CELL = 2
width, height = 40, 20
snake = [vec2(10, 10)]
direction = vec2(1, 0)
food = vec2(20, 10)
score = 0

def update(dt):
    global food, score, direction
    for key, d in (("up", vec2(0, -1)), ("down", vec2(0, 1)),
                   ("left", vec2(-1, 0)), ("right", vec2(1, 0))):
        if te.key_pressed(key) and d != -direction:
            direction = d

def step():
    global food, score
    head = snake[0] + direction
    if head in snake or not (0 <= head.x < width and 0 <= head.y < height):
        te.quit()
    snake.insert(0, head)
    if head == food:
        score += 1
        food = vec2(random.randrange(width), random.randrange(height))
    else:
        snake.pop()

def draw():
    te.cls(color("#101418"))
    for p in snake:
        te.rectfill(p.x * CELL, p.y * CELL, CELL, CELL, color("#7ddc6a"))
    te.rectfill(food.x * CELL, food.y * CELL, CELL, CELL, color("#ff5555"))
    te.text(1, 0, f"Score: {score}", fg=color("white"))

te.every(0.1, step)
te.run(update, draw, title="Snake", mode="half", fps=60)
```
