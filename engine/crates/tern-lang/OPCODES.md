# Tern bytecode

This file documents every instruction of `src/bytecode.rs` (`enum Instr`): its operands and its effect on the
value stack. The compiler (`src/compile/codegen.rs`) emits them and the interpreter (`src/vm/interp.rs`) runs
them. If one of the two changes, change this file in the same commit.

## Conventions

- **Stack effect** is written `[before] -> [after]`, with the top of the stack on the right. For example
  `[a, b] -> [r]` pops `b` and `a` and pushes `r`.
- `n`, `argc`, `d` and `depth` are numbers. `N` in a stack effect means the value of that operand.
- **Jump targets** (`Jump`, `PopJumpIfFalse`, `ForIter`, ...) are absolute indexes into the `instrs` of the same
  `CodeObject`, not byte offsets.
- **Table operands** index a table of the `CodeObject` that holds the instruction:
  - `consts` for `LoadConst`,
  - `names` for the attribute and method instructions and for `MakeClass`,
  - `kwnames` for the calls with keyword arguments (`names`),
  - `children` for `MakeFunction`.
  - The exceptions are `LoadGlobal`, `StoreGlobal`, `DeleteGlobal`, `LoadName`, `StoreName` and `DeleteName`, whose
    operand is a slot of the module's global table (`Program.globals`).
- **Slot operands** (`LoadFast`, `StoreDeref`, ...) index the frame slots: the parameters, then the other locals,
  then the free variables (`CodeObject.slot_names`). A frame starts at the slot base on the stack.
- **Cells**: a slot listed in `CodeObject.cells` holds a heap cell instead of a value. The `*Deref` instructions and
  `LoadClosure` work on the cell. A free variable is always a cell.
- **Undefined** is an internal value that means "unbound". Reading an unbound local raises `UnboundLocalError`,
  reading an unbound free variable or cell raises `NameError`.
- **Errors**: any instruction can raise an exception. The VM then unwinds the frame (see the exception table,
  below), so the stack effects here describe only the normal path.
- **Exception table**: `CodeObject.handlers` maps an instruction range to a handler target and a stack depth. See
  "Exceptions" below.

## Constants and names

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `LoadConst(i)` | `i`: index in `consts` | `[] -> [c]` | Push constant `i`. A `Const` is `Int`, `Float` or `Str`; the VM makes it a value when it loads the code. |
| `LoadNone` | none | `[] -> [None]` | Push `None`. |
| `LoadTrue` | none | `[] -> [True]` | Push `True`. |
| `LoadFalse` | none | `[] -> [False]` | Push `False`. |

## Local, cell and global variables

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `LoadFast(i)` | `i`: slot | `[] -> [v]` | Push the value of slot `i`. Raises `UnboundLocalError` if it is unbound. |
| `StoreFast(i)` | `i`: slot | `[v] -> []` | Pop `v` into slot `i`. |
| `DeleteFast(i)` | `i`: slot | `[] -> []` | Unbind slot `i`. Raises `UnboundLocalError` if it is already unbound. |
| `LoadDeref(i)` | `i`: slot holding a cell | `[] -> [v]` | Push the value in the cell of slot `i`. Raises `NameError` for a free variable, `UnboundLocalError` for a cell local, if it is unbound. |
| `StoreDeref(i)` | `i`: slot holding a cell | `[v] -> []` | Pop `v` into the cell of slot `i`. |
| `DeleteDeref(i)` | `i`: slot holding a cell | `[] -> []` | Unbind the cell of slot `i`. Raises like `LoadDeref` if it is already unbound. |
| `LoadClosure(i)` | `i`: slot holding a cell | `[] -> [cell]` | Push the cell itself (not its value), to be captured by `MakeFunction`. |
| `LoadGlobal(s)` | `s`: global slot | `[] -> [v]` | Push the module global `s`. If it is unbound, look in the built-ins. Raises `NameError` if neither has it. |
| `StoreGlobal(s)` | `s`: global slot | `[v] -> []` | Pop `v` into the module global `s`. |
| `DeleteGlobal(s)` | `s`: global slot | `[] -> []` | Unbind the module global `s`. Raises `NameError` if it is not defined. |

