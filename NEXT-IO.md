# Prompt: the runtime a server needs, and what it is allowed to cost

The loop can wait on descriptors and hand work to threads. Nothing in the
language can open a socket, no typed array has a method, and `fs/promises` has
one function. This is the list between here and a program that serves HTTP,
ordered so that each stage is provable on its own.

## The rule this is all written against

`CLAUDE.md` already says it and it decides every argument below: **the
observable result is node's, and how it is produced is ours.** Node's internal
design is not a specification. Its threadpool size, its stream machinery, its
buffer strategy and its syscall choices exist because a JIT on one thread had
no other option, and none of them binds this runtime.

What does bind it: output, property order, promise and timer ordering, exit
status, and the text of an error a program can print. Those are node's, and a
difference in any of them is a bug however much faster it made something.

So "optimise it" here means: keep every one of those identical, and change
whatever else pays.

## Non-negotiable, in priority order

1. `just ready` green, and every new construct gets an example that runs under
   bun, node and `tsc --strict --noUncheckedIndexedAccess`. Byte-identical
   stdout **and stderr**: `just conformance` compares both, which is how a bun
   warning on a negative `setTimeout` delay failed a passing example.
2. An unsupported construct is a compile error naming it. Half a `Uint8Array`
   that silently answers wrongly is worse than one that refuses.
3. Every counted type stays counted. `--rc-check` both ways, and a case in
   `tests/leaks/` whose `live=` is flat at two sizes.
4. A claim about speed comes with the measurement that made it. The timer heap
   is the shape: 1266 ms to 1 ms on twenty thousand creations, against node's 7
   and bun's 2, with `benchmarks/micro/timers.ts` holding it there.

## Where this stands

Stages 1 to 7 are done. Stage 8 has six of its seven parts and the one it has
not is blocked on a decision another stage owns, which is written where it is
rather than here. Stages 9 to 12 are not started, except the
options object, which Stage 8 needed and which is done. The list of what is
left is near the end of this file, because it carries the decisions each part
rests on.

The runtime is fourteen units and one vendored parser behind twelve headers.
`TsLoop` owns the scheduler state, a `TsPoll` and a `TsQueue`, so a second loop
is a struct away rather than a rewrite. `pump_once` drains completions, runs
one ready task, or waits on the earlier of a timer and a descriptor, and
returns as soon as it has run one so its caller can look before it waits again.
Three deadlock checks ask whether anything is ready, pending, watched or in
flight.

`runtime/probes/readiness.sh` settles the four platform questions the poller
rests on, and `runtime/tests/` holds the C-level cases across the poller, the
pool, reference counting, the UTF-8 decode and the streaming half of the
`TextDecoder`. `just linux` builds the same runtime and runs the same compiled
programs against real epoll in a container, and it is part of `just ready`.

**Two stages above are not finished.** `Uint8Array` has its methods and not
`subarray`, the ES2026 base64 and hex pairs, or the other widths.
`node:fs/promises` answers every export it declares or names the gap: what is
named is `glob`, `watch`, `lchmod`, `constants`, `mkdtempDisposable`, the
`FileHandle` streams, and the `Temporal.Instant` getters on `Stats`. `statfs`,
`opendir`, the `FileHandle` read and write pair and the `Date` getters have
since been built. Neither stage blocks anything below.

## Stage 1: compile the epoll half

About a hundred lines of `poll.c` have never seen a compiler. Everything here
was written and measured on Darwin, so only the kqueue branch exists in any
real sense.

Untested code is worth less than slow code, so this comes before every
optimisation below. On a Linux box: build, run `runtime/probes/readiness.sh`,
run `just runtime`, then `just ready`. The probe is the one that
matters, because it asks the platform rather than the wrapper.

**Done**, through `just linux`, which builds a Debian image and runs the probe,
the C tests, and eight compiled programs whose output has to match what the
host produced for the same IR. It is part of `just ready`.

Four bugs lived only there. Strict `c23` sets `__STRICT_ANSI__` and libc then
hides `clock_gettime`, so three units did not compile. `usleep` left POSIX in
2008 and is hidden by the same rule, which the probe and both C tests used. The
unopened-poller fallback had been added to the kqueue half twice and the epoll
half not at all, which would have spun a core on every timer. And
`__gxx_personality_v0` is in libc++abi on macOS and libstdc++ on Linux, so a
compiled program did not link at all. That last one is gone rather than fixed:
`runtime/personality.c` is the routine the pads name now, and neither library
is asked for it. See `NEXT-LIBCXX.md`.

Alpine was the first attempt and was the wrong choice: musl hid the missing
libc++abi behind a stack-protector relocation error that sent me after `-fPIC`
for two rounds. glibc reported the real one immediately.

What it measured, and the one that decides the socket layer: a refused
connection arrives differently. kqueue reports it writable with `EV_EOF` set;
epoll reports **neither**, only `EPOLLERR`. A socket layer that waits for a
writable event to complete a connect will hang on Linux. Both paths have to
read `SO_ERROR`, and the error case has to be one of the things that wakes a
pending connect.

`avail` is -1 on epoll and a byte count on kqueue, so nothing may come to
depend on it. `epoll_wait` takes whole milliseconds and `poll.c` rounds up, so a
sub-millisecond wait still waits rather than spinning: measured at 0.62 ms
there against 0.50 ms here.

The container is Debian and so glibc, which is what the Dockerfile says and
what this paragraph used to deny: it claimed musl, which is what the first
attempt used before Alpine was abandoned. Believing it cost a round trip,
because glibc and musl hide different things. glibc guards `realpath` behind
`__USE_XOPEN_EXTENDED`, which `_POSIX_C_SOURCE=200809L` does not set, so
`fs.c` compiled on macOS and not there; `-D_DEFAULT_SOURCE` is the Linux
counterpart of the Darwin escape and turns those declarations back on without
giving up the pinned standard. It is in `crates/tsllvm/src/main.rs` beside the others, which
is the only place that decides how the runtime is built.

## How a member gets added at all

This changed under the stages below, so read it before writing one.

Every method, static, global and node module is declared in `crates/tsllvm/src/api/`, one
file per service, and both halves of the compiler read it. A member is a line
carrying its signature and how it lowers, and `CLAUDE.md` has the four ways it
can lower. Implementing something is turning one `Todo` into an `Rt`, an
`Intrinsic` or a `Custom`, plus a runtime helper and its `rt.rs` line where it
needs one. Neither `infer.rs` nor `crates/tsllvm/build.rs` is touched.

The whole surface is declared, including what does not exist, so a gap is an
error naming the member rather than a member that silently is not there. That
is the working loop for everything below: the list is already written down and
the job is reducing it.

## Stage 2: `Uint8Array` grows methods

**Done.** `fill`, `set`, `slice`, `indexOf`, `includes` and `at` are in
`crates/tsllvm/src/api/bytes.rs` and identical to node, including negative bounds and the
`ToUint8` truncation, and `runtime/bytes.c` is their unit. `for...of`, spread
and `b[i] += 1` all work.

Five of the methods were one line of table each and no code in the compiler.
`at` is the one that is not, and it is `Custom` for the reason the table says:
it answers `number | undefined`, so the range test is a branch and only the
branch that has an element allocates a box. A negative index folds back before
that test, which is the whole difference from `b[i]`.

`b[i] += 1` reads, operates and stores, and the read is what makes it more than
a store: outside the array it is `undefined`, so the arithmetic runs on a NaN
and the answer is one, which is what node prints for `b[9] += 1`. It carries a
`tsc-diverges: TS2532` for the same reason `array_growth.ts` does.

Fixing that one turned up a divergence beside it: `b[0] = 3.7` answered 3 and
should answer 3.7. The value is what was assigned and the payload is what was
kept, and narrowing before the expression's value was taken collapsed the two.

Still missing: `subarray`, the ES2026 base64 and hex pairs, and the other
widths.

`subarray` is the interesting one and the reason to do it early: it is a view
over the same bytes, which is the first aliasing this runtime has. Two views
over one buffer means the TBAA tags in `emit.rs` stop being able to claim that
an array's payload is unaliased. Decide that before writing `subarray`, not
during. `slice` copies and has no such problem, so it is the cheap half.

Then the ES2026 pair, `toBase64` and `toHex` with their `fromBase64` and
`fromHex`. Those are where a dependency earns its place: simdutf does base64 at
memory bandwidth and is already the implementation in node, bun and WebKit.

And the other widths. `Prim` in `ty.rs` has one variant and is shaped for more;
`Uint16Array` and the rest are a variant each plus a line of table, because the
width is storage and the element is a `number` either way.

## Stage 3: the rest of `fs/promises`

**Mostly done**, in `runtime/fs.c`, which is the async half and its own unit.
`writeFile`, `appendFile`, `unlink`, `rm`, `rmdir`, `mkdir`, `access`,
`rename`, `copyFile` and `readdir` are there beside `readFile`, and each is the
same shape: a plain C struct across the boundary, the syscall on a pool thread,
the counted value built in `done` on the loop thread. The rule is in `pool.h`
and it is not advisory: the bump allocator is one unlocked global, so a
`TsString` built on a pool thread is a data race that `--rc-check` cannot see
and the sanitiser will not reliably catch either.

**Done.** `stat`, `lstat`, `open`, `chmod`, `chown`, `lchown`, `link`,
`symlink`, `readlink`, `realpath`, `truncate`, `utimes`, `lutimes`, `mkdtemp`
and `cp` are there too, and so is the `FileHandle` half: `close`, `readFile`,
`writeFile`, `appendFile`, `stat`, `truncate`, `chmod`, `chown`, `utimes`,
`sync`, `datasync` and the `fd` it holds.

`Stats` and `FileHandle` are types now, alongside `AbortSignal` and the rest:
counted, built by the completion on the loop thread, and declared in
`crates/tsllvm/src/api/stats.rs` and `crates/tsllvm/src/api/filehandle.rs`. Neither needed a helper per
member. A `Stats` is fourteen numbers behind one accessor and seven mode tests behind
another, with the index and the `S_IFMT` value passed as constants by the
table. That is new: a property on a receiver type now comes from the same list
its methods come from, rather than from a hand-written arm in each of two
files.

A `FileHandle` owns its descriptor. `close` gives it back and the drop closes
it too, so a program that forgets to close one does not leak a descriptor per
call, which is the failure that takes a process down rather than growing it.
`tests/leaks/fs_promises.ts` opens one per turn and never closes it.

What is left is declared `Todo`, so a program reaching one is told which member
is missing, by name. `glob` and `watch` answer async iterators over objects the
compiler would have to lay out. `lchmod` exists on macOS alone and node refuses
it elsewhere. `constants` is a namespace of numbers rather than a function.

Three that were on this list are built, and the reason given for two of them
was wrong rather than expensive. `read` and `write` on a handle answer
`{ bytesRead, buffer }`, and this said the runtime cannot build an object type
it was not given; `crates/tsllvm/src/api/record.rs` exists so that it can, being handed the
counting operations for a layout it never names, which is how `statfs` answers
eight numbers. `opendir` answers a `Dir`, which is a builtin type rather than
an object the compiler lays out, and `for await` over one is the same
`StepPair` a stream and an async generator answer.

