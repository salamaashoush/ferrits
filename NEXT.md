# Prompt: finish Perceus, so nothing leaks and counting is nearly free

Paste this as the next task.

---

Work in `/Users/sashoush/Workspace/tsllvm`. Reference counting exists and is
correct for one type. Finish it: make it cover every heap value, make it cheap,
and make "no leaks" true rather than nearly true.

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
   Seven of the nine bugs in the last round were found by it at the point of
   the mistake rather than as a plausible wrong answer several seconds later.
   Run the suites both with and without it.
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

It works: a loop allocating fifty thousand strings goes from 6,400,224 bytes
live at exit to 224, with peak falling from 6.4 MB to 352 bytes.

It is also, so far, naive counting on strings alone.

## 1. Count every heap value

`rc::runtime_counts` currently answers true for `Ty::Str` and nothing else.
The analysis in `rc.rs` already reasons about every counted type, so widening
that predicate is the compiler-side change; the runtime is what has to catch
up.

This is the task that moves the number that matters. `wc.ts` on a 5.3 MB input
allocates 80.7 MB and, even with `--rc`, still has 80.7 MB live at exit. The
reason is structural rather than subtle: 1.08 million of those allocations are
string headers held inside arrays, and an array has no header, so nothing ever
releases what it holds.

Give every heap value a header. Strings already have one:

```c
int32_t rc;    // >0 thread-local, <0 shared and atomic, 0 persistent
int32_t kind;
```

Arrays, maps, class instances, structural objects, tuples, closures, closure
environments, coroutine frames, boxed options and captured cells all need the
same. For the ones the compiler lays out, put the header in the layout as field
zero and extend `emit.rs::field_bias`, which already shifts past the vtable
pointer for a class in a hierarchy.

Releasing an aggregate has to release what it holds. The compiler knows each
layout, so emit a release function per class and per shape rather than putting
a type descriptor in the runtime and walking it: that is what Koka and Lean do,
and it inlines. An array needs its element kind in the header so its release
can walk the payload; `builtins::elem_kind` already computes that number.

Do it one kind at a time, widening `runtime_counts` as each lands, with the
suites green in between. When arrays are counted, `wc.ts` should drop by most
of its 80 MB. Say by how much.

## 2. Make the counting cheap

What is there now emits an increment for every borrowed store and a release at
every last read, including the pairs that immediately cancel. Perceus is the
set of transformations that removes them. Read the paper before starting:
Reinking, Xie, de Moura and Leijen, *Perceus: Garbage Free Reference Counting
with Reuse*. It ships in Koka and in Lean 4.

**Ownership passing.** `Operand` already distinguishes `Copy` from `Move`, and
the builder emits `Copy` everywhere. Where a read is the last one *and* the
consumer takes ownership, promote it to a move and drop both the increment and
the release. The distinction that matters, and the one that already caused a
bug: a runtime helper *borrows* its arguments, so a move into one leaks. Work
out per position whether ownership transfers, rather than per local.

**Borrowed parameters.** Every counted parameter is incremented on entry today,
because a call does not hand its arguments over. Where a function only reads a
parameter and never stores it anywhere that outlives the call, the increment
and the matching release are both unnecessary. This needs an interprocedural
summary computed to a fixed point over the call graph, which does not exist yet
and which stage 3 below also wants.

**Reuse.** A value whose count reaches one at the point it is consumed can be
updated in place instead of freed and reallocated. This is what makes
functional-style array and object updates fast, and it is the single largest
win in the paper. It needs the release to be specialised at the site rather
than called: a `drop` that can see the value is unique becomes a reuse token.

Report the increments and releases emitted before and after, per benchmark.
`--rc` already counts them, and `Report::cancelled` exists and is always zero
because nothing cancels yet.

## 3. Cycles, which counting cannot reclaim

Decided already, and worth not relitigating: an unannotated cycle is a compile
error, not a leak and not a collector.

