# Reference counting

Every heap value this compiler makes is reference counted, and the counting is
decided while compiling rather than at run time. The shape is Perceus, from
Reinking, Xie, de Moura and Leijen (*Perceus: Garbage Free Reference Counting
with Reuse*, the scheme Koka and Lean 4 ship): ownership is passed rather than
shared, a value read for the last time is moved into whatever consumes it, and
liveness over the MIR is the whole analysis. `crates/tsllvm/src/rc.rs` is the
pass, `runtime/core.c` is the allocator the counts hand blocks back to, and
`crates/tsllvm/src/cycle.rs` with `runtime/cycle.c` is the collector for the
one thing counting cannot free. There is no tracing collector, no flag to turn
counting off, and no second path to compare against: the references are node,
bun and `tsc --strict`, and a program that behaves differently under
`--rc-check` than without it has a bug in the counting and never in the
program.

## Three rules, and liveness gives all of them

The model is three rules. A counted local owns what it holds, and starts
holding nothing. Storing into one releases what was there and takes what
arrives; a value that arrives borrowed is incremented first, and one that
arrives owned is not, because whatever produced it already counted it. Every
read borrows, so after the last read of a local, it lets go. Together those
never leak and never release twice, whatever the control flow does, because
every local's life is bounded by its own last read.

Walking a block backwards with the set of locals still wanted afterwards gives
three things for free. The last read of a value, which becomes a move. The
point a value stops being wanted, which is where its release goes. And the
edges a value dies on, when it is wanted in one successor and not another,
which is where a release has to go on that edge alone. The third is why this is
a graph pass and not a tree pass: a value live down one arm of a branch and
dead down the other has no single point in the source where its release
belongs.

Two things keep it honest. Every counted local starts as null, and releasing
null does nothing, so a release on a path where the local was never assigned is
harmless rather than a crash. And the analysis reasons about every counted
type, while a release is emitted only for a type the runtime can release, so
widening `rc::runtime_counts` is the whole of what a new counted type asks of
the pass.

`rc::insert` runs once per body, after `coro::split` has turned each `async`
body into a state machine and after `rc::Slots` has been built from the
layouts. It first marks what is borrowed rather than owned (frame locals,
parameters, module bindings, captured environments, elements, re-tags, in that
order), then computes the live-out and live-in sets of every block *before
rewriting anything*: the operations the pass inserts are themselves reads, so
measuring liveness afterwards would measure the pass rather than the program.
Every block is rewritten against the original program, and nothing is written
into another block until all of them are done. Placing a release into a
successor as each block was decided let the next block's rewrite read that
release as if the program had asked for it, and release again. The releases a
call's arguments earn cannot sit at the end of the block either: statements run
before the terminator, so they would free the arguments on the way into the
call. They are collected and placed where control lands afterwards, on the
return edge and on the unwind edge both, because a value the call borrowed is
still this frame's whichever way the call left. A value the call *produced*
goes on the return edge alone, since on the path the call threw from it never
existed. Edge releases are placed before those, because placing after a call
interposes blocks the liveness sets never saw; running them the other way round
left every edge whose target it had created invisible, and every `await` of a
rejecting promise stranded whatever the body was holding.

Where a value came from decides whether holding onto it needs an increment, and
`rc::produces_owned` is that decision. A call, a `new`, an aggregate, a
closure, a fresh cell and a concatenation all arrive owned: the runtime's
convention is that a helper borrows its arguments and the value it returns
belongs to the caller. A load out of a place, a field, a length, a cast and a
re-tag all arrive borrowed, because the place still holds the value. The one
that is neither is `FromBits`: a promise and a generator each own what they
settle or yield with, and `ts_await_value` and `ts_gen_value` hand the reader a
reference of its own, because the bits are an integer nothing in the graph can
see through. Without that the release pass had the promise die at the very call
that read the value out of it, and freed the value first; awaiting a string
leaked one per await, and reading one out after the promise died was worse.

An aggregate keeps what it is built from, and that depends on the elements
being counted, not on the aggregate being counted: an object holding a string
takes a reference for the string whether or not the object itself is on the
heap. A `return` and a `throw` take an owned operand, so a terminator that
hands a value on and leaves the local live behind it increments first. `const e
= new Error(""); try { throw e } catch {} e.message` is the shape. Without the
increment the catch releases what it was handed, and the local's own release
then gives back a block that has already gone.

Every body is checked by `crates/tsllvm/src/verify.rs` on the way into the pass
and on the way out. The verifier is deliberately cheap and structural: edges
land on blocks that exist, places name locals that exist, counting is only
applied to counted types, and no statement reads a local before every path has
written it. It has caught its own dataflow bug and several of the release
pass's, and a pass that produces a malformed graph stops the build rather than
emitting IR that verifies and misbehaves.

## What is counted, and where the count sits

Everything: strings, arrays, typed arrays, iterators, generators, maps, sets,
class instances, structural objects, tuples, unions, closures, the environments
they capture, the cells a captured variable is assigned through, boxed
optionals, promises, coroutine frames, streams, statements, workers and ports,
and every builtin object in `ty::BUILTINS`. When counting landed, measured over
five hundred rounds each, every one of the original kinds ended with the same
432 bytes live that an empty program did. On `examples/cli/wc.ts` over a 5.3 MB
input, 808 bytes are live at exit out of 76,779,416 allocated, and median peak
RSS is 73.5 MB against 100.8 MB for bun and 179.9 MB for node
(`benchmarks/memory.sh`, which `just memory` runs). Before counting it was 78.7
MB with every one of those 76 MB still held, and no benchmark got slower.

Every counted object carries the same two words:

```c
int32_t rc;    // >0 thread-local, <0 shared and atomic, 0 persistent
int32_t kind;  // a tag per type, so --rc-check catches a drop of a freed block
```

Where they sit differs, and the difference is deliberate. A string, an array, a
map and an iterator keep them as their first two fields, because the runtime
lays those out. Everything the *compiler* lays out keeps them in the eight
bytes *before* the pointer. No field index, struct size or `getelementptr` in
the emitter had to move when counts were added to classes and objects. And an
object the escape analysis put in the frame reserves the same eight bytes
zeroed, which reads as persistent, so releasing a stack object does nothing
rather than freeing the frame. `rc::rc_before_pointer` answers which of the two
a type is by asking which helper a retain would have called, so an increment
written inline and the call it replaces cannot disagree about where to look.

The encoding is Lean 4's. Positive is a thread-local count updated without
atomics, negative is a count shared across threads and updated atomically, and
zero is persistent, which counting skips entirely. String literals are LLVM
constants in read-only memory and must be zero, because a write to one would
fault, and `@ts.null` is a persistent string rather than a one-byte global for
the same reason: a counted `T | null` can hold it and releasing it has to do
nothing. `ts_argv` and `ts_env` hand the same object to every caller and are
persistent too, since the convention that a call returns something owned would
otherwise have the first caller free it.

