# Runtime Architecture: TypeScript First, Minimal Native Core

This document sets the boundary between native runtime code (`runtime/`),
compiler ABI tables (`crates/ferrits-core/src/{api,rt}/`), and TypeScript
standard-library modules (`lib/`). It is enforced mechanically by `just abi`
([abi.rs](../../crates/ferrits/src/abi.rs)) and `just corpus`
([corpus.rs](../../crates/gate/src/groups/corpus.rs)).

## Why this boundary exists

At the time this policy was codified, the repository carried:

- **153k LOC** of hand-written C under `runtime/*.c`
- **64k LOC** of TypeScript under `lib/`
- **33k LOC** of Rust ABI tables under `crates/ferrits-core/src/{api,rt}/`

Putting high-level JS/Node/Web surfaces in C costs the project in four ways:

1. **Maintainability & safety**: manual reference counting, raw pointers,
   `-Wcast-align`, and hand-mirrored alphabetical `TsRec*` structs drift and
   produce subtle leaks or memory corruption.
2. **Binary size**: linking a single helper pulls its `.c` translation unit
   and transitive C helpers; a TypeScript module under `lib/` is tree-shaken
   per function/method by `ferrits`'s own dead-code pass.
3. **Runtime speed**: high-level C wrappers force boxing across `TsUnknown`,
   `TsRec*`, and FFI call boundaries; TypeScript in `lib/` is monomorphized,
   inlined into user hot loops, specialized to `Repr::Int`, and RC-elided.
4. **Compiler dogfooding**: `lib/` is part of the compiler's own real-world
   test suite. Writing `node:events`, `node:stream`, `node:http`, `Temporal`,
   and `node:diagnostics_channel` in TypeScript exposes compiler bugs early.

## The three-tier split

### Tier 1 — Minimal native core (`runtime/*.c`, target `< 25k` LOC + vendored C shims)

Native code is reserved **strictly** for what TypeScript cannot express cleanly
or fast enough:

1. **Memory, concurrency & unwinding**: allocator, Percues RC (`core.c`,
   `cycle.c`), event loop (`async.c`, `poll.c`), threads/atomics (`worker.c`,
   `parallel.c`, `atomics.c`), unwinding personality (`personality.c`,
   `except.c`).
2. **Raw OS syscalls**: thin wrappers for `fs`, `net`, `dgram`, `child`,
   `pty`, `os`, `dns`, `tty` — returning flat scalars, byte arrays, or minimal
   raw structs.
3. **Hot SIMD / byte-level kernels**: UTF-8/UTF-16 string ops (`text.c`),
   JSON parser/serializer (`json.c`), HTTP/1.1 parser (`http_parser.c`),
   `Buffer`/typed-array primitives (`bytes.c`, `buffer.c`, `arraybuffer.c`),
   core hash maps and arrays (`collections.c`), regex engine (`regexp.c`,
   `regex.c`), `BigInt` (`bigint.c`).
4. **Thin shims over vendored C/C++ libraries**: BoringSSL (`crypto.c`,
   `subtle.c`, `tls.c`), zlib-ng (`zlib.c`), nghttp2/ngtcp2/nghttp3, SQLite,
   libpq, ICU4C (`intl.c`), Skia/Dawn/SDL/libaom/OpenH264.

**Forbidden in `runtime/*.c` for new code:**
- Pure JavaScript/Node data structures, registries, pub/sub lists, state
  machines, option bags, error formatting, JSON report builders, or iterators.
- Returning richly nested JS objects or discriminated unions via `TsRec*`
  when a thin raw syscall + TypeScript overlay can construct the exact JS
  shape with zero ABI glue.

### Tier 2 — Standard library & Node/Web surfaces in TypeScript (`lib/`)

All new Node, Web, and ECMAScript surfaces that are not raw syscalls or hot
kernels live under `lib/`:

- **`lib/node/<mod>.ts`** in `NODE_SOURCES` ([libs.rs](../../crates/ferrits-core/src/api/libs.rs)):
  pure TypeScript builtin modules (`node:events`, `node:stream`, `node:http`,
  `node:diagnostics_channel`, `node:test`, `node:timers/promises`, etc.).
- **`lib/node/<mod>.ts`** in `NODE_OVERLAYS`: thin TypeScript layer over
  `ferrits:internal/<mod>` when the module mixes syscalls with JS shaping
  (`lib/node/os.ts` over `binding._networkInterfaces()`,
  `lib/node/dns/promises.ts`, `lib/node/fs/promises.ts`,
  `lib/node/perf_hooks.ts`).
- **`lib/global/`** in `GLOBAL_SOURCES`: standard globals (`Temporal`,
  `DisposableStack`, `WebCodecs`, `WebGPU`, etc.).
- **`lib/@ferrits/`**: project-owned packages (`ferrits:tui`, `ferrits:raylib`).

### Tier 3 — Minimal ABI surface (`crates/ferrits-core/src/{api,rt}/`)

`api/*.rs` and `rt/*.rs` exist only to declare Tier-1 primitives and
compiler intrinsics. Every module migrated from `runtime/*.c` to `lib/node/`
deletes its `.c` file, its `rt/*.rs` table, its `api/*.rs` table, and any
custom lowering in `build/lower/*.rs` in the same commit.

