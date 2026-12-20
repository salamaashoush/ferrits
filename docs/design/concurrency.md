# Async, timers and the loop's order

An `async` function is a state machine, not a thread. The body is split at
every `await`, what is live across one is spilled into a counted heap frame the
size of that live set, and resuming is an ordinary call, so a task owns no
stack and a dropped one releases what it was holding. `function*` and
`async function*` are the same machinery driven by `next()` instead of by the
scheduler. Everything on one thread runs on one event loop whose ordering
rules were read off node rather than out of its documentation. The numbers that
hold it are `benchmarks/micro/`'s: a million awaits of a resolved promise in 14
ms against bun's 20 and node's 35, and a task started and awaited in 4 against
8 and 20. `tests/leaks/` stays flat at a few hundred bytes whether a case runs
fifty thousand turns or a hundred thousand. Threads are the other
half of this area and have their own document, [threads.md](threads.md).

## A body split at its suspension points

`crates/ferrits/src/coro.rs`'s `split` turns `Term::Await` and `Term::Yield`
into a park, a resume target and a dispatch switch. It decides the spill set
from liveness and gives each spilled local a `FrameSlot`; frames are ordinary
counted objects, so `rc::Slots` says what every slot holds and a store into one
releases what it replaces. `Term::Park` leaves a body without settling
anything. The runtime surface under it is small: `ts_spawn`, `ts_task_park`,
`ts_await_value`, and the generator quartet `ts_gen_new`, `ts_gen_next`,
`ts_gen_value` and `ts_gen_yield`. A promise and a generator each carry the
counting operations for what they hold, and a promise is given the pair for
what it will settle with when it is created, so a helper that settles with a
different type than its factory named releases through the wrong destructor.
`FnSig` carries `is_async`, `is_generator` and `yields`; `Ty::Promise`,
`Ty::Gen` and `Ty::AsyncGen` are the three suspended types.

A promise keeps sixty-four bits and the `await` reads them back by the value's
own type, so `resolve` has to pack them the way that type unpacks them.
`new Promise<boolean>` once went through the double-resolving helper, whose
`1.0` has a low bit of zero, and every one of them settled `false` however it
was resolved; `tests/conformance/async_values.ts` covers each width.

When a producer's operations table proves its concrete value type, consumption
uses ordinary structural widening rather than an exact-descriptor assertion.
Dynamic values still take checked narrowing. `promise_all_void_views.ts` covers
shared object identity alongside `Promise<void>[]`; void results need no
conversion callback, but their arrays use the same eight-byte slots across
construction, growth and combinators. `void_array_storage.ts` covers copying
between those producers and observing undefined values.

The table is the type's own, `Const::ValueOps`, and a promise the runtime made
does not carry it: the runtime has one table for every array, whatever is in
it. So a runtime call typed as a promise, and handed no table to make it with,
is followed by `ts_promise_holds`, which swaps the runtime's table for the
type's. Without it a `Promise<Buffer>` out of `readFile`, awaited through a
`Promise<unknown>`, matched no table the read knew: the bytes went on as an
`unknown` that held nothing, answered `false` to `instanceof Uint8Array`, and
were never let go of (`tests/conformance/promise_made_by_runtime_viewed.ts`,
and the same name under `tests/leaks`).

An `async` lambda is a coroutine with a frame carrying the environment in slot
zero and a spawner under the name the caller reaches. A method written in an
object literal carries its receiver in the slot after, which the spawner takes
between the environment and the parameters as every caller passes it; one
declared without it read its first parameter out of the receiver's place, and
a WebAssembly call of it trapped on the signature
(`tests/conformance/async_literal_method_receiver.ts`). An exception that
leaves a coroutine's body is caught by the guard `coro::guard` writes around
it, under the name the scheduler holds, and becomes the task's rejection,
because a coroutine resumed by the scheduler has no frame of its own above it
to re-raise into; [unwinding.md](unwinding.md) has the pad shapes and the fast
path an awaited rejection takes. A coroutine's `alloca` is a slot on whichever
stack resumed it, so nothing the escape analysis proves about a body that
suspends survives the `await` that reads it back.

An `await` nothing can settle is a deadlock and exits 13, which is node's exit
code for it: `pump_once` with an empty ready queue and no timer is the state in
which nothing can change the answer. An unhandled rejection is recorded when
the promise's count reaches zero while it is still rejected, and reported at
the next turn boundary rather than on the spot, or the rest of the turn's
output was swallowed.

## Generators

