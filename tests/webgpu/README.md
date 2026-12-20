# WebGPU checks

The TypeScript fixtures use the same `ferrits:webgpu` API on desktop and in the
browser. They require an adapter and fail if none is available.

```sh
export FERRITS_DAWN_LIBRARY="$FERRITS_DAWN_BUILD/src/dawn/native/libwebgpu_dawn.so"
target/release/ferrits run --release --rc-check tests/webgpu/buffers.ts
target/release/ferrits run --release --rc-check tests/webgpu/compute.ts
target/release/ferrits run --release --rc-check tests/webgpu/lifetimes.ts
target/release/ferrits run --release --rc-check tests/webgpu/validation.ts
FERRITS_WEBGPU_SOFTWARE=1 target/release/ferrits run --target wasm32-browser --rc-check tests/webgpu/compute.ts
```

`FERRITS_WEBGPU_SOFTWARE=1` opts the isolated headless Chromium test process into
SwiftShader WebGPU. It adds `--enable-unsafe-webgpu` and selects the software
adapter; it does not change the user's browser profile or graphics settings.
This is a testing configuration, not a hardware performance measurement. The
default launcher does not enable experimental WebGPU. Chromium documents its
[headless WebGPU configuration](https://developer.chrome.com/blog/supercharge-web-ai-testing).

`buffers.ts` checks typed-array offsets, readback, mapping and protected
transfers. `compute.ts` compiles WGSL, binds storage, dispatches directly and
indirectly, and checks every output word. `lifetimes.ts` checks dropped range
reservations, mapped writes, cancellation and destruction. `validation.ts`
checks descriptor conversions and error classes. The same commands can select
any fixture on either target; native `--sanitize` adds address/UB checks.

## Standalone Dawn ABI

This standalone C ABI test requires a built Dawn shared library and a Vulkan
adapter. It checks buffer upload, command submission, exact readback, validation
error scopes and handle cleanup. It does not establish TypeScript API coverage.

From the repository root, set `FERRITS_DAWN_BUILD` to the Dawn build directory:

```sh
test_dir=$(mktemp -d)
clang -std=c23 -O1 -g -Wall -Wextra -Wpedantic -Wconversion -Werror \
  -I"$FERRITS_DAWN_BUILD/gen/include" tests/webgpu/native.c \
  -L"$FERRITS_DAWN_BUILD/src/dawn/native" \
  -Wl,-rpath,"$FERRITS_DAWN_BUILD/src/dawn/native" \
  -lwebgpu_dawn -o "$test_dir/webgpu-native"
"$test_dir/webgpu-native"
```

Callbacks use `AllowProcessEvents`, with a five-second deadline per operation and
a thirty-second process deadline. Missing adapters or unexpected errors fail
the test; no Null backend or silent skip is accepted.
