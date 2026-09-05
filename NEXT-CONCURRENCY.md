# Prompt: concurrency that costs what Rust and Swift charge

Paste this as the next task. It finishes the async surface and then goes past
it, to the primitives a systems language is expected to have. The first half is
blocked on a type system feature rather than on anything about concurrency,
which is why it comes first.

---

Work in `/Users/sashoush/Workspace/tsllvm`.

## Non-negotiable, in priority order

1. `just conformance`, `just conformance`, `just verify`,
   `just runtime` and `just rc` stay green, and anything new
   gets an example that matches bun, node and `tsc --strict`. `just ready` is
   the whole set.
2. A construct that is not handled is a compile error naming it, never a silent
   divergence. Three of the things below are silent divergences today and the
   first job of the stage that owns each is to make it not be.
3. `--rc-check` and `just rc` both ways. Every stage here adds a place where
   a value stops being owned, so a mistake is a use-after-free rather than a
   wrong number.
4. `--stats`. `live=` on the last line is what the program still holds at exit,
   and it has to be flat in the iteration count, not merely small. Four leaks
   were closed by measuring it at two sizes and comparing.
5. Measure against bun and node. `benchmarks/micro/run.sh` and
   `benchmarks/run.sh` have the columns, and both are worthless on a loaded
   machine: check `uptime` first and expect a load average under three.

## Where this stands

Async is no longer the place this compiler loses. An async body is a state
machine over a counted heap frame, a task owns no stack, and `function*` is the
same machinery driven by `next()` instead of by the scheduler:

```
case        tsllvm     bun    node
await           14      20      35     one million awaits of a resolved promise
spawn            4       8      20     start a task, then await it
```

Nothing leaks. Every case in `tests/leaks/` is flat at a few hundred bytes
whether it runs fifty thousand turns or a hundred thousand.

What is there to build on, by name:

- `coro.rs::split` turns `Term::Await` and `Term::Yield` into a park, a resume
  target and a dispatch switch. It decides the spill set from liveness and
  gives each spilled local a `FrameSlot`.
- `Term::Park` leaves a body without settling anything. `Term::Resume` and the
  landing pads are the unwinder from `NEXT-UNWIND.md`.
- `rc::Slots` says what every container slot holds, so a store releases what it
  replaces. Frames are ordinary counted objects and use it.
- `ts_spawn`, `ts_task_park`, `ts_await_value`, `ts_gen_new`, `ts_gen_next`,
  `ts_gen_value` and `ts_gen_yield` are the whole runtime surface. A promise
  and a generator each carry the counting operations for what they hold.
- `FnSig` carries `is_async`, `is_generator` and `yields`. `Ty::Promise` and
  `Ty::Gen` are the two suspended types.

What is missing splits cleanly in two. The first half is the rest of
JavaScript. The second half is what Rust, Swift and C++20 have and JavaScript
does not, and it is the half that decides whether this is a fast event loop or
a concurrency runtime.

## The one decision to make before writing anything

**Is there more than one thread?**

Everything today runs on one. There is a single ready queue, `pump_once` drains
it, and `Promise.all` and `Promise.race` drive a nested loop rather than
parking. That is node's model and it is a coherent answer.

It is not Rust's or Swift's. Those get their throughput from running tasks on
several cores, and every primitive below has a different shape depending on the
answer. A task group that cannot run its children in parallel is a scheduling
convenience; one that can is why the API exists.

The runtime already reserves for it. Every counted object uses Lean 4's
encoding, written at the top of `runtime.c`: a positive count is thread-local
and updated without atomics, a negative count is shared across threads and
updated atomically, and zero is persistent. The negative case is designed and
not implemented.

Decide this first and write the answer down. Stages 1 to 6 are worth doing
either way. Stage 7 only exists if the answer is yes, and if it is, stages 5
and 6 should be built knowing that.

## The decision: yes, there is more than one thread

Answered 2026-08-27. Stages 5 and 6 are built knowing their children run on
several cores, and stage 7 exists.

What that commits to, in the order the work needs it:

- The rc encoding's negative half stops being reserved. A shared object's count
  is updated atomically and the sign is the branch, exactly as `runtime.c`
  already documents. The positive path must stay a plain increment, or every
  single-threaded program pays for a facility it does not use.
- Which values are shared is computed, not annotated: a `Send`-shaped analysis
  over the same whole-program field graph section 3 of `NEXT.md` wants for its
  cycle check. A value that crosses a thread and is not shared is a compile
  error naming the value, because a data race is the one class of bug
  `--rc-check` cannot find and a runtime check would be too late.
- The bump allocator gets per-thread chunks and a per-thread free list.
- `pump_once` stops being re-entrant. `Promise.all` and `Promise.race` drive a
  nested loop today only because they can, and that goes before task groups
  land, not after.

Why this rather than node's model: a task group whose children cannot run in
parallel is a scheduling convenience, and the API only earns its shape when
they can. The cost is that `--rc-check`'s guarantee has to be extended rather
than assumed, which is why the sharing analysis is a compile error and not a
runtime trap.

Order of work is depth-first in priority order: each stage green under
`just ready`, with its example, `--rc-check`, and `--stats` flat, before the
next one starts.

## What has landed against this prompt

### Async generators, `yield*`, cancellation and structured concurrency

Stages one to three of the second round. `just ready` is green over all of it,
`benchmarks/micro/run.sh` still shows `await` at 14-15 and `spawn` at 3, and
`07_object_create` and `12_binary_trees` are still 0 ms.

**`async function*`.** `Ty::AsyncGen` is the second suspended type. The body is
the state machine `coro::split` already built, suspending at `await` as well as
at `yield`; what is new is that a step is a promise, because the value does not
exist when `next()` returns. So it needs a task underneath, and that task
outlives any one `next()`: `enter` grew a third way out, beside parking and
finishing. Requests queue, because `next()` may be called again before the last
has settled and running one state machine twice at once would interleave it
with itself.

`for await` over one is a step, an ordinary `await` and a test, so the enclosing
body parks and resumes exactly as it does anywhere else. `next()` is the
`{ value, done }` object built in a reaction on the step promise, which is the
`then` pattern with no source to compile from. Whether a step ended the body
rides in four bytes of padding `TsPromise` already had: a step that ends the
body settles fulfilled with no value and the step before it settles fulfilled
*with* one, and nothing else tells those apart.

**`yield*`.** A loop around the inner generator, over a generator, an async
generator, an array, a set, an iterator or a string. The prompt expected the
difference between that and a transfer of control to need writing down; it does
not, because a generator here has no `throw` or `return` method to pass through
and `return v` out of one is a compile error, so there is nothing a transfer
would carry that the loop drops. `return v` and `next(v)` now name the type
parameter of `Generator` they would need instead of failing generically.

**Cancellation.** `TsTask` carries an atomic flag, a reason and a parent, and
cancellation is cooperative and observed at suspension points. Three things
were not obvious going in:

- Where the check goes decides whether the throw is catchable. `ts_task_park`
  is a plain call in the park block with no unwind edge, so raising there walks
  past the frame's cleanups and out of `enter` into the event loop, which has
  no handler. It is observed in `ts_await_value` instead, which is the take
  block's terminator and already throws for a rejected promise, and
  `ts_task_park` queues a cancelled task rather than joining a waiter list it
  may never be woken from.
- The bookkeeping, not the check, is what costs. A million spawn-and-await
  pairs is 14 ms without the task tree and 16 ms with it, and the check itself
  does not show. So the tree is armed statically, by the same emitter call that
  hands over the `CancellationError` layout, which happens exactly where the
  program can reach cancellation at all. Arming it on the first
  `new AbortController()` instead would have left every task made before that
  call outside the tree, which is a wrong answer rather than a missing feature.
- Children are a tree, not a list. A flat list of live tasks is a scan per
  cancellation and a scan per teardown, which for a group of a thousand
  children is quadratic in the size of the group.

`AbortController` and `AbortSignal` are the surface and are exactly standard,
so `tests/conformance/cancellation.ts` matches node, bun and `tsc --strict`
line for line. Two deliberate decisions:

- `abort` requires its reason. Node's default is a `DOMException` reading
  "This operation was aborted" and bun's reads "The operation was aborted." --
  there is no default that agrees with both, and picking a third would diverge
  from each of them.
- `throwIfAborted()` does what it does everywhere, and additionally says that
  this signal governs the running task. From that call on the cancellation is
  observed at every suspension point rather than only where the program looks.
  It is opt-in, so a program that never calls it is unaffected, and a program
  that checks right after each `await` -- the idiom -- behaves identically on
  all three. `tests/divergent/cancellation.ts` is the case where they do
  differ, which is the feature.

**Structured concurrency.** `taskGroup<T>(async (group) => ...)` with
`group.spawn` and `group.collect`. The scope is a counted object; leaving it
waits whether by returning or by throwing, and an error in one child cancels
the rest at their next suspension point. A group's children are reparented onto
the group's own task when they are spawned, so they outlive the body that
started them and are still reachable when the scope is left: without that, a
child failing after the body had finished left its siblings running.

A deadlocked group exits 13, which is the answer `ts_await` already gives to
the same question. `tests/extensions/` is how a construct JavaScript does
not have is gated: each file is paired with a `.reference.ts` next to it, the
same program in plain TypeScript with the scope written out by hand, and
`just conformance` runs tsllvm on one and node on the other and requires the exit status
and the output to agree. So the semantics are pinned against a real engine
rather than against a golden file this repository wrote for itself.

### Five bugs found on the way, none of which the suite could see

- **An exception could not leave a coroutine through a `finally`.** A `try` with
  no `catch` ends its exceptional path in a `Resume`, which re-raises into
  whoever called the frame. For a coroutine resumed by the scheduler there is
  no such frame, so phase one of the unwind found no handler anywhere and
  reported the throw uncaught *before the `finally` had run at all*. It looked
  right whenever the promise had already settled, because the body was then
  still on the spawner's stack and the exception landed in *its* `catch`.
  `coro::seal` turns a coroutine's `Resume` into the rejection its catch-all
  already does, and `pad_catches` says the other half, which is that phase one
  has to be able to see it.
- **An `async` lambda crashed.** `async () => ...` was compiled as an ordinary
  lifted function returning the unwrapped type, so the caller read a promise
  out of a register holding a number. It is a coroutine now, with a frame
  carrying the environment in slot zero and a spawner under the name the caller
  reaches, which is `spawner_for` with one more argument.
- **A lambda could fall off the end of its body.** A named function is checked
  for returning on every path and a lambda was not, so a callback whose return
  type came from the hint rather than from its own body -- which is every
  callback -- reached the `unreachable` the builder emits there.
  `p.catch(() => {})` on a `Promise<number>` is the shape that gets there.
- **Two timers with the same deadline fired backwards, and every due timer
  fired before any task ran.** The timer list was a stack, so
  `setTimeout(f, 0); setTimeout(g, 0)` ran `g` first. And node drains the
  microtask queue between two timer callbacks, so a `setTimeout` that resolves
  a promise lets whoever awaited it run before the next callback; firing every
  due timer in one pass ran the second callback while the first one's
  continuation was still on the ready queue. The list is sorted on
  `(due_ms, seq)` now and the loop takes one timer at a time, tasks first.
- **`Promise.all` noticed a rejection late.** It waited on its inputs in index
  order, so a rejection was not seen until every input before it had settled,
  and a sibling that would have finished in the meantime did finish. The answer
  was the same and the side effects were not.

### A worker is a thread, and it is 127 times cheaper than node's

Landed 2026-09-04, and it is the first half of stage 7. `new Worker("./w.ts")`
names a file, the loader resolves it while it walks imports, the file's module
top level becomes a body of its own, and starting a worker is that body's
address handed to a `pthread`. There is no module resolution at run time, no
parse, no bytecode and no isolate, which is the whole of the gap:

| | node 26.8.1 | here | |
|-|------|------|-|
| spawn, first round trip and terminate | 17.9 ms | 0.141 ms | 127x |
| one message round trip | 4.9 us | 2.1 us | 2.3x |

Both from `tests/modules/worker`'s shape, 200 spawns and 20,000 message
pairs, on a machine whose load average was under two. The round trip is within
five per cent of a bare condvar handshake carrying a `long`, which is the
floor while a message is a handshake at all, so the message path itself costs
nothing measurable.

**What was built, and why each of it is the way it is.**

- **The arena and the loop are per thread.** `TsArena` is one thread-local
  struct holding the bump chunk and the segregated free lists, and `TsLoop` is
  thread-local beside it. Both had to be: a worker runs this program's own
  compiled code, so every `new` on the second thread goes through the same
  allocator and there is no lock in it. It costs 1.6% of
  `benchmarks/micro/await.ts`, 1,543 million cycles against 1,567 at twenty
  million awaits, on 1.2% *fewer* instructions. The cost is not the
  instructions, it is that a `%fs:`-prefixed load does not take the level-one
  cache's fast path, and `raw_alloc` does two or three of them.

  The tree as it stands is 1,611 million on that benchmark, which is 4.5% over
  where it started. The extra 2.8% is not work: it runs the same instructions
  as the step above to within a hundred out of eight billion, and disassembling
  the two binaries with the addresses stripped leaves a handful of `nop`s and
  the shared-buffer branch in a function this program never calls. It is where
  the hot loops landed once `worker.c`, `atomics.c` and the shared-buffer
  branches moved everything along, and the next unrelated change moves it
  again. Worth knowing before anyone bisects it.

  Every number here is `perf stat -e cycles` and not a stopwatch. Three
  worktrees share this machine: the cycle counts span seven million across
  three runs where the wall clock spans a fifth of the total, so on a loaded
  box the stopwatch cannot see a 2% change at all.
