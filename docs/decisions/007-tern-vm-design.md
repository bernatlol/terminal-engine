# 007 · Tern runs on a typed bytecode enum, a handle-based heap and CPython's set layout

**Status:** accepted (2026-12-22)

## Context

The first design described the Tern back end as a compiler to `CodeObject { bytecode: Vec<u8>, ... }` with
`Value::Obj(Gc)` and a hand-written encoding of the operands, and so did `docs/LANGUAGE.md` §11. Before the
compiler and the VM were written, that design had to be checked against what the code needed:

- The compiler and the interpreter had to agree on each operand. Raw bytes make a mismatch show up only at run
  time, as a wrong jump or a wrong stack.
- The VM must follow Python's behaviour in the output order of `set` and `dict`. Scripts print sets of numbers
  and tuples, and their order depends on how the set is laid out.
- Values have to be copyable and cheap, and the garbage collector must find every live object.

## Decision

1. **Typed instructions.** The bytecode is `enum Instr` in `src/bytecode.rs`, `Copy`, with its operands as fields
   (`LoadFast(u32)`, `UnpackEx { before: u16, after: u16 }`, `Unary(UnaryOp)`). Nothing is encoded into a byte
   vector. The interpreter is one exhaustive `match`, so a new instruction that is not handled does not compile.
   Each instruction is documented in `engine/crates/tern-lang/OPCODES.md`. Constants are plain data (`Const`).
   The VM turns them into values when it loads the code, so compiled code has no heap handles and can move
   between threads.

2. **Index handles for heap objects.** `Value` is a 16-byte enum: `Undefined`, `None`, `Bool`, `Int(i64)`,
   `Float(f64)`, `Native(&'static Native)` and `Obj(ObjRef)`. An `ObjRef(u32)` is an index into the slab in
   `vm/heap.rs`. There are no raw pointers and no reference counts, so there are no cycles to leak. The heap is
   collected by mark and sweep. Allocation never collects: the interpreter collects between two instructions,
   and a native loop over an iterator (`sum`, `max`, `all`, `set.update`…) between two items, when every live
   value is reachable from the stack, the frames, the globals or the VM's `roots` list. Native code that keeps
   new objects across a call into Tern or across such a loop puts them in `roots`, in a fixed number of slots
   when it only needs the latest ones.

3. **Set layout copied from CPython.** `vm/set.rs` follows `Objects/setobject.c`: a power-of-two table of at
   least 8 slots, linear probes (9 at a time) before the perturbed jump, `PERTURB_SHIFT` 5, and a dummy hash for
   removed slots. `vm/hash.rs` hashes numbers, tuples, frozensets, ranges and slices the way CPython does, and the
   set operations follow CPython's steps (which side is copied, which is walked, when the table is rebuilt), so
   sets of numbers and tuples print in CPython's order. This is checked by compat scripts and was compared on
   random programs. One corner is left: CPython shares one constant between equal set displays of a file, so two
   such displays written in different orders, with members of equal hash, can differ. `dict` keeps insertion
   order (`vm/dict.rs`, on `hashbrown`), as Python does.

   A program may make keys of what somebody else sends, so nobody outside must be able to tell which keys
   collide. Text is hashed with SipHash-1-3, as CPython does, under a key that each process draws for itself
   (`Vm::set_hash_seed` fixes it for runs that have to repeat: `tern run` headless or with `--seed`). The place
   of a hash in the table of a `dict` is mixed with a secret as well, which changes no order. The hash of a
   tuple has no secret in CPython and pairs that collide are easy to compute, but the order of sets of them
   follows from it: it is mixed with a secret only where the host asks (`Vm::salt_tuple_hashes`), which
   `tern` does for a project with `network = true`. Sets of integers keep CPython's layout: integers chosen
   to collide lengthen a search by tens of slots, not by the size of the set. No secret parts values that
   hash alike to begin with, such as `-1` and `-2`: the tuples that differ only in those share one hash, as
   in CPython, and many of them as keys are slow. A program bounds what it makes into a tuple key.

