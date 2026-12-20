# Memory: ownership and storage decided while compiling

This is the plan for replacing the compiler's memory management, written
before the replacement is built. It says what decides where a value lives,
who lets go of it and when, what the runtime is reduced to, which part of the
old system each piece replaces, and in what order the pieces land.

The goal, as the maintainer set it: reference counting powered by the
compiler, with zero or near-zero cost at run time, correct for all generic and
complex code, so that adding a builtin type, a runtime helper or a surface
never means revisiting memory management again. It is a rewrite. The counting
pass, the frame planner, the AST escape analysis and the trial-deletion
collector are replaced and deleted, not tuned.

## What is being replaced, and why

The old system is four mechanisms that grew one shape at a time.

- `crates/ferrits/src/rc.rs` and `rc/` (6,900 lines): Perceus-style liveness
  placement of `Dup` and `Drop`, plus seventeen separate proofs that a local
  needs no count of its own (`mark_borrowed_params`, `mark_element_borrows`,
  `mark_slot_borrows`, `mark_frozen_field_borrows`, `mark_held_field_borrows`,
  `mark_chain_borrows`, `mark_field_region_borrows`, `mark_global_borrows`,
  `mark_frozen_element_borrows`, `mark_env_borrows`, `mark_sum_borrows`,
  `mark_copy_borrows`, `mark_persistent_locals`, `mark_store_moves`,
  `returns::mark_answers`, `cancel_pairs`, `sink_dups`). Each is one shape
  whose soundness is one sentence, and each was added after a benchmark or a
  leak. They are the same question asked seventeen ways: is the thing this
  local was read out of kept alive, and left unchanged, for as long as the
  local is read?
- `crates/ferrits/src/plan.rs`: whole-program points-to over the MIR placing a
  `new` or an object literal in its frame. It covers only objects that live in
  one call frame and have one source.
- `crates/ferrits/src/infer/escape.rs` and the builder's `.out` bodies: an
  AST-level escape analysis for frame objects, result slots and rest arrays,
  a second implementation of what `plan.rs` asks over the MIR.
- `crates/ferrits/src/cycle.rs` with `runtime/cycle.c`: Bacon and Rajan's trial
  deletion over every layout in a cycle of the layout graph, with one graph
  node for every closure in the program.

Runtime helper ownership is hard-coded by name in three places
(`plan.rs::helper`, the helper lists in `effects.rs`, `returns.rs`), and
`READONLY` in the runtime table is the only declared fact about one.

### Measurements at `work/memory` 87cab566

Instructions, ferrits / scriptc / bun `--aot`, from
`benchmarks/heap/instructions.sh` and `benchmarks/server/instructions.sh`:

- trees: 274.5M / 246M / 216M. Callgrind: 47% is `ts.drop.C.Node` freeing
  node by node, recursively; 37% `ts.make`.
- parents: 575M / 524M / 88M. About 70% is the collector
  (`tsi_cycle_candidate` 284M, `ts.trace.C.El` 30M) finding a graph that is
  garbage by construction.
- emitter: 2,879M / 6,367M / 1,184M. Collector about 22%, `Emitter.on` 494M,
  maps and arrays freed one by one.
- passing: 90M / 30M / 38M. `s = add(s, scale(p, 0.5))` allocates a heap
  `Point` per turn because the planner refuses a local with two sources.
- strings: 721M / 742M / 862M.
- server: 54.0k / 11.5k / 18.2k per request. Strings about 10.9k (owned by
  `work/net-perf`), collector about 7.8k, allocation and maps about 4k.

Binary size and peak memory are already better than bun's (trees: 38K and
12.1 MB against 66.6 MB and 33.4 MB), and the rewrite keeps that.

Each of the three rows the old system loses has the same cause: it decides per
object at run time what the program decided once. A tree built by `make` and
dropped after `check` is one graph with one lifetime, and is freed node by
node. Every node of a `parents` tree dies at the same instant, and the
collector walks each one three times to find that out. Two points summed in a
loop are two numbers, and are a heap object each turn.

## The literature, read from source

Clones under `~/Workspace/vendor/memory-research/`, pulled 2026-10-31: koka at
`d23ee7c`, lean4 at `842c518`, lobster at `6c1389c`, swift at `deddffe`, rust
at `92b5b8c`, Nim at `9f4d568`, mlkit at `6adaef9`, verona-rt at `5cb8e8c`,
Vale at `3e985c6`, and the papers in `papers/` beside them.

- **Perceus** (Reinking, Xie, de Moura, Leijen, PLDI 2021;
  `koka/src/Backend/C/Parc.hs`). Precise counting from liveness: owned
  values, a `dup` where a value is used and still live, a `drop` where it
  dies, garbage free for acyclic data. Drop specialisation inlines the
  release of a known constructor; reuse (`ParcReuse.hs`) turns a drop
  followed by an allocation of the same size into a reuse token, which is
  in-place update when the count was one. Frame-limited reuse (Lorenzen and
  Leijen, ICFP 2022) keeps tokens inside one frame so reuse never retains
  memory across a call.
