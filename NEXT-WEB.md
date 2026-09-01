# The Web platform surface: what is built, and what is left

`work/tsllvm-web` merged `main` at `1b51a28` and everything below is measured
against that merge. The previous version of this file asked for a WebSocket
server, server-sent events and four smaller surfaces; the first two are done
and the rest is here.

**Read `NEXT-NETWORK.md` first**, then this. Its traps still hold, and its item
6 is the one thing in it whose answer changed: `main` now carries a cycle
collector, which is the blocker that item named.

## What is built, so it is not re-derived

**A `WebSocketServer` in the `ws` package's shape.** `new WebSocketServer({...})`
is a global and is also what `import { WebSocketServer } from "ws"` resolves
to: `"ws"` is in `MODULES` beside the node ones, so a program pasted out of an
application compiles without an edit. It is an `http.Server` with a hook on its
upgrade rather than a second accept loop, and several may attach to one server,
walked in attachment order.

Sixteen of `ws`'s eighteen options are built and take effect, read off its own
`doc/ws.md` and sources rather than guessed: `port` `host` `path` `server`
`backlog` `maxPayload` `maxFragments` `maxBufferedChunks` `clientTracking`
`autoPong` `skipUTF8Validation` `allowSynchronousEvents` `closeTimeout`
`verifyClient` `handleProtocols` `perMessageDeflate`. Plus `terminate`,
`shouldHandle`, `subscribe`/`unsubscribe`/`isSubscribed`, `publish`,
`extensions`, and a plain request to a socket-only server answered **426
Upgrade Required**, which is what `ws` installs a request handler to give.

`{ server }` takes either server type this compiler has, node's own from
`http.createServer` or `https.createServer` and the one `serve` answers: they
are one `TsHttp` under two names.

**`permessage-deflate`, RFC 7692**, over the zlib-ng already vendored, at both
ends. `runtime/zlib.h` is the low-level half: a raw deflate stream that stays
open across messages, which is not the shape `node:zlib`'s object has.

**Server-sent events at both ends.** `new ServerSentEvents()` is the framing
and `new EventSource(url)` is `fetch` with the right `Accept`, that parser run
backwards, and a reconnect carrying the server's `retry` and the
`Last-Event-ID` it saw. Two units, because the client reaches `ts_fetch` and
`ts_fetch` links the record layer.

## The work, numbered, in value order

### 1. The standard `WebSocket`, which `Ty::Sum` has unblocked

`src/api/ws.rs` still refuses `addEventListener`, `binaryType`, `onmessage` and
the other three setters, and the comment giving the reason is **stale**: it says
`string | ArrayBuffer | Blob` is "a union this compiler does not have".
`Ty::Sum` is exactly that union and has been for a while. `src/api/http.rs`
carries the same stale sentence about `FormData`.

Measured rather than assumed: `function f(x: string | ArrayBuffer)` with
`if (typeof x === "string")` narrows and runs today, both branches. What does
**not** work is telling two object members apart:

```
error: `instanceof` needs a class name on the right
```

So the shape of the work is:

1. `instanceof` over a `Sum` where the right names a builtin type rather than a
   class. The machinery is already there: `typeof_tag_test` in
   `src/build/expr.rs` reads `RValue::SumTag` and compares against the tags
   `Analysis::slot_of` answers, and `narrow_typeof` in `src/infer/expr.rs`
   filters `tagged_members` by a predicate. An `instanceof` arm is the same two
   with the predicate changed from `type_of_name(m) == word` to `m == the named
   builtin`. `tc_binary`'s `Instanceof` arm currently refuses anything that is
   not `Ty::Class` or `Ty::Unknown` on the left.
2. `Event`, `MessageEvent`, `CloseEvent` and `ErrorEvent` as builtin types, with
   `MessageEvent.data` a `Sum` of `string | ArrayBuffer | Blob`.
3. `addEventListener`/`removeEventListener` and the `on*` setters on
   `WebSocket`, resolved from the closed set `src/api/event.rs` already has.
4. `binaryType`, whose value decides which of the three `data` is.

Do (1) first and on its own: it is the piece with a gate of its own and it
unblocks item 3 below as well.

### 2. `EventTarget`, `Event`, `CustomEvent`, and the answer that changed

`NEXT-NETWORK.md` item 6 blocked a user-made `EventTarget` on this: a listener
that captures the object it is registered on is a reference from that object to
itself, and what answers it for the four builtin emitters is a terminal state a
user-made one has not got. It said cycle detection was a compile error this
compiler does not have.

**`main` now has a cycle collector.** `runtime/cycle.c`, Bacon and Rajan's
synchronous collection, landed in `3d649e9`. Read it before designing against
this item, because the blocker it names may simply be gone: a listener list
that keeps its own emitter alive is exactly the shape a trial decrement is for.

