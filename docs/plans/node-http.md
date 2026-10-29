# node's HTTP stack, whole

The objective is `node:http`, `node:https`, `node:http2` and `node:quic` with
node's surface and node's behaviour, along with the modules they stand on:
`node:events`, `node:stream`, `node:net` and `node:tls`. A program written
against node's documentation compiles unchanged and prints what node prints.
The speed of the handler-shaped server (`serve`, `http.serve`, Hono's
`app.fetch`) is kept: it is the fast path, and node's surface is a second
spelling over it wherever the behaviour allows one.

Decided on 2026-10-22:

- **Foundation first.** In node, `IncomingMessage` is a `Readable`,
  `ServerResponse` and `ClientRequest` are `Writable`s, `Http2Stream` is a
  `Duplex`, and every one of them is an `EventEmitter`. `req.pipe(res)`,
  `stream.pipeline(req, gunzip, res)` and every middleware that hands `res`
  to a function taking a `Writable` depend on that, so `events` and `stream`
  come before the HTTP members, not after.
- **Every refusal in this stack is reopened, and node is the bar.** That
  covers the one-write response (`flushHeaders`, and `res.write` reaching the
  wire when node's does), `appendHeader`, `setEncoding` on a message and a
  socket, cleartext `http2.createServer`, `tls.createServer`, `Agent`'s
  `maxSockets` and `keepAlive` with `globalAgent`, `getUnpackedSettings`, the
  general `EventEmitter` and constructible streams. Each design replacing a
  refusal is written into its area document as it lands, and the refusal
  text goes with it.
- **QUIC is held to a node built with QUIC.** Node 26.10's official build has
  no `node:quic`: `require("node:quic")` throws `ERR_UNKNOWN_BUILTIN_MODULE`
  with or without `--experimental-quic`. The oracle is node 26 built from
  source with QUIC enabled, kept beside the other oracles and named in
  `docs/development.md` once it exists. The API is experimental, so a fixture
  pins the oracle's version in its comment.

## How to measure

- `just ledger` per module: `node:events` 0 of 33, `node:stream` 1 of 170,
  `node:net` 29 of 55, `node:tls` 3 of 44, `node:http` 31 of 150,
  `node:https` 4 of 14, `node:http2` 3 of 316 (253 of them `constants`) on
  2026-10-22. The `ledger` group fails once a count moves, so the committed
  JSON moves with each landing.
- `tests/conformance/` against node for behaviour: a program written against
  node's surface alone, raw sockets where the bytes on the wire are the
  question (`tests/extensions/http_server.ts` is that pattern).
- Express 5.2.1 and Fastify 5.12.1 hello-world apps compiled unchanged,
  output against node. Both stopped on one structural error each in
  [http.md](../design/http.md); past those they are the real programs for
  this surface.
- Speed: `benchmarks/todo/soak.sh` read 1.53 microseconds a request on the
  POST route, and the `performance` gate group holds the instruction counts.
  Neither may regress for the handler-shaped server; node's surface is
  measured against node's own numbers.

## 1. `node:events`

`EventEmitter` is TypeScript under `lib/node/events.ts`, a row in
`NODE_SOURCES`, under the rule that a surface which is a data structure
rather than a syscall is a file. A probe on 2026-10-22 showed an untyped
emitter (`(...args: any[]) => void` listeners, `fn.apply(this, args)`)
already compiles and matches node. The typed form is `@types/node`'s:
`class S extends EventEmitter<{ data: [Uint8Array]; end: [] }>`, events as a
map from name to argument tuple.

Landed with the probe:

- `this` as the return type of a generic method resolves to its class. It
  used to be "`this` is a type only inside a class or an interface", because
  a method instance was lowered with no class in scope.
- `f.apply(t, tuple)` spreads the tuple the way `f(...tuple)` does. It used to
  be refused as not an array.
- An object-literal method takes the `this` its contextual signature declares
  (`read(this: Sink)` on an interface), which `tsc`'s
  `getContextualThisParameterType` gives. It used to be typed as the literal.
  This is how `new Readable({ read() { this.push(c) } })` is written.

`tests/conformance/emitter_typed_events.ts` pins all three. Then:

- A method declared `: this` answers the receiver's class when called on a
  subclass, so `new Server().on("x", f).listen(80)` with `on` on the base
  compiles (`this_type_through_subclass.ts`).
- A program's own class named `Server`, `Socket`, `Request` or `Response`
  is what `instanceof` tests; it used to be the builtin of that name, a
  silent `false` (`instanceof_own_class_named_like_builtin.ts`).
- `x instanceof Box` with `Box` generic asks every instantiation
  (`instanceof_generic_class.ts`).
- A generic class's statics are one set, held by one instantiation per
  declaration and reached from the bare name, an import and every other
  instantiation (`generic_class_statics.ts` and its modules twin).

`lib/node/events.ts` is node's `EventEmitter` and the module's functions,
`tests/conformance/events_emitter.ts` and `events_functions.ts` holding them
to node. Writing it found these, each fixed with a fixture of its own:

- `export default Plain;` exported a variable holding the constructor, so
  `instanceof` and generic `new` over a default import failed.
- A generic method's integer `number` was read as a double's bits.
- `any[]` was refused where `unknown[]` is declared.
- `then(undefined, g)` was refused.
- `keyof T & string` was refused, primitives not meeting in `&`.
- `x.constructor` on a class with subclasses threw.
- `process.emitWarning` wrote at the call, not on the next tick.
- A read off `any` answered `undefined` for a class instance's field, an
  error's `message` included; `catch (e: any)` was typed `unknown`.
- `Promise.resolve(literal)` did not take `T` from the wanted type.
- A call through a static field holding a function was not typed.
- A library interface's `[Symbol.dispose]` was keyed differently from a
  literal's.
- `for...of` and `for await` did not walk an iterator written by hand.

Listeners are held per name at the type the name's events carry, a
`Slot<[number, string]>` beside the untyped lists `rawListeners` and
`listeners` answer, so a typed `emit` calls each listener with its own
arguments and allocates nothing (6.6 ns against `runtime/emitter.c`'s 7.0;
[optimisations.md](../design/optimisations.md) has the mechanisms). A name
reached through a wider type, `on(name as string)`, finds the slot made at
another type and walks the untyped lists instead (`events_typed_slots.ts`).
Two more compiler fixes came with it: a private method with type parameters
of its own (`private_generic_method.ts`), and `includes` over functions by
the identity `===` reads (`includes_function_identity.ts`).

A lone listener is held as itself, a name whose listeners are all gone keeps
its slot for the next `on` (until the empty ones are as many as the rest), and
a `once` is the listener itself with a token beside it, taken off by the emit
that fires it rather than by a wrapper closure that would have held itself;
`rawListeners` makes node's wrapper for one only when asked. An emitter with
no event map gets its slot types from the program's own call sites: `on` is
generic over the listener it is handed and `emit` over what it passes, so a
plain `EventEmitter` with `on("data", (n: number) => ...)` and
`emit("data", i)` is held and called at `(n: number) => void`. A name reached
at two types says so once (`SlotBase.mixed`) and is called through `Fn`.
scriptc infers the same thing program-wide and refuses what disagrees; here
nothing is refused.

Measured on 2026-10-23 against scriptc 0.4.2, node 26.10 and bun 1.4.2, in ns
an operation, a plain `EventEmitter` with annotated listeners (the program
scriptc compiles): one listener 6.8 (scriptc 13.2, node 5.9, bun 10.6),
three 9.0 (20.8, 13.4, 11.8), two arguments 7.0 (14.2, 6.1, 6.7), `on` +
`emit` + `off` 33 (64, 41, 22) and `once` + `emit` 31 (67, 57, 35). Removing
a `once` by the listener it wraps took off the last registration of that
listener, a different one where the same function was added twice; it is
taken off by its own token now (`events_churn_order.ts`).

Two divergences found there are not fixed yet. A typed emitter is not
assignable to `EventEmitter`, which is another instantiation, so `events.once`
and `events.on` refuse one. And `f.apply(t, args)` on a closure whose type has
no `this` drops `t`, so a `function (this: E)` listener sees `undefined`
where node hands it the emitter.

Left from it, outside this area and noted for after: `using` and a
`[Symbol.dispose]()` call over a structural type rather than a class;
reading a well-known-symbol method as a value (`typeof d[Symbol.dispose]`);
and a class being assignable where `AsyncIterableIterator<T>` is declared,
which is lowered as the builtin async generator, so `events.on` answers its
own iterator class. `EventEmitterAsyncResource` and the `EventTarget` halves
of `once`, `on` and `getEventListeners` are not built.

Next:

- **The builtin emitters are `EventEmitter`s.** `net.Socket`, `http.Server`
  and the others keep their closed event tables in
  `crates/tsllvm/src/api/event.rs` for speed, and are still assignable to
  `EventEmitter`, `instanceof EventEmitter`, and reachable through `emit`,
  `listenerCount`, `eventNames` and `rawListeners`. How a table row and a
  general listener list meet is the design question of this step.
- The module's whole surface: `once` and `on` as promise and async iterator,
  `errorMonitor`, `captureRejections`, `setMaxListeners` and the
  `MaxListenersExceededWarning`, `getEventListeners`, `addAbortListener`,
  `EventEmitterAsyncResource`, and the module called as the class.

## 2. `node:stream`

`Readable`, `Writable`, `Duplex`, `Transform` and `PassThrough` as classes a
program constructs and extends, with node's buffering, `highWaterMark`,
object mode, backpressure and event order, plus `pipeline`, `finished`,
`compose`, `addAbortSignal`, `Readable.toWeb` and `fromWeb`, and
`stream/promises`. Node's `lib/internal/streams/` is the reference, read from
a clone of node at the pinned version; its event order is the behaviour.

`runtime/nodestream.c` held the closed-set adapters over the web streams,
`FromSource` for `Readable.from` over a generator, and `TsDuplex` under zlib.
One implementation of each rule means the TypeScript classes and the C
adapters cannot both decide event order, so one had to own it; the file and
`Ty::Readable` / `Ty::Writable` are gone now that every stream below has moved.

Decided on 2026-10-24, by measurement: **the classes are TypeScript and the
C runtime keeps the I/O.** A port of the flowing-mode core of node's
`readable.js` onto `lib/node/events.ts` delivered a chunk in 21 to 23 ns and
about 670 instructions, against 34 ns and about 1 090 for today's C adapter
(`Readable.from` into `on("data")`, 1 000 chunks a stream); node runs the
same TypeScript in 22 ns and its own `Readable.from` in 45, bun in 41. So
`node:stream` is `lib/node/stream.ts`, ported from
`~/Workspace/vendor/node-26.12.1/lib/internal/streams/` with its event order,
and every builtin that node makes a stream or an emitter becomes a class
over it: the C side keeps sockets, files, parsing, TLS and compression, and
calls into the class where node's own C++ calls into its JavaScript. The
handler-shaped `serve` stays as it is.

In order, each step retiring what it replaces so no type has two owners:

- `lib/node/stream.ts`: `Stream` with legacy `pipe`, `Readable`, `Writable`,
  `Duplex`, `Transform`, `PassThrough`, `destroy`, `finished`, `pipeline`,
  `compose`, `addAbortSignal`, `Readable.from`, the operators,
  `duplexPair`, the default high-water marks, and `node:stream/promises`.
  The `iter/` streams node 26 added behind a flag are not part of it.
- The streams the runtime makes, as subclasses over C primitives:
  `fs.ReadStream` and `fs.WriteStream` over `tsllvm:internal/fd`, zlib's
  `Transform`s over the `ZlibHandle` engine, child process stdio as a
  `Socket` over `runtime/stream_wrap.c`, and `Readable.toWeb` / `fromWeb`.
  Done; `net.Socket` onto the same handle is what is left.

Decided on 2026-10-27, after reading how node 26.12.1, bun and Deno build
the same modules and how other ahead-of-time compilers reach their runtime:
**node's own structure, over the table as the binding.**

- In node, bun and Deno alike the module is script over a native binding
  (`lib/fs.js` over `internalBinding('fs')`, bun's `src/js/node/fs.ts` over
  `$bindgen`, Deno's polyfills over ops), the stream classes are node's own
  code, and native code never constructs a script instance: the class makes
  itself and attaches its handle (`handle[owner_symbol] = this`). So
  `node:fs`, `node:zlib` and `node:child_process` become files under
  `lib/node/`, the members they do not change passing through with
  `export *` from their table, which moves to a `tsllvm:internal/<x>`
  specifier the loader resolves only for a file under the embedded `lib/`
  root. That is this compiler's `internalBinding`.
- The crossing is already free. An `Rt` row is a direct call and the runtime
  is bitcode LTO'd into the program under `--release`, so
  `buf.readUInt32LE` in a loop inlines to its load: 0.45 ns a call against
  0.52 for a C call that is not inlined. A closure called from C costs about
  0.6 ns (a typed array sorted with a comparator, 3.6 ns a comparison
  against 3.0 without one; node 9.75). Node's shared-memory results
  (`streamBaseState`, zlib's `_writeState`) exist because V8 and C++ cannot
  share a struct; here a handle's field read through an `Rt` accessor is one
  load, so there is no second array.
- A handle is an opaque builtin type holding the C state, given its typed
  callbacks once when it is made, as node's `onread`, `onexit` and zlib's
  `processCallback` are, never a closure per operation.
- `fs.ReadStream` and `WriteStream` are node's `internal/fs/streams.js`,
  reading through `fs.read` once a chunk as all three runtimes do.
- zlib is node's `ZlibBase` and its subclasses over one engine handle a
  stream, `write(flush, in, inOff, inLen, out, outOff, outLen)`, run on the
  calling thread with `processCallback` deferred by `process.nextTick`,
  which is Deno's answer to node's thread pool. A pool comes only if a
  measurement asks for one.
- `ChildProcess` is node's class over a `Process` handle, and its stdio is
  node's shape: a stream-base `Duplex` over a pipe handle, fed by `onread`
  as `stream_base_commons.js` is. That core is what `net.Socket` is built
  on next, so the child's streams become sockets without a second class.
- `net.Socket` as a `Duplex` and `net.Server` as an `EventEmitter`, then
  `http.IncomingMessage`, `ServerResponse`, `ClientRequest` and the servers,
  then child processes and the rest of `crates/tsllvm/src/api/event.rs`'s
  tables.

Decided on 2026-10-27: **one implementation of streams and sockets, and the
compiled TypeScript is what has to be as fast as C.** This supersedes "the
handler-shaped `serve` stays as it is" and the closed event tables kept for
speed.
`net.Socket` over a TCP handle is the only socket; the HTTP server and
client, TLS, HTTP/2 and `serve` are built on it, and `runtime/http.c`'s own
connection handling goes once they are. Where the TypeScript path is slower
than a C loop over the same handle, the fix is in the compiler, never a
second path beside it.

Where it stands, measured the same day on an M-series Mac (ns a chunk,
5,000,000 chunks of 64 bytes, while a gate ran, so read the ratios):

- `Readable<Buffer>` flowing, `push` into one `data` listener: 40 (node 13,
  bun 9). An untyped `Readable` is 230: `any` chunks box, 13 allocations a
  push against 1.
- `Writable.write` with a callback that calls back at once: 33 (node 14,
  bun 21).
- A typed `emit` with one listener: 6 (node 8, bun 1.3).

`sample` and `xctrace` hang on this machine, so the profile came from a
sampler linked into the program: `SIGPROF`, the pc and return address, and
`nm` to symbolise. It puts the typed `push` at: the two `readableAddChunk`
bodies 44%, `emit` 17%, `drop.Sum` 14% (counting the `Buffer | string |
undefined` local the chunk is held in), and the string hash and compare of
the event name's `Map` lookup 10%. Each of those is a compiler mechanism
rather than a stream.

- a local that only aliases a borrowed parameter takes no count;
- a literal event name is hashed once, not on every lookup;
- a rest tuple that `apply` spreads and nothing keeps is not allocated;
- an `any` chunk on a path the call sites only ever hand a `Buffer` is held
  as a `Buffer`.

Landed since: module `const` flags fold into the tests that read them, and
the emitter remembers the name it looked up last. A sum compare tests the
word inline, and a tagged literal or pointer is the object it tags. A local
that borrows on one path and owns on another carries a drop flag, and a
copy that is only read borrows its source. A typed `push` is 2.13 G instructions
for the loop where it was 2.82, and a typed `emit` 2.7 ns. Left: the rest
tuple, the counted slot an emit reads back, and `any` chunks.

The order was those four against the three loops above, until `push` and
`write` are at a C loop's cost, then the TCP handle and `lib/node/net.ts`,
then HTTP on it. The handle and `net.ts` landed first (section 3); HTTP on it
is next, holding `benchmarks/todo/soak.sh` and the `performance` group's
instructions where they are, with the per-chunk costs measured there.

## 3. `node:net` and `node:tls`

Landed on 2026-10-29, ahead of the stream-speed items above because the rest
of the stack waits on it: `lib/node/net.ts` is node's `net.js` and
`stream_base_commons.js` over `runtime/stream_wrap.c`, which grew `tcp_wrap`
and `pipe_wrap`'s socket half (bind, listen and accept, connect, names,
options, type of service, `ref`, an RST, and `close` run in the loop's close
phase). Unix domain sockets, `allowHalfOpen`, `setEncoding`, `unref`,
`pauseOnConnect` and `maxConnections` with `drop` are held to node by
`net_socket_options.ts` and `net_unix_socket.ts`, `autoSelectFamily`'s race
over several addresses by `net_auto_select_family.ts`, and `signal` by
`net_abort_signal.ts`; `fd` is ported and not yet held by a fixture. Child
stdio is the same class.
The C event server and client and `Ty::NetServer` are deleted; `net.c`'s
event half is only `req.socket` now. The ledger reads `node:net` 46 of 55.

Found on the way and fixed, each with a fixture: `??` and `||` typed their
right by the left alone (`coalesce_wider_context.ts`); a default import of a
`lib/node/` module and `NodeJS.ErrnoException` from node's declarations were
not read as node's builtins are (`net_write_before_connect.ts`,
`errno_exception_callback.ts`); `new ns.Class()` found a table surface of the
same dotted name first; a builtin member imported and exported again was a
variable (`net_is_ip_values.ts`); the nested waits each spelled liveness out
and two lost the close queue, and a pump that ran only ticks slept on a
settled promise (`await_listening.ts`); stream handles were never woken on
wasip2, being routed only where `child_process` exists; and `stream_wrap.c`
did not compile on Linux at all (`msg_iovlen`). After it: a stream handle
held the loop while open rather than while active as libuv's does, close
callbacks ran ahead of the poll rather than after it, and a socket's signal
went through a tick where `Duplex`'s is synchronous (`net_abort_signal.ts`).

Measured the same day on the Linux workstation, `benchmarks/net/run.sh`:
tsllvm 263 ms, bun 437, node 377. The C event socket ran it in 224 on the same
machine, with 193 million user instructions against 543: the difference is
node's per-chunk stream bookkeeping (`afterWrite` and `maybeReadMore` ticks, a
task and a closure each, `Readable.read`), which is the list above.

