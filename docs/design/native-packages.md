# Native packages

A native package is a TypeScript package that bundles C, C++, or assembly
sources alongside a declarative `[native]` manifest in `ferrits.toml` and
typed `ferrits:native` declarations in a `.d.ts` file. `ferrits` compiles those
units with its own toolchain into content-addressed static archives, checks
the TypeScript declarations against the C headers while compiling, and links
the result into the program under the same LTO, dead-code stripping, sanitizer,
and target flags as the runtime itself.

This sits beside the two foreign-code boundaries the compiler already has, and
each answers a different need:

- **`node:ffi`** ([ffi.md](ffi.md)) calls into an existing shared library
  through `dlsym`. There is no static archive, no inlining across the call,
  and no WebAssembly target.
- **Node-API** ([napi.md](napi.md)) links prebuilt `.node` addons and speaks
  `napi_value`. It runs published Node addons unmodified, at the cost of
  dynamic handle boxing and thread-local `napi_env` bookkeeping.
- **Native packages** (`@ferrits/*` or any workspace / `node_modules` package)
  compile C/C++ directly into the binary with FatLTO inlining across the
  C/TypeScript boundary, zero dynamic marshalling, deterministic Perceus RC
  ownership via `NativeHandle`, and portable builds to native targets,
  `wasm32-wasip1`, and `wasm32-browser` — with no arbitrary build scripts.

The implementation is five pieces: `crates/ferrits-support/src/native_config.rs`
parses and validates `[native]` manifests; `crates/ferrits-core/src/loader.rs`
discovers active groups from the module graph and enforces `links` uniqueness;
`crates/ferrits-core/src/infer/decl.rs` extracts `NativeSig` signatures from
`ferrits:native` `.d.ts` bindings; `crates/ferrits-runtime/src/runtime/native.rs`
compiles units in parallel with `-MD -MF` caching and verifies ABI headers
with `clang -fsyntax-only`; and `runtime/include/ferrits.h` (`runtime/sdk.c`)
is the public C11/C23/C++17+ SDK. `crates/ferrits/tests/native_packages.rs`
holds the end-to-end and diagnostic tests.

## The `ferrits.toml` manifest

A package declares either one `[native]` table or an array of `[[native]]`
groups in `ferrits.toml`. Groups are activated only when the module graph
reaches a file inside that package, in consumer-before-provider link order.
Every path is relative to the package root and confined to it (absolute paths
and `..` escapes are rejected at config load); `sources` and `bindings` accept
explicit paths or single-directory `dir/*.ext` globs (recursive `**` is
refused).

```toml
[[native]]
name = "box2d-shim"
links = "box2d"
sources = ["c/shim.c"]
bindings = ["src/raw.d.ts"]
includes = ["c", "vendor/include", "vendor/src"]
abi-headers = ["c/box2d_abi.h"]
c-std = "gnu17"
unwind = true

[[native.override]]
when.os = ["linux"]
libs = ["m", "pthread"]

[[native.override]]
when.os = ["macos"]
libs = ["m"]

[[native]]
name = "box2d-vendor"
sources = ["vendor/src/*.c"]
includes = ["vendor/include", "vendor/src"]
c-std = "gnu17"
cflags = ["-w"]
```

The keys a group accepts:

| Key | Purpose |
|-|-|
| `name` | Archive and diagnostic name (defaults to the package name; distinct across `[[native]]`). |
| `links` | Globally unique native library claim across packages, preventing conflicting copies of the same C library in one link. |
| `symbol-prefix` | Prefix prepended to C symbol names unless a binding uses `Symbol<...>`. |
| `when` | Target/feature predicate (`environment`, `os`, `arch`, `abi`, `threads`, `debug`, `features`, `cpu-features`). |
| `sources` | C (`.c`), C++ (`.cc`, `.cpp`, `.cxx`, `.C`, `.mm`), GAS (`.s`, `.S`), or NASM (`.asm`) units. |
| `bindings` | `.d.ts` files whose `export declare function` entries bind C symbols via `ferrits:native`. |
| `includes`, `system-includes` | Package-relative `-I` and `-isystem` search directories (`<ferrits.h>` is always on `-I`). |
| `abi-headers` (`abi-header`) | C headers checked against `bindings` at compile time via `clang -fsyntax-only`. |
| `defines` | Preprocessor macros as `{ KEY = true \| false \| "val" \| 123 }` or `["KEY", "KEY=val"]`; `false` disables a base define in an override. |
| `c-std`, `cxx-std` | Language standards (defaults: `"c17"`, `"c++20"`). |
| `cflags`, `cxxflags`, `asflags` | Extra compiler/assembler flags for C, C++, and assembly units. |
| `unwind`, `exceptions`, `rtti` | Unwinding and C++ runtime flags (all default `false`; `unwind = true` adds `-fexceptions` on C so `ferrits_throw_*` unwinds cleanly through C frames). |
| `lto`, `sanitize`, `visibility` | Opt-out flags (`lto = true`, `sanitize = true`, `visibility = "hidden"` by default; `visibility` is `"hidden"` or `"default"`). |
| `libs`, `lib-dirs`, `frameworks`, `pkg-config`, `ldflags` | Linker inputs (`libs` omits `-l`; `frameworks` applies on macOS; `pkg-config` is refused on Wasm and requires `PKG_CONFIG_SYSROOT_DIR` or `PKG_CONFIG_LIBDIR` when cross-compiling). |
| `capabilities` | Host runtime capabilities requested by the package (currently `["window"]` for SDL3 headers and native window linking). |
| `browser-hosts` | JS host plugins for `wasm32-browser`: `[{ file = "...", wasm-modules = [...], headed = true }]`. |
| `unsupported` | Refuses compilation on matching targets with the given diagnostic message. |
| `[[native.override]]` | Additive target- or feature-conditional overrides, each requiring a `when` table. |

**Manifest validation (`native_config.rs`).** `crates/ferrits-support/src/native_config.rs`
validates every `ferrits.toml` `[native]` / `[[native]]` section at load time
before invoking clang, failing with file- and key-qualified diagnostics on:

- **Group structure and identifiers:** duplicate `name` across `[[native]]`
  groups; empty groups declaring no `sources`, `bindings`, link flags,
  `capabilities`, `browser-hosts`, `unsupported`, or `override` entries
  (suppressed when an earlier key in the same group already errored); and empty
  or whitespace-containing `name`, `links`, or `symbol-prefix` values.
- **Language standards and macros:** empty, whitespace-containing, or
  `-std=`-prefixed `c-std` / `cxx-std` strings; C++ standards (e.g. `"c++20"`)
  mistakenly placed in `c-std`; invalid or `-D`-prefixed C macro identifiers in
  `defines`; and `-l`-prefixed or malformed library names in `libs`.
- **Paths and globs:** empty paths, absolute paths, `..` escapes outside the
  package root, recursive `**` or multi-`*` wildcards, unmatched globs, missing
  `sources` / `bindings` / `abi-headers` / `browser-hosts.file` files, and
  missing or non-directory `includes` / `system-includes` / `lib-dirs`.
- **Target predicates and metadata:** missing `when` on `[[native.override]]`,
  unknown `when.environment` / `when.os` / `when.arch` values, `visibility`
  other than `"hidden"` or `"default"`, unknown `capabilities` (supported:
  `window`), and empty or whitespace-containing `browser-hosts.wasm-modules`.

**Inspecting resolved manifests (`ferrits config`).** Running
`ferrits config [--target=...] [--features=...] <entry.ts>` evaluates every
reachable package's `[native]` / `[[native]]` groups and `[[native.override]]`
rules for the selected target and prints a `"native"` array alongside
`"target"`, `"debug"`, and `"packages"`. Each entry reports `package`, `name`,
`links`, `root`, `sources`, `bindings`, `cStd`, `cxxStd`, `unwind`, `lto`,
`libs`, `frameworks`, `capabilities`, `abiHeaders`, and `browserHosts` —
making cross-target overrides and active ABI headers inspectable without
compiling.