**The message a rejection carries is node's, and node's is libuv's rather than
`strerror`'s.** They disagree: `EEXIST` is "file already exists" in one and
"File exists" in the other, and `EPERM` is lower case in one and capitalised in
the other. `util.getSystemErrorMap()` is where the table in `fs.c` came from,
and the socket errors are in it too because a failed connect will need them.
The form differs per call as well: two paths for `copyfile` and `rename`, no
path at all for a failed read through a `FileHandle`, and errors of node's own
rather than the syscall's for `rm` and `cp` on a directory and for any
operation on a closed handle, which answers "file closed".
`tests/conformance/fs_promises.ts` checks every one of them.

**Which node is the reference is now pinned**, in `mise.toml`, because the
answer moved: node 26 names the path in a failed `read` and node 22 does not,
so the same program was identical to one and not the other. The gate scripts
resolve that pin themselves rather than trusting the shell's PATH, since a
machine's own default is exactly the kind of difference that gets blamed on
the compiler. 26 is also the first node that cannot run an `enum` at all: it
strips types rather than transforming them, and the flag that generated an
enum's code was removed. `just conformance` says so on the one file it affects
rather than dropping node from the comparison, which is what it did when the
flag first disappeared: it reported "all identical" about bun alone.

Three divergences turned up while writing it, all of them in code that already
existed:

- **`readFile` of a directory answered the empty string.** `fseek` to the end
  of one reports a size and `fread` then reads nothing without failing. Reading
  through `open`, `fstat` and `read` is what makes it the error node reports.
- **`readdir` answered the order the filesystem kept.** Node reads a directory
  through `scandir`, which sorts with `strcmp`, which is also why its error
  names `scandir` rather than `readdir`. Both halves sort now. bun does not,
  so an example that prints one has to sort it itself.
- **The encoding argument was type-checked and then dropped.** `readFile(p,
  "hex")` was accepted and answered the UTF-8 reading of the bytes. The
  parameter is now the literal set that is actually decoded, so anything else
  is an error naming it.

Three more turned up beside it, in surfaces this work only passed through:

- **`codePointAt` shared `charCodeAt`'s helper**, so it answered a surrogate
  rather than a code point outside the basic plane, and NaN rather than
  `undefined` outside the string. It has its own helper and its own type now.
- **`(255).toString(16)` answered 255.** The table dropped the radix under a
  comment calling that safer than a wrong answer; base ten *is* the wrong
  answer. V8's `DoubleToRadixCString` is what node prints and what this does
  now, fraction expansion and all, checked against node over 27 values and 7
  radices.
- **`await` of anything that is not a promise emitted IR that did not
  verify.** It is legal and it wraps the value in a resolved promise, which is
  what it does here now.

And one that was not in `fs` at all but was found by the same probe: `await`
did not yield when the promise had already settled, so the ordering of a task
against its caller was wrong. `tests/conformance/await_ordering.ts` is the
file that would have caught it, and `crates/tsllvm/src/coro.rs` says what replaced it.

### Bytes that are not UTF-8

`readFile(p, "utf8")` is a decode, and node replaces each maximal invalid
subpart with U+FFFD. Passing the bytes through unchanged answered a different
string and a different `.length`: `a\xff b` is three code units under node and
was four bytes here.

The rule is the one that is easy to get wrong: one U+FFFD per *maximal
subpart*, not per byte and not per sequence. `c3 62` consumes only the `c3`, so
the `62` survives. `c0 af` is two, because `c0` is never a lead and `af` is
then stray. `ed a0 80` is three, because a surrogate cannot be spelled and each
byte after the rejected lead is stray in turn. `runtime/tests/utf8_test.c` has
eighteen cases taken from node's own answers, and the comment in it names the
one-character mistake that makes four of them come out short.

The pass that validates is the pass that counts the UTF-16 length, so a file
that is valid pays nothing for the check, and it runs on the pool thread where
the bytes already are.

## Stage 4: sockets, and the watcher

**Done**, in `runtime/net.c`, and the design item was the lifetime.

A watched descriptor is a counted object with its own kind, `TS_OBJ_WATCH`,
holding the descriptor, the interest the poller has for it, and one pending
operation per direction: `accept` and `read` on the readable side, `connect`
and `write` on the writable one. Two things hold it. The program holds it while
its variable is in scope, and the poller holds it while the descriptor is
registered, so a socket dropped with a read outstanding stays alive until the
read settles and one whose read has settled and whose program has forgotten it
closes at once rather than at exit.

The hazard is handled where it was said it would be: `deliver` in `async.c`
takes a reference on every tag in an event batch before it hands any of them
over, handles them, then releases. So a watcher freed by an earlier event in
the same batch is still there when the later one names it, and every path in
`net.c` is free to release the poller's reference in the middle of handling an
event.

The four platform answers, each where it ended up:

- **Drain before EOF** is structural rather than a rule anyone has to remember.
  A read reports the end of the stream only when `recv` itself answers zero;
  `TS_EV_EOF` never settles anything, it only prompts another `recv`.
- **`SO_ERROR` on a connecting socket**, and the wake is `TS_EV_WRITE`,
  `TS_EV_ERROR` or `TS_EV_EOF`. `tests/extensions/echo.ts` ends with a
  refused connection and is one of the programs `just linux` runs in the
  container, which is what proves the epoll half: kqueue calls the socket
  writable with `EV_EOF` and epoll reports `EPOLLERR` alone.
- **A failed registration** is read out of the event list, which `poll.c`
  already did.
- **SIGPIPE** is suppressed per socket, with `SO_NOSIGPIPE` on the BSDs and
  `MSG_NOSIGNAL` on Linux, rather than by changing the process's disposition.
  A program that also writes to a closed pipe behaves exactly as it did.

Two things the design gained on the way.

`tsi_poll_set(p, fd, was, mask, tag)` replaced the add-and-delete pair, because
a socket changes what it waits for between operations and the two backends
disagree about how: kqueue registers a filter per direction and epoll modifies
one registration. The caller passes `was` because it already knows, which keeps
the poller free of a table keyed on descriptors — a second lifetime to get
wrong beside the one that already exists. `watched` now counts descriptors
rather than calls, so a socket watched both ways is one reason to keep waiting
rather than two.

And **the interest drops to zero the moment an operation finishes**. The poller
is level-triggered, so a descriptor left registered with nothing waiting on it
reports ready on every pass and spins the loop at full tilt. That is what a
promise-shaped API owes and a callback-shaped one does not: node keeps a socket
registered because it always has somewhere to deliver the bytes. It costs an
`epoll_ctl` per operation that had to wait, and the way to get it back is the
kqueue changelist riding into the next wait, which is already on the list
below.

### The surface, and why it is not node's

`node:net` is an `EventEmitter`. A connection arrives as an event rather than
as an answer, the byte counting is a closure shared by handlers that run at
times none of them chooses, and the order listeners were added in is part of
the observable behaviour. That is the shape a JIT on one thread had no
alternative to, and it is the opposite of what monomorphises.

So the surface here is `node:net/promises`, and the split is the one node
itself drew between `fs` and `fs/promises`. Every name in it is ours. That is
what makes `connect` free to answer a promise where node's answers a socket and
fires an event later: keeping a name node also has behaving the way node's does
is the contract. Node's own `createServer`, `connect` and the rest are declared
in `crates/tsllvm/src/api/net.rs` and not built, so a program reaching for one is told which
member is missing.

`listen(port, host?)` and `connect(port, host?)` answer a `Listener` and a
`Socket`, which are two types over one runtime object exactly as
`AbortController` and `AbortSignal` are: nothing at run time tells them apart,
and what the split buys is that `listener.read(b)` does not compile. The host
defaults to loopback, because a server that answers the whole network by
accident is a worse mistake than one that has to be told to; `listen(0, "")` is
how a program asks for every interface, in as many words.

`read(buf)` fills the program's own `Uint8Array` where it lies, so a read costs
no copy at all, and answers how many bytes arrived with zero for the end of the
stream. `write(buf)` answers when every byte has gone, so the partial write a
stream socket is entitled to is the runtime's problem rather than the
program's. Only the name lookup goes to the threadpool; everything else is a
non-blocking syscall on the loop thread the moment the descriptor says it can.

The error text is node's, and node's is not one shape: `connect ECONNREFUSED
127.0.0.1:1` carries the code alone, `listen EADDRINUSE: address already in use
127.0.0.1:8080` carries libuv's words as well, and a failed read carries
neither an address nor a port. All three were read off node 26 rather than
guessed, and `tests/extensions/echo.ts` prints one of them.

### What it cost elsewhere

Two gates had to grow, and one bug came out of the leak case.

`tests/extensions/echo.reference.ts` is the mirror image of what
`not-in-conformance` was for: a program the engines run and this compiler
declines, because the construct it stands in for is a syscall rather than
something a library can do by hand. `// engines-only:` marks one. The engines
are held against each other, `tsc` still checks it, and `just conformance` compares the
extension beside it against whichever engine can run it. `just rc` and `just
sanitize` skip those files for the same reason.

And **a discarded call result was never released**. `b.fill(0);` as a statement
leaked the array it answers, once per call, and `b.slice(0, 2);` leaked the one
it built. A call that can unwind is already a terminator with a destination, so
it lands in a local and the release pass sees it die; one that cannot unwind
stayed an rvalue, and evaluating it in place gave the reference nowhere to go.
`tests/leaks/typed_arrays.ts` missed it because every call it makes is one
whose answer it binds. `crates/tsllvm/build.rs` now puts a counted discarded value in a
temporary, which is what the static-call path already did.

## Stage 5: HTTP, and the shape of the handler

**Done**, in `runtime/http.c`, and the benchmark was written first as the plan
said: `benchmarks/server/` existed, with node and bun measured in it, while the
`tsllvm` column still said `COMPILE`.

Measured on this machine at a load average of 2.5, plaintext, 32 connections,
five seconds:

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

Three findings, and each one moved a decision the plan had already made.

**The benchmark had to be rewritten before it could measure anything.** At one
request at a time, `oha` burned 147% of a core to keep a server at 74% of one,
and the bare C server, node and bun then all answered within 3% of each other
at about 48 thousand a second. That is not three servers performing alike, it
is one measurement of the client. `benchmarks/server/load.c` is the answer and
it is why TechEmpower's plaintext test pipelines sixteen deep: sixteen requests
leave in one `write`, so the client spends a sixteenth of the syscalls per
request and the server is what runs out first. The same C server then answers
846 thousand a second rather than 48.

Both depths are reported, because both are honest about something different.
`d=1` says whether a server reaches what the loopback allows, and on one
machine it cannot separate two that do. `d=16` separates them, and it is also
where `Bun.serve` falls from 49 thousand to 7: bun does not optimise
pipelining, and a table that showed only that column would be describing one
missing feature rather than a server.

