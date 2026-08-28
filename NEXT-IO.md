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
   stdout **and stderr**: `conformance.sh` compares both, which is how a bun
   warning on a negative `setTimeout` delay failed a passing example.
2. An unsupported construct is a compile error naming it. Half a `Uint8Array`
   that silently answers wrongly is worse than one that refuses.
3. Every counted type stays counted. `--rc-check` both ways, and a case in
   `examples/leaks/` whose `live=` is flat at two sizes.
4. A claim about speed comes with the measurement that made it. The timer heap
   is the shape: 1266 ms to 1 ms on twenty thousand creations, against node's 7
   and bun's 2, with `benchmarks/micro/timers.ts` holding it there.

## Where this stands

The runtime is eight units behind four headers. `TsLoop` owns the scheduler
state, a `TsPoll` and a `TsQueue`, so a second loop is a struct away rather
than a rewrite. `pump_once` drains completions, runs one ready task, or waits
on the earlier of a timer and a descriptor. Three deadlock checks ask whether
anything is ready, pending, watched or in flight.

`runtime/probes/readiness.sh` settles the four platform questions the poller
rests on, and `runtime/tests/` holds eleven C-level cases across the poller and
the pool. `Uint8Array` constructs, indexes and reports a length, and matches
node on truncation, on the fixed length, and on reading out of range.

## Stage 1: compile the epoll half

About a hundred lines of `poll.c` have never seen a compiler. Everything here
was written and measured on Darwin, so only the kqueue branch exists in any
real sense.

Untested code is worth less than slow code, so this comes before every
optimisation below. On a Linux box: build, run `runtime/probes/readiness.sh`,
run `runtime/tests/run.sh`, then `just ready`. The probe is the one that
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
compiled program did not link at all.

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

The container is musl rather than glibc, which is a stricter test of feature
macros and a weaker one of glibc-specific behaviour. Neither the runtime nor
the tests use anything glibc-only today.

## How a member gets added at all

This changed under the stages below, so read it before writing one.

Every method, static, global and node module is declared in `src/api/`, one
file per service, and both halves of the compiler read it. A member is a line
carrying its signature and how it lowers, and `CLAUDE.md` has the four ways it
can lower. Implementing something is turning one `Todo` into an `Rt`, an
`Intrinsic` or a `Custom`, plus a runtime helper and its `rt.rs` line where it
needs one. Neither `infer.rs` nor `build.rs` is touched.

The whole surface is declared, including what does not exist, so a gap is an
error naming the member rather than a member that silently is not there. That
is the working loop for everything below: the list is already written down and
the job is reducing it.

## Stage 2: `Uint8Array` grows methods

**Partly done.** `fill`, `set`, `slice`, `indexOf` and `includes` are in
`src/api/bytes.rs` and identical to node, including negative bounds and the
`ToUint8` truncation, and `runtime/bytes.c` is their unit. Each was one line of
table and no code in the compiler.

Still missing, in the order a byte pipeline needs them: `at`, then `for...of`
and spread, then `b[i] += 1`, which is a named error rather than a lowering.
`at` is the awkward one of those three because it answers `number | undefined`,
which is a boxed value rather than a register.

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

`readFile` is there to prove the pool, not because it is the surface. What a
real program needs next: `writeFile`, `appendFile`, `stat`, `readdir`, `mkdir`,
`rm`, `unlink`, `open` and a file handle.

Each is the same shape as `readFile` and the shape is the point: a plain C
struct across the boundary, the syscall on a pool thread, the counted value
built in `done` on the loop thread. The rule is in `pool.h` and it is not
advisory: the bump allocator is one unlocked global, so a `TsString` built on a
pool thread is a data race that `--rc-check` cannot see and the sanitiser will
not reliably catch either.

## Stage 4: sockets, and the watcher

The design item, and the one to settle before any code.

A descriptor the loop watches needs an owner. Make it a counted object with its
own kind, `TS_OBJ_WATCH`, holding the descriptor, the interest mask, the task
parked on it and the promise it settles. The poller holds a reference; closing
drops it.

The hazard that costs a day if it is discovered rather than designed: an event
batch can name a watcher that an earlier event in the same batch freed. The fix
is to take a reference on every tag in the batch before handling any of them,
handle, then release. Not to defer closes, which is subtler and does the same
job.

Then the four things `readiness.sh` measured, which are the whole of what a
socket layer has to get right. Drain to zero before treating EOF as done, or
every response loses its tail. Read `SO_ERROR` when a connecting socket wakes,
and wake it on error as well as on writable, because Linux reports a refused
connection only as `EPOLLERR` while kqueue reports it writable. Check the event
list for a failed registration, not the return code. Ignore `SIGPIPE`, or a
write to a dead peer kills the process.

Prove it with an echo server before anything parses HTTP.

## Stage 5: HTTP, and the shape of the handler

A handler typed `(req: Request) => Response | Promise<Response>` is a pure
function with no mutable response object and no event state machine, which is
what monomorphises and allocates nothing. `(req, res)` is the opposite. Build
the Web-standard one as the real thing and put node's on top for compatibility;
node ships both, so this is compatibility rather than divergence.

Parsing is `llhttp` from its `release/` tag, which ships pre-generated C so npm
never enters the build. `nghttp2` when HTTP/2 matters. Both were measured at
+36 KB with dead stripping, so neither costs a program that does not serve.

**Write the benchmark before the server**, so the first one has a
requests-per-second and p99 figure against node and bun from the day it exists
rather than six weeks later. `benchmarks/micro/timers.ts` is the model: print
the number, print a checksum every engine agrees on.

## Stage 6: the optimisations, each with its measurement

None of these changes an observable result, which is why they are allowed at
all. In the order the numbers justify:

- **`read_run` is `fopen`, `fseek`, `ftell`, `rewind`, `fread`.** That is a
  seek-to-end size probe and a FILE-layer buffer on top of the read. `open`,
  `fstat`, `read` is fewer syscalls and no second buffer.
- **The bytes are copied twice**, malloc'd on the pool thread and copied into a
  bump block on the loop thread. One copy is forced until the allocator is
  thread-local. The other is not.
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

## How to know it worked

- Every stage adds an example under `examples/conformance/`, byte-identical
  under bun and node on both streams, and clean under the `tsc` flags
  `conformance.sh` uses rather than the ones that look right.
- Every stage that allocates adds a case under `examples/leaks/` whose `live=`
  is identical at two sizes.
- `--rc-check` clean, and `--stats` flat in the turn count.
- `benchmarks/micro/run.sh` holds `await` at 16 ms, `spawn` at 3 to 4, and
  `timers` at 1. The ROADMAP still says 14 and 3 for the first two, which
  predates the cancellation tree and is stale rather than a regression; fix the
  three documents that disagree before leaning on any of them as a gate.
- A server benchmark exists before the first server does.

## Traps, all of which have already cost something

**`conformance.sh` compares stderr.** A bun warning on a negative `setTimeout`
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

**The runtime object cache is keyed on content.** The compiler binary, every
flag reaching the C, and the bytes of every source and header. Add a flag that
reaches the C and not the key, and a build links a stale runtime against fresh
IR, which is a wrong answer rather than a slow build.