**Caching and invalidation.** Every compiled object is cached under
`<cache>/native/units/` keyed by the toolchain, target flags, normalized `-I`
paths, source bytes, and every header recorded in the unit's `clang -MD -MF`
depfile (full content hash for package and SDK headers, `(path, size, mtime)`
for system headers). Editing a local header without touching any `.c` or `.ts`
file invalidates only the units that included it, and watched paths feed
directly into `--watch` and `ferrits test`. Units compile in longest-processing-time
order across available cores with lock-file coordination across concurrent
builds, and `-ffile-prefix-map` normalizes paths for reproducible archives.

## The TypeScript and C boundary

A binding file listed in `bindings` imports transparent type aliases from
`"ferrits:native"` (`lib/native.d.ts`). Standard TypeScript tooling (`tsc`,
editors) sees ordinary JS types (`number`, `bigint`, `string`, `Float32Array`,
`NativeHandle`, `Promise<T>`), while `ferrits` reads the alias names and lowers
every call to a direct LLVM `call` against the C symbol.

### ABI types

| `ferrits:native` | TypeScript type | C ABI | Notes |
|-|-|-|-|
| `i8`, `u8`, `i16`, `u16`, `i32`, `u32` | `number` | `int8_t`..`uint32_t` | Held in GPRs (`Repr::Int`); `signext`/`zeroext` on narrow widths. |
| `i53` | `number` | `int64_t` | Unboxed 64-bit integer held as JS `number` (`Repr::Int` -> `i64`). |
| `i64`, `u64`, `isize`, `usize` | `bigint` | `int64_t`, `uint64_t`, `ptrdiff_t`, `size_t` | Exact 64-bit / pointer-width integers. |
| `f32`, `f64`, `bool` | `number`, `boolean` | `float`, `double`, `bool` | Direct scalar register passing. |
| `raw_ptr` | `bigint \| null` | `void *` | Raw address (`null` is `NULL`). |
| `cstr` | `string` | `const char *` | Parameter-only; borrowed, zero-copy for literals and flat strings. |
| `u8_slice`, `i8_slice`, `u16_slice`, `i16_slice`, `u32_slice`, `i32_slice`, `u64_slice`, `i64_slice`, `f32_slice`, `f64_slice` | matching `TypedArray` | `(T *ptr, size_t len)` | Parameter-only; **expands to two C ABI arguments**. When `len == 0`, `ptr` is `NULL` (use `ferrits_memcpy` for UBSan safety). |
| `ts_str`, `ts_*_array`, `ts_str_array`, `ts_num_array`, `ts_arraybuffer` | `string`, `TypedArray`, `string[]`, `number[]`, `ArrayBuffer` | opaque `<ferrits.h>` handles | Borrowed in; owned (`+1` RC) when returned. |
| `ts_ext` / `NativeHandle` | `NativeHandle` | `ferrits_ext` | RC-managed opaque handle with type tag and finalizer. |
| `ts_promise<T>` | `Promise<T>` | `ferrits_promise` | Return-only; settled on the event loop thread via `ferrits_deferred`. |

### Effect and ABI modifiers

By default (`NativeFlags::DEFAULT` in `crates/ferrits-core/src/ty.rs`), a
native function is assumed `nounwind` and `nocallbacks` (`NOUNWIND |
NO_CALLBACKS`), and pointer/slice parameters are `nocapture` and mutable.
That default lets escape analysis keep caller objects on the stack and lets
LLVM optimize across calls without unnecessary landing pads. Wrappers in
`ferrits:native` relax or tighten that contract per parameter or return type:

- `Readonly<T>` (parameter): marks a pointer or slice parameter `readonly`.
- `Captures<T>` (parameter): clears `nocapture` when C retains the pointer
  past the call.
- `Pure<Ret>`: `memory(none) willreturn nounwind`.
- `Readonly<Ret>`: `memory(read) willreturn`.
- `Throws<Ret>`: clears `NOUNWIND` so `try`/`catch` catches exceptions raised
  by `ferrits_throw_*` (set `unwind = true` in `ferrits.toml` for C units that
  throw or sit on the unwind path).
- `Callbacks<Ret>`: clears both `NO_CALLBACKS` and `NOUNWIND` when C re-enters
  TypeScript callbacks.
