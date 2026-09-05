# Prompt: finish Perceus, so nothing leaks and counting is nearly free

Paste this as the next task.

---

Work in `/Users/sashoush/Workspace/tsllvm`. Every heap value is counted and
every program compiles through one path. What is left is making the counting
cheap, making the two remaining leaks go away, and turning a cycle into a
compile error.

## Non-negotiable, in priority order

1. `just conformance`, `just conformance`, `just verify`,
   `just runtime` and `just rc` stay green. There is no longer a
   second path to check against, so the references are bun, node and
   `tsc --strict`, which are stronger ones. A program that behaves differently
   under `--rc-check` than without it is a bug in the counting, never in the
   program.
2. Fix causes. Do not weaken a test, narrow an example, or special-case a
   benchmark. A construct that is not supported is a compile error naming it,
   never a silent miscompile.
3. Build every counting change against `--rc-check`, which poisons a block
   before it returns to the free list and traps on a count that has gone wrong.
   It found four of the five bugs in the last round at the point of the mistake
   rather than as a plausible wrong answer several seconds later. `just rc`
   runs every program both ways.
4. Measure. `benchmarks/memory.sh` reports peak RSS against bun and node, and
   `--stats` reports bytes allocated and bytes still live at exit. A memory
   change with no number attached is not finished.

## Where this stands

There is one path: `loader.rs` to `crates/tsllvm/build.rs` to `mir.rs` to `rc.rs` to
`emit.rs`, with `infer.rs` doing the type check and the representation
fixpoint. Reference counting is always on and there is no flag for it.
`lower.rs`, the direct walk from the AST to LLVM, is deleted; it was 5,800
lines and the whole compiler is now 19,000.

A program is no longer one file. `loader.rs` walks the import graph, parses
every file it reaches, and renumbers node and symbol ids into one space, so all
of them compile into one MIR module and every pass still sees every call site.
Everything below still holds: nothing about counting changed, and the two leaks
in section 1 are still there.

`rc.rs` implements three rules. A counted local owns what it holds and starts
holding nothing. Storing releases what was there and takes what arrives, and a
value that arrives borrowed is incremented first. Every read borrows, so the
last read is where a value lets go. Liveness gives all three.

Everything is counted: strings, arrays, iterators, maps, sets, class instances,
structural objects, tuples, closures, captured environments, the cells a
captured variable is assigned through, and boxed optionals. Measured over five
hundred rounds each, every one of those ends with the same 432 bytes live that
an empty program does. On `wc.ts` over a 5.3 MB input, 808 bytes are live at
exit out of 76,779,416 allocated, and median peak RSS is 73.5 MB against
100.8 MB for bun and 179.9 MB for node.

Every counted object carries the same two words:

```c
int32_t rc;    // >0 thread-local, <0 shared and atomic, 0 persistent
int32_t kind;  // a tag per type, so --rc-check catches a drop of a freed block
```

Where they sit differs, and the difference is deliberate. A string, an array, a
map and an iterator keep them as their first two fields, because the runtime
lays those out. Everything the *compiler* lays out keeps them in the eight bytes
*before* the pointer: no field index, struct size or `getelementptr` in the
emitter had to move, and an object the escape analysis put in the frame reserves
the same eight bytes zeroed, which reads as persistent.

An array cannot have its release specialised at the site, because its payload is
uniform and the compiler does not lay it out. It carries a `TsElemOps` instead:
one static constant per element type, holding that type's dup and drop. That is
what keeps `Map.keys()`, which hands back the map's own keys, from being
released by an array that never took a reference to them. A closure carries the
same thing for its environment, because a function type says nothing about what
a lambda captured.

## What has landed since this was written

Two rounds of work against the prompt that became `NEXT-ES2027.md`, neither of
which touched counting. Both are recorded here because they moved what the rest
of this file describes.

