# Memory management: what it costs, why, and what replaces it

The objective is a memory system for compiled TypeScript that costs what C,
Rust, C++ and Swift pay, and less than the other native-AOT TypeScript
compilers, correct for every program the compiler accepts. This plan is the
measurement, the root causes, the techniques considered and the decision. It
is waiting for the maintainer's answer before the implementation starts, and
the open questions are at the end.

The rule that holds throughout is the one `docs/development.md` sets: profile
our own output, fix the mechanism, and take designs from Rust, Swift and the
literature. The other compilers are measuring sticks. Nothing below is a fast
path for one benchmark; each step is a rule that changes every program the
compiler builds, and each is judged on the server, on the core suite and on
tsc-ts.

## Where it stands (2026-10-30, main at 1dc14a66)

The workload is a keep-alive `node:http` hello server
(`benchmarks/server/node_http.ts`), driven by `oha` at 32 connections for
20,000 requests, counted with `perf stat -e instructions:u,cycles:u` over the
whole process. Every compiler below was pulled or downloaded the same day:
bun canary `1.4.4-canary.1+da867c60b` with `--compile --aot`, scriptc 0.4.6
from npm, node 26.13, bun 1.4.2.

- tsllvm: 55.0k instructions a request as built today, 63.3k once the
  collector actually reclaims (below), 19.6k cycles, peak RSS growing with
  the number of requests served.
- scriptc 0.4.6: 11.6k instructions, 4.1k cycles, 2.8 MB peak, flat.
- bun `--compile --aot`: 18.2k instructions, 8.8k cycles, 40 MB peak, flat.
- bun 1.4.2 with its JIT: 98k instructions. node 26: 125k to 129k.

perry 0.5.1520 from npm does not link a `node:http` program
(`js_node_http_create_server_with_options` undefined), so it has no row.

The earlier comparison against node and bun's JIT is the wrong one. Two
compilers of the same kind are three to five times cheaper per request, and
one of them, scriptc, uses the same family of memory management as this one:
reference counting with trial-deletion cycle collection.

### The explosion: peak memory grew with every request

Peak RSS was 48.6 MB after 20,000 requests and 138.6 MB after 60,000. Live
memory at exit was the same 55 KB, so nothing leaked; garbage waited. Every
request makes cycles (a listener captures the emitter it is registered on),
so 20 to 25 values a request go into the collector's buffer, and the next
collection was scheduled at four times what the last one walked. On a server
nearly everything walked is garbage, so the schedule grew geometrically:
8,192 roots, then about 30,000, then 120,000, then 480,000. A process serving
long enough would hold its whole history of requests between collections.

The fix is in this branch (`runtime/cycle.c`): the wait is set by what the
last collection walked *and found alive*, not by everything it walked. A
dead value is walked once and freed, which its allocation paid for; only a
live value walked again is wasted work, which is what the factor was there to
amortise. tsc-ts, whose collections free about one value in fifty of what
they walk, is scheduled as before. The server's peak is 11.4 MB at 20,000
requests and 11.5 MB at 60,000.

That fix costs 8.3k instructions a request (55.0k to 63.3k), because the
server built today never collected most of its garbage before exit: no
collection runs at exit outside `--stats`. 63.3k is the honest number and the
baseline for everything below.

### Where the 63k instructions go

Exact counts, not samples: the server built with `--target-cpu=x86-64` so
that callgrind can decode it, 3,000 requests, every function's own
instructions. Sampling profiles of the release build agree on the ranking but
attribute stalls to the instruction after them, which inflated the allocator
to 17% under `instructions:u` sampling.

- Generated code: 18.1k (29%). The `node:http` library compiled from
  `lib/node/`, with the inline part of reference counting inside it.
- Cycle collector: 13.3k (21%).
- Strings: 9.6k (15%). Mostly `units_of`, walking UTF-16 to write a latin1
  response, which `work/net-perf` already fixes.
- Allocator: 8.4k (13%).
- Reference counting out of line: 5.2k (8%). The inline part, about 4.4k
  more, is inside generated code (620 operations at 6 to 8 instructions).
- Maps: 3.3k (5%). Loop and I/O 2.2k, the C HTTP parser 1.1k.

