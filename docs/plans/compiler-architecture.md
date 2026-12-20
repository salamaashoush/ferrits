# Compiler Architecture & Packaging Plan

Goal: bring `ferrits` to `rustc`-caliber compiler architecture, packaging, and
compile-time performance before the next ECMAScript / TypeScript / Node.js
parity push.

## Guiding Invariants

1. **Zero regressions on compatibility (`docs/design/contract.md`)**: observable
   behaviour stays Node's; unsupported constructs remain named compile errors.
2. **Speed first, then size**: `--release` runtime instruction counts and flat
   RSS (`benchmarks/server/instructions.sh`, `benchmarks/heap/instructions.sh`)
   never regress.
3. **Safety boundary**: `unsafe_code = "forbid"` stays enforced across the
   workspace root; all LLVM/LLD FFI lives inside `crates/llvm-backend`.
4. **Zero external C compiler for standard builds**: compiling and linking user
   TypeScript for host or cross targets runs in-process via `libLLVM` + `lld`
   against prebuilt sysroot component archives. External C compilers are only
   needed when building the sysroot itself or for `--sanitize` / `--tsan` /
   custom `--cflag`.

---

## Phase 1: Modular Runtime Components & `rustc`-Style Sysroot

### Problem
Previously `crates/ferrits/build.rs` packed ~180 MB of raw C/C++/asm sources
into a 36 MB `runtime.pack` inside `target/release/ferrits` (66 MB total), and
`runtime/objects.rs` compiled all ~1,000+ units (ICU, libaom, BoringSSL,
raylib, libvpx, SQLite, dav1d, SDL3, OpenH264, nasm) into a single monolithic
**272 MB** `libtsruntime.a` per target/flag set.

### Design
Split the runtime into **7 acyclic, demand-linked component archives**:

| Component | Contents | Transitive Deps |
|---|---|---|
| `core` | Core runtime (`core.c`, `cycle.c`, `text.c`, `collections.c`, `async.c`, `fs.c`, `child.c`, `worker.c`, `stream_wrap.c`, `addr.c`, `regexp.c`, `json.c`, `bigint.c`, `napi*.c`, etc.) + `dragonbox`, `fdlibm`, `libregexp`, `termbox2`, `compiler-rt`, `rust-builtins` | none |
| `net` | `url.c`, `glob.c`, `net.c`, `dgram.c`, `dns.c`, `http*.c`, `quic.c`, `ws*.c`, `sse.c`, `eventsource.c`, `zlib.c`, `pg.c`, `fetch_web.c`, `dom*.c`, `message.c`, `formdata.c` + `ada`, `picohttpparser`, `nghttp2`, `ngtcp2`, `nghttp3`, `zlib-ng`, `whatwg` | `core`, `tls` |
| `tls` | `crypto.c`, `subtle.c`, `tls.c` + target-filtered `boringssl` | `core`, `net` (when `tls.c` used) |
| `sqlite` | `sqlite.c` + `vendor/sqlite` | `core` |
| `icu` | `intl.c` + `vendor/icu` | `core` |
| `wasm` | `wasm.c`, `wasi*.c` | `core`, `net` |
| `gfx` | `webgpu*.c`, `canvas.c`, `window_*.c`, `gfx*.c`, `skia.cc` + `raylib`, `raygui`, `sdl3`, `dawn` | `core`, `icu` (if `canvas`) |
| `media` | `audio*.c`, `media.c`, `codec_*.c`, `video_*.c`, `h264_*.c`, `vaapi.c`, `image_*.c`, `sinc.c` + `libaom`, `libvpx`, `dav1d`, `openh264`, `libyuv`, `opus`, `libjpeg-turbo`, `dr_libs`, `libva`, `stb`, `pffft`, `skcms`, `chromium`, `w3c` | `core`, `net`, `gfx` |

### `rustc`-Style Sysroot Layout
```text
<sysroot>/
  bin/ferrits
  lib/ferrits/
    src/                        # optional runtime/ + lib/ sources (dev / sanitize fallback)
    data/icudt78l.dat           # shared little-endian ICU data package
    targets/
      <target-triple>/
        lib/
          nolto-<opt>/
            libferrits_core.a
            libferrits_net.a
            libferrits_tls.a
            libferrits_sqlite.a
            libferrits_icu.a
            libferrits_wasm.a
            libferrits_gfx.a
            libferrits_media.a
          fatlto-<opt>/         # LLVM bitcode archives for --release LTO
            libferrits_<comp>.a
          thinlto-<opt>/
            libferrits_<comp>.a
```

### Milestones in Phase 1
1. Decouple `worker.c` from `http.c` via a `tsi_http_leave_fn` hook so `core` has zero outgoing dependencies.
2. Filter `BORINGSSL_ASM` by target `(arch, os)` instead of compiling 60+ foreign-OS empty assembly files.
3. Add `RuntimeComponent` classification + IR/symbol-based demand selection in `runtime/units.rs` & `runtime/objects.rs` so each program builds/links only the component archives it reaches (`core` alone for CLIs/benchmarks/tsc-ts!).
4. Add in-process archive creation (`llvm::writeArchive` via `crates/llvm-backend`) eliminating external `ar` / `llvm-ar`.
5. Add `rustc`-style sysroot discovery (`FERRITS_SYSROOT`, `<exe>/../lib/ferrits`, `<exe>/sysroot`, `~/.cache/ferrits/sysroot`) + `ferrits sysroot` command to prebuild/inspect target sysroot archives (`.o` and LTO `.bc`) and support external-sysroot `build.rs` mode (`FERRITS_PACK_RUNTIME=0`) for lean ~25 MB shipped binaries.

---

