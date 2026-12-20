# Workers, ports and ferrits:parallel

There is more than one thread, and the decision was made knowing what it
commits to. A worker is a `pthread` running an entry point this binary already
has rather than an isolate. The bump arena and the event loop are per thread.
What may cross a thread is a question the type answers before any body is
typed. And the reference count encoding's negative half is the shared count.
Two surfaces sit on that. `node:worker_threads` is node's, with a message
protocol between threads; `ferrits:parallel` is this project's own, where the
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

**A worker's standard output is written by its parent.** Node's worker has
no descriptors of its own: its `process.stdout` is a stream whose chunks the
parent writes from its loop. A worker writing straight to descriptor 1 was
usually behind the parent's first lines only because starting a thread took
longer than printing them, and under load it printed first. A worker's thread
sets `tsi_stdio_forward`, so what its standard streams flush becomes a message
on the queue `exit` travels on, and the parent writes it through its own
stream, forwarding it again where the parent is a worker itself. A line can
then never land ahead of what the parent's current turn prints, and never
after the `exit` (`tests/modules/worker_stdio`).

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

**Shared-nothing, computed rather than annotated: a thread has its own
instance of every module it imports.** That is node's rule, a worker being an
isolate there, and it is kept by two sets the loader computes from the graph.
`Graph::evaluation_order(root)` is the files a thread whose first statement is
`root`'s evaluates, in the order it evaluates them: what `root` reaches for a
value over edges that are not a worker's, each after what it imports, in the
order the imports are written. `main` is that walk from the entry and
`worker.N` the same walk from a worker's file, so a module both import has its
top level in both bodies and runs once on each thread, and two threads that
import two modules the other way round evaluate them the other way round.
`Graph::per_thread` is every file some worker's walk reaches, and a module
binding, a static or a constructor in one of those is emitted
`thread_local(localexec)`, whether or not start-up evaluates the file as well:
the main thread's copy is one more. A global a program declares with
`declare global` is the global object's, so it is per thread too wherever the
program has a worker. An edge the source reaches only for a type is not
walked, `import type` being erased before the program runs, so a file nothing
else imports has no top level on any thread; before this a type-only import
ran the module, and put it ahead of the ones imported for a value. A worker's
edge carries `loader::ENTRY_EDGE` in front of its specifier, so a file may
`import` what it also starts as a worker and the two are two edges. The rule
this replaced refused a worker that reached a module binding start-up had
made, which is every worker in a program that keeps its node modules in one
file. It costs a program with no worker nothing: both sets are empty, and
`tests/modules/basic`, `reexport` and `typecycle` build to the same bytes as
before. `ferrits:parallel`'s pool threads are not threads that evaluate
anything, so a parallel body reading a per-thread binding would read one
nothing wrote, and `Builder::check_parallel` refuses it by the binding's name.
`tests/modules/threadlocal` is two workers on one file reading `1,3,6` twice,
and `tests/modules/worker_module_copies` is a module the main thread and a
worker both import, each seeing its own state and evaluating in its own order.

A worker's file is resolved node's way twice over: `new Worker("./w.ts")` is
relative to the working directory, applied where the compiler is standing so
`ferrits a/main.ts` and `node a/main.ts` from one shell resolve one file, and
`new Worker(new URL("./w.ts", import.meta.url))` is relative to the file. One
function, `loader::worker_arg_of`, reads both. **A file handed over as a value
is found among the ones the program names.** `new Worker(entry, ...)` where
`entry` is a variable, a parameter or what a helper returned has no literal to
resolve, and the loader has no types to follow the value with. What it has is
the spelling: where some `new Worker` is handed a value, every
`new URL("./w.ts", import.meta.url)` in the program that names a source file is
compiled as an entry point, and the emitter writes one row a file,
`{ path, entry, end }`, as it does for worklet modules. `new Worker` then turns
its value into a path, `fileURLToPath` for a `URL` and node's own rule for a
string, and `ts_worker_new_at` finds the row. The class is known to the loader
by how it is written, a name imported from `node:worker_threads` or a member
called `Worker`, so the module may be held as a value,
`new builtin.workers.Worker(entry)`. A path no row answers starts a worker
that fails as node's does for a file that is not there, `online`, then `error`
with `Cannot find module`, then `exit` 1; for a file that is on disk and that
the program named only by a string it computed, that is where this parts from
node (`tests/divergent/worker_file_computed.ts`). `isMainThread` and `threadId`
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
unannotated listener is handed. `crates/ferrits/src/infer/ports.rs` fills it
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
under its own name, one line in `crates/ferrits/src/api/globals.rs`, and a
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
container's element is. A value held as a structural view, which a witness
stands for, crosses as the value behind it: that value copied by the walk
its type's box has, found through the element operations the witness's
table carries, under a new witness over the same table, which both threads
only read (`ts_clone_iface`, `tests/conformance/worker_shared_values.ts`).
So every layout and class a sent or `structuredClone`d type reaches a view
of is boxed while compiling. A box whose type has no walk, a function among them, is `DataCloneError`,
as it is in node; the walk records the refusal in the memo and carries on with
`undefined`, and the entry point releases the partial copy and throws once the
walk is over, because an emitted walk is `nounwind`. A class instance is copied into its class,
which is the one divergence: node's clone drops the prototype so `instanceof`
answers false at the far end, and here the layout is known and a method is
resolved from the static type, so a copy of the fields is a whole instance.
`tests/divergent/clone_class.ts` pins it. A hierarchy dispatches on the vtable
first (`ts.clone.C.X` dispatches, `ts.cloneat.C.X` copies), the way the release
does. Refused: an `Error` subclass (a `MyErr` answered as `Error` would be a
type `tsc` did not give) and a `MessagePort`, whose pair is in the type and
would need two files that never read each other to agree about a third.