Memory management is therefore about 31k of the 63k: collector 13.3k,
allocator 8.4k, counting about 9.6k. tsc-ts says the same about counting from
a different direction: with counting removed it runs 8.2G instructions instead
of 12.14G (`docs/plans/tsc-ts-performance.md`).

Top-down, per request: 34% of dispatch slots retire, 40% are frontend bound,
26% backend bound, 1.6% lost to bad speculation (26 branch misses a request).
scriptc's run is 3.5% backend bound. Cycles follow instructions here; the gap
is work, not one stall.

Allocations per request, from `--stats` over 5,000 requests: 207 blocks and
10.4 KB. 101 objects, 28 string headers and 15 string payloads, 21 array
headers and 17 payloads, 8 maps, 6 tasks of 152 bytes, 11 others.

Reference operations per request, from the counters this branch adds to
`--stats`: objects 210 dups and 112 drops, strings 73 dups and 143 drops,
arrays 14 and 41, maps 1 and 13, promises 7 drops. 128 of the 143 string
drops and 81 of the object operations were on null or a persistent value: a
call that does nothing.

### The root causes

**R1. The collector's schedule** grew geometrically on a workload whose walk
is mostly garbage. Fixed above.

**R2. Nearly every closure is a candidate.** 17 of the 25 values buffered per
request are closures (`ts.trace[Closure]`); the rest are a `Slot`, two arrays,
`ServerResponse`, `IncomingMessage`, a `ReadableState` and a shape. The cycle
graph in `crates/tsllvm/src/cycle.rs` has one node for every closure in the
program, with an edge to every environment, because a slot of function type
was taken to say nothing about which lambda is in it. In a closed world it
says a great deal: a slot of type `F` holds only lambdas whose type is
assignable to `F`. With one node, 360 of 387 traced layouts are candidates,
`Error` included, and every release of a listener that does not reach zero is
buffered.

**R3. The walk follows edges that cannot close a cycle.** Each request costs
about 37 calls to emitted traversals, and each pass pops some 55 to 60 child
pointers, each costing a push, a pop, a switch on the child's kind and a
colour test: about 25 instructions an edge, three or four passes. Most of
those edges leave the root's strongly connected component in the layout
graph. A garbage cycle lies entirely within one component, so an edge to a
layout outside it can only lead to values that counting frees once the cycle
is released. The doc's "traced but never buffered" layouts are walked for
this reason today.

**R4. Allocation and free are out-of-line calls that compute at run time
what the compiler knew.** `tsi_bump_k_at` is 25 instructions: rounding a size
that is a constant at the call, a test of whether threads have started, the
class index, then the pop. `ts_free` is 27 doing the same arithmetic. The
emitted `ts_alloc` zeroes the block with `memset` behind that. Free lists are
one LIFO list per size class per thread, so a block freed by a collection is
handed out cold. No chunk is ever returned, and a block freed on another
thread joins the freeing thread's list, so a producer and a consumer thread
grow without bound in opposite directions.

**R5. Counting stops at calls.** Parameters are borrowed only when the body
keeps nothing and copies nothing (`docs/design/refcount.md`, "What is left").
No runtime helper takes ownership of an argument, so a last use passed to one
pays a dup in the caller and a drop after. And a value proved null or
persistent on a path is still released through a call. 620 operations a
request, about 9.6k instructions.

**R6. The allocations themselves.** 195 to 207 a request. The sites come from
a breakpoint on the allocator over 10 and 30 requests on one connection, the
difference divided by 20. There are 15 in `OutgoingMessage._writeRaw`, 12 in
`checkIsHttpToken`, 8 each in `hp_latin1`'s strings, `clearBuffer` and the
header-name lowering (`map_case`), 7 in `parserOnIncoming`, 6 in `_write`, 5
in `ReadableStateBase`'s constructor, and a long tail of string growth, array
payloads, tasks, closures and `EventEmitter` tables. Some of that is the
escape analysis not reaching closures and environments; some is the library
being node's object graph per request, which is not a memory management
question and is noted at the end.

