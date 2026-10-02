# Workers, ports and tsllvm:parallel

There is more than one thread, and the decision was made knowing what it
commits to. A worker is a `pthread` running an entry point this binary already
has rather than an isolate. The bump arena and the event loop are per thread.
What may cross a thread is a question the type answers before any body is
typed. And the reference count encoding's negative half is the shared count.
Two surfaces sit on that. `node:worker_threads` is node's, with a message
protocol between threads; `tsllvm:parallel` is this project's own, where the
callback is lifted into a thread entry point while the program compiles, so
there is no second file, no port and no message. The measurements are
`benchmarks/threads/run.sh`'s, against rayon as well as the engines.

## A worker is a thread

`new Worker("./w.ts")` names a file the loader resolves while it walks imports,
the file's module top level becomes a body of its own, and starting a worker
is that body's address handed to a `pthread`. There is no module resolution at
run time, no parse, no bytecode and no isolate, which is the whole of the gap
against node, from `tests/modules/worker`'s shape (200 spawns, 20,000 message
pairs, load average under two):

| | node 26.8.1 | here | |
|-|------|------|-|
| spawn, first round trip and terminate | 17.9 ms | 0.141 ms | 127x |
| one message round trip | 4.9 us | 2.1 us | 2.3x |

The round trip is within five per cent of a bare condvar handshake carrying a
`long`, which is the floor while a message is a handshake at all.

**The arena and the loop are per thread.** `TsArena` is one thread-local
struct holding the bump chunk and the segregated free lists, and `TsLoop` is
thread-local beside it, because a worker runs this program's own compiled code
and every `new` on the second thread goes through the same allocator with no
lock in it. That costs 1.6% of `benchmarks/micro/await.ts` in cycles on 1.2%
fewer instructions: a `%fs:`-prefixed load does not take the level-one
cache's fast path, and `raw_alloc` does two or three of them. Every number
here is `perf stat -e cycles` rather than a stopwatch, because three worktrees
share the machine and the wall clock cannot see a 2% change on a loaded box.

**A thread that ends retires its loop.** It waits for work a pool thread still
holds for it, lets go of the timers, immediates and close callbacks nothing
will run, and closes its poller: before this, every worker a program started
kept two descriptors for the life of the process, and three hundred left six
hundred open (`tests/modules/workerfds`). The parent reaches a worker's queue
through `child` under the worker's lock, and the worker clears it under that
lock before its loop goes, so a message sent after is let go by its sender
rather than posted into a thread that has gone.

**A worker that throws tells its parent.** Its entry and every turn of its
loop run under the program's catch-all, so a `finally` on the way out runs
first, and what was thrown reaches the parent's `error` listener ahead of
`exit` with code 1, an unhandled rejection included.
[unwinding](unwinding.md) has how the copy is made.

**A thread that ends hands its arena to the next.** A chunk can never go back
to the OS, since a block moved across a port is freed by the thread that
received it and a block this thread allocated may still be alive elsewhere.
Reuse therefore bounds what workers cost at the peak number alive at once,
rather than at the number ever started.

**A worker body is `is_worker`, not `is_entry`.** `is_entry` carries `main`'s
signature and prologue (`argc`, an `i32` result, the wasm instantiations, the
addon registrations, the layouts handed to the runtime), all of which happen
once; a worker emitted under it segfaulted on the second thread's first
instruction. What the two share is that nothing in the module names them, so
both are roots of the dead-code walk. A worker's module globals are per thread
and a thread ends while the process runs, so `worker.N.end` is a body of its
own that `runtime/worker.c` calls after the loop has drained, releasing what
`main` never releases; releasing them at the end of the top level freed a
binding under the first callback that read it.

**Shared-nothing, computed rather than annotated.** A file nothing but
`new Worker` reaches is worker-only: `code_files` still compiles its functions,
`main_files` leaves its top level out of `main`, and its module bindings are
emitted `thread_local(localexec)`, so two workers on one file get two of
everything it binds. A file an `import` also reaches ran its top level at
start-up on the main thread, and a module binding in it is one set of globals
two threads would then write, which is refused by the binding's name: it is the
data race `--rc-check` cannot find and a runtime trap would be too late. A
shared file with no module binding is not refused, its functions being code.
`tests/modules/threadlocal` is the claim the shape rests on: two workers
reading `1,3,6` twice rather than `1,3,6,10,15,21` once, which node and bun
answer too.