**A union of layouts is copied as whichever member the value is**, node's
clone having no limit on which object it is handed. A union told apart by a
discriminant is a pointer to a member's layout with that layout's number in
its header, so `ts.clone.U` is a switch on the number and each arm is the
member's own walk, the mirror of the release beside it. A union with no layout
in common is a word with the member's tag in its low bits, and its walk
switches on the tag, copies the member by its type and puts the tag back; a
`number` keeps a cell there and its copy is a second one. A
`boolean | undefined` property is a cell of its own too, which
`ts_clone_box` copies. As a whole message a union of the second kind is
widened into the `unknown` it would arrive as, member by member, and so is a
value the runtime lays out, a `SharedArrayBuffer` or a `Map`, whose counting
operations are the runtime's and carry no id to be read by. The far end reads
a union out of the cell by asking it for each member in turn: the one it holds
exactly, and failing that the first member a layout that went in under
another type has the properties of, read field by field, since two files each
declaring one interface are two layouts. A union told apart by a discriminant
is read by that discriminant. The union and each member go over as they
arrived, and an object of any other type is built into the member its
discriminant names. It is never handed over as it is: which member a value is,
is the number in its header, and an object laid out like a member still
carries its own. So a question sent as a value its declaration narrowed to one
member, or as a literal with no type written on it, is read at the union the
far end names (`tests/modules/worker_member_message`). A cell holding none of
them is the `TypeError` any assertion that lied is. A literal that opens by
spreading a
union, `{ ...question, id }`, is one layout for each member, switched on where
it is built as the rest of a union is (`tests/modules/worker_union_messages`,
`tests/conformance/clone_unions.ts`). A view over a buffer on the transfer
list arrives over the moved bytes at the length it had, which the transfer
files before the buffer moves and its views on the sending side read empty.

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
that end, or with its close. A `once` listener handed its message is a
listener lost, so a worker whose whole body is `parentPort.once("message",
...)` exits after the one, and a worker's handle holds its parent's loop until
the thread has gone whatever its port does, which is what leaves the parent
there to hear `exit` from a worker that closed `parentPort`
(`tests/modules/worker_start_failures`).

A port has node's two spellings. `on("message", (m: T) => ...)` is handed the
value; `onmessage` and `addEventListener("message", ...)`, which every worklet
and every page writes, are handed a `MessageEvent<T>` whose `data` is it. Both
are one list, so listeners run in the order they were registered whichever way
each was written, and an `onmessage` assigned twice keeps the place the first
assignment took. `MessageEvent<T>` is its own type rather than the socket's
`MessageEvent`, whose `data` is text or bytes by the socket's `binaryType`: here
it is what crossed, and `crates/ferrits/src/infer/ports.rs` reads the `T` off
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
`grow` refuse. It crosses as `workerData` or in a message, and either way it
is the buffer itself that arrives, its copy being a reference.

**`workerData` is a message a worker is handed at birth.** Whatever may cross
a port may be it, and it crosses the same way. `new Worker` is three steps:
the worker with no thread under it yet (`ts_worker_new`), the value copied to
it by the helper its type picks, and the thread (`ts_worker_run`). The copy is made on the thread that
starts the worker and is the worker's from then on, so a copy that throws
`DataCloneError` leaves a worker that never ran. What the worker reads is
node's `any`, the `unknown` cell a message of that value would have been, made
once so every read is the same object, `null` on the main thread and
`undefined` in a worker handed nothing; `workerData as Config` is the checked
read a listener's annotation makes. Where every `new Worker` naming a file
writes one type the read is narrowed to it in that file, which is what keeps
`new Int32Array(workerData!)` over a `SharedArrayBuffer` a program `tsc`
accepts and this does too (`tests/modules/worker_file_by_value`,
`tests/leaks/worker_data.ts`).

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