This works here specifically because object literals are banned, classes are
nominal, and the whole program is compiled at once, so the field graph is fully
known. Compute which classes are mutually recursive through a mutable field. A
cycle in that graph without a `weak` annotation on a back edge is an error
naming the exact field that closes it. Closure environments are nodes in that
graph too: a closure capturing a cell that holds the closure is a cycle the
class graph alone will not show.

Test both directions. A program that builds a cycle must fail to compile with
that message, and a program whose class graph is acyclic must link no cycle
machinery at all.

## 4. Exceptions currently skip every release in between

The runtime unwinds with `setjmp` and `longjmp`. A throw jumps straight to the
nearest handler and every frame in between is skipped, so no release placed in
those frames runs. That is a real leak on every throwing path and it is not
reachable from `rc.rs`.

The MIR already records the unwind edge on `Term::Call`, and `emit.rs`
deliberately does not branch on it. Making it real means `invoke` and landing
pads, a personality routine, and a runtime that raises rather than jumps. The
coroutine scheduler parks a task mid-frame at `ts_await`, so a task that is
never resumed also has to run its releases; work out what happens to a parked
frame that is dropped.

Until this lands, say so in the README rather than claiming no leaks.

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

None is deep. When `mir-test.sh` reports zero not-yet-supported, make `--mir`
the default, delete `lower.rs`'s AST walk, and remove the flag. Until then
`lower.rs` is the reference the MIR path is checked against, which is worth
more than the duplication costs.

## Traps, all of which cost a debugging session already

**A helper that hands back its argument is handing back a reference.** The
convention is that arguments are borrowed and the returned string is owned by
the caller. The trap is the no-op path: `replaceAll` with no match and
`padStart` on a string already long enough both looked like they returned the
argument untouched and were in fact giving away a reference they did not hold.
Audit every new helper for its early returns.

**Nothing may be written into another block until every block is rewritten.**
Placing a release into a successor as each block is decided lets the next
block's rewrite read that release as if the program had asked for it, and
release again. Collect and apply afterwards.

**A release for a call's arguments cannot sit at the end of the block.** The
backend emits statements before the terminator, so it would free the arguments
on the way into the call. It belongs where control lands afterwards.

**A parameter arrives borrowed.** Releasing one at its last read frees the
caller's value.

**An aggregate keeps what it is built from**, and that depends on the elements
being counted, not on the aggregate being counted.

**The emitter stores at the destination's type, not the value's.** Under opaque
pointers an `i64` written into a slot holding a double verifies cleanly and
reads back as garbage. `emit.rs::place_ll` is the one place that decides this.

**`@ts.null` is a persistent string, not a one-byte global**, because a counted
`T | null` can hold it and releasing it has to do nothing. It has to be
declared after `%TsString`: a struct used before it is defined is opaque, and
an initialiser for it has the wrong number of elements.

**One place decides a variable's representation.** `build.rs::var_repr`
defaults to `Int`, which is where the demotion fixpoint starts. Defaulting the
other way is not merely slower: it stops an integer loop folding to its closed
form and turns `02_loop_overhead` from 0 ms into a hundred million float
iterations.

**Run the verifier after every pass.** `verify.rs` checks the graph is a graph:
edges land on blocks that exist, places name locals that exist, counting is
only applied to counted types, and no statement reads a local before every path
has written it. It has caught its own dataflow bug and several of the release
pass's.

## After all of that

Threads, which is the reason the counting is not atomic. The design is settled
and written down in the conversation that produced this file: thread-local
non-atomic counts by default, `shared class` and `SharedArray` with atomic
counts, the one-way reference rule that TC39's shared structs and WebAssembly's
shared-everything threads both arrived at independently, and cross-thread
transfer along the lines of Swift's SE-0414 region isolation. The whole payoff
of that design is that a non-atomic count is the default, which only means
something once counting is everywhere and nearly free.
