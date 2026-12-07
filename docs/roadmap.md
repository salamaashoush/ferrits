# Roadmap

What is built, what is declared and refused by name, and what is planned, in
the order it comes. The counts are the compiler's rather than anyone's memory
of them: `just ledger` probes every member node and bun have by compiling a
program that reaches it, reads the compiler's answer, and writes the block
below, [ledger.md](ledger.md) with every row, and the JSON the site's
compatibility page renders. A number typed by a person goes stale the moment a
member is built, which is why none of the numbers in this file is typed.

## Where it stands

The plan is all of node's API, strict TypeScript compiled whole-program,
ECMAScript through the 2027 edition, and the Web platform's APIs, with this
project's own additions under the `tsllvm:` prefix. Against that plan, the
compiler answers today as follows.

Cumulative ECMAScript support reopens historical language exclusions, including
Proxy, eval, property descriptors and weak references. A refusal is an unmet
requirement, not completion. [ecmascript-progress.md](ecmascript-progress.md)
tracks executable evidence and unresolved scope. ES2026 is published;
ES2027 is tracked against a pinned draft until publication.

<!-- ledger:counts -->

```
compiler tsllvm 0.1.0, surface from node 26.10.0 and bun 1.4.2

                            built  declared  undeclared  no-type  no-module  unclear    all
ECMAScript                    779        56          26       11          0       80    952
Web APIs                      269         8          66       95          0      146    584
node modules and globals     1624        63         689       49        165      545   3135
tsllvm: modules              3548       919           0        0          0        0   4467

wasm32-wasip1               2366 of 2613 built members compile, 247 refused by name, 0 failed
wasm32-wasip2               2570 of 2613 built members compile, 43 refused by name, 0 failed
wasm32-wasip3               2570 of 2613 built members compile, 43 refused by name, 0 failed
wasm32-wasip1-threads       2388 of 2613 built members compile, 225 refused by name, 0 failed

ES2015                    24 of 25 built
ES2016                     1 of 1 built
ES2017                     3 of 3 built
ES2018                     6 of 6 built
ES2019                     2 of 2 built
ES2020                     7 of 7 built
ES2021                     2 of 2 built
ES2022                     5 of 6 built
ES2023                     2 of 2 built
ES2024                     1 of 1 built
ES2025                     3 of 3 built
ES2026                    17 of 17 built
ES2027                   254 of 269 built
standard library through ES2025   452 of 608 built

globals                        2 of 3 built
node:assert                   14 of 41 built
node:assert/strict            14 of 22 built
node:async_hooks               2 of 82 built
node:buffer                   61 of 122 built
node:child_process            10 of 13 built
node:cluster                   0 of 19 built
node:console                  18 of 46 built
node:crypto                   23 of 212 built
node:dgram                    29 of 30 built
node:diagnostics_channel      10 of 22 built
node:dns                      48 of 65 built
node:dns/promises             45 of 61 built
node:domain                    0 of 12 built
node:events                   22 of 33 built
node:ffi                       3 of 65 built
node:fs                      133 of 187 built
node:fs/promises              32 of 32 built
node:http                     42 of 150 built
node:http2                   260 of 316 built
node:https                    12 of 14 built
node:inspector                 0 of 25 built
node:inspector/promises        0 of 7 built
node:module                    9 of 33 built
node:net                      49 of 55 built
node:os                      146 of 146 built
node:path                     13 of 28 built
node:perf_hooks                3 of 40 built
node:process                  78 of 244 built
node:punycode                  0 of 7 built
node:querystring               7 of 7 built
node:readline                  2 of 18 built
node:repl                      0 of 18 built
node:sea                       0 of 5 built
node:sqlite                   75 of 83 built
node:stream                   72 of 170 built
node:stream/consumers          6 of 6 built
node:stream/promises           1 of 2 built
node:stream/web                2 of 18 built
node:string_decoder            3 of 7 built
node:test                     16 of 18 built
node:test/reporters            0 of 5 built
node:timers                    4 of 7 built
node:timers/promises           4 of 4 built
node:tls                      36 of 44 built
node:trace_events              0 of 2 built
node:tty                       1 of 12 built
node:url                       4 of 19 built
node:util                     61 of 93 built
node:v8                        0 of 51 built
node:vm                        0 of 14 built
node:wasi                      3 of 5 built
node:worker_threads           16 of 37 built
node:zlib                    233 of 358 built

tsllvm:audio                  37 of 37 built
tsllvm:audio/raw             107 of 107 built
tsllvm:build                   2 of 2 built
tsllvm:canvas                 19 of 19 built
tsllvm:canvas/raw             87 of 87 built
tsllvm:dom                   131 of 131 built
tsllvm:dom/raw              1660 of 2551 built
tsllvm:geometry                8 of 8 built
tsllvm:hardware/bluetooth      8 of 8 built
tsllvm:hardware/hid            6 of 6 built
tsllvm:hardware/midi           9 of 9 built
tsllvm:hardware/raw           35 of 35 built
tsllvm:hardware/serial         4 of 4 built
tsllvm:hardware/usb           10 of 10 built
tsllvm:internal/fd             7 of 7 built
tsllvm:internal/http2_session     2 of 2 built
tsllvm:internal/http_parser     3 of 3 built
tsllvm:internal/pipe_wrap      2 of 2 built
tsllvm:internal/process_wrap     2 of 2 built
tsllvm:internal/quic           2 of 2 built
tsllvm:internal/tcp_wrap       1 of 1 built
tsllvm:internal/tls_wrap       2 of 2 built
tsllvm:internal/uv             5 of 5 built
tsllvm:internal/ws_upgrade     2 of 2 built
tsllvm:math                    1 of 1 built
tsllvm:math/batch              3 of 3 built
tsllvm:math/colors            27 of 27 built
tsllvm:math/fixed              1 of 1 built
tsllvm:math/geometry           8 of 8 built
tsllvm:math/integer            9 of 9 built
tsllvm:math/linear            13 of 13 built
tsllvm:media                   1 of 1 built
tsllvm:media/stream            6 of 6 built
tsllvm:parallel               16 of 16 built
tsllvm:pty                     7 of 7 built
tsllvm:raylib                 32 of 32 built
tsllvm:raylib/gui              3 of 3 built
tsllvm:raylib/loop             6 of 6 built
tsllvm:raylib/raw/audio       84 of 90 built
tsllvm:raylib/raw/core       219 of 232 built
tsllvm:raylib/raw/gl         162 of 163 built
tsllvm:raylib/raw/gui         61 of 61 built
tsllvm:raylib/raw/models     110 of 111 built
tsllvm:raylib/raw/shapes      75 of 75 built
tsllvm:raylib/raw/text        77 of 81 built
tsllvm:raylib/raw/textures   131 of 133 built
tsllvm:sql                    20 of 21 built
tsllvm:threads                 2 of 2 built
tsllvm:tui                    37 of 37 built
tsllvm:tui/editor             12 of 12 built
tsllvm:tui/widgets            60 of 60 built
tsllvm:webcodecs              12 of 12 built
tsllvm:webcodecs/raw          34 of 34 built
tsllvm:webgpu                 42 of 42 built
tsllvm:webgpu/browser          2 of 2 built
tsllvm:webgpu/raw             91 of 91 built
tsllvm:window                  2 of 2 built
tsllvm:window/gamepad          5 of 5 built
tsllvm:window/raw             26 of 26 built
```