A worker's file is resolved node's way twice over: `new Worker("./w.ts")` is
relative to the working directory, applied where the compiler is standing so
`tsllvm a/main.ts` and `node a/main.ts` from one shell resolve one file, and
`new Worker(new URL("./w.ts", import.meta.url))` is relative to the file. One
function, `loader::worker_arg_of`, reads both. `isMainThread` and `threadId`
are not constants, being the two members a worker answers differently from the
thread that started it. `new Worker(f, { name })` names the thread through the
same `prctl` the pool's threads use, and both ends read it back. `w.unref()`
gives back the one hold a worker has on its parent's loop; `port.unref()` is
an override rather than a hold given back, because a port holds its loop for
as long as it has a `message` listener and a listener registered after the
`unref` would otherwise take the hold again.

## What crosses a port, and how the type knows

A message describes itself. The sender copies it by the type it holds it at,
with that type's element operations, and the far end is handed the `unknown`
cell it crossed as: a number in a cell of its own, a string shared under the
string tag, a record or an array as the described box the copy made. A
listener reads it at its own annotation through the checked read any
`unknown` gets, so a send and a listener that disagree are a `TypeError` where
the listener is handed the message, as a cast that lied is, rather than a
reading of the wrong bytes. Go's channels and Rust's
`mpsc` type the channel instead, which is a type argument here and `TS2558`
under `tsc --strict`; Swift's `Sendable` is the closer model, a check at the
send that the value can cross, which is `crossable` and the box id the
`postMessage` rule asks for.

`Ty::Worker(To, From)` and `Ty::MessagePort(To, From)` still carry a pair, but
as a typing hint: what a literal argument is typed against and what an
unannotated listener is handed. `crates/tsllvm/src/infer/ports.rs` fills it
before any body is typed, from the annotation on the `message` listener at
each end and, where no listener says, from the check stage's types of the
`postMessage` arguments, so `ch.port1.onmessage = (e) => e.data + 1` reads the
`number` that `port2` sends. A side nothing annotates or sends is `any`, as it
is in node's own declarations, and two handles of one kind are one type
whatever their pairs say.

A **string** is shared rather than copied: node
structured-clones every message, but a string is immutable, so the second one
a clone would make is one no program can tell from this. `ts_share_str` at the
send moves its count into the encoding's negative half and every dup and drop
from either thread is atomic from then on; sharing is one way and belongs at
the send, because the receiving thread cannot be the one to publish it. A
`bigint` is shared for the same reason (`1n === 1n` is true by its digits).

Everything else is **copied**, which is node's semantics, and the copy is a
function per layout the emitter writes: `Const::CloneOf(Ty)` names one the way
`Const::ElemOps(Ty)` names a counting pair, the walk being the one
`layout_drop_body` already writes for a release, and `runtime/clone.c` holds
the part no layout decides. That part is the memo, a hash table from source
pointer to copy, sixteen entries inline, which is what separates a structured
clone from a deep copy: two fields holding one object clone to two fields
holding one copy, and an object that reaches itself terminates. It is skipped
where nothing can alias, decided by `memo_free_layouts` counting the positions a
layout can appear at rather than by an `if`. `structuredClone` is the same walk
under its own name, one line in `crates/tsllvm/src/api/globals.rs`, and a
transfer list is a move expressed through the memo: a buffer named in
`postMessage(value, [buf])` is filed under itself before the walk starts, and
the sender is left with the detached buffer a transfer always leaves.

What crosses, each by the copy or the share its shape asks for. Records,
tuples and arrays of those. Typed arrays and `ArrayBuffer` as a `memcpy`, and a
view over a buffer by cloning the buffer and viewing the copy at the source's
offset, so two views over one buffer arrive over one. `Map`, `Set` and `Record`
key by key, with a table keyed by numbers or strings as a `memcpy` of entries
and index, since both hash by value. `Date` as its instant, `RegExp` as source
and flags with `lastIndex` at zero, `Blob` with its parts copied one for one,
and `Error` as `message` and `name`. And a `SharedArrayBuffer` shared, its
bytes being what both threads are meant to read. An `unknown` is copied as its
value says, since nothing about it is known while compiling.
`ts_clone_unknown` reads the tag, and a container under the array or record
tag is copied by what its own operations say its slots hold. A described box
goes through the walk the emitter files under the box's id in
`@tsi_desc_clone`, each of those types a root of its own and memoised as a
container's element is. A box whose type has no walk, a function among them, is `DataCloneError`,
as it is in node; the walk records the refusal in the memo and carries on with
`undefined`, and the entry point releases the partial copy and throws once the
walk is over, because an emitted walk is `nounwind`. A class instance is copied into its class,
which is the one divergence: node's clone drops the prototype so `instanceof`
answers false at the far end, and here the layout is known and a method is
resolved from the static type, so a copy of the fields is a whole instance.
`tests/divergent/clone_class.ts` pins it. A hierarchy dispatches on the vtable
first (`ts.clone.C.X` dispatches, `ts.cloneat.C.X` copies), the way the release
does. Refused: an `Error` subclass (a `MyErr` answered as `Error` would be a
type `tsc` did not give), a `CryptoKey`, a `File`, and a `MessagePort`, whose
pair is in the type and would need two files that never read each other to
agree about a third.