Modules, in commit `f512516`. `import` and `export` in every form, relative
paths, `node_modules` with `package.json` `exports`/`module`/`main`, `require`
and `await import()` of a literal, `import.meta`. Module bodies run depth first
in specifier order; an import cycle is an error naming the files in it, and so
is importing a value declared only in a `.d.ts`. Two files may each declare a
`parse` and each gets its own key, so a program of one file emits the IR it
always did.

The operators and declarations a real file uses, in `f512516` and `c8bf75b`:
`typeof`, `void`, `in`, the comma operator, `&&=`, `||=`, `??=`, `for...in`,
`enum`, static class members, `#private` fields, rest parameters, `instanceof`
with the narrowing that makes a downcast reachable, tagged templates, tuple
spread, and class expressions. `delete`, spreading an array into a call, and
`new.target` are compile errors that say why.

One silent divergence went with them: `Object.keys` answered in layout order,
which is alphabetical, where JavaScript answers in the order the keys were
written. A shape carries both orders now, and a layout written two ways is an
error naming the property.

One crash went too, and it was in this file's territory. A polymorphic class is
released through its vtable, and `null` is a singleton shaped like a string, so
field zero of it is a header word and the call went to address zero. A
`Shape | null` holding null was enough to segfault. Nothing in the suite had a
polymorphic class in a nullable slot, and `--rc-check` does not catch it either:
no count was ever wrong, so there was nothing for the poison to find. The
release itself jumped to nothing.

The references are now 35 programs under `just conformance` against bun, node and
`tsc --strict`, and 55 under `just rc` both ways. `node` runs them with
`--experimental-transform-types` rather than strip-only, because an enum needs
code generated for it and strip-only refuses the file.

## 1. Both leaks are closed

Done, in the commit this paragraph landed with. Kept here because the numbers
are what the rest of the file is measured against.

**A `throw` releases the frames it passes through.** Unwinding is table driven:
`invoke` and landing pads, `__gxx_personality_v0`, `_Unwind_RaiseException`,
and DWARF call frame information. `setjmp`, the `Handler` free list and the
per-task handler chain are gone. Twenty thousand throws past a frame holding a
string and an array, under `--stats`:

```
before   live=3,840,632
after    live=240
```

Only a frame that owns a counted value across a call that can throw gets a pad.
`crates/tsllvm/build.rs::unwind_target` records an edge at every such call, `rc.rs` decides
what dies on it, and `rc::finish_unwind_edges` deletes the edges that earned
nothing and folds the block back together, so a function with nothing to lose
emits what it emitted before. Across `benchmarks/run.sh` that costs nothing
measurable: interleaved runs of the two builds have the same minimum on every
case, including the two slowest.

Three things the design had to be corrected on, each measured rather than
argued:

- **`__cxa_begin_catch` cannot be held across a handler body.** `NEXT-UNWIND.md`
  said to pair it with `__cxa_end_catch` around the handler. libc++abi calls
  `std::terminate` the moment a second foreign exception is raised while one is
  still marked as being handled, which `catch (e) { throw e }` does constantly.
  The runtime frees the exception header itself instead, and libc++abi's
  handler stack stays out of it. `runtime/probes/nested_foreign_catch.sh`.
- **The link line does change**: `__gxx_personality_v0` is in libc++abi here,
  not libSystem, so `-lc++abi` is on it. Superseded by `NEXT-LIBCXX.md`, which
  replaced that function with `runtime/personality.c`: the C++ standard library
  is now on the line for `ada` alone, and a program that mentions no URL links
  none of it.
- **A runtime helper that calls the program's own code can throw**, and the
  table has to say so. `ts_array_sort` calls the comparator through `qsort` and
  was marked `nounwind`, so a `try` around a `sort` got no landing pad and the
  throw walked out of the process. `setjmp` did not care what the table said,
  which is why this only surfaced here. `tests/conformance/unwinding.ts`
  pins it.