**R7. A boolean that may be absent is a heap box.** The 12 in
`checkIsHttpToken` are one per character of `content-type`:
`validTokenChars[c]` reads a `boolean | undefined`, and `ty::opt_boxed` boxes
every optional whose inner type is neither a pointer nor a number. A number
keeps its absence in a spare NaN and a pointer in null; a boolean has 62
spare bits and is given a 16-byte allocation instead. `work/net-perf` points
the box at one of two persistent ones, which removes the allocation and keeps
the pointer, the load and the counting test.

What is *not* a cause, measured: cache coldness of the collector. Sweeping
the first collection's threshold from 8,192 roots down to 128 changed cycles
by under 5% (18.8k to 20.0k) and instructions by 1%. The collector is
expensive because of how much it walks, not where the walk lands.

## The core suite today

`cargo gate run performance` on this branch: no case regressed against
`benchmarks/core/baseline.x86_64.json`, thirteen improved, and tsllvm is
ahead of bun on every case but `any_calls` (0.89x) and `map_dynamic` (0.96x).
That table is the bar every step below keeps.

## The comparison systems, from their source

Pulled 2026-10-30: oven-sh/bun at `f7607a3d`, its engine half from
oven-sh/WebKit at `8c6c963e` (`Source/JavaScriptCore/aot` and `heap`,
sparse), PerryTS/perry at `5269b2c96`, vercel-labs/scriptc at `52d8161fe`,
CanadaHonk/porffor at `0c135ce`.

- **bun `--compile --aot`** is a real ahead-of-time compiler: its own checker
  (`src/sema`), whole-program value flow, its own IR, code through
  JavaScriptCore's B3 and Air back end. Memory is JavaScriptCore's tracing
  collector: compiled code allocates inline from a `LocalAllocator`'s free
  list (`codegen/AOTCellAllocationEmitter.cpp`) and emits write barriers
  (`AOTBarrierEmitter.cpp`). What the compiler adds is allocation removal:
  points-to and escape analysis (`analysis/AOTEscapeAnalysis.*`), objects,
  closures, environments, arrays and rest arrays placed in frames and
  materialised where they escape (`passes/AOTFrameAllocation*`), allocation
  sinking and virtual objects (`AOTSinkAllocations*`, `AOTVirtualObject*`),
  and borrowed parameters. Its guide's rule is "Allocate less" rather than
  tuning the collector.
- **perry** is a per-thread generational tracing collector: NaN-boxed values,
  an eight-byte header, a copying nursery in 1 MiB blocks with precise roots
  from LLVM statepoints (RS4GC), a remembered-set write barrier on every
  generated heap store, mark-sweep for the old generation.
- **scriptc** is reference counting with Bacon and Rajan's trial deletion over
  three generations, a nursery trigger that adapts between 256 and 4,096
  candidates, size-class slices of one reservation so a block's class is its
  address, allocation inlined into emitted code, remote frees returned to the
  owning arena, idle page trimming, and no freeing at exit.
- **porffor** bumps and never frees by default; an optional tracing collector
  uses headerless size-class pages.

Each of those is evidence of what is achievable, and none is adopted from
here. Where a design below resembles one of theirs, it is because both come
from the same literature, and the source named is the literature.

### Measured: where each one's speed comes from

Second pass, same day: scriptc at `7f6951732` (npm 0.4.6), bun canary
1.4.4-canary.1+da867c60b and its `-profile` build for symbols. Five programs,
one memory pattern each, under `perf stat` and callgrind, with bun's own
per-site counter (`BUN_JSC_aotCountsPath`) saying what it allocated.
Instructions, and peak RSS:

- trees, an acyclic tree built and dropped: tsllvm 412M, scriptc 246M, bun
  216M; 6.9, 5.5 and 34.2 MB.
- parents, a tree with parent links that is all garbage: 1,223M, 524M, 88M;
  5.2, 2.3, 25.8 MB.
- emitter, a request and a response with listener closures per call: 8,592M,
  6,367M, 1,184M; 5.2, 2.1, 25.9 MB.
- passing, small records returned from functions: 90M, 30M, 38M.
- strings, split, join and concatenation: 717M, 742M, 862M.

What that comes from:

- **Bun allocates what tsllvm allocates** on trees, parents and emitter (its
  counter: 1.0M `El`, and per call two maps, a request, a response and three
  closures). Its 14x on parents and 7x on emitter is the collector model: a
  trace costs what is live, and garbage is swept in bulk. The price is five
  to ten times the memory. On passing it allocates 502 records in all, where
  tsllvm allocates 3M: allocation sinking.
