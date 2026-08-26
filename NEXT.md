# Prompt: finish Perceus, so nothing leaks and counting is nearly free

Paste this as the next task.

---

Work in `/Users/sashoush/Workspace/tsllvm`. Reference counting covers five
types and is correct for them. Finish it: make it cover the rest, make it
cheap, and make "no leaks" true rather than nearly true.

## Non-negotiable, in priority order

1. `./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh` and
   `./runtime/tests/run.sh` stay green. `MODE=--rc ./mir-test.sh` and
   `MODE=--mir ./mir-test.sh` must report the same count, and neither may
   report a failure. A program that behaves differently with counting on than
   with it off is a bug in the counting, never in the program.
2. Fix causes. Do not weaken a test, narrow an example, or special-case a
   benchmark. A construct that is not supported is a compile error naming it,
   never a silent miscompile.
3. Build every counting change against `--rc-check`, which poisons a block
   before it returns to the free list and traps on a count that has gone wrong.
   It found four of the five bugs in the last round at the point of the mistake
   rather than as a plausible wrong answer several seconds later. Run the
   suites both with and without it: `MODE="--rc --rc-check" ./mir-test.sh`.
4. Measure. `benchmarks/memory.sh` reports peak RSS against bun and node, and
   `--stats` reports bytes allocated and bytes still live at exit. A memory
   change with no number attached is not finished.

## Where this stands

The compiler has two paths. `lower.rs` walks the AST straight to LLVM and is
still the default. The MIR path (`build.rs` to `mir.rs` to `emit.rs`) is
selected with `--mir`, and `--rc` adds counting on top of it. Thirty-nine of
forty-five programs compile through the MIR path and produce byte-identical
output to the AST path, with or without `--rc`.

`rc.rs` implements three rules. A counted local owns what it holds and starts
holding nothing. Storing releases what was there and takes what arrives, and a
value that arrives borrowed is incremented first. Every read borrows, so the
last read is where a value lets go. Liveness gives all three.

Strings, arrays, iterators, maps and sets are counted. On `wc.ts` over a 5.3 MB
input that is the whole program: bytes still live at exit went from 76,779,368
to 936, and median peak RSS from 78.7 MB to 74.2 MB, against 100.8 MB for bun
and 179.9 MB for node. Total bytes allocated did not move, because the program
genuinely does allocate 76 MB; what changed is that it gives them back.

Every counted object now begins with the same two words:

```c
int32_t rc;    // >0 thread-local, <0 shared and atomic, 0 persistent
int32_t kind;  // a tag per type, so --rc-check catches a drop of a freed block
```

An array cannot have its release specialised at the site, because its payload
is uniform and the compiler does not lay it out. It carries a `TsElemOps`
instead: one static constant per element type, holding that type's dup and drop.
`rc::elem_ops` names it, `ts_array_new` takes it, and whoever builds the array
decides. That is what keeps `Map.keys()`, which hands back the map's own keys,
from being released by an array that never took a reference to them.

## 1. Count the rest

`rc::runtime_counts` answers true for `Str`, `Array`, `Iter`, `Map` and `Set`.
What is left is everything the compiler lays out itself: class instances,
structural objects, tuples, closures, closure environments, coroutine frames,
boxed options and captured cells. Measured, one round of five hundred:

```
class with two fields   192 bytes leaked per round
object literal          192
Error in a catch        240
arrow function          32   (the closure and its environment)
```

For these the layout is known, so the release is a function per class and per
shape emitted next to it rather than a type descriptor the runtime walks: that
is what Koka and Lean do, and it inlines. The header goes in the layout as
fields zero and one, and `emit.rs::field_bias` already exists to shift past it,
as it does today for a class's vtable pointer.

Three things to work out before starting:

- **`lower.rs` shares the layouts.** Both backends emit `%C.Name`, `%S.n`,
  `%T.n` and `%Env.n`, and `infer.rs` computes the `size` passed to `ts_alloc`.
  All three have to move together or the AST path reads the wrong offsets.
- **An object the escape analysis put on the stack must never be released.**
  `New { on_stack: true }` is an `alloca`, and the answer is free: the alloca is
  zero-initialised, and a count of zero already means persistent.
- **A base-typed pointer needs the derived class's release.** A polymorphic
  class already has a vtable; a fixed slot in it is the obvious place.

Do it one kind at a time, widening `runtime_counts` as each lands, with the
suites green in between.

## 2. Make the counting cheap

What is there now emits an increment for every borrowed store and a release at
every last read, including the pairs that immediately cancel. Perceus is the
set of transformations that removes them. Read the paper before starting:
Reinking, Xie, de Moura and Leijen, *Perceus: Garbage Free Reference Counting
with Reuse*. It ships in Koka and in Lean 4.