What a copy costs, `benchmarks/micro/clone.ts`, nanoseconds per clone at
`--release`, minimum of four interleaved runs, against a Rust deep clone as the
floor and node's `structuredClone` beside it:

| what is copied | here | rust | node |
|-|-|-|-|
| `{ id: number, n: number }` | 2 | 4 | 598 |
| `{ id, name, tags: string[], inner }` | 18 | 8 | 906 |
| two fields holding one object | 6 | 23 | 743 |
| `number[]`, a thousand | 47 | 33 | 10,277 |
| `Float64Array`, eight thousand | 587 | 588 | 6,096 |
| `{ id, n }[]`, a thousand | 7,445 | 9,789 | 151,625 |
| `string[]`, a thousand | 2,010 | 795 | 17,483 |
| `Map<string, number>`, a thousand | 2,452 | 2,202 | 84,415 |

Node serialises to a byte stream and reads it back, which is why it is never
the bar. Against the thing the copy is for, an object across a port and back is
3.05 microseconds here against node's 5.3, and the two copies in it are about
forty nanoseconds: what a message costs is the thread waking up. A
`structuredClone` does not leave the thread, so its copy shares nothing, and
that flag on the memo is worth four times over a `string[]`.

`MessagePort` and `Worker` were one struct while `parentPort` was the only port
a program could hold; both ends of a `MessageChannel` are ports, so `TsPort` is
the conversation and a side, a channel is that conversation with no thread
under it, and an object crosses a channel through exactly the walk it crosses
a worker's port through. `close` is node's order, which a program can see: the
closing end stops sending at once and stops hearing in its loop's close phase,
the phase node runs close callbacks in, so a message the far end sends in the
same turn still arrives and so does everything queued ahead of it. `close`
fires there, and the far end is told through the queue every message goes
through and closes in a turn of its own; a `postMessage` from a closed end is a
silent no-op (`tests/conformance/message_port_close_drain.ts`).

A port holds what reaches it until something starts it, which is node's
port and the standard's port message queue: a `message` listener by any of the
spellings below, or `start()`, and it stops again when it loses its last
listener. What arrives meanwhile waits in order and goes back on the loop when
the port starts, each message in a turn of its own. A worker's own handle is
not a port in this sense, node re-emitting its port's messages from a listener
of its own, so it hears only what arrives while it listens; `parentPort` is one
(`tests/conformance/message_port_start.ts`, `tests/modules/port_start/`). What
an end holds holds the conversation, so it goes with the last port naming
that end, or with its close.

A port has node's two spellings. `on("message", (m: T) => ...)` is handed the
value; `onmessage` and `addEventListener("message", ...)`, which every worklet
and every page writes, are handed a `MessageEvent<T>` whose `data` is it. Both
are one list, so listeners run in the order they were registered whichever way
each was written, and an `onmessage` assigned twice keeps the place the first
assignment took. `MessageEvent<T>` is its own type rather than the socket's
`MessageEvent`, whose `data` is text or bytes by the socket's `binaryType`: here
it is what crossed, and `crates/tsllvm/src/infer/ports.rs` reads the `T` off
the annotation the same way it reads an `on` listener's. A bare `MessageEvent`
on a port listener is `MessageEvent<any>` to `tsc` and takes what the port
carries here. `receiveMessageOnPort` claims the
value and leaves the loop's work item, and the bookkeeping for it is switched
on only in a program that reaches the helper. `environmentData` is a snapshot
per thread, typed as strings. Node's `online` event is posted from the worker's
own thread just before its body runs, through the message queue, so it cannot
arrive after an answer to a message sent before it. `tests/modules/ports`,
`objports`, `online`, `envdata`, `clonekinds` and `tests/conformance/message_channel.ts`
are byte identical to node over ten runs each.

## Shared memory and Atomics