Six verdicts, and every one but the first is a compile error naming the
member, so nothing in these counts is silently absent. **built** means a probe
that reaches the member compiled. **declared** means the API table names the
member and has not built it, which is `Lower::Todo`, or has decided not to,
which is `Lower::Refused` with the sentence a program is told. **undeclared**
means the compiler refused from the absence of a line, `is not supported`,
and is the number the working loop exists to reduce. **no-type** means the type
the member lives on does not exist here, so the member could not be reached to
ask about, and **no-module** the same one level up, for a node module with no
table at all. **unclear** means the checker knows the member and no probe could
call it, which is a limit of the probe rather than a claim about the member.
What no probe can see is a member the compiler accepts and gets wrong; that is
`just conformance`'s question, and why a member built for the first time needs
a fixture beside it.

Two readings of the table are worth stating. The `tsllvm:` rows are read off
the API table and the packages under `lib/@tsllvm/` rather than probed, node
having no oracle for them; `just abi` is what holds those lowerings to helpers
that exist. And a node module's count includes every constant and every
internal-looking export node lists, so `node:zlib`'s 358 are mostly the
`constants` namespace and `node:http2`'s 316 mostly its settings and error
codes.

The counts are the native build's, and the block above ends with what each
WebAssembly target carries of the members the native build has, measured
by the same probes. `--target wasm32-wasip1` carries the language and the
standard library whole, `node:fs`, `node:path`, `node:os`,
streams, timers, `node:zlib`, `Intl`, `node:crypto` and `node:sqlite`, and
refuses by name what WASI preview 1 has no syscall for: sockets and
everything over them, processes, threads, signals and a terminal.
`--target wasm32-wasip2` and `wasm32-wasip3` are components with
`wasi:sockets`, so `node:net`, `node:http`, `fetch`, `WebSocket` and
`tsllvm:sql` come back and what is refused is processes, threads and the
terminal; `wasm32-wasip1-threads` is preview 1 with a shared memory, so
`node:worker_threads` and `tsllvm:parallel` come back there.
`wasm32-browser` is preview 1 hosted by a page, where `tsllvm:raylib` comes
back over WebGL 2 with its audio over a worklet, `fetch` is the page's
own, `tsllvm:dom` is the page's document over one handle type, and what
is refused is the sockets, processes and the terminal
([design/wasm.md](design/wasm.md)). In the other direction a module's
own imports are bound to the files its import names resolve to, which is
node's ESM integration, and a module whose bytes arrive at run time is
refused with the measurement beside it. `just wasm` holds every example and
conformance fixture to node's output six times: under wasmtime as a
preview 1 module, imported back into a native program by the compiler's own
WebAssembly reader, under wasmtime as a preview 2 and a preview 3
component, and imported back once more as each. Every program that starts
a thread is held once more on the threaded triple.