**`llhttp` was the wrong parser and this file said to use it.** Against
`picohttpparser` on the same 142-byte keep-alive GET: 8.13 M requests a second
against 19.53 M, so 2.40 times. What the number also says is that the parser is
not the cost: at fifty thousand a second the difference between them is a third
of one percent of a core. `picohttpparser` is here for the other reason, which
is that it allocates nothing and hands back pointers into the buffer it was
given, and the whole design below rests on that. It is also h2o's own parser,
so the fast part of h2o is already vendored.

**The syscalls and the allocations are the cost.** A request is one `recv` and
one `send`, and on this machine that is most of what it costs at all. So the
thing worth optimising is the number of syscalls per request, and the thing
after it is what gets built per request that nobody reads.

### The design that came out of it

- **One read buffer and one write buffer for the whole loop**, half a megabyte
  and sixteen kilobytes, borrowed by whichever connection is being served. A
  buffer per connection is half a megabyte of untouched memory per idle socket.
  uSockets sizes its shared pair the same way and for the same reason.
- **The read buffer is padded past its end**, so the parser reads a word at a
  time rather than bounds-testing every byte.
- **Every response of a batch goes out in one `send`.** Sixteen pipelined
  requests leave as one syscall rather than sixteen, which is the whole of what
  uWebSockets calls corking and most of the distance between 66 thousand and
  841 thousand.
- **A connection stays registered for reading for its whole life.** Unlike a
  plain socket, a server always has somewhere to put the next request, so there
  is no `epoll_ctl` between two of them.
- **Nothing is built for a request nobody reads.** A `Request`'s method, target
  and headers are slices into the read buffer, and `req.method` is what turns
  one into a string; a handler answering a constant allocates nothing at all.
  bun's own issue tracker names this as the gap between `Bun.serve` and the
  uWebSockets under it: the Web objects get built either way there.
- **A request kept past its turn is detached**, every slice copied, because the
  next read overwrites what it points at. A count above one when the handler
  returns is what asks for it, so the copy happens exactly where the program
  asked and nowhere else.
- **The `Date` header is rebuilt once a second**, from a clock read taken once
  per batch rather than once per request.

### The surface, and what WinterTC actually says

WinterTC's Minimum Common API, ECMA-429, requires `Request`, `Response`,
`Headers`, `fetch`, `URL`, `URLPattern`, the streams, `TextEncoder` and
`TextDecoder`. It does **not** standardise how a server is started, and that is
not an oversight to route around: TC55's Sockets API proposal is explicit that
it covers connecting and not listening, and every runtime that serves HTTP
spells the entry itself as `Bun.serve`, `Deno.serve` or a default export with a
`fetch` on it.

So `serve(port, handler, host?)` is ours and takes the argument shape those
agree on. `node:http`'s own `createServer` is declared and not built, in the
same file, so a program reaching for it is told by name.

`new Response(body, init)` is the one standard shape that is refused rather
than declared: the second argument is an object literal the runtime would have
to be given a layout for. `response.headers.set(...)` is the standard mutable
way to add a header and is what a program uses meanwhile. The constructor
options for `TextDecoder` show what the answer looks like when it lands: the
compiler reads the literal at the call site and passes the flags, so nothing is
built at run time and a misspelled option is an error rather than a default.

### What is not built, and what it would take

- ~~**An async handler.**~~ **Done.** `serve` takes both shapes through one
  signature, and neither the table nor the runtime needed two.

  The type is `Awaitable<Response>`, which means the value or a promise of it
  and exists only in `crates/tsllvm/src/api/`. No source syntax produces one, so it cannot
  leak into a program; what it buys is that a handler answering directly and a
  handler answering a promise are both assignable to the same parameter, which
  a general `A | B` would also give and at far greater cost. Function return
  covariance is the other half: a function may answer something more specific
  than the position asks for, and the parameters have to match exactly, which
  is the only sound direction.

  The runtime is told nothing. A `Response` and a promise each carry a kind
  word in their first eight bytes, so `call_handler` sees which came back. The
  synchronous path costs no promise and no task, which is what the plaintext
  number measures; the asynchronous one parks through `tsi_promise_continue`, a
  continuation the runtime owns. That is the third thing that waits in this
  loop, beside compiled code with a resume point and a completion posted from a
  pool thread, and it is a task whose `resume` is a C function: the scheduler
  cannot tell the difference.

  A handler that has not answered stops the connection reading. Answers go out
  in the order they were asked for, and the buffer the requests behind it are
  sitting in belongs to the loop rather than the connection, so what is left of
  the batch is kept and parsed when the handler settles rather than on the next
  read, which may never come.
- ~~**A request body.**~~ **Done**, buffered, in Stage 7. `req.text()` and
  `req.bytes()` answer it, `new Response(bytes)` sends one, and chunked is an
  answer rather than a 501. A body that arrived with its headers is borrowed
  where it lies and costs no copy at all; one that did not is collected into a
  buffer the connection owns. The handler runs once it is all there, which is
  what buffered means and what Stage 8 changes.
- **HTTP/2 and HTTP/3.** `nghttp2` is the right shape for the first and is
  already what this file named: MIT, and a pure byte-in, byte-out state machine
  with no I/O and no event loop of its own, so it drops onto this loop with
  nothing to reconcile. `libh2o` would bring both protocols and its own event
  loop with them, which is the one thing this design is arranged to avoid.
- **A handler that throws.** It unwinds out of the loop rather than becoming a
  500. Answering 500 the way bun and Deno do needs the call wrapped in a
  catch-all the compiler would emit.
- **Backpressure is bounded per connection and not across them.** A slow reader
  costs one buffer rather than an unbounded queue, and a thousand slow readers
  cost a thousand buffers. A cap across the loop is the next thing that shape
  needs.

One difference from node is deliberate. A malformed request after a good one on
the same connection gets its 400 here and gets silence there: node answers the
first, raises `clientError` and destroys the socket. Both are what RFC 9112
allows, and saying what went wrong is the more useful of the two. It is not a
divergence under the contract, because `serve` is not a name node has; the
`createServer` adapter, when it lands, has to do what node does.

One bug in it is worth naming because the benchmark could never have found it:
**a response body larger than the write buffer answered 500.** The buffer is
sixteen kilobytes and the plaintext body is thirteen, so every number above was
measured through a path that worked while any real page did not. A body that
does not fit is now sent on its own, after the head, and
`tests/extensions/serve.ts` asks for a 128 KB one for that reason. A
benchmark is not a test.

## Stage 6: the optimisations, each with its measurement

None of these changes an observable result, which is why they are allowed at
all.

**Done, and here is what each was worth.** The three file benchmarks are
`benchmarks/micro/readfile.ts`, `readmany.ts` and `writefile.ts`, and they were
written before any of this was changed. Medians of seven, macOS, load average
2.5, against the node `mise.toml` pins:

```
case         tsllvm    bun   node
readfile         60    126    106     100 reads of 8 MB
readmany         95    118    116     2000 reads of 2 KB
writefile        61     64    134     100 writes of 4 MB
```

**These were 182, 178 and 130 for node when this section was first written, and
that was node 22.** node 26 reads the same eight megabytes in 106 ms and the
two thousand small ones in 116. So most of the margin the paragraphs below
claimed has gone, and none of it went because anything here got slower: our own
three moved by a millisecond or two over the same period. What each change was
worth is still what it says. What the comparison is against is a faster engine
than it used to be.

- **`read_run` was `fopen`, `fseek`, `ftell`, `rewind`, `fread`.** Now `open`,
  `fstat`, `read`: fewer syscalls, no FILE-layer buffer, and a directory
  becomes the error node reports rather than an empty string.
- **The bytes were copied twice**, malloc'd on the pool thread and copied into
  a bump block on the loop thread. A string can now own a `malloc` buffer
  (`TS_STR_OWNED`), so the pool thread fills the buffer the string keeps and
  the loop thread does nothing but wrap a pointer.
- **`fstat`'s size is believed.** Reading until `read` answers zero costs one
  more read than there were bytes, and making room for that read grew the
  buffer to twice the file and trimmed it back, copying the whole thing each
  way. Only a file with no size to believe grows now: a pipe, or a Linux
  `/proc` entry, which reports zero and then hands over kilobytes.
- **A large buffer is kept rather than given back.** `malloc` of a few
  megabytes is a fresh anonymous mapping and every page is zero-filled by the
  kernel before the read overwrites it. Reading into a buffer already faulted
  in is 13.3 ms against 23.1 for twenty 8 MB reads, so blocks go through a
  small locked cache in `core.c`, bounded per block and in total.
- **The UTF-16 length is counted on the pool thread**, where the bytes already
  are, and eight bytes at a time. Byte at a time is 30 GB/s, one word is 190,
  four words is 400, which takes the scan out of the cost of a read entirely.
- **`writeFile` does not copy its payload.** The string is flattened and its
  count raised on the loop thread and the pool thread reads the bytes where
  they are. This is the one place a pool thread sees a counted pointer and the
  comment there says why it is safe: what `pool.h` forbids is allocating off
  the loop thread, and copying to obey the letter of it doubles every write.
- **`O_TRUNC` was two thirds of the cost of a large write.** It frees every
  page the file had before a byte is written and the write allocates them all
  again. Overwriting in place and shortening only when there is something to
  shorten: 95 ms for `O_TRUNC`, 58 for truncating afterwards unconditionally,
  52 for asking `fstat` first. The file is byte for byte the same.

**Measured and not taken.** `mmap` with `MADV_WILLNEED` reads the same 8 MB
file in 8.2 ms against 13.3 for the best `read`, which is 2.7 times the naive
one. It is not taken because a file truncated while it is mapped raises SIGBUS
on the next touch, and a process that dies is worse than one that is slow.
There is no way to have the speed without the window: making the pages private
means writing to them, which is the copy `mmap` was avoiding.

**What the numbers on this machine mean.** A syscall here costs about nine
microseconds: `open`, `fstat`, `read`, `close` and a `malloc` measured at 43 to
47 microseconds in plain C, and `readFile` of an empty file measures 44. So the
per-call figure is the machine rather than the runtime, and the way to beat it
is to make fewer syscalls rather than faster ones. `fcntl(F_RDAHEAD)` was
dropped for that reason: no measurable gain on macOS against a syscall that
costs as much as the read. Linux keeps `posix_fadvise`, which is cheap there.

The other thing the numbers hide: macOS starts a briefly-busy process on an
efficiency core and promotes it only once it stays busy. The same read loop
costs 2.20 ms a read at twenty iterations and 0.77 at a hundred, while bun and
node stay flat at 1.27 and 1.61. Every benchmark here runs long enough to be
measuring the work rather than the promotion, and one that does not is
measuring the scheduler.

**`pump_once` takes back work the pool has not started**, when it has no timer
and no descriptor and would otherwise sleep. That is free rather than a blocked
loop: with nothing registered and nothing due, a completion is the only thing
that could have woken this thread, so running one on it delays nothing. It
takes one, so several submitted together still get the pool's parallelism, and
a loop with a socket open never takes the path at all. Measured here it fires
on every call and saves nothing, because the syscalls are the whole cost; on a
machine whose syscalls are a microsecond it is the difference between three
microseconds and fifty.

