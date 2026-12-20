# Documentation

`../README.md` is the front door: what the compiler is, the pipeline from a
`.ts` file to a binary, how to build and use it, and the benchmark tables. This
directory is the rest: one roadmap that tracks what is built against what is
planned, with counts the compiler generates, and a design document per area
describing how that area works today, the decisions in it and why, and the
measurements that decided them.

- [development.md](development.md): how work here is done: the rules a session
  follows, the gate, the measurement traps, the corpus and its commits, the
  oracles and machine setup, and where each push stands.
- [roadmap.md](roadmap.md): what is built, what is declared and refused by
  name, and what comes next in order, with counts `just ledger` writes.
- [ledger.md](ledger.md): every member of the ECMAScript, Web and node surfaces
  and the compiler's answer for each, generated; the site's compatibility page
  is the same data.
- [ecmascript-progress.md](ecmascript-progress.md): cumulative edition gaps,
  executable evidence and verification still required.
- [checkpoints/numeric-2026-09-20/README.md](checkpoints/numeric-2026-09-20/README.md):
  numeric optimization evidence, toolchain provenance and remaining gaps.
- [plans/graphics-foundation.md](plans/graphics-foundation.md): the next objective,
  shared windowing followed by Dawn WebGPU and Skia Canvas 2D.
- [plans/hono.md](plans/hono.md): Hono compiled unchanged, the remaining
  gaps by family and the design chosen for each.
- [plans/tsc-ts-performance.md](plans/tsc-ts-performance.md): vercel-labs/tsc-ts
  compiled here against its scriptc build, what landed, what is next and how
  to measure it.
- [WebGPU coverage](design/webgpu.md): the pinned API ledger, implemented
  transfer/compute paths, ownership and remaining browser-parity work.
- [Canvas 2D](design/canvas.md): the browser's context over Skia Graphite,
  on the device the WebGPU surface already made.
- [Web Audio](design/audio.md): the standard's interfaces over an engine
  held to Chrome's own, two threads and a buffer pool.
- [The Web media APIs](design/media.md): WebCodecs over the decoders and the
  encoder a page has, held to Chrome's page and to each pinned IDL.

## Design

- [design/contract.md](design/contract.md): the compatibility contract, how the
  gate holds it, every divergence from node named with its reason, and the
  invariants a contributor keeps.
- [design/ecmascript.md](design/ecmascript.md): edition provenance and shared
  semantics needed for cumulative ECMAScript compatibility.
- [design/types.md](design/types.md): the type system, measured against
  clap-ts, Hono and zod.
- [design/checker.md](design/checker.md): why the checker is this project's
  own, how far it is from `tsc` site by site, and how it is brought closer.
- [design/classes.md](design/classes.md): classes, vtables, devirtualisation,
  and what the closed world is worth.
- [design/generics.md](design/generics.md): monomorphisation, constraints, and
  what a type parameter is at run time.
- [design/refcount.md](design/refcount.md): Perceus-style reference counting
  over the MIR, borrowing, the allocator, the cycle collector.
- [design/optimisations.md](design/optimisations.md): what the types buy:
  representation selection, bounds-check elimination, escape analysis, TBAA,
  fusion, the allocator's pages.
- [design/unwinding.md](design/unwinding.md): exceptions, landing pads, the
  project's own personality, and how a coroutine frame is unwound.
- [design/concurrency.md](design/concurrency.md): async as state machines,
  generators, the loop's ordering rules, cancellation.
- [design/threads.md](design/threads.md): workers as pthreads, what crosses a
  port and how, shared memory, and `ferrits:parallel`.
- [design/conditional-compilation.md](design/conditional-compilation.md): target facts,
  application features and source selection through `Ferrits.build`.
- [design/modules.md](design/modules.md): resolution, declaration files,
  `.json`, cycles, install on a miss, what a module graph costs.
- [design/io.md](design/io.md): the event loop, files, sockets, the HTTP
  server, the Streams Standard, `URL`, the strings underneath.
- [design/http.md](design/http.md): JSON in both directions, the request body,
  `fetch` and the client, HTTP/2, what the frameworks stop on.
- [design/network.md](design/network.md): node's event-shaped sockets, the
  typed emitters, WebSockets, server-sent events, `EventTarget`.
- [design/crypto.md](design/crypto.md): BoringSSL, Web Crypto, TLS as a
  transform on a socket, zlib-ng, nghttp2, and the libraries declined.
- [design/web.md](design/web.md): the Web platform surface as a surface, and
  the decisions that are the platform's rather than one mechanism's.
- [design/extend.md](design/extend.md): what a program may add to a surface
  through declaration merging.
- [design/sqlite.md](design/sqlite.md): `node:sqlite`, and SQL checked while
  compiling against the program's own schema.
- [design/postgres.md](design/postgres.md): `ferrits:sql`, postgres over the
  project's own socket, pipelined and checked while compiling.
- [design/ffi.md](design/ffi.md): `node:ffi`, a foreign call as an LLVM call.
- [design/napi.md](design/napi.md): Node-API addons linked while compiling.
- [design/native-packages.md](design/native-packages.md): declarative `[native]`
  packages in `ferrits.toml`, `ferrits:native` bindings, ABI verification, and
  FatLTO performance.
- [design/test-runner.md](design/test-runner.md): `node:test`, `node:assert`
  and `ferrits test`.
- [design/cli.md](design/cli.md): the command line, `ferrits.toml`, the cache,
  build speed, cross-compilation.
- [design/intl.md](design/intl.md): `Intl` over ICU4C, sliced per program.
- [design/temporal.md](design/temporal.md): Temporal as a library behind a
  global, and the time zone database.
- [design/raylib.md](design/raylib.md): `ferrits:raylib`, raylib bound whole from its
  headers.
- [design/windowing.md](design/windowing.md): shared SDL window ownership,
  event routing and renderer lifetimes.
- [design/tui.md](design/tui.md): `ferrits:tui`, a terminal user interface in
  three layers.
- [design/wasm.md](design/wasm.md): WebAssembly compiled to LLVM, and
  `node:wasi`.