`rc <= 0` is the same single comparison `rc == 0` was, so a program that shares
nothing pays nothing at all for the shared half: the fast path is the increment
it always was, and the extra test rides inside the one that was already there.
`benchmarks/run.sh` holds that: not one line of it moved when the negative half
came into use. A shared count's magnitude is its number of references, so
taking one is an atomic decrement, relaxed on the way up because nothing is
published alongside it, and acquire-release on the way down because whoever
runs the free has to see every write the other threads made through the value.
Sharing is one way only: nothing ever makes a shared count thread-local again,
because a value several threads have held cannot be proved back into one
thread's hands. The *read* of a count is a relaxed atomic load and the
thread-local *write* is plain, and which is which is load-bearing. The read has
to be atomic because it races with another thread's atomic write to a value
that has been shared; `--tsan` reported exactly that, four times, on the first
program to share anything. The write has to stay plain because two threads
incrementing a thread-local count is the bug this design exists not to have,
and a relaxed atomic increment from two threads is a lost update that no
sanitiser calls a race. Keeping it plain is what keeps `--tsan` able to say so.

The negative half is what lets a value reach a second thread. A string crosses
a `MessagePort` by being *shared* rather than copied, and a `tsllvm:parallel`
call hands every counted module binding its body reads to the pool before it
wakes it: the emitter writes a share walk per type, the mirror of its clone
walk, and `ts_share_mark` and `ts_share_head` flip each count on the way down.
The walk needs no memo, because a count that is already negative has been
walked, so a value that reaches itself stops on its second visit. What a
parallel body may touch, and why a capture in one is borrowed rather than
counted at all, is in [threads.md](threads.md).

An array cannot have its release specialised at the site, because its payload
is uniform and the compiler does not lay it out. It carries a `TsElemOps`
instead: one static constant per element type, holding that type's dup and
drop, where the element keeps its count for the collector, and how two elements
under a sum tag compare. That is what keeps `Map.keys()`, which hands back the
map's own keys, from being released by an array that never took a reference to
them, and it is why `const ks = [...m.keys()]` is safe when that read is the
map's last: the array owns its elements rather than borrowing them. A
`for...of` over the map itself never builds the array; it walks the entries in
place and keeps the map for the walk, as [optimisations.md](optimisations.md)
says. A closure carries the same thing for its environment, because a function
type says nothing about what a lambda captured.

Everything the compiler lays out gets a release the emitter writes from the
layout, `ts.drop.C.<class>`, `ts.drop.S.<shape>`, `ts.drop.Env.<n>` and so on,
which releases each counted field and gives the block back. A union is one of
its member layouts and its release is a switch over the tag in the object's
`kind` word. A class in a hierarchy is released through its vtable, because the
static type may be a base and the derived class has a bigger block; the
decrement itself is inline and only the object's last release reaches the
vtable, so a release that does not free costs no call. `ts_obj_release` answers
zero for a null pointer and for the `null` singleton, whose header reads as
persistent, so neither reaches the vtable load. That last clause is
load-bearing: `null` is a singleton shaped like a string, field zero of it is a
header word, and before the test a `Shape | null` holding null was enough to
jump to address zero. `--rc-check` cannot catch that one, because no count was
ever wrong.

The `kind` word carries more than the tag. The low eight bits are the type's
tag. Bits 8 to 27 hold the layout number a compiler-laid-out object needs when
it is a member of a discriminated union or a layout the cycle collector walks.
Bit 30 says whether such a number was written at all, since shape zero is a
real layout. The top bits are the collector's colour and buffered marks. Every
read of the number masks the marks off, so the two uses of one word cannot see
each other.

One place in the emitter, `emit::place_ll`, decides the type a store is made
at, and it is the destination's type rather than the value's. Under opaque
pointers an `i64` written into a slot holding a double verifies cleanly and
reads back as garbage. The same rule is why a map's value is held in a slot
typed at the value rather than as bits: `ToBits` erased the type, so the
ordinary container rule never took a reference for it and the map held a
dangling pointer.

## Borrowing: what needs no count of its own

Naive counting emits an increment for every borrowed store and a release at
every last read, including the pairs that immediately cancel. Most of what
`rc.rs` does beyond the three rules is proving that a local needs no reference
of its own, and a local so marked (`LocalDecl::borrowed`) emits no counting at
all. Each proof is narrow on purpose, and each is a shape whose soundness is
one sentence.

**A parameter arrives borrowed.** The caller holds it for the whole call and
its own release lands where the call returns, so the callee needs no reference
unless it keeps the value somewhere that outlives the call. Keeping it means a
container store, an aggregate element, a box, a `return`, a `throw`, or a copy
into a local that does any of those. `rc::mark_borrowed_params` asks
`retained_locals` that question, and every counted parameter not in the answer
is borrowed. Before this every counted parameter was incremented on entry and
released on the way out, and on `benchmarks/suite/09_method_calls.ts`, ten
million calls to a one-line method, that was 15 ms against 0.

A copy keeps its source only where the copy is itself kept, which is a fixed
point over the copies in the body. A copy into a counted local takes a
reference of its own where it is made, so whatever the copy goes on to do is
paid for there. Reading every copy as a keep counted two strings on every
call of `whole` in `lib/global/temporal/duration.ts`, whose only keep is the
message of the error it throws on its cold path, and the library calls it
once per field of every duration it takes; the increments now sit on the
throw arms alone. The copies of a parameter the body only reads are the same
borrow under other names, joined by `close_borrow_group` exactly as a stable
binding's copies are below.

A parameter the body writes is not borrowed at all. A borrowed local emits no
counting, so an owned value assigned into one, `p = p + "x"`, was held by
nothing and released by nobody: 128 bytes a turn, which
`tests/leaks/reassigned_parameter.ts` holds flat. Counted, the write releases
what the parameter held and the exit releases what it wrote.

**A frame object is not counted at all.** A local every one of whose values the
escape analysis kept in the frame is marked `on_stack`; the mark is
`RValue::New { on_stack: true }`, followed through the chain of temporaries the
builder routes a `new` through. Nothing outlives the frame, so the count could
only ever go from one to zero, and passing the slot's address to a helper is
what stops LLVM promoting the object into registers. `09_method_calls` went
from 0 ms to 16 ms on exactly that. What still happens where the local dies is
releasing the fields it holds, and one object gets one such release: every
other local naming it is an alias that borrows the owner, and a group with no
single owner takes the heap instead, because two owners would each let the
fields go. `pane.r` was released once an iteration and again after the loop
before that rule. What the escape analysis itself decides is in
[optimisations.md](optimisations.md).