`function*` is the state machine driven by `next()`, with `for...of` driving
one lazily. `async function*` is `Ty::AsyncGen`: the body suspends at `await`
as well as at `yield`, and a step is a promise because the value does not exist
when `next()` returns, so a task underneath outlives any one `next()` and
requests queue, since running one state machine twice at once would interleave
it with itself. Whether a step ended the body rides in four bytes of padding
`TsPromise` already had. `for await` over one is a step, an ordinary `await`
and a test, so the enclosing body parks and resumes as it does anywhere else,
and the same lowering serves a `ReadableStream`, a readline interface, a
`Readable` and a directory, which `Builder::async_steps` lists once.

Each queued step retains its generator until settlement, independently of the
iterator reference that requested it. Active pump calls hold temporary references
while releasing completed requests. Another `next()` queues behind a parked task;
only settlement of its awaited promise can resume that task.
`tests/conformance/async_generator_pending_lifetime.ts` covers pending temporary
iterators, queued fulfillment/rejection, finalizers and ignored step promises.

`yield*` is a loop around the inner source, over a generator, an async
generator, an array, a set, an iterator or a string. A `yield` converts to the
element the generator declares it hands over, so a `Generator<string |
Uint8Array>` tags a string before handing it out; before that the pointer went
untagged and every string arrived as bytes.

`Ty::Gen` carries all three of `Generator<T, TReturn, TNext>`, and the other
two cross the way the yielded value does: as bits in the generator, tagged with
the operations of the type that wrote them, so a reader holding a different
type converts through the same value views. `return v` hands its value to the
generator (`ts_gen_return`), which owns it until the step reporting the end is
read; a body that runs off its end returns nothing, and that step's `value` is
`undefined`. `next(v)` parks `v` in the generator (`ts_gen_send`) for the
`yield` it resumes, which takes it only where something reads its value, and
whatever was not taken is released when the step ends. A delegating `yield*`
passes each value it is sent on to the generator it delegates to, and
evaluates to that generator's return value. Where `TNext` cannot hold
`undefined` and a `next()` sent nothing, the read is the checked one an
`unknown` gets and throws rather than holding a value of the wrong type.

`yield*` over a value of the program's own runs the iterator protocol, which
is how Effect's `Effect.gen` steps an `Effect`: `[Symbol.iterator]()` once,
then `next(received)` until a step is done, each step's `value` handed over
and the last one's what `yield*` evaluates to. `received` is `undefined` the
first time and what the enclosing generator was sent after that, which is the
specification's loop. `Analysis::iteration_protocol` is the one answer infer
and build both read: the iterator, what its `next` takes, and which kinds of
step end the walk, by their `done`'s literal type where it has one and by
reading it where it does not.

A generator whose object goes nowhere but the `for...of` that made it is not
a state machine at all: its body is copied into that loop, as the optimisations
document describes under "A generator runs in the loop that made it". A body
that reads what it is sent or returns a value is not copied, the loop having
nothing to send and nowhere to put the value.

An async generator's `next(v)` and `return v` are still refused by name:
nothing carries them across the step's promise. An `async function*` needs its
`AsyncGenerator<T>` return type written.

## The promise surface

`then`, `catch` and `finally` are reactions, and a reaction is a task whose
only `await` is of the source promise, so there is one suspension mechanism
rather than two. `then` answers what its callback answers; a callback that
answers a promise is still handed back unflattened, which
[types.md](types.md) lists among what is left. `Promise.reject`,
`withResolvers`, and the four combinators are built.

`finally` is the reaction with more than the one `await`. The specification
writes it as a `then` whose two functions each answer
`PromiseResolve(f()).then(...)`, so what the callback answers is waited on
exactly as an `await` waits, a promise by settling and anything else by the one
turn, and the chained promise then adopts that inner promise, which is a turn
more: what follows the chain runs four turns after the source settles where
what follows a `then` runs two, and three after whatever the callback answered
settles. A rejection of what it answered travels the same route and replaces
the outcome; a throw from the callback adopts nothing and rejects at once.
Which of the two a union or an `unknown` holds is asked of the value.
`tests/conformance/promise_finally_awaits.ts` counts the turns of each.

`return promise` out of an `async` body is the same adoption. It used to
be refused, asking for `return await`, and the two are not the same
program: a rejection of the returned promise is not caught by a `try`
around the `return`, a `finally` runs before the promise settles, and the
caller's promise settles a turn later than a `return await` settles it.
The body is left first, its cleanups run, and then the task spends the
turn and waits on the promise with nothing of the body's left to catch it
(`Builder::return_adopting`). `tests/conformance/async_returns_promise.ts`.