## Modules and the prompt

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `ImportName { name, level, top }` | `name`: index in `names`; `level`: leading dots; `top`: push the first package | `[] -> [module]` | Import the module, running it if it is new. With `top` what is pushed is `a` for `a.b`, which `import a.b` binds. |
| `ImportFrom(n)` | `n`: index in `names` | `[module] -> [module, v]` | Push attribute `names[n]` of the module, or its submodule of that name. Raises `ImportError`. |
| `PrintExpr` | none | `[v] -> []` | For an expression statement typed at the prompt: unless `v` is `None`, show its `repr` and keep it in `_`. |

## Names of class bodies

A class body is a code object of its own (`CodeKind::Class`). Slot 0 holds the namespace of the class, a dict.
The operand of the first three is the global slot of the name, so that a name that the namespace does not have
is looked up as `LoadGlobal` would.

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `LoadName(s)` | `s`: global slot | `[] -> [v]` | Push the name from the namespace, else the global, else the built-in. Raises `NameError`. |
| `StoreName(s)` | `s`: global slot | `[v] -> []` | Put `v` in the namespace under the name. |
| `DeleteName(s)` | `s`: global slot | `[] -> []` | Remove the name from the namespace. Raises `NameError` if it is not there. |
| `LoadClassDeref(i)` | `i`: slot holding a cell | `[] -> [v]` | For a name that an enclosing function has: from the namespace, else from the cell. |

## Attributes and methods

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `LoadAttr(n)` | `n`: index in `names` | `[obj] -> [v]` | Replace `obj` with its attribute `names[n]`. |
| `StoreAttr(n)` | `n`: index in `names` | `[v, obj] -> []` | Set attribute `names[n]` of `obj` to `v`. The value is pushed before the object. |
| `DeleteAttr(n)` | `n`: index in `names` | `[obj] -> []` | Delete attribute `names[n]` of `obj`. |
| `LoadMethod(n)` | `n`: index in `names` | `[obj] -> [callable, receiver]` | Look up method `names[n]` for a call. `receiver` is `obj`, or `Undefined` when the callable needs no receiver (a method taken from a type, a class method, or an ordinary attribute). `CallMethod` drops an `Undefined` receiver. |

**Inline caches** (`vm/cache.rs`). Loading a program interns every entry of `names` and gives it a *site*.
`LoadAttr`, `StoreAttr` and `LoadMethod` keep there what they found, for the objects of classes and, for methods,
of built-in types. A class entry holds the number of the class (never used twice) and the epoch of the name, which
grows each time any class has that name written or deleted; while both match, the class is not searched again. The
object's own attributes are still read, at the position where the name was last, checked against the name. Names
that start with `__`, exception objects, modules and classes themselves are always looked up in full. The caches
change nothing that a program can see, so the instructions mean what the table says.

## Stack manipulation

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `PopTop` | none | `[v] -> []` | Discard the top value. |
| `Dup` | none | `[v] -> [v, v]` | Duplicate the top value. |
| `DupTwo` | none | `[a, b] -> [a, b, a, b]` | Duplicate the two top values. Used by augmented subscript assignment. |
| `Swap` | none | `[a, b] -> [b, a]` | Exchange the two top values. |
| `RotThree` | none | `[a, b, c] -> [c, a, b]` | Move the top value two places down. |

## Operators

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `Unary(op)` | `op`: `UnaryOp` (`Not`, `Neg`, `Pos`, `Invert`) | `[x] -> [r]` | Apply a unary operator. `Not` gives a `bool`. |
| `Binary(op)` | `op`: `BinOp` (`Add`, `Sub`, `Mul`, `MatMul`, `Div`, `FloorDiv`, `Mod`, `Pow`, `LShift`, `RShift`, `BitOr`, `BitXor`, `BitAnd`) | `[a, b] -> [r]` | Apply a binary operator. Int `Add`, `Sub` and `Mul` have a fast path; an overflow raises `OverflowError`. |
| `Inplace(op)` | `op`: `BinOp` | `[a, b] -> [r]` | Like `Binary`, but for augmented assignment: a mutable `a` (list, set, dict) is changed in place where Python does so. |
| `Compare(op)` | `op`: `CmpOp` (`Eq`, `NotEq`, `Lt`, `LtE`, `Gt`, `GtE`, `Is`, `IsNot`, `In`, `NotIn`) | `[a, b] -> [bool]` | Compare two values. The result is always a `bool`. A chain `a < b < c` is compiled with `Dup`, `RotThree` and `JumpIfFalseOrPop`. |