Copy sites are deduplicated by source local when counting frame owners. Cloning
a loop can assign the same owner to the same alias on two mutually exclusive
paths; that is still one owner. Distinct sources retain the conservative
multiple-owner rule. `frame_copy_lifetime.ts` checks heap payloads, repeated
construction, reassignment and reads after caught exceptions.

**An element read out of a container borrows the container's reference.**
`const p = ps[i]` reads a pointer the array already holds; counting it costs an
increment and a release per turn of the loop around it and buys nothing while
the array is alive and still holds that element. What makes it false is the
array losing the element while the borrow is live, which is a store through an
index, or any call, since a call may pop or splice or reassign. So
`rc::mark_element_borrows` asks for a straight run of statements in one block
with neither in it, and every local the element flows into by a bare copy joins
the same borrow. The region may cross a call only where `rc::confined` proves
nothing outside the body can name the container, which means every mention of
it is the definition that made it, an index either way, its length, or an
argument to a runtime helper. The last is the one worth stating: a helper that
keeps a reference keeps it by storing through a slot, which is a store the test
sees and refuses. That is the shape a hot loop has, where `xs[i].m()` was
paying an increment and a decrement a turn for a reference the array held
throughout. A call to a helper the runtime table marks `READONLY` does not end
the run. Such a helper is a lookup, `ts_map_slot_str` and its siblings: it
reads what it is handed, keeps none of it, answers nothing that is one of its
arguments and writes nothing a program can reach, so it can neither take the
element away nor hold on to it. `m.get(keys[i])` was the shape that paid for
that, an increment and a decrement of a string the array held, on every turn of
`benchmarks/core/map_string_keys.ts`.

Branching readers can use the slot-borrow proof below. Every load in a joined
group must come from the same array, and backward liveness tracks each alias
separately: overwriting one alias does not end another's lifetime. An index
store, container reassignment, opaque call or suspension while any alias is
live prevents borrowing. A call's unreachable normal successor is not evidence
of safety, because a callback can mutate the array and throw into a handler
that still reads the element. `array_branch_borrow.ts` covers branches,
replacement, callbacks, escaping elements and mixed-source assignments.

**A call is opaque only where its effects are.** `crates/tsllvm/src/effects.rs`
summarises, per body and solved to a fixed point over the call graph, what the
body and everything it calls may take out of a container: an element removed
from or overwritten in an array, keyed by the element's class root, and a field
written, keyed by its class root and index. A closure called through a value, a
witness, a foreign function, an `await` and a runtime helper handed a closure
or an object are anything at all; a lookup and a pure helper are nothing; a
helper handed an array may take its elements unless it only reads, copies or
adds. A slot borrow, an element or a field, stands across a call, and may be
handed to one, when the call's summary cannot take it out of its container and
cannot take the container out of whatever holds it, followed back through
copies and loads to a parameter or an owned local; a region whose container was
read out of a field writes no field itself. That is Swift's side-effect
analysis. `maybeTypeOfKind(u, kind)` over `typesOf(t)` paid an increment and a
release of every element around its recursive call, and pays neither now;
`borrow_across_calls.ts` holds the calls that pop, splice, overwrite the field
or reach either through a method or a closure to keeping the count.

**A value read out of a slot and consumed where it was read borrows the
container.** `m.get(k) as number` on a `Map<K, any>` loads the cell the table
holds and takes the number out of it; the value is the table's for as long as
nothing touches the table, and a narrowing touches nothing. The seed is a load
through an interior pointer whose `borrows` names the container, and
`rc::mark_slot_borrows` makes the group of locals the value moves into a
borrow of that container under three conditions. Every assignment into the
group is the seed, a move within it or a null. Every read of it keeps nothing,
which is the field reads and questions `borrow_use_is_safe` allows plus the
tag, payload and identity questions a narrowing asks. And no statement the
value is live across calls anything but a lookup or a throwing helper, stores
through a cell or a global, or reassigns the container. Marking the group
`borrows` is what keeps the container alive across every read, as it does for
the slot itself. It is computed over liveness rather than reachability because
the container is usually a module binding reloaded at the top of the loop,
which reachability from the seed would have refused. Counting the value put an
increment, a release and the two tag switches behind them on every lookup of
`benchmarks/core/map_boxed_values.ts`, which was twice bun's time on a table
that never changes.

**A module binding nothing assigns again is stable, and a local read out of it
borrows.** `rc::stable_globals` asks the whole program rather than one body,
because the assignment that would make a binding unstable is usually in another
one. A binding is stable when it has at most one assignment in the program,
that assignment is in a module initialiser, and its block is not on a cycle. An
initialiser is `main`'s body or a worker file's top level, which runs once
before anything else on its thread. The cycle clause is there because `for (…)
g = new T()` is one assignment written and many run. A binding nothing assigns
at all is stable too: it holds null for the whole run. The worker clause
mattered: reading `main` alone meant a global a worker's own file bound was
never stable, and `benchmarks/threads/map.ts` paid a `ts_array_dup` and a
`ts_array_drop` per element of eight million.

**A frozen binding's elements are borrowed for the whole run.**
`rc::frozen_globals` is the same question one level in: the array a stable
binding holds still holds every element it was given, because nothing in the
program stores through an index into it or hands it to a helper that pops,
shifts, splices or truncates. Every local that may name what the binding holds
has to be mentioned in one of the four shapes `confined` allows, in the
*program* and not the body, because `const r = RECTS; r.pop()` mutates it
through a name the binding never had. `rc::apply_frozen_facts` then reads what
the literal that wrote it said: a `len` of it becomes a constant and an element
load out of it is marked `!nonnull` where the element type admits no null.
Neither is about the compare. LLVM will not hoist a load a branch guards, so
`draw.rect(RECTS[i], colour)` four times a turn reloaded the payload pointer
and all four elements every turn, each behind its own bounds check and its own
`a[i]!`; folding both makes the loads unconditional, LICM lifts them out, and
220 million instructions retired become 90 million and 38 ms become 29. Folding
the bounds check alone reaches 170 million and no time at all, the null test
still standing between the second element and the loop header. Getting the
freeze wrong frees a value the array still points at rather than leaking one,
which is what `--rc-check` poisons a block to catch.

**A capture in a parallel body borrows the environment.** `Body::env_borrowed`
is the lowering's promise that nothing the body can reach names the closure, so
the closure holds the environment for the whole call and a value read out of it
needs no reference. Only `lower::parallel` makes that promise, so only its
kernels' callbacks are walked by `rc::mark_env_borrows`. Without it a `parFor`
capturing an array ran `ts_array_dup` on one header from every slice at once,
which is the non-atomic increment the whole design rests on never being shared;
`--tsan` found it.