- **scriptc does not allocate** on passing (result slots, `record-results.ts`)
  and has no out-of-line allocator or free on trees (both inlined, the class
  from the address). Its collector costs about 130 instructions per dead
  cyclic object: precise emitted traces, a release that leaves a value alive
  costing one sign test, and a component whose members all reach zero in the
  trial decrement doomed in the same walk rather than scanned and collected.
- **tsllvm's collector costs about 520 instructions per dead object**: 75% of
  parents and 65% of emitter. Each dead object is walked three times (mark
  gray, scan, collect white) and released in a fourth, and every edge pays a
  kind switch, a bounds-checked table lookup and a push and pop.
- **On node:http neither wins by its memory system.** Both implement the
  request and response as native handles: scriptc makes about 25 allocations
  and 40 retain or release calls a request and never runs its collector;
  bun's collector and malloc are about 2% of its request.

## The techniques, and what each costs

Per allocation, per pointer copy and per free, what the language must give,
and whether this closed world gives it.

- **Rust ownership and drop elaboration.** Allocation is a call to the global
  allocator, a copy is free (a move), a free is one call at scope end, with
  static drop flags where a move is conditional. It needs affine types and
  lifetimes the programmer writes. TypeScript gives neither, but the closed
  world gives the same facts where they hold: a value used once is moved, and
  a value whose every reader is known can be borrowed. This is the target
  cost.
- **Swift ARC with OSSA.** Every copy is a retain (atomic by default) and
  every last use a release. The optimiser removes pairs by ownership SSA.
  Parameters are `@guaranteed` by default (the caller lends) and `@owned`
  where a callee consumes (initialisers, setters), and function signature
  specialisation converts one to the other by what the callee does. Copy
  propagation shrinks lifetimes to the last use, and objects and non-escaping
  closure contexts are promoted to the stack. It needs only the type system. It fits
  directly, minus the atomics, which the count encoding already avoids.
- **Perceus, Koka and Lean.** Precise counting from liveness, owned
  parameters by default with Lean's borrow inference ("Counting Immutable
  Beans", Ullrich and de Moura) choosing borrowed parameters by a fixed point
  over the call graph, drop specialisation, and reuse: a value that dies where
  one of the same size is built is updated in place. A dup is a test and an
  increment, a drop a test, a decrement and a branch. It needs no cycles,
  which TypeScript cannot promise, so it is the counting half here and the
  collector is the other.
- **C++.** `unique_ptr` is free, `shared_ptr` is two atomic operations per
  copy and destroy, PMR arenas make free a no-op inside a scope. Arenas need a
  scope that bounds every allocation in them.
- **Go.** Escape analysis puts non-escaping values on the stack; the heap is
  a concurrent, non-moving mark-sweep with per-P size-class caches and a write
  barrier that tests a flag on every pointer store. Allocation is about 20 to
  30 ns with collection amortised. Escape analysis fits and is already here;
  a tracing heap needs stack maps and barriers this compiler does not emit.
- **V8 and JavaScriptCore.** Bump or free-list allocation inline, a
  generational collector, a barrier on every pointer store, and allocation
  sinking in the optimising tier. As above, a tracing heap is a different
  compiler; allocation sinking is a compiler technique and fits.
- **OCaml.** The minor heap is a pointer bump and a limit compare inlined at
  each allocation, combined across adjacent allocations, with `caml_modify` on
  mutable stores. Inline allocation with a constant size fits; the copying
  minor heap needs precise roots.
- **Allocators.** mimalloc (Leijen, Zorn, de Moura, "free list sharding"):
  free lists per page rather than per class, a local and a thread-free list
  per page, allocation of about seven instructions, page found by masking the
  address. snmalloc: remote frees batched as messages to the owner. jemalloc:
  thread caches over arenas and slabs. tcmalloc: per-CPU caches through
  restartable sequences. rpmalloc: 64 KiB spans with a deferred cross-thread
  list. The common lessons: the fast path is a pop with a constant class, a
  freed block returns to the allocator that owns it, and locality comes from
  allocating out of one page at a time.
