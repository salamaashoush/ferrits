# Finish the network stack: HTTP/3, node's streams, and the last of three frameworks

Items 1, 2, 4 and most of 5 below are done and the measurements are redone.
What is left is HTTP/3, the general `EventEmitter` over a class a program
wrote, and the type-system frontier that Hono's source now reaches.
`node:stream`'s own classes are built and did not need the emitter, which is
what section 6 now says rather than the opposite. The rest of this file is the
original brief with what changed marked, because the decisions and the traps in
it are still the ones this work hits.

**Where the three frameworks stop now**, at hono 4.13.5, express 5.2.1 and
fastify 5.12.1, one four-line program each:

- **Express**: one error, a computed `require` in `lib/view.js`, which is what
  CommonJS conditional loading looks like and is refused by name.
- **Fastify**: one error, a genuine import cycle between
  `@fastify/ajv-compiler`'s `index.js` and `standalone.js`. Node runs that with
  partial exports; there is no order here that runs each module once.
- **Hono**: still its shipped `dist/*.js`, which is unannotated JavaScript. Its
  *source* now compiles as far as the type system's own frontier: twenty errors
  of eight kinds, all of them already in `ROADMAP.md`'s "Not implemented" list.

So the two that were three modules and four modules away are each one
structural refusal away, and neither of those two is a network problem.

## Where to read first, in this order

1. `CLAUDE.md`. The repo's own rules, and they win over anything here. The two
   that decide most questions: the API surface is one table in `crates/tsllvm/src/api/` with
   `abi-check` holding it against `crates/tsllvm/src/rt/`, and an unsupported construct is a
   compile error naming it rather than an approximation.
2. `NEXT-HTTP.md`. Sections 3a and 4 are the current ones. 3a is what the three
   frameworks actually stop on, measured rather than predicted; 4 is what the
   client came to and the four decisions behind it. The traps at the bottom are
   the ones this work will hit again.
3. `NEXT-IO.md`. The socket layer, the poller and the readiness contract. Stage
   4 is the watcher and its lifetime, stage 5 the HTTP server. HTTP/3 needs a
   UDP path through the same poller.
4. `ROADMAP.md`, "The crypto and protocol decisions". What BoringSSL is already
   used for, and the rule about one entry point per algorithm family rather than
   a dispatcher. That section replaced `NEXT-CRYPTO.md`, whose list is now the
   `Lower::Refused` lines in `crates/tsllvm/src/api/`.
5. `runtime/vendor/NOTICE`. Every vendored library, why it rather than the
   alternatives, and the measurement behind each. Read this before proposing a
   sixth.
6. `runtime/http.c`, `runtime/httpc.c`, `runtime/net.c`, `runtime/http2.c`.
   The four files this work touches most.

## The work, numbered, in value order

### 1. The four modules Express and Fastify stop on -- **built**

All six are built: `node:querystring`, `node:string_decoder`, `node:perf_hooks`
with its `performance` global, `node:tty`, `node:async_hooks` and
`node:diagnostics_channel`. `ROADMAP.md` carries what each came to and what is
refused by name in it. What the measurement below said would happen did: every
module that resolved uncovered the next thing, and what it uncovered in the end
was not a module at all.

The largest return for the least work, because it is the only item between here
and two of the three frameworks loading at all. Measured by compiling a
four-line program against each at hono 4.13.5, express 5.2.1, fastify 5.12.1:

- **Fastify** wants exactly three: `node:async_hooks`,
  `node:diagnostics_channel`, `node:perf_hooks`. Nothing else, so far.
- **Express** wants `node:querystring`, `string_decoder`, `tty` and
  `node:async_hooks`, plus a computed `require` it cannot resolve ahead of
  time, which is what CommonJS conditional loading looks like.

`querystring` and `string_decoder` are ordinary code and are the two worth
building properly: `querystring` is `parse`, `stringify`, `escape`, `unescape`
over the same percent-decoding `runtime/encoding.c` already has, and
`string_decoder` is a `StringDecoder` that holds a partial multi-byte sequence
between chunks, which `runtime/text.c`'s UTF-8 machinery already knows how to
do.