What that does not settle is the typing, which is the same question item 1 of
the previous brief raised: an open set of event names has no decidable listener
signature. Declaring the events in the type is the shape that works, and
`@types/node` has modelled `EventEmitter` that way since node 20.

### 3. `FormData`, and `File` before it

`formData()` on a message is declared and refused by name in `src/api/http.rs`,
and the reason given there is the multipart encoder and the union. The union
half is stale, per item 1: `FormData.get` answering `string | File` is a `Sum`,
and narrowing it needs the same `instanceof` work. `File` itself is `Blob` plus
`name` and `lastModified`, and `Blob` is built.

### 4. `CompressionStream` and `DecompressionStream`

Now nearly free. `tsi_zraw_new`, `tsi_zraw_run` and `tsi_zraw_reset` in
`runtime/zlib.h` are persistent streams that already do the work; what is left
is a `TransformStream` over them with three format names, `gzip`, `deflate` and
`deflate-raw`, and `TransformStream` is built. The raw helpers open at negative
window bits; `gzip` and `deflate` want `window_of` in `runtime/zlib.c`, so give
them a wrap argument rather than only bits.

### 5. `structuredClone` and the rest

`structuredClone` is `Todo` in `src/api/globals.rs` and is a deep copy over the
shapes this compiler already walks. `ByteLengthQueuingStrategy` and
`CountQueuingStrategy` are two objects with one method each. `PerformanceEntry`
is the buffer `src/api/perf_hooks.rs` refuses by name. `MessageChannel`,
`MessagePort` and `Worker` want the parallelism work in `ROADMAP.md`'s item 5.

### 6. What is left of `ws`, and it is small

Two options stay refused and both are design facts rather than effort.
`noServer` needs `handleUpgrade`'s `Duplex`; this upgrade path hands over a
`WebSocket`, and several `{ server, path }` attachments route between servers
the way `noServer` does. The `WebSocket` option names a class to instantiate
and the socket here is a builtin type.

Two **events** are absent rather than refused, and neither is an option:

- `headers`, which fires before the 101 goes out and lets a program add a
  field. It is the only way to set a cookie on a handshake. Doing it faithfully
  means `ws.c` giving up composing the 101: hand the lines over as a `[Str]`
  the listener may push onto, and write back whatever the array holds. That
  touches the handshake, which is the most safety-critical code in the file.
- `wsClientError`, which `ws` hands `(error, socket, request)` and makes the
  listener responsible for closing the socket. There is no socket of that shape
  here, so it would be informational, and an informational version of an event
  whose contract is "you close it" is worse than none.

The EventEmitter introspection set (`listenerCount`, `eventNames`,
`removeAllListeners`, `prependListener`, `prependOnceListener`) is absent on
every emitter here, not only this one. If it is built, build it once as a
shared `Custom` lowering beside `src/build/lower/event.rs`, because the event
table already knows every surface's names at compile time and `eventNames()`
folds to a constant array.

## The measurements that already exist

Do not re-derive these.

**bun's own chat benchmark** (`bench/websocket-server`, cloned to read; 32
clients, every message echoed to all of them, delivery confirmed per message),
with the clients spread over sixteen processes so the client is not what is
being measured:

| | msgs/s | server CPU | per CPU-second | peak RSS |
| --- | --- | --- | --- | --- |
| tsllvm, `for (c of clients) c.send(m)` | 22.4M | 64.7% | 34.6M | 41 MB |
| bun 1.4, `ws.publishText("room", m)` | 10.5M | 64.3% | 16.3M | 52 MB |
| `ws` 8.21.3 on node 26 | 0.48M | 66.7% | 0.72M | 120 MB |

None of the three saturates a core; the client harness is the ceiling for all
of them. bun's published figures for the same benchmark are 4.17M for publish
and 123K for `ws`, on other hardware.

**`publish` against `send` in a loop**, four thousand broadcasts of a
four-kilobyte message to thirty-two clients: 73 ms of processor against 72
uncompressed, and **9 ms against 256** compressed. Framing once saves the
header and nothing else; deflating once for a room is the whole of the win.

**`permessage-deflate` on the wire**, a 2,600-byte message read off a real `ws`
client's socket: 2,733 bytes without it, 223 with, 306 with both windows reset
and the server's bounded to twelve bits.

**The profile.** Before the work in `20b64be`, 83% of the server was in
`memcpy` and its own code was 14%. After: libc 10%, and of the rest `ws_frame`
27%, `ws_pump` 11%, `ts_ws_drop` 11%, `ts_ws_send_text` 9%,
`tsi_utf8_measure` 8%, the program's own handler 9%.

**The engines.** node 26.8.1 has no `EventSource` without
`--experimental-eventsource`, and `conformance.sh` passes one fixed flag set to
every file, so there is no per-file way to ask for it. bun 1.4.0 has no
`EventSource` at any flag. bun ships a built-in `ws` module, so
`import { WebSocketServer } from "ws"` works there with nothing installed,
which is what every `ws` comparison in this session was run against.