- **Regions** (Tofte and Talpin, MLKit; Cyclone). Allocation is a bump and
  free is a whole region, but inference needs region-polymorphic functions,
  and MLKit's experience is space leaks wherever a region is inferred too far
  out, which a server's loop is exactly. An arena per request is the same idea
  with a programmer's promise; node's semantics give no promise that nothing
  allocated in a handler outlives it. Rejected as the heap; the frame
  allocation that exists is the sound special case.
- **Generational references** (Vale). A generation per allocation and one per
  reference, compared at each dereference. Free with live references is an
  error, which changes JavaScript's semantics. Rejected.
- **Deferred and coalescing counting** (Deutsch and Bobrow; Levanoni and
  Petrank). Stack references go uncounted and heap stores are logged and
  coalesced, so counting moves to collection time. It needs stack scanning
  and a write barrier on every pointer store. Liveness already removes most
  stack counting here, and what remains is what R5 addresses statically.
  Rejected.
- **RC Immix, LXR and ulterior counting.** Counting for the mature space,
  bump allocation into free lines, young objects uncounted until they
  survive, and a backup trace for cycles. The highest-throughput counting
  collectors measured, all on a managed runtime with barriers and stack maps.
  The line-and-block layout is relevant to the allocator only.
- **Biased counting** (Choi, Shull, Torrellas). The owner thread counts
  without atomics and others atomically. It costs an owner test on every
  operation; the sign encoding already makes an unshared value pay nothing,
  because sharing here is explicit. Rejected.

## The rewrite: storage and ownership decided while compiling

Decided 2026-10-30, replacing the tuning of the existing collector below.
Every reference system that is fast decides at compile time where an object
lives and who frees it: Rust by ownership and drop, Swift by OSSA and stack
promotion, Koka and Lean by Perceus with borrow inference and reuse, scriptc
by result slots, stack objects and region groups, bun by points-to, frame
allocation and allocation sinking. Counting every reference and finding
cycles at run time is the fallback for what none of that can place, not the
model.

**One planner over the MIR.** A whole-program pass after building and
inlining, before counting, replaces `infer/escape.rs`, `infer/groups.rs` and
the parameter half of `rc.rs`. It solves allocation-site points-to,
field-sensitive per layout and closure environment, interprocedurally with a
summary per body, and from it gives every allocation site one storage class:

1. **Scalar**: never allocated. The fields become locals where every use is
   a field access after inlining (allocation sinking).
2. **Frame**: an `alloca` in the frame its lifetime ends in, its fields
   released with the frame, groups whose cycles pass through it included.
3. **Slot**: storage the caller passes down, through any chain of calls that
   answer it, a named local as well as a `new`.
4. **Region**: a bump block whose lifetime is a frame or an owning object,
   freed whole. Members carry no count; what they hold outside the region is
   released when the region goes. A graph built in a loop with cycles among
   its members is this (parents), and so is a request's graph, owned by the
   request.
5. **Unique**: one owner at every point, Rust's `Box`: moved, never counted,
   freed where its owner drops it.
6. **Shared**: counted, the only class the runtime counts. Only a shared
   value of a layout that can cycle is the collector's.

**Ownership across calls** is part of the same pass: borrowed or owned per
parameter by Lean's fixed point, so a caller's last use moves into a callee
that keeps it.

**The runtime is reduced to** the size-class allocator with inline fast
paths, region blocks, counting for the shared class, and a collector for the
shared cyclic remainder.

**Deleted**: `infer/escape.rs` and `infer/groups.rs`, the `stack_new`,
`stack_call` and `out_bodies` outputs (the planner rewrites the MIR),
`mark_borrowed_params` and the parameter rules in `rc.rs`, and the
trial-deletion machinery the shared cyclic remainder no longer needs.

**Order**: (1) the points-to solver and classes 1 to 3, deleting escape and
groups; (2) regions; (3) unique ownership and owned parameters; (4) the
collector cut down to the shared remainder. Each step lands only with
conformance, `rc`, `leaks`, `sanitize` and `tsan` green, measured on
`benchmarks/heap/` and the server against scriptc and bun `--aot`.

### Progress on the rewrite