A spin on the completion queue was tried beside it, for the case where a pool
thread got there first, and removed again: with the work itself costing forty
microseconds of syscalls here, the spin expires every time and is pure waste,
and there is no machine to hand where it could be shown to pay.

**Next, and it is the one with room left.** A file operation is four syscalls
and two thread hand-offs, and on Linux `io_uring` removes both: an open, a read
and a close chain in one submission, and the completion arrives on a ring the
loop's epoll already watches. There is no equivalent on macOS.
- **kqueue registration spends its own `kevent` call.** The changelist can ride
  into the next wait instead, which makes a registration free. It complicates
  error reporting, because that arrives through the event list.
- **The pool is one mutex and one condvar**, signalled per submit. That is
  libuv's shape and it is not the bottleneck at four threads doing file I/O. It
  would be with per-worker queues and stealing, which is tokio's.
- **Level-triggered only.** Edge-triggered is faster and requires draining to
  `EAGAIN` on every event; a missed drain is a hang that appears under load and
  nowhere else.
- **A batch is capped at 64 events** on the stack.

And the one that is not in the runtime at all: `just ready` is eight minutes,
of which the compiler is no longer the largest part. Four recipes each walk the
whole example set independently and `tsc` runs once per file rather than once
over all of them. Batching that would save more than the object cache did.

## Bytes and strings, which had no bridge at all

`TextEncoder` and `TextDecoder`, in `runtime/encoding.c`. WinterTC requires
both and until they existed nothing here could turn the bytes a socket carries
into a string, which made every HTTP example contrived.

The whole of the Encoding Standard's behaviour is there: the label table with
every alias of each encoding it decodes, the byte-order marks, `fatal`,
`ignoreBOM`, and the state a chunked decode carries between calls. Four
encodings are decoded, UTF-8, UTF-16LE, UTF-16BE and windows-1252, and a label
the standard has and this does not decode is refused by name, because node
reaches the rest through ICU and answering `shift_jis` wrongly is worse than
saying so.

`tests/conformance/encoding.ts` is byte-identical under node and bun on
every one of those, `latin1` mapping to windows-1252 included, which surprises
people and is what the standard says.

The streaming form is there as well now, both ways round.
`decode(bytes, { stream: true })` reads the flag off the literal at the call
site, the way the constructor's two options already did. `TextDecoderStream` is
that same decoder with the chunked path turned on. A code point split across
two chunks comes out once and whole rather than as two replacement characters,
and the last call turns a sequence that never finished into the one replacement
the standard says.
`runtime/tests/encoding_test.c` holds the behaviour underneath both against
node's answers, including a code point split across three chunks and a
surrogate pair split across two.

## Ten bugs the stages found in code that already existed

Not one was in what was being built, which is the usual way of it: a new caller
is what walks the path an old one never took. Three more were in the HTTP layer
itself and are in Stage 5 with the rest of it, and the three Stage 7 found are
with that stage: a loop that had ever made a timer stopped waiting on
descriptors, `Response.text()` was typed as a promise and answered a string,
and two status codes had no text.

**A discarded call result was never released.** `b.fill(0);` as a statement
leaked the array it answers and `b.slice(0, 2);` leaked the one it built. A
call that can unwind is already a terminator with a destination, so it lands in
a local the release pass watches; one that cannot stayed an rvalue evaluated in
place, with nowhere for the reference to go. `tests/leaks/typed_arrays.ts`
missed it because every call it made was one whose answer it bound.

**`n++` on a binding from an enclosing scope was refused.** The update looked
only at the current function's locals, while the ordinary assignment beside it
asked the global table first, so `n = n + 1` worked and `n++` answered "`n` is
not in scope". The two share one resolver now, which is what stops them
disagreeing again.

**`pump_once` waited after running a completion.** It drained the completion
queue and then fell through to the wait in the same call, so a completion that
registered a descriptor was followed immediately by a sleep on that descriptor
with the answer already settled. Nothing could reach it while a completion only
ever settled a promise; `await serve(...)` at a module's top level hung on it,
and only sometimes, because a loop that stole the work instead ran `done` and
returned before it got there. Sampling the hung process is what found it: the
loop in `kevent`, all four pool threads idle.

A fourth was found beside them: kqueue's change call was passing an event list,
so registering a descriptor also collected whatever was ready and discarded it.
With room for none, a failed change is reported through `errno` instead, which
is what `poll_test.c` already checked for.

And a fifth, which every gate here was blind to. **Nothing ever flushed
stdout.** libc block-buffers anything that is not a terminal, so a server that
wrote its port and then served for an hour showed nothing for that hour: the
line sat in a buffer nothing was going to flush. Every program in this
repository exits promptly and exiting flushes, which is why no test could see
it. Node writes stdout through on every `console.log`, to a pipe and to a file
alike, and that is what this does now.

A sixth and a seventh came out of building the async handler, and neither was in
it. **The prelude's list of the runtime's element-operation tables had
drifted**: `ts_elem_stats` and `ts_elem_fh` were referenced and never declared,
so `async function f(): Promise<Stats>` emitted IR naming a symbol the module
had not heard of and failed at the link. Each one is declared where it is used
now, so the list and the uses cannot disagree again.

And **`Promise.resolve` of a value the expression just built released it
first**. Converting a pointer to raw bits makes that conversion the value's
last read, so the release pass put the release there, before the promise it was
on its way to had taken its own reference. `ROADMAP.md` already listed the
trap; both this and `await` of a non-promise were standing in it. A pointer
goes over as a pointer now. Only a heap value showed it, because a literal's
count is zero and releasing one does nothing, which is why
`await Promise.resolve("x")` was fine and `await Promise.resolve("a" + b)` was
a use-after-free.

**Every one of these is now held by something that fails when it comes back**,
and each of those was checked by putting the bug back and watching it fail
rather than by assuming. Three needed new coverage, because nothing that
existed could see them:

- `poll_test.c` fires a wake with nothing waiting, makes a registration, and
  requires the wake to still arrive. With the event list back, zero events.
- `just conformance` reads the output of a program that is *still running* and then
  kills it. Every other program in that file exits promptly and exiting
  flushes, so this was invisible to all of them; without the line buffering it
  reads nothing at all.
- `tests/extensions/serve.ts` sends something that is not a request, a
  request whose body is followed by another request, and a body larger than the
  write buffer.

The leak cases catch three of them on their own: the discarded result takes
`tests/leaks/typed_arrays.ts` from a flat 624 bytes to 112 thousand at a
thousand turns, `Promise.resolve` of a built value trips `--rc-check` in
`tests/leaks/rejection_and_all.ts`, and `n++` on an outer binding was a
compile error rather than a wrong answer.

## What is left, in the order it has to arrive in

The server answers requests and reads their bodies, and everything it reads it
reads whole. Everything below stands between that and a program worth writing,
and the order is not a preference:
each one is either blocked by the one above it or is cheap enough that doing it
first saves doing the harder thing twice.

Two stages above are not finished either, and they are here rather than left
implied. **Stage 2 has `subarray`, the ES2026 base64 and hex pairs, and the
other typed array widths.** **Stage 3 has its `Todo` list**: `glob`, `watch`,
`lchmod`, `constants`, `mkdtempDisposable`, the `FileHandle` streams, and the
`Temporal.Instant` getters on `Stats`. None of those blocks anything below, so
they are not in the numbered sequence; `subarray` is the one with a decision in
it rather than a feature, and it is Stage 11.

### Stage 7: a body, buffered

**Done.** `req.text()` and `req.bytes()` answer the body, `new Response(bytes)`
sends one, and `Transfer-Encoding: chunked` is an answer rather than a 501.
`text()` is implemented by buffering even in a runtime that has streams, so
none of it is thrown away when Stage 8 lands.

**Nothing is copied for a body that arrived with its headers**, which is every
request a client wrote in one go. The message borrows those bytes where they
lie, exactly as it borrows its method and its target, and `msg_detach` copies
them only if the handler keeps the request. A chunked body that arrived whole
costs no more, because `phr_decode_chunked` rewrites the chunk headers out of
the buffer in place. The other case is the one that needs a buffer: a body
spread over several reads is collected into one the connection owns, and its
headers are copied out when the first read ends, because the read that brings
the rest is the read that overwrites them.

**The handler runs when the body is all there.** That is what buffered means
and it is the one thing Stage 8 changes: a handler that ignores the body still
waits for it today.

**The cap is 16 MB**, in `MAX_BODY_BYTES`, and it is the one number to change.
Node has none at all and its servers fall over for it; bun's is 128 MB, which
with a buffer per connection is twelve gigabytes across a hundred concurrent
uploads rather than one and a half. A declared length over it is answered 413
before a byte of the body is read, and a chunked body is answered 413 as it
passes the cap, which is the only way to know for one that declares nothing.

The buffer grows with what has arrived rather than with what was declared, and
that is the cap rather than an optimisation: reserving the declared length up
front lets a client hold sixteen megabytes for the price of a request line and
one byte. A buffer that did grow past 64 KB is given back when the request is
done, so a client that uploads once and then idles is not holding the cap for
as long as it stays connected; a smaller one is kept, which is what stops an
ordinary POST reallocating on every request.

**Bad framing is a 400 rather than a guess**, and this is where the smuggling
lives. `Transfer-Encoding` and `Content-Length` together is the shape itself:
one end reads the length, the other reads the chunks, and they land on
different request boundaries. A transfer coding that is not chunked says
nothing about where the body ends. A second `content-length` is refused
whatever it says, which RFC 9112 requires when they differ and node refuses
even when they agree. Node destroys the socket without a word for all four, so
`serve.reference.ts` writes the 400 by hand out of node's own `clientError`
documentation, and the cap by hand as well.

**`Expect: 100-continue` is answered before the body is waited for.** A client
that sends it is entitled to wait for permission, and one never given it waits
until it gives up. That was not a gap before, because a handler that ran on the
headers answered before the body was needed at all; buffering is what makes it
a hang. Node sends the 100 whether or not the body has already arrived and
answers 417 to an expectation it does not know, and so does this.

**A body is read once.** Reading one disturbs it, which the standard says in
terms of the stream underneath and both engines agree on, so a second `text()`
or `bytes()` is a rejected promise and `bodyUsed` is what a program asks first.
Their words for the rejection differ, so what the example prints is that it was
rejected. A message with no body at all is never disturbed, which is why
`new Response().text()` may be called twice and `new Response("").text()` may
not.

**A byte body carries no media type** where a string body carries
`text/plain;charset=UTF-8`. That is the standard's own body extraction read
both ways, and it is why `new Response(bytes)` is a second helper rather than a
flag: the choice of helper is the whole difference.

`req.json()` is still declared and not built, because it needs `JSON.parse`,
which is Stage 9.

### What it cost, and what that cost was made of

