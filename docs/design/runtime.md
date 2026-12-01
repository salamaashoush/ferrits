# Runtime Architecture: TypeScript First, Minimal Native Core

This document sets the boundary between native runtime code (`runtime/`),
compiler ABI tables (`crates/tsllvm-core/src/{api,rt}/`), and TypeScript
standard-library modules (`lib/`). It is enforced mechanically by `just abi`
([abi.rs](../../crates/tsllvm/src/abi.rs)) and `just corpus`
([corpus.rs](../../crates/gate/src/groups/corpus.rs)).

## Why this boundary exists

At the time this policy was codified, the repository carried:

- **153k LOC** of hand-written C under `runtime/*.c`
- **64k LOC** of TypeScript under `lib/`
- **33k LOC** of Rust ABI tables under `crates/tsllvm-core/src/{api,rt}/`

Putting high-level JS/Node/Web surfaces in C costs the project in four ways:

1. **Maintainability & safety**: manual reference counting, raw pointers,
   `-Wcast-align`, and hand-mirrored alphabetical `TsRec*` structs drift and
   produce subtle leaks or memory corruption.
2. **Binary size**: linking a single helper pulls its `.c` translation unit
   and transitive C helpers; a TypeScript module under `lib/` is tree-shaken
   per function/method by `tsllvm`'s own dead-code pass.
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

- **`lib/node/<mod>.ts`** in `NODE_SOURCES` ([libs.rs](../../crates/tsllvm-core/src/api/libs.rs)):
  pure TypeScript builtin modules (`node:events`, `node:stream`, `node:http`,
  `node:diagnostics_channel`, `node:test`, `node:timers/promises`, etc.).
- **`lib/node/<mod>.ts`** in `NODE_OVERLAYS`: thin TypeScript layer over
  `tsllvm:internal/<mod>` when the module mixes syscalls with JS shaping
  (`lib/node/os.ts` over `binding._networkInterfaces()`,
  `lib/node/dns/promises.ts`, `lib/node/fs/promises.ts`,
  `lib/node/perf_hooks.ts`).
- **`lib/global/`** in `GLOBAL_SOURCES`: standard globals (`Temporal`,
  `DisposableStack`, `WebCodecs`, `WebGPU`, etc.).
- **`lib/@tsllvm/`**: project-owned packages (`tsllvm:tui`, `tsllvm:raylib`).

### Tier 3 — Minimal ABI surface (`crates/tsllvm-core/src/{api,rt}/`)

`api/*.rs` and `rt/*.rs` exist only to declare Tier-1 primitives and
compiler intrinsics. Every module migrated from `runtime/*.c` to `lib/node/`
deletes its `.c` file, its `rt/*.rs` table, its `api/*.rs` table, and any
custom lowering in `build/lower/*.rs` in the same commit.

## Mechanical enforcement

1. **Runtime unit ratchet (`just abi`, `crates/tsllvm/src/abi.rs`)**:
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

## Prioritized C → TypeScript migration queue

Candidates ranked by maintenance burden removed vs. native coupling:

1. **`runtime/diagnostics.c` (203 LOC)** → `lib/node/diagnostics_channel.ts`
   *(completed in this refactor; also removes `rt/diagnostics.rs`,
   `api/diagnostics_channel.rs`, `build/lower/diagnostics.rs`, and
   `Ty::Channel` / `Ty::TracingChannel` compiler special cases).*
2. **`runtime/querystring.c` (412 LOC)** → `lib/node/querystring.ts`
   (pure string parse/stringify over `encodeURIComponent` / `decodeURIComponent`).
3. **`runtime/path.c` (724 LOC)** → `lib/node/path.ts`
   (pure POSIX/Win32 string manipulation; only `path.resolve` reads `process.cwd()`).
4. **`runtime/url.c` (772 LOC)** → `lib/global/url.ts` (once internal C HTTP
   callers only need a tiny host/port/path extractor).
5. **`runtime/glob.c` (3,208 LOC)** → `lib/node/internal/glob.ts` over thin
   `fs.readdir` / `fs.lstat` primitives.
6. **`runtime/os.c` (`process.report` formatting)** → TypeScript overlay
   writing JSON via `node:fs` + `node:os`.
7. **`runtime/stream.c` (2,662 LOC)** & **`runtime/readline.c` (513 LOC)** →
   TypeScript state machines over thin async fd/socket read primitives.