- **A thread that ends hands its arena to the next.** A chunk can never go
  back to the OS: a block moved across a port is freed by the thread that
  received it, and a block this thread allocated may still be alive elsewhere.
  So reuse is the only thing that can bound what a worker costs, and it bounds
  it at the peak number of threads alive at once rather than at the number
  ever started.
- **A message is a completion on the receiving loop**, through the
  `tsi_pool_post` a thread the pool does not own already used to reach one.
  `napi_call_threadsafe_function` has gone through it since the addon work, so
  this is the mechanism generalised rather than a second one. A message the
  parent sends before the worker has a loop waits on the worker under its own
  lock and is drained in order once it does, which is what makes
  `new Worker(f); w.postMessage(1)` mean what it reads as.
- **`MessagePort` and `Worker` are one struct.** Node has two objects because
  it has two heaps; one struct with a listener list at each end says the same
  thing and cannot get the pairing wrong. Its count is the one atomic count in
  the runtime, because both threads hold a reference; a type with its own dup
  and drop pair never reaches the generic path, so nothing else pays for it and
  the encoding's negative half is still unused.
- **`isMainThread` and `threadId` stopped being constants.** They are the two
  members a worker answers differently from the thread that started it, and a
  constant would have been wrong in exactly the file the feature exists for.

**Shared-nothing, computed rather than annotated.** A file nothing but
`new Worker` reaches has its module bindings emitted `thread_local(localexec)`,
so two workers running one file get two of everything it binds. A file an
`import` also reaches ran its top level at start-up, on the main thread, and
its bindings are one set of globals two threads would then be writing: that is
refused, by the binding's own name, because it is the data race `--rc-check`
cannot find and a runtime trap would be too late. A shared file with no module
binding at all is not refused, because its functions are code and running the
same instructions twice is not a race.

**A message is a `number`.** Anything else is a compile error naming the type.
That is the next item below rather than this one, and keeping it out is what
let the shape be proved without the whole-program sharing analysis being a
prerequisite.

**A worker's file is resolved node's way, twice over.** `new Worker("./w.ts")`
is relative to the working directory, which is node's documented rule; there
is no working directory when the program runs, so node's rule is applied where
the compiler is standing, and `tsllvm a/main.ts` and `node a/main.ts` from one
shell resolve one file. `new Worker(new URL("./w.ts", import.meta.url))` is
relative to the file, which is node's other rule and the spelling its own
documentation recommends. `tests/modules/worker` uses the second, which is
why it matches node and bun from any directory. Both spellings are read by one
function, `loader::worker_arg_of`, so the loader, the checker and the builder
cannot disagree about which one this is.

**A worker body is `is_worker`, not `is_entry`.** `is_entry` carries `main`'s
shape and `main`'s prologue: `argc`, an `i32` result, the wasm instantiations,
the addon registrations and the layouts the runtime is handed before the first
statement. All of that is the program's and happens once. Emitting a worker
under the same flag gave it `main`'s signature and a caller that passed no
arguments, which segfaulted on the second thread's first instruction. What the
two share is only that nothing in the module names them, so both are roots of
the dead-code walk.

### Shared memory, and the parallel map that answers whether it was worth it

Landed 2026-09-04 beside the worker. `SharedArrayBuffer` and `Atomics` are the
half of stage 7 that needs no sharing analysis at all: the bytes carry no
counted value, so nothing about the reference count changes, and what two
threads may do to them is what `Atomics` says.

**The measurement, on a machine whose load average was under two.** Eight
million doubles, twenty-four `Math.sqrt` steps each, eight threads.
`benchmarks/threads/run.sh` is the whole of it and every column prints the same
checksum, `sqrt` being correctly rounded everywhere:

| | tsllvm | bun 1.4.0 | node 26.8.1 | rust + rayon |
|-|------|------|------|------|
| serial | 322 ms | 328 | 332 | 158 |
| parallel, eight ways | 43 ms | 55 | 77 | 20 |
| speedup over its own serial | 7.5x | 6.0x | 4.3x | 7.9x |

Both of this compiler's columns moved afterwards, and neither move was a
threading change. The serial one is 162 ms once the bounds check comes off the
kernel's loop, and `tsllvm:parallel` is 21 ms against the worker program's 44.
The two sections below have each measurement; this table is what they are
measured against.

Two things are in that table and they pull opposite ways.

**The threading is as good as rayon's.** 7.5 of a possible 8 against rayon's
7.9, on a workload where the only thing crossing a port is a slot number and
the array is one `SharedArrayBuffer` nothing copies. Against the engines it is
1.3x bun and 1.8x node, and the gap is what a worker costs to start: node pays
17.9 ms for each of eight and this pays 0.14.

**The scalar loop is half Rust's speed, and that is not a threading result.**
Rust's serial pass is 158 ms against everyone else's 330 because LLVM
vectorises it: `vsqrtpd` over four lanes of the *outer* loop, with the inner
one unrolled per lane. Here the outer loop keeps a bounds check on the load and
on the store, and reloads the view's data pointer through the header every
iteration because a store might alias it, so the emitted body is `sqrtsd` and
a branch. Whatever fixes that is worth 2x on every typed-array loop in the
project and belongs in `OPTIMIZATIONS.md` rather than here; what it would do
to this table is take the parallel column to rayon's 20.

**What was decided about the shared buffer, and why.**

- **The same `TsBuffer` with one flag.** A `SharedArrayBuffer` is a run of
  malloc'd bytes and a counted header, which is what an `ArrayBuffer` already
  is. The flag decides three things: the count is atomic, both threads holding
  a reference; the views are not registered, because the bytes can never move
  and the list would be two threads appending to one array; and `resize` and
  `transfer` refuse.
- **Fixed length.** `growable` is the one way a shared buffer's bytes move,
  and a growing one with views on two threads is a list one thread walks while
  another appends. `grow` is declared and refused by name.
- **The rc encoding's negative half is still unused, deliberately.** It is what
  `rt.h` reserves for a shared count, and a flag says the same thing here for
  the same branch. What the flag keeps that the sign would take away is
  `--rc-check`'s invariant, which is that a negative count is a bug: with the
  sign carrying two meanings, an over-drop of a plain buffer would read as a
  shared one. The sign is for the *generic* path, which no type with its own
  dup and drop pair reaches.
- **`Atomics` dispatches while compiling.** Every member is `Custom`: the
  first argument's type says the width and the signedness, so the helper is
  told a constant and there is no run-time check. A `Float64Array` or a
  `Uint8ClampedArray` is a compile error naming the type where an engine
  raises a `TypeError` at the call.
- **`wait` and `notify` are a parking lot, not a futex.** A fixed table of
  buckets, each a mutex and a condition variable, with the address kept per
  waiter so a notify counts only its own. Two addresses in one bucket cost a
  spurious wake and a re-check, never a wrong count, and one implementation
  covers every platform rather than a futex here and a `__ulock_wait` there. It
  is the slow path by definition: a program waits only when it has nothing else
  to do.
- **`Atomics.store` answers what it was given, not what it wrote.** The
  specification's `ToIntegerOrInfinity` and no narrowing, so
  `Atomics.store(u16, 0, -1)` writes 65535 and answers -1, and storing
  `Infinity` writes 0 and answers `Infinity`. Both engines agree and this had
  to be read off them.
- **`workerData` carries the buffer, and it is the one value that crosses
  without being copied.** `new Worker(f, { workerData: sab })` is node's own
  idiom for handing a worker memory, and typing it `SharedArrayBuffer | null`
  rather than `any` means one type rather than a union nothing could narrow. A
  program passing anything else is refused where the option is written.
- **`ts_worker_start` takes its own reference.** The argument is an ordinary
  borrow at the call, so the parent releases its binding at what turns out to
  be its last use, and for a program that never names the buffer again that is
  `new Worker(...)` itself. Without the dup the worker read bytes the parent
  had already freed, and it read them straight away rather than eventually,
  which is the one mercy in it.

`tests/conformance/atomics.ts` pins the arithmetic on one thread, at every
width, against node and bun; `tests/modules/shared` is the same operations
with a second thread behind them; and `tests/modules/threadlocal` is the
claim the whole shape rests on, which is that two workers running one file get
their own copy of what it binds. Six answers out of two workers reading
1,3,6 twice rather than 1,3,6,10,15,21 once, and node and bun answer the same
six.

**Node-API needed nothing.** An addon called from a worker works, both halves
of it: `benchmarks/napi/addon.c`'s `add` synchronously and its `soon`, whose
work goes to a pool thread and whose completion has to come back to the
*worker's* loop rather than the main one. Three things already had it right and
this only confirmed them. `napi_create_threadsafe_function` calls
`tsi_loop_queue()` on the thread that creates it, so the queue it captures is
that thread's; `tsi_pool_submit` records `home` from the submitting loop's
queue, so a pool thread posts the completion where it came from; and
`tsi_pool_steal` refuses work whose `home` is not this loop, which is what stops
one loop running another's completion. All three were written for the addon
work and none of them assumed there was one loop.

### Three bugs a leaks example caught, and one it did not

`tests/leaks/workers.ts` starts a worker, speaks to it and stops it every
turn, and `live=` has to be the same at five hundred turns and at a thousand.
Writing it found all three of these and nothing else did.

**A worker's module globals needed a second entry point.** They are per thread,
and a thread ends while the process runs, so a global left holding a value is a
leak that grows with the number of workers started: 160 bytes a turn, which is
a view and the buffer under it. `main` never releases a module global and must
not, the process ending being what releases it, so this is a rule that belongs
to the worker rather than to the body. The first attempt cleared them at the
end of the worker's top level and segfaulted at once: a worker's body registers
listeners and returns, and the loop is what runs them, so the binding was freed
under the first callback that read it. `worker.N.end` is a body of its own and
`runtime/worker.c` calls it after the loop has drained.

**A delivery has to hold its own reference.** A listener list holds closures,
and a closure that captured the worker it is registered on holds a reference to
it, which is a cycle `worker_exited` breaks by freeing both lists. Freeing the
first one was the release that freed the worker, and the line freeing the
second walked a poisoned header. Only `--rc-check` saw it: an ordinary build
reads the freed bytes and finds a plausible null, so the program ran and the
gate was green. `deliver_to_parent` and `deliver_to_child` now take a reference
before the message gives its back.

**And one this did not catch.** `--sanitize` reports twelve leaked allocations
in `tests/conformance/stream_consumers.ts`, and the same compiler built
before any of this work reports them too, so it is not a thread. Narrowed, it
it is a node `Buffer` widened into a union, with no stream and nothing
asynchronous anywhere near it:

```ts
const b = Buffer.alloc(11);
const c: string | Uint8Array = b;   // leaks 67 bytes
```

Sixty-seven bytes a turn, growing. The same widening of a `new Uint8Array(11)`
is flat, and the two differ in the emitted IR by one instruction: the
`Uint8Array` gets an `or i64 %p, 2`, which is the member's tag, and the
`Buffer` gets nothing and goes into the cell as a bare pointer. Reading it back
masks the low three bits, finds zero, and zero is the tag reserved for the
values that are not there, so the sum's drop has no arm for it and releases
nothing.

`tagged_member_for` in `crates/tsllvm/src/build/expr.rs` is where it is decided, and the
comment above the arm that fires says this case cannot be done. It fires
because `Prim::U8B` is not `Prim::U8`: a `Buffer` is a `Uint8Array` by every
runtime measure and a surface of its own to the checker, `Ty::assignable_to`
has no `TypedArray` arm at all, and the checker accepted the assignment through
some other rule. `node:stream/consumers` is where it shows, node's own
signature for a chunk being `string | Uint8Array` and a file stream handing it
`Buffer`s.

Not fixed here, and deliberately: `tagged_member_for` decides every union in
the compiler, so it is its own change with its own gate rather than one tacked
onto this. No `tests/leaks/` case covers it, which is why nothing found it
before.

### Four names node has that this said it did not

Landed 2026-09-04. `MessageChannel`, `BroadcastChannel`, `w.threadName` and
`w.cpuUsage()` were each refused as a name `node:worker_threads` does not
export, which is a claim about node and is false. They are declared now, so
each reads as a gap here rather than as a lie about the surface.

The same for five events, and that one needed a mechanism. `Worker` has
`online`, `error` and `messageerror`, `MessagePort` has `messageerror` and
`close`, and an event with no row in `crates/tsllvm/src/api/event.rs` refuses with
"`Worker` has no `error` event", which is the same lie one rung down. An empty
`set` on an `Event` is that table's `Lower::Todo`: `abi-check` skips it, and
both the checker and the lowering refuse it as declared and not built. It has
to be a row rather than an absence because the two refusals read differently
and only one of them is true.