`benchmarks/server/body.tsllvm.ts` is the case, with node's and bun's beside
it, and `load.c` grew an optional body so that the same batch of the same
depth arrives the same way. The first number it produced said the work was not
finished:

```
case     engine      req/s d=1   req/s d=16    p99 ms
body     tsllvm          54206        82054     0.702
body     bun             49036        76169     0.747
body     node            48978        59846     1.008
hello    tsllvm          52808       849317     0.697
```

Ten times slower than the same server answering a constant, and 1.08 times
bun. A profile of it under load said where, and neither answer was the promise
or the task a body costs:

- **57% in one `send` per response.** A batch answered without parking renders
  every response into the cork buffer and sends them in one syscall, which is
  most of the distance between this server and node's. A batch whose handlers
  park answers one response per turn, so sixteen pipelined requests cost
  sixteen `send`s rather than one.
- **20% in `memmove`.** Parking copied the rest of the batch out to the
  connection and the next turn copied it back, once per request. That is
  quadratic in the depth of the batch: sixteen deep is sixteen copies of its
  own tail.

Both are fixed and neither changes an observable result.

**The tail of a batch is parsed where it lies.** `partial_off` is the whole of
it: the offset moves and the bytes do not. 82 to 96 thousand.

**Answers are held while more of the same batch is out**, and the holding is
bounded by the loop rather than by hope. `tsi_http_flush_held` runs in
`pump_once` immediately before it would sleep, which is the moment holding
stops being free: everything that could have added to the batch has run. So a
handler that turns out to be slow costs the answers ahead of it nothing, which
`serve.ts` holds with a handler that waits 300 ms behind one that does not. 96
to 758 thousand.

```
case     engine      req/s d=1   req/s d=16    p99 ms
body     tsllvm          54584       758385     0.704
body     bun             49247        76760     0.744
body     node            49260        60575     0.918
hello    tsllvm          52857       851028     0.697
```

Nine and a half times what it was, 9.9 times bun and 12.5 times node, and the
plaintext column did not move: 851 thousand against the 841 this file recorded
and the 849 the same build measured before the change, which is the spread of
two runs on one machine rather than a difference.

One difference from node came out of the same case and is deliberate. **Node
abandons an answer it is still working on when the client half-closes** and
this one finishes it. A client that has sent everything it means to send has
not gone away, and the answer it asked for is the reason it is still reading.

Three bugs came out of it and none was in what was being built.

**A loop that had ever created a timer stopped waiting on descriptors.**
`pump_once` asked `lp->timers`, the timer heap's storage, where it meant
`lp->ntimers`, the count, and the storage stays allocated after the last timer
has fired. So a loop with no timer pending and a descriptor registered skipped
the wait, fired no timer, and returned having done nothing: a spin on a core
with the event sitting unread in the poller. **A second request on a kept-alive
connection is what walks that path**, and nothing here ever had: every program
wrote its requests in one go and read the answers back with no timer in
between. It is one character of difference and it cost the whole afternoon it
took to find.

**`Response.text()` was typed as a promise and answered a string.** The table
said `Promise<Str>` and `ts_msg_body` handed back a `TsString`, so `await` read
a promise's state field out of a string header and the process died on the
first program that tried it. Nothing had: the surface was declared for the
server to render through and no example ever called it.

**Two status codes had no text.** `431` was already sent by `keep_back` and
`417` by the new `Expect` path, and `status_text` answered "Unknown" for both.

The gates: `tests/conformance/response_body.ts` is the body away from a
socket and is byte-identical under bun and node, `tests/extensions/serve.ts`
carries the server half against `serve.reference.ts` under node, and
`tests/leaks/http.ts` reads a body, keeps one whose bytes came from the
connection's buffer rather than the loop's, and stays flat at `live=688`.

### Stage 8: `ReadableStream`

The big one, and the reason it earns a stage is not HTTP. WinterTC requires it
and four surfaces are defined in terms of it: `Request.body` and
`Response.body`, `TextDecoderStream` and `TextEncoderStream`, `fetch`, and
TC55's Sockets API proposal, whose `Socket` is a `readable` and a `writable`
and nothing else. Building it once is what stops four half-answers.

**Two things built in Stage 4 and Stage 5 are most of the way there.**

`for await (const v of x)` lowers to two calls and a branch: a step answering a
promise, and a question about whether that promise was the end.
`crates/tsllvm/build.rs`'s `for_of_async_generator` is the whole of it, written against
`ts_agen_step` and `ts_agen_step_done`. A stream providing the same pair
reuses that lowering unchanged, so `for await` over one is an arm in a match
rather than a second loop, and `agen_next` is the same argument for
`reader.read()`: the `{ value, done }` is built by the compiler once the step
settles, exactly as an async generator's is.

And `tsi_promise_continue` is how C carries on when a promise settles, which is
what a stream's `pull` is. It was built for the async handler and it is the
third thing that waits in this loop.

The decisions to take before writing any of it:

**A new `Ty::ReadableStream(Box<Ty>)`, not a reuse of `Ty::AsyncGen`.** They
step alike and that is where it ends: a stream has `getReader`, `cancel`,
`locked`, `tee` and `pipeTo`, and `Response.body` has to *be* a
`ReadableStream` by name for a program that asks. Threading a new counted type
is a dozen lines across six files and `Ty::Socket` is the worked example.

**Runtime-produced streams first, `new ReadableStream({...})` second.** The
constructor takes an underlying source, which is an object literal whose fields
are functions, and the table cannot spell an object literal in argument
position. It is the same gap `new Response(body, init)` and
`decode(bytes, { stream: true })` are behind. `literal_flag` in `crates/tsllvm/build.rs` is
the shape of the answer for booleans; the general version reads the literal's
fields at the call site, which is also how a non-literal argument becomes an
error naming it rather than a silent default. A body stream needs none of it.

**Backpressure is the poller's interest, not a queue.** A stream over a
connection that does not push back is a buffer that grows until the process
dies. The stream's desired size decides whether the connection is armed for
reading, through `http_arm`, which is the mechanism a slow *writer* already
uses. That sentence is what makes this a stream rather than a queue with a
promise on it.

**A chunk handed to a program is a copy.** The read buffer belongs to the loop
and the next read overwrites it; `msg_detach` is the same argument for a
request kept past its turn and the same answer. What a **BYOB** reader buys is
that the copy lands in the program's own buffer rather than in one the runtime
allocated first, which is why byte streams exist and why `type: "bytes"` is not
a detail to leave until last.

**Async iteration locks the stream and cancels it on the way out.** Both are
observable and both are in the specification: a `break` out of a `for await`
cancels unless `preventCancel` says otherwise, and a second reader while one is
held is a `TypeError`. Getting the lock wrong is two consumers reading
alternate chunks, which is a wrong answer rather than a missing feature.

The order inside it, and where it has got to:

1. **Done.** `Ty::ReadableStream(Box<Ty>)`, `runtime/stream.c`, and `req.body`
   filled from an HTTP body as it arrives.
2. **Done**, both halves. `ts_stream_read` and `ts_stream_read_done` and the
   `for await` arm, which is a `StepPair` in `crates/tsllvm/build.rs` rather than a second
   lowering; and `new ReadableStream({ start, pull, cancel })`, whose source is
   read at the call site the way a response init is.
3. **Done.** `getReader()`, `read()`, `releaseLock()`, `cancel()` and `locked`,
   with a reader object of its own.
4. **Done.** Backpressure onto `http_arm`, and the test is in
   `backpressure.ts`: eight megabytes cannot go anywhere until the handler
   starts reading again.
5. BYOB, and it is **blocked on Stage 11** rather than merely next.
   `read(view)` answers `{ value }` where the value is a view over the caller's
   own buffer with the filled length, and a view over somebody else's buffer is
   exactly the aliasing decision Stage 11 defers. Answering a copy instead
   would leave BYOB buying nothing, since not copying is the whole of what it
   is for.
6. **Done.** `Response.body` answers the stream of a body, and
   `new Response(stream)` sends one.
7. **Done.** `WritableStream` and the writer that holds its lock,
   `TransformStream` and the controller a transformer enqueues through,
   `pipeTo`, `pipeThrough` and `tee`, and `TextDecoderStream` and
   `TextEncoderStream` out of the last two.

### What the first four came to

**The handler runs when the headers do, not when the body is all here**, and
that one change is what makes `req.body` a stream rather than a view of
something already finished. It is also the only change: a body that arrived
with its headers, which is every request a client sent in one go and every
request the benchmark sends, takes exactly the path it took before. 866
thousand plaintext and 773 thousand reading a 64-byte body, which is where
Stage 7 left them.

**A body still arriving belongs to the connection reading it**, and the message
holds a borrowed pointer to that connection until it is not. That is what
`text()` needs to answer a promise that settles later rather than a wrong
answer now, and what `body` needs to hand the stream a source. A message whose
body arrived whole never has one.

**The sink is the buffer until something asks for the stream.** Nothing is
lost either way: `req.body` seeds the stream with whatever arrived with the
headers and switches the sink, and from that moment the consumer's appetite is
what decides whether the connection reads.

**`conn_rearm` is the one place that decides what a connection waits for**, and
it has to be one place because four things now have an opinion: closing, a body
still arriving, the consumer of that body having had enough, and a handler
being out. The poller is level-triggered, so a descriptor left registered with
nothing to do reports ready on every pass.

**Cancelling reads the rest anyway.** A `break` out of a `for await` cancels
the stream, which stops the bytes being kept, and the connection reads past
them rather than stopping: a server that stopped would parse the abandoned body
as the next request. Node does not, and its connection stalls with the next
request unanswered, so `serve.reference.ts` drains it by hand.

**`for await` takes the lock and gives it back, and both ways out of the loop
land in one block**, which is what makes one pair of calls enough. Unlocking is
unconditional; cancelling is not and does not have to be tested for, because a
loop that ran to the end left the stream closed and cancelling one of those
does nothing. A `return` out of the loop, or a throw, leaves it locked, which
is a conservative failure on an object the request is about to drop.

Two things it cost.

**A stream leaked a promise per chunk.** Settling does not consume the
promise: the reference the stream took when it parked a read is its own, and
`tests/leaks/http.ts` went from a flat 704 bytes to 65 thousand at two
hundred turns before it was dropped. The four places that settle a parked read
now all release it.

**A streamed body is capped like a buffered one**, at 16 MB, because the cap is
read off the declared length before the handler runs and nothing at that point
knows which the handler will do. Refusing early is the better posture and it is
still the one number; lifting it for a stream is what `serve(port, handler,
{ maxBodySize })` would do, and that is the options object of Stage 9.

### The reader, and the lock it holds

**An object of its own rather than the stream under a second type**, which is
what `Socket` and `Listener` are and what this could have been. The second
object buys the one thing that pattern cannot express: a reader that has given
its lock back is finished with, and using it again is a `TypeError` rather than
a read that happens to work because the stream is the same object it always
was.

`read()` is the one member `infer.rs` synthesises rather than the table
declaring, because what it answers is `{ value, done }`, a layout rather than a
type. That is the same arm an async generator's `next()` already had, against
the same lowering: `agen_next` takes the `StepPair` now, so a reader's step and
a generator's step are one piece of code.