4. **What the first compiler handled.** Checked in `compile/codegen.rs`, not assumed:
   - Statements: expression statements, assignments (chained and augmented), annotated assignments, `return`,
     `del`, `pass`, `break`, `continue`, `if`/`elif`/`else`, `while` and `for` with `else`, `assert`, and
     `def` with decorators. `global` and `nonlocal` are resolved in `compile/symbols.rs`.
   - Expressions: constants, f-strings, names, tuples, lists, sets, dicts (with `**` merge), list, set and dict
     comprehensions, all operators, `and`/`or`, chained comparisons, conditional expressions, `lambda`, the walrus
     operator, attributes, subscripts and slices, and calls with `*args`, `**kwargs` and keywords.
   - Not at first (all but `import` came later, see [010](010-classes-exceptions-and-coroutines.md)): `class`, `try`, `raise`, `with`, `import` and `from ... import`, generators
     (`yield`, `yield from`), generator expressions, `async def` and `await`. Each one gives a
     `NotImplementedError` at compile time (`not_yet` in `codegen.rs`).
   - The VM already unwinds through an exception table (`CodeObject.handlers`). The compiler emits no entries until
     `try` arrives, so no instruction is covered until then.
5. **Strings.** `vm/pystr.rs`. An ordinary string holds its text as one `Rc<str>`. The result of a long
   concatenation is instead the beginning of an append-only buffer, shared with the strings it grew from, so
   `s += x` in a loop appends and does not copy the whole text each time. Reading it (an index, a slice, a
   comparison, a method of `str`) does not copy it either: native code takes a `Text`, a counted handle on the
   buffer's text, and appending while one is alive copies the buffer first. For non-ASCII text the byte offset of every 64th code point is remembered, so an index
   costs the same anywhere in the string.

## Consequences

- A new instruction needs three edits that the compiler can check in part: the `Instr` variant, the arm in
  `interp.rs`, and a row in `OPCODES.md`. The `match` catches a missing arm; the table is checked by hand.
- `docs/LANGUAGE.md` §11 described `Vec<u8>`. It is updated in the same change to say `Vec<Instr>`, to name
  `ObjRef` instead of `Gc`, and to list what is still missing.
- `fib(30)` takes about 0.2 s in a release build (`tests/speed.rs`; the limit of that test is 3 s).
  Inline caches and a faster dispatch are left for later, and the choice of a typed enum does not rule them out.
- Each heap object has an index, so a stale `ObjRef` after a collection points at a reused slot. The collector
  runs only between instructions and between the items of native loops, and native code must root what it keeps,
  which is a rule the code has to follow.
- Since allocating never collects, the collector is brought on by the bytes allocated. Memory that a container
  takes after its allocation must be reported with `Heap::grew`, or a program that fills and drops big lists keeps
  them all.
- Behaviour that depends on Unicode (the methods of `str`, `repr`) comes from tables generated from CPython 3.14
  (`tools/gen_unicode.py`), not from the Unicode version of the Rust toolchain.
- There is no limit on the memory of a whole script. One operation is refused beyond 2^28 items or bytes,
  and a range that long is refused before a container takes its items. Lists, tuples and the slab of the heap
  ask for room before they grow (`try_reserve`) and raise `MemoryError` when the system says no. Other
  allocations (the tables of `set` and `dict`, the text of a string, the temporary copies of native code,
  the parts of `str.split`) still end the process when memory runs out, and on a system that overcommits
  memory the process can be killed before any of this is noticed. A per-script budget would need a limit
  that somebody chooses, and accounting that is exact; neither is there yet.
- Known differences from CPython 3.14 in the basic types, besides the 64-bit integers: a `str` cannot hold
  surrogate code points; sorting values that have no total order (a NaN among floats, sets compared by
  inclusion) can leave them in another order; error messages carry no "Did you mean" suggestion; and `dir`,
  `open`, the dunder methods called by name and the less used members of the number types, `range` and the
  dictionary views are not there yet.