**What every thread reads is persistent from the start.** `process.argv` and
`process.env` are built once by the main thread and read by every worker's top
level, so their strings are persistent like the array and the table that hold
them; with thread-local counts two workers' increments raced and freed one of
them under a compiled checker every few runs. The same goes for anything a
thread writes to a value others can see: a string's cached hash is stored with
a relaxed atomic, a table's walk count moves atomically unless the table is
the thread's own, and `publish` makes an already shared value persistent with
an atomic store and leaves it so if the publish is refused, because restoring
a count other threads have since moved is the one undo that is wrong.

## Published graphs cross by reference

A message is a copy because two threads must not count one object with
thread-local counts. A graph nobody will write again needs neither the copy nor
the count, and `ferrits:threads` is the surface that says so: `publish(v)` marks
`v` and everything it reaches immortal and immutable, and from then on it
crosses a port, `workerData` included, as the pointer it is.
`sharesPublishedGraphs` answers `true`. The contract is scriptc's
`@scriptc/threads`, and that specifier resolves here (`PACKAGE_REPLACEMENTS` in
`crates/ferrits/src/api/mod.rs`) ahead of the Node.js fallback the package ships,
so a program written against it, tsc-ts's parallel parse and check, compiles
unchanged.

**Immortal is the count encoding's zero.** A dup or a release of a published
object is the one comparison every count already pays and never an atomic,
however many threads read it. That is what a tree walked by eight checker
threads needs, a shared count making every borrowed child a locked
read-modify-write on a line every thread touches. What says *published* rather
than merely persistent is the colour bits reading white, since a stack object
and an emitted constant are persistent too and both read black. A published
layout or table also loses `TS_TRACED`, and an array gains
`TS_ARRAY_PUBLISHED`, so the cycle collector never walks into one from an
object it is trying. A count of zero cannot do that job: the trial decrement
takes live counts to zero and back, and testing for zero there lost a third of
a tree's nodes in the first version of this.

**The walk is the emitter's**, one function per type (`publish_symbol` beside
`share_symbol` and `clone_symbol`): a class in a hierarchy by its vtable, a
union by the layout number its member wrote, a sum by its tag, a table and a
set by their entries. Static types say more than a graph holds, tsc-ts's
`SourceFile` reaching a `Uint8Array` through four classes of checker state, so
a value the contract does not allow is refused only where one is present, with
node's words (`Cannot publish a Uint8Array object`). The walk is all or
nothing: each mark goes on an undo log, and a walk that refused anything puts
every mark back before it throws, which is one pass where checking first would
be two and a memo.

**A clone stops at a published object**: the emitted record, class and union
copies test the two header words in one 64-bit load and hand the object over
as itself, and the runtime's array, table and set copies do the same. A program
that never publishes pays nothing, the test being emitted only where something
is.

**Stores are guarded** where they may land in a published object: every
layout, array, table and set a published type reaches, a class's subclasses
included (`Analysis::publish_guarded`). The guard is one call before the store,
inlined at `--release`, and it throws node's frozen-object `TypeError`: `Cannot
assign to read only property 'x' of object '#<Point>'`, `Cannot add property 3,
object is not extensible`, `Cannot modify a published Map`. A constructor's own
`this` is unguarded, being the object under construction. A store through a
structural view of a published class is not guarded yet.

A 265,720-node tree handed to a worker in `workerData` and counted there takes
12 ms published and 64 ms copied, the publication walk included
(`tests/modules/publish_graph` is the fixture, with a Node.js stand-in for the
package so node runs it too).

## ferrits:parallel

Seventeen members over two halves, declared in
`crates/ferrits/src/api/parallel.rs` and lowered by
`crates/ferrits/src/build/lower/parallel.rs`. The data-parallel half is `parMap`,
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
`FERRITS_PAR_THREADS` is rayon's `RAYON_NUM_THREADS` under this project's name,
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
A worker's file the program names only by a string it computes is not in the
binary, and a `data:` URL is refused where the worker is made. A message whose type is
declared once in each of two files is two layouts, read into each other
field by field, which stops at a property holding an array of such layouts.
A union that is a whole message may not have an array among its members,
there being one tag for every array in the cell it crosses as. A
`MessagePort` crossing a port, and `Atomics.waitAsync`, are refused by name.
Which of two ports on one loop is drained first is node's own scheduling and
is not matched.
