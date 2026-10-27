# The runtime a server needs

The C runtime a compiled program links occupies the position libc does for a C
program. This document is the half of it a server stands on: the event loop
and the poller under it, the threadpool that absorbs the syscalls POSIX has no
asynchronous form of, files, sockets, the HTTP server, the request body, the
Streams Standard, `URL`, and the strings and bytes all of them move. The one
decision every part of it rests on is the compatibility contract in
[contract.md](contract.md): the observable result is node's, and how it is
produced is ours. Node's threadpool size, its stream machinery, its buffer
strategy and its syscall choices exist because a JIT on one thread had no
other option, and none of them binds this runtime. What does bind it is
output, property order, promise and timer ordering, exit status, and the text
of an error a program can print. Everything below keeps those identical and
changes whatever else pays, and every claim that something pays comes with the
measurement that made it.

The second decision follows from the first. Where node's own surface is an
`EventEmitter` because a single-threaded JIT had nowhere else to deliver bytes,
the surface here is promise-shaped and carries a name node does not have:
`node:net/promises` beside `node:net`, `serve` beside `createServer`. A name
node has behaves the way node's does; a name of this project's own is free to
answer a promise, refuse a malformed request with a 400, or close its
connections when asked to close. An unsupported construct is a compile error
naming it, never an approximation.

## The loop, and what one turn of it does

`TsLoop` in `runtime/async.c` owns the scheduler state, a `TsPoll` and a
`TsQueue`, so a second loop is a struct rather than a rewrite, and there is one
per thread ([threads.md](threads.md) is where a worker gets its own). Async
bodies are state machines rather than threads: the compiler splits a body at
every `await`, the locals live across one are spilled into a heap frame, and
resuming is a call to the same body that switches on an integer. A task
therefore owns no stack and switches no context; what is left of it is a
function pointer, a frame and the promise it settles. [concurrency.md](concurrency.md)
is the rest of that half, including the timer heap and the ordering rules.

`pump_once` is one turn, and it returns as soon as it has made progress so that
its caller can look before it waits again. In order: the `process.nextTick`
queue to exhaustion, since node drains it before anything else and a tick
queued from a tick joins the same drain; then one microtask, which is what puts
the microtask drain between two timer callbacks the way node does. Then the
check phase a poll owes, which is below, and then every
completion the threadpool has posted, on this thread. Each of those settles a
promise and puts its waiters on the ready queue without resuming any of them.
Having run a completion is progress and the turn ends there, because what it
settled may be exactly what the caller is waiting on. Without that rule a
completion that registers a descriptor is followed, in the same call, by a wait
on that descriptor with the answer already in hand: `await serve(...)` at a
module's top level hung on precisely that, and only sometimes, since a loop
that stole the work instead ran its completion inline.

The check phase is one `setImmediate` callback at a time for the same reason,
and it comes ahead of the completions wherever a poll has delivered since it
last opened. Completions are the poll phase's, and node runs every immediate
queued by then before it polls again. Taking completions first whenever one
was there made the order a race: a callback that queued an immediate and then
more work for the pool saw that work's callback first if the work finished
before the loop came back round, which is `stat 2 | immediate 1` for node's
`immediate 1 | stat 2` on a busy machine
(`tests/conformance/immediate_before_next_poll.ts`). For the same reason one
lot of completions is the list as it stood when the loop asked, taken whole
before any of it runs, which is libuv's `uv__work_done`. A build with no
threads runs the pool's work where it is submitted, so a completion that
queued more met it finished in the same pass: a stream's open, finding the
stream destroyed, closed it, and `close` came ahead of an immediate queued
before either (`tests/conformance/stream_destroy_error.ts` in a browser
build). Then the deadlock check,
which asks whether anything is ready, watched,
pending on a timer, or in flight on the pool, and returns if nothing is, which
is what `ts_await` turns into exit status 13 for an unsettled top-level
`await`. Then the wait, on the earlier of the next timer and a descriptor,
asking `ntimers` rather than `timers`: the heap's storage stays allocated after
the last timer fires, and asking the array whether a timer was pending once
made a loop that had ever used `setTimeout` skip every wait and spin a core.
After the wait, the events are delivered, the next check phase opens with the
queue as it stood, and one timer fires.

Two things happen at the edge of the wait. `tsi_http_flush_held` runs
immediately before the loop would sleep, because that is the moment holding a
batch's answers stops being free: everything that could have added to the batch
has run. And with no timer pending and no descriptor registered, the loop takes
back one piece of work the pool has not started and runs it on its own thread.
A completion is the only thing that could have woken it, so running the work
here delays nothing, and what it saves is both thread hand-offs, around fifty
microseconds a call and most of what a small file operation costs. It takes one
item so that several submitted together still get the pool's parallelism, and a
loop with a socket or a timer never takes the path, so a server keeps its
guarantee that the loop never blocks in a syscall. Measured on the machine this
was written on it fires on every call and saves nothing, because the syscalls
are the whole cost there; on a machine whose syscalls are a microsecond it is
the difference between three microseconds and fifty. A spin on the completion
queue was tried beside it, for the case where a pool thread got there first,
and removed: with the work itself costing forty microseconds of syscalls the
spin expires every time.

`stdout` is line-buffered whatever it is connected to, which costs a write per
line to a pipe and is what node pays. libc's default block-buffers anything that
is not a terminal, so a server that printed its port and then served for an
hour showed nothing for that hour, and no test could see it because every
program in the repository exits promptly and exiting flushes. The conformance
gate now reads the output of a program that is still running.

## The poller: kqueue and epoll behind one interface

`runtime/poll.c` and `runtime/poll.h` are the loop's second wakeup source, and
`runtime/probes/readiness.sh` is what settles the platform questions they rest
on, on any machine before the answers are trusted there. A `TsPoll` is a field
of the loop rather than an allocation, and a zeroed one is a valid unopened
poller: a program that never registers a descriptor never opens a kqueue, and
its waits stay the `nanosleep` they always were. Registering opens it. Work
handed to the pool registers nothing and its completion arrives through the
wake, so `tsi_pool_submit` opens the poller itself, or a program that only read
files would post a completion to a poller nobody could wake and sleep for ever.
The wake is `EVFILT_USER` on kqueue and an `eventfd` on epoll.

`tsi_poll_set(p, fd, was, mask, tag)` is the registration, the change and the
removal in one call. The caller passes `was` because it already knows: a
watcher holds its own interest and is the only thing that changes it. That
keeps the poller free of a table keyed on descriptors, which would be a second
lifetime to get wrong beside the one that already exists. The two backends disagree about how
a change is spelled, kqueue registering a filter per direction and epoll
modifying one registration, and the call hides that. On kqueue the add goes
before the delete, so a failure leaves the registration as it was rather than
half changed. `watched` counts descriptors rather than calls, so a socket
watched both ways is one reason to keep waiting and not two.

The poller is level-triggered, so a descriptor left registered with nothing
waiting on it reports ready on every pass and spins the loop at full tilt.
Dropping to a mask of zero the moment an operation finishes is what every
caller owes for that, and it is what a promise-shaped API pays that a
callback-shaped one does not: node keeps a socket registered because it always
has somewhere to deliver the bytes. It costs an `epoll_ctl` per operation that
had to wait. Edge-triggered would be faster and requires draining to `EAGAIN`
on every event, and a missed drain is a hang that appears under load and
nowhere else, so it was declined.

The platform answers, each of which the probe measures rather than assumes:

- A refused connection arrives differently. kqueue reports the socket writable
  with `EV_EOF` set; epoll reports neither, only `EPOLLERR`. A socket layer
  that waits for a writable event to complete a connect hangs on Linux, so both
  paths read `SO_ERROR`, and `TS_EV_WRITE`, `TS_EV_ERROR` and `TS_EV_EOF` all
  wake a pending connect. `tests/extensions/echo.ts` ends with a refused
  connection and is one of the programs `just linux` runs in the container,
  which is what proves the epoll half.
- A read event and an end-of-file arrive together when the peer half-closed
  with bytes still unread, so a reader drains before it treats the EOF as done
  or loses the tail of every response. `EPOLLRDHUP` is asked for, since it is
  not implied by `EPOLLIN` and a peer that shuts down its write side is
  otherwise silent. `EPOLLERR` arrives whether or not it was asked for, and a
  caller that ignored it would spin on a closed socket.
- `avail` is a byte count on kqueue and -1 on epoll, so nothing may depend on
  it.
- `epoll_wait` takes whole milliseconds and `poll.c` rounds up, because
  truncating a 0.4 ms wait to zero spins until the deadline passes. A
  sub-millisecond wait measured 0.62 ms there against 0.50 ms on macOS.
- A failed registration is reported through `errno`, because the change call
  passes no event list. Passing one meant a registration also collected
  whatever was ready and threw it away, which became a hang the moment a
  completion registered a descriptor: the pool thread's wake was pending, the
  `kevent` that armed the listening socket consumed it, and the loop slept on a
  promise that had already settled. `runtime/tests/poll_test.c` fires a wake
  with nothing waiting, makes a registration, and requires the wake to still
  arrive.
- An interrupted wait is resumed against the deadline it started with rather
  than restarted, so a stream of signals cannot stretch it.
- A batch is at most 64 events on the stack, and the loop asks for 32.

What a tag is decides how an event is delivered. It is never a bare descriptor,
because an event can name a watcher closed earlier in the same batch, so it is
a counted object whose kind `deliver` switches on: an HTTP connection, a UDP
socket, a DNS query, a readline reader, a pipe source, a postgres connection,
the child reaper, and by default a socket watcher. `deliver` takes a reference
on every tag in the batch before it handles any of them and releases them all
afterwards, which is what lets every handler release the poller's own
reference in the middle of an event without the next event reading freed
memory.

The kqueue changelist could ride into the next wait instead of spending its own
`kevent` call, which would make a registration free; it complicates error
reporting, because that then arrives through the event list, and it is not
built.

### The Linux half runs in a container

Everything here was written on macOS, so the epoll branch, the feature macros
glibc needs and the link line all rot silently. `just linux` builds a Debian trixie
image, runs the readiness probe and the C tests in it, and runs compiled
programs whose output has to match what the host produced for the same IR. It
is part of `just ready`.

The image is glibc because that is what gets deployed. Alpine was the first
attempt, and musl hid a missing `libc++abi` behind a stack-protector relocation
error that was not the real problem. Trixie rather than bookworm because
bookworm's clang 14 predates `-std=c23`.

