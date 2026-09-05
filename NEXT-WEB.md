# The Web platform surface: what is built, and what is left

`work/tsllvm-web2` merged `main` at `b62f617` and everything below is measured
against that merge. The previous version of this file asked for
`EventTarget`, `FormData`, the compression streams and a handful of smaller
surfaces, and named two divergences that outranked all of them. The first,
third and both divergences are done; `FormData` and the rest are here.

**Read `NEXT-NETWORK.md` first**, then this. Its traps still hold. What has
changed since it was written is its item 6: the cycle collector goes through a
closure now, so a user class holding listeners is collected and the general
`EventEmitter` it said was blocked on that is not any more.

## What is built, so it is not re-derived

**A `WebSocketServer` in the `ws` package's shape**, `permessage-deflate` at
both ends, and server-sent events at both ends. Unchanged; the previous version
of this file describes them and is still right.

**The standard `WebSocket`.** `addEventListener`, `removeEventListener`, the
four `on*` setters and `binaryType`, with `Event`, `MessageEvent`, `CloseEvent`
and `ErrorEvent` as four surfaces over one `TsEvent` in `runtime/event.c`.
`MessageEvent.data` is a `Sum` of `string | ArrayBuffer | Blob` and is the one
member here that is control flow: `crates/tsllvm/src/build/lower/webevent.rs` reads which of
three tags the box holds and widens the value into the union.

Three things there are load-bearing and easy to undo by accident.

- **Both spellings share one listener list per event.** `ws`'s `on` and the
  standard's `addEventListener` are rows in `crates/tsllvm/src/api/event.rs` under the same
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

**The cycle collector goes through a closure.** `crates/tsllvm/src/cycle.rs` has a node for
every captured environment and one for the closure itself, and the closure's
edges are every environment there is. That last part is deliberate and is what
makes the release nothing at all: a closure the walk can follow must have an
environment it can follow, or its release would have to let go of a reference
the trial decrement had already taken. `ts_closure_drop` offers a marked
closure to the collector, and the release of a doomed object asks
`tsi_traceable` of a slot of function type, because a closure the runtime made
carries no layout number and one the compiler made does. What is still out of
reach is a captured variable something *assigns* to: that is a heap cell, an
allocation of its own with no layout number.

**`EventTarget`, `Event` and `CustomEvent`.** The open-set emitter, which is
what that collector work was for. Every other emitter here has a closed set of
names, so the name at the call decides the listener's signature; this one is
dispatched at with names nothing knows in advance, and that costs nothing
because the standard fixes the signature instead. `runtime/cycle.c` walks a
target's registrations, which is the second value the runtime lays out that the
collector goes through, the first being an array.

Three rules there were read off node 26 rather than out of the specification,
and each is what separates `addEventListener` from `on`: registering one
function twice for one name registers it once, a listener removed while a
dispatch is running is not called, and one registered while it is running is
not called either. `dispatchEvent` answers false only where a cancelable event
had `preventDefault` called on it.

`instanceof` over an event is the one builtin whose test is a call rather than
a constant: five surfaces share one `TsEvent`, so which one a value is, is a
field on it. `CustomEvent.detail` is an `unknown` where node types it `any`,
and is `null` rather than `undefined` where the options named none.

**`CompressionStream` and `DecompressionStream`.** The three format names are
the three framings `node:zlib` already takes. Both answer the
`TransformStream<Uint8Array, Uint8Array>` this compiler has, so `readable`,
`writable` and `pipeThrough` are the members they already were.
`tsi_zraw_new` takes the wrap it used to hard-code and `tsi_zraw_run` the
flush it used to fix at `Z_SYNC_FLUSH`, which is the one thing these want
differently from `permessage-deflate`.

`stream.c` names nothing in `zlib.c`. A transform whose steps are three
function pointers is what keeps 150 KB of zlib off every program that touches
a stream, which is the rule `net.h`'s tables already keep for the record
layer. A codec's failure message is a static string for a reason worth not
rediscovering: `tsi_stream_fail` keeps the pointer it is given, and a reader
may still hold the readable half after the sink, and the buffer with it, has
gone.