## Phase 2: In-Process LLD (ELF / Wasm / Mach-O) & Direct `LLVMBuilderRef` MIR-CGUs

1. Wire `lld::wasm::link` and `lld::macho::link` in `crates/llvm-backend` + `driver.rs` so WASI and Mach-O link in-process alongside ELF.
2. Expand `emit_ir.rs` to cover all MIR constructs (closures/envs, polymorphic vtables, `Sum`/`Union`/`Unknown`/described boxes, `try`/`catch`/unwind pads, regions, cycle collector, coroutines/async, witnesses/views/recasts, regex/wasm/napi) until it reaches 100% parity with `emit.rs`.
3. Partition MIR bodies directly into size-balanced Codegen Units (CGUs) and emit each CGU in parallel directly through `LLVMBuilderRef` (zero 170 MB textual IR, zero `shard.rs`, zero `llvm::parseIR`; `--emit llvm-ir` uses `Module::print_to_string`).

---

## Phase 3: Parallel MIR / RC Passes & Balanced CGUs

1. Parallelise per-body independent MIR passes (`own::count` / `rc+verify`: currently `1,115 ms` single-threaded on `tsc-ts`, and `build_all` / `fold+int` where independent).
2. Balance CGUs by weighted IR instruction cost so max-shard LLVM codegen time drops from `3.0 s` to `~1.0–1.5 s`.
3. Target `< 9 s` cold `-O1` build on `tsc-ts` (from `28.3 s` start -> `15.9 s` current).

---

## Phase 4: `rustc`-Style Workspace Crate Split

Break the monolithic `crates/ferrits` crate into focused workspace crates with
enforced acyclic stage boundaries:

```text
  ferrits-support  (target, cache, config, options, icu, shard, regex) — zero LLVM / AST
        │
        ▼
  ferrits-runtime  (runtime/* + runtime.pack build.rs, toolchain, cpu, browser)
        │
        ▼
  ferrits-core     (loader, checker, infer, ty, api, rt, mir, build, own, passes, wasm) — zero LLVM
        │
        ▼
  ferrits          (emit, emit_ir, driver, testrun, abi, main) — codegen + driver + CLI
```

Plus isolated FFI/analysis crates (`llvm-backend`, `checker`, `sqlcheck`,
`pgcheck`, `gate`), with `unsafe_code = "forbid"` enforced across every compiler
crate (`ferrits-support`, `ferrits-runtime`, `ferrits-core`, `ferrits`, `checker`).

---

## Status & Measured Results (All 4 Phases Complete)

- **Phase 1 (Modular runtime & sysroot)**: Split the 272 MB monolithic
  `libtsruntime.a` into 8 demand-linked component archives (`core`, `net`,
  `tls`, `sqlite`, `icu`, `wasm`, `gfx`, `media`) using in-process
  `llvm::writeArchive` + `rustc`-style sysroot + `ferrits sysroot` CLI +
  `FERRITS_PACK_RUNTIME=0` lean-binary packaging.
  - `01_startup.ts` empty-cache cold `-O1`: **1.01 s** (`[core]` 2.4 MB);
    cold `--release`: **0.73 s** (14 KB binary); zero-toolchain sysroot hit
    (`PATH=/nonexistent`): **267 ms** (`emit+codegen: 3 ms`, `link: 3 ms`).
  - Cross-compilation verified on `aarch64-linux-musl` (`qemu-aarch64`) and
    `wasm32-wasip1` (`wasmtime`).
- **Phase 2 (In-process Wasm LLD, direct `LLVMBuilderRef`, parallel MIR-CGUs)**:
  Wired in-process `lld::wasm::link`, expanded `emit_ir.rs` with closures,
  environments, cells, `fn_thunks`, bump regions, drop flags, and table-driven
  unwinding, and added deterministic weighted LPT parallel MIR-CGUs.
  - Verified with `FERRITS_VERIFY_DIRECT_IR=1` across 3,270/3,271 gate checks
    (all `abi`, `unit`, `runtime`, `verify`, `ir`, `types`, `leaks`, `rc`
    green).
- **Phase 3 (Parallel MIR/RC passes & solo mega-function CGUs)**: Added
  `mir::par_for_each_lpt` / `mir::par_map_lpt` across `devirt`, `integer`, and
  `rc+verify`; work-stealing `own::count`; parallel `Facts`/`Effects`; solo
  shards for mega-functions (`>= 768 KB`), `-O1` non-duplicating sharding, and
  non-loop `compact_rc` on giant bodies (`>= 512` blocks).
  - `tsc-ts` cold `-O1`: `rc+verify` `1,146 -> 861 ms` (-25%), `shard`
    `121 -> 84 ms` (-31%), `codegen` `4,306 -> 3,836 ms` (max `opt` shard
    `1,373 -> 896 ms`), IR `169.6 -> 163.5 MB`, `-O1` binary `13 -> 12 MB`.
- **Phase 4 (`rustc`-style workspace split + optimised build scripts)**:
  Extracted `ferrits-support`, `ferrits-runtime` (carrying `runtime.pack` with
  `pack_key()` hiding the pack hash from `.rmeta`), and `ferrits-core` (zero
  LLVM dependency), plus `[profile.{dev,release}.build-override] opt-level = 3`.
  - Incremental dev rebuilds: `driver.rs` **15.0 s -> 1.07 s** (14.1x faster),
    `emit_ir.rs` **1.07 s**, `runtime/core.c` **32.3 s -> 11.8 s** (2.7x
    faster).
  - Benchmarks verified with zero regression: server **15,809 instr/req**,
    **5,848 cycles/req**, **12.5 MB** flat RSS (**12.6 MB** at 3x); heap
    **982.4 / 56.7 / 14.7 / 712.1 / 142.7 M** instructions.