A `SharedArrayBuffer` is the same `TsBuffer` an `ArrayBuffer` is, with one flag
that decides three things: the count is atomic, both threads holding a
reference; the views are not registered, because the bytes never move and the
list would be two threads appending to one array; and `resize`, `transfer` and
`grow` refuse. It crosses as `workerData`, typed `SharedArrayBuffer | null`
rather than `any`, and `ts_worker_start` takes its own reference, because the
parent's binding is released at what turns out to be its last use, which for a
program that never names the buffer again is `new Worker(...)` itself.

`Atomics` dispatches while compiling: every member is `Custom`, the first
argument's type says the width and the signedness, so the helper is told a
constant and a `Float64Array` is a compile error naming the type where an
engine raises a `TypeError` at the call. `wait` and `notify` are a parking lot
rather than a futex, a fixed table of buckets each a mutex and a condition
variable with the address kept per waiter, so a notify counts only its own and
one implementation covers every platform. `Atomics.store` answers what it was
given rather than what it wrote, so `store(u16, 0, -1)` writes 65535 and
answers -1, which both engines do. `tests/conformance/atomics.ts` pins the
arithmetic at every width and `tests/modules/shared` the same with a second
thread behind it. `Atomics.waitAsync` is declared and not built, its answer
being a discriminated union of two records the table cannot spell.

## The reference count's negative half

`runtime/rt.h` has carried Lean 4's encoding since the runtime was written: a
positive count is thread-local and updated with a plain increment, zero is
persistent, and a negative count is shared and updated atomically. The negative
half is in use for the generic path, and it costs nothing on the fast path
because the test was already there: `if (rc == 0) return; rc++` became
`if (rc <= 0) <slow>; rc++`, one comparison either way, and neither
`benchmarks/run.sh` nor `benchmarks/micro/run.sh` moved a line. The read is a
relaxed atomic, because it races with another thread's atomic write to a value
that has been shared; the thread-local write stays plain, deliberately,
because two threads incrementing a thread-local count is a lost update that
making the store atomic would hide rather than fix. The persistent test comes
before the kind check, a value the emitter wrote into read-only memory
carrying a count of zero and a kind of its own.

Sharing is one way and belongs to the call site: `lower::parallel` emits
`ts_share_str` or `ts_share_array` for each counted module binding a parallel
body reads, before the pool is woken, and `Const::ShareOf(Ty)` is a function
per layout that reaches every string and array a record holds, the clone's
mirror. The mark is the count itself, so a value that reaches itself stops on
its second visit and needs no memo. `TsWorker` and `TsBuffer` keep a flag and an
atomic count of their own rather than the sign, because what the flag keeps is
`--rc-check`'s invariant that a negative count on a plain value is a bug.

## tsllvm:parallel

Seventeen members over two halves, declared in
`crates/tsllvm/src/api/parallel.rs` and lowered by
`crates/tsllvm/src/build/lower/parallel.rs`. The data-parallel half is `parMap`,
`parFor`, `parReduce`, `parSort` and the eight folds `parSum`, `parMin`,
`parMax`, `parCount`, `parAny`, `parAll`, `parFindIndex` and `parFilter`, whose
step this compiler supplies so their kernels are arithmetic. The fork-join half
is `join` and `scope`. `configure` settles the pool's width, stack and name
before it starts, `width` reads it, and the four that take a body take
`{ minLen }`, the smallest slice worth making; `maxLen` is refused because the
split is static and there is nothing left to bound above.

**The callback is lifted into a thread entry point while compiling.**
`lower::parallel` writes a kernel per call site, `ts.par.N`, whose loop calls
the lifted lambda by name with the environment read out of the closure, so LLVM
inlines it and vectorises the loop exactly as it does one written out:
`benchmarks/threads/map_par.ts` has 24 `sqrtpd` in its kernel. A callback
reached through a variable is refused rather than compiled, because an indirect
call per element gives up the point. The pool is persistent, one thread per
hardware thread started on the first call and parked on a condition variable
between calls. The split is static, slice `k` of `W` being arithmetic with no
deque and no atomic per element, and the calling thread runs the last slice so
a width of one needs no threads. `runtime/parallel.c` is a unit of its own so
that nothing in it carries `Flag::LOOP`: a call returns with every slice
finished and a program that writes `parMap` must not gain an event loop.

Eight million doubles, twenty-four `Math.sqrt` steps each, on a thirty-two
thread machine with the load average under three:

| threads | 1 | 2 | 4 | 8 | 16 | 32 |
|-|-|-|-|-|-|-|
| `parMap` | 165 ms | 83 | 42 | 21 | 21 | 14 |
| recursive fork-join sum, 4M elements | 48 | 24 | 13 | 6 | 5 | 5 |
| `parSort`, 8M doubles | 599 | 302 | 154 | 83 | 49 | 35 |