**Both divergences the previous version of this file named.** `join` writes
what each element converts to, through the same conversion `String(x)` goes
through, so an array of objects is `[object Object]`, a nested array is its own
elements joined and a class is whatever `toString` it declares answers. A type
with no string form at all is named where it is written rather than printed as
`[object]`; `Date` and `Map` are what that reaches, and refusing them is the
deliberate half. And `xs.filter(isStr)` answers `string[]`: a rule sees the
receiver and what a function argument proves, and the kept element goes in at
the answer's own element type rather than as the eight bytes of the cell that
held it.

**`instanceof` over a union whose right names a builtin type.** This is what
the `data` union waited on: `typeof` answers `"object"` for every object, so
telling two of them apart had no test at all. `builtin_named` resolves the name
through the row that already holds the type's surface, and `is_builtin_instance`
carries the one subtyping JavaScript has here, node's `Buffer` being a
`Uint8Array`. `BigInt` is refused rather than answered: `1n instanceof BigInt`
is false and there is no wrapper object here to be the true case.

**Four narrowings that were refused.** A user type predicate (`v is T`), an
assertion function (`asserts v is T`), `"a" in x` over a discriminated union,
and a `switch` on a discriminant. `tests/conformance/narrowing.ts` runs all
four against node, bun and `tsc --strict`. A predicate travels on the signature
for a `function`, on the binding for a closure and on the class table for a
method, and carries which parameter it is about as a position rather than a
name.

**Five fixes that were not on anyone's list**, each found by writing a program
against the compiler rather than by reading it. They are described in their
commits; what matters here is that the shapes they came from are shapes this
work will produce again.

## The work, numbered, in value order

### 1. `FormData`, and `File` before it

The union half is done: `FormData.get` answering `string | File` is a `Sum` and
narrowing it is the `instanceof` that now works. What is left is the multipart
encoder and parser, and `File`, which is `Blob` plus `name` and
`lastModified`. `Blob` is built and `runtime/blob.c` is the file to extend.

`formData()` on a message is still `Todo` in `crates/tsllvm/src/api/http.rs` and the comment
beside it still names the union; fix the comment when the member is built.

### 2. `structuredClone` and the rest

`structuredClone` is `Todo` in `crates/tsllvm/src/api/globals.rs` and is a deep copy over the
shapes this compiler already walks. `ByteLengthQueuingStrategy` and
`CountQueuingStrategy` are two objects with one method each, and both are
refused by name in `stream_not_built` with the message that says what to write
instead. `PerformanceEntry` is the buffer `crates/tsllvm/src/api/perf_hooks.rs` refuses by
name. `MessageChannel`, `MessagePort` and `Worker` want the parallelism work in
`ROADMAP.md`'s item 5.

### 3. The general `EventEmitter`, which is no longer blocked

`NEXT-NETWORK.md`'s item 6 said a general emitter over a *user* class brings
back a cycle with no answer: `socket.on("data", c => socket.write(c))` is a
reference from the object to itself, and what handles it for the four builtin
emitters is the terminal state. That is what the collector work above removed.
A user class holding listeners in an array of closures is collected now, and
`tests/leaks/closure_cycles.ts` and `tests/leaks/event_target.ts` hold
`live=` flat over it.

What is left is the typing half, which that file describes: an open set of
names declared in the type, which is how `@types/node` has modelled it since
node 20, `class S extends EventEmitter<{ data: [Uint8Array]; close: [] }>`.
`node:stream`'s own classes are the same question.

One thing the collector still cannot follow, and it decides the shape: a
captured variable something *assigns* to is a heap cell with no layout number.
`let n = 0; t.on("x", () => n++)` is out of reach, and a listener that captures
a `let` it writes to is ordinary. Tracing a cell is the next piece if that
turns out to matter.

### 4. Two leaks found and left, with the repro for each

Neither is in what this session built and both are measured, so they are here
rather than in a commit message.