## ECMAScript

ES2027 is cumulative, so the seven proposals ES2026 added are part of it. The
split comes from `finished-proposals.md` in the tc39/proposals repository,
whose last column is the expected publication year, fetched 2026-09-03 and
written down in `crates/gate/src/ledger/editions.rs`; the file moves as
proposals reach stage 4.

All seven ES2026 proposals are built: `Math.sumPrecise`, `Error.isError`, the
six base64 and hex members on `Uint8Array`, both upsert pairs on `Map` and
`WeakMap`, `Iterator.concat`, JSON source text access (`JSON.rawJSON` and
`isRawJSON`, the brand costing nothing because `Ty::RawJson` carries it), and
`Array.fromAsync`, which is a coroutine of its own draining the five sources
`for await` already walks. All four ES2027 proposals are built. `Atomics.pause`. Explicit Resource
Management, where `using` disposes at the end of the scope holding it, in
reverse declaration order and on the throwing path, each `using` opening a
scope so the order and the `SuppressedError` fall out of the nesting. Joint
Iteration, `Iterator.zip` and `zipKeyed`, read off the argument as it is
written. And Temporal, all 243 members over nine classes as a library behind
the global ([design/temporal.md](design/temporal.md)). `Float16Array`
was the last ES2025 straggler and is a row in `Prim` rather than a type.

What the language half still refuses, each by name. `await using`, `using` at
the top level of a module and `for (using x of xs)`, each saying what to write
instead. `DisposableStack` and `AsyncDisposableStack`, declared and not built.
`next(v)` into a generator and `return v` out of one. The `JSON.parse` reviver.
`Symbol` as a value, `Proxy`, `eval` and `new.target`, by decision
([design/types.md](design/types.md), [design/classes.md](design/classes.md)).
And `WeakRef` and `FinalizationRegistry`, which ask about collection itself. The
`no-type` rows are almost all `Symbol.prototype` and the well-known symbols
read off a prototype, since every property key here is a string.