`perf_hooks` is `performance.now()` and `performance.timeOrigin` over the clock
`ts_hrtime_ns` already reads. `tty` is `isatty` and a `WriteStream` shape;
`process.stdout` already knows whether it is a terminal.

`async_hooks` and `diagnostics_channel` are the two that need thought.
`AsyncLocalStorage` is what a framework actually uses, and it is a value that
follows a task across an `await`. This runtime has tasks (`runtime/async.c`,
`TsTask`), so a store is a slot on the task and a `run(store, fn)` that sets and
restores it. Do not build the full `async_hooks` hook surface: build
`AsyncLocalStorage` and refuse the rest by name. `diagnostics_channel` is a
named publish/subscribe that nothing here needs to be fast; a map from name to a
listener list is the whole of it.

**Measure after each one.** The list above is what stops them *first*. Every
module that resolves uncovers the next thing, so recompile the four-line
program after each and let it name what is next rather than guessing.

### 2. WebSockets -- **built**

Both ends, RFC 6455, in `runtime/ws.c`, with the upgrade path in
`runtime/http.c` and `tsi_watch_adopt` in `runtime/net.c`. `wss` works because
a socket under TLS reads and writes through the table it already holds;
`https.createServer` is what makes a `wss` *server* reachable and is item 5's
first entry.

Two things it turned up that the section below did not predict. The end that
*started* the close handshake is the end that closes the connection while the
other waits, which is what puts the two `close` events in node's order.
And `ts_promise_take_value` hands over a reference already taken, so the
connect took one too many and leaked a watcher per connection: nothing could
see it except `live=` at two sizes.

`node:http`'s `upgrade` event, `ws`-shaped `WebSocket`, and the Web-standard
`WebSocket` global that node 22+ has. Nothing needs vendoring: the handshake is
one SHA-1 and a base64, both in BoringSSL and already reachable
(`runtime/crypto.c` has `EVP_sha1`), and RFC 6455 framing is a two-byte header,
a length in one of three widths, and a four-byte mask.

What it does need, in the order it blocks:

- **An upgrade path in `runtime/http.c`.** The server has none: `grep -ci
  upgrade runtime/http.c` answers 1, and that one is a header name. A request
  carrying `Upgrade: websocket` has to stop being an HTTP request and hand its
  descriptor and its unread bytes to something else, which is a shape the
  connection state machine does not have yet. Read `serve_one` and
  `body_finished` before designing it.
- **A `WebSocket` builtin type** with a closed event set: `open`, `message`,
  `close`, `error`. `crates/tsllvm/src/api/event.rs` is that mechanism and it needs no general
  `EventEmitter`, which is the same thing `http.ClientRequest` proved at
  `2e093cf`.
- **The client half**, which is `httpc.c`'s connection with the upgrade
  response accepted instead of a body read.

Frame masking is required from a client and forbidden from a server, and a
server that accepts an unmasked frame is a protocol violation rather than a
leniency. Continuation frames and a control frame interleaved with a fragmented
message are the two the naive implementation gets wrong.

### 3. HTTP/3 -- **not started; here is the vendoring, measured**

Nothing below has changed. What is added is the answer to the first question it
raises, so the next session does not spend its afternoon on it: **the vendoring
works, and the TLS backend it needs is already here.**

Measured at ngtcp2 v1.13.0, nghttp3 v1.11.0 and sfparse at its tip, compiled
with this project's C standard and its base flags, `-std=c23` with the feature
macros and `-O2`:

- ngtcp2's `lib/`: 41 `.c` files, all of them compile, no failures.
- nghttp3's `lib/`: 30 `.c` files, plus `sfparse`, which is a submodule rather
  than part of the tree and is 1 more. All compile, no failures.
- ngtcp2's `crypto/shared.c` and `crypto/boringssl/boringssl.c`: both compile
  against the BoringSSL that is already vendored here.