- `Symbol<"c_name", Ret>`: binds to an explicit C linker symbol name instead
  of the TypeScript function name (with `symbol-prefix`, if any).
- `Refused<"reason">`: turns any reachable call into a compile-time error
  naming the reason.

### Perceus RC ownership and `NativeHandle`

`runtime/include/ferrits.h` exposes zero internal runtime struct layouts.
Long-lived C/C++ resources (a physics world, a compression context, a decoder)
cross the boundary as a `ferrits_ext` (`NativeHandle` in TypeScript):

- `ferrits_ext_alloc(bytes, &tag, finalizer, hint, &out_ptr)` allocates the
  payload inline inside a reference-counted handle; `ferrits_ext_new` wraps an
  externally allocated pointer.
- `ferrits_ext_get(handle, &tag)` validates the `ferrits_type_tag` pointer and
  returns the payload pointer (or `NULL` on tag mismatch or after detach).
- When the last TypeScript reference goes out of scope — normally or along an
  unwind path — Perceus drops the handle and invokes `finalizer(ptr, hint)`
  deterministically. `ferrits_ext_detach` transfers ownership back to C;
  `ferrits_ext_retain` and `ferrits_ext_release` manage C-side references.
- External byte buffers follow the same model via
  `ferrits_arraybuffer_external(data, byte_len, finalize, ctx)`, and work
  offloaded to threads settles promises back on the loop thread via
  `ferrits_work_submit`, `ferrits_loop_post`, and `ferrits_async_*`.

## Compile-time ABI verification

A stale `.d.ts` declaration against a changed C prototype would otherwise turn
into a silent ABI mismatch at link time. When a `[native]` group sets
`abi-headers`, `verify_native_abi` in
`crates/ferrits-runtime/src/runtime/native.rs` synthesizes a C11 probe file
that includes `<ferrits.h>` and every declared header, emits `#line` directives
pointing at each `.d.ts` declaration, and runs `clang -fsyntax-only` with:

- `-Werror=incompatible-function-pointer-types`
- `-Werror=incompatible-pointer-types`
- `-Werror=implicit-function-declaration`
- `-Werror=int-conversion`

Functions whose parameters have a single C spelling assign `&symbol` to a
typed `static` function pointer. Functions with slice or raw-pointer
parameters (where C may write `T *` or `const T *`) check every valid
const/mutable combination in a C11 `_Generic` expression (up to 4 multi-spelling
parameters; beyond that, call-site argument compatibility plus `_Generic`
return-type checking). Verification runs during `ferrits check` as well as
`build` and `run`, and its `.ok` marker is cached by header content via
`-MD -MF`.

## Performance architecture and measurements

Three compiler and binding mechanisms together close the gap between TypeScript
calling into a native package and direct C compiled with `clang -O3 -flto`:

1. **Automatic `-DNDEBUG` on release builds.** `common_preprocessor_flags` in
   `crates/ferrits-runtime/src/runtime/native.rs` passes `-DNDEBUG` whenever the
   optimization level is `-O2`, `-O3`, `-Os`, or `-Oz` (unless the package
   defines `NDEBUG` explicitly or passes `-UNDEBUG`). In C libraries such as
   Box2D and Box3D whose inner loops guard accesses with `B2_ASSERT`, stripping
   debug assertions removes assertion branches and brings shim wrappers below
   LLVM's FatLTO inlining threshold, so C accessors inline directly into the
   TypeScript caller.
2. **Unboxed 53-bit generational handles and `restrict` out-slices.** For
   high-frequency sub-objects (bodies, shapes, joints), allocating a
   `ferrits_ext` per object adds heap traffic and RC work even when the parent
   world already owns their storage. `@ferrits/box2d` and `@ferrits/box3d` keep
   only the `World` as an RC-managed `NativeHandle` (guaranteeing deterministic
   teardown) and pack `(index1: 30b, world0: 7b, generation: 16b)` into an
   unboxed `i53` (`number`, lowered as `i64` in GPRs). A direct
   `_Atomic(b2World *)` table indexed by `world0` validates world liveness,
   index bounds, and generation in one lookup without stride multiplies, and
   `float * restrict out` out-slices let LLVM prove output stores do not alias
   internal physics buffers once inlined.