**`online` is built rather than declared**, and the ordering is the whole of
what there was to decide. The worker posts it from its own thread just before
its module body runs, through the queue a message goes through, so it cannot
arrive after an answer to a message sent before it. `tests/modules/online`
pins `online message:1 message:2 message:3 exit:1` against node and bun over
ten runs, and the case it pins is the one the parent writes:
`new Worker(f); w.postMessage(1)` on the next line, where the thread has not
reached its first statement and the message waits on the worker.

`error` is still declared and not built, and it is the item below rather than
this one: what it needs is an `Error` crossing a port.

### A `parMap` that answers to rayon, and the 2x that was not a thread

Landed 2026-09-04. `NEXT-CONCURRENCY`'s table said the parallel column was 43
ms against rayon's 20, and that the gap was not scheduling: the serial pass was
321 ms against Rust's 158 because LLVM vectorises theirs and not ours. Both
halves are closed and neither was a threading change.

| | before | after | rayon |
|-|--------|-------|-------|
| serial map, 8M doubles, 24 sqrt each | 321 ms | **162** | 158 |
| parallel, eight ways | 43 ms | **21** | 20 |

**The serial half was two branches.** `for (let i = 0; i < N; i++)` over a
`new Float64Array(N)` kept a bounds check on the read and a range test on the
store, because `bce.rs` wanted the loop test to name `data.length` and a
numeric kernel writes the length once and uses it. It is the same fact: a
view's length is its buffer's, the buffer is the view's own, and `resize` and
`transfer` both have to be spelled through `.buffer`. `OPTIMIZATIONS.md` 2a has
the rule and the measurement, and the store was the half that mattered, a
branch out of the loop body being enough on its own to stop the vectoriser.
The inner loop was already being unrolled before any of this.

**The parallel half is `tsllvm:parallel`**, which is item four of the brief and
is below.

What is left of that gap is a loop whose bounds are computed, which is what
every hand-written slice looks like:
`for (let i = from; i < to; i++)` with `to` a `Math.floor` of something. `to <=
n` is true and is not provable without knowing `slot < W`; one test outside the
loop settles it, and `LoopGuard` already splits a loop on exactly that shape
for the growth check. `OPTIMIZATIONS.md` says what it would need, which is that
the two copies disagree about the *type* of `data[i]` and the checker decides
that once.

### `tsllvm:parallel`: the closure is the thread entry point

Landed 2026-09-04, and it is item four of the second brief. `parMap`, `parFor`
and `parReduce` under this project's own prefix, node having nothing like them.

**Why it is not a library.** `benchmarks/threads/map.ts` is thirty lines to say
"map this array eight ways": a second file, `workerData` wiring, slot numbers
handed out by `postMessage`, and a message count to know when it is done. That
is a protocol the programmer implements each time, and no library written in
JavaScript can do better, because a library cannot compile the callback into
anything.

Four things do it, and no library in an engine could do any of them.

- **The callback is lifted into a thread entry point while compiling.**
  `lower::parallel` writes a kernel per call site, `ts.par.N`, whose loop calls
  the lifted lambda through `Callee::Lambda` -- a direct call to a known symbol
  with the environment read out of the closure. LLVM inlines it and vectorises
  the loop exactly as it does one written out: `benchmarks/threads/map_par.ts`
  has 24 `sqrtpd` in its kernel. An indirect call per element would have given
  up the whole point, and it is why a callback reached through a variable is
  refused rather than compiled.
- **The pool is persistent.** `runtime/parallel.c` starts one thread per
  hardware thread on the first call and parks them on a condition variable in
  between. `new Worker` is 0.14 ms, which is fine once and ruinous per call.
- **The split is static.** rayon splits recursively and pays a `join` per level
  because it cannot know the work is uniform; a `parMap` over a typed array is
  uniform by construction, so slice `k` of `W` is arithmetic and there is no
  deque, no stealing and no atomic per element. The dynamic alternative was not
  built, and the reason is the scaling below rather than an opinion.
- **The calling thread runs the last slice.** So a width of one needs no
  threads at all and every call saves a wake-up.

**The measurement, on a thirty-two thread machine with the load average under
three.** Eight million doubles, twenty-four `Math.sqrt` steps each:

| threads | 1 | 2 | 4 | 8 | 16 | 32 |
|-|-|-|-|-|-|-|
| `parMap` | 165 ms | 83 | 42 | 21 | 21 | 14 |

One thread is 165 against the serial loop's 162, so the abstraction is free.
Eight is 21 against rayon's 20 at the same width and against the worker
program's 44. The last two columns are why there is no cap on the pool's width:
sixteen was written here first, as the physical core count, and the machine's
other sixteen hardware threads are worth 1.4x on a workload that is arithmetic
and nothing else. `TSLLVM_PAR_THREADS` is rayon's `RAYON_NUM_THREADS` under
this project's own name, and `benchmarks/threads/run.sh` pins both to eight so
the comparison is one.

**What a body may touch is read off the body, and that is the `Send` question
made small.** The brief expected the environment layout to be enough, and it is
not: a top-level binding a function body reads is a *module global* rather than
a capture, so `lam.captures` is empty for the shape every kernel actually has.
`parFor(0, n, (i) => { out[i] = src[i]! * 2 })` over two `const` arrays
captures nothing at all and reaches both through `@g.out` and `@g.src`.

So the check is two halves. `sendable` reads the closure's captures, and
`thread_safe` walks the lifted body's MIR. Five things are refused by name.

- **Assigning a module binding.** Several threads writing eight bytes with no
  atomic anywhere near them.
- **Reading a counted one.** Using the value takes a reference, and the
  positive count path is a plain increment by design.
- **Calling out of the body.** The walk stops at the call, and the callee may
  do either of the first two. Following the call graph is what would relax it.
- **Anything that can throw**, `new Error` included. An exception raised on a
  pool thread has no handler above it, so it walks out of the thread rather
  than out of the `parMap`.
- **An `async` or generator body.** It parks into an event loop a pool thread
  deliberately does not have.

Reading a module global is allowed and is a plain load. Allocating on a pool
thread is allowed and needs nothing: the bump arena is per thread already, and
`par_thread` adopts a finished worker's the way a worker does.

**`parReduce` is rayon's `reduce` and not JavaScript's**, and the name says so
on purpose. The slices are folded independently and their partials folded
afterwards, so the step has to be associative and `init` has to be its
identity. That is also the mechanism: the partials are a `Float64Array` of `W`
seeded with `init`, slice `k` reads `dst[k]` and writes it back, and a slice
that never ran leaves an identity that folds to nothing.

**No `Flag::LOOP` on anything in `parallel.c`, and it is its own unit for
that.** A call returns with every slice finished, so a program that writes
`parMap` must not gain an event loop it would otherwise not have. It is the
same reason `napi_async.c` is separate, and it is why a pool thread must never
reach `cur_loop()`.

**One kernel signature serves all three**, which is what keeps the runtime to
one helper:

```
void ts.par.N(ptr closure, ptr src, ptr dst, i64 from, i64 to, i64 slot, i64 base)
```

`parFor` leaves the arrays null and carries its range's start in `base`. Both
array slots stay pointer-shaped even when unused, which cost an afternoon:
typing them `number` for `parFor` put them in the floating-point registers and
every argument after them was read out of the wrong place, so the body silently
never ran.

### `--tsan`, and the three races it found on its first run

Landed 2026-09-04, and it is item eight of the second brief. "A data race is a
compile error" holds only while the analysis is complete, and a thread
sanitiser build is how that claim stops being an assertion.

The brief expected a suppression list. There is none, and there should not be:
every report was a bug and all three are fixed.

- **`worker_dup` and `worker_release` read the count plainly** to test whether
  it is persistent, beside the atomic writes that are the whole reason
  `TsWorker`'s count is atomic. A `TsWorker` is never persistent, so the answer
  was always the same and the race was harmless, and it was still a race.
- **`ts_buffer_dup` and `ts_buffer_drop` did the same**, and the fix moved the
  `shared` test in front of the persistent one: `shared` is written once before
  the buffer can reach a second thread, so reading *it* plainly is safe, and
  asking which kind of buffer this is first is what lets the count be read the
  way it is written.
- **`tsi_loop_queue` wrote `pool.wake` on every call**, with the same address
  every time, while a worker and a pool thread were reading it. Testing before
  writing turns every call after the first into a read, and the one write there
  is happens before the queue reaches another thread.

**And one bug in `tsllvm:parallel` itself, which is what the tool is for.** A
`parFor` whose output array was a `const` inside a function captured it, and a
capture is *owned*: the body binds it to a local, which takes a reference, so
every slice ran `ts_array_dup` on the same header at once. A module binding is
not that, the body reading it where it stands, which is why
`tests/extensions/parallel.ts` was clean and a body one scope down was not.
The first answer was to refuse a counted capture by name, and it was too
narrow: a captured *parameter* lives in a heap cell whether the body writes it
or not, so `parFor(0, n, (i) => { out[i] = f * i })` inside a function was
refused for `f` as well as for `out`.

So the environment is borrowed instead. `Body::env_borrowed` and
`rc::mark_env_borrows` are the whole of it, and they are `mark_global_borrows`
one rung over: there a module binding holds its value for the whole run, here
the closure holds the environment for the whole call. What makes that true is
the lowering's rather than the counting pass's, which is why it is a flag and
not the default: the callback is written at the call, so the closure has
exactly one use, the lowering holds it across `ts_par_run`, and nothing the
body can reach names it. JavaScript lets an ordinary function drop the last
reference to itself while it is running, and none of that would hold for one.

A cell is in the group where `mark_global_borrows` leaves it out, and that
rests on the other half: `thread_safe` refuses a body that *writes* through
one, a slice writing a shared cell being the race this is all about. What is
left is the read.

`capturable` is now the same question as `crossable` again, and a body may
capture what it may read.

`just tsan` finds its files by what they import rather than by a list, so a
threaded example added later is covered without anyone remembering, and it is
in `ready`. `--tsan` and `--sanitize` cannot both be on: address and thread
each map the whole address space to a shadow of their own.

### `join` and `scope`, and the deque under them

Landed 2026-09-04. `parMap`, `parFor` and `parReduce` are one flat range
divided once, which is what a static split can do and is not what a parallel
runtime is for. `join(a, b)` and `scope((s) => ...)` are the other half: the
work is decided as the program runs, and what balances it is that an idle
thread takes work off a busy one's deque.

| | 1 thread | 2 | 4 | 8 | 16 | 32 | rayon at 8 |
|-|-|-|-|-|-|-|-|
| recursive fork-join sum, 4M elements | 48 ms | 24 | 13 | 6 | 5 | 5 | **6** |

Level with rayon on its own primitive, and near-linear to eight.
`benchmarks/threads/fork_join.ts` is the program and `run.sh` builds rayon's
identical tree beside it.

**The deque is `join`'s and not the other way round.** A task lives on the
stack of whoever pushed it, so a `join` allocates nothing at all. The owner
pushes and pops at one end and a thief takes at the other. And the thread
waiting for a stolen task **steals on its behalf** rather than sleeping, which
is what stops a nest of joins needing a thread per level.

The lock is a plain mutex and that is a measurement rather than a concession.
An uncontended `pthread_mutex_lock` is 13 nanoseconds here against a `join`'s
96, so a Chase-Lev deque would take three round trips of 39 down to about 6 and
is the thing to reach for once `join` is cheap enough for it to show.

**A `join` tree is deterministic and a `parReduce` is not**, and both are
rayon's properties rather than this compiler's. The tree's shape is the
program's, so the answer is bit-identical at one thread and at thirty-two;
`benchmarks/threads/fork_join.ts` and `tests/extensions/parallel.ts` are
both checked that way. A `parReduce`'s partials are one per slice, so its
answer follows the pool's width. Neither is the left fold a `for` writes,
summing in a different order being what a parallel reduction is.

**A `spawn`'s closure needs a reference and a `join`'s does not**, which cost a
wrong answer to find. `join` holds both closures across the call, so neither
can go while a thief has one. `spawn` returns before its task runs, so the
release pass frees the closure at what looks like its last use and the task
runs through a pointer the allocator has handed out again: two of eight
elements came back zero. The scope takes a reference of its own and gives it
back when the task is done.

**What a parallel body may touch is checked over the call graph now**, which is
what made `join` usable at all. It was read off the body alone and stopped at
every call, so a recursive `join` -- the shape the whole fork-join half exists
for -- could not be written. `Builder::check_parallel` runs once every body in
the program is built, which is where a call into one can be followed;
`ParBody` is what the call site records. The five refusals are unchanged and
they now name the function they were reached through.

`ts_par_join` and its four neighbours are allowed inside a parallel body even
though `ts_par_join` unwinds. It unwinds because the bodies it runs may, and
those bodies are roots of the same walk in their own right.

### The folds, the filter, and what the pool is told