- **`nounwind` has to be accurate across the call graph, and the runtime is
  part of that graph.** C has no exceptions, so clang marks every function in
  `runtime.c` `nounwind`; under LTO `ts_throw` inlines into its caller, the
  caller inherits the claim, and LLVM deletes the unwind edge of every `invoke`
  reaching it. Every pad in the program goes with it and the throw reports
  itself uncaught. The runtime is compiled `-fexceptions`, and the emitter
  computes which bodies can unwind as a fixed point rather than asserting it.
  `uwtable` goes with it: without that attribute LLVM emits no unwind
  information at all and the walk finds nothing.

**A coroutine frame is counted, because a coroutine no longer owns a stack.**
An async body is split at each `await` into a state machine. `coro.rs` computes
what is live across the split and gives each of those a frame slot. The `await`
itself becomes three things: a settled-promise check, a park that spills and
returns, and a resume target the dispatch switch at the top of the body jumps
to. The frame is an ordinary counted object, so `ts_spawn` is handed its
release and a task that ends releases what it was holding.

`ts_switch`, the hand-written register save on two architectures, `makecontext`,
`TS_STACK_SIZE`, the stack pool and the per-task handler chain are all deleted.
Awaiting an already-settled promise never parks, which is the path that
matters: it is a load, a branch and a call.

```
case        before     now     bun    node
await          140      13      19      34     one million awaits of a resolved promise
spawn           29       3       5      10     start a task, then await it
await --stats   120 MB   240 bytes live at exit
```

Promises are counted now, which they had to be once anything freed them: forty
bytes an `await` was all that `benchmarks/micro/await.ts` had left live. A
`throw` carries its value's counting operations with it, so a rejected promise
can hand the same value to every `await` of it and keep one of its own.

Two more leaks went with those, both in the same place: a value handed over as
raw bits. A promise and a generator each own what they settle or yield with,
so `ts_await_value` and `ts_gen_value` hand the reader a reference of its own
and `produces_owned` says so on the other side. Without that the bits were an
integer nothing could see through: the release pass had the promise die at the
very call that read the value out of it, and freed the value first. Awaiting a
string leaked one per await; reading one out after the promise died was worse.

Resuming takes a value back out of its frame slot and empties it, rather than
copying it. A container store does not release what was there yet, which is
section 2's work, so a loop that parks every turn would otherwise strand the
previous turn's value in the slot it reuses: 128 bytes an iteration, without
bound. `tests/leaks/await_in_loop.ts` is that shape, and the number it has
to hold is the same for two thousand turns as for four thousand.

## 2. Make the counting cheap

What is there now emits an increment for every borrowed store and a release at
every last read, including the pairs that immediately cancel. Perceus is the
set of transformations that removes them. Read the paper before starting:
Reinking, Xie, de Moura and Leijen, *Perceus: Garbage Free Reference Counting
with Reuse*. It ships in Koka and in Lean 4.

Two of the three are partly in. An object the escape analysis kept in the frame
is not counted at all, and a parameter a function only reads is borrowed rather
than retained. Without the second, ten million calls to a one-line method cost
15 ms against 0, because every call incremented `this` on entry and released it
on the way out.

**Ownership passing.** `Operand` already distinguishes `Copy` from `Move`, and
the builder emits `Copy` almost everywhere. Where a read is the last one *and*
the consumer takes ownership, promote it to a move and drop both the increment
and the release. `pop` and `shift` are the one place this is already done, and
they show the shape: `RValue::Use(Operand::Move(Place::Cell(slot)))` takes the
element out of the array instead of reading it, so the array's lost reference
and the caller's new one cancel. The distinction that matters: a runtime helper
*borrows* its arguments, so a move into one leaks. Work out per position whether
ownership transfers, rather than per local.

**Borrowed parameters, the rest of them.** `rc::mark_borrowed_params` answers
the easy question: a parameter is borrowed when nothing in the body retains it,
where retaining means a container store, an aggregate element, a return, a
throw, or a copy into a local. That last clause is what makes it conservative,
because a copy into a local is how almost everything is written. Following the
copy to see whether *it* is retained needs the same fixed point over the call
graph that stage 3 wants.