**A narrowed name is the same object.** Narrowing a sum re-tags the value under
another number, and `rc::mark_retag_borrows` makes the chain of temporaries and
the narrowed name one borrow of the parameter it began at, where the parameter
is never assigned. A chain that did not begin at a re-tag is left to
`mark_borrowed_params`, because a plain copy of a parameter may be a value the
body means to keep.

**An interior pointer keeps its container alive.** Every helper that hands back
a slot to fill (`push`, `Map.get`, `pop`) returns an address inside a counted
object, and the load or store that follows dereferences it. Liveness has to see
that as a read of the container, or the container's release lands between the
two and the store writes into freed memory. `LocalDecl::borrows` records which
local a slot points into, `rc::through_borrows` expands every read of the slot
into a read of its base, and `Builder::slot_temp` in
`crates/tsllvm/src/build/plumb.rs` is the only way to make such a local. An
interior pointer is never moved, because moving it would leave nothing naming
the container.

`boxed` does not mean "a cell". A local marked `boxed` holds a pointer to a
value rather than the value, and that is true both of a captured variable's
cell and of the slot `push` or `Map.get` hands back. The first is an allocation
to release; the second points inside one and releasing it corrupts the heap.
`LocalDecl::cell` is the one that means an allocation, and the place decides
what a store through it counts: `Place::Local(l)` and `Place::Cell(l)` report
the same local, and taking a reference for a captured variable once incremented
the *cell* as though it were the string inside it, landing on the first word of
a value whose count is not there.

## Ownership passing: the pairs that are never written

Perceus's rule, and the reason most counting disappears, is that a read nothing
wants afterwards is the last one, so the value is handed over instead of
shared: the increment the copy would have needed cancels against the release
its death would have emitted, and neither is written. `Operand` has `Copy` and
`Move`, and the builder emits `Copy` almost everywhere; the pass promotes a
copy to a move where it can prove the pair.

A bare `x = y` where `y` is counted, dead afterwards, not an interior pointer,
and stored into something that keeps it (a counted local, a field, an array
element, a global) becomes a move. Anything computed from `y` reads it through
an rvalue that may read it more than once, and one value is one release, so
only the bare copy qualifies. A typed array is excluded on the store side: its
payload is raw bits at every width and holds no reference, so handing a value
over there hands it to nobody.

`pop` and `shift` take the element out of the array instead of reading it:
`RValue::Use(Operand::Move(Place::Cell(slot)))` over the slot the helper hands
back, so the array's lost reference and the caller's new one cancel. Resuming a
coroutine takes a value back out of its frame slot the same way and empties it,
rather than copying it; a loop that parks every turn would otherwise strand the
previous turn's value in the slot it reuses, 128 bytes an iteration without
bound. `tests/leaks/await_in_loop.ts` is that shape, and the number it has to
hold is the same for two thousand turns as for four thousand.

A store hands over the reference it was given. `c[i] = p` retained `p` because
the container was about to hold it, and released it again when `p` died at the
end of the block, which is the same reference going in and coming out.
`rc::mark_store_moves` finds the stores where every later read of `p` in the
block is a field of it landing in something uncounted, nothing between calls,
stores through a place or touches the container, and `p` owns what it hands
over; there the pair is neither written nor paid for. A borrow does not own,
which is why a store of one into a container is refused: with no reference of
its own, `a[i] = a[i]` would leave the slot holding what the old value's
release had freed a moment before. The old occupant is still released after the
store, so `c[i] = p` is safe where `p` is already what `c[i]` holds: the count
is two on the way in, the store leaves the container holding one, and the
release takes the other. `tests/conformance/store_ownership.ts` is one case per
way of breaking it, and the numbers it bought are in
[optimisations.md](optimisations.md).

The distinction that bounds all of this: a runtime helper *borrows* its
arguments, so a move into one leaks. Ownership transfers per position, not per
local, and no argument position of a helper takes ownership today.

One pair is written and then deleted. A constructor inlined into its `new`
takes a reference to `this` for its body and releases it at the end, and the
two sit in one block with nothing between them but the constructor's own field
stores. `rc::cancel_pairs` removes an increment the same block gives back that
way, following the copies and moves the inlined call made of the value. What
may stand between the two is narrow: no call and no other increment or release,
since either could let go of the reference that was keeping the value alive,
and no read of the value but as the base of a field, since anything else could
hand it on. On `dispatch/alloc` that was 15 of the 51 instructions each `new`
cost.

`TSLLVM_RC_STATS=1` prints, per body, the dups and drops emitted and the bodies
devirtualised (`rc <name>: N dup, N drop, N cancelled, N devirtualised`). The
`cancelled` column is `Report::cancelled`, the pairs `cancel_pairs` deleted; a
move and a store hand-over avoid writing a pair at all and are not in it.

## A store releases what the slot held

Rule 2 has two halves, and for a long time only one was implemented: a store
took a reference for what arrived and left what was already there unreleased.
`arr[i] = s` and `obj.f = s` leaked 64 bytes an overwrite, without bound, in
code as ordinary as an assignment inside a loop, and it was the only leak
reachable without a `throw` or an `await`. Releasing the old value needs the
slot's type, and only the layouts know that, so `rc::Slots` carries what every
class field, shape field, environment slot, coroutine frame slot, array element
and module binding holds, and `Slots::overwritten` answers a store with the
type of what it replaces. The pass reads the old value into a borrowed
temporary, lands the store, and releases the temporary after it, so `a[i] =
a[i]` cannot free what it is about to write.

A slot the runtime hands back is left alone, and that is a distinction that had
to be made rather than assumed: `ts_map_insert` releases what it replaces
itself, and `ts_array_push_slot` hands back a slot that was never anything.
`tests/leaks/container_overwrite.ts` measures all four kinds of slot. A body
that owns no counted local can still overwrite one (`n.kids = []` is one
statement with no local of its own), so the pass cannot skip a body on its
locals alone.

Closing this leak is what exposed two older mistakes that had been cancelling
it out, both pinned by `tests/conformance/captured_cells.ts`: returning a
captured variable gave away a reference nobody had given up, because a read
through a cell borrows, so `return` and `throw` take an owned operand now; and
the cell-versus-value confusion above. The cost is real: two million stores of
a counted value into an array went from 5 ms to 10 ms, against 3 ms for bun and
node, and nothing in `benchmarks/run.sh` moved because none of its loops stores
a counted value in the hot path. The store hand-over above is what has been
recovered of that since.