The combinators are registrations rather than stack frames, and that was a
divergence before it was a design. Each used to drive a nested `pump_once`
from the call, so `await Promise.all([later(30), later(10)])` in one function
ran to completion before a function beside it awaiting `later(20)` was even
entered, where node interleaves the two. `Promise.all` returns a pending
promise now, the `await` on it parks like any other, each input carries a list
of the groups it belongs to (a promise may be in an `all` and a `race` at
once), the settle tells them, and the one that completes the group queues a
microtask that settles the output. The microtask is the ordering rather than
caution: node's combinators attach a reaction to each input, so the output
settles one tick after the last input and the `await` on it resumes one tick
after that, and `tests/conformance/combinator_order.ts` holds `t1 m1 all t2 m2`
against node.

`any` and `allSettled` produce values only the compiler can lay out, an
`AggregateError` of every reason and an array of `{ status, value }` records,
so each is a group wait in the runtime and a coroutine the lowering writes for
the value, whose only `await` is `ts_group_settled` or `ts_group_first_ok`.
`any` carries the winning index across in the promise it settles, because
which input fulfilled first is a fact only the group saw. `Promise.all` marks
every input handled up front, as attaching a reaction does, so a loser that
rejects is not reported as unhandled, and it sees a rejection when it happens
rather than after every input before it has settled.

## The loop's order

The rules below were each read off node and bun with a program, and each is a
line of `runtime/async.c` pinned by a fixture under `tests/conformance/`.

- **The ready queue is the microtask queue**, so `queueMicrotask` joins the
  promise reactions in the order it was queued. It used to be a timer of zero
  milliseconds and ran after every reaction and every armed timer.
- **The tick queue is drained ahead of it to exhaustion**, a tick queued from a
  tick included. A callback `node:fs` hands a program is a poll-phase callback
  rather than a microtask, so `process.nextTick` inside one runs before a
  `then` queued beside it; one flag on the task and two spawners,
  `ts_spawn_reaction` and `ts_spawn_callback`, tell the runtime which
  (`tests/conformance/fs_callback_order.ts`). One whose answer was already in
  hand when it was registered is what node defers with `process.nextTick`, so
  it joins the tick queue in registration order: `dns.lookup` of a host that is
  already an address (`tests/conformance/dns_lookup.ts`).
- **Timers fire one at a time, tasks first.** The list is sorted on `(due_ms,
  seq)`, so two timers with one deadline fire in the order they were armed, and
  the microtask queue is drained between two timer callbacks, so a `setTimeout`
  that resolves a promise lets whoever awaited it run before the next
  callback. A repeating timer is armed again after its callback returns rather
  than on a fixed grid. `setTimeout` answers a `Timeout`, with `ref`, `unref`,
  `hasRef` and `refresh` on it; an `unref`'d timer still fires if the loop is
  up for another reason and no longer keeps it up by itself, which
  `timers_live` asks per timer. Printing a `Timeout` is refused, node printing
  a clock reading no two runs agree on.
- **`setImmediate` is a check phase**, a queue drained after the poll and
  before the next batch of timers, with `Immediate` a type of its own because
  node's `clearTimeout` leaves an immediate running. Ticks and microtasks are
  drained after every immediate rather than after the batch, an immediate
  queued from inside one waits for the next turn, and a queued one holds the
  loop up until cleared or `unref`'d (`tests/conformance/immediates.ts`). A
  completion from the pool is the poll's, so the immediates queued by then run
  before the pool is asked again ([io.md](io.md)).
- **Close callbacks run after the check phase**, one at a time with the
  drain after each, which is where node disentangles a closed `MessagePort`:
  until then it still receives (`tests/conformance/message_port_close_drain.ts`).
- **A module body runs directly and drains its ticks first**, where node
  evaluates an ES module inside a promise job and drains microtasks before
  ticks. That is a named divergence in [contract.md](contract.md), scoped to
  the top level of a file carrying `import` or `export`; inside any function,
  timer or later turn the two agree (`tests/conformance/next_tick.ts`).

The poller, the threadpool and what each phase does with a descriptor are
[io.md](io.md)'s.

## Cancellation and structured concurrency

`AbortController` and `AbortSignal` are the surface, exactly standard, so
`tests/conformance/cancellation.ts` matches node, bun and `tsc --strict`.
Native abort watchers run in registration order. Removing a pending watcher
during an earlier callback prevents it from running; self-removal is constant
time. Removed slots are compacted stably on registration rather than swapped,
so removal cannot reorder surviving operations. `runtime/tests/signal_watch_test.c`
checks peer removal, nested abort, registration order and registration churn.