- Every one of the three is MIT, with no linking condition, which is the same
  licence argument nghttp2 already passed.

**The vendored BoringSSL has the QUIC API.** `SSL_CTX_set_quic_method`,
`SSL_provide_quic_data`, `SSL_set_quic_transport_params`,
`SSL_get_peer_quic_transport_params`, `SSL_process_quic_post_handshake` and
`ssl_encryption_level_t` are all in `runtime/vendor/boringssl/include/openssl/ssl.h`,
so this adds no third TLS stack and no second copy of the one that is here.

What a `config.h` has to answer, which is the whole of what the two `lib/`
trees read and is written down rather than generated, exactly as nghttp2's is:
`HAVE_ARPA_INET_H`, `HAVE_NETINET_IN_H`, `HAVE_UNISTD_H`, `HAVE_ENDIAN_H`,
`HAVE_BYTESWAP_H`, `HAVE_DECL_BE64TOH` and `HAVE_DECL_BSWAP_64`. Each library
also wants its `version.h`, which its `.in` file generates with two
substitutions. Both need `-DNGTCP2_STATICLIB` and `-DNGHTTP3_STATICLIB`.

Two include paths are not obvious and cost a build each: `crypto/boringssl/`
needs `crypto/` and `lib/` on the line as well as `crypto/includes`, and
nghttp3's `lib/sfparse` is a git submodule, so a plain `--depth 1` clone of
nghttp3 does not have it and `nghttp3_http.c` will not compile.

The vendoring was deliberately not committed. Seventy-three translation units
that nothing calls is dead weight in the tree and in every gate that rebuilds
the runtime under a new flag set, and there is no observable behaviour to hold
it to until the transport under it exists. Land the two together.

**What is actually left after that**, which is all of it:

The largest single item and the one to do last of the three. It is QUIC, which
is its own transport rather than a framing over a socket that is already there.

The libraries are ngtcp2 for QUIC and nghttp3 for the HTTP layer, which is the
pairing node itself uses. Both are the same shape as nghttp2, which is why that
one worked here: a byte-in, byte-out state machine with no I/O and no event loop
of its own. ngtcp2 needs a TLS backend and **has a BoringSSL one**, which is
already vendored, so this does not add a third TLS stack.

What is genuinely new is the UDP path. `runtime/dgram.c` already opens and polls
`SOCK_DGRAM`, so the descriptor half exists; what does not is a connection
demultiplexed by QUIC connection ID over one socket rather than one descriptor
per peer, which is the opposite of every assumption in `runtime/net.c`.

Node's own is experimental and behind a flag. Matching an experimental surface
exactly is not worth it: build the transport, expose what `node:http3` and
`node:quic` name today, and write down in `ROADMAP.md` which parts of node's
flagged API are refused.

### 4. The typing gap that stops Hono -- **measured, and it was neither**

Option 1 was the right first move and the answer is in. Hono's source compiled
down to one kind of error, twenty times: a union of numeric literal types, all
in `src/utils/http-status.ts`. Those are built now, and what the library moves
on to is the type system's own frontier: `any`, `keyof` over something that is
not a union, a mapped type whose keys are not strings, and an interface named
across a file boundary.

So it is not a resolution rule and it is not inference over unannotated
JavaScript. Two other things had to be fixed on the way and both were wrong
refusals rather than missing features: a cycle that closes through `import
type` has no order to violate, and a type that resolves into itself overflowed
the stack instead of being refused by name.

The original three ways out follow, for the record.

Hono stops on its own shipped JavaScript, not on any member. Its npm package is
`dist/*.js` with declarations in a **parallel tree** at `dist/types/*.d.ts`.
TypeScript's own per-file resolution takes a relative `./http-exception.js` to
`dist/http-exception.d.ts`, which is not there, so `pair_types` in
`crates/tsllvm/src/loader.rs` correctly finds nothing and every field and parameter is
unannotated. tsc never notices because it never compiles `dist/*.js` at all.