One thread is 165 ms against the serial loop's 162, so the abstraction is
free; eight is 21 against rayon's 20 and against the `worker_threads` program's
44, which is the thirty lines of second file, `workerData` wiring and message
count this surface replaces. `join` at eight is level with rayon's 6, and
`parSort` at eight is 83 against rayon's 65 and the sequential sort's 633.
`TSLLVM_PAR_THREADS` is rayon's `RAYON_NUM_THREADS` under this project's name,
and `benchmarks/threads/run.sh` pins both to eight.

**What a body may touch is read off the bodies it reaches**, in
`Builder::check_parallel` once every body in the program is built, so a call
into a function can be followed and a recursive `join` can be written. Four
things are refused, each naming what it found and the function it was reached
through: assigning a module binding, reading a counted one that was not handed
to the threads, writing through a captured cell, and a call the walk cannot
follow. Reading a module global is a plain load, and the call site shares a
counted one first. A body may allocate, the arena being per thread, and it may
call a blocking syscall, `readFileSync` needing no loop. A captured environment
is borrowed rather than owned (`Body::env_borrowed`, `rc::mark_env_borrows`):
the callback is written at the call, so the closure has exactly one use and the
lowering holds it across the call, which is what stops every slice running
`ts_array_dup` on one header at once.

**A body may throw.** Every kernel and thunk calls the lifted body under a
landing pad, an exception raised on a pool thread stops there, and
`ts_par_run`, `ts_par_join` and `ts_par_scope_close` raise it again on the
thread that started the call once every slice is in. It crosses as a move with
no count either thread can touch, the join being a happens-before. Which error
a call raises is the program's rather than the schedule's: the lowest slice's
(the element a serial loop would have stopped at), `join`'s left half's, a
scope's earliest task's, and `tests/extensions/parallel_throw.ts` is byte
identical to its reference at one, two, eight and thirty-two threads. A half
that throws does not stop the other, because a thief may already be running it
and the task lives on the frame's stack. The lifted lambda is `nounwind` where
it cannot throw, so LLVM deletes the pad and the kernel keeps its 24 `sqrtpd`.
The one cost was making `tsi_exc` and `tsi_exc_ops` per thread, which two
threads raising at once required and which lost a constant fold in
`benchmarks/micro/throws.ts` (268.4M instructions to 314.4M) that a duplicated
pad for the fast edge would win back.

`join` and `scope` run over a work-stealing deque where a task lives on the
stack of whoever pushed it, so a `join` allocates nothing, and the thread
waiting for a stolen task steals on its behalf rather than sleeping, which is
what stops a nest of joins needing a thread per level. The lock is a plain
mutex by measurement: an uncontended `pthread_mutex_lock` is 13 ns against a
`join`'s 96, so a Chase-Lev deque is the thing to reach for once `join` is
cheap enough for it to show. A `join` tree is deterministic and bit-identical
at one thread and thirty-two; a `parReduce`'s partials are one per slice, so
its answer follows the pool's width, which is rayon's property too.
`parReduce` is rayon's reduce rather than JavaScript's and the name says so:
the step has to be associative and `init` its identity. `parMin` tests both
sides for a NaN, `parFilter` is two passes because the order is, `parSort`
splits its merges the way rayon does (which is what took 137 ms to 82), and a
comparator sorts indices so one merge over doubles serves a width and a
pointer both. `parMap` over a counted array answers what the body answers, a
`hint` clause on the table row handing an unannotated lambda the array's
element rather than the receiver's.

`--tsan` holds the claim that no counted value reaches two threads unshared,
and `just tsan` finds its files by what they import. Its first run reported
three races and all three were bugs: two plain reads of a count beside atomic
writes and a wake flag written on every call. `--tsan` and `--sanitize` cannot
both be on, each mapping the whole address space to a shadow of its own.

## What is left

Of `node:worker_threads`, sixteen members are declared and not built, each
needing something this does not have: `stdio` is three streams over a thread
boundary, `resourceLimits`, `performance` and `cpuUsage` are a worker's own
accounting, `moveMessagePortToContext` is a `vm` context, and
`markAsUntransferable` and its neighbours are a bit only `postMessage` reads.
`messageerror` wants a decision, nothing here being serialised. The message types are read off listeners and not off senders.
Which values are shared is a rule about files rather than an analysis over the
field graph, which is exact and coarse. A `MessagePort` crossing a port, and
`Atomics.waitAsync`, are refused by name. Which of two ports on one loop is
drained first is node's own scheduling and is not matched.