Landed 2026-09-04. Eight members whose step this compiler supplies rather than
the program: `parSum`, `parMin`, `parMax`, `parCount`, `parAny`, `parAll`,
`parFindIndex` and `parFilter`. Each is `parReduce` with the step and the
identity built in, so its kernel is arithmetic with no call per element and no
environment to read.

Four decisions in them are worth keeping.

**Three stop early and four cannot.** `parAny` is done at its first hit and
`parAll` at its first miss, and neither answer says which slice got there, so
stopping changes nothing a program can see. `parFindIndex` stops too, which is
subtler: a slice walks its range upwards, so nothing after its first hit could
be lower, and the caller takes the least over the slices. That keeps
`rayon::find_first`'s answer at `find_any`'s price. `parSum` and `parCount`
have to see everything.

**A NaN wins a `parMin`**, which `a < x ? a : x` does not give: every
comparison with a NaN is false, so that one answers whichever side the NaN is
not on. Testing the incoming value alone was not enough either, the accumulator
being where a NaN lands; a NaN five thousand elements in came back as the
ordinary minimum. Both sides are tested now and it agrees with `Math.min`.

**`parFilter` is two passes because the order is.** A slice cannot know where
its own output begins until every slice before it has counted, so the first
pass counts, the caller turns the counts into offsets, and the second writes
each run at its own offset. rayon's `filter().collect()` is the same two passes
for the same reason. Nothing is written twice and no two slices write one
element, so the second pass needs no lock and no atomic.

**One data-parallel job is in flight at a time.** `par_job` is a pointer to the
caller's stack and the generation counter is one number, so a second thread
publishing while the first waits would leave both waiting on the wrong job. Two
`node:worker_threads` workers each writing `parMap` is the shape that reaches
it. A nested call does not: `par_inside` runs that one where it stands.

### The reference count encoding's negative half, in use at last

Landed 2026-09-04. `rt.h` has described Lean 4's encoding since the runtime was
written and only ever used two thirds of it: positive for a thread-local count,
zero for persistent, and the negative half reserved. It is what a counted value
several threads touch needs, and until now the answer was to refuse the
program.

**It costs nothing, and the shape of the test is why.** The fast path was
`if (rc == 0) return; rc++`. It is now `if (rc <= 0) <slow>; rc++`, which is
the same single comparison: the extra case rides inside the test that was
already there. `benchmarks/run.sh` and `benchmarks/micro/run.sh` did not move a
line.

**Which access is atomic and which is not is load-bearing.** The *read* is a
relaxed atomic, because it races with another thread's atomic write to a value
that has been shared, and `--tsan` reported exactly that four times on the
first program to share anything. The thread-local *write* stays plain, and that
is deliberate: two threads incrementing a thread-local count lose an update,
and making that store atomic too would have removed the report without removing
the bug. A relaxed atomic increment from two threads is a lost update no
sanitiser calls a race.

**The persistent test comes before the kind check**, which cost fourteen
programs to relearn. A value the emitter wrote into read-only memory carries a
count of zero and a kind of its own, so asking about the kind first refused
every one of them. The poisoned-block case the reordering was meant to catch is
caught anyway: `--rc-check` fills a freed block with 0xDD, which is not zero.

**Sharing is one way and belongs to the call site.** `lower::parallel` emits
`ts_share_str` or `ts_share_array` for each counted module binding the body
reads, before the pool is woken. From inside the body it would be the slices
racing to write the same word, and there is no route back: a value several
threads have held cannot be proved into one thread's hands again.

**A string array's elements are reached through `eops->any` and not through
`eops->child`.** The collector never follows a string, a string having no way
to reach itself, so `ts_elem_str` is `TS_CHILD_NONE` and the walk that read it
shared the array and skipped every element in it. `--tsan` found that too.

What this unlocks is a parallel body reading counted data: `parFor(0, n, (i)
=> { lens[i] = words[i % 4]!.length })` over a `string[]`. `parMap` over one
followed, and it is the section below.

### A throw out of a parallel body, and the first value to cross that is not a number

Landed 2026-09-04, and it is item one of the third brief. `parFor(0, n, (i) =>
{ out[i] = names[i]!.length })` did not compile, because `!` on an element is
`ts_null_assert`, which can throw, and a body that could throw was refused
whole. The refusal was honest and it made a great many ordinary bodies
uncompilable.

**The propagation is a landing pad per kernel and per thunk.** The compiler
already had the machinery, `Builder::unwind` being what a `try` uses, so what
changed is that the call to the lifted lambda goes through `call_with` rather
than out as an rvalue: it gets an unwind edge, the pad calls `ts_par_caught`,
and the slice returns. `ts_par_run`, `ts_par_join` and `ts_par_scope_close`
raise it again on the thread that started the call, once every slice is in.

**The error crosses as a move and needs no atomic count.** One thread makes it,
nobody else touches it, and the join is a happens-before: the mutex
`par_dispatch` waits on for a slice, and the release and acquire on
`TsParTask::state` for a task. That is the first value to cross a thread
boundary here that is not a number, and it is the shape the port half wants
too.

**`tsi_exc` and `tsi_exc_ops` are per thread now**, and that is not a detail of
this feature but the bug under it. A raise writes both before it looks for a
handler and the handler reads them back, so two threads raising at once left
one of them reading the other's value. Workers had that already; a `parMap`
whose body throws makes it ordinary rather than exotic, because every slice
that reaches the same element throws at the same instant.

**Which error a call raises is the program's and not the schedule's**, which is
the whole of what pairs it with a reference at all. A slice walks its range
upwards and the slices divide the range in order, so the lowest slice holding
an error holds the element a serial loop would have stopped at: `publish_err`
keeps the lowest slot rather than the first to arrive. `join` raises its left
half's, which is what running the two in order would have done, and a scope its
earliest-spawned task's. `tests/extensions/parallel_throw.ts` is byte
identical to a reference under node over twelve runs at one, two, eight and
thirty-two threads.

**A half that throws does not stop the other one, and it cannot.** By the time
the calling thread knows, a thief may already be running the other half, and
the task lives on the frame's stack, so returning before it is done is a use
after free rather than an early exit. Both halves run and the left one's error
is the one raised.

**`thread_safe` no longer refuses an unwinding helper**, which was the fifth of
the five refusals and is now none of them. The four that remain are the ones a
pad cannot help with: assigning a module binding, reading a counted one,
writing through a captured cell, and a call this walk cannot follow. What that
opens up is wider than the motivating case: `readFileSync` in a body compiles
now, a blocking syscall on a pool thread needing no event loop, and `LOOP` is
still what says which helpers do.

**And a leak underneath it, which the same pad fixed.** A `scope` whose *body*
threw never reached the close: the lowering emits it on the way out and an
exception takes a different way, so `ts_par_scope_drop` freed the task table
without waiting for the tasks or giving back the reference each holds on its
closure. `scope_drain` is both ways out of a scope now, and it saves and
restores `tsi_exc` across itself because a task it runs may raise one of its
own over the exception already in flight. Measured on
`tests/leaks/parallel.ts`, which grew a turn that does exactly that: 48
bytes a turn before, `live=90600` at five hundred turns against `114600` at a
thousand, and flat at `66600` after.

Nothing measurable was paid for it, and the kernel is the proof rather than a
stopwatch. The lifted lambda is `nounwind` where it cannot throw, so LLVM turns
the `invoke` back into a call and deletes the pad: `benchmarks/threads/map_par.ts`
still has its 24 `sqrtpd`, which an `invoke` in the loop would have cost
outright. `map_par.ts` is 21 ms either side of the change and `fork_join.ts` 6,
interleaved and taking the minimum of ten at eight threads, with the same
checksum and the same 24 vector roots in the kernel.

Count that at `--release` and nowhere else. A plain `tsllvm build` is `-O1`,
where the same kernel has one `sqrtsd` and the whole program runs 2x slower;
half an hour went into reading that as a regression.

**One benchmark did move, and it is the price of the thread-local.**
`benchmarks/micro/throws.ts` is 268.4M instructions against 314.4M, 35.3M
cycles against 39.8M: 17% and 13%, and 23 instructions on each of its two
million throws. `awaitthrow.ts` did not move a single instruction, and nothing
in `benchmarks/suite/` can: not one of its seventeen programs writes a `throw`
or a `catch`, so none of them reaches either global.

What was lost is a constant fold rather than an access. The fast throw path
stores the value and its operations and branches to a pad in the same frame,
and while those two were plain globals LLVM forwarded the *constant* operations
into `ts_current_exc_unknown`'s load and folded its whole seven-arm switch and
the described box under it away. It will not forward through a thread-local, so
the switch, the `desc` load and the tag are all back at run time. The TLS model
is not the cause and is not the cure: `initialexec` and `localexec` both emit
the same 314,376,3xx instructions, and the access itself is already one `%fs:`
move.

Getting it back means specialising the fast path's continuation, because the
pad is reached both ways: every call inside the `try` unwinds to it too, so the
operations are only constant on one of its edges. A duplicated pad for the fast
edge is what would fold again, and it is an emitter change of its own rather
than part of this one.

### A thread's name, and what keeps a loop up

Landed 2026-09-04, and it is the first two of item five's list. Twenty-six of
`node:worker_threads` were declared and not built; five of them are built now.

**`new Worker(f, { name })` names the thread and both ends read it back.**
`threadName` inside and `w.threadName` outside, which is node's own shape and
was two `Todo`s and an option refused in an error message. The name is the
parent's string *shared* rather than copied, for the reason a message that is
one is: a string here is immutable. It is also the name the operating system
knows the thread by, through the same `prctl` the pool's threads use and for
the same reason: `_GNU_SOURCE` is off, so the name is set from inside.

**`ref` and `unref` are two different mechanisms under one pair of names, and
the difference is the whole of what makes them right.** A worker holds its
parent's loop from `new Worker` until it exits, so `w.unref()` is that one hold
given back and `w.ref()` is it taken again. A *port* holds its own loop for as
long as it has a `message` listener, which is what stops a worker whose whole
body is `parentPort.on("message", ...)` running out of work before the first
message arrives. So `port.unref()` is an **override** rather than a hold given
back: without the flag a listener registered after it would take the hold
again, which is neither what the program wrote nor what node does.

Both are the shape a program can see. `tests/modules/named/main.ts` exits 0
where the same program without the `unref` waits for a message nobody is going
to send, and node does both.

### `parSort`, and the merge that had to be parallel too

Landed 2026-09-04, and it is item four of the third brief. rayon has `par_sort`
and this had neither it nor anything like it.

The shape is `join`'s and the recursion is `fork_join.ts`'s, exactly as the
brief said, and the merge is the only new code. What the brief did not say is
that the merge has to be parallel as well, and that is most of the answer.

| threads | 1 | 2 | 4 | 8 | 16 | 32 | serial | rayon at 8 |
|-|-|-|-|-|-|-|-|-|
| 8M doubles | 599 ms | 302 | 154 | **83** | 49 | 35 | 633 | **65** |

One thread is 599 against the sequential sort's 633, so the merge sort itself
is no worse than what it replaces, and eight is 7.2x that. Near-linear all the
way to thirty-two, which a sort bounded by memory has no right to be and is
what the parallel merge bought.

**Three things moved it, and the last is the one worth remembering.**

*The leaf stopped calling `qsort`.* A comparator behind a function pointer is
an indirect call per comparison and that is most of what sorting doubles costs.
`tsi_sort_f64` is a bottom-up merge with runs of thirty-two built by insertion
and the comparison inlined at every step, and it took the *sequential* sort
from 981 ms to 636 -- past node's 655 and within reach of bun's 451. `sort()`
on a typed array goes through it too, which is the same fix for free.

*A `Float64Array` is sorted where it stands.* Every other width is lifted to a
double, and the lift is a loop per width rather than `tsi_prim_load` per
element: that one switches on the width inside the loop, which over eight
million elements is the sort's own cost again.

*The merge is split the way rayon's is,* and this is what took 137 ms to 82.
The merge at the top of the tree touches every element, and a plain parallel
merge sort does it on one thread: the top merge, then two of half the size,
then four, is half the data again however many threads are running. So a merge
worth splitting halves the longer run, binary-searches that element in the
other, and the two pieces either side merge into disjoint ranges of the output.
Which bound the search uses is what keeps the order stable, and nothing here
can see the difference: `tsi_num_order` answers zero only for the same value.

**The leaf size hardly matters and the split threshold does not either.** 4096
against 262144 is 134 ms against 139, and the merge cutoff across sixteen times
its range is two milliseconds. What the sort is bounded by is the memory the
merges move, which is the same at every leaf size.

`parSort` answers what a sequential sort answers, at every width and every
shape: `sortcheck` runs eighteen sizes across all three cutoffs by four shapes,
at one, two, three, eight and thirty-two threads, against `sort()` itself.

**The split control beside it is `minLen` and only `minLen`.** rayon has
`with_min_len` and `with_max_len`; the first is what the pool's own
`TS_PAR_MIN` was a hardcoded 4096 of, and the four members that take a body
take it as an option read at the call the way `configure`'s are. `maxLen` is
refused by name: the split here is static, so a slice is the range divided by
the pool's width and there is nothing left to bound above. An option that
quietly did nothing would be worse than one that says so.