3. **Sound MIR-level `TypedArray` header hoisting.** Rather than emitting
   unsound `!invariant.load` metadata on `TypedArray` headers,
   `crates/ferrits-core/src/own/effects.rs` tracks `Effect::ViewHeaders` over a
   strict allowlist of runtime helpers (`runtime_preserves_view_headers`, plus
   `Pure`/`Readonly`/`NoReturn` helpers and native calls that cannot detach or
   resize a `TypedArray`). `hoist_view_headers` in
   `crates/ferrits-core/src/facts.rs` hoists `(len, data)` loads into
   `cached_view` aliases out of natural loops into preheaders and across
   strictly dominated acyclic regions (for example, a native slice call
   followed by bounds-checked element reads), and `crates/ferrits/src/emit.rs`
   reuses the cached pointer and length directly without reloading the header
   on every iteration.

Measured on `@ferrits/box2d` (Box2D v3.3.0) and `@ferrits/box3d` (Box3D v0.2.0)
under `--release` against direct `clang -O3 -flto` C on the same scenes:

| Workload | `ferrits` (`--release`) | Direct C (`clang -O3 -flto`) | Notes |
|-|-|-|-|
| Box2D 300-step simulation | 14.05 ms | 15.12 ms | Full FatLTO across C/TS |
| Box3D 300-step simulation | 7.91 ms | 8.07 ms | Full FatLTO across C/TS |
| Box2D 20k raycasts | 1.55 ms | 1.52 ms | Unboxed `i53` handle + `f32_slice` out |
| 500k `getPositionInto` (Box2D) | 0.85 ms | — | Full generational + bounds checks every call |
| 500k `getPositionInto` (Box3D) | 1.02 ms | — | Full generational + bounds checks every call |

## First-class native packages

Five first-class native packages live under [`packages/`](../../packages/README.md)
and exercise the full matrix of desktop, WASI, and browser targets:

- **`@ferrits/raylib`** (raylib 6.1-dev + raygui 5.0): 2D/3D graphics, input,
  audio, and immediate-mode GUI using two `[[native]]` groups (`raylib-shims`
  with `unwind = true` + `abi-headers`, and `raylib-vendor` with `-w`),
  requesting `capabilities = ["window"]` on desktop Linux/macOS, registering
  `browser/raylib-host.js` on `wasm32-browser`, and refusing `wasm32-wasip1`
  via `unsupported`.
- **`@ferrits/box2d`** (Box2D v3.3.0) and **`@ferrits/box3d`** (Box3D v0.2.0):
  2D and 3D rigid-body physics pairing RC-managed `World` handles with unboxed
  `i53` generational handles and `f32_slice` out-buffers; OS-specific `libs`
  (`m`, `pthread`) are gated inside `[[native.override]]` so the same packages
  build for native FatLTO and `wasm32`.
- **`@ferrits/lz4`** (LZ4 v1.10.0): ultra-fast lossless block and framed
  compression over pure C11 (`c-std = "c11"`, `defines = { LZ4_FREESTANDING = "0" }`)
  with zero OS syscalls and zero C-side heap allocation. The hot path uses the
  **zero-alloc slice-to-slice pattern** — `compressInto(src, dst, acceleration?)`,
  `decompressInto(src, dst)`, and `decompressPartialInto(src, dst, targetSize)`
  operate directly on caller-owned `Uint8Array` slices (`Readonly<u8_slice>` +
  `u8_slice`) with `restrict` pointers and `FERRITS_UNLIKELY` bounds guards in
  C, while `compress`, `decompress`, `compressFrame`, and `decompressFrame`
  provide allocating convenience wrappers on top. Because `lz4.c` with
  `LZ4_FREESTANDING = "0"` relies only on standard C freestanding/libc memory
  primitives and no OS headers, the exact same manifest builds unmodified on
  Linux, macOS, `wasm32-wasip1`, and `wasm32-browser` under FatLTO.