## Jumps and truth tests

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `Jump(t)` | `t`: target | `[] -> []` | Continue at instruction `t`. A jump backwards is a turn of a loop: it counts towards asking the interrupt hook, as calls and the items of native loops do. |
| `PopJumpIfFalse(t)` | `t`: target | `[x] -> []` | Pop `x`; jump to `t` if it is false. |
| `PopJumpIfTrue(t)` | `t`: target | `[x] -> []` | Pop `x`; jump to `t` if it is true. |
| `JumpIfFalseOrPop(t)` | `t`: target | jump: `[x] -> [x]`; no jump: `[x] -> []` | If `x` is false, keep it and jump to `t`. Otherwise pop it. Used by `and`. |
| `JumpIfTrueOrPop(t)` | `t`: target | jump: `[x] -> [x]`; no jump: `[x] -> []` | If `x` is true, keep it and jump to `t`. Otherwise pop it. Used by `or`. |

## Iteration

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `GetIter` | none | `[iterable] -> [iterator]` | Replace the iterable with an iterator over it. |
| `ForIter(t)` | `t`: target | next item: `[it] -> [it, item]`; exhausted: `[it] -> []` and jump to `t` | Take the next item of the iterator. When it is exhausted, pop the iterator and jump to `t`. A generator runs on a new frame, which gives the item by `YieldValue`. |

## Exceptions

An error raised by an instruction in `start..end` of a `Handler` cuts the value stack of the frame to `depth`
values above its slots, pushes the exception object and jumps to `target`. The entries of a code object are
ordered so that the first one that covers an instruction is the innermost. A statement that leaves a `try` by
`return`, `break` or `continue` has the `finally` clause (and the other cleanup) compiled in place, and the
ranges of the handlers that it leaves have a hole there.

The "current exception" is the one that an `except` or `finally` clause is handling: bare `raise` raises it again
and a new exception takes it as `__context__`. Each clause saves the previous one below its own on the value
stack with `PushExcInfo` and restores it with `PopExcept`, also when an error leaves the clause.

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `PushExcInfo` | none | `[exc] -> [previous, exc]` | Make `exc` the current exception and keep the previous one below it. |
| `CheckExcMatch` | none | `[exc, type] -> [exc, bool]` | Whether `except type:` catches `exc`. `TypeError` unless `type` is an exception class or a tuple of them. |
| `PopExcept` | none | `[previous] -> []` | Restore the current exception. |
| `Raise(n)` | `n`: 0, 1 or 2 | `n` = 1: `[exc] -> never returns`; `n` = 2: `[exc, cause] -> never returns` | The `raise` statement. A class is called without arguments. With `n` = 0 the current exception is raised again. |
| `Reraise` | none | `[exc] -> never returns` | Raise `exc` again where a clause did not catch it or has finished: the frame is not added to its traceback again, and its context stays. |

## Generators

A frame of a generator sits above the generator object, which takes the place of the callee. A yield moves its slots
and temporaries into the object; resuming puts them back. The first instruction of such code is a `PopTop` for the
value of the first resumption.

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `YieldValue` | none | `[v] -> [sent]` | Leave the frame with `v`. When the generator is resumed, the value sent is pushed. |
| `YieldDelegate(t)` | `t`: target | `[v] -> [sent]` | The same inside `yield from`: the value below is the receiver, where `throw` and `close` go. `t` is where the expression ends. |
| `Send(t)` | `t`: target | goes on: `[receiver, v] -> [receiver, item]`; done: `[receiver, v] -> [result]` and jump to `t` | Pass `v` to the receiver: resume a generator (on a new frame, which gives `item` by `YieldValue`), call `send`, or take the next item when `v` is `None`. |
| `GetYieldFromIter` | none | `[x] -> [receiver]` | `x` itself if it is a generator, else `iter(x)`. |