Measured errors on a four-line Hono program: eight unannotated parameters,
eight unannotated fields, a private `#` field, an empty array literal with no
type, and three computed method names.

Three ways out, and the first is what the person asking for this suggested:

1. **Compile Hono's TypeScript source.** The npm package does not ship it, so
   this means the GitHub repo. It is the cleanest answer for Hono and it is
   also the honest test of this compiler: `src/*.ts` with real annotations is
   what the front end is for. Try this first and see how far it gets, because
   the answer tells you whether the remaining work is a resolution rule or a
   type checker.
2. **A resolution rule for a parallel declaration tree.** Map `dist/x.js` to
   `dist/types/x.d.ts` when the package's `exports` `types` condition points
   into a sibling directory. It is not TypeScript's algorithm and it would be
   this compiler's own, so it needs to be written down as one.
3. **Infer types for unannotated JavaScript.** The largest, and the one that
   would make every JS package reachable rather than one.

The private `#` field and the computed method names are separate and are
refusals today. Both are real constructs Hono uses; decide each on its own.

Express's shape is different again: plain JS with declarations in a separate
`@types/express` package. Fastify's is the good case, `.d.ts` co-located beside
each `.js`, which is why its list is only three modules.

### 5. The remaining declared-and-not-built members -- **partly built**

Built since: `https.createServer`, `url.fileURLToPath`, `url.pathToFileURL`,
`Headers.forEach`, and `String(url)` beside them. The rest of the list below is
unchanged and the reasons written beside each are still true.

Countable, and each names itself when a program reaches it. `grep -rn
'Lower::Todo' crates/tsllvm/src/api/` is the list; these are the network ones:

- `http`: `setEncoding`, `appendHeader`, `flushHeaders`, `blob`, `formData`,
  `Headers.forEach`
- `https`: `createServer`, `globalAgent`
- `http2`: `createServer`, `createSecureServer`, and the three settings helpers
- `tls`: `createServer`, `checkServerIdentity`, `createSecurePair`,
  `getPeerCertificate`, `renegotiate`, `options`
- `dns`: `resolveCaa`, `resolveNaptr`, `lookupService`
- `stream`: `values`, `WritableStreamDefaultController.signal` (`pipeline` is built)
- `events`: the whole general `EventEmitter`
- `url`: `fileURLToPath`, `pathToFileURL`

Several are refused for a reason that is written beside them and is still true.
`appendHeader` makes `getHeader` answer `string | string[]`, which is a union
this compiler does not have. `setEncoding` makes a chunk `string | Buffer`, the
same union. `blob` and `formData` need a `Blob` and a `FormData`. Read the
comment before deciding a member is merely missing.

`https.createServer` and node's event-shaped `http2` server are the two here
that are plain work rather than a type problem.

### 6. The general `EventEmitter`, which the stream classes did not need

`Readable` and `Writable` are **built**, and they were built without one. This
section used to say the general emitter blocked them; it did not. Their event
sets are *closed*, `data`, `end`, `error`, `close`, `drain` and `finish`, which
is the case `crates/tsllvm/src/api/event.rs` resolves at compile time by naming a helper per
event, and `runtime/nodestream.c` is the adapter over the web streams that
`node:https` is over `http.serve`. `http.ClientRequest` at `2e093cf` showed the
same thing first.

What is left is an emitter over a *user* class, and that one is still a design
question rather than an effort one. **Read this before starting it.**
`socket.on("data", c => socket.write(c))` is a reference from the object to
itself, and what handles it for the builtin emitters is the terminal state:
`runtime/emitter.c`'s lists are released when the socket closes rather than
when its count falls. A user class has no terminal state, so the same shape is
a cycle nothing breaks, and cycle detection is a compile error this compiler
does not have yet. Settle that before the typing half, which is the easy half:
what an open set of names needs is the events declared in the type, which is
how `@types/node` has modelled it since node 20,
`class S extends EventEmitter<{ data: [Uint8Array]; close: [] }>`.

## The measurements that already exist

