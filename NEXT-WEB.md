# The Web platform surface: a WebSocket server, SSE, and what is left of the list

`main` is at `93a3676` and everything below is measured against it. Read
`NEXT-NETWORK.md` first: items 1, 2, 4 and most of 5 of it are done, and what
it says about the traps is still true.

The job is the surface a program written for the web platform expects, taken
from `https://bun.com/docs/runtime/web-apis`, and two servers on top of it: a
WebSocket server a program can actually write, and server-sent events at both
ends.

## Where to read first, in this order

1. `CLAUDE.md`. The repo's own rules, and they win over anything here. The two
   that decide most questions: the API surface is one table in `src/api/` with
   `abi-check` holding it against `src/rt/`, and an unsupported construct is a
   compile error naming it rather than an approximation.
2. `NEXT-NETWORK.md`. The measurements, the traps and what the three frameworks
   stop on. Its item 6 carries the one design question that blocks a general
   `EventEmitter`, and that question blocks `EventTarget` here for the same
   reason.
3. `runtime/ws.c` and the upgrade path in `runtime/http.c`. Item 1 below is
   built on both and neither is obvious from the outside.
4. `runtime/http.c`'s `out_pump`, which is how a response whose body is a
   stream goes out a chunk at a time. Item 2 is that, with a framing.
5. `src/api/event.rs`. Every builtin emitter's events, resolved at compile time
   from a closed set. Item 3's whole question is whether a set is closed.

## What is already built, so it is not re-derived

Measured by grepping `src/api/` for each name on Bun's page, at `93a3676`.

Built: `Blob`, `CryptoKey`, `Headers`, `ReadableStream`, `Request`,
`Response`, `SubtleCrypto` (as `crypto.subtle`), `TextDecoder`, `TextEncoder`,
`TransformStream`, `URL`, `URLSearchParams`, `WebSocket`, `WritableStream`,
`AbortController` and `AbortSignal`, `fetch`, `performance`, `queueMicrotask`,
`setTimeout`, `setInterval` and the clear pair, `structuredClone` excepted.

Not built, and this is the list the work below comes out of: `EventSource`,
`EventTarget`, `Event`, `CustomEvent`, `MessageEvent`, `MessageChannel`,
`MessagePort`, `FormData`, `CompressionStream`, `DecompressionStream`,
`ByteLengthQueuingStrategy`, `CountQueuingStrategy`, `PerformanceEntry`,
`Worker`, `structuredClone`.

## The work, numbered, in value order

### 1. A WebSocket server a program can write

RFC 6455 is built, both ends, and a server is reachable today only through
`http.createServer` plus an `upgrade` listener: the program is handed a
`WebSocket` and does its own routing. That works and `examples/extensions/
websocket.ts` is it. What it is missing is the shape everyone writes, which is
`ws`'s `WebSocketServer`:

```ts
const wss = new WebSocketServer({ port: 8080 });
wss.on("connection", (socket, request) => { ... });
```

Everything under it exists. `tsi_ws_adopt` in `runtime/ws.c` takes a
descriptor, a record layer and the bytes read past the request; `try_upgrade`
in `runtime/http.c` is what calls it. A `WebSocketServer` is an `http.Server`
that owns its own `upgrade` listener, plus two decisions:

- **Which requests it accepts.** `ws` takes a `path` option and a
  `verifyClient` callback. A path is a string compare and is worth having; a
  callback that can reject is a second shape and probably a refusal.
- **`wss.clients`**, a set of the open sockets. That is a `Set<WebSocket>`,
  which this compiler has, and it needs the socket removed when it closes,
  which is the `close` event it already emits.

`wss` over TLS is `https.createServer` with the same listener, and that is
built: `examples/extensions/websocket_tls.ts` is the proof.

Do this first. It is the smallest thing between here and a program somebody
would actually deploy, and none of it is new machinery.

### 2. Server-sent events, both ends

`text/event-stream` is a `ReadableStream<Uint8Array>` with a framing, and both
halves of it are already here.