Left:

- `BlockList`, `SocketAddress` and node 26's `BoundSocket`;
  `Server[Symbol.asyncDispose]` read as a value.
- `tls.createServer` and `secureConnection`, `new TLSSocket(socket)`,
  `requestCert`, `SNICallback`, `minVersion` and `maxVersion`, `session`
  resumption offered, `getCiphers` and the constants.

## 4. `node:http`

The design, from reading node 26.10's `_http_common.js`, `_http_server.js`
and `_http_incoming.js` against what `runtime/http.c` already does:

- **The parser is a handle, as node's `HTTPParser` is.** `runtime/http.c`
  parses with picohttpparser, re-run over the bytes held for a head and
  `phr_decode_chunked` for a body, which is incremental already. A
  `tsllvm:internal/http_parser` handle carries that: `initialize(kind,
  maxHeaderSize)`, `execute(bytes)` answering what it consumed or node's
  `HPE_*` code, `finish`, `pause` and `resume`, and four callbacks given once,
  node's `kOnHeadersComplete(versionMajor, versionMinor, headers, method, url,
  statusCode, statusMessage, upgrade, shouldKeepAlive)` (its answer saying
  whether a body follows, as node's does for `HEAD`), `kOnBody(bytes)`,
  `kOnMessageComplete()` and `kOnExecute`.
- **`consume` is node's fast path, and is the one here.** node's server hands
  the socket's handle to the parser (`parser.consume(socket._handle)`) so
  reads go into the parser in C++ and never through the `Readable`. The
  stream handle takes a parser the same way: its reads feed `execute` in C,
  and TypeScript hears a request at `kOnHeadersComplete` and a body chunk at
  `kOnBody`. That is what keeps a request off the per-chunk stream path
  measured in section 3, and it is node's structure rather than a second one.
- **The modules are node's files.** `lib/node/http.ts` with
  `lib/node/internal/http/` holding `common.ts`, `incoming.ts`,
  `outgoing.ts`, `server.ts`, `client.ts` and `agent.ts`, ported from
  `_http_*.js` function for function: `IncomingMessage` a `Readable`,
  `OutgoingMessage` a `Stream` with node's corked head-then-body writes,
  `ServerResponse` and `ClientRequest` over it, `Server` a `net.Server`
  subclass, and `Agent` with its free-socket pool.
- **What it retires.** `Ty::HttpServer`, `IncomingMessage`,
  `ServerResponse`, `ClientRequest` and `Ty::NetSocket`, their rows in
  `crates/tsllvm/src/api/http.rs` and `event.rs`, `build/lower/http.rs`, the
  `TsWatch` view in `net.c`, and `http.c`'s connection handling and
  `httpc.c`'s `http.request` half. `serve` and `fetch` move onto the same
  socket and parser after, so the handler-shaped server is built on what
  node's is.
- **The bar.** Every `tests/conformance/http_*` and `tests/extensions/http_*`
  fixture against node, Express 5.2.1 and Fastify 5.12.1 compiled unchanged,
  and `benchmarks/todo/soak.sh` and the `performance` group no worse than
  today's C server.

The members, unchanged from the decision of 2026-10-22:

- `IncomingMessage` a `Readable`, and `ServerResponse`, `ClientRequest` and
  `OutgoingMessage` `Writable`s, so `pipe` and `pipeline` work on them.
- The response reaches the wire when node's does: the head at `writeHead`,
  `flushHeaders` or the first `write`, and each `write`'s chunk as it is
  written. The one-write path stays for a response whose `end` is its only
  write, which is the case the soak benchmark measures.
- `appendHeader`, `setHeaders`, `getRawHeaderNames`, trailers,
  `writeContinue`, `writeEarlyHints`, `writeProcessing` and
  `writeInformation`.
- `Agent` with `maxSockets`, `maxFreeSockets`, `keepAlive`, `timeout` and
  `scheduling`, `globalAgent`, and `createConnection`, `getName`,
  `onSocket`, `removeSocket` and `createSocket`.
- `STATUS_CODES`, `METHODS`, `maxHeaderSize`, `validateHeaderName`,
  `validateHeaderValue` and `setMaxIdleHTTPParsers`.

## 5. `node:https`

`Agent` and `globalAgent` over TLS, with `createServer`'s whole TLS option
set from step 3.

## 6. `node:http2`

- The event-shaped server and client: `createSecureServer`, cleartext
  `createServer` with h2c (prior knowledge and the `Upgrade` path), and
  `connect`. `Http2Session` and `ServerHttp2Session` with `settings`,
  `ping`, `goaway` and `altsvc`; `Http2Stream` as a `Duplex` with
  `respond`, `respondWithFile`, `respondWithFD`, `pushStream` and
  `additionalHeaders`.
- The compatibility API, `Http2ServerRequest` and `Http2ServerResponse`.
- `constants`, `sensitiveHeaders`, `performServerHandshake`, and
  `getUnpackedSettings`, whose key order is the payload's order (measured: id
  5 before id 1 answers `["maxFrameSize", "headerTableSize"]`). The
  representation has to carry insertion order, which a fixed layout does not.

## 7. `node:quic` and HTTP/3

Before vendoring, say what each step costs and wait, as
`docs/development.md` asks.

- Build the oracle: node 26.10.0 from source with
  `./configure --experimental-quic` (`configure_quic` in its
  `configure.py`; it is off without SSL). The clone is
  `~/Workspace/vendor/node-26.10.0`, shallow at the tag. Its surface is
  `lib/internal/quic/quic.js`, 186 KB.
- Vendor ngtcp2 1.25.0 and nghttp3 1.18.0, the versions node pins under
  `deps/ngtcp2/` (both MIT), and use ngtcp2's BoringSSL crypto backend, which
  keeps one TLS library in the runtime.
- Add the poller's UDP path: one descriptor demultiplexed by QUIC connection
  id, which is the opposite of `runtime/net.c`'s descriptor per peer
  ([network.md](../design/network.md)).
- Build `node:quic`'s surface as the oracle answers it, then HTTP/3 on
  nghttp3.
