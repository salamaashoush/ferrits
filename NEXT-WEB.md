# The Web platform surface: what is built, and what is left

`work/tsllvm-events` merged `main` at `8a0830f` and everything below is
measured against that merge. The previous version of this file asked for the
standard `WebSocket` and five smaller surfaces; the first is done, one of the
five turned out to be blocked for a reason that is now measured rather than
guessed, and the rest is here.

**Read `NEXT-NETWORK.md` first**, then this. Its traps still hold. What has
changed since it was written is its item 6: `main` carries a cycle collector
now, and the previous version of this file said that might have unblocked a
user-made `EventTarget`. **It has not.** See item 1 below, with the number.

## What is built, so it is not re-derived

**A `WebSocketServer` in the `ws` package's shape**, `permessage-deflate` at
both ends, and server-sent events at both ends. Unchanged; the previous version
of this file describes them and is still right.

**The standard `WebSocket`.** `addEventListener`, `removeEventListener`, the
four `on*` setters and `binaryType`, with `Event`, `MessageEvent`, `CloseEvent`
and `ErrorEvent` as four surfaces over one `TsEvent` in `runtime/event.c`.
`MessageEvent.data` is a `Sum` of `string | ArrayBuffer | Blob` and is the one
member here that is control flow: `src/build/lower/webevent.rs` reads which of
three tags the box holds and widens the value into the union.

Three things there are load-bearing and easy to undo by accident.

- **Both spellings share one listener list per event.** `ws`'s `on` and the
  standard's `addEventListener` are rows in `src/api/event.rs` under the same
  name, told apart by a `dom` flag, and `runtime/emitter.c` carries each
  listener's shape beside its closure. That is what makes a program mixing
  them run its listeners in registration order, which is what the standard
  requires. Two lists would have been two orders.
- **The event object is built inside the walk**, at the first listener that
  wants one and shared by the rest, so an `on`-only socket allocates nothing it
  did not before and the broadcast benchmark is untouched.
- **An `on*` setter replaces in place.** `TS_LISTEN_SET` finds the entry a
  previous assignment made and overwrites it, keeping its position. Appending
  would deliver twice.

**`instanceof` over a union whose right names a builtin type.** This is what
the `data` union waited on: `typeof` answers `"object"` for every object, so
telling two of them apart had no test at all. `builtin_named` resolves the name
through the row that already holds the type's surface, and `is_builtin_instance`
carries the one subtyping JavaScript has here, node's `Buffer` being a
`Uint8Array`. `BigInt` is refused rather than answered: `1n instanceof BigInt`
is false and there is no wrapper object here to be the true case.

**Four narrowings that were refused.** A user type predicate (`v is T`), an
assertion function (`asserts v is T`), `"a" in x` over a discriminated union,
and a `switch` on a discriminant. `examples/conformance/narrowing.ts` runs all
four against node, bun and `tsc --strict`. A predicate travels on the signature
for a `function`, on the binding for a closure and on the class table for a
method, and carries which parameter it is about as a position rather than a
name.

**Five fixes that were not on anyone's list**, each found by writing a program
against the compiler rather than by reading it. They are described in their
commits; what matters here is that the shapes they came from are shapes this
work will produce again.

## The work, numbered, in value order

### 1. `EventTarget`, `Event`, `CustomEvent` — still blocked, and here is why

**Do not start this before reading the measurement.** The previous version of
this file guessed that `runtime/cycle.c` had unblocked it. It has not, and the
guess would have cost an afternoon.

`runtime/cycle.c`'s own doc says it: "A cycle running through a `Map`, a
promise or a **closure** is not collected." A listener *is* a closure, and a
listener that captures the object it is registered on is exactly the cycle a
user-made `EventTarget` makes. Measured rather than read:

```ts
class Target { listeners: (() => void)[] = []; n = 0; }
const t = new Target();
t.listeners.push(() => { t.n += 1; });
```

at 500 turns and 1000, under `--stats`: `live=96552` and `live=192552`. Exactly
linear, 192 bytes a turn, nothing collected.

So the question is unchanged from `NEXT-NETWORK.md` item 6, and there are three
ways out. They are worth measuring in this order.

1. **Trace closure environments.** A closure's environment is a layout like any
   other and `src/cycle.rs` already decides which layouts can reach themselves;
   what is missing is a `trace` for an environment and the tag that says a
   closure carries one. This is the answer that also unblocks `node:stream`'s
   classes and the general `EventEmitter`, which is most of what is left in
   `NEXT-NETWORK.md`. Start here.
2. **A terminal state a program can reach.** What answers the cycle for the
   four builtin emitters is that a socket releases its lists when it closes.
   An `EventTarget` has no such moment in the standard, so this means an
   extension, and an extension nobody calls is not a fix.
3. **Weak listeners**, which the standard does not have and which would change
   what `addEventListener` means.

The typing half is settled and is the easy half: `addEventListener(type,
callback)` takes a `callback` of `(ev: Event) => void` whatever the name, so
the open set of names costs nothing. A program that wants more narrows with
`instanceof`, which now works. `CustomEvent.detail` is an `unknown`, which is
narrowable and honest; node types it `any`.