Four things lived only there. Pinning `-std=c23` sets `__STRICT_ANSI__` and
libc then hides `clock_gettime`, so three units did not compile, and `usleep`
left POSIX in 2008 and is hidden by the same rule. `_POSIX_C_SOURCE=200809L`
asks for POSIX 2008; glibc still guards `realpath` behind
`__USE_XOPEN_EXTENDED`, which that does not set, so `_DEFAULT_SOURCE` is the
Linux counterpart of `_DARWIN_C_SOURCE`, and `_XOPEN_SOURCE=700` is what
`pty.c` needs beyond both. Those are one list, `C_FEATURE_MACROS` in
`crates/tsllvm/src/runtime/objects.rs`, because they used to be literals in the
build path and absent from the ABI check, which is how the check could not
compile `poll.c` on glibc while every other gate was green. The unopened-poller
fallback had been added to the kqueue half twice and the epoll half not at all,
which would have spun a core on every timer. And `__gxx_personality_v0` is in
`libc++abi` on macOS and `libstdc++` on Linux, so a compiled program did not
link at all; `runtime/personality.c` is the routine the landing pads name now,
and neither library is asked for it ([unwinding.md](unwinding.md)).

## The threadpool, and which syscalls go to it

POSIX has no portable asynchronous file I/O, so a `readFile` that answers a
promise means a thread doing the blocking read and a way to get the answer
back, and that way is the poller's wake. `runtime/pool.c` is four threads,
libuv's default and the number a file workload saturates well before it
saturates a disk; it is not per core, because these threads are blocked on a
syscall rather than running and more of them buys queueing rather than
throughput. They start on the first piece of work, so a program that never
reads a file never has four threads it did not ask for. One pool serves the
whole process, the way libuv's does, and the completions are per loop: a thread
finishing work posts it to the queue of the loop that asked, before the wake so
that a woken loop finds the work rather than an empty queue, and wakes that
loop and no other. The pool is one mutex and one condvar signalled per submit,
which is libuv's shape and is not the bottleneck at four threads doing file
I/O; per-worker queues with stealing, which is tokio's shape, would matter if
it were.

The rule in `runtime/pool.h` is not advisory. `run` executes on a pool thread
and `done` on the loop thread that submitted it, and nothing `run` touches may
be a counted value: the bump allocator is one unlocked global, so a `TsString`
built off the loop thread is a data race that `--rc-check` cannot see and the
sanitiser will not reliably catch. Plain bytes cross, and the counted value is
built in `done`. The one place a pool thread sees a counted pointer is
`writeFile`, which reads the string's bytes where they are with the count
raised on the loop thread; what the rule forbids is allocating off the loop
thread, and copying to obey the letter of it would double every write.
`tsi_pool_submit` sets `home` itself, because a caller that forgot it crashed a
pool thread rather than its own. `outstanding` is counted before the work is
queued, because a thread can finish and post the completion before the submit
returns, and a loop that saw zero in between would call itself deadlocked.

What goes to the pool is every `node:fs/promises` call and the name lookup a
socket needs. Everything else a socket does is a non-blocking syscall on the
loop thread the moment the descriptor says it can, so there is no hand-off, no
second thread near a counted value, and no copy. `crypto.subtle` goes to the
pool too, for an ordering reason [crypto.md](crypto.md) gives.

On Linux `io_uring` would remove both hand-offs and chain an open, a read and a
close into one submission whose completion arrives on a ring the loop's epoll
already watches. It has no equivalent on macOS and is not built.

## Files

`runtime/fs.c` is the promise half, and every function in it is the same three
pieces: `ts_*_async` allocates a work item and copies its arguments into plain
memory, `*_run` does the syscall on a pool thread and records an `errno`, and
`*_done` runs on the loop thread and builds whatever the promise settles with.
The synchronous half in `crates/tsllvm/src/api/fs.rs` is the same syscall run
on the thread that asked, reporting the same way, and the callback half is
`readFile(path, cb)` and its neighbours, each of which is the promise half plus
a continuation. That continuation is not a microtask: node's is a poll-phase
callback whose `nextTick`s run before a `then` queued beside it, so it is
flagged as one and `tests/conformance/fs_callback_order.ts` holds the four
orderings against node and bun. The options form of a callback, `readFile(p,
{ encoding }, cb)`, is not declared: the options change what the value is, and
the table can say what a member answers as a rule and cannot say what a
member's callback takes, so `fs/promises` is the built way to ask for either.

The surface is every export node has, each either built or declared and named.
`readFile`, `writeFile`, `appendFile`, `unlink`, `rm`, `rmdir`, `mkdir`,
`access`, `rename`, `copyFile`, `cp`, `readdir`, `stat`, `lstat`, `statfs`,
`open`, `chmod`, `chown`, `lchown`, `link`, `symlink`, `readlink`, `realpath`,
`truncate`, `utimes`, `lutimes`, `mkdtemp`, `opendir` and `glob` are built. `Stats` and
`FileHandle` are counted types built by the completion on the loop thread,
declared in `crates/tsllvm/src/api/stats.rs` and
`crates/tsllvm/src/api/filehandle.rs`, and neither needed a helper per member:
a `Stats` is fourteen numbers behind one accessor and seven mode tests behind
another, with the index and the `S_IFMT` value passed as constants by the
table. `{ bigint: true }` on any `stat` answers node's second class, a
`BigIntStats`, and it is a second surface over the same object rather than a
second object: `TsStats` keeps the ten integers and the four `timespec`s as the
kernel answered them, so `Stats` reads an inode as the 53 bits a double holds
and `BigIntStats` reads all 64, and a time past 2262 is exact where its
nanoseconds no longer fit a word. Which class a call answers is a result type,
so the flag is known while compiling, written out or a literal type in the
options' own, and a `bigint` the run decides is refused by name; held as a
value, `stat` is the call that wrote no options.
`watchFile` still refuses the flag by name, a listener's parameters being
declared rather than read off an option, and the callback forms take no options
for the reason above.
A `FileHandle` owns its descriptor. `close` gives it back and the drop
closes it too, so a program that forgets to close one does not leak a
descriptor per call, which is the failure that takes a process down rather than
growing it, and `tests/leaks/fs_promises.ts` opens one per turn and never
closes it. Its `read`, `write`, `readv` and `writev` answer `{ bytesRead,
buffer }` and its siblings through `crates/tsllvm/src/api/record.rs`, which
hands the runtime the counting operations for a layout it never names; that is
how `statfs` answers eight numbers too. `opendir` answers a `Dir`, a builtin
type rather than a layout, and `for await` over one is the same step pair a
stream and an async generator answer. `createReadStream` and
`createWriteStream` take the handle's descriptor, so `fh.fd` is -1 afterwards
and every later operation is node's own "file closed". The `Temporal.Instant`
getters on `Stats` are declared in TypeScript beside `Temporal` itself rather
than in the table ([temporal.md](temporal.md)), and `atimeNs` and its siblings
are the numbers under them.

### `glob` is node's walk, transcribed

`fs.globSync`, `fs.glob`, `fsPromises.glob` and `path.matchesGlob` are
`runtime/glob.c`, and both halves of it are node's own rather than a glob
written from the description of one. The matcher is minimatch with the options
node's `createMatcher` gives it: braces expanded first, each segment parsed
into the tree its extglobs make, and a segment that is not a plain string
turned into the regular expression minimatch writes for it, which this
runtime's `RegExp` compiles. The walk is `lib/internal/fs/glob.js`: a stack of
directories, each with the positions of each pattern that have reached it.

What it replaced was a bitset over segments that pruned as well and agreed
with node on every pattern it had been tried on. Held against node on a tree
with more than one directory at a level it answered a different order for
most patterns, level by level where node stacks a directory's children and
walks the last one first, and a different set for `..`, a trailing `.`, an
extglob, a backslash and `.*/**`. A program prints what it is handed, so the
order is behaviour, and a second algorithm that reproduces a stack's order in
every case is harder to believe than the first one copied. That includes its
caches, which is where the stranger answers come from: an entry node has made
once is the object it hands out every time after, and it renames one in place
where a pattern reaches a directory as `..`.

Two runs against node 26 hold it besides the fixtures. `path.matchesGlob` over
fifteen thousand generated patterns, nested extglobs and POSIX classes among
them, and twenty-eight hundred walks of a tree with links in it, a third of
them through the generator, under `exclude` and `withFileTypes`: every answer
and every order identical.

minimatch answers `*`, `*.ext`, `??`, `*.*` and `.*` without its regular
expression and so does this, so the common pattern never reaches the engine.
The dependency is still why `glob.c` is a unit of its own: `fs.c` naming the
engine would link it into every program that opens a file.

The asynchronous forms are the same walk as a body that stops. C has no
generator, so node's two are one function that returns at each read of the
tree, at each result and at each turn an `await` of nothing costs, and is
entered again where it left. Reads go to the pool and everything else stays on
the loop thread, the program's `exclude` function included, which is node's
own split. The turns are counted rather than skipped because a program
awaiting beside the loop sees them: between two results out of one directory
there is no read, and what runs in between is exactly what node lets run.
`tests/conformance/fs_promises_glob.ts` starts such a program inside the loop
and holds the interleaving.

`followSymlinks` and `maxDepth` are refused by name, and so is a
`withFileTypes` that is not written out: it is a result type, and node's own
declarations answer `Dirent[] | string[]` for the rest. An argument of the
wrong type is a compile error here, so node's `ERR_INVALID_ARG_TYPE` for one
has no way to be reached.

### Bytes and strings, decided by the encoding

`readFile(p)` answers a `Buffer` and `readFile(p, "utf8")` a string, which is
node's rule: the encoding decides, and one declared parameter cannot say
either, so each member is a rule that reads what it was handed and a lowering
that picks between three helpers. The encodings are `Buffer.prototype.toString`'s,
so hex, base64, latin1 and UTF-16 all read the way node reads them without a
second implementation of any of them; an encoding that is not one of them is a
compile error naming it, where it used to be type-checked and dropped. The
write pair takes a string or any typed array, and a typed array's underlying
bytes are what is written, so a `Float32Array` of ten is forty bytes.

A string read is a decode, and node replaces each maximal invalid subpart with
U+FFFD. The rule is the one that is easy to get wrong: one replacement per
maximal subpart, not per byte and not per sequence. `c3 62` consumes only the
`c3`, so the `62` survives; `c0 af` is two, because `c0` is never a lead and
`af` is then stray; `ed a0 80` is three, because a surrogate cannot be spelled
and each byte after the rejected lead is stray in turn.
`runtime/tests/utf8_test.c` holds eighteen cases taken from node's own
answers. The pass that validates is the pass that counts the UTF-16 length, so
a file that is valid pays nothing for the check, and it runs on the pool thread
where the bytes already are.

### Options are values, and so are a module's functions

An options object is a value like any other: written at the call, held in a
variable, taken as a parameter, chosen by a condition, spread from another.
`crates/tsllvm/src/build/options.rs` is the one reader every option of
`node:fs` goes through, and how an option is read follows from where compiling
can see it. Written out with every name written, it is read where it stands
and no object is made, which is what a call has always lowered to. Held in a
value, it is read off the value's type. A member typed `true` or `"utf8"` is a
constant whatever variable holds the object, which is also what `tsc`'s
overloads key on; one typed `boolean` or `number` is a load off the layout;
and one that may be missing, or held in an object that may be, takes node's
default where it is. So `recursive`, `force`, `mode`, `flag` and the name of
an encoding may each be decided as the program runs. An option that is a
result type may not: `withFileTypes`, `bigint` and whether a read has an
encoding at all are literals in the type or the call is refused by name, and
`@types/node` agrees, having an overload for each literal and for the rest
none, or a union nothing here reads.