`yield from x` is `x; GetYieldFromIter; LoadNone; L: Send(E); YieldDelegate(E); Jump(L); E:`.

## Coroutines

A coroutine is a generator that only `await` delegates to: `await x` is `yield from` over what `x` awaits as, that
is `x; GetAwaitable; LoadNone; L: Send(E); YieldDelegate(E); Jump(L); E:`.

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `GetAwaitable(from)` | `from`: where `x` comes from, for the message | `[x] -> [receiver]` | A coroutine stays as it is; for an object, what its `__await__` gives, which must be an iterator. |
| `BeforeAsyncWith` | none | `[manager] -> [aexit, awaitable]` | `BeforeWith` with `__aenter__` and `__aexit__`. |
| `GetAIter` | none | `[x] -> [aiter]` | Call `__aiter__`; the result must have `__anext__`. |
| `GetANext` | none | `[aiter] -> [aiter, awaitable]` | Call `__anext__`. |
| `EndAsyncFor` | none | `[aiter, exc] -> []` | The handler of an `async for`: when `exc` is a `StopAsyncIteration` the loop is over, else it is raised again. |

`async for` keeps the iterator on the stack as `for` does; the handler covers `GetANext` and the await of what it
gives, not the body. An `async with` is a `with` that awaits what `__aenter__` and `__aexit__` give. A list, set
or dict comprehension that awaits is compiled as a coroutine, which the code around it awaits at once.

## Context managers

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `BeforeWith` | none | `[manager] -> [exit, value]` | Look up `__exit__` and `__enter__` in the class of `manager` (`TypeError` without them), call `__enter__` and keep the bound `__exit__` below what it returned. |
| `WithExceptStart` | none | `[exit, previous, exc] -> [exit, previous, exc, r]` | Call `exit(type(exc), exc, None)`. A true `r` swallows the exception. |

A `with` leaves `exit` on the stack while its body runs. Every way out calls it: `exit(None, None, None)` in line
(before `return`, `break` and `continue` too), or `WithExceptStart` from the handler of the body.

## Building containers

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `BuildTuple(n)` | `n`: item count | `[x1 .. xn] -> [tuple]` | Build a tuple from the `n` values, first one deepest. |
| `BuildList(n)` | `n`: item count | `[x1 .. xn] -> [list]` | Build a list. `BuildList(0)` makes an empty list. |
| `BuildSet(n)` | `n`: item count | `[x1 .. xn] -> [set]` | Build a set. `BuildSet(0)` makes an empty set. The items stay on the stack, rooted, while the set is filled. |
| `BuildMap(n)` | `n`: pair count | `[k1, v1 .. kn, vn] -> [dict]` | Build a dict. `BuildMap(0)` makes an empty dict. |
| `ListToTuple` | none | `[list] -> [tuple]` | Replace a list with a tuple of its items (used for `(*a,)`). |
| `ListAppend(d)` | `d`: depth | `[list, .., v] -> [list, ..]` | Pop `v` and append it to the list that is `d` values below the top (after the pop). Used by list comprehensions. |
| `SetAdd(d)` | `d`: depth | `[set, .., v] -> [set, ..]` | Pop `v` and add it to the set `d` values below the top. |
| `MapAdd(d)` | `d`: depth | `[dict, .., k, v] -> [dict, ..]` | Pop `k` and `v` and set them in the dict `d` values below the top. Used by dict comprehensions. |
| `ListExtend(d)` | `d`: depth | `[list, .., it] -> [list, ..]` | Pop an iterable and append its items to the list `d` values below. Used by `[*a]` displays and starred call arguments. |
| `SetUpdate(d)` | `d`: depth | `[set, .., it] -> [set, ..]` | Pop an iterable and add its items to the set `d` values below. Used by `{*a}`. |
| `MapMerge(mode)` | `mode`: `0` or `1` | mode 0: `[dict, other] -> [dict]`; mode 1: `[callee, args, dict, other] -> [callee, args, dict]` | Pop a mapping and merge its entries into the dict below. In mode 1 (a call with `**`), the dict is the keyword dict of the call and `callee` sits four values below the top. |