The ledger is generated rather than grepped because the API table is not the
whole surface: `Array.prototype.map`, `reduce`, `find`, `flat` and `flatMap`
are built with no row, their result type coming from a callback; `Math.PI` and
its siblings are constants in the builder; the global functions sit under the
empty surface. A grep says all of those are missing. The surface is enumerated
from node 26.8.1 and bun 1.4.0 and unioned, because node has neither
`Math.sumPrecise` nor `Iterator.zip` and both are finished proposals.
`crates/gate/src/ledger/` is the generator, and it is part of the gate so that
`just ready` fails when the committed ledger stops being what the compiler
answers.

## Node

What a command-line program and an API server are written against is built
in full rather than in the pieces a first example needed, and each surface has
a design document.

- `node:os`, `node:path`, `process` and the synchronous half of `node:fs` with
  node's own error table, plus `fs/promises`, sockets as `net/promises`, the
  HTTP server, the request body and the Streams Standard
  ([design/io.md](design/io.md)).
- `node:net`, `node:dgram` and `node:dns` on their event surfaces,
  `node:http` and `node:https` as node's own files over `net.Socket`,
  `fetch` over a client of its own, WebSockets in the `ws` package's shape,
  server-sent events and `EventTarget` ([design/network.md](design/network.md),
  [design/http.md](design/http.md)).
- `node:crypto`, Web Crypto, `node:tls`, `node:http2`, `node:quic` with
  HTTP/3, and `node:zlib` over BoringSSL, nghttp2, ngtcp2, nghttp3 and zlib-ng
  ([design/crypto.md](design/crypto.md), [design/http.md](design/http.md)).
- `node:sqlite` with SQL checked while compiling
  ([design/sqlite.md](design/sqlite.md)), `node:ffi`
  ([design/ffi.md](design/ffi.md)), and Node-API addons linked while compiling
  ([design/napi.md](design/napi.md)).
- `node:worker_threads` as pthreads ([design/threads.md](design/threads.md)),
  and `node:test` and `node:assert` with `tsllvm test`
  ([design/test-runner.md](design/test-runner.md)).
- `node:readline`, `node:querystring`, `node:string_decoder`,
  `node:async_hooks`, `node:diagnostics_channel`, `node:perf_hooks`,
  `node:tty`, `node:module`, `node:timers/promises`, `node:stream/consumers`
  and `node:stream/promises`.

Modules with no table at all, which the ledger reports as `no-module`:
`node:vm`, `node:v8`, `node:inspector`, `node:repl`, `node:cluster`,
`node:domain`, `node:punycode`, `node:trace_events`, `node:sea` and
`node:test/reporters`. The first four load or inspect code by a name computed
at run time, which a compiler that resolves every import ahead of time does
not do; `cluster` forks a process and shares a listening socket, which is a
design of its own; the rest are deprecated or an SEA packager this compiler
replaces outright.

The two rows that shape most of what is left are a general `EventEmitter` and
node's own stream classes. `new EventEmitter()` is declared and not built,
because every emitter here has a closed set of names whose listener signatures
are resolved at compile time from `crates/tsllvm/src/api/event.rs`, and a user
class extending one has an open set with no signature for any of them. The
shape that would work is declaring the events in the type, as `@types/node` has
since node 20. `stream.Readable` and `Writable` have their event surfaces built
as adapters over the web streams, and `Readable.from` and the `toWeb` pair are
built. `new Readable()`, `Transform` and `Duplex` are not, because the shape a
program writes (`cb(null, value)` beside `this.push(value); cb()`) has no
single lowering yet. Express and Fastify stop on exactly those two after the
six modules they wanted were built ([design/http.md](design/http.md)).

## tsllvm:

Node has none of these, so each carries the prefix and nothing resolves the
bare name. `tsllvm:parallel` is seventeen members whose callbacks are lifted
into thread entry points while compiling ([design/threads.md](design/threads.md)).
`tsllvm:raylib` is raylib, rlgl and raygui bound whole, 843 entry points generated
from the headers, in three layers ([design/raylib.md](design/raylib.md)).
`tsllvm:tui` is a terminal user interface with ratatui's widgets in TypeScript
over a vendored cell buffer, and `tsllvm:pty` the pseudoterminal a terminal
pane needs ([design/tui.md](design/tui.md)). `tsllvm:sql` is postgres over the
project's own socket, pipelined and checked while compiling
([design/postgres.md](design/postgres.md)). The 28 declared rows are raylib
entry points refused with a reason each, `SQLConnection.begin`, and the
handful the counts name.