A type says what a value has and never what it lacks. A slot of one layout may
hold a wider one by the prefix rule, and node would read the option off the
wider object, so a read of a name the slot's layout does not have and a layout
held in its place does is refused by name, as a spread of such a slot is
(`tests/types/options_wider_layout.ts`). A record and an `unknown` name no
members at all and are refused the same way.

Reading options this way found two that were being dropped. `writeFile` took
`mode` and `flag` and applied neither, so `{ flag: "wx" }` overwrote a file
that was there; both reach the `open` now, with node's refusal of a spelling
that is no flag and of a mode that is no mode. And `mkdir` under `recursive`
answers the first directory it had to make, where this answered nothing.
`mkdir_walk` in `runtime/fs.c` is node's `MKDirpSync` for that reason: the path
is tried whole and a missing parent is put back to be tried first, so the
first `mkdir` to succeed is the answer, which a walk making each prefix in turn
could only find by asking a second question of every one.

The lowering is written against its arguments rather than against the call
expression, `Lower::Args` in the table, because two more callers have no call
expression to give it. A function of the module read as a value, `const mk =
fsp.mkdir`, is a function over the member's parameters, its options the layout
`api/record.rs` names for it with every member optional. A member whose result
an option decides is, as a value, the call that wrote none, a function having
one result. And a module where an interface is wanted, `const io: Io = fsp`,
is one more receiver of a witness (`build/witness.rs`). A namespace holds
nothing, so each entry is the function of that name called with the method's
own parameters, the options among them read off the types the interface gives
them, which is why `recursive: true` behind an interface costs nothing as the
program runs. `api/typed.rs` answers what such a call is from types alone, to
the relation deciding whether the module fits, and the relation keeps the
answer for the builder writing the entry (`Analysis::module_methods`). The
builder cannot ask again: a string literal type is erased once checking is
over, and `readFile(p, encoding: "utf8")` is by then a read whose encoding is
any text. For the same reason an option typed as one string is a constant to
the rule and a value to the lowering, which reads the name as the program
runs and picks nothing by it. `tests/conformance/module_as_interface.ts` is
one body run through the module and through an object making the same calls
blocking.

What is left reads a literal still. `glob` evaluates its options in the order
they were written, `watchFile` and the stream constructors refuse theirs one
by one, and a write held as a value has no type for its data, a string or any
typed array being a union the table cannot spell. Every other module's rules
read the call's syntax, so their helpers, which go through the same reader,
take options held in a name only where the rule beside them asks nothing of
the literal.

### The error table is libuv's

The message a rejection carries is node's, and node's is libuv's rather than
`strerror`'s. They disagree: `EEXIST` is "file already exists" in one and "File
exists" in the other, and `EPERM` is lower case in one and capitalised in the
other. `util.getSystemErrorMap()` is where the table at the top of `fs.c` came
from. The socket errors are in it because a failed connect prints the same way,
and the sync half reads the same table. So `ENOENT: no such file or directory,
open '/x'` is what both halves say, where the sync half used to say `ENOENT:
cannot open '/x': No such file or directory`. The syscall named is node's too:
`truncate` reports against `open`, `readdir` against `scandir`, `utimes` against
`utime`. The form differs per call as well: two paths for `copyfile` and
`rename`, no path at all for a failed read through a `FileHandle`, and errors
of node's own rather than the syscall's for `rm` and `cp` on a directory and
for any operation on a closed handle, which answers "file closed".
`tests/conformance/fs_promises.ts` checks every one of them.

The error is node's as well as the words. A failed call throws or rejects
with an `Error` carrying `errno`, `code` and `syscall` and whichever of a path
and a destination, an address and a port, a host name or a process's
arguments the call had, in the order node sets them. The class behind it is
`ErrnoException`, which `infer/decl.rs` makes beside the six ECMAScript error
classes, only for a program that reaches a module raising one, and which a
program names only as `NodeJS.ErrnoException`: its name is `Error` and it
prints as one. The runtime builds it through `tsi_system_error` in `fs.c`
from offsets the emitter hands over at startup, so the layout stays the
compiler's, and a field the call did not set is not a property: `in` answers
false for it and the printer leaves it out. `"code" in e` over an `Error`
asks which class the object is, so the branch reads `e.code`.
`tests/conformance/system_errors.ts` holds the files, `chdir`, a refused
connection, a process that never started and `fetch`'s `cause`.

Which node is the reference is pinned in `mise.toml`, at 26.10.0, because the
answer moved: node 26 names the path in a failed `read` and node 22 does not,
so the same program was identical to one and not the other. The gate resolves
that pin itself rather than trusting the shell's `PATH`.

Three divergences were in code that predated the table. `readFile` of a
directory answered the empty string, because `fseek` to the end of one reports
a size and `fread` then reads nothing without failing; reading through `open`,
`fstat` and `read` makes it the error node reports. `readdir` answered the
order the filesystem kept, where node reads a directory through `scandir`,
which sorts with `strcmp`, and both halves sort now; bun does not, so a
fixture that prints one sorts it itself. And the encoding argument was accepted
and ignored.

### What each optimisation was worth

None of these changes an observable result, which is why they are allowed.
The three benchmarks are `benchmarks/micro/readfile.ts`, `readmany.ts` and
`writefile.ts`, written before anything was changed, and their inner-loop
milliseconds are medians of seven on macOS at a load average of 2.5, against
the `mise.toml` pins:

```
case         tsllvm    bun   node
readfile         60    126    106     100 reads of 8 MB, as text
readmany         95    118    116     2000 reads of 2 KB
writefile        61     64    134     100 writes of 4 MB
```

Node's columns were 182, 178 and 130 when this was first measured, under node
22; node 26 reads the same eight megabytes in 106 ms and the two thousand small
files in 116, and nothing here got slower over the same period. What each change
was worth is still what it says; what the comparison is against is a faster
engine.

- The read was `fopen`, `fseek`, `ftell`, `rewind`, `fread` and is `open`,
  `fstat`, `read`: fewer syscalls, no `FILE` buffer, and a directory becomes the
  error node reports.
- The bytes were copied twice, malloc'd on the pool thread and copied into a
  bump block on the loop thread. A string can own a `malloc` buffer
  (`TS_STR_OWNED`), so the pool thread fills the buffer the string keeps and the
  loop thread wraps a pointer.
- `fstat`'s size is believed. Reading until `read` answers zero costs one more
  read than there were bytes, and making room for it grew the buffer to twice
  the file and trimmed it back. Only a file with no size to believe grows: a
  pipe, or a Linux `/proc` entry, which reports zero and then hands over
  kilobytes.
- A large buffer is kept rather than given back. `malloc` of a few megabytes is
  a fresh anonymous mapping, and every page is zero-filled by the kernel before
  the read overwrites it. Reading into a buffer already faulted in measured
  13.3 ms against 23.1 for twenty 8 MB reads. Blocks from 64 KB therefore go
  through a small locked cache in `runtime/core.c`, bounded per block at 32 MB
  and in total at 64 MB.
- The UTF-16 length is counted on the pool thread, eight bytes at a time. Byte
  at a time is 30 GB/s, one word is 190, four words is 400, which takes the
  scan out of the cost of a read.
- `writeFile` does not copy its payload, as above.
- `O_TRUNC` was two thirds of the cost of a large write. It frees every page
  the file had before a byte is written and the write allocates them all
  again. Overwriting in place and shortening only when the old length says
  there is something to shorten: 95 ms for `O_TRUNC`, 58 for truncating
  afterwards unconditionally, 52 for asking `fstat` first, 4 MB a write a
  hundred times, and the file is byte for byte the same. The sync half had kept
  `O_TRUNC` and went from 36 ms to 11 against node's 36 on the same loop when
  it was given the same treatment; the same loop in C is 11 ms either way it is
  written.

The synchronous half's own numbers, from `benchmarks/micro/readbytes.ts` and
`writebytes.ts`: a read of 8 MB a hundred times is 21 ms as bytes against
node's 63, and 38 against 66 as text. The bytes go straight into the array's
own payload, and the pass a string owes to measure and repair its UTF-8 is a
pass a `Buffer` does not owe. Neither of these is atomic against another
process reading, which node does not promise either.

Measured and not taken: `mmap` with `MADV_WILLNEED` reads the same 8 MB file in
8.2 ms against 13.3 for the best `read`. A file truncated while it is mapped
raises `SIGBUS` on the next touch, and a process that dies is worse than one
that is slow; making the pages private means writing to them, which is the copy
`mmap` was avoiding, so there is no way to have the speed without the window.

What the numbers on that machine mean: a syscall there costs about nine
microseconds. `open`, `fstat`, `read`, `close` and a `malloc` measured 43 to 47
microseconds in plain C and `readFile` of an empty file measures 44, so the
per-call figure is the machine rather than the runtime, and the way to beat it
is fewer syscalls rather than faster ones. `fcntl(F_RDAHEAD)` was dropped for
that reason, showing no measurable gain on macOS against a syscall that costs
as much as the read; Linux keeps `posix_fadvise(POSIX_FADV_SEQUENTIAL)`, which
is cheap there and measurable on a cold file. macOS also starts a briefly-busy
process on an efficiency core and promotes it only once it stays busy: the same
read loop costs 2.20 ms a read at twenty iterations and 0.77 at a hundred,
while bun and node stay flat at 1.27 and 1.61. Every benchmark here runs long
enough to be measuring the work rather than the promotion.

### Watching a path, and running a command

`fs.watch` is inotify, with libuv's reading of it: an attribute or content
change is `change` and anything else on the event, the `IN_IGNORED` after a
watched path goes away included, is `rename`, named by the entry or, for a file
watched directly, by its own last component. One inotify descriptor per loop,
registered once with the poller under a persistent tag, because the kernel caps
instances at 128 a user and a watch over a project's directories passes that;
one kernel watch per inode, because `inotify_add_watch` answers the same
descriptor for the same inode. The descriptor keeps the loop up while any
watcher is referenced and only wakes it once every one is `unref`ed. `close`
stops the events at once and emits `close` on the next tick, node's order. It
is `runtime/fswatch.c` on its own so a WebAssembly build refuses it while
compiling.

Darwin is libuv's other reading, and the same file. A directory is an FSEvents
stream with libuv's flags and its 50 ms latency, filtered and worded as
`uv__fsevents_event_cb` does: an entry by its name, nothing deeper, the
directory itself by its own name and never as a rename. A file is the
kernel's vnode events through a dispatch source, `change` for an attribute or
an extension and `rename` for anything else, named by `F_GETPATH`. The source
is armed on the next tick, which is when libuv adds its kqueue filter, so an
append the program makes before it yields is one neither reports. Both run on
a serial dispatch queue that touches nothing counted: an event is plain bytes
on a locked list, and one `tsi_pool_post` per batch wakes the loop, where the
listeners run. A referenced watcher holds the loop through `tsi_pool_hold`.
CoreServices is opened with `dlopen`, as libuv opens it, so a program that
never watches a directory links nothing new. `tests/conformance/fs_watch.ts`
watches a directory it named and waits before watching, because FSEvents
reports the directory by name and may report a change made just before the
stream started.