**Ownership passing.** `Operand` already distinguishes `Copy` from `Move`, and
the builder emits `Copy` almost everywhere. Where a read is the last one *and*
the consumer takes ownership, promote it to a move and drop both the increment
and the release. `pop` and `shift` are the one place this is already done, and
they show the shape: `RValue::Use(Operand::Move(Place::Cell(slot)))` takes the
element out of the array instead of reading it, so the array's lost reference
and the caller's new one cancel. The distinction that matters: a runtime helper
*borrows* its arguments, so a move into one leaks. Work out per position whether
ownership transfers, rather than per local.

**Borrowed parameters.** Every counted parameter is incremented on entry today,
because a call does not hand its arguments over. Where a function only reads a
parameter and never stores it anywhere that outlives the call, the increment and
the matching release are both unnecessary. This needs an interprocedural summary
computed to a fixed point over the call graph, which does not exist yet and
which stage 3 below also wants.

**Reuse.** A value whose count reaches one at the point it is consumed can be
updated in place instead of freed and reallocated. This is what makes
functional-style array and object updates fast, and it is the single largest win
in the paper. It needs the release to be specialised at the site rather than
called: a `drop` that can see the value is unique becomes a reuse token.

Report the increments and releases emitted before and after, per benchmark.
`TSLLVM_RC_STATS=1` prints them per function, and `Report::cancelled` exists and
is always zero because nothing cancels yet.

The one measured cost so far: `03_array_write` runs at 2 ms and `--rc` does not
change that, but an array header taken from the bump chunks instead of the
general allocator made it 4 ms, reproducibly, with the emitted code identical
either way. The same change made a churn of 300,000 three-element arrays 9 ms
instead of 13. Header reuse therefore belongs with the reuse analysis, where the
allocator can be measured as a whole rather than one object at a time.

## 3. Cycles, which counting cannot reclaim

Decided already, and worth not relitigating: an unannotated cycle is a compile
error, not a leak and not a collector.

This works here specifically because object literals are banned, classes are
nominal, and the whole program is compiled at once, so the field graph is fully
known. Compute which classes are mutually recursive through a mutable field. A
cycle in that graph without a `weak` annotation on a back edge is an error naming
the exact field that closes it. Closure environments are nodes in that graph too:
a closure capturing a cell that holds the closure is a cycle the class graph
alone will not show.

Test both directions. A program that builds a cycle must fail to compile with
that message, and a program whose class graph is acyclic must link no cycle
machinery at all.

## 4. Exceptions still skip the releases in between

The runtime unwinds with `setjmp` and `longjmp`. A throw jumps straight to the
nearest handler and every frame in between is skipped, so no release placed in
those frames runs.

Half of this is now right. A `throw` caught by a `try` in its own function
records the block that installed the handler in `Block::resume`, and `rc.rs`
treats everything live there as still held at the throw. Without that, the throw
released and then the handler edge released again, which `--rc-check` caught as
a double free. A throw that leaves its function still skips whatever the frames
in between were holding, which is a leak on every such path.

Making it real means `invoke` and landing pads, a personality routine, and a
runtime that raises rather than jumps. The MIR already records the unwind edge on
`Term::Call` and `emit.rs` deliberately does not branch on it. The coroutine
scheduler parks a task mid-frame at `ts_await`, so a task that is never resumed
also has to run its releases; work out what happens to a parked frame that is
dropped.

## 5. Finish the MIR path and delete the other one

Six programs still compile only through the AST path:

```
closures.ts      a named function used as a value, which needs a closure thunk
stdlib.ts        it.next() on an iterator
iterators.ts     the same
classes.ts       get and set accessors
tuples.ts        destructuring in a for-of binding
concurrent.ts    new Promise
```

Two more constructs miscompile rather than being rejected, both on `--mir` with
or without `--rc`, and both reduce to one line:

```ts
const f = (s: string): string => s;   // 'ptr' stored into a slot typed double
a.find(p); a.some(p); a.every(p);     // load void, from an unfilled result
```

The first is `build.rs::var_repr` defaulting for a binding whose type it did not
find; the second is `array_iter` leaving `out` unwritten on a path. Neither is
deep, and until they are fixed neither is a compile error naming the construct,
which rule 2 says it has to be.

Nothing catches this class of bug today: `mir-test.sh` compares the two paths
only on programs an example happens to contain, so a construct no example uses
diverges silently. Both of the above, and the evaluation-order bug that
`acc += f()` turned out to be, were found by writing a program rather than by a
suite. A generator that walks the grammar would be worth more than any of the
individual fixes.