**A temporary in a chain, where the call rejects and a `.catch` with a padded
handler swallows it.** Sixteen bytes a turn:

```ts
const t = new TransformStream<Uint8Array, Uint8Array>({
  transform(_c, ctl): void { ctl.error("boom"); },
});
await t.writable.getWriter().write(new Uint8Array(3)).catch((): void => { n++; });
```

Binding `t.writable` to a local, or binding the writer, or declaring the
handler's parameter, or writing `try`/`catch` instead, are each clean. So it is
a temporary in the chain rather than the transform, and it was unreachable
before `.catch` over a `Promise<void>` compiled at all.

**LeakSanitizer reports a module-level object's array where a collection has
run.** Not a leak: the object is still reachable and prints correctly on the
line before, and `--stats live=` is flat. It reproduces at `df4ec44`, before
any of this session's work:

```ts
class Node2 { name: string; peer: Node2 | null = null; constructor(n: string) { this.name = n; } }
const kept = new Node2("kept"); const other = new Node2("other");
kept.peer = other; other.peer = kept;
class Emitter { handlers: (() => number)[] = []; }
const live = new Emitter();
live.handlers.push(() => 1);
console.log(kept.peer.name, live.handlers.length);
```

It matters because `just sanitize` fails on it, so an example that leaves a
module-level object holding an array alive in a program that collects a cycle
cannot be written. Every example here puts such a group inside a function
instead, which is also the only way it is ever released: a module-level binding
never is.

### 5. What is left of `ws`, and it is small

Unchanged: `noServer` needs `handleUpgrade`'s `Duplex`, the `WebSocket` option
names a class to instantiate, and the `headers` and `wsClientError` events are
the two that are absent rather than refused, each for a reason written down in
the previous version of this file. The EventEmitter introspection set is absent
on every emitter here, not only this one.

## The measurements that already exist

Do not re-derive these. The WebSocket throughput table, the `publish` against
`send` comparison, the `permessage-deflate` wire sizes and the profile are all
in the previous version of this file and in `git log`. The emitter's walk is
the one path this session touched that they measure: it carries a shape per
listener now and takes one predictable branch on it, which is why the event
object is built inside the walk rather than before it.

New, and each cost an afternoon to find:

- **A cycle through a closure was not collected**: `live=96552` at 500 turns
  and `live=192552` at 1000, exactly linear at 192 bytes a turn, which is the
  whole group. It is `live=744` at both now.
- **node's `EventTarget`, read off node 26.** `addEventListener` deduplicates
  on the pair, a listener removed during a dispatch is not called, one added
  during a dispatch is not called, a `once` listener is spent before it runs,
  `dispatchEvent` answers false only for a cancelable event that was
  prevented, and `new CustomEvent(t).detail` is `null`.
- **node's gzip of "hello hello hello hello"** through
  `CompressionStream("gzip")`, twenty-eight bytes, is written out in
  `tests/conformance/compression_streams.ts`. Its own compressed output is
  never printed: zlib-ng and zlib agree on what a stream means and not on
  which valid encoding they write, so a byte count would compare the two
  libraries rather than the two programs.