The minimum decides two things and they are the same thing twice: whether to
wake the pool at all, and how many ways to divide once woken. `parFilter`
passes the same one to both of its passes, which is what keeps the offsets its
first pass wrote true of its second.

### `parMap` over a `string[]`, and the hint that made it spellable

Landed 2026-09-04, and it is item three of the third brief. `parFor` could read
a shared string and `parMap` could not answer one: every data-parallel call
wanted a typed array, and `width_of` refused anything else by name.

**The kernel is the only new code, and it is `kernel` with the two conversions
taken out.** A typed array's element is a width, so the kernel reads it, widens
it to a double, calls the body and narrows the answer back. A counted array's
element is a pointer, so the kernel reads it, calls the body and stores the
answer, and the counting either side is the reference-counting pass's rather
than written here: the dup on the element it reads and the release of what it
overwrites are what that pass already emits for `xs[i]`.

Two things make it sound and both were already built. The array is handed to
the threads before the pool is woken, exactly as a counted module binding a
body reads is, so every dup and drop of an element is atomic from then on;
`ts_share_array` walks the elements, which is what a `string[]` needs and what
`--tsan` found missing the first time. And the output is fresh with a zeroed
payload, so each slice writes its own range and the store into a slot releases
nothing.

A body that answers one of its *own inputs* hands a shared string straight back
out, which is the case the atomic half exists for. A body that builds one makes
it on a pool thread and the calling thread releases it, which is the same move
an error out of a parallel body makes and needs no count either thread can
touch.

**What it cost was a hint, and that is a new thing in the table.** A member's
parameters are `(self.params)(recv)`, which is enough for a method on a
container and not for a module function whose callback follows an *argument*.
`parMap`'s declared `(number) => number` is the only thing an unannotated
lambda could infer from, and it is wrong for every array that is not a typed
one. `params_from` is `ret_from` for the parameters, handed the arguments typed
so far, and a `hint` clause in `members!` is how a line names one. It decides
nothing but what the body infers; `map_ty` still validates the call, which is
what keeps it from growing into a signature language.

`tests/extensions/parallel.ts` is byte identical to its reference over eight
runs at one, two, eight and thirty-two threads, and `tests/leaks/parallel.ts`
grew two turns of it and stayed flat at `live=66600`.

### What crosses a port, typed, and the string that does

Landed 2026-09-04, and it is item two of the third brief. `postMessage` took a
`number` and every other type was a compile error naming it. It takes what the
port carries now, and a `string` is the first counted value to cross one.

**The pair is in the type, and that is forced rather than chosen.** A member's
signature is `(self.params)(recv)`, a function of its receiver and of nothing
else, so `postMessage`'s parameter can only depend on the receiver.
`Ty::Worker(To, From)` and `Ty::MessagePort(To, From)` hold what this end sends
and what its `message` listener is handed, and the port's is the worker's
swapped. `Worker<In, Out>` was the obvious alternative and is `TS2558` under
`tsc --strict`, which every example here also has to pass; that was measured
rather than assumed, and so was node's own `postMessage(value: any)` accepting
an inferred type at both ends with no annotation change.

Carrying the pair takes both out of `ty::BUILTINS`, which used to answer their
surface, their counting pair and their element operations. Each of those is a
line of its own now, and `Ty::is_ptr` read that table too: six other types that
carry a type were already missing from it, so `AsyncLocalStorage<string> | null`
and `Channel<Msg> | null` laid the optional out as a boxed double and stored a
pointer into it. That is IR that does not verify, which is the good case.

**What fills the pair is syntax, so there is no fixpoint.**
`crates/tsllvm/src/infer/ports.rs` reads the annotation on the `message` listener at each
end: `parentPort.on("message", (m: T))` in the worker's own file says what the
parent sends, and `w.on("message", (m: T))` where the program wrote
`new Worker` says what comes back. Both are annotations rather than inferred
types, so the pass slots in where every file's declarations are already
collected and before the first body is typed. That ordering is the whole point:
the parent's `postMessage` is checked against a parameter declared in a file
the parent never reads, which is the one thing here only whole-program
compilation can do.

The two argument types are the other half of the brief's four constraints and
are not read, which matters less than it looks. A pair is filled whenever
*either* end annotates a listener, so a parent that only sends is typed by the
worker's `parentPort.on("message", ...)` and a worker that only sends is typed
by the parent's `w.on("message", ...)`. What is left over is a message nobody
listens for, where the pair stays the `number` each way it started as and the
send reads as an ordinary type error at the line that wrote it.

Reading the arguments needs a second checking round, which `analyze` has a
precedent for in `boxed`. What it would buy is a better message for that one
case, and what it would cost is that an object literal at a `postMessage` is
typed before the pair is known: the layout it interns would be settled without
the annotation the other end wrote.

**A string is shared, not moved and not copied.** Node structured-clones every
message, so a copy is the semantics; a move needs the sender proved not to keep
the value. Neither is necessary here, because a string is *immutable*: the
second one a clone would have made is one no program can tell from this.
`ts_share_str` at the send moves its count into the reference-count encoding's
negative half and every dup and drop of it from either thread is atomic from
then on, which is the same mechanism `tsllvm:parallel` already uses for a
counted module binding a body reads. Sharing is one way and belongs at the
send, because the receiving thread cannot be the one to publish it.

The message owns a reference and the delivery gives it back, the listener
borrowing it exactly as every other emitter's pointer argument is borrowed.
`tests/leaks/strports.ts` is flat at `live=344` at two hundred turns and at
four hundred, `just tsan` reports nothing on it, and
`tests/modules/ports/main.ts` is byte identical to node over five runs.

**Everything else is still a compile error, and it names the annotation.** An
array or an object would have to be copied through a function the emitter does
not write. So `parentPort.on("message", (m: Job))` is refused where `Job` is
written rather than where a `postMessage` sends one: the annotation is what
decided it, and a program may write one and never send anything. The type is
recorded anyway so the listener still checks against it, two errors for one
mistake being worse than one.

### An object crosses a port, and the memo that makes it a clone

Landed 2026-09-05, and it is item one of the fourth brief. A `number` crossed
as a word and a `string` by being *shared*; everything else was a compile
error naming the annotation, which stopped a real program at its first send.

**The copy is node's own semantics rather than a concession.** `postMessage`
structured-clones, so a sender that keeps its value has to see an unchanged
one, and a *move* where the sender provably does not keep it is the
optimisation over that rather than the way in. What the copy needs is a
function per layout, and the emitter is the side that can write one: it is the
fields and their types, which is the walk `layout_drop_body` already writes for
a release. `Const::CloneOf(Ty)` is how the MIR names one, exactly as
`Const::ElemOps(Ty)` names a counting pair, and `runtime/clone.c` holds the
part no layout decides.

**That part is the memo, and it is what separates a structured clone from a
deep copy.** Two fields holding one object clone to two fields holding one
copy, so `c.a === c.b` answers what node answers; an object that reaches itself
terminates rather than recursing until the stack runs out. It is a hash table
of source pointer to copy, sixteen entries inline, and it is always used rather
than being switched on where aliasing looks possible: a message costs
microseconds by the time it crosses a thread, and the alternative is a rule
about when identity is observable that would have to be right every time.

**`structuredClone` is the same walk under its own name**, which is the whole
of why it is one line in `crates/tsllvm/src/api/globals.rs` and no second path. A value that
may cross a port is a value it can copy and one that may not is one it cannot;
two answers to that question is how the two would drift.

**What crosses, and why each is what it is.** A record, a tuple and an array of
those are copied. A typed array that owns its payload is bytes, so a copy of
one is the `memcpy` an uncounted array already was, and an `ArrayBuffer` is the
same; one that *views* a buffer is not, which this said it was and which the
section below corrects. A `Map`, a `Set` and a `Record` are copied key by key,
the key and the value each naming a walk or naming none, since a number is its
own word. A `SharedArrayBuffer` is *not* copied: its bytes are what both
threads are meant to read and its count is atomic for exactly that, so it
crosses the way a string does.

A class instance was refused, and the section below reverses that: node's clone
drops the prototype, so one arrives at the other end as a plain object and
`instanceof` answers false there, and copying into the class the type names is
faster and answers differently. It is filed as a divergence now rather than as
a refusal.

`tests/modules/objports/` is byte identical to node over ten runs and
`tests/leaks/objports.ts` is flat at `live=312` at two hundred turns and at
four hundred.

### `parMap` over anything the threads can be handed

Landed 2026-09-05, and it is items four and five of the fourth brief. Every
data-parallel call wanted a typed array, with `parMap` over a `string[]` the
one exception, so a program written with records hit a refusal at its first
call.

**The share walk is the emitter's now, and it is the clone's mirror.**
`ts_share_array` reaches an array's elements through the same `eops` the cycle
collector's traversal uses, which is exact as far as a string and blind past
one: an array of records has to share every string and every array those
records hold. So `Const::ShareOf(Ty)` names a function per layout beside
`Const::CloneOf(Ty)`, and the two differ in what happens at each node and in
nothing else.

**The mark is the count itself, which is why this one needs no memo.** Sharing
is one way and never undone, so a count already in the negative half says the
walk under it is done: a value that reaches itself stops on its second visit
and a value two fields hold is shared once. `ts_share_mark` and
`ts_share_head` are that test, two spellings because the count lives before the
pointer for a value the compiler laid out and as the first field for one the
runtime did.

**What the kernels read an array through is one type.** `Elems` is either a
width or an element the array holds as it is, and the load, the store and the
two conversions between them are the only thing the two differ by; everything
above that is the same loop. That is what took `parMap`, `parFor`, `parFilter`,
`parReduce` and the four predicates over counted arrays in one change rather
than seven.

**What a `parMap` answers follows the body rather than the array.** A typed
array cannot do that, its output being the same width, so the rule and the hint
beside it are new. `map_ty` reads the callback's return type, and `map_params`
hands an unannotated lambda `Never` for its result, which is how `map` on an
array already says "the body decides".

**A hint is only read where a rule is**, which is not obvious and cost an hour.
A member with no `from` rule checks its arguments against what the table
declared, and what the table can declare for a callback over an array is
`(number) => boolean`. So `parCount`, `parAny`, `parAll` and `parFindIndex`
have rules whose *result* is a constant: the rule is there for the parameters.

**A counted fold's partials are an array of the element type.** A
`Float64Array` of `W` cannot hold a string, so `parReduce(words, "", (a, b) =>
a + b)` needs one seeded with the identity and handed to the threads before
they wake, the seed being a value they will release. Which answer it gives is
the program's rather than the schedule's, for the reason a thrown error is: the
slices divide the range in order and the partials are folded in slot order.

**A class is a layout like any other, with one condition.** The walk is written
from the fields the *static* type declares, so a value that may be a subclass
has fields it would not reach. A hierarchy is refused for that rather than
walked to the wrong depth. A table and a buffer are refused for a different
reason: `ts_map_dup` reads its count as a plain one and `--rc-check` refuses a
negative outright, and a buffer's sharing is its own flag rather than the sign.

**And a bug older than any of it.** `str_free` released a rope's children with a
plain decrement, so a shared string under a rope read -2 as "one left" and was
freed while two threads still held it. It never showed because the only shared
string a program could reach was an element of a `parMap`'s array, which is
short and so is flattened where it is built; `parReduce(words, "", (a, b) => a
+ b)` builds a rope whose right child is one. Releasing through `tsi_rc_release`
instead costs nothing measurable: `benchmarks/suite/08_string_concat.ts` is
4,324,70x instructions either side, interleaved over six runs.

`tests/extensions/parobjects.ts` is byte identical to its reference under
node at one, two, eight and thirty-two threads.

### A port stops being the worker, and four members follow from it

Landed 2026-09-05, and it is item two of the fourth brief. Twenty-one of
`node:worker_threads` were declared and not built; the four a real program
reaches for next are built now.

**What they needed first was that a `MessagePort` stop being the `TsWorker`.**
One struct with a listener list at each end says the pairing cannot be got
wrong, and that was right while the only port a program could hold was
`parentPort`. Both ends of a `MessageChannel` are `MessagePort`s, so which end
a value stands for cannot be told from the object it names. `TsPort` is the
conversation and a side, and with it every send is `post_to(w, 1 - side, m)`
and every delivery is one function rather than two that differed only in which
list they read.

**A channel is that conversation with no thread under it.** Both ends drain
this loop, `entry` is never called, there is no `online` and no `exit`. What
that buys is that a channel and a worker's port are one mechanism, so an object
crosses a channel through exactly the walk it crosses a worker's port through.
What each end may send is read off the annotation on the other end's listener,
which is `crates/tsllvm/src/infer/ports.rs` again; a channel has no file to key the pair by,
so it is keyed by the `new` that made it.

**`close` goes through the queue every message goes through**, so it cannot
arrive in front of the last message the closing end sent, and *both* ends hear
it. That both do was measured against node rather than assumed, and so was a
`postMessage` after it being a silent no-op.

**`receiveMessageOnPort` is a second consumer of the list the loop drains**,
and the two agree through a flag rather than by one of them removing the work:
the message is the loop's work item, and taking it off the completion queue is
not something the other consumer can do. So the take claims the *value* and
leaves the message, and the delivery finds it claimed and frees it.