### 2. `FormData`, and `File` before it

The union half is done: `FormData.get` answering `string | File` is a `Sum` and
narrowing it is the `instanceof` that now works. What is left is the multipart
encoder and parser, and `File`, which is `Blob` plus `name` and `lastModified`.
`Blob` is built and `runtime/blob.c` is the file to extend.

`formData()` on a message is still `Todo` in `src/api/http.rs` and the comment
beside it still names the union; fix the comment when the member is built.

### 3. `CompressionStream` and `DecompressionStream`

Still the cheapest item here, and here is what reading it turned up.

`tsi_zraw_new`, `tsi_zraw_run` and `tsi_zraw_reset` in `runtime/zlib.h` are the
persistent streams, and `TransformStream` is built: `runtime/stream.c` has a
`TransformSink` with a `mode` of `TRANSFORM_FN`, `TRANSFORM_DECODE` or
`TRANSFORM_ENCODE`, and a fourth mode is the same shape as the two that already
carry a coder.

Two things the previous version of this file did not say.

- **The raw helpers need a wrap argument**, as it said, and `window_of` in
  `runtime/zlib.c` is what takes it: `WRAP_GZIP` is `15 + 16`, `WRAP_RAW` is
  `-15`. `tsi_zraw_new` hard-codes the negative form today.
- **They also need a flush argument.** `tsi_zraw_run` flushes every call, which
  is what `permessage-deflate` wants and is not what a `CompressionStream`
  wants: node writes `Z_NO_FLUSH` per chunk and `Z_FINISH` at the end, and the
  bytes on the wire differ. A program that prints the compressed output can see
  it, so this is a divergence rather than a detail.

Both are new arguments to a helper `runtime/ws.c` also calls; pass `WRAP_RAW`
and `Z_SYNC_FLUSH` there and nothing about the WebSocket changes.

### 4. `structuredClone` and the rest

`structuredClone` is `Todo` in `src/api/globals.rs` and is a deep copy over the
shapes this compiler already walks. `ByteLengthQueuingStrategy` and
`CountQueuingStrategy` are two objects with one method each. `PerformanceEntry`
is the buffer `src/api/perf_hooks.rs` refuses by name. `MessageChannel`,
`MessagePort` and `Worker` want the parallelism work in `ROADMAP.md`'s item 5.

### 5. Two divergences found and not fixed

Both are wrong answers rather than refusals, which the contract puts above
everything in this file. Neither is a Web platform item; both were found while
working on one.

**`join` over a non-primitive element prints `[object]`.** Measured against
node: an array of objects prints `[object Object]` there, an array of `Date`
prints the dates, a nested array prints `1,2`, and a union prints its values.
`ts_array_join`'s `K_PTR` arm writes eight bytes and asks nothing. The fix
needs a string form for those element types, and `String(x)` itself refuses
three of the four ("there is no string form of a `Date` yet"), so it is a piece
of work with a decision in it: build `String` for them, or refuse `join` by
name rather than answer wrongly. The union case alone is buildable today, the
per-member conversion already existing.

**`xs.filter(isStr)` types as `(string | number)[]` where `tsc` gives
`string[]`.** The values are right and narrowing them again works, so this is a
program `tsc` accepts and this compiler rejects, which the contract calls a bug
in the same way as the reverse. The predicate has to reach `filter`'s return
rule, which means a `Ret` that can answer what a function argument proves, and
the result's elements have to come out from under the sum's tag rather than
being copied as words.

### 6. What is left of `ws`, and it is small

Unchanged from the previous version: `noServer` needs `handleUpgrade`'s
`Duplex`, the `WebSocket` option names a class to instantiate, and the
`headers` and `wsClientError` events are the two that are absent rather than
refused, each for a reason written down there. The EventEmitter introspection
set is absent on every emitter here, not only this one.

## The measurements that already exist

Do not re-derive these. The WebSocket throughput table, the `publish` against
`send` comparison, the `permessage-deflate` wire sizes and the profile are all
in the previous version of this file and in `git log`. The emitter's walk is
the one path this session touched that they measure: it carries a shape per
listener now and takes one predictable branch on it, which is why the event
object is built inside the walk rather than before it.

New, and each cost an afternoon to find:

- **A cycle through a closure is not collected**: `live=96552` at 500 turns and
  `live=192552` at 1000. Item 1.
- **Node's `WebSocket` defaults `binaryType` to `"blob"`**, read off
  `new WebSocket(url)` under node 26. bun's default is its own `"nodebuffer"`,
  which is the one thing the two engines disagree about in
  `examples/extensions/websocket.ts`.
- **Node fills neither half of a socket's `ErrorEvent`**: `message` is `""` and
  `error` is a `TypeError` whose message is `""`. This matches `message` and
  puts what it knows on the `Error`, which is the object the `ws` spelling's
  listener already gets.