When `mir-test.sh` reports zero not-yet-supported, make `--mir` the default,
delete `lower.rs`'s AST walk, and remove the flag. Until then `lower.rs` is the
reference the MIR path is checked against, which is worth more than the
duplication costs.

## Traps, all of which cost a debugging session already

**An interior pointer keeps its container alive.** Every helper that hands back a
slot to fill (`push`, `Map.get`, `pop`) returns an address inside a counted
object, and the load or store that follows dereferences it. Liveness has to see
that as a read of the container, or the container's release lands between the two
and the store writes into freed memory. `LocalDecl::borrows` records it and
`rc::through_borrows` expands it; `build.rs::slot_temp` is the only way to make
such a local.

**A snapshot outlives what it was taken from.** `for (const k of m.keys())` reads
the map for the last time when it builds the snapshot, so the map is released
while the array is still being walked. The array has to own its elements, not
borrow them.

**JavaScript reads a compound assignment's target first.** `acc += f()` uses the
value `acc` had on the way in, even when `f` assigns to it. Building the read
into the statement that stores the result reads it afterwards instead, which is
the opposite answer. The same applies to `a[i] += f()` and to `s += g()`.

**An exception handler is not free.** `ts_handler_push` allocated a `jmp_buf`
per execution of a `try` and nothing ever reclaimed it: two hundred bytes leaked
per iteration of any loop containing one, whether or not it threw. Handlers are
strictly last in, first out, so they are recycled now and the total is bounded
by the deepest nesting the program reaches.

**A cached value the runtime hands out belongs to nobody.** `ts_argv` and
`ts_env` return the same object to every caller, and the convention that a call
returns something owned would have the first caller free it. Both are persistent.

**A fold in the runtime has to release its intermediates.** `ts_array_join` built
its result with repeated concatenation and dropped none of the spine, which was
2,912 bytes per twenty-element join. The default sort comparator built two
strings per comparison and released neither.

**A helper that hands back its argument is handing back a reference.** The
convention is that arguments are borrowed and the returned string is owned by the
caller. The trap is the no-op path: `replaceAll` with no match and `padStart` on
a string already long enough both looked like they returned the argument
untouched and were in fact giving away a reference they did not hold. Audit every
new helper for its early returns, and for scratch buffers it forgot to free.

**Nothing may be written into another block until every block is rewritten.**
Placing a release into a successor as each block is decided lets the next block's
rewrite read that release as if the program had asked for it, and release again.
Collect and apply afterwards.

**A release for a call's arguments cannot sit at the end of the block.** The
backend emits statements before the terminator, so it would free the arguments on
the way into the call. It belongs where control lands afterwards.

**A parameter arrives borrowed.** Releasing one at its last read frees the
caller's value.

**An aggregate keeps what it is built from**, and that depends on the elements
being counted, not on the aggregate being counted.

**The emitter stores at the destination's type, not the value's.** Under opaque
pointers an `i64` written into a slot holding a double verifies cleanly and reads
back as garbage. `emit.rs::place_ll` is the one place that decides this. It is
also why a map's value is now held in a slot typed at the value rather than as
bits: `ToBits` erased the type, so the ordinary container rule never took a
reference for it and the map held a dangling pointer.

**`@ts.null` is a persistent string, not a one-byte global**, because a counted
`T | null` can hold it and releasing it has to do nothing. It has to be declared
after `%TsString`: a struct used before it is defined is opaque, and an
initialiser for it has the wrong number of elements.

**One place decides a variable's representation.** `build.rs::var_repr` defaults
to `Int`, which is where the demotion fixpoint starts. Defaulting the other way
is not merely slower: it stops an integer loop folding to its closed form and
turns `02_loop_overhead` from 0 ms into a hundred million float iterations.

**`--stats` lies unless every free path accounts for itself.** `map_reindex` freed
the old index table without releasing it, which read as a 64 KB leak that was not
there. A number that surprises you is worth checking against the allocator before
it is worth debugging as a leak.

**Run the verifier after every pass.** `verify.rs` checks the graph is a graph:
edges land on blocks that exist, places name locals that exist, counting is only
applied to counted types, and no statement reads a local before every path has
written it. It has caught its own dataflow bug and several of the release pass's.

## After all of that

Threads, which is the reason the counting is not atomic. The design is settled
and written down in the conversation that produced this file: thread-local
non-atomic counts by default, `shared class` and `SharedArray` with atomic
counts, the one-way reference rule that TC39's shared structs and WebAssembly's
shared-everything threads both arrived at independently, and cross-thread
transfer along the lines of Swift's SE-0414 region isolation. The whole payoff of
that design is that a non-atomic count is the default, which only means something
once counting is everywhere and nearly free.