`spawnSync` answers the run as node's record: `status`, `signal`, `output`,
`pid`, `stdout` and `stderr`, with `error` in front only where the child never
started, which is what the record's presence word is for. Under `stdio` a
descriptor that is not piped is inherited or sent to `/dev/null` and its output
is `null`; a child that never started has `undefined` outputs. `tsc` types both
outputs as present, so a read through one that is `null` asserts it where node
throws its `TypeError`, the same test `!` makes.

## Sockets, and the watcher

`runtime/net.c` is the socket layer, and the design item in it was the
lifetime. A watched descriptor is a counted object of its own kind,
`TS_OBJ_WATCH`, holding the descriptor, the interest the poller has for it, and
one pending operation per direction: `accept` and `read` on the readable side,
`connect` and `write` on the writable one, which is why there are two slots
rather than a queue. Two things hold it. The program holds it while its
variable is in scope, and the poller holds it while the descriptor is
registered, so a socket dropped with a read outstanding stays alive until the
read settles, and one whose read has settled and whose program has forgotten
it closes at once rather than at exit. Each pending operation holds its own
reference on the promise it settles and on the buffer it fills, so a program
that drops the promise cannot leave the completion writing into freed memory.
The batch hazard, an event naming a watcher an earlier event freed, is
`deliver`'s to handle, as above.

A read reports the end of the stream only when `recv` itself answers zero;
`TS_EV_EOF` never settles anything and only prompts another `recv`, so
draining before EOF is structural rather than a rule anyone has to remember.
`SIGPIPE` is suppressed per socket, with `SO_NOSIGPIPE` on the BSDs and
`MSG_NOSIGNAL` on Linux, rather than by changing the process's disposition, so
a program that also writes to a closed pipe behaves exactly as it did. And the
interest drops to zero the moment an operation finishes, which is what the
level-triggered poller demands; a socket therefore pays an `epoll_ctl` per
operation that had to wait.

### The surface is `node:net/promises`, and why it is not node's

`node:net` is an `EventEmitter`. A connection arrives as an event rather than
as an answer, the byte counting is a closure shared by handlers that run at
times none of them chooses, and the order listeners were added in is part of
the observable behaviour. That is the shape a JIT on one thread had no
alternative to, and it is the opposite of what monomorphises. So the surface
here is `node:net/promises`, in `crates/tsllvm/src/api/net.rs`, and the split
is the one node itself drew between `fs` and `fs/promises`. Every name in it is
ours, which is what makes `connect` free to answer a promise where node's
answers a socket and fires an event later.

`listen(port, host?)` and `connect(port, host?)` answer a `Listener` and a
`Socket`, two types over one runtime object exactly as `AbortController` and
`AbortSignal` are: nothing at run time tells them apart, and what the split
buys is that `listener.read(b)` does not compile. The host defaults to
loopback, because a server that answers the whole network by accident is a
worse mistake than one that has to be told to, and `listen(0, "")` is how a
program asks for every interface, in as many words. `read(buf)` fills the
program's own `Uint8Array` where it lies, so a read costs no copy, and answers
how many bytes arrived, with zero for the end of the stream. `write(buf)`
answers when every byte has gone, so the partial write a stream socket is
entitled to is the runtime's problem rather than the program's. `shutdown` is
the half-close, which is how a client says its request is over without giving
up the reply.

The error text is node's, and node's is not one shape: `connect ECONNREFUSED
127.0.0.1:1` carries the code alone, `listen EADDRINUSE: address already in
use 127.0.0.1:8080` carries libuv's words as well, and a failed read carries
neither an address nor a port. All three were read off node 26.
`tests/extensions/echo.ts` prints one of them, and `echo.reference.ts` beside
it is the same program written against node's own `net` under the gate's
`engines-only` directive: the engines are held against each other, `tsc`
checks it, and `just conformance` compares the extension against whichever
engine can run it.

Node's own `net` is built as well now, as an event surface over the same
`TsWatch`: `createServer`, `connect`, `net.Server` and `net.Socket`, with the
listener lists in a side allocation a promise-shaped socket never carries. A
socket is one shape or the other, since a standing `data` listener is a read
that never finishes, and `read(buf)` on the same socket is refused by the rule
that already refuses two reads. [network.md](network.md) is that half, and
[crypto.md](crypto.md) is TLS, which is a table of three functions the watcher
calls instead of `recv` and `send` rather than a second kind of socket.

A leak fixture that opens a connection a turn is bounded by the loopback rather
than by memory: every short-lived connection holds a tuple in `TIME_WAIT` for
half a minute, and fifteen hundred of them in a couple of seconds on a machine
that has been benchmarking ends in `connect EADDRNOTAVAIL`. `tests/leaks/http.ts`
pipelines its requests over one connection a turn for that reason.

## The HTTP server

`import { serve } from "node:http"`. `serve(port, handler, host?)` answers a
`Promise<Server>`, the handler is a function from a `Request` to a `Response`
or a promise of one, the host defaults to loopback for the reason `net/promises`
gives, and the `Server` has `port`, `address`, `done()`, which settles when the
server is closed and is how a program stays up without spinning, and `close()`.
`runtime/http.c` is the unit, and the benchmark was written before the server
was, with node and bun measured in it while the `tsllvm` column still said
`COMPILE`: a server written first and measured six weeks later is a server
whose regressions nobody can date.

Measured on the machine this was written on at a load average of 2.5,
plaintext, 32 connections, five seconds, by `benchmarks/server/run.sh`:

```
server        req/s d=1   req/s d=16    p99 ms      CPU per request
tsllvm            52248       841690     0.727            1.11 us
node:http         49789        66556     1.188           16.26 us
Bun.serve         49000         6945     1.323          157.95 us
a bare C server   53140       848107        --            0.92 us
```

The last row is the point of the table. It is a hand-written C server that does
nothing but parse and `memcpy` a constant response, with no objects, no counts
and no language on top, and it is what says how much of the rest is real.

### What the measuring changed

The benchmark had to be rewritten before it could measure anything. At one
request at a time, `oha` burned 147% of a core to keep a server at 74% of one,
and the bare C server, node and bun then all answered within 3% of each other
at about 48 thousand a second: not three servers performing alike but one
measurement of the client. `benchmarks/server/load.c` is a pipelining client
written for that reason, and it is why TechEmpower's plaintext test pipelines
sixteen deep: sixteen requests leave in one `write`, so the client spends a
sixteenth of the syscalls per request and the server is what runs out first.
The same C server then answers 846 thousand a second rather than 48. Both
depths are reported because both are honest about something different. `d=1`
says whether a server reaches what the loopback allows, and on one machine
cannot separate two that do. `d=16` separates them, and it is also where
`Bun.serve` falls from 49 thousand to 7, because bun does not optimise
pipelining. A table showing only that column would describe one missing feature
rather than a server.

`llhttp` was the wrong parser, and the first version of this design named it.
Against `picohttpparser` on the same 142-byte keep-alive GET, 8.13 M requests a
second against 19.53 M, so 2.40 times; `runtime/vendor/NOTICE` carries the
table. What the number also says is that the parser is not the cost: at fifty
thousand a second the difference between them is a third of one percent of a
core. `picohttpparser` is here for the other reason, which is that it
allocates nothing, keeps no state and hands back pointers into the buffer it
was given, and the whole design below rests on that. It wants the whole header
block at once and answers -2 when it does not have it, which costs a copy on
the rare request that straddles two reads and nothing on the ones that do not.

So the syscalls and the allocations are the cost. A request is one `recv` and
one `send`, and on that machine that is most of what it costs at all; the thing
worth optimising is the number of syscalls per request, and the thing after it
is what gets built per request that nobody reads.

### The design that came out of it

One read buffer and one write buffer for the whole loop, half a megabyte plus
32 bytes of padding and sixteen kilobytes, borrowed by whichever connection is
being served. A buffer per connection is half a megabyte of untouched memory
per idle socket; uSockets sizes its shared pair the same way and for the same
reason. The read buffer is padded past its end so the parser reads a word at a
time rather than bounds-testing every byte. Every response of a batch goes out
in one `send`, so sixteen pipelined requests leave as one syscall rather than
sixteen, which is the whole of what uWebSockets calls corking and most of the
distance between 66 thousand and 841 thousand. A connection stays registered
for reading for its whole life, because unlike a plain socket a server always
has somewhere to put the next request, so there is no `epoll_ctl` between two
of them.

Nothing is built for a request nobody reads. A `Request`'s method, target and
headers are slices into the read buffer, and `req.method` is what turns one
into a string; a handler answering a constant allocates nothing at all. bun's
own issue tracker names this as the gap between `Bun.serve` and the
uWebSockets under it: the Web objects get built either way there. A request
kept past its turn is detached, every slice copied, because the next read
overwrites what it points at. A count above one when the handler returns is
what asks for it, and so is a handler that answered a promise, since the
request outlives the turn either way; the copy happens exactly where the
program asked and nowhere else.

A request whose headers exceed 8 KB has nowhere to go and is answered 431,
which is node's `maxHeaderSize`, and more than 100 header fields is a 400. The
`Date` header is rebuilt once a second from a clock read taken once per batch
rather than once per request, and a content length's digits come from the
two-digits-per-multiply table in `runtime/text.c` rather than `snprintf`, which
was a surprising fraction of a small response.

### Several threads, one port

`serve({ port, fetch, workers: N })` answers on N threads. The first binds
the socket and starts the rest; each of those runs the file that called
`serve` up to that call, with its own instance of every module it imports,
which is node's rule for a worker, and the call joins rather than binds. What
the file does after `serve` is the first thread's alone: the joined call never
returns, and a thread that is stopped leaves the file from there. So building
the app is per thread and the code after it, a log line or a test of the
server, runs once. Nothing is shared between the threads, so nothing locks:
the arena, the loop and the counts are each thread's own.

The first thread accepts for all of them and hands the connections out in
turn through each thread's queue, keeping one share for itself. Several
threads woken by one listening socket race for it, and on the machine this was
written on the winner took every connection waiting, which left one thread
answering 128 connections and seven idle; handing them out is what makes the
split even. `close()` terminates the other threads, whose loops stop at their
next turn.

Measured with `benchmarks/server/load.c` on an 18-core M-series machine
(6 performance, 12 efficiency), 64 connections, a Hono app whose route
computes for about 200 microseconds:

```
threads       1      2      4      8      12     bun
req/s       5150  10295  20183  38729  57351   4579
```

A route that does nothing does not show it: the plaintext Hono route answers
1.58 million requests a second on one thread pipelined sixteen deep, and the
client on the same machine is what runs out first at any thread count.

### The handler's two shapes