Do not re-derive these. They are in `runtime/vendor/NOTICE`, `ROADMAP.md`'s
"The crypto and protocol decisions" and `NEXT-HTTP.md` with their methods.

- HTTP/2, 50,000 requests over loopback TLS, one client against three servers:
  tsllvm 100,705 / 219,058 / 238,663 req/s at depth 1 / 8 / 64; node 86,393 /
  143,988 / 182,815; bun 118,413 / 210,526 / 216,450. **bun is 18% ahead at
  depth 1** and behind once anything is multiplexed. That gap is per-request
  latency, not throughput, and is a real lead nobody has followed.
- `net` echo 201 against bun 383 and node 397; `dgram` pingpong 278 against 533
  and 547; `dns` resolve 14 against 42 and 62. Medians, lower better.
- zlib-ng against zlib on 290 KB of prose: 93.8 MB/s deflating at level 6
  against node's 54.8, 864 MB/s inflating against 629, at a ratio 1% larger.
- Two million 64-byte digests through `createHash(a).update(b).digest()`:
  153 ms against node's 713, because the chain reduces to `EVP_Digest`.
- A hello world is 17,824 bytes under `--release`. A plain HTTP server is
  167,144. A TLS client is 1,764,160.
- nghttp2 is 151,976 bytes linked, twenty-six plain C files.

## What was already rejected, and why

- **wolfSSL**, on its licence, before any performance number: GPLv3 with no
  linking exception, and this compiler links its runtime into user output.
  `NEXT-TLS.md` section 1.
- **mbedTLS**, 4.3x behind on hashing and 46x on AES-GCM. **libsodium**, no
  SHA-NI and no TLS. **OpenSSL**, 3.3x slower on small digests and 6.8 MB
  static. `runtime/vendor/NOTICE`.
- **zlib**, on the measurement above. **zlib-ng's vector build**, another 1.8x
  inflating for twenty translation units, a CPU feature table and a flag set
  per file.
- **Writing HTTP/2 rather than vendoring nghttp2.** MIT, no linking condition,
  and node ships the same 1.70.0. The same argument is why ngtcp2 and nghttp3
  are the answer for HTTP/3 rather than writing QUIC.
- **libh2o**, which would bring both protocols and its own event loop, the one
  thing this design is arranged to avoid.
- **A general `EventEmitter` as a prerequisite for `http.request`.** Measured
  and wrong: a `ClientRequest` has two events with known signatures and
  `crates/tsllvm/src/api/event.rs` resolves them at compile time. Do not assume the same of
  `WebSocket`; check whether its event set is closed before reaching for the
  general one. It is.
- **The same, as a prerequisite for `node:stream`'s classes.** Wrong twice
  over now, and for the same reason: a `Readable` and a `Writable` each have a
  closed event set, and both are built with no emitter under them at all.
  Section 6 used to say otherwise.
- **`Transform` and `Duplex`, until `this` works in an object literal.** The
  type is not the problem: `api::own_surfaces_of` already answers a *list*, so
  one type can carry `stream.Readable.prototype` and
  `stream.Writable.prototype` at once without either being written twice, which
  is what the four `Event` subclasses already do. What blocks it is the shape a
  program writes. Node takes two forms, `cb(null, value)` and
  `this.push(value); cb()`, and the second is the only one that emits more than
  one chunk per input, which is the reason anyone writes a `Transform` at all.
  `this` inside a method of an object literal is `this outside a method` here,
  so that form cannot be written. What would land is a one-in-one-out mapper,
  which `TransformStream` already does in full and with a controller that can
  enqueue as often as it likes. Build `this` in an object literal first, or
  build neither.
- **"Hono first, it is Web-standard."** Measured and backwards. Being
  Web-standard decides what a framework asks the *runtime* for, and none of the
  three got far enough to ask. Fastify has the shortest list.

## How it verifies