**The server** is a `Response` whose body is a stream, which
`examples/extensions/http2.ts` now exercises over HTTP/2 and `out_pump` has
done over HTTP/1 since the server was written. What SSE adds is the framing:
`data: `, `event: `, `id: `, `retry: `, a blank line between messages, and a
newline inside a `data` field becoming a second `data: ` line. That is fifty
lines and it belongs in the runtime rather than in a program, because the
alternative is every program writing it slightly differently.

**The client** is `EventSource`, which is `fetch` with `Accept:
text/event-stream`, that same parser run backwards, and a reconnect with the
`retry` the server sent and the `Last-Event-ID` the client saw. Its events are
`open`, `message`, `error` and whatever `event:` names, and **that last one is
the problem**: a named event set is what `src/api/event.rs` needs and
`event: userJoined` is a name the server chooses at run time.

Two ways out and the second is probably right. Either `EventSource` has the
closed set `open`, `message`, `error` and the message carries its `type` as a
field, which is what a program reads anyway; or the program declares the names
it expects in the type, which is the same shape item 6 of `NEXT-NETWORK.md`
wants for a general emitter. Measure a real program before choosing.

Node has no `EventSource` server and its client is behind
`--experimental-eventsource` in some versions, so check what node 26 does
before writing the reference: a conformance example needs an engine that runs
it. Bun has both. If neither can, this is an `examples/extensions/` pair with a
hand-written reference, exactly as `websocket.reference.ts` is.

### 3. `EventTarget`, `Event`, `CustomEvent`, `MessageEvent`

These four are one feature and they are what the Web-standard half of
`WebSocket`, `AbortSignal` and `EventSource` are defined in terms of:
`addEventListener`, `removeEventListener`, `dispatchEvent`.

**Read `NEXT-NETWORK.md`'s item 6 before starting.** The blocker there is the
same one here: a listener that captures the object it is registered on is a
reference from the object to itself, and what handles that for the four builtin
emitters is a terminal state, which a user-made `EventTarget` has not got.
Cycle detection is a compile error this compiler does not have yet. Settle that
before writing any of it; the typing is the easy half.

If it is settled, the typing question is the one item 2 raises: an open set of
event names has no decidable listener signature. Declaring the events in the
type is the shape that works, and `@types/node` has modelled `EventEmitter`
that way since node 20.

### 4. `FormData`, and what it needs first

`formData()` on a message is declared and refused by name, and the reason in
`src/api/http.rs` is the multipart encoder. That is the smaller half. The
larger one is that `FormData.get(name)` answers `string | File`, which is a
union this compiler does not have, so:

- A string-only `FormData` is decidable and covers most form posts, and a
  `Blob` value would be refused where it is appended. That is a named refusal
  and it is honest.
- A general one needs the union, or a `File`-or-string discriminated shape,
  which is a type-system decision rather than a Web API one.

`File` itself is `Blob` plus `name` and `lastModified`, and `Blob` is built as
of `93a3676`, so that part is an afternoon.

### 5. `CompressionStream` and `DecompressionStream`

zlib-ng is vendored and `node:zlib` is built. These two are a `TransformStream`
over it with three format names, `gzip`, `deflate` and `deflate-raw`, and
`TransformStream` is built. This is the shortest item on the list and it is
last only because nothing is waiting on it.

### 6. The rest, each of which is small and none of which is blocking

`structuredClone` is declared `Todo` in `src/api/globals.rs` and is a deep copy
over the shapes this compiler already knows how to walk. `MessageChannel` and
`MessagePort` are a queue between two ends and want the parallelism work in
`ROADMAP.md`'s item 5 to mean anything. `ByteLengthQueuingStrategy` and
`CountQueuingStrategy` are two objects with one method each.
`PerformanceEntry` is the buffer `src/api/perf_hooks.rs` refuses by name.
`Worker` is a thread and is the same item 5.

## The measurements that already exist

Do not re-derive these. `ROADMAP.md` and `runtime/vendor/NOTICE` carry the
methods.