- **node's `join` over four element types.** An array of objects is `[object
  Object]`, a nested array is `1,2`, an array of `Date` is the dates, and a
  union prints its values.
- **Node's `WebSocket` defaults `binaryType` to `"blob"`**, read off
  `new WebSocket(url)` under node 26. bun's default is its own `"nodebuffer"`,
  which is the one thing the two engines disagree about in
  `tests/extensions/websocket.ts`.
- **Node fills neither half of a socket's `ErrorEvent`**: `message` is `""` and
  `error` is a `TypeError` whose message is `""`. This matches `message` and
  puts what it knows on the `Error`, which is the object the `ws` spelling's
  listener already gets.
- **Which classes each builtin module exports**, in `MODULE_CLASSES` in
  `crates/tsllvm/src/api/mod.rs`, read off node 26 by importing each module and asking. Two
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
  `just conformance` makes the first engine that runs the baseline, so bun's own
  output becomes what node is compared against. A value the two engines
  disagree about cannot be printed by such a file at all.
- **Matching node's empty `ErrorEvent.error`.** The `ws` spelling already hands
  a real `Error` to its listener on the same event, and answering less under
  the other spelling would be removing information the runtime has.
- **Refusing `join` on a non-primitive element** wholesale. What it does
  instead is answer what node answers for an object, a nested array and a class
  with a `toString`, and refuse the residue by name. That residue is `Date` and
  `Map`, and refusing those is the deliberate half rather than a quick fix for
  the whole thing.
- **A second kind for the runtime's `ts_array_join` to switch on.** It would
  have needed the buffer to grow, because a nested array's spelling has no
  bound, and it would still not have reached a class's own `toString`. What an
  element converts to is a compile-time question all the way down, so the loop
  is here.
- **Adding a `predicate` to `Ty::FnTy`** so that `filter`'s rule could read one
  off the argument's type. The guard is not part of the type: it travels on the
  signature, the binding or the class table depending on how the function was
  written, and widening a type every part of this compiler hashes and compares
  would have been the largest change for the smallest of the three answers.

## How it verifies

```
just ready                      # everything below, and what a commit needs
just conformance                # every program vs node, every example vs tsc --strict
just rc                         # every program twice, once with --rc-check
just sanitize                   # ASan and UBSan over every example
just runtime                    # the C tests
./runtime/tests/linux/run.sh    # the same runtime in a container
just verify          # every benchmark byte-identical to node
./benchmarks/server/run.sh      # requests a second, against node and bun
```

**The bar.** `just ready` green, byte-identical to node on every example, and
no benchmark row worse than it is at `b62f617`. Every new surface carries the
three cases the repo asks of one: one under `tests/conformance/` where all
three engines can run it, one under `tests/extensions/` with a
`.reference.ts` where they cannot, and one under `tests/leaks/` if it
allocates, with `live=` identical at two turn counts.

Judge a run by its exit code. A piped `grep` hides a failure behind grep's.

## The traps, each of which costs an hour

Everything in `NEXT-NETWORK.md`'s and `NEXT-HTTP.md`'s trap sections still
applies, and so does every trap the previous version of this file listed: the
server that must hold itself, `--rc-check` finding a reference nobody took, a
fast path that skips a flag the slow one checked, `cargo build` being what
repacks the runtime, a reference that cannot use a TypeScript parameter
property, `just conformance` not running `tsc` over an extension's `.ts`, a
transcript across three sockets being a race, the benchmark client being the
bottleneck, and reading the answer rather than the documentation.

These are the ones this session paid for.

- **A member with a `from` rule types its own arguments**, and hintlessly until
  now. Giving a callback the declared parameter type is what a lambda needs to
  infer from, and it must stop where the declared *result* is `_`: that is the
  table saying it has nothing true to write, and a rule reading what the body
  answers is handed the `void` the hint imposed instead.
  `als.run(store, () => n)` is the one that caught it.
- **`ts_promise_settled` answers whether, never which way.** Comparing its 1
  against 2 is how a pipe read a failed source as one that had ended.
  `tsi_promise_state` is the accessor, and its own comment names the same
  mistake being made once before.
- **`tsi_stream_fail` keeps the pointer it is handed.** Every other caller
  passes a literal. A buffer on the stack, or one owned by a sink the readable
  half can outlive, is the dangling-pointer trap the whole runtime is arranged
  to avoid.
- **A `Promise<void>` has no value and no register.** `p.then(() => {})` over
  one emitted a `void` parameter and `p.catch(() => {})` a `load void`, neither
  of which is IR. Anything building a call or a return out of a promise's value
  type has to ask whether there is one.
- **A named function read as a value is a closure over nothing**, and it named
  layout zero for its environment whatever the program held there. Layout zero
  is an empty environment only in a program with no lambda in it.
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
  `bare` in `crates/tsllvm/src/api/mod.rs` is what strips it. Without that the member is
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