**Old values at a container store.** Done. `arr[i] = s` and `obj.f = s` took a
reference for `s` and left what was there unreleased: 64 bytes an overwrite,
without bound, and the third of the three leaks. It is the only one reachable
without a `throw` or an `await`.

`rc::Slots` carries what each slot holds, because releasing it needs the type
and only the layouts know that. A slot the runtime hands back is left alone:
`ts_map_insert` releases what it replaces itself, and `ts_array_push_slot`
hands back a slot that was never anything, which is the distinction between the
two that had to be made rather than assumed.
`tests/leaks/container_overwrite.ts` measures all four kinds of slot.

Two older mistakes were cancelling this one out, and closing it is what made
them visible. Both are in `tests/conformance/captured_cells.ts`:

- **Returning a captured variable gave away a reference nobody gave up.** A
  read through a cell borrows, so the caller released a value the cell still
  held and the next read was of freed memory. `return` and `throw` take an
  owned operand now.
- **`Place::Local(l)` and `Place::Cell(l)` both report `l`**, so taking a
  reference for a captured variable incremented the *cell* as though it were
  the string inside it, landing on the first word of a value whose count is not
  there. The place decides now, not the local.

The cost is real and it is where the rest of this section starts: two million
stores of a counted value into an array went from 5 ms to 10 ms, against 3 ms
for bun and node. Nothing in `benchmarks/run.sh` moved, because none of its
loops stores a counted value in the hot path.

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

## 4. Nothing checks one lowering against another any more

`mir-test.sh` compared the two paths, and with one path left it is gone.
`just rc` replaces it with a weaker axis: every program with and without
`--rc-check`.

That is a real loss of coverage, and three miscompiles found in the last round
show what it cost even when the comparison existed. Each was a construct no
example happened to use, so nothing compared it against anything:

```ts
isNaN(Number("zz"))                   // false: the NaN was held as an integer
(a, b) => a.localeCompare(b)          // an i32 stored into a double slot
function f([a, b]: [number, string])  // a double loaded as a pointer
acc += f()                            // read the target after evaluating f
const f = (s: string) => pfx + s      // a pointer stored into a double slot
```

All five were found by writing a program, not by a suite. A generator that
walks the grammar and differentially tests against node would be worth more
than any individual fix. Failing that, every construct the builder handles
needs an example that exercises it.

## Traps, all of which cost a debugging session already

**An interior pointer keeps its container alive.** Every helper that hands back a
slot to fill (`push`, `Map.get`, `pop`) returns an address inside a counted
object, and the load or store that follows dereferences it. Liveness has to see
that as a read of the container, or the container's release lands between the two
and the store writes into freed memory. `LocalDecl::borrows` records it and
`rc::through_borrows` expands it; `crates/tsllvm/build.rs::slot_temp` is the only way to make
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
caller's value. `rc::mark_borrowed_params` is what makes that safe to exploit
rather than merely something to avoid.

**`boxed` does not mean "a cell".** A local marked `boxed` holds a pointer to a
value rather than the value, and that is true both of a captured variable's cell
and of the slot `push` or `Map.get` hands back. The first is an allocation to
release; the second points inside one and releasing it corrupts the heap.
`LocalDecl::cell` is the one that means an allocation.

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

**One place decides a variable's representation.** `crates/tsllvm/build.rs::var_repr` defaults
to `Int`, which is where the demotion fixpoint starts. Defaulting the other way
is not merely slower: it stops an integer loop folding to its closed form and
turns `02_loop_overhead` from 0 ms into a hundred million float iterations.

**An absent representation reads back as `Int`, so every path has to record
one.** `infer.rs::rp_call` returned early from a call it did not recognise
without walking the arguments, and the nested expression then held a NaN as an
integer. `rp_args` exists so no path can return without walking them.

**`emit.rs::coerce` asserts rather than falling through.** It had no
`i32`-to-`double` rule and returned the value unchanged, which stored four
bytes into an eight-byte slot. A missing conversion between two scalar types is
now a panic naming both.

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