**`Response.body` is one line of table**, because a body is a body: the
accessor a request uses answers a stream over bytes that are already whole. It
is what makes `tests/conformance/streams.ts` possible, and that file is
where the whole surface is held byte-identical under bun and node, without a
socket in it.

Two things it found.

**Taking `body` was disturbing it.** `bodyUsed` is "the body is non-null and
its stream is disturbed", and holding a stream is not reading one; both engines
agree and this did not. The flag now asks the stream.

**Closing a stream is not closing it.** `new Response("x").body` is closed by
its source the moment it is made, and cancelling it then did nothing and left
the chunk queued, so the next read answered the bytes the program had just said
it did not want. The state does not follow the source until the queue has run
out, which is what makes cancelling a stream that still has something in it
throw the rest away and cancelling one that has run out do nothing.

### An answer that is a stream

`new Response(stream)` is the body with no length to declare, so it is the one
that goes out chunked, a chunk at a time as the stream produces them. Nothing
holds more of it than one chunk, which is what makes a large answer not a large
allocation.

**The pull is `tsi_promise_continue`**, the same continuation an async handler
parks on, which is what this file meant by a stream's pull being something the
runtime already had. And the backpressure works in both directions through one
rule: the next chunk is asked for only once the socket has taken the last one,
so a client that reads slowly slows the stream down rather than filling this
process with what it has not read.

Two things that only the echoing case could find, and it is the case worth
having: a handler that answers with the request's own body is reading and
writing the same stream at once.

**A connection can owe both directions**, so `conn_rearm` builds a mask rather
than choosing a branch. Reading while a response is still going out is not a
contradiction: the response *is* what is being read.

**The close waits for the end of the body rather than for the head.** A request
that said `Connection: close` used to mark the connection closing the moment
its answer's head was written, and a connection marked closing stops reading,
so a handler answering with the request's own body waited forever for a body
nobody was listening for. It is `out_finish` that decides now, off the
`out_keep` the head was written with.

And one from the conformance example: **`take_all` refused a stream that was
holding what it had been given.** `closing` is the source saying there is no
more and the state does not follow until the queue has run out, which is right
for cancelling and was wrong here: `new Response(other.body).text()` is exactly
a stream with everything in it and nothing more coming.

### The options object, and a handler that can answer 404

This is Stage 9's item and Stage 8's own "second", and it is here because
everything left of both waits on it: `new ReadableStream({...})`, a
`WritableStream` or a `TransformStream` a program can construct,
`getReader({ mode: "byob" })`, `decode(bytes, { stream: true })`. It is also
the one that was a functional hole rather than a missing convenience. **Until
this, no handler could answer anything but 200.**

`new Response(body, { status, headers })`. The object is written out at the
call and the *names* are read there, which is what makes an option this does
not have a compile error naming it rather than a default nobody asked for, and
`statusText` say so by name rather than be silently dropped. The *values* are
ordinary expressions, so a status a program worked out is as good as one it
wrote; reading those at compile time would have bought nothing and cost the
useful half.

A header set is one `ts_headers_set` per name, which is the call
`response.headers.set` already makes, so there is one place that decides who
owns a header's bytes rather than two. And a response built without an init
emits none of it, which is why the plaintext column did not move: 860 thousand
and 774 thousand, against the 864 and 768 of the run before.

### A stream the program makes

`new ReadableStream({ start, pull, cancel })`, which is Stage 8's own "second"
and was waiting on the same literal the response init needed. Until this a
program could only stream a body it had been given; now a handler can make one,
and `new Response(new ReadableStream({ pull }))` is a large answer that is not
a large allocation from either end.

The controller is the stream under a second type, which is what `Socket` and
`Listener` are: one object, one counting pair, and the split is the type
checker's. What it buys is that `controller.getReader()` does not compile.

**`Awaitable<Void>` has no calling convention, and this is where that
mattered.** The type works for `serve`'s handler because both its arms answer a
pointer, and `void` and `Promise<void>` do not agree about even that: a `pull`
written `pull(c): void` returns nothing, and calling it as though it answered
something reads a return register nobody wrote. What that looked like was not a
crash at the call but a `SIGBUS` two streams later, in `ts_promise_new`, on a
misaligned block out of the allocator — the garbage return was being read as a
promise and dropped, which put a block back in the wrong size class. The
sanitiser named the alignment and the alignment named the cause.

So a source answers nothing, and an `async pull` is a compile error naming it
rather than a call nobody can make safely. Giving it back means giving
`Awaitable<T>` a uniform shape: a lambda whose declared return is `void` in a
position asking for `Awaitable` would have to be lowered to answer null. That
is worth doing and it is not a stream's job.

A sink's `write`, `close` and `abort` and a transformer's `transform` and
`flush` all joined `pull` here, for the same reason and with the same refusal.
That is now five callbacks waiting on one decision, which is the argument for
taking it.

**Closing a server closes what it has open**, which node's `close` does not:
node stops accepting and waits for the connections to finish on their own. This
is a name node does not have, and `await server.close()` meaning the server is
done is worth more than it meaning the server will be done eventually.

And a trap the leak example paid for twice. **Eleven routes at a connection
each is eleven thousand connections at a thousand turns**, every one holding a
loopback tuple for half a minute after it, so the run stopped part way with
`connect EADDRNOTAVAIL`, did less work each time, and reported a `live=` that
moved with how far it got. That reads exactly like a leak and is not one: the
counters said `pending=0 pull=0` and the surviving object was the listener of a
run that had died. One connection a turn with the requests pipelined is what it
does now, which is eleven times fewer and better coverage besides.

The lock is what makes one pull at a time enough. A reader may not have two
reads outstanding, so a pull is never asked for while the last one's chunk is
still on its way, which is the invariant the specification gets from its own
promise chain.

### The other three quarters: a sink, a transform, and three ways to join two

`WritableStream`, `TransformStream`, `pipeTo`, `pipeThrough`, `tee`,
`TextDecoderStream` and `TextEncoderStream`, which is the whole of what the
Streams Standard has left. `tests/conformance/stream_pipes.ts` is where it
is held byte-identical under bun and node without a socket in it, and
`serve.ts` gains a route that pipes a request's own body through a transform
and answers with the result, which is the half no engine can be asked about.

**A chunk is not always bytes.** A `TextDecoderStream` reads out as a
`ReadableStream<string>`, so a stream carries the counting pair for one chunk
and hands it to the promise a read answers. That was the one change to what was
already there: a promise is given the pair for what it settles with when it is
created, so a stream that did not know its chunk type would have released a
string through an array's destructor. `new ReadableStream<string>` is the same
mechanism reaching the surface, and a chunk type that is not a counted pointer
is refused by name rather than answered wrongly.