- **Which classes each builtin module exports**, in `MODULE_CLASSES` in
  `src/api/mod.rs`, read off node 26 by importing each module and asking. Two
  answers are worth knowing: `Event`, `EventTarget` and `CustomEvent` are
  globals there and `node:events` exports none of them, and `node:http` is
  where `WebSocket`, `MessageEvent` and `CloseEvent` come from.
- **An abandoned build lock cost 600 seconds** and now costs 10. Traps, below.

## What was already rejected, and why

Everything the previous version of this file rejected still stands: `publish`
as a general performance win, the `headers` event, `wsClientError`, adding `ws`
and `@types/ws` as devDependencies, a general `EventEmitter`, `Headers.forEach`
and a `Blob` slice that shares its bytes.

Added by this session:

- **A second listener list for the standard spelling.** It is the obvious
  shape and it loses registration order the moment a program writes both
  spellings, which the specification defines. One list with a shape per
  listener costs one predictable branch per listener at emit.
- **A `bun-diverges:` marker on an `engines-only` file.** It cannot work:
  `conformance.sh` makes the first engine that runs the baseline, so bun's own
  output becomes what node is compared against. A value the two engines
  disagree about cannot be printed by such a file at all.
- **Matching node's empty `ErrorEvent.error`.** The `ws` spelling already hands
  a real `Error` to its listener on the same event, and answering less under
  the other spelling would be removing information the runtime has.
- **Refusing `join` on a non-primitive element** as a quick fix for the
  divergence above. It is the contract's answer and it turns working programs
  into compile errors, so it is a decision to take deliberately rather than in
  passing.

## How it verifies

```
just ready                      # everything below, and what a commit needs
./test.sh                       # differential against node, both repr modes
./conformance.sh                # every example vs node, bun and tsc --strict
./rc-test.sh                    # every program twice, once with --rc-check
just sanitize                   # ASan and UBSan over every example
./runtime/tests/run.sh          # the C tests
./runtime/tests/linux/run.sh    # the same runtime in a container
./benchmarks/verify.sh          # every benchmark byte-identical to node
./benchmarks/server/run.sh      # requests a second, against node and bun
```

**The bar.** `just ready` green, byte-identical to node on every example, and
no benchmark row worse than it is at `8a0830f`. Every new surface carries the
three cases the repo asks of one: one under `examples/conformance/` where all
three engines can run it, one under `examples/extensions/` with a
`.reference.ts` where they cannot, and one under `examples/leaks/` if it
allocates, with `live=` identical at two turn counts.

Judge a run by its exit code. A piped `grep` hides a failure behind grep's.

## The traps, each of which costs an hour

Everything in `NEXT-NETWORK.md`'s and `NEXT-HTTP.md`'s trap sections still
applies, and so does every trap the previous version of this file listed: the
server that must hold itself, `--rc-check` finding a reference nobody took, a
fast path that skips a flag the slow one checked, `cargo build` being what
repacks the runtime, a reference that cannot use a TypeScript parameter
property, `conformance.sh` not running `tsc` over an extension's `.ts`, a
transcript across three sockets being a race, the benchmark client being the
bottleneck, and reading the answer rather than the documentation.

These are the ones this session paid for.

- **One `just ready` at a time across every worktree**, still. What changed is
  that an interrupted one no longer poisons the next: the lock's holder writes
  a heartbeat once a second and a waiter that sees nothing for ten seconds
  takes it over. Before that, a cancelled gate left a directory in
  `~/.cache/tsllvm/objects` that stalled every build in every worktree for ten
  minutes, and the symptom was a build that appeared to hang. `pgrep -x just`
  is still how to check; `pgrep -af "just ready"` matches your own command line
  and always answers yes.
- **A builtin name is the fallback and not the answer.** A program's own
  `type Event`, `class Response` or `interface Headers` wins its name, in an
  annotation and at a `new` alike. Three places read the builtin first and all
  three are fixed, but the shape recurs: anything that matches a name before it
  looks at what the name is attached to is this bug. `.length` on a class was
  the same mistake one level down.
- **A `Custom` property lowering takes its receiver.** `PropLowering` used to
  take the span alone, because the one member using it was a module's. A
  property whose value the compiler builds off a receiver, which
  `MessageEvent.data` is, could not say so.
- **`stringify!` keeps a raw identifier's prefix.** A member whose name is a
  Rust keyword is written `r#type` in the table and arrives as `"r#type"`;
  `bare` in `src/api/mod.rs` is what strips it. Without that the member is
  declared under a name no program can write.
- **A member's `from` rule did not run for a property.** `prop_rule` is the
  property half of `ret_rule`, and without it a `prop` declaring `_` answered
  `void`, which reads as "cannot declare a variable of type void" three lines
  later.
- **An emitted event object is created, emitted and dropped.** `ws_deliver` is
  the shape to copy. `ws_emit_error` is the exception and says why it is one.
- **The gate's `conformance` step makes the first engine the baseline** for an
  `engines-only` file. A value node and bun disagree about cannot be printed
  by one.

## The rules that bound this

Commit in logical units with messages that say what changed and why. Do not
push. Do not touch main.