- **Frame storage is the planner's** (`crates/tsllvm/src/plan.rs`, landed): a
  summary per body over the MIR, solved over the call graph, before inlining,
  placing every `new` and object literal nothing outside reaches. The AST
  group pass is deleted; `escape.rs` now decides only result slots and rest
  arrays. Emitter 8,592M to 2,879M across the steps, with no collection run.
- **The collector no longer depends on order** (landed): open groups blacken
  from what is held outside the walk and doom the rest. Server 54.9k to 54.0k.
- **Owned parameters** are built (`wip/owned-params`) and held back: parents
  575M to 489M, but the server pays about 2k more a request in the collector
  with the same collections, traced and found counts. More groups stay open
  after their own walk, which costs a restore walk each. Not landed until that
  is explained.

### Regions, as the next step

What parents needs, and what each piece has to prove:

- **Which graphs.** A body whose answer is one allocation (`return root`) and
  whose whole group, cycles among loop-made members included, reaches nothing
  else; or a call whose callee lets nothing it allocates out. Every member's
  fields must hold only members, numbers, booleans or persistent values, since
  a region member carries no count and so never releases what it holds.
- **How allocation goes there.** A variant of each body reached (the builder,
  `El`'s constructor for its `children` array, `add`) taking the region, its
  group's allocations made in it with a count of zero, so every count
  operation on them is the persistent no-op and the collector never sees one.
- **How it dies.** The caller makes the region and drops it whole: at the
  body's exit, as a frame group dies, or in a loop when the next iteration
  makes the next one, which needs no local that may name the group to be live
  across the back edge.
- **What the runtime adds.** A bump region, arrays and maps that grow inside
  the region they were made in, and a drop that frees the region's blocks.

## The first decision, superseded by the rewrite above

Counting stays, and so does synchronous trial deletion for cycles: both are
the right family for an ahead-of-time compiler with no stack maps, deterministic
release and a closed world, and scriptc's numbers show the family can be
cheap. What changes is that the compiler decides at compile time everything
that today is decided per operation at run time. Six mechanisms, in the
order they compose:

**M1. The collector traces only what can close a cycle.** Two changes to
`cycle.rs` and the emitted traversals.

- A closure node per function type instead of one for all closures. A slot
  of type `F` reaches the environments of the lambdas whose type is assignable
  to `F`, which `devirt.rs` and `Effects::universe` already enumerate.
  Assignability rather than identity, because a lambda flows into a wider
  function type through an adapter. `Function` and `any` keep reaching every
  closure, as `unknown` does today.
- Each emitted traversal pushes only the fields whose layouts are in the
  owner's component, and the runtime walk filters nothing it did not need to.
  A value of a layout outside every component is never traced, so "traced but
  never buffered" disappears as a category. Garbage reachable from a cycle and
  outside it is freed by counting when the doomed members release it, which is
  what `release_white` already does for strings.

Expected: candidates per request from 25 to the request objects that really
close cycles, edges per pass from about 60 to the handful inside them. Target
for the collector: 13.3k to under 2k instructions a request, with peak memory
flat. The `TS_RECLAIM_WINDOW` scan in `tsi_cycle_free`, 1.85k a request for
33 calls, goes with it if candidates fall as expected; otherwise a buffer
index in the header replaces the scan.

**M2. Ownership across calls** (Lean's borrow inference, Swift's
owned-to-guaranteed specialisation, Perceus' owned parameters). A fixed point
over the call graph assigns each counted parameter *borrowed* or *owned*:
borrowed unless the body stores it, returns it or passes it to an owned
position, which is what `mark_borrowed_params` asks of one body today, now
asked through copies and calls with the effect summaries that exist. An owned
parameter is consumed by the callee, so a caller's last use moves into it and
neither side counts; a recursive call with a counted accumulator becomes a
tail call. A function called both ways is compiled once with the convention
the fixed point chose, and a call site with a value it keeps adapts with a dup
at the call. The runtime table gains an `Owned` argument position, so
`Map.set`, `push`, `ts_set_timeout` and every helper that keeps an argument
says so and the caller's last use moves into it.

**M3. Counting is emitted, and specialised by what is known at the site.**
The dup and the non-final drop are emitted inline rather than called: a null
test only where the type admits null and the dataflow has not ruled it out,
the persistent test, the increment. A value the dataflow knows is a literal,
null, or a frozen global's element on that path emits nothing. A drop that
reaches zero calls the layout's release as now. Reuse, Perceus' third rule,
lands here too: a drop that frees a block of the size class the next `new` in
the same block asks for hands the block over instead of returning it to the
list.

Expected with M2: counting from about 9.6k to about 4k instructions a request,
and on tsc-ts a large part of the 3.96G instructions that counting costs
there.

**M4. Allocation is emitted.** The compiler knows each layout's size, so the
size class is a constant at the call. The emitted fast path reads the arena,
pops the list for that class, and writes the header; the slow path (refill,
large blocks, a thread's first allocation) stays a call. Fields are written
by the constructor, so zeroing is kept only for the fields a constructor
reads before it writes, which the builder knows. A release that frees pushes
onto the constant class inline. Expected: 25 plus the `memset` per allocation
to about eight, 27 per free to about four, the allocator from 8.4k to under
3k instructions a request.

**M5. Pages own their free lists** (the free-list sharding of mimalloc's
paper, adopted only with the maintainer's agreement since it is an outside
design, and argued from the measurement rather than from mimalloc). A chunk
is cut into pages; each page holds blocks of one class, a local free list and
an atomic list for frees from other threads; an arena allocates from one page
per class until it is empty. That gives what the single list per class
cannot: consecutive allocations from one page, an empty page returned to the
OS, and a block freed on another thread returning to its owner, which ends
the producer-consumer growth. The fast path of M4 is unchanged except that
the list it pops belongs to the current page. This step is measured on its
own and kept only if it costs no cycles on the core suite.

**M6. Fewer allocations.** Escape analysis is extended to the values R6 names
that it does not reach today. One is an environment and a closure whose every
use is a call, or a handing to a callee whose summary keeps neither, which is
Swift's stack promotion of non-escaping closure contexts. The other is an
object literal handed to a callee that only reads it, which the `.out`
storage already covers for results. Allocation sinking, rejected in `optimisations.md` when no workload
needed it, is reconsidered only if the server's site profile after M1 to M5
shows allocations that escape on one path and not others.

**M7. An optional scalar is held in its own word.** `T | undefined` and
`T | null` over a boolean, a 32-bit integer or any other scalar narrower than
a word keep the absence in a value the scalar cannot take, as a number does
in a NaN, and `opt_boxed` answers true only for what genuinely has no spare
pattern. No box, no count, no load. This is a representation rule in
`ty.rs`, `infer/repr.rs` and the emitter's conversions, and the persistent
boxes `work/net-perf` added are deleted with it.

What is deleted:

- The single closure node and the "traced" category in `cycle.rs`.
- The runtime filter in the walk for fields the compiler knows are out of the
  component.
- `tsi_bump_k_at` and `ts_free` on every emitted path, which remain the slow
  path and the runtime's own entry, and the size rounding in `raw_free`.
- `mark_borrowed_params`' one-body question, replaced by the fixed point.
- The reclaim window, if M1 lands as expected.
- The persistent boolean boxes, with M7.

## Expected numbers

On the server, per request, against today's honest 63.3k: collector under
2k, allocator under 3k, counting about 4k, so about 41k after M1 to M4.
`work/net-perf`'s latin1 write and boxed optional take about 6k more, so
about 35k. That is still three times scriptc. The rest is the library: 207
allocations and 18k instructions of generated code for one request is node's
object graph per request (an `IncomingMessage` that is a `Readable`, a
`ServerResponse` that is a `Writable`, an `EventEmitter` table on each, a
closure per listener), and no memory system makes that free. It needs its own
plan once these land, measured against bun's 18.2k and scriptc's 11.6k,
which are both libraries that do less per request.

On the core suite: no case slower in instructions, and `allocation_rc`,
`generic_helpers`, `class_dispatch` and `closure_calls` expected to move with
M2 to M4. On tsc-ts: the 3.96G of counting is M2 and M3's target, and the
allocator's share of 12.14G moves with M4.

Peak RSS on the server: flat at the 11.4 MB R1 gives, lower with M5 returning
pages.

## Where it stands

Instructions on `benchmarks/heap/`, then per request on the server, after
each step on this branch (scriptc and bun `--aot` for reference):

- trees: 412M, then 275M after M4 (scriptc 246M, bun 216M).
- parents: 1,223M, then 595M after M0 (524M, 88M).
- emitter: 8,592M, then 4,950M after M0 and 2,879M after M8's frame
  groups, with no collection run at all (6,367M, 1,184M).
- passing: 90M, unchanged (30M, 38M).
- strings: 717M, unchanged (742M, 862M).
- server: 63.3k, then 59.4k after M0 and 54.8k after M8 (11.5k, 18.2k),
  peak 11 MB flat.

What the next three steps are, as measured on those programs:

- **M2 removes most candidates.** Per emitter call the collector is offered
  eight values, and every one is a value built, stored by a callee and then
  dropped by the caller: three closures handed to `on`, three listener
  arrays, the request and the response. A callee that keeps a parameter takes
  it owned, so the caller's last use moves into the call and neither the
  increment in the callee nor the release that buffered the value happens.
  Only a function every call site of which is direct gets owned parameters;
  one held as a value keeps the borrowed entry.
- **M8 has landed for a group whose cycles all pass through a frame
  object** (`infer/groups.rs`): emitter's request and response go in the
  frame, and counting frees their tables and closures when the frame lets
  go. It does not reach parents, whose children and grandchildren hold each
  other on the heap: those cycles survive the frame and would point into
  it, so the analysis refuses them, as it refuses a ring built in a loop.
  What reaches them is a region variant of the building body, every
  allocation of the group into one block freed whole, which is the rest
  of M8.
- **M8 is what beats a tracing collector on cyclic garbage.** Trial deletion
  costs something per dead object however it is tuned (about 130 at scriptc's
  best, about 140 here now); bun pays nothing per dead object. A call whose
  callee is proved to leak nothing it allocates (`handle` in emitter) or whose
  fresh result the caller only reads and drops (`build` in parents) frees its
  graph whole.
- **M6 for a reassigned accumulator.** `s = add(s, t)` is refused a result
  slot because the slot is the local being read, which is only a hazard where
  the callee writes a field before reading one. A callee that builds its
  answer as a literal reads every input first, so the slot may alias one.
  That is the 3M allocations of passing.

The promise half of the collector is also still open: a task waiting on a
promise and the promise holding the task are a cycle the walk does not
follow, which `tests/extensions/deadlocked_group.reference.ts` shows as a
leak at exit (on main too). It belongs with M1.

## Order, and how each step is held

Decided by the maintainer on 2026-10-30, after the measurements above:
counting with a collector rebuilt for cost per dead object, and every
mechanism that keeps a value out of the heap, in the order of what each
measured cost is. Each step is its own commit or series, measured on the
five memory programs, the server, the core suite and tsc-ts, and kept only if
conformance holds and the numbers improve. `cargo gate ready rc leaks
sanitize tsan` and the `performance` group on every step; `live=` in
`tests/leaks` flat.

1. R1, the schedule, with the `--stats` counters. Landed on this branch.
2. M0, the collector's algorithm. A component whose members all reach zero in
   the trial decrement, with no edge into an earlier component, is doomed in
   the walk that found it, so a dead cycle is walked once and released once.
   Whether the walk follows a value becomes one header bit. Survivors of any
   pass are promoted, not only of a full one.
3. M1, collector precision, as above.
4. M4, emitted allocation and free, the class a constant.
5. M6, fewer allocations: result slots for fresh records, frame storage for
   closures and environments whose every use is a call, then allocation
   sinking where a value escapes on one path only.
6. M8, regions for graphs that die together: a call whose callee is proved to
   leak nothing it allocates, or whose fresh result the caller only reads,
   allocates into an arena dropped as a whole, cycles included, with no
   count or walk per object.
7. M3, emitted and specialised counting, then M2, ownership across calls, and
   reuse.
8. M7, optional scalars in a word, after `work/net-perf` lands.
9. M5, pages owning their free lists, measured on its own.
10. The node:http request and response as native handles, measured against
    the library's 207 allocations a request.

`benchmarks/server/` has the `node:http` hello and an `instructions.sh` that
reports instructions, cycles and peak RSS per request for tsllvm, scriptc and
bun `--aot` side by side, so each step is measured the same way.