## A sum is a tagged pointer, and both halves of that had a bug

A union whose members are all pointers is one pointer with the tag in its low
three bits, which is why `SumGet` is a mask and `SumRetag` is two masks and a
select. Nothing is boxed, so the sum's release is the payload's, and two
consequences of that were each wrong in a different pass.

**A frame object cannot become a sum's payload.** Passing a class instance
where a union is wanted lowers to `SumNew` over the pointer, and the sum's
release frees what it points at. The escape analysis put the instance in the
frame, having read the callee and found nothing that keeps it, which is true
of the *reference* and says nothing about the tagged copy of it. Releasing the
sum then freed the caller's frame: `--rc-check` answered `dup of an object
with a corrupt kind` and a build without it corrupted the heap quietly.
`mark_frame_locals` now takes to the heap every local that reaches a `SumNew`,
and everything it was copied from, and rewrites `on_stack` in the allocating
rvalue as well as on the local, `emit` reading the rvalue.

**A re-tag stored into a container keeps what it names.** `this.f = v`, where
`v` is one union and the field another, is `SumRetag` straight into a field,
and the result is the same allocation under different numbering. Neither
`retained_locals` nor `stored_operand` knew that: the parameter was borrowed
because nothing appeared to keep it, and the store took no reference, so the
caller's release left the field pointing at freed memory. Both read it now,
and a re-tag into a *local* is still a view, which `mark_sum_borrows` answers.

Both were found by `lib/@tsllvm/canvas/`, whose `fillStyle` is
`string | CanvasGradient | CanvasPattern` and is the first surface in the tree
to store one union into a field of another. `tests/canvas/paint.ts` is the
fixture; neither shape existed in `tests/` before.

## A throw releases what the frames it passes through were holding

Unwinding is table driven, the way clang, gcc, rustc and swiftc do it: `invoke`
and landing pads, `runtime/personality.c`, `_Unwind_RaiseException` and DWARF
call frame information. `setjmp`, the per-`try` `jmp_buf` that leaked two
hundred bytes per iteration of any loop containing one, and the per-task
handler chain are gone. Twenty thousand throws past a frame holding a string
and an array, under `--stats` (`tests/leaks/throw_across_frames.ts`):

```
before   live=3,840,632
after    live=240
```

Only a frame that owns a counted value across a call that can throw gets a pad.
`Builder::unwind_target` records an edge at every such call, `rc.rs` decides
what dies on it, and `rc::finish_unwind_edges` deletes the edges that earned
nothing and folds the block back together, so a function with nothing to lose
emits what it emitted before and keeps `nounwind`. A coroutine's fallback pad
is exempt from the pruning: it is the catch-all that turns anything escaping
the body into a rejected promise, and dropping its edges would let an exception
walk off a stack that does not chain back to the scheduler. Across
`benchmarks/run.sh` the pads cost nothing measurable: interleaved runs of the
two builds have the same minimum on every case, including the two slowest.

Two constraints on the runtime follow. `nounwind` has to be accurate across the
call graph, and the runtime is part of that graph: C has no exceptions, so
clang would mark every function in `runtime/` `nounwind`, under LTO `ts_throw`
inlines into its caller, the caller inherits the claim, and LLVM deletes the
unwind edge of every `invoke` reaching it. The runtime is compiled
`-fexceptions` with `uwtable`, and the emitter computes which bodies can unwind
as a fixed point rather than asserting it. And a helper that calls the
program's own code can throw, and its line in `crates/tsllvm/src/rt/` has to
say so: `ts_array_sort` calls the comparator through `qsort` and was once
marked `nounwind`, so a `try` around a `sort` got no landing pad and the throw
walked out of the process. `tests/conformance/unwinding.ts` pins it. The
personality, the catch pad, and why `__cxa_begin_catch` cannot be held across a
handler body are in [unwinding.md](unwinding.md).

A coroutine frame is counted, because a coroutine owns no stack. An `async`
body is split at each `await` into a state machine, and
`crates/tsllvm/src/coro.rs` computes what is live across each split and gives
it a frame slot. The spill is an ordinary field store the release pass sees as
one, and the frame is an ordinary counted object (`FieldOwner::Frame`) whose
release `ts_spawn` is handed, so a task that ends releases what it was holding.
Awaiting an already-settled promise never parks: it is a load, a branch and a
call. When the frames landed, against the stack-switching coroutines they
replaced (`benchmarks/micro/await.ts` and its neighbours):

```
case        before     now     bun    node
await          140      13      19      34     one million awaits of a resolved promise
spawn           29       3       5      10     start a task, then await it
await --stats   120 MB   240 bytes live at exit
```

Promises are counted, which they had to be once anything freed them: forty
bytes an `await` was all that `benchmarks/micro/await.ts` had left live. A
`throw` carries its value's counting operations with it, so a rejected promise
can hand the same value to every `await` of it and keep one of its own. What
the state machine looks like is in [concurrency.md](concurrency.md).

## The allocator

A pointer bump cannot hand anything back, which is the whole reason nothing was
freed before counting. `runtime/core.c` bumps inside two-megabyte chunks,
aligned to two megabytes so the kernel can back one with a single huge page;
the translation measurement, and why a chunk advises the kernel only where
`transparent_hugepage/enabled` is `madvise`, are in
[optimisations.md](optimisations.md). Over
the chunks it recycles through segregated free lists, one list per size class,
so freeing a value and immediately allocating one the same size hits the same
address. That is what a reuse analysis would need, and it is what keeps
allocation at a load and a store on the hot path. The classes are eight bytes
apart rather than sixteen, up to 1024 bytes (`TS_GRAIN`, `TS_SMALL_MAX`), and
anything larger goes to `malloc` so a large buffer can go back to the OS
instead of pinning a chunk. Eight is the smallest class that can still hold the
list's own next pointer, and it is also the stride that matters. A block is a
payload behind an eight-byte header, so the common object sizes land one word
past a multiple of sixteen, and every one of them used to round up: two numbers
is 24 bytes and reserved 32. A walk over millions of objects is bound by how
many share a cache line.

The chunk and the lists are one `TsArena` per thread, because a worker runs
this program's own compiled code and two threads bumping one pointer is a torn
allocation. What that costs is the addressing mode. Measured on
`benchmarks/micro/await.ts` at twenty million awaits against the same binary
with a file-scope arena, it is 1,543 million cycles against 1,567, which is
1.6% for the pair on 1.2% *fewer* instructions; `perf stat -e cycles` rather
than a stopwatch, because three worktrees shared the machine. That is the price
of there being a second thread at all, and it is charged to every program. A
chunk is never unmapped, so a finished worker's arena goes on a retired list
and becomes the next worker's, and a block allocated on one thread and freed on
another joins the freeing thread's list, which is what a value moved across a
port does.

An array's header comes from the bump chunks and its payload from `malloc`,
which can hand a large one back and whose `realloc` grows a block in place
when the memory after it is free; from the size classes every doubling was a
copy, a quarter of the cycles of a churn of small arrays. A payload is exactly
what the array holds, as `Vec::with_capacity` reserves, and an empty one is
`tsi_no_payload` and asks for nothing; growth doubles from four. A table is the
same idea from Rust's `HashMap::new`: nothing until its first entry, then four
entries and an eight-slot index from the size classes, where a table's few
hundred bytes measured faster than the C library's `realloc`. Eight inline
entries in every table had been most of a compiled checker's 272 MB of tables,
23% of which stayed empty and 39% of which held one entry. The header once measured slower there:
`benchmarks/suite/03_array_write.ts` took 4 ms against 2, with the emitted code
identical either way. That was the chunks' faults stalling on huge-page
compaction, which the chunks no longer ask for under `always`; without it the
benchmark is 107.5 million cycles against 108.4 with the header on `malloc`,
and a churn of 300,000 three-element arrays is 259 million against 384. A
regular expression's match is an array with more behind it, allocated on its
own, and `TS_ARRAY_MATCH` in its header is what sends an array release of one,
held in a union with an ordinary array, to the match's own.

Two conventions bind every helper in `runtime/`, and both have cost a debugging
session. A fold has to release its intermediates: `ts_array_join` built its
result by repeated concatenation and dropped none of the spine, which was 2,912
bytes per twenty-element join, and the default sort comparator built two
strings per comparison and released neither. And a helper that hands back its
argument is handing back a reference: arguments are borrowed and the returned
value is owned, so the no-op path of `replaceAll` with no match, or `padStart`
on a string already long enough, has to take a reference before returning what
it was given. Every early return in a new helper is a place to check, and so is
a scratch buffer it forgot to free.

## The cycle collector

Reference counting frees everything except a cycle, and Perceus is sound in
Koka because Koka's data cannot be cyclic. TypeScript's can: a parent pointer,
a doubly-linked list and an observer registry are all ordinary, and a listener
that captured the object it was registered on is the shape every emitter makes.
The plan at one point was an unannotated cycle as a compile error naming the
field that closes it, which the closed world made possible. What was built
instead is Bacon and Rajan's synchronous cycle collection, in
`runtime/cycle.c`, over a graph `crates/tsllvm/src/cycle.rs` computes while
compiling. The shapes that close a cycle are node's own idioms, and refusing
them would refuse the programs the compatibility contract is for.

The algorithm asks the question counting already almost answers. A release that
reaches zero frees; a release that does not reach zero is the only way a cycle
can become garbage, so those objects go in a buffer. The buffer holds 8,192 and
grows rather than dropping a root, because a program that makes many cycles at
once should collect once rather than many times, and a root dropped for lack of
room is a leak. When it is full, each root is trial-decremented through its
children. An object whose count reaches zero under that is reachable only from
inside the group, and a group where every count reached zero is garbage however
many references its members hold. The white values are gathered rather than
freed as they are found, because two paths into one value is ordinary and the
second would read a colour the first had freed. Then every doomed value
releases what the walk did *not* follow, so the strings a cycle of objects
holds go rather than going with the cycle. The blocks go back in a separate
pass after that, since deciding what an array still holds means asking each
element what it is, and a value freed earlier in the same sweep is exactly one
of the things it would be asking. Whatever is still buffered at exit is
collected by an `atexit` handler registered the first time anything is
buffered, so a program with no cyclic layout has no handler at all. Nothing
observable depends on that pass; it exists for the leak checker, which cannot
tell a cycle the collector would have taken from one it never could.

Three things make it cheap, and all three come from the compiler knowing the
whole program.

**Nearly nothing is a candidate.** `cycle.rs` builds a graph over layouts,
where an edge is "a counted field of this layout may hold one of that layout".
A field of a class type reaches every subclass of it, an array reaches its
elements, and a tuple and a union reach their members. There is one node for
every closure, whose edges are every captured environment there is, because a
slot of function type says nothing about which lambda is in it. A layout that
belongs to a strongly connected component with several nodes, or has a
self-edge, is a **candidate**: its release offers it to the buffer. Iterative
Kosaraju traversal computes these components in linear time and storage in the
nodes and edges. It replaces the quadratic-storage transitive closure, and
explicit traversal stacks handle long chains without compiler stack recursion.
The graph tests compare every four-node directed graph against independent
reachability checks and exercise a 100,000-node chain and cycle.

A layout merely reachable from a candidate is
**traced** but never buffered: the walk passes through it, and it can never be
the root of anything. Everything else is untouched, which is nearly every
layout in nearly every program. A `Particle { x: number; y: number }` can never
be part of a cycle whatever the program does with it, so its release is exactly
what it was. Of the two hundred and twenty-one programs in `examples/` and
`benchmarks/` when the collector landed, four had a layout that can
(`runtime/cycle.c`).

A release-build probe with 6,000 classes in a ring (`C0.next: C1 | null`,
and so on back to `C0`) reduced LLVM emission from a median 3.46 seconds to
1.13 seconds across three alternating before/after runs on this machine.
All six outputs were byte-identical. This measures that synthetic compiler
workload, not Effect's end-to-end compile time.

**The traversal is emitted, not discovered.** Each traced layout carries a
number in its `kind` word, and the emitter writes a `ts.trace.*` beside the
`ts.drop.*` it already writes, plus a cyclic release that lets go of the
children the trace did not hand over. The three go in `@tsi_trace_table`, which
the runtime declares weak: a program with no cyclic layout links without it and
every function in `cycle.c` folds away to nothing. There is no header to grow,
the number going in bits the word already had spare. A shape keeps the number a
discriminated union already writes into `kind`, so the tag and the trace table
read the same field, and the rest are numbered in a sorted order so `just
reproducible` keeps holding.

A trace adds each child to a work list, `TsTrace`, and each of the four passes
takes values off it in a loop; nothing in the walk recurses. That is how Nim's
ORC and PHP's collector run Bacon and Rajan's passes, and the recursive form
it replaced cost twice. A ring of 800,000 objects ran the main thread off the
end of its stack (`tests/conformance/long_cycle.ts`, which node runs). And
every edge was a call through the visitor, a stack frame and, on Darwin, a
`_tlv_get_addr` call for the collector's thread state; the passes now take
that state once, as an argument. On tsc-ts checking itself, about three
million edges a run, that is 50 to 100 million fewer instructions out of 12.1
billion, and cycles do not move: the walk waits on memory, not on
instructions. With the walk measured phase by phase, collection is 30 to 37 ms
of the run's second of CPU across its threads: 11 to 13 ms reading the root
buffer, 8 to 16 in the trial decrement and about 7 in the scan.

**What cannot be walked is not walked through.** Only what the collector can
walk is in the graph. A field of a type the traversal cannot follow is not an
edge, so a cycle running through a promise is not
collected, and leaving it out of the graph is what stops the objects on either
side of it being buffered for a collection that could never free them. Nothing
is unsafe about the omission: the reference the untraceable value holds is
never trial-decremented, so everything behind it looks externally referenced
and survives, which is the direction a conservative collector has to err in. A
closure *is* walked through, and it is the one value whose traversal the
compiler does not write, its five words being the runtime's layout. A closure
the runtime built rather than the compiler carries no layout number and is not
followed. That is why the release of a doomed object over a slot of function
type asks `tsi_traceable` at run time rather than assuming either answer. What
is still out of reach through a closure is a captured variable something
*assigns* to: that is a heap cell, an allocation of its own with no layout
number, so its slot is not an edge either. An `EventTarget` is the second
runtime layout the walk goes through, because its registrations hold closures
and the standard gives it no closing moment the way a socket has.

The invariant the whole file rests on is that a traceable value is never
persistent. It cannot be tested for, because the trial decrement takes a
garbage object's count to zero and zero is what persistent means, so it is
arranged instead. A compiler-laid-out value carries `TS_TRACED` only when
`ts_alloc` made it. An array is walkable only when its elements are traced and
it owns its payload, which the persistent arrays the runtime keeps do not.
`--rc-check` asserts it. Bacon and Rajan's other rule is the one `--rc-check`
found missing: a value waiting in the buffer is not freed by its own release,
because the buffer still names it and the next pass would read a block that had
gone back to the allocator and been handed out again. Its children are released
either way; only the block waits.

**Functions declared in one body are a family, and a family is not a
cycle.** A declaration is hoisted, so `grow` may call a `start` written below
it, two may call each other, and one may call itself. Each of those used to be
a closure capturing the other's binding, which for a name not yet bound is a
cell: closure, cell, closure, a cycle through the one thing the walk cannot
follow, and 184 bytes a turn for a recursive helper that escaped. Now the
functions of a body that name one another share one environment, and a name
read inside a member is that environment under the other's code rather than a
capture (`Analysis::family_refs`). The environment holds what they captured
and, ahead of it, one slot a member naming the closure that member is while
one exists. The slot is not a reference: `ts_closure_drop` takes a member out
of its slot before it goes, as does the collector's release of one, and a
read that finds the slot empty makes the closure again. So one function is one
object with one identity however it is reached, which is what lets one member
register a listener another removes, and nothing in the family holds anything
that holds it.

A family is made after the last `const` of its list that a member captured,
and no later than the first statement that names a member from outside it,
since a declaration's name is good from the top of the list. Where the second
comes first, what a member captured that is declared from that statement on
has no value yet and is held by a cell the declaration fills
(`Analysis::late_bound`), which is also how any closure holds a binding
declared below it: `const ask = () => clearTimeout(hedge)` above
`const hedge = ...`. A read of such a cell while it is empty is the temporal
dead zone, and throws its `ReferenceError` where the value is a pointer; a
number in that state reads as zero. A generic function declared in a body,
one a program assigns to and one it gave properties are not members and are
bound where they are written. `tests/conformance/function_families.ts` and
`closure_above_declaration.ts` hold the orders and the identity to node and
`tests/leaks/function_families.ts` the count.

`tests/leaks/closure_cycles.ts` is the shape that motivated the closure node:
an array holds the closure, the closure holds the environment it captured, and
the environment holds the object the array belongs to, and it was 192 bytes a
turn before the traversal went through a closure.
`tests/leaks/self_reference.ts` is the emitter shape and
`tests/leaks/event_target.ts` the `EventTarget` one. A two-class probe built
`--stats`, where each turn makes two objects holding each other, was measured
on this machine. Live at exit is 344 bytes at 500 turns and at 1,000, against
328 for a program that prints one line. Peak live is 917,912 bytes at 20,000,
40,000 and 80,000 turns, which is the buffer filling and a collection running.
Maps, sets and dictionary records traverse both owned keys and values using
their element operations. Maps with no traceable children keep ordinary
reference counting. The collector separates child release from block freeing,
including a buffered map whose reference count reaches zero before collection.
`tests/leaks/map_cycles.ts` exercises key and value cycles, captured callbacks,
ordinary string payloads, cleared containers and a surviving external root.
Described boxes are distinct collector nodes. Their descriptor indexes the
same element-operation table used by containers, so traversal and release do
not need a second type registry. Tagged `unknown` and sum values carry child
metadata with two bits per tag; emitted field traversal and runtime container
traversal decode the same representation. Arrays also offer candidate roots,
including cycles containing no compiler-owned layout.

**How often it runs.** A root's trial decrement reaches everything behind it,
and behind one node of a syntax tree with parent links is the whole tree, so a
fixed 8,192 roots walked a two-million-node tree once per 8,192 releases. The
next collection now waits for as many roots as the last one visited, never
fewer than 8,192, which keeps the walking linear in the releases that paid for
it, the way a tracing collector grows its heap by a factor. The collection at
exit runs only where something counts what it frees: `--stats`, `--rc-check`
and the leak sanitiser; otherwise it walked the whole live heap on the way
out.

**Generations.** Waiting longer still walked the long-lived graph each time:
a checker's types, symbols and links survived every collection and were
trial-decremented by every one. A value a full collection finds alive is
marked `TS_OLD`, bit 27 of its kind word, and a young collection treats an old
value the way it treats an untraceable one: referenced from outside, neither
walked into nor decremented, which can only keep a dead cycle longer and never
frees a live one. Only a full collection promotes, because its walk does not
ask the bit; promoting during a young walk left a value's count decremented by
the step that came back to restore it, and freed it while it was held. An old
root stays buffered for the next full collection, which runs when what the
young collections walked again reaches a quarter of what the last full one
found alive, the shape of CPython's rule for its oldest generation, or when
old roots would fill the buffer. What a doomed value still holds is released by
`tsi_doomed`, whether this collection doomed it too, rather than by
`tsi_traceable`, since an old child of a young dead value kept its count; and
the doomed values' releases may buffer again, an old value whose count fell
being exactly what may have become a dead cycle.

A live child of a doomed value gets back the count the trial decrement took
for that edge before anything is released, and the doomed value's release lets
go of it like any other reference. Bacon and Rajan leave that count taken, and
here that freed a live child through some other doomed value's release while a
third still held it and had yet to read its header: an `Error` captured in a
cell of `pipeline`'s and also held by a closure's environment, under
`--rc-check`. Doomed is gray, a colour nothing keeps once the scan is over.

A root that was published or shared after it was buffered is left without a
write to its header: other threads read that header from then on.

A candidate class makes its whole family candidates, the root of its
hierarchy and everything under it. An object is buffered by whichever release
saw a count that did not reach zero, through that site's static type, and
freed by whichever saw the last, through another; a release that is not a
candidate's frees the block outright, and the collector read it at exit.
`tests/conformance/cyclic_family_release.ts`.

A class the collector watches is released through its own function whatever
its static type, and with more than three subclasses that function reaches the
derived release through slot zero of the vtable rather than by comparing the
vtable with each subclass's in turn. A syntax tree's base class has hundreds,
and the comparisons were a fifth of a compiled checker's time.

Collector buffers are thread-local. Workers finish collection before posting
exit and retiring their allocation arenas; parallel threads collect before
sleeping. The process exit hook is registered once. Function-property cleanup
collects references released by persistent function roots.

`tests/leaks/function_property_cycles.ts`, `unknown_cycles.ts` and
`unknown_container_cycles.ts` cover callback boxes, externally shared boxes,
container-only cycles and cleared buffered containers. The concurrent worker
fixture is `tests/modules/worker_box_cycles/main.ts`.
Captured mutable cells and promises still need tracing; cycles through those
allocations remain leaks.

## Checking it

`--rc-check` is what every counting change is built against, and it found four
of the five bugs in the round that closed the leaks, at the point of the
mistake rather than as a plausible wrong answer several seconds later. It
compiles the runtime with `TS_RC_CHECK`, which does four things. A freed block
is filled with `0xDD` before it goes back on the free list, so a read through a
stale pointer cannot be mistaken for a live value. Every `dup` and `drop`
checks the block's `kind` against what its type allows, so a count on a freed
block traps with `tsllvm: reference counting bug: ...`. Every block carries the
size it was asked for, the kind that asked and the allocation site in four
words in front of the payload, so a free by a different measure than the
allocation prints both and a backtrace and aborts. Two of those reached the
tree: a tuple whose layout gained a word its release did not know about, and a
decoder that allocated a worst case and freed by what it used. Both were
invisible while the size classes were coarse enough to round the two together.
And the collector asserts that only a traceable value is ever buffered. What
`--rc-check` cannot see is a counted value reaching two threads with a
thread-local count; `--tsan` is what holds that claim, and `--sanitize` is the
address and undefined behaviour sanitisers for everything else.

`--stats` compiles the runtime with `TS_STATS` and prints at exit `tsllvm-stats
allocs= bytes= reserved= peak= live=` and a line per allocation kind. `bytes`
is what the program asked for, `reserved` is what was taken from the OS, which
bump chunks make much larger for small objects and which is the number a
peak-RSS comparison reflects, and `live` is the one this project is trying to
move. The counters are atomic, because a worker allocates on its own thread
through the same accounting and a plain increment read 408 at five hundred
turns and 344 at a thousand, a leak running backwards. An ordinary build
compiles all of it to nothing. `--stats` lies unless every free path accounts
for itself: `map_reindex` once freed the old index table without recording the
release, which read as a 64 KB leak that was not there, so a number that
surprises is worth checking against the allocator before it is worth debugging
as a leak.

Where `--stats` counts a leak, `--rc-check` can name it. Every block already
carries its allocation site there, so the allocator also keeps a count of live
blocks per site, kind and size, and `TSLLVM_LIVE_SITES=1` prints the sites
still holding any at exit, most bytes first. A block the compiler laid out
names `ts_alloc`, so its size is what says which layout it is. Diffing that
list between a run that leaked and one that did not is what found the pooled
connection behind `tests/leaks/sse.ts` reading two different numbers.

The gates are groups in `crates/gate/`, run by `just check` at `-O1` and by
`just ready` with every program built `--release`, which is what ships and
where the dups and drops LTO inlines are exactly the code under test. `just rc`
compiles every program twice, once with `--rc-check`, and the two have to agree
on output and exit status and neither may trap: every example, every
conformance, timing, divergent, extension, module and wasm fixture, the leak
fixtures at 200 turns, and the vendored suite. Two thirds of a `just ready`
after a compiler change is this group's 760 LTO links. `just leaks` builds each
of the 65 programs under `tests/leaks/` with `--stats`, runs it at 500 turns
and at 1,000, and the `live=` has to be the same at both; every file there was
written after a leak it now pins. `just runtime` runs the C tests,
`runtime/tests/rc_test.c` among them, which allocate, release and assert the
live count came back to where it started, because the compiler cannot emit dup
and drop correctly if the operations themselves are wrong. `just memory` is
`benchmarks/memory.sh`, peak RSS and bytes live against bun and node. `just
values` holds that value-style code allocates nothing at `--release`, which is
the escape analysis and the frame rule above.

There is no second lowering to compare against any more. `mir-test.sh` compared
the direct AST-to-LLVM walk against the MIR path, and when the direct walk was
deleted the comparison went with it; `just rc` is the weaker axis that replaced
it. That was a real loss of coverage, and the miscompiles found in the last
round with the comparison still there show what it never caught, each a
construct no example happened to use:

```ts
isNaN(Number("zz"))                   // false: the NaN was held as an integer
(a, b) => a.localeCompare(b)          // an i32 stored into a double slot
function f([a, b]: [number, string])  // a double loaded as a pointer
acc += f()                            // read the target after evaluating f
const f = (s: string) => pfx + s      // a pointer stored into a double slot
```

All five were found by writing a program rather than by a suite, and every
construct the builder handles needs a fixture that exercises it.

## What is left

Reuse, the third of Perceus's transformations and the single largest win in the
paper, is not built. A value whose count reaches one at the point it is
consumed can be updated in place instead of freed and reallocated, which is
what makes functional-style array and object updates fast. It needs the release
specialised at the site so that a `drop` which can see the value is unique
becomes a reuse token, and the array header measurement above says the
allocator has to be measured as a whole when it lands.

Borrowed parameters stop at a copy. A parameter copied into a local is retained
by that copy; the effects summaries above are the interprocedural fixed point
this needs, and they are so far asked only about slot borrows. Ownership transfer into a
runtime helper's argument position does not exist either: every helper borrows,
so a last read passed to one still pays its pair.

A cycle through a promise or a captured variable something
assigns to is not collected and leaks. These are remaining implementation gaps:
the collector needs a traversal for each owned allocation before it can
trial-decrement the references held inside it.

A generator that walks the grammar and differentially tests against node would
be worth more than any individual fix, and does not exist.