## What was already rejected, and why

- **`publish` as a general performance win.** Measured and it is not: 73 ms
  against 72 uncompressed. It earns its place on the compressed case and on
  answering a count, and the commit message says so rather than claiming more.
- **Embedded per-socket step slots** for the read and the write chains. A
  resume starts the next chain before its own `drop_frame` has run, so a single
  slot per direction traps on reuse. What landed is a one-deep free list on the
  socket, which keeps the same lifetimes and takes the allocator off the path.
- **The `headers` event**, above: it is an event rather than an option and it
  costs the handshake's composition.
- **`wsClientError`**, above: the thing it hands over does not exist here.
- **Adding `ws` and `@types/ws` as devDependencies** so a reference could be
  the real package. It would be the strongest possible check of parity, and it
  was turned down because `@types/ws` would then also be what `tsc` resolves
  for the extension file, which could hide a real divergence. Every `ws`
  comparison was run by hand against bun's built-in shim instead.
- **A general `EventEmitter`**, and **`Headers.forEach`**, and **a `Blob` slice
  that shares its bytes**: all three from the previous brief and all three still
  standing.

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
no benchmark row worse than it is at the merge. Every new surface carries the
three cases the repo asks of one: one under `examples/conformance/` where all
three engines can run it, one under `examples/extensions/` with a
`.reference.ts` where they cannot, and one under `examples/leaks/` if it
allocates, with `live=` identical at two turn counts.

Judge a run by its exit code. A piped `grep` hides a failure behind grep's.

## The traps, each of which costs an hour

Everything in `NEXT-NETWORK.md`'s and `NEXT-HTTP.md`'s trap sections still
applies. These are the ones this session paid for.

- **One `just ready` at a time across every worktree.** The gate's recipes
  share the object cache and the runtime archive under `~/.cache/tsllvm`, and
  two runs lock against each other. Check with `pgrep -x just`; `pgrep -af
  "just ready"` matches your own command line and always answers yes.
- **A server that nothing names must hold itself.** A `WebSocketServer` whose
  listeners did not capture it was freed at the end of the program's top-level
  scope and the port stopped answering. Every example written before it was
  found read `wss.address()` inside a listener, which captured it and hid it.
  The fix is the listener holding the server and `close()` breaking the cycle;
  the same question is worth asking of anything new that sits on the loop.
- **`--rc-check` is what finds a reference nobody took.** `server.listen` had
  been missing one since `createServer` was written: the bind's promise
  releases a server nobody handed it, so the count surviving a bind was the
  poller's alone. Nothing saw it because every example kept a closure that
  captured the server. A program that drops its server before closing it is the
  shape that catches this class.
- **A fast path has to check every flag the slow one did.** The single-frame
  delivery path added for performance did not check RSV1, so it handed a
  compressed frame over without inflating it. It read as "a text message was
  not valid UTF-8" against a real `ws` client.
- **`cargo build` is what repacks the runtime.** Editing a `.c` file and
  running `tsllvm` without rebuilding runs the *old* runtime.
- **A reference cannot use a TypeScript parameter property.** node strips types
  rather than transforming them and refuses one outright, which is what
  `examples/extensions/class_param_props.ts` is about. `Buffer.subarray`
  answers `Buffer<ArrayBufferLike>` and not `Buffer`, which `tsc --strict`
  will tell you about and no engine will.
- **`conformance.sh` only runs `tsc` over `examples/extensions/*.reference.ts`,
  not over the `.ts` beside it.** A `tsc-diverges:` line on an extension is
  documentation rather than something checked, so keep it accurate anyway.
- **A transcript across three sockets is a race.** Which of them reads a
  broadcast first is the engine's business. Record and print at a barrier in a
  fixed order, which is what `bothClosed` in `websocket.ts` already does.
- **The benchmark client is the bottleneck.** One node client process caps both
  tsllvm and bun at exactly the batch size. Spread the thirty-two clients over
  sixteen processes with `CLIENTS_COUNT` and `TOTAL_CLIENTS`, which bun's own
  README describes. And kill leftover servers: a stale one holding port 4001
  makes every row read zero.
- **`ts_promise_take_value` hands over a reference already taken.**
- **A stream's chunking is observable.**
- **`process.nextTick` queued from inside a microtask drain runs after the
  microtask queue in node and before it here.** A pre-existing divergence,
  measured but not fixed.
- **Read the answer, not the documentation.** Every header set and framing here
  was read off node 26 or a real `ws` through a socket, and the two things this
  session found that way were `fetch` sending its five default headers over the
  top of the program's, and `ws` answering 426 where this answered 500.

## The rules that bound this

Commit in logical units with messages that say what changed and why. Do not
push. Do not touch main.