That list costs 90 instructions each way, measured over twenty thousand round
trips against a path of 3,215, and it is of no use to a program that never
drains a port. Whether one does is a question the emitter can answer, which is
what `reaches_helper` already asks about `unknown` and about the loop, so the
runtime is told once before the first statement and skips the bookkeeping
otherwise.

**`environmentData` is a snapshot rather than a shared table**, which was the
other thing measured rather than assumed: a `setEnvironmentData` after a worker
started is invisible to it, and a worker's own is invisible to its parent. So
each thread's table is its own from the moment `new Worker` runs and nothing
about it needs a lock. Its values are strings where node's are `any`: a store
has one type for the whole program and no receiver to carry a pair, so `any`
would be a tag on every read and a narrowing at every use.

`tests/conformance/message_channel.ts` and `tests/modules/envdata/` are
byte identical to node over ten runs.

### What the rest of the fourth brief settled

Landed 2026-09-05, four things that were each one item's tail.

**A transfer list is a move under another name**, and the memo is what
expresses it rather than a second mechanism. A buffer named in
`postMessage(value, [buf])` or in `structuredClone(value, { transfer })` is
filed under itself before the walk starts, so wherever the value reaches it
the walk finds the moved buffer rather than making a copy. The sender is left
with the detached buffer a transfer always leaves.
`tsi_buffer_hand_over` is the move `ts_buffer_transfer` could not be: that one
copies, because `ArrayBuffer.prototype.transfer` takes a new length and a new
resizability and the old block is the wrong shape for the answer.

**A `boolean` is a whole message**, which it was not and which is an odd place
to draw a line when `{ ok: boolean }` crossed. What it needed is an emit shape
of its own: it is neither a double nor a pointer, and calling a listener
through the wrong one reads the value out of the wrong register.

**`close` waits for a turn**, which adding the boolean is what caught. It
fired inside the call, and node defers it: a `close` fired from inside
`close()` comes out in front of messages another channel had already queued,
and a program can see that. Both ends are told through the same queue every
message goes through.

Which of two ports on one loop is drained first is node's own scheduling and
is not matched. Each port's messages arrive in the order they were sent, which
is what a port promises; node batches per port and this is FIFO across all of
them, and `tests/conformance/message_channel.ts` is written so the question
never arises.

Which *end* hears `close` first was wrong and is fixed: node tells the closing
end and then the other, and this told them by side index, so half the programs
that close a channel saw the two the wrong way round. What is still not matched
is the far end's turn. Node gives it one of its own and lets the loop end
before it where there is nothing else to do, so `port2.close()` with a listener
on `port1` prints one line there and two here; a completion drain takes
everything in the queue at once, and a turn boundary in the middle of one is a
change to how every completion is delivered. Measured and written down.

**A comparator for `parSort`.** It ordered numerically, which is the only order
the runtime has. One the program writes sorts the array's *indices* rather
than its elements, which is what lets a single sort serve a width and a
pointer both: the merge is over doubles and an index is one. So `parSort`
takes a `Row[]` and a `string[]` now, and it is stable.

The numeric sort beside it is untouched, and that took two attempts. Asking
the comparison per element cost it 6%, measured at eight threads on eight
million doubles: 88 ms against 83. Choosing the order once per *run* instead
leaves the same instruction count and 1% of cycles, which is where the code
landed rather than what it does.

`%TypedArray%.prototype.sort` takes a comparator too, which it did not and
which `parSort` taking one made an odd gap. Both go through one stable merge
with the order passed in, and the sequential sort came out 621 ms against 633.

### What a copy costs

Measured 2026-09-05 on the machine the rest of this file measures on, at
`--release`, nanoseconds per clone and the minimum of three runs. Node 26.8.1
is the column beside it, running the same file.

| what is copied | here | node |
|-|-|-|
| `{ id: number, n: number }` | **4 ns** | 535 |
| `{ id: number, name: string }` | **4 ns** | 545 |
| `{ id, name, tags: string[], inner: { a, b } }` | **18 ns** | 926 |
| two fields holding one object | **7 ns** | 644 |
| `number[]`, a thousand | **60 ns** | 10,090 |
| `Float64Array`, eight thousand | **780 ns** | 3,800 |
| `{ id, n }[]`, a thousand | **6,350 ns** | 182,900 |
| `string[]`, a thousand | **7,500 ns** | 17,300 |
| `Map<string, number>`, a thousand | **19,600 ns** | 84,200 |

The gap is the mechanism rather than the tuning. Node's `structuredClone`
serialises to a byte stream and reads it back, which is why an array of a
thousand records is 183 microseconds there; here it is a walk the compiler
wrote for that layout, so it is an allocation, a `memcpy` and a memo entry per
element.

**What the shapes say.** A record with no counted field is one allocation and
one `memcpy`, and the memo lives on the stack of the call, so four
nanoseconds is nearly all allocator. A string field costs nothing at all,
being shared rather than copied. Every array of an uncounted element is one
allocation and one `memcpy`: a thousand numbers is 0.06 nanoseconds an element
and eight thousand doubles is 0.1, which is memory bandwidth and not a walk.
The three that scale with the element are memory-bound rather than
compute-bound, a thousand scattered source objects being a thousand cache
lines: 6.4 nanoseconds a record, 7.5 a string, 19.6 a table entry.

**Against the thing it is for, the copy is not the cost.** An object across a
port and back is 3.05 microseconds here against node's 5.3, and the two copies
in it are about forty nanoseconds of that. What a message costs is the thread
waking up.

### The five shapes the copy still refused, and the view it copied wrong

Landed 2026-09-05, and it is item one of the fifth brief. The algorithm was
right and the *set* was short: cycles, identity, transfer and the memo were all
built, and what was missing was types. `bigint`, `Date`, `RegExp`, `DataView`
and `Error` were each a compile error naming the type, which is a gap rather
than a divergence and is the first thing a real program hits.

**Each is a copy of its own kind rather than a walk over fields**, which is why
they are arms in `clone_symbol` and not layouts. A `Date` is the instant it
holds, `[[DateValue]]` being the whole of what the specification copies. A
`RegExp` is its source and its flags with `lastIndex` back at zero. A `bigint`
is *shared* rather than copied, exactly as a string is and for the same reason:
`1n === 1n` is true by its digits, so the second one node's clone would have
made is one no program can tell from this.

**Sharing a `bigint` needed the count to be able to go negative**, and
`ts_bigint_dup` was a plain increment with an `rc < 0` guard beside it calling
the second thread's reference a bug. It goes through `tsi_rc_dup` and
`tsi_rc_release` now, which is what `ts_str_dup` already did.

**An `Error` is the one class a message may hold**, and it is a decision rather
than an exception to the class rule. Node's clone reads the value's `name`,
answers with that class where it is one of the seven the language has, and with
a plain `Error` otherwise; a subclass therefore arrives as an `Error` however
it named itself, and every own property it added is gone. Here `Error` is a
layout of `message` and `name`, both strings, so there is a shape the copy can
*be* rather than an approximation of one. `stack` and `cause` are node's and
this has neither.

A subclass is refused rather than narrowed to `Error`, and that is the
type system rather than the copy: `structuredClone` is declared
`<T>(v: T) => T`, so answering `Error` for a `MyErr` would be a type this
compiler gave and `tsc` did not.

**And the arm that was already there was wrong.** A typed array that views a
buffer copied out into a standalone array, which the file above claimed was
node's answer. It is not, and three things a program can read said so:
`byteOffset` came back zero where node keeps it, `buffer.byteLength` was the
view's rather than the buffer's, and two views over one buffer arrived over two
buffers where node's arrive over one. Node clones the *buffer* and views the
copy at the source's own offset, which `ts_clone_view` now does through the
memo, so the pair is one copy. A view over a `SharedArrayBuffer` shares the
bytes instead, for the reason `ts_clone_shared` gives; that one copied them,
so a worker writing through the view wrote into memory the sender could not
see. `DataView` is the same object and the same arm.

**Two gaps that are not type gaps, and neither is work.** Node throws a
`DataCloneError` at run time for an uncloneable value; here every case is a
compile error instead, which is the contract, and there is no way to write a
program that reaches the throw. And `structuredClone([1, , 3])` keeps the hole
in node and fills it with zero here, which is the *array* divergence
`README.md` documents and `examples/divergent/array_holes.ts` pins: the copy is
faithful to the array it was given.

`structuredClone` had no test at all before this, which is how the view arm
stayed wrong. `examples/conformance/structured_clone.ts` is the copy under its
own name, `examples/conformance/clone_kinds.ts` is the same shapes over a
channel, `examples/modules/clonekinds/` is them over a real thread and byte
identical to node over ten runs, and `examples/leaks/clonekinds.ts` is flat at
`live=760` at five hundred turns and at a thousand.

### What a copy costs now, and the four things that were paying for nothing

Measured 2026-09-05 against a Rust deep clone rather than against node, because
node was never the bar: it serialises to a byte stream and reads it back, and
being fifty times faster than that says nothing about whether the walk is good.
Rust is the floor. Nanoseconds per clone, minimum of four interleaved runs at
`--release`, three worktrees on the machine.

| what is copied | before | now | rust | node |
|-|-|-|-|-|
| `{ id: number, n: number }` | 3 | **2** | 4 | 598 |
| `{ id: number, name: string }` | 3 | **2** | 5 | 605 |
| `{ id, name, tags: string[], inner }` | 20 | **18** | 8 | 906 |
| two fields holding one object | 7 | **6** | 23 | 743 |
| `number[]`, a thousand | 77 | **47** | 33 | 10,277 |
| `Float64Array`, eight thousand | 854 | **587** | 588 | 6,096 |
| `{ id, n }[]`, a thousand | 7,141 | **7,445** | 9,789 | 151,625 |
| `string[]`, a thousand | 8,265 | **2,010** | 795 | 17,483 |
| `Map<string, number>`, a thousand | 21,777 | **2,452** | 2,202 | 84,415 |

`benchmarks/micro/clone.ts` is the file, and it prints the per-shape
nanoseconds so the next session reads them rather than deriving them.

**Four things, and `perf` found each of them.** The profile of a `string[]`
copy was 45% in one release and 14% in another, which is the answer to a
question nobody had asked: what a copy costs is partly what the *drop* costs,
and both were paying for sharing.

**A `structuredClone` does not leave the thread, so nothing in it is shared.**
Every string in a copy was made *shared*, which is what makes its count atomic,
and a shared count turns both the dup here and the release at the other end
into a locked read-modify-write. A `postMessage` needs that, two threads
holding the value from the moment it crosses. A `structuredClone` hands its
copy back to the caller on the caller's own thread, and a value the program
later sends is shared by that send. So the memo carries a flag and
`ts_copy_value` clears it, which is one predictable branch at the leaf rather
than a second family of emitted walks. Four times over a `string[]` and twice
over a table.

**A table's shape is already known, so it is copied rather than rebuilt.** The
clone reinserted key by key, which hashes every key again and grows the index
four times on the way. The entries carry their hashes and the index is a
function of them, so both are bytes to `memcpy`: `tsi_map_dense_copy`. A
thousand entries went from 20.3 microseconds to 2.5, which is Rust's 2.2. Only
for a table keyed by a number or a string, both of which hash by *value*, so a
key the caller replaces with a copy lands in the slot the index already points
at. An object key hashes by address and a copy of one is a different address,
so that table is still rebuilt.

**An array's payload was written twice.** `ts_array_new` zeroes, and the copy
then `memcpy`s over the whole of it. A thousand numbers is 8 KB written twice.
`tsi_array_uninit` leaves it alone and zeroes only the slots past `len`, which
is the invariant that mattered: a slot past the end is read as a hole.

**And the element loop indexed through `elem_size`**, which put an `imul` on
the critical path and reloaded three header fields per element, none of which
the compiler could hoist past the call inside the loop. The stride and both
payloads are held in locals now.

**The memo is skipped where nothing can alias**, which is what item 2 of the
fifth brief asked for and needed an analysis rather than an `if`.
`memo_free_layouts` counts *positions*: a place a value of some layout comes
from, which is a root or a field of another layout. A layout at two positions
may be one object at both, so it is memoised. One reached through an array, a
table or a set is memoised whatever its count, a container having as many slots
as it likes. One whose parent is memoised is memoised, two copies of the parent
being able to hold one child. A cycle needs no case of its own: a layout that
reaches itself is a field of something it is under, which is a second position.
That takes a two-field record to two nanoseconds, against Rust's four.

**What is left, and what it is.** A `string[]` is 2,010 against Rust's 795, and
what remains is that a string's count is read twice per dup and that
`ts_array_drop` calls `eops->drop` indirectly per element where Rust inlines a
non-atomic decrement. The nested record is 18 against 8, which is one more
allocation: an array here is a header and a payload where a `Vec` is one block.
Neither is a clone problem, and both are in the release rather than the copy.

### A class instance is copied into its class, and it is the one divergence