`AbortSignal.abort` and `AbortSignal.any` are built. `any` is a list of
sources each holding the other end, so a source cannot be freed while something
derived from it is alive and there is no cycle. Its order is the standard's: an
abort algorithm runs before a signal's own `abort` event and a dependent signal
is aborted after it, which the first shape got backwards.
`abort()` with no reason is node's `AbortError` reading "This operation was
aborted", and `AbortSignal.timeout` a signal that ends when its timer does
with node's `TimeoutError`, "The operation was aborted due to timeout"; the
timer holds the signal and not the loop, as node's does not. Both used to
be refused because bun's messages differ, "The operation was aborted." and
"The operation timed out.", and no string agrees with both; node is the
contract, and a fixture that prints either is marked `bun-diverges`.

Underneath, `TsTask` carries an atomic cancelled flag, a reason and a parent,
and cancellation is cooperative, observed at suspension points. It is observed
in `ts_await_value`, the take block's terminator that already throws for a
rejected promise, rather than in `ts_task_park`, which is a plain call with no
unwind edge: raising there would walk past the frame's cleanups into the event
loop. The bookkeeping is what costs, not the check: a million spawn-and-await pairs
is 14 ms without the task tree and 16 with. So the tree is armed statically by
the emitter call that hands over the `CancellationError` layout, exactly where
the program can reach cancellation at all. Arming it on the first `new
AbortController()` would have left every earlier task outside the tree. Children are a tree rather than a list, a flat list being a scan per
cancellation. `throwIfAborted()` does what it does everywhere and additionally
says the signal governs the running task, so from that call on the
cancellation is observed at every suspension point;
`tests/divergent/cancellation.ts` is the one case where that differs from the
engines, and it is opt-in.

`taskGroup<T>(async (group) => ...)` with `group.spawn` and `group.collect` is
structured concurrency this compiler adds: the scope is a counted object,
leaving it waits whether by returning or by throwing, an error in one child
cancels the rest at their next suspension point, and children are reparented
onto the group's own task so they outlive the body that started them. A
deadlocked group exits 13. Node has no such construct, so it is gated by
`tests/extensions/`, where each file is paired with a `.reference.ts` beside
it that writes the same program in plain TypeScript with the scope written out
by hand; the gate runs this compiler on one and node on the other and requires
the output and exit status to agree. The group's join is the one place left
that drives a nested loop from a call, which is listed below.

## What holds it

Native platform work can register a per-loop source with
`tsi_loop_source_new`. A source polls nonblocking and returns its next deadline
or disarms itself until explicitly scheduled. It owns its context until removal,
supports ref/unref, and can remove itself safely while running. Deadlines bound
both ordinary loop waits and explicit frame pumping; an unreferenced timer still
fires when another source keeps the loop alive.

After each source callback, the scheduler drains microtasks and resumes a
nonblocking poll/check/timer turn before another source. A source returning zero
therefore cannot starve sockets, immediates or timers. The source callback must
settle/queue runtime work rather than directly invoke application callbacks.
`runtime/tests/loop_source_test.c` covers removal and registration during callbacks,
deadline overrides, references, promise settlement and native/frame fairness.

`runtime/frame.c` builds one-shot frame waits on those sources. Native waits
retain fractional deadlines; browser waits disarm until the host animation frame
arrives. Removing a running source defers its context destructor, so delivery can
close a window or register a successor without invalidating the active callback.
Raylib's `frameGap` and the shared window API use this same provider.

Linux poll waits use `epoll_pwait2` through the syscall ABI, without requiring a
newer glibc symbol. An ENOSYS result is cached per thread; older kernels instead
wait precisely on the epoll descriptor with `ppoll`, then drain ready events with
a nonblocking epoll call. EINTR retries retain the original deadline, and a single
kernel wait is bounded before converting to a timespec. `runtime/tests/poll_test.c`
checks the fractional timespec, fallback, interruption and readiness paths.

`tests/leaks/` runs every case at two sizes and `just leaks` fails when
`live=` differs; `tests/exit_status/` is checked on exit status alone, because
bun hangs on the deadlock programs and node prints a stack this compiler does
not build. `benchmarks/micro/run.sh` holds `await` and `spawn` where they are.
The four leaks the async surface once carried are pinned by
`tests/leaks/rejection_and_all.ts`, and three of them were the release pass
rather than the runtime: a value whose last read was a call's argument was
released on the way back from a throwing call and not on the way out of it.

## What is left

`next(v)` into a generator and `return v` out of one, both refused by name. A
`then` callback answering a promise, unflattened where TypeScript flattens.
The task group's join still drives a nested loop. And the top-level module
body's tick order, which is a divergence
kept because closing it means running every module body as a queued job and
moving when a program's first statement runs.