## Subscripts and slices

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `Subscr` | none | `[obj, index] -> [v]` | Push `obj[index]`. |
| `StoreSubscr` | none | `[v, obj, index] -> []` | Set `obj[index] = v`. |
| `DeleteSubscr` | none | `[obj, index] -> []` | Run `del obj[index]`. |
| `BuildSlice` | none | `[lower, upper, step] -> [slice]` | Build a slice. An absent part is `None`. |

## Unpacking

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `Unpack(n)` | `n`: target count | `[iterable] -> [xn .. x1]` | Replace the iterable with its `n` items. `x1` ends on top, so the first target is stored first. Raises `ValueError` if the count is wrong. |
| `UnpackEx { before, after }` | `before`, `after`: counts | `[iterable] -> [after_A .. after_1, list, before_B .. before_1]` | Star unpacking (`first, *middle, last = it`: `before` = 1, `after` = 1). `before_1` (the first target) ends on top, then the starred list (`middle`, a new list), then the `after` items with `after_1` directly below the list. |

## Strings and formatting

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `FormatValue { conversion, has_spec }` | `conversion`: `0` none, `1` `!s`, `2` `!r`; `has_spec`: a format spec is on the stack | `[v] -> [str]`, or `[v, spec] -> [str]` when `has_spec` | Format one f-string field. The spec, when there is one, is pushed after the value. |
| `BuildString(n)` | `n`: part count | `[s1 .. sn] -> [str]` | Join `n` string parts into one string. |

## Functions and calls

| Instruction | Operands | Stack effect | Meaning |
|---|---|---|---|
| `MakeFunction(c)` | `c`: index in `children` | `[pos defaults, kwonly defaults, cells] -> [function]` | Create a function from child code `c`. The stack holds, in this order: the positional defaults (`signature.defaults` values), then the keyword-only defaults that exist, then the cells of the free variables (pushed by `LoadClosure`). All are popped. |
| `MakeClass { name, has_base }` | `name`: index in `names`; `has_base`: the statement names a base | `[base?, namespace, cell] -> [class]` | Make the class of what its body left in `namespace`. `cell` is what the body returned: the cell of `__class__`, filled with the class, or `None`. Then `__init_subclass__` of the ancestors runs. |
| `LoadSuper { class_slot, self_slot }` | slots of the `__class__` cell and of the first parameter, or `NO_SLOT` | `[super] -> [proxy]` | `super()` with no arguments. If the value on top is not the built-in `super`, it is called with no arguments instead. |
| `Call(argc)` | `argc`: argument count | `[callee, a1 .. aN] -> [result]` | Call `callee` with `argc` positional arguments. |
| `CallKw { argc, names }` | `argc`: positional plus keyword count; `names`: index in `kwnames` | `[callee, a1 .. aN] -> [result]` | Call with keywords. The last `kwnames[names].len()` values are the keyword values, in the order of the names. `argc` counts them too. |
| `CallMethod(argc)` | `argc`: argument count | `[callable, receiver, a1 .. aN] -> [result]` | Call a method pushed by `LoadMethod`. An `Undefined` receiver is removed, so the arguments are passed alone. |
| `CallMethodKw { argc, names }` | as `CallKw` | `[callable, receiver, a1 .. aN] -> [result]` | Like `CallMethod`, with keywords. |
| `CallEx` | none | `[callee, args, kwargs] -> [result]` | Call with `*args` and `**kwargs`. `args` is a list, or the iterable itself when a single `*` argument is all the positional ones; `kwargs` is a dict. Both are unpacked into the call. |
| `Return` | none | `[v] -> []` (the frame is left) | Return `v` to the caller. The callee and its arguments are removed and `v` takes their place. In the frame of an `__init__` run by the call of a class, `v` must be `None` and the instance below the callee is the result. |
| `AssertFail { has_message }` | `has_message`: a message is on the stack | `[msg] -> never returns` (`msg` is not popped) | Raise `AssertionError`, with the value on top as its argument when `has_message` is set. It runs only when the assert test failed. |

## Calling convention

A call finds `[callee, argument ...]` on top of the stack. Keyword values come last. A native function returns its
result in place of the callee and arguments. A Tern function gets a new frame whose slots start at its first
argument; when it returns, `Return` puts the result in the same place. Calls from native code go through
`Vm::call_value`, which uses the same rules.