Landed 2026-09-05, and it reverses a decision this file recorded. What that
decision rested on is still true and was measured again: node's structured
clone drops the prototype, so a copy arrives as a plain object, `instanceof`
answers false and every method is gone. What changed is which side of the
contract it is filed under.

**It is a property of node's mechanism rather than of the language.** A method
in JavaScript lives on a prototype *object* the value points at, and the
structured clone algorithm is defined over a serialisation with no way to name
a prototype in the realm the copy arrives in: the other thread need not have
the class at all. Here the layout is known while compiling and a method is
resolved from the static type, which is what Rust does and for the same reason.
Nothing per-value carries a method, so a copy of the fields is a whole
instance: the copy is the `memcpy` a record's already is and the class comes
with it for no bytes.

So it goes in `examples/divergent/clone_class.ts` beside `array_holes.ts`,
which is the mechanism this project already has for a difference it means to
keep. Refusing was the other honest answer and it is worse: it stops a program
that would work, over a copy this compiler can make exactly.

**A hierarchy takes `dyn Clone`'s answer**, which is the same question Rust
asks. A walk is written from the fields a layout has, and a base's are a prefix
of a subclass's, so a base-typed copy would leave the rest behind and allocate
the wrong size for it. Which class the value *is* is its vtable, which is how
the release beside it already decides, so the copy tests that first and then
runs that class's own walk. No slot was added to the vtable for it: the test is
a comparison against `@vt.X` per class, which is what `emit_release` does and
which keeps the vslot indices where they are.

Two symbols per class rather than one, because a class is in its own descendant
list and one symbol would be a call to itself: `ts.clone.C.X` dispatches and
`ts.cloneat.C.X` is the layout copy. The memo entry is the exact walk's, so it
is made once and under the layout that was actually copied, and every class in
a hierarchy is memoised whatever its position count. `carriable` walks every
descendant's fields, so a subclass holding something uncopyable stops the base
too, which is right: the base is what the program would have sent.

**And `Blob` crosses now**, which is the last thing node clones that this had a
type for and did not copy. Its bytes are copied rather than shared: it is
immutable, so sharing would be observationally the copy but for `===`, which
for an object is identity and which node answers false on. The parts are
copied one for one, because `stream()` yields a chunk per part and a program
can see the difference.

What node clones and this still does not is a `CryptoKey`, which is key
material and wants its own decision, and a `File`, which this compiler has no
type for.

### The four promise combinators stop holding the loop, and the divergence that was

Landed 2026-09-05, and it is item three of the fifth brief and item 7 of the
fourth. All four drove a nested `pump_once` from the call, which the file below
records as concurrency rather than parallelism. It is worse than that: it is a
**divergence**, and a program can see it in one line.

```
async function grouped() { await Promise.all([later(30), later(10)]); }
async function beside()  { await later(20); }
```

Node interleaves them. This ran `grouped` to completion first, because
`Promise.all` blocked the C stack before its caller ever reached an `await`:
`beside` was not even *entered*. Nothing in the suite had that shape, so
`conformance.sh` was green over it.

**A group is a registration rather than a stack frame.** `Promise.all` returns
a pending promise now, and the `await` on it parks the way an `await` on
anything else does. Each input carries a list of the groups it is an input of,
the settle tells them, and the one that completes the group queues a microtask
that settles the output.

**The microtask is the ordering rather than caution.** Node's combinators
attach a reaction to each input, so the output settles one tick after the last
input and the `await` on it resumes one tick after that. Settling inline puts
both a tick early, which is visible against a `then` chain running beside it:
`t1 m1 all t2 m2` is node's and `all t1 m1 t2 m2` is what inline gives.
`examples/conformance/combinator_order.ts` holds that line.

**A list rather than a pointer, because a promise may be in two groups.**
`Promise.all([p])` beside `Promise.race([p])` is legal and node takes it. The
single pointer could not, and what stood in for it was a fall back to the scan
this whole mechanism replaced: every input looked at after every turn. The
links come one per input in a block the group owns, so a group over a hundred
thousand inputs is one allocation and not a hundred thousand, which is what
that scan cost seven seconds for.

**The two whose answer the compiler builds are split in half instead.**
`Promise.any` rejects with an `AggregateError` holding every reason, and
`allSettled` answers an array of `{ status, value }` and `{ status, reason }`;
both are layouts only the compiler knows, so the wait and the value it produces
sit on two sides of a boundary a registration cannot cross. Handing the runtime
those layouts was one answer and it is the wrong one: the boundary is real and
moving it moves the layouts to the side that does not know them.

So the wait is a group like the other two, and the *value* is a coroutine the
lowering writes for the call. `ts_group_settled` fulfils once every input has,
`ts_group_first_ok` once one has or none can, and each is awaited by a body
whose only `await` is that: parking, resuming and turning a throw into a
rejection are all the machinery `await` already has, which is the deal
`reaction_body` takes for `then`. `any` carries the winning index across in the
promise it settles, because which input fulfilled *first* is a fact about time
that only the group saw and a scan afterwards answers the lowest index instead.

An `AggregateError` is built without running its constructor, so its `name` was
never filled in: reading `e.name` off one read a null string and segfaulted
where node prints `AggregateError`. That is older than any of this and is fixed
beside it.

All four match node now, on interleaving and on how many microtasks late each
settles. `examples/conformance/combinator_order.ts` is the whole of it.

### What is not done

The rest of stage 7. What it needs, in the order the pieces block each other:

- **The rest of `node:worker_threads`, which is sixteen lines rather than
  twenty-one.** Each needs something this does not have. `stdio` is three
  streams over a thread boundary. `resourceLimits` and `performance` are a
  worker's own accounting, and `cpuUsage` is that plus a message, `getrusage`
  answering only for the thread that asks. `moveMessagePortToContext` is a
  `vm` context, which is a second compiler. And `markAsUntransferable` with its
  two neighbours is a bit on a value that only a `postMessage` reads.
- **The message types read off the senders as well as the listeners.**
  `w.postMessage(x)` and `parentPort.postMessage(y)` are the other two of the
  four constraints, and both need the checker, so taking them wants a second
  checking round. A program that sends and never listens is refused today and
  told to annotate.
- Which values are shared, computed rather than annotated, over the same
  whole-program field graph the cycle check in `NEXT.md` wants. What stands in
  for it today is a rule about *files*: a module binding in a file both a
  worker and start-up reach is refused by name, and one in a file only a worker
  reaches is per thread. That is exact and it is coarse.
- The rc encoding's negative half, for the generic path. See above for why
  neither `TsWorker` nor `TsBuffer` used it.
- **The end of `pump_once` re-entrancy for `ts_group_join`.** The four promise
  combinators are registrations now and the section above says so; a task
  group's join is the one left that drives a nested loop.
- **A worker's `error` event**, which is declared now and not built. What a
  worker that throws already does is what node does with no `error` listener on
  it, which was read off node rather than assumed: the message goes to standard
  error and the process exits 1, with no `exit` event either side. What it
  needed was an `Error` crossing a port, which is built now, so what is left is
  the raise. `messageerror` is declared beside it and wants a decision rather
  than a mechanism: nothing here is serialised, so no message fails to.
- **The fast throw path's constant fold, lost to the thread-local.**
  `benchmarks/micro/throws.ts` is 17% more instructions since `tsi_exc` and
  `tsi_exc_ops` went per thread, because LLVM no longer folds
  `ts_current_exc_unknown`'s switch through them. A pad duplicated for the fast
  edge is what would fold again. See the section above for the numbers.
- **A `MessagePort` crossing a port.** Node transfers one through a
  `transferList`, which is how a program hands a third thread a channel. What
  it needs is that the pair a port carries survive the crossing, and that pair
  is in the *type*: two files that never read each other would have to agree
  about a third.
- **`Atomics.waitAsync`**, whose answer is
  `{ async: false, value: string } | { async: true, value: Promise<string> }`.
  A discriminated union of two records is a shape the table cannot spell as a
  return type, so it is declared and refused by name.

One decision was made ahead of it, because deciding it twice is more expensive
than deciding it now: the cancelled flag is `_Atomic int32_t` and is read with
`memory_order_relaxed`. Relaxed is all it needs -- the flag is the whole
message, nothing is published alongside it, and a task that misses one turn
observes it at the next suspension point. A worker's `stop` flag is the same
decision for the same reason.

## What had landed before it

Stage 2's crash, the two other silent divergences, and four leaks the async
surface had been carrying. Each is pinned by an example and measured, and
`just ready` is green over all of it.

**`class MyError extends Error` no longer segfaults.** Subclassing makes
`Error` polymorphic, which puts the vtable pointer in slot zero and moves
`message` one along. `ts.Error.ctor` is written out by hand rather than
compiled from a class body, and it stored the message through the bare `this`,
over the vtable. The first virtual call after that jumped into a string.
`emit.rs::field_bias` already knew the answer and the constructor now asks it.

**A derived class with no constructor of its own dropped every argument.**
`ClassInfo::ctor` is inherited from the base, so every call site passed the
base's arguments, but `build_ctor` bound none of them and never called the
base. `class Derived extends Base {}` with `new Derived(5)` printed `0`, which
is worse than the segfault: nothing crashes and the number is wrong. The
implicit `constructor(...args) { super(...args); }` is now built.

**An uncaught `Error` subclass printed 192KB of process memory.** The runtime
read the message at offset zero unconditionally, so on a subclass it flattened
the vtable pointer as a string. The compiler now hands the layout over at
startup, and `throw_errno` uses the same layout to build the `Error` it throws
for a failed file operation, which had been laying out its own with the message
where a polymorphic `Error` keeps its vtable.

**An `await` nothing can settle exited 13 rather than spinning.** `ts_await`
loops on `pump_once`, and `pump_once` with an empty ready queue and no timer
returns at once. An empty ready queue and no timers is the state where nothing
can change the answer, so it is a deadlock and node's exit code is 13.
`tests/exit_status/` is checked on exit status, because bun hangs on the
same programs and node prints a stack this compiler does not build.

**An unhandled rejection prints and exits non-zero.** `ts_promise_drop`
reaching a count of zero while still rejected is the moment nothing can take
the outcome. It is recorded there and reported at the next turn boundary rather
than on the spot, or the rest of the turn's output was swallowed. `Promise.all`
and `Promise.race` mark every input handled up front, as attaching a reaction
does in JavaScript, so a loser that rejects is not reported.

**Four leaks in the async surface, none of which moved an answer.** All four
are pinned by `tests/leaks/rejection_and_all.ts`, and `just conformance` now runs
every file in `tests/leaks/` at two sizes and fails when `live=` differs, so
this is a gate rather than a ritual.

- `rc::place_after_call` released a value whose last read was a call's argument
  on the way back from the call and not on the way out of it. A call borrows
  its arguments, so the frame still owns them when it throws. Every `await` of
  a rejecting promise took that edge, and the promise, its error and the error's
  message went with it. This was the release pass rather than the runtime, so
  it was every throwing call and not only that one.
- `Promise.all` built its output array, handed it to a promise that takes a
  reference of its own, and never released the one it held.
- That output array was built with the *input* array's element operations, so
  it counted its contents as promises. Releasing it once the leak above was
  fixed ran `ts_promise_drop` over a row of doubles.
- `ts_await_value` hands a value over with a reference already taken, and
  `Promise.all` took a second for the array, so every counted result was held
  for ever.

**Stage 1 is done: literal types and discriminated unions.** `Ty::StrLit` and
`Ty::StrSet` carry `"fulfilled"` and `"fulfilled" | "rejected"`; `Ty::Union`
carries a union of object shapes tagged by a discriminant field. Two things
were not obvious going in:

- A literal type is a `string` in every machine sense, so it is *erased* after
  checking rather than threaded through the eighty-odd places that ask whether
  a type is `Ty::Str`. Missing one of those is a wrong answer rather than a
  compile error, so the erasure is a single pass over the analysis and there is
  no second string type below it.
- The tag is the layout index, in the `kind` word next to the count, and it is
  written only by the allocation of a layout some union names. `emit` of
  `07_object_create` and `12_binary_trees` contains no header write at all, so
  those benchmarks cannot have moved.

Both arms of a conditional had to start answering to the hint rather than to
whichever arm came first, or `cond ? "a" : "b"` could not type: the first arm
had already narrowed the expected type to `"a"`. The same fix carries a union
hint through, so `cond ? okShape : errShape` is the union rather than one
member.

`convert` fell through for `Union` against one of its members and silently kept
the wider type, which is the same trap `NEXT.md` records for `emit.rs::coerce`.
A narrowed read then went on looking like a union all the way to the emitter.

What stage 1 does not do, each a compile error naming itself: a union of object
types with no discriminant, one with two candidate discriminants, a numeric
literal type, and reading any field but the discriminant before narrowing. That
last one is because members are laid out separately, so a field they share is
not at a shared offset; narrowing settles it at compile time and costs nothing.

Narrowing is also only as good as it was: `if (x === null) return; ...` does not
narrow after the `if`, for a union exactly as for `T | null`. That is a
pre-existing limit of the narrowing machinery rather than anything unions
introduced, and it is why the examples use `if`/`else`.