- **`@ferrits/stb_image`** (`nothings/stb` — `stb_image` v2.34,
  `stb_image_write` v1.19, `stb_image_resize2` v2.51): zero-OS-dependency
  PNG/JPEG/BMP/TGA decode, PNG/BMP/TGA/JPEG encode, and RGBA image resizing.
  It follows the same **zero-alloc slice-to-slice pattern** on hot pixel
  buffers (`decodeRGBAInto`, `resizeRGBAInto`, alongside `encodePNG` and
  allocating decode helpers) so callers can reuse `Uint8Array` framebuffers
  across decode/resize passes without per-frame allocations. Compiling with
  `STBI_NO_STDIO` and `STBI_WRITE_NO_STDIO` (plus `STBI_NO_THREAD_LOCALS` on
  `__wasm__` and callback-based in-memory encoding) removes all `FILE *` / OS
  filesystem dependencies, while `STB_IMAGE_STATIC`, `STB_IMAGE_WRITE_STATIC`,
  and `STB_IMAGE_RESIZE_STATIC` keep `stbi_*` / `stbir_*` symbols TU-local so
  `@ferrits/stb_image` links alongside `@ferrits/raylib` without symbol
  collisions and builds identically for native FatLTO, `wasm32-wasip1`, and
  `wasm32-browser`.

See [`packages/README.md`](../../packages/README.md) for the full package
comparison table, usage examples, and integration test commands.

## Authoring a new native package

1. **Package layout (`package.json`).** Set `"type": "module"` and expose the
   shaped TypeScript API at `"."` (and optionally `"./raw"` pointing at the
   `.d.ts` bindings so callers can escape to the raw layer).
2. **Manifest (`ferrits.toml`).** Declare `[native]` or `[[native]]` with
   distinct `name`s, a unique `links` name if wrapping a C library, `sources`,
   `bindings`, `includes`, `abi-headers`, and `c-std` / `cxx-std`. Set
   `unwind = true` on any C group whose functions call `ferrits_throw_*` or
   invoke callbacks that may throw. Keep vendor sources in a separate
   `[[native]]` group when they need warning suppression (`cflags = ["-w"]`)
   distinct from the shim.
3. **C/C++ shim and ABI header.** Include `<ferrits.h>`, keep the ABI header
   clean C11 so `verify_native_abi` parses it cleanly, manage owning roots with
   `ferrits_ext` + finalizers, and use unboxed `i53` generational handles for
   hot sub-objects. Use `restrict` on output slices, guard zero-length slices
   with `ferrits_memcpy`, and annotate error paths with `FERRITS_UNLIKELY`.
4. **TypeScript bindings and shaped layer.** Write `export declare function`
   signatures using `ferrits:native` aliases (`i32`, `f32`, `i53`, `*_slice`,
   `ts_ext`, `ts_str`, `ts_promise<T>`), adding `Readonly`, `Pure`, `Throws`,
   `Callbacks`, `Captures`, `Symbol`, or `Refused` accurately. Wrap raw calls
   in idiomatic TypeScript classes/functions in `src/index.ts`.
5. **WASI (`wasm32-wasip1`) portability.** Gate OS-specific `libs`,
   `frameworks`, and `pkg-config` inside `[[native.override]]` with
   `when.os = ["linux"]` / `["macos"]` so WASI builds never pull in `-lpthread`
   or host libraries. Avoid unguarded POSIX/pthreads calls (or gate them with
   `when.threads = true`). If a package genuinely requires a browser or desktop
   display, refuse WASI explicitly via `when.environment = ["wasi"]` +
   `unsupported = "..."`.
6. **Browser (`wasm32-browser`) portability.** Add a `[[native.override]]`
   with `when.environment = ["browser"]` for browser-specific defines or
   includes, and register any required JS import provider in `browser-hosts`
   (`{ file = "...", wasm-modules = [...], headed = true/false }`). Keep hot
   loops non-blocking and drive frame pacing through `ferrits_loop_frame_gap`.
7. **Verification.** Run `ferrits check` (executes `abi-headers` verification),
   `ferrits run --rc-check` in both `-O1` and `--release` (verifies zero leaks
   under FatLTO), `ferrits run --sanitize` (ASan + UBSan across both TS and C
   units), and `ferrits build --target wasm32-wasip1 --release` /
   `--target wasm32-browser` where supported.