- HTTP/2, 50,000 requests over loopback TLS: tsllvm 100,705 / 219,058 / 238,663
  req/s at depth 1 / 8 / 64; node 86,393 / 143,988 / 182,815; bun 118,413 /
  210,526 / 216,450. Read that table across the engines rather than down one
  column: a run where all three are four to ten per cent low is a busy machine.
- The HTTP/1 server, 32 connections over loopback: tsllvm 602,299 req/s at
  depth 1 against bun's 389,533 and node's 192,351, at 5,044 KiB resident
  against 40,092 and 138,792.
- A hello world is 17,824 bytes under `--release`; a plain HTTP server 167,144;
  a TLS client 1,764,160.
- ngtcp2 v1.13.0 and nghttp3 v1.11.0 both compile clean with this project's
  flags and the vendored BoringSSL has the QUIC API. `NEXT-NETWORK.md` item 3
  has the file counts and the two include paths that are not obvious.

## What was already rejected, and why

- **A general `EventEmitter` as a prerequisite for `http.request`.** Measured
  and wrong: a closed event set is resolved at compile time. Check whether a
  set is closed before reaching for a general emitter; `WebSocket`'s is, and
  `EventSource`'s is not.
- **`Headers.forEach` as "the only helper that walks through a callback".**
  That reason did not survive: it is built, over a snapshot.
- **A `Blob` slice that shares its bytes.** Nothing observable follows from
  which it is, a blob being immutable, and sharing would need the aliasing
  decision `NEXT-IO.md` stage 11 has not made. It copies.
- **Committing the HTTP/3 vendoring on its own.** Seventy-three translation
  units nothing calls is dead weight in every gate that rebuilds the runtime.
  The transport lands with them.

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
no benchmark row worse than it is at `93a3676`. Every new surface carries the
three cases the repo asks of one: one under `examples/conformance/` where all
three engines can run it, one under `examples/extensions/` with a
`.reference.ts` where they cannot, and one under `examples/leaks/` if it
allocates, with `live=` identical at two turn counts.

Judge a run by its exit code. A piped `grep` hides a failure behind grep's.

## The traps, each of which costs an hour

Everything in `NEXT-NETWORK.md`'s and `NEXT-HTTP.md`'s trap sections still
applies. These are the ones this work will hit first.

- **`cargo build` is what repacks the runtime.** Editing a `.c` file and
  running `tsllvm` without rebuilding runs the *old* runtime, and the symptom
  is a hang or an "out of memory" that makes no sense.
- **`ts_promise_take_value` hands over a reference already taken.** Taking a
  second one leaked a watcher per WebSocket connection, and nothing could see
  it except `live=` at two sizes.
- **A block is freed by the size it was allocated by.** Eight-byte size classes
  mean a decoder that allocates a worst case and hands the string what it used
  goes to the wrong class. Under `--rc-check` a block carries the size it was
  asked for, so `rc-test.sh` catches it; a `malloc` buffer that is copied out
  of rather than kept is what `blob_flat` had to become.
- **`server.listen(0, cb)` then `server.on("listening", cb2)` misses `cb2`.**
  `listening` is emitted synchronously from `listen`, so every listener is
  registered first. This costs an hour every time and looks like a hang.
- **A stream's chunking is observable.** Node's `Blob.stream()` yields one
  chunk per part and bun joins them. Anything that answers a stream has to
  decide this on purpose.
- **`process.nextTick` queued from inside a microtask drain runs after the
  microtask queue in node and before it here.** A pre-existing divergence,
  measured but not fixed; keep it out of a conformance example and fix it in
  `pump_once` if something needs it.
- **`conformance.sh` compiles `.reference.ts` files too**, and an engines-only
  file cannot declare `bun-diverges`: the first engine's output becomes the
  baseline, so a declared divergence would compare bun against itself. Make the
  reference's output engine-independent instead.
- **Read the answer, not the documentation.** Every header set, order and
  capitalisation in `runtime/httpc.c` and `runtime/http.c` was read off node 26
  through a raw socket, and three of them were wrong in this repo until they
  were. The same goes for every framing in this brief.

## The rules that bound this

Commit in logical units with messages that say what changed and why. Do not
push. Do not touch main.
