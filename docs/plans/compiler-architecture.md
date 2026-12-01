# Compiler Architecture & Packaging Plan

Goal: bring `tsllvm` to `rustc`-caliber compiler architecture, packaging, and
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
Previously `crates/tsllvm/build.rs` packed ~180 MB of raw C/C++/asm sources
into a 36 MB `runtime.pack` inside `target/release/tsllvm` (66 MB total), and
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
  bin/tsllvm
  lib/tsllvm/
    src/                        # optional runtime/ + lib/ sources (dev / sanitize fallback)
    data/icudt78l.dat           # shared little-endian ICU data package
    targets/
      <target-triple>/
        lib/
          nolto-<opt>/
            libtsllvm_core.a
            libtsllvm_net.a
            libtsllvm_tls.a
            libtsllvm_sqlite.a
            libtsllvm_icu.a
            libtsllvm_wasm.a
            libtsllvm_gfx.a
            libtsllvm_media.a
          fatlto-<opt>/         # LLVM bitcode archives for --release LTO
            libtsllvm_<comp>.a
          thinlto-<opt>/
            libtsllvm_<comp>.a
```

### Milestones in Phase 1
1. Decouple `worker.c` from `http.c` via a `tsi_http_leave_fn` hook so `core` has zero outgoing dependencies.
2. Filter `BORINGSSL_ASM` by target `(arch, os)` instead of compiling 60+ foreign-OS empty assembly files.
3. Add `RuntimeComponent` classification + IR/symbol-based demand selection in `runtime/units.rs` & `runtime/objects.rs` so each program builds/links only the component archives it reaches (`core` alone for CLIs/benchmarks/tsc-ts!).
4. Add in-process archive creation (`llvm::writeArchive` via `crates/llvm-backend`) eliminating external `ar` / `llvm-ar`.
5. Add `rustc`-style sysroot discovery (`TSLLVM_SYSROOT`, `<exe>/../lib/tsllvm`, `<exe>/sysroot`, `~/.cache/tsllvm/sysroot`) + `tsllvm sysroot` command to prebuild/inspect target sysroot archives (`.o` and LTO `.bc`) and support external-sysroot `build.rs` mode (`TSLLVM_PACK_RUNTIME=0`) for lean ~25 MB shipped binaries.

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

Break the 260K-line `crates/tsllvm` monolith into focused workspace crates with
enforced acyclic dependencies:
- `tsllvm-ty`: `Ty`, `Repr`, `Target`, layouts, ABI tables
- `tsllvm-mir`: MIR data model, verifier, reachability, `own::storage`, `own::count`, `own::cycles`, `integer`, `inline`, `coro`
- `checker`: TypeScript type checking (existing crate)
- `tsllvm-infer`: TypeScript-to-`Ty` lowering & representation selection
- `tsllvm-codegen`: MIR-CGU partitioning + direct `LLVMBuilderRef` codegen (uses `llvm-backend`)
- `tsllvm-driver`: CLI, `tsllvm.toml`, sysroot/cache/runtime archive management, test runner