The handler's type is `Awaitable<Response>`, spelled `Await<Response>` in the
table, which means the value or a promise of it and exists only in
`crates/tsllvm/src/api/`. No source syntax produces one, so it cannot leak into
a program; what it buys is that a handler answering directly and one answering
a promise are both assignable to the same parameter, which a general `A | B`
would also give at far greater cost. Function return covariance is the other
half: a function may answer something more specific than the position asks
for, and the parameters have to match exactly, which is the only sound
direction.

The runtime is told nothing. A `Response` and a promise each carry a kind word
in their first eight bytes, so the call site sees which came back. The
synchronous path costs no promise and no task, which is what the plaintext
number measures; the asynchronous one parks through `tsi_promise_continue`, a
continuation the runtime owns, which is a task whose `resume` is a C function
and which the scheduler cannot tell from a compiled body with a resume point.
A handler that has not answered stops the connection reading. Answers go out in
the order they were asked for, and the tail of a batch behind a parked handler
is parsed where it lies once that handler settles. Answers are held while more
of the same batch is out, with the holding bounded by the loop rather than by
hope: `tsi_http_flush_held` runs in `pump_once` immediately before it would
sleep. A handler that turns out to be slow therefore costs the answers ahead of
it nothing, which `tests/extensions/serve.ts` holds with a handler that waits
300 ms behind one that does not. A handler whose promise rejects is a 500, and
the promise still owns the reason, so it is not also reported as a rejection
nobody looked at.

A synchronous handler that throws is different, and it is a gap: the call is a
plain C call with no landing pad, so the exception is uncaught, the process
prints it and exits 1, and the client gets no response. Answering 500 the way
bun and Deno do needs the call wrapped in a catch-all the compiler would emit.