## Mechanical enforcement

1. **Runtime unit ratchet (`just abi`, `crates/ferrits/src/abi.rs`)**:
   - Every top-level `runtime/*.c` file must be listed in `RUNTIME_UNITS`
     (no orphaned dead `.c` files).
   - Every path in `NODE_SOURCES`, `NODE_OVERLAYS`, and `GLOBAL_SOURCES` must
     exist under `lib/`.
   - `RUNTIME_UNITS.len()` is ratcheted by `MAX_RUNTIME_C_UNITS`: migrating a
     C unit to `lib/` lowers the ratchet; adding a new `.c` file fails `just abi`
     unless explicitly justified as a Tier-1 native primitive.
2. **Real-world corpus regression gate (`just corpus`, `crates/gate/src/groups/corpus.rs`)**:
   - Runs in `just check` and `just ready` whenever the reference clones exist
     under `~/Workspace/vendor/`.
   - Pins `unjs/upm`, `std-env`, and `hono-app` at **0 errors** (and `zod/mini`
     at its error ceiling), preventing any checker/infer/runtime refactor from
     silently breaking real programs.

## Completed C → TypeScript migrations & measured Tier-1 boundaries

### Completed migrations (`MAX_RUNTIME_C_UNITS`: `133 → 128`)

1. **`runtime/diagnostics.c` (203 LOC)** → `lib/node/diagnostics_channel.ts`
   *(also deleted `rt/diagnostics.rs`, `api/diagnostics_channel.rs`,
   `build/lower/diagnostics.rs`, `Ty::Channel`, `Ty::TracingChannel`, and
   added `traceSync`/`tracePromise`; uncovered and fixed two escape-analysis
   soundness bugs in `own/storage.rs`).*
2. **`runtime/querystring.c` (412 LOC)** → `lib/node/querystring.ts`
   *(also deleted `rt/querystring.rs`, `api/querystring.rs`,
   `build/lower/querystring.rs`, and added `unescapeBuffer` + `ParseOptions` /
   `StringifyOptions`; uncovered and fixed `Object.entries`/`Object.values`
   widened-record lowering over `unknown` in `build/lower/object.rs`).*
3. **`runtime/module.c` (39 LOC)** → `lib/node/module.ts` (`NODE_OVERLAYS`)
   *(also deleted `rt/module.rs` and `TsRecCompileCache`, restored Node's
   `status,message` property order, and fixed `loader.rs` to load
   `NODE_SOURCES` / `NODE_OVERLAYS` for `process.getBuiltinModule(...)` without
   a top-level `import`).*
4. **`runtime/sse.c` (316 LOC) + `runtime/eventsource.c` (395 LOC)** →
   `lib/global/sse.ts` + `lib/global/eventsource.ts` (separate `GLOBAL_SOURCES`
   so servers never pull `fetch`/BoringSSL; also deleted `runtime/sse.h`,
   `rt/sse.rs`, `api/sse.rs`, `api/event.rs`'s `EventSource.prototype`, and
   `Ty::ServerSentEvents` / `Ty::EventSource`).*

### Audited and deliberately kept in Tier 1 (measured native advantage or lifecycle coupling)

Before migrating any C unit, benchmark it against Node/Bun and check RC-drop
lifecycle requirements. The following units were audited and belong in Tier 1:

- **`runtime/path.c` (724 LOC)**: stack-buffer zero-intermediate-alloc byte
  kernel (`28 ms` vs Node `135 ms` on `benchmarks/micro/nodepath.ts` — 4.8× faster).
- **`runtime/glob.c` (3,208 LOC)**: pruned segment-machine directory walker
  (`4 ms` vs Node `45 ms` / Bun `30 ms` on `benchmarks/micro/glob.ts` — 10× faster than Node).
- **`runtime/readline.c` (513 LOC)**: direct fd poll + line-queue byte splitter
  (`7 ms` vs Node `27 ms` on `benchmarks/micro/readline.ts` — 3.9× faster than Node).
- **`runtime/url.c` (772 LOC)**: thin shim over vendored C++ `ada` WHATWG parser.
- **`runtime/histogram.c` (444 LOC)**: `IntervalHistogram` requires a non-owning
  RC-drop destructor (`ts_histogram_drop → tsi_repeat_cancel`) to avoid timer
  reference cycles (`tests/leaks/event_loop_delay.ts`) plus 64-bit `tsi_repeat_new`
  intervals (`2**32 + 1` ms); `createHistogram` and `createSlidingWindowHistogram`
  already live in `lib/node/perf_hooks.ts`.
- **`runtime/blob.c` (375 LOC) & `runtime/formdata.c` (536 LOC)**: directly
  shared with `message.c`, `ws.c`, `ws_web.c`, and `clone.c` on the HTTP/WS path.

### Future policy

All **new** high-level Node, Web, and ECMAScript surfaces (especially new
`node:*` utilities, option bags, iterators, and `process.report`-style JSON
builders) must be written in TypeScript under `lib/`. Adding a new `.c` unit
fails `just abi` (`MAX_RUNTIME_C_UNITS = 128`) unless it is a genuine Tier-1
native primitive, OS syscall, or vendored C/C++ library shim.
