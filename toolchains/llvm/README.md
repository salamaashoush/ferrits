# Private LLVM numeric backend

`numeric.patch` applies to LLVM **22.1.8**, tag `llvmorg-22.1.8`, commit
`ca7933e47d3a3451d81e72ac174dcb5aa28b59d1`. It changes the backend generally,
without recognizing a library, game or benchmark. It is an optional private
toolchain, not a claim that ferrits has reached Rust performance parity.

The patch contains two independent changes and three test files:

- Refresh dominator and loop analyses after division bypass, before removing
  empty blocks. This preserves loop preheaders and invariant-code hoisting.
- Lower ordinary vector integer division/remainder with elements up to 32 bits
  through exact floating-point conversions and division, with matching X86
  costs. Constant divisors retain their existing lowering. Hardware, type
  legality, partial-extraction and strict-FP guards remain in place. Unsigned
  i32 requires AVX2 outside the strict SAE path. Masked operations and i64
  lowering/cost changes are not included. No fast-math flags are introduced.

The analysis fix follows the invariant restored by LLVM commit
[`227edfb2f406e835b8ec91f0fce44d4f344a808c`](https://github.com/llvm/llvm-project/commit/227edfb2f406e835b8ec91f0fce44d4f344a808c),
using a small analysis rebuild instead of its broader dominator-update refactor.
Vector lowering originated in
[`2e3553def14cbc819013c107ff3edd4fb08e348c`](https://github.com/llvm/llvm-project/commit/2e3553def14cbc819013c107ff3edd4fb08e348c).
The bounded adaptation uses the guards in source snapshot
`2d57805c92fb15e0a6c7c2f76d1927fbe3d3522a`; its costs come from
[`6c68a1661af7dce1f121fd20dfce72f4ddc4afc9`](https://github.com/llvm/llvm-project/commit/6c68a1661af7dce1f121fd20dfce72f4ddc4afc9).
LLVM's Apache-2.0 WITH LLVM-exception license and source headers are retained.

## Build without replacing system tools

Run from the ferrits repository root. The configuration matches the verified
Linux x86-64 build: host Clang/lld 22.1.8, CMake, Ninja, Python 3, and binutils
headers including `/usr/include/plugin-api.h`. Eight compile jobs and one
link job were used on a 64 GiB machine; lower concurrency if necessary.

```sh
ferrits_root=$(pwd)
mkdir -p "$ferrits_root/target"
llvm_numeric_root=$(mktemp -d "$ferrits_root/target/llvm-numeric.XXXXXX")
git clone --depth 1 --filter=blob:none --sparse --branch llvmorg-22.1.8 \
  https://github.com/llvm/llvm-project.git "$llvm_numeric_root/source"
git -C "$llvm_numeric_root/source" sparse-checkout set llvm clang cmake third-party
test "$(git -C "$llvm_numeric_root/source" rev-parse HEAD)" = \
  ca7933e47d3a3451d81e72ac174dcb5aa28b59d1
git -C "$llvm_numeric_root/source" apply --check "$ferrits_root/toolchains/llvm/numeric.patch"
git -C "$llvm_numeric_root/source" apply "$ferrits_root/toolchains/llvm/numeric.patch"

cmake -S "$llvm_numeric_root/source/llvm" -B "$llvm_numeric_root/build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_C_COMPILER=/usr/bin/clang \
  -DCMAKE_CXX_COMPILER=/usr/bin/clang++ \
  -DCMAKE_INSTALL_PREFIX="$llvm_numeric_root/install" \
  -DLLVM_ENABLE_PROJECTS=clang \
  -DLLVM_TARGETS_TO_BUILD=X86 \
  -DLLVM_ENABLE_RTTI=ON \
  -DLLVM_ENABLE_ASSERTIONS=OFF \
  -DLLVM_ENABLE_LTO=OFF \
  -DLLVM_INCLUDE_EXAMPLES=OFF \
  -DLLVM_INCLUDE_BENCHMARKS=OFF \
  -DLLVM_INCLUDE_TESTS=ON \
  -DLLVM_BUILD_UTILS=ON \
  -DLLVM_BINUTILS_INCDIR=/usr/include \
  -DLLVM_USE_LINKER=lld \
  -DLLVM_PARALLEL_COMPILE_JOBS=8 \
  -DLLVM_PARALLEL_LINK_JOBS=1 \
  -DLLVM_PARALLEL_TABLEGEN_JOBS=2
ninja -C "$llvm_numeric_root/build" -j 8 \
  clang clang-resource-headers LLVMgold llc opt FileCheck count not llvm-config
```

No installation is needed. Use the absolute private Clang path and a fresh
cache for this backend; never reuse a cache populated by a different patched
binary at the same path:

```sh
export FERRITS_CLANG="$llvm_numeric_root/build/bin/clang"
export FERRITS_CACHE_DIR="$llvm_numeric_root/cache"
```

Clang's LTO link must select this build's `build/lib/LLVMgold.so`, not the
system plugin. Inspect the driver's `-###` output for a fat-LTO link before
comparing binaries. Keep normal target settings such as `x86-64-v2`; the
patch does not require forced vector widths or disabled division features.

## Verification and limits

Run the self-contained backend regressions:

```sh
"$llvm_numeric_root/build/bin/llvm-lit" -v -j 4 \
  "$llvm_numeric_root/source/llvm/test/CodeGen/X86/bypass-div-preserve-preheader.ll" \
  "$llvm_numeric_root/source/llvm/test/CodeGen/X86/vector-div-exact-fp.ll"
```

For an independent arithmetic oracle, compile the C checker with an unpatched
Clang at `-O0`, then link it with the candidate-generated operations:

```sh
vector_test="$llvm_numeric_root/source/llvm/test/CodeGen/X86/vector-div-exact-fp.ll"
/usr/bin/clang -O0 -c \
  "$llvm_numeric_root/source/llvm/test/CodeGen/X86/Inputs/vector-div-exact-check.c" \
  -o "$llvm_numeric_root/oracle.o"
"$llvm_numeric_root/build/bin/llc" -filetype=obj -mtriple=x86_64-linux-gnu \
  -mattr=+sse2 "$vector_test" -o "$llvm_numeric_root/vector-sse2.o"
/usr/bin/clang -no-pie "$llvm_numeric_root/oracle.o" "$llvm_numeric_root/vector-sse2.o" \
  -o "$llvm_numeric_root/check-sse2"
"$llvm_numeric_root/check-sse2"
```

The checkpoint's independent oracle passed 12,462,144 checks each for SSE2,
AVX2 and fat-LTO builds. It covers signed/unsigned 8/16/32-bit arithmetic,
24-bit bounded operands, strict-FP fallback, constants and partial-lane uses.
The preheader CFG/assembly regression passed, as did four related LLVM 22
preheader/division-bypass tests. These results do not establish full LLVM
test-suite compatibility or performance parity.

Unmodified newer upstream tests were also checked, not rewritten to pass:
seven selected files produced **one pass and six failures**, with no skips.
Running all 42 original RUN lines individually produced five passes and 37
failures. The signed 128-bit-vector file passed all five feature runs. The
remaining codegen failures concern unsupported masked intrinsics and eight
constant-division functions whose SSE2 assembly matches the saved LLVM 22
baseline exactly. Cost-test failures include intentionally omitted i64 costs
and older scalar constant-division costs. A separate audit compared 4,020
upstream cost rows for elements up to 32 bits: 3,756 matched; all 264
differences concerned scalar constant division/remainder, not variable
divisors or the supported strict-FP rows. Those failing upstream copies are
not included as purported passing tests in this patch.

The local evidence is under `target/llvm-vector-div.GAHand/`, including
`upstream-tests.json`, `upstream-all-runs.json`,
`upstream-cost-row-normalized.json`, and `upstream-baseline-comparison.json`.
Earlier preheader evidence is under `target/llvm-preheader.ANkvVb/`.
These ignored artifacts are not required to apply or rebuild the patch.

A read-only patch integrity check can use the private source clone's pristine
index without disturbing its patched working files:

```sh
git -C "$llvm_numeric_root/source" diff --cached --quiet HEAD
git -C "$llvm_numeric_root/source" apply --check --cached \
  "$ferrits_root/toolchains/llvm/numeric.patch"
```

Both commands passed when this patch was packaged. They verify applicability
against the pinned source, not program correctness. Re-run the relevant
compiler/runtime gates after changing the compiler or backend, and run
performance measurements only while builds and tests are idle.