- **Counting Immutable Beans** (Ullrich, de Moura, IFL 2019) and Lean 4's
  current passes (`lean4/src/Lean/Compiler/LCNF/InferBorrow.lean`,
  `ExplicitRC.lean`, `CoalesceRC.lean`, `ResetReuse.lean`). Parameters start
  borrowed and are made owned by a fixed point over the call graph, each for
  a named reason: stored in a constructor, returned, passed to an owned
  parameter, a reset target, a self tail call that an owned argument would
  otherwise break. A value projected out of a borrowed one is a "derived
  borrow" and is not counted. Increments and decrements of one variable in a
  basic block coalesce.
- **Lobster** (`lobster/docs/memory_management.html`, `dev/src/lobster/`).
  Every value has an ownership kind it gives and every consumer one it wants;
  where they disagree an increment or a temporary owner is inserted. A
  variable initialised from a variable, a field or an element borrows that
  location for its scope, and if the location is written while the borrow is
  live, the variable retroactively owns instead: the program means the same
  and only the cost changes. Function specialisation by ownership. About 95% of
  counting removed at compile time.
- **Swift OSSA** (`swift/docs/SIL/Ownership.md`, `CopyPropagation.cpp`,
  `SwiftCompilerSources/.../StackPromotion.swift`). Every operand edge carries
  an ownership constraint: lifetime-ending (consuming) or not. Values are
  `owned`, `guaranteed` (a borrow scoped inside an enclosing owned value), or
  `none`. An interior pointer requires a guaranteed base, and every transitive
  use of the pointer is a liveness use of the base. Copy propagation shrinks
  each owned lifetime to its last use. A non-escaping object is promoted to
  the stack with an immortal count, its release left in place as a no-op.
- **Rust** (`rustc_mir_transform/src/elaborate_drops.rs`,
  `rustc_mir_dataflow/src/move_paths/`, `rustc_borrowck/src/places_conflict.rs`,
  `rustc_mir_transform/src/sroa.rs`). Drop elaboration over move paths: a drop
  of a place that is maybe-initialised gets a flag, a partially moved one is
  dropped field by field. NLL: a borrow is live at the points its reference
  may be used, and an access to an overlapping place inside that set is a
  conflict. SROA replaces an aggregate used only through its fields by its
  fields.
- **Nim ARC/ORC** (`compiler/injectdestructors.nim`, `varpartitions.nim`,
  `types.nim::canFormAcycle`, `lib/system/orc.nim`). Move analysis with
  `=sink`/`=destroy` hooks per type. Cursor inference partitions locals into
  graphs by union-find (Steensgaard) and makes a local a cursor, uncounted,
  when it owns nothing, is not conditionally reassigned, and its graph is not
  mutated while it is alive. `canFormAcycle` decides from the type alone
  whether a value can be on a cycle, and ORC only ever buffers those.