```
just ready                      # everything below, and what a commit needs
just conformance                # every program vs node, every example vs tsc --strict
just rc                         # every program twice, once with --rc-check
just sanitize                   # ASan and UBSan over every example
just runtime                    # the C tests
./runtime/tests/linux/run.sh    # the same runtime in a container
just verify          # every benchmark byte-identical to node
RUNS=7 ./benchmarks/run.sh      # the timing table, on a quiet machine
./benchmarks/server/run.sh      # requests a second, against node and bun
./benchmarks/http2/run.sh       # the same one protocol version up
```

**The bar.** `just ready` green, byte-identical to node on every example, and
no benchmark row worse than it is at `2e093cf`.

The HTTP/2 table is sensitive to what else the machine is doing. Read it across
the engines rather than down one column. A run where tsllvm, node and bun are
each four to ten per cent below their recorded figure is a run on a busy
machine rather than a regression, and what holds between runs is the shape: bun
leads at depth 1 and tsllvm leads once anything is multiplexed. Every new surface carries the
three cases the repo asks of one:

- one under `tests/conformance/` where all three engines can run it,
- one under `tests/extensions/` with a `.reference.ts` where they cannot, or
  where bun and node disagree and node is the contract,
- one under `tests/leaks/` if it allocates, with `live=` identical at two
  turn counts.

Judge a run by its exit code. A piped `grep` hides a failure behind grep's.

## The traps, each of which costs an hour

Everything in `NEXT-HTTP.md`'s trap section still applies. These are the ones
this work will hit first.

- **`cargo build` is what repacks the runtime.** The compiler carries
  `runtime/` inside it. Editing a `.c` file and running `tsllvm` without
  rebuilding runs the *old* runtime, and the symptom is a hang or an
  "out of memory" that makes no sense.
- **`http.c` and `net.c` must not name anything in `tls.c` or `http2.c`.** Both
  are on every program's path and `tls.c` reaches 1.2 MB of SSL layer. The
  tables of function pointers in `net.h` and on `TsHttp` are what keep them
  apart, and `httpc.c` follows the same rule with `ts_fetch` and
  `ts_https_request` as its only two exceptions.
- **A pointer the runtime stores is a reference or it is a dangling one.** The
  message held the request filling its body with no reference, and a consumer
  pausing then freed it. The symptom was silence, not a crash: the reads
  stopped and nothing restarted them.
- **Clearing a pointer and releasing its reference are two things.** Folding
  them into one function read a field the caller had already nulled, so the
  message was never told and a later `text()` parked forever.
- **An array payload grown with `realloc` is freed with a size the allocator
  never saw.** `tsi_array_reserve` is the accounted grow.
- **A helper that answers its receiver must take a reference**, and one that
  hands an `Error` to a listener must *not*: `tsi_emit1(&list,
  tsi_error_new(msg))` hands it over, and dropping it after is a use after free
  the moment a listener keeps it.
- **A member declaring `Opts` has its argument checked against `unknown`**,
  which widens the object and everything in it. `_` is what a member whose
  lowering reads the argument's own shape declares, and all four call paths now
  honour it: module, method, global and static.
- **`--rc-check` cannot see a leak.** It traps on a count that goes wrong, and a
  reference never released is not one. `--stats` at two sizes is what finds
  those, which is what `tests/leaks/` is for.
- **Microtasks drain before pool completions in `pump_once`.** That order is
  node's and is load-bearing.
- **The C test scripts read the unit lists, the include list and the vendored
  defines from `crates/tsllvm/src/main.rs`.** A new vendored tree means all three agree.
- **`just conformance` compiles `.reference.ts` files too.** One that uses a
  narrowing this compiler rejects needs an `// engines-only:` marker, and one
  where bun disagrees with node needs `// bun-diverges:` with the reason.
- **Read the answer, not the documentation.** Node's own docs do not say what
  it puts on the wire. Every header set, order and capitalisation in
  `runtime/httpc.c` and `runtime/http.c` was read off node 26 through a raw
  socket, and three of them were wrong in this repo until they were.

## The rules that bound this

Commit in logical units with messages that say what changed and why. Do not
push. Do not touch main.