The lifted function for a lambda takes one parameter per parameter its type
has, not per parameter the source wrote. JavaScript ignores trailing
parameters and TypeScript's assignability allows it, so `() => new
Response("x")` satisfies a handler that is handed a request. Where the compiler
is the caller it can pass what the callee declared. Where the runtime is the
caller it cannot look, and calling a function through a pointer of a
different type is undefined whatever the ABI happens to do. The extras are
taken and unnamed.

### What WinterTC says, and what it does not

WinterTC's Minimum Common API, ECMA-429, requires `Request`, `Response`,
`Headers`, `fetch`, `URL`, `URLPattern`, the streams, `TextEncoder` and
`TextDecoder`. It does not standardise how a server is started, and that is
not an oversight to route around: TC55's Sockets API proposal is explicit that
it covers connecting and not listening, and every runtime that serves HTTP
spells the entry itself, as `Bun.serve`, `Deno.serve` or a default export with
a `fetch` on it. So `serve` is ours and takes the argument shape those agree
on. Node's own `createServer` is built as an adapter over it, handing the
listener a message to read and a response to fill in, with finishing the
response settling the promise `serve`'s own parking, ordering and batching
already handle; `fetch` is the client half over the same `Request` and
`Response`, in `runtime/httpc.c`, and HTTP/2 is `runtime/http2.c` over
`nghttp2`. All three are [http.md](http.md)'s.

`new Response(body, { status, headers })` is the standard shape and is built.
The object is written out at the call and the names are read there, which is
what makes an option this does not have a compile error naming it rather than a
default nobody asked for; the values are ordinary expressions, so a status a
program worked out is as good as one it wrote. A header in the init is one
`ts_headers_set` per name, the call `response.headers.set` already makes, so
one place decides who owns a header's bytes. `statusText` is refused by name,
because the status line's words come from the code. A response built without
an init emits none of it, which is why the plaintext column did not move when
the init landed: 860 thousand and 774 thousand against 864 and 768 the run
before, which is the spread of two runs rather than a difference.

Three things about `serve` are deliberately not what node does, and none is a
divergence under the contract, because `serve` is not a name node has. A
malformed request after a good one on the same connection gets its 400 here
and silence there: node answers the first, raises `clientError` and destroys
the socket, both of which RFC 9112 allows, and saying what went wrong is the
more useful of the two. Node abandons an answer it is still working on when
the client half-closes and this finishes it, because a client that has sent
everything it means to send has not gone away, and the answer it asked for is
the reason it is still reading. And `close()` closes what the server has open,
where node's stops accepting and waits for the connections to finish on their
own: `await server.close()` meaning the server is done is worth more than it
meaning the server will be done eventually, and what it costs is a request in
flight, which a program asking to stop has decided about.

One bug is worth keeping because the benchmark could never have found it: a
response body larger than the write buffer answered 500. The buffer is sixteen
kilobytes and the plaintext body is thirteen, so every number above was
measured through a path that worked while any real page did not. A body that
does not fit is sent on its own after the head, and `tests/extensions/serve.ts`
asks for a 128 KB one for that reason. A benchmark is not a test.

Backpressure is bounded per connection and not across them: a slow reader costs
one buffer rather than an unbounded queue, and a thousand slow readers cost a
thousand buffers. A cap across the loop is the next thing that shape needs.

## The request body

`req.text()` and `req.bytes()` answer the body, with `arrayBuffer()` and
`blob()` beside them, and `new Response(bytes)` sends one. `json()` answers
`unknown`, the closed set of shapes a value from outside the program can have,
which a program narrows by `typeof`, `Array.isArray` or a comparison with
`null`; that is `JSON.parse`'s design and [http.md](http.md)'s. `formData()`
is refused by name: a `FormData` is a multi-map whose values are a string or a
`Blob`, a union this compiler does not have, over a multipart parser that has
to be written.

Nothing is copied for a body that arrived with its headers, which is every
request a client wrote in one go. The message borrows those bytes where they
lie, exactly as it borrows its method and target, and `msg_detach` copies them
only if the handler keeps the request. A chunked body that arrived whole costs
no more, because `phr_decode_chunked` rewrites the chunk headers out of the
buffer in place. A body spread over several reads is the case that needs a
buffer: it is collected into one the connection owns, and its headers are
copied out when the first read ends, because the read that brings the rest is
the read that overwrites them.

The handler runs when the headers do, not when the body is all here, and that
is what makes `req.body` a stream rather than a view of something finished. A
body that arrived whole takes exactly the path it always took. A body still
arriving belongs to the connection reading it, and the message holds a borrowed
pointer to that connection until it is not. The sink is the connection's buffer
until something asks for the stream: `req.body` seeds the stream with whatever
arrived with the headers and switches the sink. From that moment the consumer's
appetite decides whether the connection reads. `conn_rearm` is
the one place that decides what a connection waits for, and it has to be one
place because four things have an opinion: closing, a body still arriving, the
consumer of that body having had enough, and a handler being out. It builds a
mask rather than choosing a branch, because a connection can owe both
directions: a handler that answers with the request's own body is reading and
writing the same stream at once, and the response is what is being read. A
`Connection: close` therefore takes effect at the end of the body rather than
at the head, off the `out_keep` the head was written with, or a handler
echoing the request would wait forever for a body nobody was listening for.

Cancelling reads the rest anyway. A `break` out of a `for await` cancels the
stream, which stops the bytes being kept, and the connection reads past them
rather than stopping, because a server that stopped would parse the abandoned
body as the next request. Node does not, and its connection stalls with the
next request unanswered, so `tests/extensions/serve.reference.ts` drains it by
hand.

The cap is 16 MB, `MAX_BODY_BYTES` in `runtime/http.c`, and it is the one
number to change. Node has none at all and its servers fall over for it; bun's
is 128 MB, which with a buffer per connection is twelve gigabytes across a
hundred concurrent uploads rather than one and a half. A declared length over
it is answered 413 before a byte of the body is read, and a chunked body is
answered 413 as it passes the cap, which is the only way to know for one that
declares nothing. The buffer grows with what has arrived rather than with what
was declared, and that is the cap rather than an optimisation: reserving the
declared length up front lets a client hold sixteen megabytes for the price of
a request line and one byte. A buffer that grew past 64 KB (`BODY_KEEP`) is
given back when the request is done, so a client that uploads once and then
idles is not holding the cap for as long as it stays connected; a smaller one
is kept, which stops an ordinary POST reallocating on every request. A
streamed body is capped the same way, because the cap is read off the declared
length before the handler runs and nothing at that point knows which the
handler will do; lifting it for a stream is what an options argument to `serve`
would carry, and there is none.

Bad framing is a 400 rather than a guess, and this is where request smuggling
lives. `Transfer-Encoding` and `Content-Length` together is the shape itself:
one end reads the length, the other reads the chunks, and they land on
different request boundaries. A transfer coding that is not chunked says
nothing about where the body ends. A second `content-length` is refused
whatever it says, which RFC 9112 requires when they differ and node refuses
even when they agree. Node destroys the socket without a word for all of them,
so `serve.reference.ts` writes the 400 by hand out of node's own `clientError`
documentation, and the cap by hand as well.

`Expect: 100-continue` is answered before the body is waited for. A client that
sends it is entitled to wait for permission, and one never given it waits until
it gives up; that was not a gap while a handler ran on the headers alone, and
buffering is what made it a hang. Node sends the 100 whether or not the body
has already arrived and answers 417 to an expectation it does not know, and so
does this.

A body is read once. Reading one disturbs it, which the standard says in terms
of the stream underneath and both engines agree on, so a second `text()` or
`bytes()` is a rejected promise and `bodyUsed` is what a program asks first.
The two engines' words for the rejection differ, so what a fixture prints is
that it was rejected. A message with no body at all is never disturbed, which
is why `new Response().text()` may be called twice and `new Response("").text()`
may not. A byte body carries no media type where a string body carries
`text/plain;charset=UTF-8`, which is the standard's own body extraction read
both ways and why `new Response(bytes)` is a second helper rather than a flag.

### What a body cost, and what the cost was made of

`benchmarks/server/body.tsllvm.ts` is the case, with node's and bun's beside
it, and `load.c` grew an optional body so that the same batch of the same depth
arrives the same way. The first number it produced said the work was not
finished:

```
case     engine      req/s d=1   req/s d=16    p99 ms
body     tsllvm          54206        82054     0.702
body     bun             49036        76169     0.747
body     node            48978        59846     1.008
hello    tsllvm          52808       849317     0.697
```

Ten times slower than the same server answering a constant, and 1.08 times
bun. A profile under load said where, and neither answer was the promise or
the task a body costs. 57% went to one `send` per response, because a batch
whose handlers park answered one response per turn, so sixteen pipelined
requests cost sixteen `send`s rather than one. Another 20% went to `memmove`,
because parking copied the rest of the batch out to the connection and the next
turn copied it back, once per request, which is quadratic in the depth of the
batch. The tail
of a batch is parsed where it lies now, `partial_off` being an offset that
moves while the bytes do not, which took 82 thousand to 96. Answers are held
while more of the same batch is out, flushed before the loop sleeps, which took
96 to 758:

```
case     engine      req/s d=1   req/s d=16    p99 ms
body     tsllvm          54584       758385     0.704
body     bun             49247        76760     0.744
body     node            49260        60575     0.918
hello    tsllvm          52857       851028     0.697
```

Nine and a half times what it was, 9.9 times bun and 12.5 times node, and the
plaintext column did not move: 851 thousand against the 841 first recorded and
the 849 the same build measured before the change, which is the spread of two
runs on one machine. When the handler moved to running on the headers, the
same two columns read 866 thousand and 773 thousand.

Three bugs came out of the body work and none was in it. A loop that had ever
created a timer stopped waiting on descriptors, the `ntimers` question above,
and a second request on a kept-alive connection is what walks that path,
because every program before it wrote its requests in one go. `Response.text()`
was declared `Promise<Str>` against a helper that answered the string itself,
so `await` read a promise's state field out of a string header. The two halves
of the table are the only thing that could catch that: `just abi` compares the
C against the table's types, and both agree a pointer is a pointer. A helper in
a promise position therefore answers a settled promise, which costs one
allocation. And two status codes, 431 and 417, had no text.

`tests/conformance/response_body.ts` is the body away from a socket and is
byte-identical under bun and node, `tests/extensions/serve.ts` carries the
server half against `serve.reference.ts` under node, and `tests/leaks/http.ts`
reads a body, keeps one whose bytes came from the connection's buffer rather
than the loop's, and stays flat in the turn count.

## The Streams Standard

The reason streams earn a mechanism of their own is not HTTP. WinterTC
requires them and four surfaces are defined in terms of a `ReadableStream`
rather than merely returning one: `Request.body` and `Response.body`,
`TextDecoderStream` and `TextEncoderStream`, `fetch`, and TC55's Sockets API,
whose `Socket` is a `readable` and a `writable` and nothing else. Building it
once is what stops four half-answers. `runtime/stream.c` is the unit,
`crates/tsllvm/src/api/stream.rs` the table, and `tests/conformance/streams.ts`
and `stream_pipes.ts` hold the whole surface byte-identical under bun and node
without a socket in either.

`Ty::ReadableStream(Box<Ty>)` is a type of its own rather than a reuse of the
async generator's. They step alike and that is where it ends: a stream has
`getReader`, `cancel`, `locked`, `tee` and `pipeTo`, and `Response.body` has
to be a `ReadableStream` by name for a program that asks. What they share is
the lowering. `for await (const v of x)` is two calls and a branch, a step
answering a promise and a question about whether that promise was the end, and
`for_of_async_generator` in `crates/tsllvm/src/build/stmt.rs` takes a
`StepPair` naming those two, so a stream, a `Dir` and an async generator are
arms in a match rather than three loops. `reader.read()` is the same
argument: it answers `{ value, done }`, a layout rather than a type the table
can spell, so it is the one member the checker synthesises, against the same
lowering an async generator's `next()` has.

**A stream is an `AsyncIterable` where one is asked for.** `AsyncIterable<T>`
is an async generator's type here, and a stream handed to it becomes one with
no body of its own. `tsi_agen_over` makes an async generator whose step is the
stream's read, the same promise and the same question about the end. The loop
over it is then the loop over the stream. `ts_stream_values` is that for a web
stream; node's `Readable` is a class in `lib/node/stream.ts` and is walked
through its own `[Symbol.asyncIterator]`. A union of a generator and a
stream asserted to be an `AsyncIterable` is a widening made member by member.
`Symbol.asyncIterator in x` is answered from the type of `x` and is true of a
stream, as node's is: a program tests for it before reading a stream by hand
(`tests/conformance/stream_as_async_iterable.ts`). An iteration
left early leaves the stream as it stands, where node cancels it: the stream
goes with its last reference.

### Backpressure is the poller's interest, not a queue

A stream over a connection that does not push back is a buffer that grows until
the process dies. The queue in `stream.c` is the least of it; what makes this a
stream is `want`: when the queue reaches its mark the source is told to stop,
and when a reader takes it back below the source is told to carry on. An HTTP
body maps that onto `http_arm`, the mechanism a slow writer already uses, so a
consumer that stops reading stops the reads and the bytes pile up in a socket
buffer the kernel bounds rather than in a list this process does not. A body's
mark counts bytes, because what it bounds is memory; a stream a program made
counts chunks, because that is the standard's default strategy and
`desiredSize` is observable.

A source is told the first time it is asked, not the first time its answer
changes, and the first answer has to be right. `wanting` starts true for a
body, because the connection is already armed when the stream is made and
telling it again is an `epoll_ctl` for nothing; a `tee` and a transform have
not started, so theirs starts false and the first read is what says so.
Getting that backwards is a deadlock rather than a slow path: nothing reads, so
nothing ever asks.

`tests/extensions/backpressure.ts` is the test, and it is a file of its own
because it measures a duration rather than an answer, and a duration has to be
sized against the machine: the handler takes the stream and does not read it
for four hundred milliseconds, and eight megabytes cannot go anywhere until it
does. At four megabytes it flaked, and the server was not why:
`net.inet.tcp.autosndbufmax` and `autorcvbufmax` are four megabytes each on the
machine it was written on, so a payload that size sometimes fits entirely into
the buffers at either end and the duration then describes them. bun agrees with
node on every run once the payload clears the buffers.

### A chunk is a copy, and a reader holds a lock

A chunk handed to a program is a copy. The bytes arrive in the loop's read
buffer and the next read overwrites it, which is the same argument `msg_detach`
answers for a request kept past its turn and the same answer. What a BYOB
reader would buy is that the copy lands in the program's own buffer rather
than in one the runtime allocated first, which is why byte streams exist in the
standard; it is not built, and the closing section says where it stands.

Async iteration locks the stream and cancels it on the way out, and both are in
the specification: a second reader while one is held is a `TypeError`, and
getting the lock wrong is two consumers reading alternate chunks, which is a
wrong answer rather than a missing feature. `for await` takes the lock and
gives it back with both ways out of the loop landing in one block, so one pair
of calls is enough. Unlocking is unconditional; cancelling does not have to be
tested for, because a loop that ran to the end left the stream closed and
cancelling one of those does nothing. A `return` out of the loop, or a throw,
leaves it locked, which is a conservative failure on an object the request is
about to drop. The lock is not what makes one pull at a time enough, though it
used to be argued that way: a reader may ask again before its last read is
answered, the reads wait in the order they came, and a second one used to be
rejected as a program that had got past the lock. What keeps the pulls to one
is the standard's own flag, below.

The reader is an object of its own rather than the stream under a second type,
which is what `Socket` and `Listener` are and what this could have been. The
second object buys the one thing that pattern cannot express: a reader that
has given its lock back is finished with, and using it again is a `TypeError`
rather than a read that happens to work because the stream is the same object
it always was. The controllers are the other pattern: a `ReadableStream`'s
controller is the stream under a second type, so `controller.getReader()` does
not compile and nothing at run time tells them apart.

`Response.body` is one line of table, because a body is a body: the accessor a
request uses answers a stream over bytes that are already whole. Two things it
found. Taking `body` was disturbing it, and `bodyUsed` is "the body is
non-null and its stream is disturbed", so holding a stream is not reading one,
and the flag asks the stream now. And closing a stream is not closing it:
`new Response("x").body` is closed by its source the moment it is made, and
cancelling it then did nothing and left the chunk queued, so the next read
answered the bytes the program had said it did not want. `closing` is the
source saying there is no more, and the state does not follow until the queue
has run out, which is what makes cancelling a stream that still has something
in it throw the rest away, cancelling one that has run out do nothing, and
`new Response(other.body).text()` read everything a closing stream still
holds.

### An answer that is a stream, and a stream the program makes

`new Response(stream)` is the body with no length to declare, so it goes out
chunked, a chunk at a time as the stream produces them, and nothing holds more
of it than one chunk, which is what makes a large answer not a large
allocation. The pull is `tsi_promise_continue`, the same continuation an async
handler parks on, and backpressure works in both directions through one rule:
the next chunk is asked for only once the socket has taken the last one, so a
client that reads slowly slows the stream down rather than filling this
process with what it has not read.

`new ReadableStream({ start, pull, cancel })` is a stream the program makes,
and `new Response(new ReadableStream({ pull }))` is a large answer that is not
a large allocation from either end. The source is an object literal whose
fields are functions, which the table cannot spell in argument position, so it
is read at the call site the way a response init is, and a field that is not
one of the three is an error naming it. The stream holds those closures, so it
takes a reference on each: a helper borrows its arguments and dups whatever it
keeps, and copying a `TsClosureRef` out by value takes the environment without
counting it and the release pass then frees it underneath.

A source's `start` and `pull` answer nothing or a promise of nothing, and the
runtime is told which. `Awaitable<void>` has no calling convention of its own:
the type works for `serve`'s handler because both its arms answer a pointer,
and `void` and `Promise<void>` do not agree about even that. A `pull` written
`pull(c): void` returns nothing, and calling it as though it answered something
reads a return register nobody wrote. What that looked like was not a crash at
the call but a `SIGBUS` two streams later in `ts_promise_new`, on a misaligned
block out of the allocator, because the garbage return was being read as a
promise and dropped, which put a block back in the wrong size class. What
settles it is that the source is a literal at the call: the builder reads the
type of each function written there and passes `ts_stream_new_from` a bit for
the ones that answer a promise, so `async pull`, and a `pull` that hands back
somebody else's promise, are called for one and everything else is called for
nothing. A function whose type is neither, a promise on some paths and nothing
on others, is a compile error naming it.

The pulling itself is the standard's algorithm and node's order, because both
can be seen. Nothing is pulled until `start` is over, which is a turn after the
constructor even for a `start` that answered nothing, and the three turns node
takes for one that answered a promise. After that the source is asked whenever
a read is waiting or the queue is below its mark, so it runs one chunk ahead of
a consumer that is keeping up: three chunks read is four pulled. One pull is
out at a time, an `async` one for as long as its promise is pending, and
whatever asks in the meantime is one more pull, made when that one is over. A
pull that answered nothing is still looked at a turn later rather than where it
returned, which is what makes a source asked again from inside its own
`enqueue` be asked once. A pull that throws, or whose promise rejects, fails
the stream with what it threw, and so does a `start` whose promise rejects; a
`start` that throws has thrown out of the constructor.
`tests/conformance/stream_async_pull.ts` holds the counts.

A stream that fails keeps what it failed with. `controller.error(e)` takes any
value, and the stream holds it the way a rejected promise holds its reason, as
the value and the pair that counts it, so every read still waiting and every
later one, `closed`, a `for await`, a `pipeTo` and the sink it aborts, the far
end of a `pipeThrough` and both branches of a `tee` are handed that value: an
`Error` is still the object it was and a string is still a string. A failure
the runtime reports is an `Error` made once from its sentence, so two reads of
a body that failed now see one object where each used to be given a fresh one.
The writable half keeps its reason the same way, and three things about it are
the standard's rather than this runtime's choice: a sink that calls
`controller.error` is not told so back through its own `abort`, the write it
was holding at the time is fulfilled, and it is the writes after it that
reject. A transformer that errors or terminates its readable half is the same
on the write that carried the chunk. `tests/conformance/stream_error_value.ts`
holds it.

A body over a stream that is not finished is read to its end. `text()` and the
five readers beside it used to answer only a stream whose source had already
closed, and rejected one still being filled as a body already read, which is
every stream with a `pull`; one that had failed answered the empty string. Now
the message takes the stream's lock, reads a chunk a turn into the buffer a
body arriving off a connection is gathered in, and settles what was parked the
way a connection's does, or rejects it with what the stream failed with. A
chunk that is not a `Uint8Array` is node's `TypeError` at the chunk that shows
it.

What still answers nothing is a source's `cancel`, a sink's `start`, `write`,
`close` and `abort`, and a transformer's `start`, `transform` and `flush`: an
`async` form of each is refused by name. Each needs something to wait for its
promise that does not exist yet. A `cancel`'s would have to settle `cancel()`
and reach a `for await` that breaks, and a sink's `write` would have to hold
the next write back, which is a queue of writes in flight rather than a flag.

### A sink, a transform, and three ways to join two

`WritableStream` and the writer that holds its lock, `TransformStream` and
the controller a transformer enqueues through, `pipeTo`, `pipeThrough`, `tee`,
and `TextDecoderStream` and `TextEncoderStream` out of the last two.
`tests/extensions/serve.ts` gains a route that pipes a request's own body
through a transform and answers with the result, which is the half no engine
can be asked about.

A chunk is not always bytes. A `TextDecoderStream` reads out as a
`ReadableStream<string>`, so a stream carries the counting pair for one chunk
and hands it to the promise a read answers. A promise is given the pair for
what it settles with when it is created, and a stream that did not know its
chunk type would have released a string through an array's destructor. What a
stream may carry here is `Uint8Array`, which includes `Buffer`, or `string`,
and a chunk type that is not one of those is refused by name rather than
answered wrongly.

A write waits for the sink to have room, and that is the one thing this could
have got wrong and did, twice, before the fixture caught it. A transform's
readable half holds one chunk, so the second `await writer.write(chunk)` into
one nobody is reading does not settle: node holds still there, and a version
that answered immediately ran away with memory on the same program. The queue
is on the writable, the flush is the one place that knows whether the sink has
room, and `writable_room` is how room appearing later gets back to it. A
`close` behind parked writes waits for them, and `ready` and `desiredSize` are
read off the same queue.

The controller a transformer enqueues through is the readable half under a
second type, which is what makes `TransformStreamDefaultController` need no
object of its own: `enqueue`, `error` and `desiredSize` are the readable
controller's and `terminate` is its `close`. Ownership then runs one way and
there is no cycle: a `TransformStream` holds its two halves, the writable holds
the sink, the sink holds the readable, and nothing points back up. Dropping the
pair leaves whichever half the program kept working on its own, and the sink
detaches the readable before it goes so the back-pointer that carries
backpressure cannot outlive what it points at.

`tee` needed no type at all, and two things in it are the standard rather than
a shortcut. A chunk goes to both branches as the same object rather than as two
copies, which a counted value makes free. And a branch's `cancel` settles only
once both branches have given up, or once the source runs out with one of them
already gone; node hangs on `await branch.cancel()` otherwise, and a source's
`cancel` answers a promise for exactly that one caller. A stream also keeps
something alive that its source cannot: `source` is borrowed and cleared the
moment the source is finished with, which is right for a body and wrong for a
tee, since the machinery reading behind two branches has to outlive both of
their closings. `tsi_stream_hold` is that, released at the drop whatever state
the stream reached. The tee only borrows its branches in return, which left a
hole: `await branch.getReader().read()` lets go of the reader and the branch
on the same line, the branch was freed with the read still parked, and the
promise the program was awaiting never settled, so the program exited 13 where
node prints a chunk. A branch now outlives its last holder for as long as a
read is waiting on it, held by nothing but itself, and goes when that read has
its answer; the tee reads its `branch` pointers afresh after every call into
one, which is what lets a branch go inside that call.

`CompressionStream` and `DecompressionStream` are built over the same
transform, with the format read at the call; the deflate underneath is
zlib-ng, which [crypto.md](crypto.md) measured.

An array of typed arrays released nothing it held until the writable sink's
chunk operations asked for the pair by the outer type: `elem_ops_symbol` in
`crates/tsllvm/src/emit.rs` has to track `rc::runtime_counts` exactly, and it
had no arm for `Ty::TypedArray`. An array of a new heap kind is the shape of
that mistake and it is invisible in the output, which is why `just leaks` and
not `cargo build` is the gate for a new type ([refcount.md](refcount.md)).

## `TextEncoder` and `TextDecoder`

`runtime/encoding.c` is the WHATWG Encoding Standard: the label table with
every alias of each encoding it decodes, the byte-order marks, `fatal`,
`ignoreBOM`, and the state a `{ stream: true }` decode carries between calls.
The two constructor options and the `stream` flag are read off the literal at
the call site, so nothing is built at run time and a misspelled option is a
compile error naming it rather than a default. Four encodings are decoded:
UTF-8, UTF-16LE, UTF-16BE and windows-1252, and `latin1` maps to windows-1252,
which surprises people and is what the standard says. A label the standard has
and this does not decode, `shift_jis` or `koi8-r`, throws at run time naming
the encoding and saying it exists and is not built, because a label is a
string a program may compute and because node answers those through ICU, so
reporting an invalid label would be a divergence wearing a `RangeError`.
`tests/conformance/encoding.ts` is byte-identical under node and bun on every
decoded encoding.

The ordinary UTF-8 decode is a word-at-a-time validation and one `memcpy`,
because a string here is already UTF-8 and valid input needs no decoding at
all. A streaming decode finds its incomplete tail from the end in constant
time, so feeding it 64 KB chunks does not put every chunk on the slow path. A
code point split across two chunks comes out once and whole rather than as two
replacement characters, and the last call turns a sequence that never finished
into the one replacement the standard says. UTF-16 and windows-1252 count and
then build, so the result is allocated at exactly its size, and both fast-path a
run of ASCII eight bytes at a time. `runtime/tests/encoding_test.c` holds the
behaviour against node's answers, including a code point split across three
chunks and a surrogate pair split across two. `TextDecoderStream` is the same
decoder with the chunked path turned on.

## `Uint8Array`, the widths, and the aliasing decision

`crates/tsllvm/src/api/bytes.rs` declares the typed arrays and `runtime/bytes.c`
is their unit. Every method is a `memset`, a `memcpy` or a `memchr` with its
range clamped the way `Array.prototype.slice` clamps, including negative bounds
and the `ToUint8` truncation, so the table can spell all of them and none needs
a lowering of its own. `at` is the exception and is `Custom`: it answers
`number | undefined`, so the range test is a branch and only the branch that
has an element allocates a box, and a negative index folds back before the
test, which is the whole difference from `b[i]`. `b[i] += 1` reads, operates
and stores, and the read is what makes it more than a store: outside the array
it is `undefined`, so the arithmetic runs on a NaN and the answer is one, which
is what node prints for `b[9] += 1`. `for...of`, spread and compound
assignment all work, and `b[0] = 3.7` answers 3.7 while storing 3, because the
value is what was assigned and the payload is what was kept.

`subarray` is the one with a decision in it, and the decision was taken. It
answers a second view over the same bytes where `slice` answers a copy, which
was the first aliasing this runtime had, and the TBAA metadata in
`crates/tsllvm/src/emit.rs` had claimed an array's payload was unaliased.
Every access through a view now shares one alias set, `ts.elem.view`, because
two views over one buffer are the same bytes read at two widths and the
metadata is a tree in which siblings are NoAlias rather than MayAlias, so a
common parent would not help and only one node does. It costs reordering
between two typed arrays of different widths in one loop and nothing in the
ordinary case, two accesses to one typed array having shared a set already,
and it is more precise than what it replaced: `number[]` at `Repr::F64` and
`Float64Array` both answered `ts.elem.double` and now do not.
[optimisations.md](optimisations.md) is the rest of what the alias sets buy.

With that settled, the other widths are a `Prim` variant each in
`crates/tsllvm/src/ty.rs` and a line of table, because the width is storage and
the element is a `number` either way. That covers `Int8Array` through
`Float64Array`, and `Uint8ClampedArray` as the same byte under a different
store. node's `Buffer` is a width rather than a type of its own: its payload,
counting and byte-moving members are a byte array's, and what differs is which
prototypes the lookup walks. `ArrayBuffer` and `DataView` are built over the same buffer,
and a typed array that was never asked for its `buffer` owns its payload
outright, so reading `.buffer` is what makes the buffer rather than every array
carrying one. The ES2026 `toBase64`, `toHex`, `fromBase64` and `fromHex` are
declared on `Uint8Array` alone, because `%TypedArray%.prototype` has none of
them and declaring them there would accept `new Float64Array(2).toHex()`,
which `tsc` rejects.

A discarded call result used to leak: `b.fill(0);` as a statement leaked the
array it answers and `b.slice(0, 2);` the one it built, because a call that
cannot unwind stayed an rvalue evaluated in place with nowhere for the reference
to go. A counted discarded value now lands in a temporary, which is what the
static-call path already did, and `tests/leaks/typed_arrays.ts` binds nothing
it does not have to.

## `URL` and `URLSearchParams`, over ada

`runtime/url.c` is over `ada`, vendored under `runtime/vendor/ada`, and it is
not the fastest. That is worth saying plainly because the note that chose it
said the opposite, citing ada's own README against curl. Measured over 200
thousand distinct URLs so nothing can cache, checksums equal across all three,
and recorded in `runtime/vendor/NOTICE`:

```
bun   (WebKit's WTF::URLParser)   205 ns/parse
ada   (plain C, no wrapper)       271 ns/parse
node  (ada, through its wrapper)  366 ns/parse
```

bun has no ada in it at all: JavaScriptCore brings WebKit's own parser, which
is the row that wins and is not extractable as a library. So the argument for
ada is the contract rather than the speed. Node ships this exact version, so
`new URL(x).href` matching node is true by construction instead of by chasing
IPv4 shorthand radix rules, the six percent-encoding sets, `file:` URLs and
IDNA. At 70 nanoseconds against a request that costs 1.1 microseconds of CPU,
and one URL parsed per route, it is not where a server's time goes.

It was the first C++ in the runtime, and that is what it cost. The link line
had asked for the personality symbol alone and asks for the whole standard
library now, `-lc++` on macOS and `-lstdc++` on Linux. The object cache key had
to learn `.cpp`, or a change to the parser would have linked stale objects. And
the Linux image needs `g++` for the headers clang reads, named as the
metapackage rather than as `libstdc++-N-dev`, which dates the way a clang
version does.

Every string ada hands back points into the URL and dies with the next
mutation, so every getter copies; a borrowed component is a use-after-free the
first time a program reads `u.pathname`, sets `u.host`, and prints what it
read. The URL and its query point at each other and only one direction is
counted: `u.searchParams === u.searchParams` is true and mutating the result
rewrites the query, so both halves are observable and neither can be dropped.
The params holds the URL, because it writes through that pointer; the URL holds
the params borrowed and the params clears it on the way out. Counting both
would leak every URL a program touched without a single count going wrong.

`url.hash = "x"` is a call rather than a store, because a URL's parts are held
by the parser and not as fields, and it was the first write half in the table:
`set` is a member kind beside `fn` and `prop`, and a getter with no setter is
an error naming it rather than a store into nothing. A component the standard
says cannot hold what it was given is left as it was, which is what both
engines do. `--stats` cannot see the parser's allocations, because they are
`malloc` and `new` rather than this runtime's allocator; `tests/leaks/url.ts`
is flat either way, and the other half is covered by the system leak checker
run by hand, proved first on a program that leaks on purpose.

`URLPattern` is on WinterTC's required list and is not declared: a program
naming it is told the class is unknown.

## `JSON.stringify`, and the strings underneath

[http.md](http.md) owns JSON as a whole, and `JSON.parse`'s answer of
`unknown` is described there. What belongs here is the writer's shape and the
string work it uncovered, because the two were measured together. The runtime
never walks a value. The checker knows the layout of what it was handed, so the
call lowers to a flat sequence of appends: the field names are constants, the
order is the layout's, and there is no document built first and no dispatch per
value; `runtime/json.c` owns the punctuation and nothing else. Key order is
observable and the layout does not hold it, two literals spelling the same
fields in different orders sharing one set of offsets, so the walk reads the
order each spelling was written in, which the checker already recorded for
`for...in`. `{ a: 1 }` against `{ a: number; b?: string }` does not conflict,
one being the other with an optional left out, and a declaration's own order
decides only what no literal orders. Two literals disagreeing about a property
they both have make two orders, and a value of that layout carries a word
saying which it was made in: the walk is emitted once per order under a switch
on it, which costs nothing on the layouts made in one. A type the walk cannot write is
refused by name: a `Map` and a `Set` are `{}` in the standard, a function and
`undefined` disappear, a promise is its own empty object, and a layout that
contains itself has nowhere to stop, since the walk is emitted where the call
is.

That architecture was right and the first implementation of it was eight times
slower than node, 307 milliseconds against 37 on two hundred rows of six fields
written two thousand times, which `benchmarks/micro/json.ts` now holds. Four
things, each found by measuring rather than by reading. The digits of a double
were `snprintf` and `strtod` at rising precision until the answer read back,
about 1050 nanoseconds a number. That is not a JSON problem at all: it is
`String(n)`, every concatenation and every log line. Three ways were measured
over the same half million values, `snprintf` at 1052 nanoseconds, Ryu at 18
and Dragonbox at 7. `runtime/dtoa.cpp` is thirty lines over the vendored
Dragonbox, with an integer small enough to be exact skipping even that. Every property name was
escaped at run time though a layout's names are constants, and they are quoted
and escaped at compile time now. Every byte written reloaded the buffer, the
length and the capacity through a pointer the compiler could not keep in a
register, so each entry point reserves once for its own worst case and writes
through a local cursor. And a name and its value were two calls where the
compiler knows both at once, and an array of scalars was a call per element;
both go over together now.

```
                              before   after    node    bun
JSON.stringify, 27 KB doc      307 ms   39 ms   37 ms  39 ms
String(n) in a concat loop     200 ms   24 ms   10 ms  12 ms
```

The second row was still two and a half times node, and the guess about why
was wrong: it said the allocation and the rope, and the profile said
`ts_int_to_str` was still `"%lld"` through `snprintf`, 43% of that benchmark on
its own, because only the double path had been looked at.

Nothing covered the string methods a handler calls between a document and its
digits, so `benchmarks/micro/strbuild.ts` and `strops.ts` were written, and
both were slower than node the first time they ran. The profile said the three
biggest costs were this project's own code being naive rather than anything a
library would fix. `toUpperCase` called the C library's locale-aware `tolower`
per byte through the dynamic linker, on a string it had already proved was
ASCII, for 29% of `strops`. `lastIndexOf` called `memcmp` at every position
rather than anchoring the way `tsi_find_sub` already does, for 19%. And
`ts_int_to_str` was the `snprintf` above. SIMD UTF-8 would have bought
nothing, because `u16_len_of` is already a word-at-a-time scan at memory
bandwidth and the strings a server handles are ASCII, where it never decodes at
all. Six things, each measured:

- A short string and its bytes are one allocation. Two was two free-list pops
  and two pushes for a number's spelling, which is more than the digits cost.
  `TS_STR_INLINE` is a block of one fixed size, so the release needs no length
  and the formatter writes straight into it.
- A concatenation goes over in one call. A template literal was a fold of
  binary concatenations, so `${w}=${i};` built three strings where one was
  asked for, each rescanning for a UTF-16 length both operands already carried.
  `ConcatN` carries the chain to a stack array. The rope survives it, because a
  run of three short pieces is worth one copy and a run of two is not:
  coalescing the pair measured 50% slower.
- `acc = acc + x` appends. Two rope nodes and ninety-six bytes for the six
  characters a step adds meant a 120 KB line cost nearly four megabytes of
  nodes; twenty thousand appends is thirty-four allocations and a peak of
  221 KB. The runtime cannot tell that from a count of one, because
  `const b = acc; acc = acc + "x"` has one too, so the compiler says: `AppendN`
  is emitted only where the target of the assignment is the first operand.
- `join` is one allocation. It was two concatenations an element, so twenty
  thousand words built forty thousand nodes. The length is a sum for strings
  and arithmetic for everything else, because every other spelling fits
  `TS_NUM_BUF`.
- The compact form's separators are compile-time. Whether a property owes a
  comma is which field it is in the layout, so `,"name":` goes over as one
  literal; the indented form still works the depth out per value, so the call
  site picks between two strategies, and the first optional field ends the
  static one.
- A short copy is not a call. `memcpy` of a length the compiler cannot see is a
  call into the C library that costs more than the four bytes of a property
  name, a fifth of the JSON benchmark and a quarter of the concatenation one.
  `tsi_copy_small` is two overlapping loads and stores.

Medians on the machine this was written on, `RUNS=7 ./benchmarks/micro/run.sh`:

```
                          before   after    node    bun
json     (27 KB doc)        39 ms   25 ms   37 ms  40 ms
numstr   (600k numbers)     24 ms    5 ms   10 ms  12 ms
strbuild (concat, template, join)
                            73 ms   33 ms   40 ms  34 ms
strops   (15 methods)       53 ms   27 ms   41 ms  31 ms
```

`numstr` reached two times node and two and a half times bun; the others are
one and a half. What is left in all three is the same thing: a short-lived
string is an allocation and a release, where V8 bump-allocates and frees
nothing until a scavenge. The temporary in `("" + i)` or
`s.toUpperCase().length` provably does not escape its expression, and the
escape analysis that already puts a `new` on the frame is what would answer it.
What stops it is that a frame slot must never reach a rope node and never be
handed back by an early-out that returns its argument, which is three guards in
the concatenation path, and a mistake in any of them is a dangling pointer
rather than a failing test.

## What holds it

Every construct here has a fixture under `tests/conformance/` that is
byte-identical under bun and node on stdout and stderr both, and clean under
the `tsc` flags the gate uses; stderr matters, because a bun warning on a
negative `setTimeout` delay once failed an example whose behaviour was
identical. Every construct that allocates has a case under `tests/leaks/`,
which `just leaks` runs at five hundred turns and at a thousand and requires
`live=` to be equal; the absolute number moves with the length of the path the
executable is at, since `argv[0]` is a string the program keeps, so only the
comparison means anything. `just rc` compiles every program a second time
under `--rc-check`, `just sanitize` runs them under the address and
undefined-behaviour sanitisers, `just runtime` runs the C tests under
`runtime/tests/`, `just abi` holds every `ts_` helper against the table, and
`just linux` runs the epoll half. `just ready` is all of them.

The micro benchmarks hold the loop's own numbers as well as the file and
string ones: `benchmarks/micro/run.sh` keeps `await` at 9 ms, `spawn` at 2 and
`timers` at 1, against bun's 21, 5 and 1 and node's 26, 10 and 6. The timer
number is the shape of a measured claim: 1266 ms to 1 ms on twenty thousand
creations when the sorted list became a heap, against node's 7 and bun's 2,
with `benchmarks/micro/timers.ts` holding it there. `benchmarks/server/run.sh`
and `benchmarks/todo/run.sh` are the server's, the second being a whole API
under load against bun, node and axum, and `just bench` compares every
benchmark against a baseline with instructions retired as the regression
signal.

## What is left

Files. `fs/promises` declares and names `watch`, `lchmod`,
`constants` and `mkdtempDisposable`, and `FileHandle` names `readLines` and
`readableWebStream`. `watch` needs the platform's own notification interface,
`inotify` and `kqueue`, behind a surface nothing here has. `glob` has two of
node's options left, `followSymlinks` and `maxDepth`, each a branch of the
walk that was not transcribed, and its matching without regard to case on
macOS is written and has not been run there. `lchmod` exists on macOS alone
and node refuses it elsewhere. `constants` is a namespace of numbers rather than a
function; `fs.constants` on the synchronous module is built.
`mkdtempDisposable` answers `{ path, remove }` with an `asyncDispose`, which
needs a layout the compiler would have to build and a `using` to be worth
having.

The loop. `io_uring` on Linux, which has no macOS equivalent. The kqueue
changelist riding into the next wait. Edge-triggered polling is declined rather
than pending, for the reason above.

Encoding. The Encoding Standard's other encodings throw by name. The reason
recorded when that was decided was that shipping ICU to answer `shift_jis`
was not a trade to make quietly; ICU is vendored now for `Intl`
([intl.md](intl.md)) and sliced per program, so the reason has changed and the
decision has not been retaken.

Streams. The BYOB reader in all three of its spellings, `type: "bytes"`,
`getReader({ mode: "byob" })` and `read(view)`, each refused by name. The
refusal still cites the aliasing question `subarray` waited on, and that
question has been answered, so what remains is the work rather than a decision.
`ReadableStream.from`, where `new ReadableStream({ start(c) { ... } })` is what
enqueues a known sequence. `values()`, since `for await` is already the
iterator. `CountQueuingStrategy`, `ByteLengthQueuingStrategy` and a strategy's
`size`, where a program is told to write `{ highWaterMark: n }`, which is what a
chunk counting as one already means here. The options argument of `pipeTo` and
`pipeThrough`. `WritableStreamDefaultController.signal`, which needs an
`AbortSignal` raised from the runtime. A transformer's `cancel`. A chunk type
that is not `Uint8Array` or `string`. And the five `async` callbacks, which
wait on `Awaitable<void>` getting a calling convention.

HTTP. A synchronous handler that throws takes the process down rather than
answering 500. Backpressure is bounded per connection and not across the loop.
`statusText` in a response init. `formData()`. An options argument to `serve`,
which is where a per-program body cap would go. `URLPattern`, which is on the
required list and undeclared; a regular expression engine exists now under
`crates/tsllvm/src/regex/`, so the reason it waited has changed.

Strings. A short-lived string on the frame rather than the heap, behind the
three guards above, which wants its own change and its own gate.