- **Regions.** Tofte and Talpin's region inference in MLKit
  (`mlkit/src/Compiler/Regions/`): region-polymorphic functions take the
  regions they allocate into, `letregion` frees a region whole, and storage
  mode analysis resets a region a loop reuses. Its known failure is a region
  inferred too far out, which holds garbage until the scope ends. Verona
  (`verona-rt/src/rt/region/`, and Arvidsson et al., "Reference Capabilities
  for Flexible Memory Management", OOPSLA 2023): a region is an isolated
  object graph entered through one `iso` object, internal references are not
  counted, and the region is freed whole by an arena, a trace or counting
  chosen per region. Vale (`vale/docs/`): a region frozen for the length of a
  call needs no checks for references into it.
- **ASAP** (Proust, Cambridge UCAM-CL-TR-908): heap liveness over access
  paths ("zones") and a sharing analysis decide at compile time which blocks
  become unreachable at each program point; where the analysis is exact the
  free is emitted directly, and where it is not a scan of the described paths
  runs first.
- **Runtime counting.** Deferred counting (Deutsch and Bobrow, 1976) and
  coalescing (Levanoni and Petrank, OOPSLA 2001) leave stack references
  uncounted and log heap writes; RC Immix (Shahriyar, Blackburn, McKinley,
  OOPSLA 2013) and LXR (Zhao, Blackburn, McKinley, PLDI 2022) bump allocate
  into lines, treat young objects as implicitly dead until they survive, and
  back counting with a trace for cycles. All of these need stack maps and a
  barrier on every pointer store, which this compiler does not emit, and
  their per-object savings are what static liveness and regions give here
  without either. Biased counting (Choi, Shull, Torrellas, PACT 2018) is
  what the existing sign encoding already gives for free: sharing is explicit
  here, so the owner test is the sign test the count already pays.
- **Type-directed cycle avoidance.** Bacon and Rajan mark statically acyclic
  classes green and never buffer them; Nim's `canFormAcycle` is the same over
  types with inheritance taken as possibly cyclic. A closed world can do
  better than both: the edges of the layout graph come from where values
  actually flow, not from what a field's declared type admits.

bun and scriptc stay measuring sticks only, as `docs/development.md` says.

## The design

### One table says what every operation does with what it is handed

Ownership is a property of an operand position, as in Swift's OSSA: an
operation either consumes the reference it is handed, borrows it for an
instant, or borrows it for as long as its result is used. A result is fresh
(owned, count one), derived from one of the operands (borrowed from it, kept
alive by it), persistent, or not a reference. Every pass that reasons about
ownership reads these conventions from one place, `own::table`, and no pass
names a helper.

**MIR operations** have fixed conventions, written once:

- Allocation (`New`, `Array`, `Object`, `Tuple`, a closure and its
  environment items, `NewCell`, `Box`, `IfaceNew`, `ViewOf`): items consumed,
  result fresh.
- `Load` and `Use(Copy)` of a field, an element, a cell or a global: base
  borrowed for the result's life, result derived from the base.
- `SumGet`, `SumRetag`, a `SumNew` over a pointer slot, `IfaceIdentity`,
  `Unbox`, `ToBits`: a view of the operand, the same allocation under another
  type, derived.
- `FromBits`: fresh, because a promise and a generator hand the reader a
  reference of its own.
- A store into a field, an element, a cell or a global consumes the value and
  releases what the slot held.
- `Return`, `Throw` and `Yield` consume.
- A call to a program body uses the conventions inferred for that body
  (below); a call through a closure, a vtable or a witness uses the entry
  convention, which is borrowed arguments and a fresh result.

**Runtime helpers** carry an `Own` row beside their signature in `rt/`:

- which arguments the helper consumes (takes over the caller's reference),
  and which it keeps beyond the call by taking a reference of its own;
- which argument kept values are stored into;
- what the result is: fresh, argument *i* itself, a slot inside argument *i*
  (an interior pointer), an element read out of argument *i*, or nothing;
- which arguments it may take elements or fields out of, and whether it runs
  program code.

The default for a helper with no row is the conservative one the runtime's
convention already states: every argument borrowed, every pointer argument
possibly kept, every container argument possibly changed, a fresh result.
`READONLY` becomes the row that says none of those. `just abi` holds the
rows to the signatures. `plan.rs::helper`, the helper lists in `effects.rs`
and `returns::answers_borrowed` are the three name lists this replaces.

**Types** declare once, in their `ty::BUILTINS` row or the layout tables, how
a value is counted (the `dup`/`drop` pair, as now) and what it can hold
references to, which is what the cycle graph and the release of a region
member read. `mir::rc_managed`, `rc::runtime_counts` and
`rc::counting_ops` become one function over that row.

### The pipeline

```
build_all, devirt, generators, forward
own::points, own::storage      decide storage per allocation site, per call scope
inline
fold, integer, fold
own::scalar                     replace records used only through their fields
coro::split
own::effects                    what each body may write, program-wide
own::borrow                     parameter and result conventions, fixed point
per body: facts, own::count, own::unwind, verify
coro::guard
```

Storage is decided before inlining, with a call as the scope a frame object
or a region lives for. Inlining then carries each scope's end into the caller
as an explicit statement at the end of the inlined copy, which is where a call
made in a loop ends each turn. The old planner ran before inlining for the
same reason, and its groups lived to the body's exit through reads appended
before each `Return`, which `fold` had to be taught not to delete. Here the
scope's end is a `Drop` of the frame object or the region handle, which
`fold` already leaves alone.

Counting runs last, over the graph that is emitted, after the coroutine split
has made every value live across an `await` a frame field. `mir_text` and
`build_via_mir` in `driver.rs` run this one sequence from one function, so
the two cannot drift.

### Points-to, summarised per body

`own::points` is `plan.rs`'s walk widened to every allocation the MIR makes:
abstract objects are allocation sites, a body's parameters and their insides,
and `Out` for anything reachable from a module binding, another thread, a
foreign function or a helper that keeps what it is handed. Each body is
summarised relative to its parameters: which arguments outlive the call, which
holds which, which the answer may be, whether the answer is fresh and what it
holds. Summaries are solved optimistically to a fixed point over the call
graph, so an escape three calls deep arrives. A call through a function value
reads the join of every body that can be behind it, which the closed world
enumerates (`Effects::universe`, by arity and type); a call through a vtable
reads the join of the overrides.

What is new against `plan.rs`: closures and environments are sites, so a
closure whose every use is a call is placed like any object; a local may have
any number of sources; rest arrays and tuples are sites, which retires
`escape.rs`'s rest rules; and helper rows say what a helper keeps instead of
a name list.

### Storage classes

Each allocation site gets one class, the cheapest whose condition holds.

1. **Scalar.** The object never exists. Every use of every local that can
   name it is a field read or write at a known index, nothing compares it by
   identity, and no call is handed it after inlining. The fields become
   locals, and a record carried around a loop becomes its fields carried
   around the loop, which is Rust's SROA extended over the CFG: a local whose
   every definition is a literal of one layout, or a copy of such a local, is
   replaced as a whole. That is `passing`: once `add` and `scale` are inlined,
   `s` is two doubles.
2. **Frame.** The object does not outlive the call and is made a bounded
   number of times per call: an `alloca` whose count is zero, which every
   counting operation already reads as persistent, the way Swift's stack
   promotion leaves an immortal count. Its fields are released where the scope
   ends. Closures and their environments qualify like any object, which is
   Swift's promotion of non-escaping closure contexts.
3. **Slot.** The body answers a fresh object and the caller's own placement
   puts the result in its frame or region: destination-passing style. The
   body gets a variant, cloned in the MIR, that takes the destination as its
   first parameter and builds into it. Every answering site writes into the
   destination, so a branch, a hand-off to another slot body and an
   accumulator all qualify. The one hazard is `s = add(s, t)` writing the
   slot before reading its inputs. Dataflow over the variant answers it:
   every read of a parameter-derived place precedes the first store into the
   destination, or the call goes through a temporary. This replaces the
   builder's `.out` bodies and `Analysis::stack_call`.
4. **Region.** A graph built together and dropped together. The scope is a
   call (the callee's fresh answer and everything it allocates that the
   answer can reach) or a body (everything it allocates that does not outlive
   it, loops and growing containers included). Members are bump allocated in
   the region with a count of zero, so every count operation on them is
   already the persistent no-op and the collector never sees one; references
   between members are therefore free, cycles included. The region is freed
   whole where the last local that can name a member dies. Section "Regions"
   has the conditions.
5. **Shared.** Allocated by the size-class allocator and counted. Only a
   shared value of a layout that can be on a cycle is ever offered to the
   collector.

### Ownership across calls

`own::borrow` is Lean's inference over the MIR. Every reference parameter
starts borrowed; it becomes owned for a named reason, recorded so the reason
can be printed: the body stores it, returns it, throws it, captures it,
passes it to an owned parameter or a consuming helper argument, or passes it
in a self tail call where the argument is owned. An owned parameter is
consumed by the callee, so a caller's last use moves into the call and
neither side counts it.

The convention belongs to the body under its own name. A body reached
through a function value, a vtable slot or a witness keeps the uniform entry
convention (borrowed arguments); where its inferred convention differs, the
entry is a thunk that takes the references the body expects, the way a
closure thunk already adapts a named function's numbers. That is where
`wip/owned-params` collided: its `.own` suffix met an existing name
mechanism and broke 379 checks, and here no second body under a new name
exists for direct calls at all.

A result is fresh unless every `return` of the body answers a value derived
from one borrowed parameter, in which case the convention says so and the
caller holds the result as a borrow of that argument, under the same rule
any borrow is held under below. That replaces `returns.rs`'s twin bodies.

### Counting

`own::count` gives every counted local one of two kinds, and then places
operations Perceus' way.

**Owned** locals hold a reference of their own. A consuming use while the
local is still live afterwards takes a `Dup` first; the last use moves. Where
it dies (a block's live-out lacks it, or an edge leads where it is not live)
it gets a `Drop`, on that edge alone where only one successor drops it. A
store releases what the slot held, read into a borrowed temporary before the
store and released after it, so `a[i] = a[i]` holds. A local moved out on one
path and not another gets a drop flag, which is Rust's drop elaboration and
what `LocalDecl::drop_flag` already emits.

**Borrowed** locals hold no reference. One rule decides them, replacing the
seventeen proofs above. It is Lean's derived borrow, Nim's cursor and
Lobster's L-value borrow, with Rust's notion of a conflict. A local is
borrowed when all three hold:

- every definition of the local gives a borrowed value (a load out of a
  field, an element, a slot or a binding, a view, a borrowed parameter, a
  borrowed result, a copy of another borrowed local) or a persistent one;
- each such value has a **source**: the base local it was read from and the
  abstract location it was read out of (a binding by name, a field by layout
  root and index, an array's elements by element type, a cell, a map's
  values by type, or the parameter itself);
- at no point where the local is live is there a **conflict** with its
  source: the base redefined, moved out or released; a store that may
  overwrite the location; a call or a suspension whose effects may write or
  remove the location (`own::effects`); a helper whose row says it may take
  elements out of the base.

The base is kept alive across every point the borrow is read, which is
Swift's interior-pointer rule and what `LocalDecl::borrows` and
`through_borrows` already do for a slot a helper hands back. A borrowed local
that is consumed (returned, stored, captured) takes a `Dup` at that use and
stays borrowed everywhere else. A local the rule refuses becomes owned with a
`Dup` at each borrowed definition, which is Lobster's retroactive owner: the
program means the same either way and only the cost moves.

Every shape the seventeen proofs covered is an instance of it:

- an element read in a straight run with no call (`mark_element_borrows`)
  has no conflict in its range;
- a module binding nothing writes after the initialiser (`stable_globals`,
  `frozen_globals`) has no writer at all;
- a field written only by a constructor (`mutable_fields`) has no writer
  outside one;
- an element borrowed across a call whose summary removes nothing of that
  type (`effects.rs`) has no conflicting call;
- a re-tag (`mark_sum_borrows`) is a view;
- a parameter the body only reads (`mark_borrowed_params`) is a borrowed
  parameter;
- a parallel kernel's capture (`mark_env_borrows`) is a load from an
  environment the lowering promises nothing writes.

Conflicts are computed per block first, as the set of locations each block
may write. A borrow's check is then a lookup per block it is live through,
and a statement walk only in the blocks where it starts or ends. That keeps
the pass linear in practice, which matters: on upm the old `rc` and verify
took 414 seconds before it was fixed one shape at a time.

The rest is structural, and any Perceus pass over this MIR needs it, so it
moves from `rc.rs` into `own/unwind.rs` unchanged in behaviour. Liveness is
measured before anything is rewritten. Releases a call earns are placed on
its return and unwind edges, edge releases before those. An unwind edge that
earned nothing is deleted and its block folded back, so a body with nothing
to lose keeps `nounwind`. A coroutine's catch-all pad is exempt.

### Regions

The runtime piece: a region is a list of aligned blocks with a descriptor at
the start of the first, so any member finds its region by masking its own
address. Allocation is a bump in the current block, inline. An array or a map
that is a member grows inside its region: the growth paths read the header
bit that says the payload is a region's and take the new payload from it,
abandoning the old one in place, which with doubling wastes at most what the
final payload holds. Free returns the blocks to a per-thread cache.

What the analysis proves for a site to be a member:

- **Nothing outside the scope keeps a member.** No member reaches `Out`, a
  parameter's inside, or an object outside the region that outlives the
  scope. This is the points-to question the frame class already asks, without
  the frame's bounded count.
- **Members die with the scope.** A site is a member only where its objects
  are held by the region's root (the answered object, or for a body scope a
  frame or region local) until the scope ends, by the summaries' held-by
  edges. A temporary made and dropped each turn of a loop stays out: it is
  freed promptly by counting, where a region would hold every one of them
  until the scope ends. That is MLKit's space leak, and the reason the
  condition is reachability from the root rather than mere non-escape.
- **What members hold outside the region is released.** A field holding a
  shared value (a string, an object the caller passed in) takes its reference
  as any store does, and the region's free releases it. Where no member layout
  has such a field, which the analysis knows from the sites' layouts, free is
  the blocks alone. Otherwise free walks the blocks: each member's header
  carries its layout number, as the collector's numbering already does, and
  the walk calls that layout's field release. That is a sequential pass at a
  few instructions an object, against about 140 for a trial deletion and
  about 30 for a free through the size classes.

How allocation reaches the region: every body a region's scope reaches and
that allocates a member gets a variant taking the region as a parameter,
which is Tofte and Talpin's region polymorphism made concrete by cloning,
before inlining, as the slot variants are. A thread-local "current region"
was considered and rejected: a site that is a member in one caller and not in
another would allocate into whatever region happened to be current.

The caller holds the region in a local whose `Drop` frees it, placed by
counting where no local that can name a member is live any more, which the
points-to sets of the locals give. An unwind edge releases it like anything
else live there.

That is the whole of `trees` (`check(make(12))`: one region per turn, no
per-node free), `parents` (`build(50)`: the parent links are references
between members and never counted), and `emitter` (`handle`'s request,
response, tables, arrays and closures die when it returns).

The server's request graph is the case this does not reach: it lives across
events, so no call bounds it. A region with a count of its own, Verona's
`iso`, where every reference from outside counts the region and references
between members do not, is the shape that would; it needs the analysis to
prove that what holds a member from outside counts the region rather than the
member. It is planned after the static regions land and the collector's
remainder on the server is measured.

### Cycles

`own::cycles` builds the layout graph from the points-to result rather than
from declared types: a field's edges go to the layouts of the sites that can
flow into it, and a closure is a node per lambda whose edges are what that
lambda's environment can hold. A value of a layout on no cycle of that graph
can never be on a cycle at run time, and is released by its count alone; a
frame object or a region member has a count of zero and is never offered.
What remains is a shared value of a layout in a strongly connected component
of the refined graph. The collector is Bacon and Rajan's over exactly those.
Each emitted traversal pushes only the fields whose layouts are in the same
component, because an edge leaving the component cannot close a cycle, and
what it points at is freed by counting once the cycle's members release it.
Cycles are still collected, and `just leaks` and the conformance suite hold
that.

Whether the collector can go entirely is a measurement after regions land:
it can where every component of a program's refined graph is placed in
frames or regions, and the emitter then has no `@tsi_trace_table` and the
weak symbol folds the runtime walk away, as it does today for a program with
no cyclic layout.

### Reuse

A `Drop` of an owned local whose layout matches the size class of an
allocation later in the same body, with no call between that could need the
block, becomes Perceus' reuse: release the fields and keep the block when the
count is one, decrement otherwise, and the allocation takes the kept block if
there is one. Limited to one frame, as Lorenzen and Leijen limit it, so reuse
never holds memory across a call. Built after the rest, and kept only where a
measured program gains.

### What each construct needs

- **Generic code** is monomorphic by the time it is MIR: every instance is a
  body of its own, and the analysis reads concrete types.
- **Closures**: captures are environment items, consumed into the
  environment; the closure and its environment are sites.
- **Classes with inheritance**: a field write is keyed by the hierarchy's
  root and index, a call through a slot reads the join of the overrides, and
  a release through a base type goes through the vtable as now.
- **Unions and `unknown`**: a sum over a pointer slot is a view of the same
  allocation; a boxed number or a described box is a site.
- **Async functions and generators**: after the split, a value live across a
  suspension is a field of the coroutine frame, stored and loaded like any
  field, and a suspension is a call that may run any body. Nothing alive
  across a suspension is placed in a frame or a region whose scope the
  suspension leaves, since an `alloca` does not survive it.
- **Iterators** are runtime values with helper rows.
- **Exceptions**: a landing pad releases exactly what is owned and live at
  the call, region handles and frame objects included; a body's `nounwind`
  is computed as a fixed point (`mir::unwinding_bodies`), and a call that can
  throw keeps its edge.
- **Workers and `ferrits:parallel`**: anything handed to another thread is
  `Out` and keeps the shared, atomic count; a region never crosses a thread.
  A parallel kernel's environment stays borrowed on the lowering's promise.
- **FFI and N-API**: a foreign call borrows its arguments and returns an
  owned value; anything handed to one is `Out`.
- **WebAssembly targets**: the same MIR and the same decisions; region blocks
  come from the same allocator in linear memory, and the inline integer tag
  that a 32-bit word lacks changes nothing here.

### What the runtime is reduced to

- The size-class allocator, as now, for shared values.
- Regions: the block list, inline bump allocation, growth of a member's
  payload inside its region, and a free that walks only when a member layout
  holds something outside.
- Counting for shared values, with the encoding unchanged: positive is a
  thread-local count, negative a shared atomic one, zero persistent, which
  frame objects and region members are.
- The collector, for shared values of layouts on a refined cycle only.

## What each piece of the old system becomes

- `rc.rs`'s placement (`insert`, `rewrite_block`, `insert_edge_drops`,
  `place_after_call`, `seed_locals`) is `own::count`.
- The seventeen borrow proofs and `rc/returns.rs` are the one borrow rule and
  the result convention. Deleted.
- `rc::Slots` is `own::count`'s slot types, unchanged in role.
- `stable_globals`, `frozen_globals` and `mutable_fields` are writer sets in
  `own::effects`. `hoist_stable_loads` and `apply_frozen_facts` are
  optimisations rather than memory management and move to `facts.rs`,
  reading the same sets.
- `finish_unwind_edges`, `split_shared_pads`, `clear_unreachable` and
  `pin_handler_doubles` move to `own/unwind.rs`.
- `effects.rs` is `own::effects`, computed from the table and the points-to
  result rather than from helper names.
- `plan.rs` is `own::points` and `own::storage`.
- `infer/escape.rs`, `Analysis::stack_new`, `stack_call`, `out_bodies`,
  `stack_rest`, `rest_read_only` and the builder's `.out` bodies are
  `own::storage`'s frame and slot classes over the MIR. Deleted.
- `cycle.rs` is `own::cycles`; `runtime/cycle.c` keeps the trial deletion and
  loses the traversal of edges that leave a component.
- `LocalDecl`'s `borrowed`, `on_stack`, `group` and `frozen_of` become one
  ownership field; `RValue`'s `on_stack` becomes a storage field naming the
  frame, the slot or the region; `fold.rs`'s keep-alive of grouped locals and
  `emit.rs`'s group release go, the scope's end being an ordinary `Drop`.
- `docs/design/refcount.md` and the escape sections of `optimisations.md` are
  rewritten as each step lands, describing what exists.

## Order, and how each step is held

Each step replaces something whole and deletes it in the same change. Each
lands with `just check` green, then `cargo gate ready rc leaks sanitize tsan
conformance` and `just abi`, then the five heap benchmarks and the server
measured with `benchmarks/heap/instructions.sh` and
`benchmarks/server/instructions.sh` against freshly pulled scriptc and bun
canary, and no row worse than the numbers above. One `just ready` on the
final state.

1. This plan.
2. `own::table` and `own::count` with `own::borrow` and `own::effects`,
   replacing `rc.rs`, `rc/`, `effects.rs` and the helper name lists.
3. `own::points` and `own::storage` (scalar, frame, slot), replacing
   `plan.rs`, `infer/escape.rs` and the `.out` bodies.
4. Regions: the runtime, the region class and region variants.
5. `own::cycles`, the collector reduced to what remains.
6. Scalar replacement of records carried through loops, if step 3's scalar
   class has not already reached `passing`.
7. Reuse, and the counted region for the server, each measured first.

## Where the rewrite stands

Measured against freshly pulled scriptc 0.4.7 and bun canary
`1.4.4-canary.1+da867c60b` on 2026-10-31 and 2026-11-01. Instructions on the
heap rows, ferrits before the rewrite / now / scriptc / bun `--aot`:

- trees: 274.5M / 142.7M / 225.6M / 204.4M
- parents: 575.0M / 63.6M / 513.8M / 76.5M
- emitter: 2,879.4M / 1,069.4M / 6,354.2M / 1,172.8M
- passing: 90.5M / 14.7M / 30.3M / 26.8M
- strings: 720.9M / 711.6M / 749.5M / 850.5M
- server per request: 53,998 / 52,900 / 12,031 / 17,604

Every heap row is ahead of both. The server is not, and what is left of its
cost is mostly not memory: string building, the parser, header maps and the
emitter machinery in `lib/node/`.

Landed on `work/rc`:

1. `450fa460`: every helper's ownership is a row (`rt::Own`), read by the
   planner and the effect summaries instead of name lists.
2. `9136cd72`: `own::count` with the one borrow rule replaces `rc.rs`, `rc/`
   and `effects.rs` (moved to `own/effects.rs`, table-driven). A borrow needs
   one dominating definition, or several reading one source; a consumed copy
   of an owned local takes the value over; a field only constructors write
   still conflicts with a store in the same body (`Loc::BuiltField`); a
   captured cell borrows like any local. `rc+verify` on tsc-ts is 9.6 s.
3. `f609a1ca`, `ac3b1fe7`, `99e11b3d`: call-scoped regions in `plan.rs`
   (`regions`, `seal`, `stores_into`), `.region` variants cloned in the MIR
   (`mir::push_param`, `renumber_locals`), `LocalDecl::region` and `closed`,
   `ts_region_*` in `runtime/core.c`, `ts_array_new_in` in
   `runtime/collections.c`, `Ty::Region` as a builtin row whose release is
   `ts_region_free`, and `own::region::spread`, which after inlining makes
   every local derived from a region-tainted one keep it alive, chaining
   regions where one local reaches several. The rules each gate run forced:
   - a local is uncounted only when every definition is a region
     allocation or a copy of such a local (points-to has no node for a
     value a helper makes, so it cannot decide this);
   - a caller that stores into the graph after the call, or calls something
     that does, gets no region for it;
   - one region call fills a given frame object;
   - a member skips its finaliser only where `seal`'s fixed point over the
     variants proves everything stored into it is a member, with every
     store's source known (a pointer carried as bits never is).
   The gate run on `ac3b1fe7` failed 193 checks; every one of the 115
   fixtures among them passes `--rc-check` and `--sanitize` on `99e11b3d`.

4. `d70c8e18`, `46010a5f`: body-scoped regions (`body_regions`): a body
   whose allocations nothing outside reaches makes a region at entry; maps
   go in through the helper row's `in_region` twin (`ts_map_new_in`),
   closures and environments through the emitter's region path, and an
   allocation stored straight into a field goes through a local of its own
   typed from the field (`stored_ty`). A parameter counts as already
   defined, so a closure built into a written parameter is split too. A
   member declared `-> Self` whose helper answers `void` now reads the
   receiver (`setRawMode` released the stream twice). The gate run on
   `d70c8e18` failed 20 checks, every one also failing on the baseline.

5. `4b4eb2d5`, `81c813d7`, `63fb9f7b`: `own::cycles` replaces `cycle.rs`.
   Function values are followed by unification (Steensgaard), so each lambda
   is a node of its own and a slot's edges are the lambdas of its class; an
   `unknown` is one sink rather than a class the typed positions join.
   Traversals follow only fields that can hold a node of their own
   component (`followed_child`), which the trace, the restoring walk and a
   doomed value's release all read. A function a property helper may be
   handed, or one an `unknown` may hold, is a node holding `unknown`s, since
   `f.prototype.constructor` is a link the runtime makes. The server's
   candidates went from 360 to 238 and its buffered roots from 514,836 to
   371,874 for the same 361,120 collected; the analysis is 487 ms on tsc-ts,
   where a subset-based points-to took 110 s.
6. `0514e664`, `f1a88010`, `e67ecef3`, `2a6df5a6`: a region member's array
   and table payloads live in the region (`TS_IN_REGION`, region blocks
   aligned to their size and naming their region, `tsi_region_raw`), start
   with their inline room, and need no finaliser when they hold only
   members. `seal` reads every body holding a region, counts frame objects,
   constants and a variant's parameters every caller hands a member as
   needing no release, and seals closures, tables keyed by constant strings
   and frame objects. A frame object a callee may fill unseen keeps its
   release (`Summary::dirties`), and one `seal` trusted that inlining then
   moved to the heap undoes every seal (`LocalDecl::trusted`,
   `frames::unseal`).
7. `f068d509`, `0ca1b75f`: `own::scalar` replaces `inline/scalar.rs`. The
   inliner copies object literals, and a record whose every use is a field
   read or write becomes one local per field, in loops too where no other
   member is live at an allocation.

The partial gate (conformance, rc, leaks, sanitize) on `f068d509` failed only
`array_branch_borrow`, fixed in `0ca1b75f`, and `deadlocked_group`, which
fails on the baseline too.

8. `0dc4db90`, `058bd54c`, `46ecbf08`: step 3. `plan.rs` is `own/storage.rs`,
   and `infer/escape.rs` and the builder's out mode are deleted. A body that
   builds an answer nothing else holds gets a `.out` variant made from its
   MIR, and a caller whose answer can live in its frame calls it with zeroed
   frame storage. An answer holding other objects the body built is a graph
   and is left to regions. Argument arrays and rest literals no callee keeps
   or changes go in the frame (`Summary::grows`), and every body takes its
   rest over on entry unless its summary says it only reads it.
9. `135e5ff2`, `7e837ede`, `1a94667a`: regressions the comparison against the
   old compiler found outside the heap rows, each fixed in the counting: a
   conversion helper that only views its operand now inlines, a field read
   after a store handing its object to an element moves above the store
   (`alloc` 2,400M to 1,550M against 1,650M), and an increment, the store
   handing the copy on and the owner's release in one block are one move
   (`scattered` 1,097M to 1,022M, equal).
10. The release gate on `1e7298aa` found four wrong answers in the slots, and
    that commit answered them with refusals. They are replaced by the rules
    the cases broke:
    - A frame owner holds its storage or nothing, so its release tests for
      nothing on every path, and a constant names no object: a local that is
      sometimes `undefined` aliases a frame object (`message_channel` crashed
      because the release read fields through null on the path that never
      built the object).
    - A `.out` variant answers what its body answers wherever some answer is
      not built in the slot (`this`, a parameter, `null`, a hand-off to a body
      with no variant), and the caller's local keeps the slot alive
      (`borrows`). A body every answer of which is built answers nothing.
    - `Infer::runs_ctor` is the one rule for whether a `new` calls the
      constructor, read by the emitter and the variant alike.
    - A local that sometimes names one frame object and sometimes other
      values is counted and keeps the owner alive; only one that may name two
      frame objects demotes them. `region::spread` carries the keeping to
      every local of the object's type a value can flow into.
11. What the comparison found after that, each fixed where the model was
    wrong:
    - A described box an `unknown` parameter only reads lives in the frame
      (`SumNew { on_stack }`, `ts.desc.let_go`): `map_dynamic` 408.5M to
      400.5M, equal.
    - A borrowed copy handed on hands on what it copies, and a copy into an
      owner is a consuming use: `await` 283.4M to 265.4M, `spawn` 57.8M to
      54.0M, both equal.
    - A region is made where it is first needed (`region::sink`), and
      `ts_region_free` skips `free` with no finalisers.
    - The inliner renames `borrows` and stops refusing bodies that carry it,
      which every region and slot caller did.
    - A callee's summary tells its answer apart from what else it leaves in
      an argument (`fills_answer`, `Node::Made`), so a method caching a value
      on `this` no longer makes its answer escape.
    - `own::borrow`'s result convention: a body every return of which is a
      borrow of one borrowed parameter answers at +0, and its caller holds the
      answer as a read of that argument. Bodies reached through a vtable, a
      witness or a function value keep the entry convention.
    - A borrow conflicts with a write to its source only while it holds a
      value read from it (`holding`), not while it still holds the constant
      it started with.
    - A hand-off to a body with no variant is answered as a value, so the body
      keeps its slot for what it builds; and heap propagation in
      `frames::mark` settles before a local is judged frame-only.
12. Subsequent `work/rc` passes (`e9340439`..`ea85fa82`) finished the HTTP
    request/response path, loop regions, binary size, real-world TS
    compatibility, and compile speed:
    - Eliminated per-request closures, self-cycles, timers, and header
      allocations in `lib/node/http.ts`, added C-table header validation,
      ASCII `byte_decode`, interned HTTP tokens, inline ASCII `charCodeAt`,
      and coalesced direct socket writes: `benchmarks/server/node_http.ts`
      dropped from 52.9k to **15,827 instr/req** (**5,929 cyc/req**,
      **1,063 KiB** binary, flat **12.5 MB** peak RSS at 1x and 3x).
    - MLKit-style resettable loop regions (`ts_region_reset`, `878fda9b`) and
      fast region array growth (`9904b841`): `benchmarks/heap` now measures
      trees **142.7M**, parents **56.7M**, emitter **982.4M**, passing
      **14.7M**, strings **712.2M**, `allocation_rc` **56.85M** (down from
      106.0M).
    - Structural RC helper deduplication (`ts.drop.*`, `ts.fin.*`,
      `ts.crel.*`), O(1) DFS pre-order `instanceof` range checks, `optsize`
      cold helpers, and lazy `lib/node/` inits + live builtin/descriptor
      pruning: `tsc-ts` binary dropped from 25.3 MB to **17.03 MB** (-32.7%).
    - Bottom-up Tarjan SCC storage fixpoint, incremental RPO `Walk`, bitset
      liveness, and O(1) cycle graph closure: `tsc-ts` front-to-IR compile
      time dropped to **22.0 s** (`cycles` on `upm` 971 ms -> 101 ms;
      `storage` on `tsc-ts` 8.33 s -> 2.69 s).
    - `unjs/upm` (`cli.ts`) compiles with **0 refusals** (down from 13) and
      runs natively; `sanitize` 1,083/1,083, `rc` 1,233/1,233, `leaks`
      103/103, `types` 546/546, `ir` 84/84, `tsan` 52/52, `verify` 33/33,
      `runtime` 15/15, `testrunner` 15/15 all green.

Measured against the old compiler on the earlier state, instructions: trees
142.7M against 274.5M, parents 63.6M against 575.0M, emitter 1,069.4M against
2,879.4M, passing 14.7M against 90.5M, strings 711.6M against 720.9M, written
200.3M against 235.3M, temporal 2,782.1M against 2,811.7M, map_dynamic,
await and spawn equal. One row of `core`, `objects`, `dispatch`, `suite`,
`micro`, `values` and `heap` is above it, `allocation_rc` at 106.0M against
105.9M, and is the next thing to find. The fixtures under `--rc-check` and
`--sanitize` fail only where the old compiler fails too.

Not built: a region with a count of its own for the server's request,
Verona's `iso`. The request graph is built across the parser, the server and
the response in `lib/node/`, held from the socket, the parser and the
connection's queues, and lives across events, so nothing here shows
statically that whatever holds a member from outside counts the region rather
than the member. The collector it would replace is 9.8% of the server's
cycles; the rest of its 52.9k instructions a request is library code, which
is the next step.

## Tried before and rejected

- Tuning the trial-deletion collector (early doom of closed groups, inline
  trace push, order-free survivors, cold free): took the server from 63.3k to
  54k per request, and is constants on the mechanism being replaced.
- Owned parameters as `.take` variants (`wip/owned-params`, b0e1404f): parents
  575M to 489M, the server 2k a request worse in collector restore work, cause
  not found; a `.own` suffix broke 379 checks.
- An AST-level group pass, which did not model parameter properties and
  recorded aliases in walk order.
- A "published" test in the collector's traceable check, which misread
  trial-decremented boxes and freed a live stream.
- `noinline` on runtime helpers to shrink binaries: 2.8% more cycles.

Considered here and rejected: deferred and coalescing counting, which need
stack maps and a write barrier; generational references, which change what a
dangling reference does; a thread-local current region, for the reason given
above; and partial escape analysis, whose per-path materialisation the slot
and region classes make unnecessary for every program measured.