**The `tsc --strict` half of the conformance gate had never run.** `tsc` was
invoked with `--types node` and no `@types/node` installed, so it stopped at
`TS2688` and reported nothing about the file; the gate counted zero errors and
passed. It is a dev dependency now, pinned to the public registry in
`bunfig.toml` because a private mirror in the lockfile of a public repository is
its own problem. Turning it on found 37 real errors. Twenty-one were catch
bindings, which `tsc --strict` types as `unknown` and this compiler types as
`Error`; those are narrowed in the examples now, which is what real TypeScript
does and costs nothing. The rest are places this compiler deliberately accepts
more than `tsc`, and each says so in a `tsc-diverges: TS####` comment with the
reason. A declared code that stops firing fails too, so the list cannot rot
into a blanket suppression.

## Stage 1: union types, because three things are blocked on them

`Ty::Opt` covers `T | null` and `T | undefined`, and everything else is
`only unions with null and undefined are supported`. That single restriction is
what makes `Promise.allSettled` impossible to type, and it is in the way of
ordinary code long before that.

Start where the async API needs it, which is also where real code uses it: a
**discriminated union of object shapes**, tagged by a field whose type is a
string literal.

```ts
type Settled =
  | { status: "fulfilled"; value: number }
  | { status: "rejected"; reason: Error };
```

- A union of pointer-shaped members is a pointer plus a tag. Put the tag where
  the count and kind already are, in the eight bytes before the pointer: the
  shape index is already a small integer and `FieldOwner::Shape` names it.
- Narrowing on the discriminant is the whole point. `if (r.status === "fulfilled")`
  has to make `r.value` reachable and `r.reason` an error. The narrowing
  machinery `instanceof` uses is the model, and `Ty::Opt` already narrows.
- A union including a number is a different problem, because a double has no
  spare bit pattern. `Ty::Opt` boxes that case today and this can too, but say
  so rather than discovering it.
- Reject what is not covered by name. A union of two classes with no common
  discriminant, a union of function types: each is a compile error saying which
  member made it one.

**Measure the cost.** A union is a tag load and a branch where a plain shape is
neither. `07_object_create` and `12_binary_trees` are the benchmarks that would
notice if the tag leaked into non-union objects, and they must not move.

## Stage 2: AggregateError, and the crash underneath it

`class MyError extends Error` compiles today and then segfaults. That is a
silent divergence, it is the first thing to fix here, and nothing above it is
worth building until it is:

```ts
class MyError extends Error {
  code: number;
  constructor(m: string, c: number) { super(m); this.code = c; }
}
new MyError("bad", 7);   // exits 139
```

`Error` is synthesised rather than declared, which `Analysis::builtin_error`
records, and `ts.Error.ctor` is written by hand in `emit.rs` rather than built
from a class body. A subclass goes through the ordinary vtable path and the two
do not meet. Find where and say so in the commit.

With that fixed, `AggregateError extends Error` with an `errors: Error[]` field
is an ordinary class. `Promise.any` needs it and nothing else does.

## Stage 3: the rest of the promise surface

- `Promise.allSettled`, which is stage 1's discriminated union and then twenty
  lines of runtime.
- `Promise.any`, which is stage 2's `AggregateError` and the same loop as
  `race` with the settled test inverted.
- `Promise.withResolvers`, which returns `{ promise, resolve, reject }`. The
  `resolve` closure already exists as `ts_promise_closure`; `reject` is the
  same shape over `ts_promise_rejected`.
- `p.then`, `p.catch`, `p.finally`. These are the ones that need real
  machinery: a promise has to hold a list of callbacks and a chained promise,
  where today it holds a list of waiting tasks. `await` is the same thing
  through a different door, so the two have to end up on one mechanism rather
  than two.

**Unhandled rejections are silently swallowed.** A rejected promise nobody
awaits prints nothing and exits zero; node prints the error and exits non-zero.
That is a divergence, and the fix belongs here because `ts_promise_drop` is
already the place that knows a rejection was never taken.

## Stage 4: async generators, and `yield*`

`async function*` and `yield*` are compile errors today, which is honest but
not finished.

An async generator suspends at both kinds of point, so its body is the same
state machine with two sorts of resume: one driven by `next()` and one by the
scheduler. `coro.rs` already splits at both `Term::Await` and `Term::Yield`,
and `Suspend` is the enum that tells them apart. What is new is that `next()`
returns a promise rather than a value, so the generator needs the task
machinery underneath it.

`yield*` delegates to another generator. Done properly it is not a loop around
`next()`, because `return` and `throw` have to pass through, but a loop is the
right first version if the difference is written down as a compile error rather
than a silent one.

`for await...of` over an async generator follows, and `for await` over an array
of promises already works.

Two smaller things in the same territory: `next(v)` sending a value in, which
needs the third type parameter of `Generator`, and `return v` out of a
generator, which needs the second. Both are compile errors naming what they
need.

## Stage 5: cancellation

This is the first thing on the list that JavaScript does not have and the other
three languages do. Swift's model is the one that fits a state machine: a task
carries a cancelled flag, cancellation is cooperative, and it is observed at
suspension points.

- `TsTask` grows a flag and a parent. `ts_task_park` checks it before
  registering as a waiter, and an already-cancelled task resumes into a throw
  rather than parking.
- The thrown value is a `CancellationError`, which is stage 2's machinery.
- A cancelled task still unwinds through its landing pads, so everything the
  frame held is released. That is the whole reason stage 1 of `NEXT-UNWIND.md`
  came first, and it should need no new work here. Prove it with `--stats`.
- The surface: `AbortController` and `AbortSignal` are what JavaScript calls
  this, and matching them keeps the examples runnable under node.

**The cost to measure rather than assert.** A check per suspension point is a
load and a branch on a path that already does a call. `benchmarks/micro/await.ts`
is where it would show, and 14 ms is the number to hold.

## Stage 6: structured concurrency

Swift's `TaskGroup`, Rust's `JoinSet`, C++'s `when_all`. The idea all three
share: children are owned by a scope, leaving the scope waits for them, and an
error in one cancels the rest.

```ts
const results = await taskGroup(async (group) => {
  group.spawn(() => fetchOne(a));
  group.spawn(() => fetchOne(b));
  return group.collect();
});
```

- A group owns its children, so it is a counted object holding an array of
  tasks, and dropping it cancels them. Stage 5 is a hard prerequisite.
- Leaving the scope waits, whether by returning or by throwing. That is the
  same `finally` the unwinder already runs, so the group's release is where the
  waiting goes rather than a special path.
- This is where a leak would hide: a group abandoned mid-flight holds every
  frame of every child. `--stats` over a loop that creates and abandons groups
  is the test, and it has to be flat.

Without stage 7 this is scheduling rather than parallelism, and it is still
worth having: it is what makes "spawn three, wait for all, cancel on the first
failure" one construct instead of four.

## Stage 7: parallelism, if the answer at the top was yes

The largest piece here by a wide margin, and the only one that needs the rc
encoding's negative half.

- **Shared values need atomic counts.** The encoding is designed for it and the
  branch is written down in `runtime.c`. What is not decided is which values
  are shared, and that is a compiler question rather than a runtime one:
  something like Rust's `Send`, computed rather than annotated, over the same
  whole-program field graph the cycle check in `NEXT.md` section 3 wants.
- **A value that crosses a thread and is not shared is a data race**, which is
  the one class of bug `--rc-check` cannot find. Whatever decides sharing has
  to be a compile error naming the value that crossed, not a runtime check.
- **The bump allocator is one global.** Per-thread chunks, and a free list per
  thread, or every allocation contends.
- **The scheduler becomes work-stealing**, and `pump_once` stops being a
  function anything can call re-entrantly. `Promise.all` and `Promise.race`
  drive a nested loop today precisely because they can, and that has to go.

Measure this against a real workload rather than a microbenchmark. A parallel
map over a large array, against Rust's rayon and against bun, is the shape that
answers whether any of it was worth it.

## `Promise.all` over a tuple, measured and turned down

`Promise.all([Promise.resolve(1), Promise.resolve("x")])` answers
`Promise<[number, string]>` in TypeScript, because its signature captures the
argument: `all<T extends readonly unknown[]>(values: T)`. Here it is a row in
the table and its rule reads the argument's type after the argument is typed,
so the array literal is typed first, its elements disagree, and the refusal
lands on the literal rather than on the member. That refusal now says what it
is, which it did not before: an array literal holds one type, and this one
holds two.

The ordering is the real obstacle, not the `Ret` trait. `ret_rule_on`
(`crates/tsllvm/src/infer/call.rs`) types every argument before the rule runs and hints only
a callback, because every other hint would narrow what `written_name` can read.
A rule is a function *of* the typed arguments; a hint is the other direction,
so it cannot live on `Ret` at all. It would be a new field on `Member` naming
which argument is typed as a tuple, a clause in the `members!` grammar to write
it, and a flag on `Infer` set around that argument, the way `const_ctx` already
is, plus an arm in the array-literal typing answering `Ty::Tuple` under it.

That much is a day. What makes it not worth doing is the other end.
`Promise.all` lowers to one call, `ts_promise_all(arr)`, which builds its
output with a single `TsElemOps` taken from the first input
(`runtime/async.c`). A tuple is not that: it is a `FieldOwner::Tuple` layout of
N slots with one dup/drop pair per slot and no length word, so the wait loop
and the output cannot be that helper. It is a second lowering of `Promise.all`
and either a runtime helper taking a per-slot ops table or the awaits written
out in the builder. `race`, `any` and `allSettled` all read the same `element`
rule and would each want the same treatment or be visibly inconsistent with it.

And the mechanism has exactly one customer. `Object.entries` reads `fields_of`
after its argument is typed, which is the direction that already works;
`withResolvers` reads `type_args`; `Promise.race` over a tuple would answer a
union rather than a tuple, which is a different rule again. One member's
ergonomics does not justify a parameter-hint mechanism plus a second element
ABI, when `await` on each promise, or a tuple annotation on the array, already
says the same thing and compiles today.

What would change the answer is a second member wanting the same hint. If one
turns up, build the hint and the tuple lowering together, and pin
`Promise.race` and `Promise.any` in the same example so the four do not drift.

## How to know it worked

- `tests/conformance/async_api.ts` grows `allSettled`, `any`,
  `withResolvers` and a `then` chain, and still matches bun and node.
- A new example covers an async generator, `yield*`, and `for await` over both.
- A new example cancels a task mid-flight and shows the frames released, with
  `--stats` flat over a loop of them.
- `class MyError extends Error` runs, and an example pins it.
- An unhandled rejection prints and exits non-zero, like node.
- `benchmarks/micro/run.sh` still shows `await` at 14 ms and `spawn` at 4 ms.
  Every stage above adds a check to the suspension path and none of them is
  allowed to cost more than a branch.
- `benchmarks/run.sh` has not moved. Stage 1 is the one most likely to move it,
  because a tag on a shape would be paid by every object.

## Traps

**An `await` that can never settle spins.** `ts_await` loops on `pump_once`,
and `pump_once` with nothing ready and no timers returns at once, so the loop
burns a core. Node exits cleanly on the same program. `Promise.race` over an
empty array produces exactly this promise, and so does an executor that never
calls its resolve. Whatever fixes it also decides what a deadlocked task group
does, so stage 6 should not be built before it.

**A value handed over as raw bits carries no liveness.** A promise's value and
a generator's are `uint64_t`, so nothing in the graph can see that the
container is what keeps the value alive: the release pass had the promise die
at the very call that read the value out of it. Both helpers hand over a
reference already taken and `produces_owned` says so on the other side. Any new
helper that hands a value out of a container has to do the same.

**An integer has to widen to a double before it is packed.** `await f(3)`
printed 3e-323 and `yield i * 10` handed over its own bit pattern, both for
this reason. `tests/conformance/async_values.ts` and
`tests/conformance/generators.ts` pin every shape.

**A helper that calls the program's own code can throw**, and `rt.rs` has to
say so. `ts_array_sort` claimed `nounwind`, so a `try` around a `sort` got no
landing pad and the throw walked out of the process. Every new callback-taking
helper is the same question.

**`tsi_exc` and `tsi_exc_ops` are per thread.** A raise writes both before it
looks for a handler, so two threads raising at once had one of them reading the
other's value. `@tsi_exc = external thread_local global ptr` in `emit.rs` is
the other half of that, and a plain `external global` there compiles, links and
silently reads the wrong thread's slot.

**A helper that runs the program's own code during unwinding has to put
`tsi_exc` back.** `ts_par_scope_drop` reaches `scope_drain` on exactly one
path, the scope's body having thrown, and a task it runs there may raise an
error of its own over the one already in flight. Saving and restoring the two
around the drain is what stops the handler that was already on its way reading
the wrong value.

**Do not add a second suspension mechanism.** `then` is `await` through a
different door and an async generator is two state machines that are really
one. Each of those is a place where two mechanisms would work and one is
correct, and the second one always ends up the one that leaks.

**Everything in `NEXT.md`'s trap list still applies**, in particular that an
interior pointer keeps its container alive, that a snapshot outlives what it
was taken from, and that `emit.rs::coerce` asserts rather than falling through.