**A write waits for the sink to have room**, and that is the one thing this
could have got wrong and did, twice, before the example caught it. A
transform's readable half holds one chunk, so the second `await
writer.write(chunk)` into one nobody is reading does not settle: node holds
still there and a version that answered immediately runs away with memory on
the same program. The queue is on the writable, the flush is the one place that
knows whether the sink has room, and `writable_room` is how the room appearing
later gets back to it. A `close` behind parked writes waits for them, and
`ready` and `desiredSize` are read off the same queue rather than guessed.

**The controller a transformer enqueues through is the readable half under a
second type**, which is what makes `TransformStreamDefaultController` need no
object of its own: `enqueue`, `error` and `desiredSize` are the readable
controller's and `terminate` is its `close`. Ownership then runs one way and
there is no cycle in it. A `TransformStream` holds its two halves; the writable
holds the sink; the sink holds the readable. Nothing points back up, so
dropping the pair leaves whichever half the program kept working on its own,
and the sink detaches the readable before it goes so the back-pointer that
carries backpressure cannot outlive what it points at.

**`tee` is the one piece that needed no type at all**, and two things in it are
the standard rather than a shortcut. A chunk goes to both branches as the same
object rather than as two copies, which a counted value makes free. And a
branch's `cancel` settles only once *both* branches have given up, or once the
source runs out with one of them already gone: node hangs on `await
branch.cancel()` otherwise, which is what the first version of the example
found. A source's `cancel` answers a promise now for exactly that one caller.

**A stream keeps something alive that its source cannot.** `source` is borrowed
and cleared the moment the source is finished with, which is right for a body
and wrong for a tee: the machinery reading behind two branches has to outlive
both of their closings. `tsi_stream_hold` is that, released at the drop
whatever state the stream reached.

**A source is told the first time it is asked, not the first time it changes.**
`wanting` starts true for a body, because the connection is already armed when
the stream is made, and telling the source only on a change is what keeps an
`epoll_ctl` off the common path. A tee and a transform have not started, so
theirs starts false and the first read is what says so. Getting that backwards
is a deadlock rather than a slow path, and it was the first thing that hung.

**A sink a program wrote answers nothing**, exactly as a `pull` does and for
exactly the same reason, so `async write`, `async transform` and `async flush`
are each a compile error naming themselves. `Awaitable<T>` is what would give
them back and it is still the thing that has no calling convention.

**The rest of the standard names itself.** BYOB and its two companions,
`ReadableStream.from`, `values`, the two queuing strategy classes, the
compression streams, and a `size` in a strategy. Each says what it is waiting
on rather than being an unknown class, and the queuing strategies are the case
that would otherwise mislead: a program is told to write `{ highWaterMark: n }`
instead, which is what a chunk counting as one already means here.

### Three bugs this found, none of them in what was being built

The usual proportion, and every one of them is a construct that had simply
never been written before.

**An array of typed arrays released nothing it held.** `elem_ops_symbol` in
`emit.rs` has to track `rc::runtime_counts` exactly, and it had no arm for
`Ty::TypedArray`, so a `Uint8Array[]` got null element operations. The comment
above it says what that costs and it was right: `live=` on a program pushing
two typed arrays a turn went from a flat 496 bytes to 224 thousand at a
thousand turns. Nothing had built one; the writable sink's chunk operations are
the first caller that asked for the pair by the outer type.

**Indexing a captured array read the cell rather than the array.** A captured
parameter lives in a heap cell so the closure and the frame share one location,
and `Place::Local` on a boxed local is the cell by design, which is what the
release pass counts. A base is never the cell, and `Place::Index` and
`Place::Field` were loading it as one: `x.length` was fine, because a variable
read already goes through `Place::Cell`, and `x[0]` died on the payload pointer
it found in the header. `load_base` is the one read that goes through the cell.

**Two booleans could not be compared.** `b === false` named the operands `i64`
while both were `i1`, so the module did not assemble at all. Every other
comparison in this compiler is between numbers, strings or pointers, and
nothing had ever written the boolean one.

### A callback's arity is the type's, not the source's

The lifted function for a lambda took one parameter per parameter the source
wrote, and its type had as many as the position asked for: `infer.rs` pads the
list and said so in a comment, and `crates/tsllvm/build.rs` was not reading the padding.
That is survivable where the compiler is the caller, because it knows what it
wrote. It is not survivable where the runtime is: `write(chunk)` against a sink
whose `write` is handed a chunk and a controller is the shape that walks it,
and calling a function through a pointer of a different type is undefined
whatever the ABI happens to do. The extra parameters are now taken and unnamed.
`serve(port, () => new Response("x"))` was standing in the same place.

### Two holes in the type checker that this walked into

Neither is Stage 8's, and both are the shape every nullable member is used
through, so `req.body` found them on its first line.

**`if (x === null) return;` narrowed nothing.** The narrowing was restored the
moment the `if` ended, so the early return was the one form that did not work,
and the error even suggested it. It is kept in `tc_seq` now, the walker for a
statement list, which is also what makes it safe: the list puts back what it
narrowed when it ends, so what an early return proved never escapes the block
it was written in, and a list that does not go through `tc_seq` gets no
narrowing rather than getting it wrongly.

**`for (const x of xs)` accepted a nullable `xs`.** The match that decides the
element type reads through `inner()`, so a `number[] | null` was iterated as an
array and the program walked a null pointer. It is an error naming it now.

And one thing the measurement cost. **The backpressure test flaked at four
megabytes** and passed at eight, which had nothing to do with the server:
`net.inet.tcp.autosndbufmax` and `autorcvbufmax` are four megabytes each here,
so a payload that size sometimes fits entirely into the buffers either end and
the duration then describes them rather than the thing under test. It is in
`backpressure.ts` of its own rather than in `serve.ts` for that reason: it
measures a duration rather than an answer, and a duration has to be sized
against the machine. The first reading of the flake blamed bun, and bun agrees
with node on every run once the payload clears the buffers.

### Stage 9: what a request is for

None of these needs streams and all of them block ordinary programs. They are
roughly in value order and can be done in any.

**`URL` and `URLSearchParams`.** **Done**, in `runtime/url.c` over `ada`, and
what it came to is below. `URLPattern` is on the required list too and is a
regular expression engine in disguise, so it waits on one.

**`JSON.stringify`.** **Done**, in `runtime/json.c`, and what it came to is
below. **`JSON.parse` is not**: it answers a value whose type is not known
ahead of time, which is exactly what this compiler refuses to have. The honest
version answers a declared shape and refuses anything else, and that wants
deciding before the code.

**The options object.** `new Response(body, { status, headers })` is the
standard shape and is refused today. Stage 8 needs the same mechanism for
`new ReadableStream`, so whichever comes first builds it for both.

**`node:http`'s `createServer`.** The adapter over `serve`, which is what makes
an existing program run. It is an `EventEmitter` and has to behave the way
node's does, including answering nothing to a malformed request that follows a
good one, which is the one place `serve` deliberately differs.

### What a URL cost, and the one dependency decision in it

**`ada` is vendored, and it is not the fastest.** That is worth saying plainly
because the note that chose it said the opposite, citing ada's own README
against curl. Measured here over 200 thousand distinct URLs so nothing can
cache, checksums equal across all three:

```
bun   (WebKit's WTF::URLParser)   205 ns/parse
ada   (plain C, no wrapper)       271 ns/parse
node  (ada, through its wrapper)  366 ns/parse
```

bun has no ada in it at all: JavaScriptCore brings WebKit's own parser, which
is the row that wins and which is not extractable as a library. So the argument
for ada is the contract rather than the speed. Node ships this exact version,
so `new URL(x).href` matching node is true by construction instead of by
chasing IPv4 shorthand radix rules, the six percent-encoding sets, `file:`
URLs and IDNA. At 70 nanoseconds against a request that costs 1.1 microseconds
of CPU, and one URL parsed per route, that is not where a server's time goes.

**It is the only C++ here**, and that is what it cost. The link line asked for
the personality symbol alone and now asks for the whole standard library:
`-lc++` on macOS, and `-lstdc++` on Linux where it already did. The object
cache key had to learn `.cpp` or a change to the parser would have linked stale
objects, which is the trap this file already names. The Linux image needs
`g++` for the headers clang reads, named as the metapackage rather than as
`libstdc++-N-dev`, which dates the same way the clang version did.

**Every string ada hands back points into the URL and dies with the next
mutation**, so every getter copies. That is not a cost worth avoiding: a
borrowed component is a use-after-free the first time a program reads
`u.pathname`, sets `u.host`, and prints what it read.

**The URL and its query point at each other and only one direction is
counted.** `u.searchParams === u.searchParams` is true and mutating the result
rewrites the query, so both halves are observable and neither can be dropped.
The params holds the URL, because it writes through that pointer; the URL holds
the params borrowed and the params clears it on the way out. Counting both
would leak every URL a program touched without a single count going wrong.

**A property can be written now, which is the first write half in the table.**
`url.hash = "x"` is a call rather than a store, because a URL's parts are held
by the parser and not as fields. `set` is a member kind beside `fn` and `prop`,
and a getter with no setter is an error naming it rather than a store into
nothing. A component the standard says cannot hold what it was given is left as
it was, which is what both engines do.

**`--stats` cannot see the parser's allocations**, because they are `malloc`
and `new` rather than this runtime's allocator. `tests/leaks/url.ts` is flat
at `live=368` either way, and what covers the other half is the system leak
checker run by hand, proved first on a program that leaks on purpose.

And one bug it found, which was nobody's: **`for (const [k, v] of map)` had no
tuple layout.** `entries()` mentions the pair in its own type, so the walker
that gives every tuple a layout saw it; destructuring in a `for...of` does not,
so the builder asked for a layout nothing had interned. It is a `Map` bug that
a query walked into on its first line.

### What `JSON.stringify` came to, and two bugs under it

**The runtime never walks a value.** The checker knows the layout of what it
was handed, so the call lowers to a flat sequence of appends: the field names
are constants, the order is the layout's, and there is no document built first
and no dispatch per value. `runtime/json.c` owns the punctuation and nothing
else.

**That architecture was right and the first implementation of it was eight
times slower than node**, which is worth writing down because the note above it
claimed the opposite and nothing had been measured. 307 milliseconds against
node's 37 on two hundred rows of six fields, written two thousand times.
`benchmarks/micro/json.ts` is that document and it is in the repository now, so
the next claim has something to be wrong against.

Four things, each found by measuring rather than by reading:

- **The digits of a double were `snprintf` and `strtod` at rising precision
  until the answer read back.** About 1050 nanoseconds a number, and not a
  JSON problem at all: it is `String(n)`, every concatenation and every log
  line. Three ways were measured against each other over the same half million
  values, agreeing with each other and with the old loop on every one:
  `snprintf` at 1052 nanoseconds, Ryū at 18, Dragonbox at 7. `runtime/dtoa.cpp`
  is thirty lines over Dragonbox. An integer small enough to be exact skips
  even that, because its own digits are the answer.
- **Every property name was escaped at run time**, though a layout's names are
  constants. They are quoted and escaped at compile time now.
- **Every byte written reloaded the buffer, the length and the capacity**
  through a pointer the compiler could not keep in a register. Each entry point
  reserves once for its own worst case and writes through a local cursor.
- **A name and its value were two calls** where the compiler knows both at
  once, and an array of scalars was a call per element. Both go over together
  now, which is the one thing the runtime cannot work out for itself.

What that came to, medians on this machine at a load average under three:

```
                              before   after    node    bun
JSON.stringify, 27 KB doc      307 ms   39 ms   37 ms  39 ms
String(n) in a concat loop     200 ms   24 ms   10 ms  12 ms
```

The second row is still two and a half times node, and the guess written here
about why was wrong. It said the allocation and the rope. The profile said
`snprintf`: `ts_int_to_str` was still `"%lld"` through the C formatter,
because only the double path had been looked at, and it was 43% of that
benchmark on its own. The two guesses in this paragraph cost a session each;
the rule that produced the four fixes above is the one that holds.

**Key order is observable and the layout does not hold it.** Two literals
spelling the same fields in different orders share one set of offsets, which is
what makes a structural type have a fixed offset at all. What JSON needs is the
order each was written in, and the checker already recorded that per spelling
for `for...in`: `Shape::keys`, with `key_conflict` where two spellings disagree.
So the walk reads `keys` and a layout written two ways is refused by name.

That flag had to get slightly more forgiving on the way. An annotation names
every property and a literal names the ones it wrote, so `{ a: 1 }` against
`{ a: number; b?: string }` is `[a]` against `[a, b]` and those do not
conflict: one is the other with an optional left out. What conflicts is two
orders disagreeing about a property they both have. `merge_keys` is that, and
it loosens nothing for `for...in`, which refuses a layout with an optional in
it either way.

**A type the walk cannot write is refused by name.** A `Map` and a `Set` are
`{}` there, a function and `undefined` disappear, and a promise is its own
empty object. Each of those is what the standard says and none of them is what
a program meant, so each is a compile error rather than a quiet answer. So is a
layout that contains itself, because the walk is emitted where the call is and
has nowhere to stop.

**A named function answers what its body answers.** A lambda has had this
since it was written and a named function was `void` whatever it returned, so
`function row(n: number) { return { n, sq: n * n }; }` could not be used at
all. What that made awkward is the thing this compiler is best at: an object
with no interface declared for it and none needed, which is what every
`JSON.stringify` of a helper's result wants. The first `return` decides, which
is the rule a lambda already follows, and the pass runs twice so one
unannotated function calling another settles.

**Two bugs, and neither was in what was being built.** A class with field
initialisers and no `constructor` never ran them: the body was emitted and
nothing called it, because both call sites asked whether a constructor was
*declared* rather than whether there was one to run. Every field stayed at the
zero the allocation gave it, so reading a string field was a null pointer and a
segfault. `ClassInfo::has_ctor` is the question they ask now.

The same question again one level up: a derived class with no constructor of
its own forwards to its base, and the condition for that was whether the base
took parameters. A base whose only constructor is its field initialisers has
one and takes none, so `class Kid extends Base {}` skipped the base entirely.
`tests/conformance/json.ts` prints both, which is what would have caught it.

### What the strings underneath cost, and the two benchmarks that found it

`json.ts` and `numstr.ts` covered documents and digits. Nothing covered the
string methods a handler calls between them, so `strbuild.ts` and `strops.ts`
were written first and both were slower than node the first time they ran.
Every number below is what a profile said, and in four places it contradicted
what the code's own comment claimed.

**Nothing here wanted a library.** The question was asked, because a vendored
parser is what Stage 5 and the URL work each came down to. The answer from the
profile was that the three biggest costs were all this project's own code
being naive: `toUpperCase` called the C library's locale-aware `tolower` per
byte through the dynamic linker, on a string it had already proved was ASCII,
for 29% of `strops`. `lastIndexOf` called `memcmp` at every position rather
than anchoring the way `tsi_find_sub` already does, for 19%. And `ts_int_to_str`
was the `snprintf` above. SIMD UTF-8 would have bought nothing: `u16_len_of` is
already a SWAR scan running at memory bandwidth, and the strings a server
handles are ASCII, where it never decodes at all.

Six things, each measured:

- **A short string and its bytes are one allocation.** Two was two free-list
  pops and two pushes for a number's spelling, which is more than the digits
  cost. `TS_STR_INLINE` is a block of one fixed size, so the release needs no
  length and the formatter writes straight into it.
- **A concatenation goes over in one call.** A template literal was a fold of
  binary concatenations, so `${w}=${i};` built three strings where one was
  asked for, and each rescanned for a UTF-16 length both its operands already
  carried. `ConcatN` carries the chain to a stack array. The rope survives it,
  because a run of three short pieces is worth one copy and a run of two is
  not: coalescing the pair measured 50% slower.
- **`acc = acc + x` appends.** Two rope nodes and ninety-six bytes for the six
  characters a step adds meant a 120 KB line cost nearly four megabytes of
  nodes. Twenty thousand appends is now thirty-four allocations and a peak of
  221 KB. The runtime cannot tell that from a count of one, because
  `const b = acc; acc = acc + "x"` has one too, so the compiler says: `AppendN`
  is emitted only where the target of the assignment is the first operand.
- **`join` is one allocation.** It was two concatenations an element, so
  twenty thousand words built forty thousand nodes and threw away an
  intermediate per element. The length is a sum for strings and arithmetic for
  everything else, because every other spelling fits `TS_NUM_BUF`.
- **The compact form's separators are compile-time.** Whether a property owes
  a comma is which field it is in the layout, and that is what the emitter is
  walking, so `,"name":` goes over as one literal and the writer decides
  nothing. The indented form still has to work the depth out per value, so the
  call site picks between two strategies, and the first optional field ends the
  static one because whether the next is the first then depends on the run.
- **A short copy is not a call.** `memcpy` of a length the compiler cannot see
  is a call into the C library that costs more than the four bytes of a
  property name: a fifth of the JSON benchmark and a quarter of the
  concatenation one. `tsi_copy_small` is two overlapping loads and stores.

Medians on this machine, `RUNS=7 ./benchmarks/micro/run.sh`:

```
                          before   after    node    bun
json     (27 KB doc)        39 ms   25 ms   37 ms  40 ms
numstr   (600k numbers)     24 ms    5 ms   10 ms  12 ms
strbuild (concat, template, join)
                            73 ms   33 ms   40 ms  34 ms
strops   (15 methods)       53 ms   27 ms   41 ms  31 ms
```

**Where it did not reach twice node, and why.** `numstr` did, at two times
node and two and a half times bun. The others are one and a half. What is left
in all three is the same thing: a short-lived string is an allocation and a
release, where V8 bump-allocates and frees nothing until a scavenge.

The temporary in `("" + i)` or `s.toUpperCase().length` provably does not
escape its expression. The escape analysis that already puts a `new` on the
frame is what would answer it. What stopped it here is that a frame slot must
never reach a rope node, and never be handed back by an early-out that returns
its argument. That is three guards in the concatenation path, and a mistake in
any of them is a dangling pointer rather than a failing test. It wants its own
change and its own gate.

### Stage 10: `fetch`

The client half, last because it needs all of the above: an HTTP/1.1 client,
`URL`, streams for the body, and the connection pooling that stops it being one
socket per request. `Response` already exists and is what it answers with.

### Stage 11: `subarray`, and the aliasing decision behind it

Independent of every stage above, which is why it is here rather than in the
sequence. Two views over one buffer is the first aliasing this runtime has and
the TBAA tags in `emit.rs` claim an array's payload is unaliased. Decide that
before writing it, not during. `ArrayBuffer` and `DataView` wait on the same
answer, and so do the ES2026 base64 and hex pairs and the other widths.

### Stage 12: HTTP/2

`nghttp2`, and the argument for it is in Stage 5: MIT, and a pure byte-in,
byte-out state machine with no I/O and no event loop of its own, so it drops
onto this loop with nothing to reconcile. `libh2o` would bring both protocols
and its own event loop with them, which is the one thing this design is
arranged to avoid. HTTP/3 is the same argument with quicly or ngtcp2 and
picotls, plus a UDP path in the poller.

## How to know it worked

- Every stage adds an example under `tests/conformance/`, byte-identical
  under bun and node on both streams, and clean under the `tsc` flags
  `just conformance` uses rather than the ones that look right.
- Every stage that allocates adds a case under `tests/leaks/` whose `live=`
  is identical at two sizes.
- `--rc-check` clean, and `--stats` flat in the turn count.
- `benchmarks/micro/run.sh` holds `await` at 9 ms, `spawn` at 2 and `timers`
  at 1, against bun's 21, 5 and 1 and node's 26, 10 and 6. The three documents
  that disagreed about these have been re-measured and now say the same thing.
- A server benchmark exists before the first server does.

## Traps, all of which have already cost something

**`just conformance` compares stderr.** A bun warning on a negative `setTimeout`
delay failed an example whose behaviour was identical. Negative, `NaN` and
anything past 2^31-1 all reach the same clamp, so cover the branch with `0` and
a fraction, which warn nowhere.

**A pool thread may not touch a counted value.** Not a style rule. The bump
allocator has no lock.

**A poller opens lazily**, on the first registration. Work handed to the pool
registers nothing, so submitting has to force it open or the completion posts
to a poller nobody can wake and the loop sleeps for ever.

**`tsi_pool_submit` sets `home` itself**, because a caller that forgets it
crashes a pool thread rather than its own.

**A timer measures from when it was made.** libuv caches the loop time once per
iteration and this runtime deliberately does not: a nested timer created 40 ms
into a callback fires 50 ms later under node and bun, not 10. Caching would be
a divergence wearing an optimisation's clothes.

**Every global the runtime defines is `ts_` and in the `rt.rs` table, or `tsi_`
and internal.** `abi-check` enforces the first half; the second is what keeps
`trap` and `cstr` out of a user's link namespace.

**A runtime helper that keeps a closure has to take a reference on it.** The
convention is that a helper borrows its arguments, and `ts_set_timeout` is the
one to copy. Copying a `TsClosureRef` out by value takes the environment
without counting it and the release pass then frees it underneath. This cost a
day, and `new ReadableStream({ pull })` keeps three closures.

**A promise is given the counting pair for what it settles with when it is
created**, so a helper that settles with a different type than its factory
named releases through the wrong destructor.

**`RValue::ToBits` on a counted value makes the conversion its last read**, so
the release lands before whatever the bits were handed to takes its own
reference. Pass the pointer to the call instead. Both `Promise.resolve` and
`await` of a non-promise were standing in this, and only a heap value showed
it: a literal's count is zero and releasing one does nothing.

**The runtime's element-operation tables are declared where they are used.** A
list of them drifted from the uses once already and produced IR naming a symbol
the module had never heard of.

**Measuring a server needs a client that can saturate it.** `oha` cannot on one
machine: it burns 147% of a core keeping a server at 74% of one, and every
server then measures the same. `benchmarks/server/load.c` pipelines for that
reason, and the comment at the top of it is the whole argument.

**A count is not the array it lives in.** `pump_once` asked `lp->timers`, the
timer heap's storage, where it meant `lp->ntimers`, the count. The storage is
allocated on the first timer and never given back, so the question "is a timer
pending" answered yes for the rest of the process, and a loop waiting on a
descriptor alone then skipped the wait and returned having done nothing. It is
a spin rather than a hang, so it burns a core while it does it, and it took a
second request on a kept-alive connection to walk the path at all.

**A helper typed as a promise has to answer one.** `Response.text()` was
declared `Promise<Str>` against a helper that answered the string itself, so
`await` read a promise's state out of a string header. Nothing caught it
because the two halves of the table are the only thing that could: the
signature says what the call site builds and the C says what it gets, and
`abi-check` compares the C against the table's *types*, which both agree are a
pointer. A settled promise costs one allocation and is what a helper in that
position answers.

**A leak example that opens a connection a turn runs out of loopback, not
memory.** `just conformance` runs each of them at five hundred turns and then at a
thousand, so `tests/leaks/sockets.ts` makes fifteen hundred short-lived
connections to one port in a couple of seconds, and every one of them holds a
tuple in `TIME_WAIT` for half a minute after it. On a machine that has been
benchmarking, `connect EADDRNOTAVAIL` is what comes out, and what the gate said
was that `--stats` printed no `live=`, which reads as a leak-check problem and
is not one: the statistics were there, on the line under the error, and the
check only ever read the first. It reads all of them now and says what the
program said when it finds none, which is the difference between half an hour
and half a minute.

Judging the exit status instead was the wrong fix and is worth writing down:
`tests/leaks/async_generators.ts` exits 13, which is an unsettled top-level
await, and has done all along with nothing declaring it. That is a real thing
to look at and it is not a leak, so it is here rather than fixed in passing.

**`live=` moves with the length of the path the executable is at.** `argv[0]`
is a string the program keeps, so the same program measures 432 bytes from one
directory and 496 from another. Only the comparison between two turn counts
means anything, which is what the gate compares and why it never noticed.

**A source is told only when its answer changes, so the first answer has to be
right.** `wanting` starts true for an HTTP body, because the connection is
already armed for reading when the stream is made and telling it again is an
`epoll_ctl` for nothing. A `tee` and a transform have not started, so theirs
starts false and the first read is what tells them. Getting that backwards is
not a slow path, it is a deadlock: nothing reads, so nothing ever asks.

**`elem_ops_symbol` in `emit.rs` has to track `rc::runtime_counts` exactly.**
The comment above it says so and it was wrong anyway: no arm for
`Ty::TypedArray`, so a `Uint8Array[]` had null element operations and released
none of what it held. An array of a new heap kind is the shape of that mistake
and it is invisible in the output.

**`Place::Local` on a boxed local is the cell, and a base is never the cell.**
A captured parameter lives in a heap cell so the closure and the frame share
one location. `Place::Index` and `Place::Field` want the value, so they go
through `load_base`; a variable read goes through `Place::Cell` and always did,
which is why `x.length` worked on a captured array and `x[0]` did not.

**A callback's lifted arity comes from its type, not from what the source
wrote.** JavaScript ignores trailing parameters and TypeScript's assignability
allows it, so `write(chunk)` satisfies a sink whose `write` takes a chunk and a
controller. Where the compiler is the caller it can pass what the callee
declared; where the runtime is the caller it cannot look, so the lifted
function takes them all and leaves the extras unnamed.

**A class with field initialisers and no `constructor` still has one.** Both
the routing in `crates/tsllvm/build.rs` and the call in `emit.rs` asked whether a constructor
was declared, and the body that runs the initialisers is emitted whenever there
are any. So the initialisers were compiled and never called, every field stayed
at the zero the allocation gave it, and reading a string field was a null
pointer. `ClassInfo::has_ctor` is the question, and a derived class forwards to
its base on the same one rather than on whether the base takes parameters.

**The runtime object cache is keyed on content.** The compiler binary, every
flag reaching the C, and the bytes of every source and header. Add a flag that
reaches the C and not the key, and a build links a stale runtime against fresh
IR, which is a wrong answer rather than a slow build.