## What is left, in order

Reconciled from every design document's closing section; an item built since
its document was written is dropped and one listed twice is listed once.
Each is a compile error naming itself today.

1. **The type system's frontier**, which is what stops Hono's own source and
   most of zod. A generic interface of call signatures, structural identity for
   interned generic instantiations, `return p` in an `async` function and a
   `then` callback answering a promise, the third parameter of an array
   callback, a global function read as a value, and indexing a union of arrays
   whose element types differ ([design/types.md](design/types.md)).
2. **A general `EventEmitter` over a declared event list, and node's stream
   classes** as constructible `Readable`, `Writable`, `Transform` and `Duplex`
   ([design/network.md](design/network.md)). Express and Fastify are one error
   each away and both errors are structural: a computed `require` and a genuine
   import cycle.
3. **The rest of WebAssembly under the target and the reader**: preview
   3's cooperative threads once wasi-sdk builds them, a `v128` or a
   reference crossing the boundary, `WebAssembly.Table` and
   `WebAssembly.Global` to supply an imported table or global, and a
   request body streaming into a component rather than crossing whole
   ([design/wasm.md](design/wasm.md)).
4. **Reference counting's third transformation**, reuse, and owned parameters
   at the remaining sites, so a tail call whose argument is counted stops
   blowing the stack ([design/refcount.md](design/refcount.md),
   [design/optimisations.md](design/optimisations.md)).
5. **Bounds checks the loop shape does not reach**: `ring[i & 63]`, an
   ordinary array bounded by a name, a computed range over an ordinary array.
   `Analysis::loop_guards` already splits a loop in two, so the shape exists.
6. **The rest of the Streams Standard**: the BYOB reader in its three
   spellings, `ReadableStream.from`, the queuing strategies, `pipeTo`'s
   options, and the `async` callbacks nothing waits on yet: a source's
   `cancel`, a sink's and a transformer's ([design/io.md](design/io.md)).
7. **The rest of `node:worker_threads`** (`stdio`, `resourceLimits`, a
   worker's `error` event, `Atomics.waitAsync`), the message types read off
   senders as well as listeners, and which values are shared computed over the
   field graph rather than by a rule about files
   ([design/threads.md](design/threads.md)).
8. **`Intl`'s locale matcher** (43 cases of 7,248) and `Intl.Locale`'s seven
   `get*` members ([design/intl.md](design/intl.md)).
9. **A computed `import()` folded to a bounded set** out of the type checker,
   and the once-guard that also fixes the dynamic import's ordering divergence
   ([design/modules.md](design/modules.md)).
10. **The smaller gaps each document names**: `node:crypto`'s `EVP_PKEY`
    shapes outside `subtle`, `node:tls`'s OCSP, `node:http`'s `consume`,
    `fs.watch` on the promise half, `dns.resolveCaa` and `resolveNaptr`, the 49 Node-API functions
    that refuse by name, `SQLConnection.begin`, postgres arrays as arrays,
    colour quantisation and bracketed paste in the terminal, the compute
    shaders and a Wayland backend in `tsllvm:raylib`.

Currently refused in the language. An open object model, meaning
prototype writes to builtins, `Object.setPrototypeOf` and `Proxy`, costed at
7.6x on every method call under the earlier design. Cumulative support needs
dynamic operations where required while retaining static fast paths. Symbol
values are built; complete Symbol-key behavior is not.

Refused by decision outside that language scope. `mock` in
`node:test`. Brotli and zstd. Relaxed SIMD, and a wasm module whose bytes
arrive at run time. The `iso8601` calendar under `Intl`.
And a bundled trust store or time zone database. Each is a sentence in the compiler naming what to
write instead, and [design/contract.md](design/contract.md) names the
divergences kept beside them.
