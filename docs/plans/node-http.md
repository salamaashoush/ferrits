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

`runtime/nodestream.c` holds today's closed-set adapters over the web
streams, `FromSource` for `Readable.from` over a generator, and `TsDuplex`
under zlib. One implementation of each rule means the TypeScript classes and
the C adapters cannot both decide event order. Which one owns it is decided
by measurement at this step, before either is extended. The reference is
`~/Workspace/vendor/node-26.10.0/lib/internal/streams/`: `readable.js` is
60 KB and `writable.js` 33 KB.

## 3. `node:net` and `node:tls`

- `net.Socket` as a `Duplex`: `ref`, `unref`, `setEncoding`, a Unix domain
  `path`, `allowHalfOpen`.
- `tls.createServer` and `secureConnection`, `new TLSSocket(socket)`,
  `requestCert`, `SNICallback`, `minVersion` and `maxVersion`, `session`
  resumption offered, `getCiphers` and the constants.

## 4. `node:http`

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
