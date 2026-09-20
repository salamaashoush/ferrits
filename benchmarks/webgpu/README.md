# WebGPU frames, against Dawn's C ABI

`frames.ts` and `frames.c` draw the same triangle into a native window: one
uniform written a frame, one render pass, one draw, FIFO presentation. The C
program is the baseline the TypeScript one is measured against, and both print
the same three lines.

```sh
export TSLLVM_DAWN_BUILD=/path/to/dawn/build
export TSLLVM_DAWN_LIBRARY="$TSLLVM_DAWN_BUILD/src/dawn/native/libwebgpu_dawn.so"

clang -std=c23 -O2 -g -Wall -Wextra -Wpedantic -Werror \
  -I"$TSLLVM_DAWN_BUILD/gen/include" -Iruntime/vendor/sdl3/include \
  benchmarks/webgpu/frames.c \
  -L"$TSLLVM_DAWN_BUILD/src/dawn/native" -Wl,-rpath,"$TSLLVM_DAWN_BUILD/src/dawn/native" \
  -lwebgpu_dawn -lSDL3 -o /tmp/frames-native
TSLLVM_WEBGPU_FRAMES=300 /tmp/frames-native

TSLLVM_WEBGPU_FRAMES=300 target/release/tsllvm run --release benchmarks/webgpu/frames.ts
```

The display paces both, so the rate says only that neither missed a vertical
blank. What the comparison is about is the other two numbers.

## What it measured

An NVIDIA GeForce RTX 5090 on driver 610.57.04, Wayland, one 60 Hz display,
instructions counted with `perf stat -e instructions`. Running each program at
120 and at 360 frames separates what a frame costs from what starting costs:
the slope is the frame, the intercept is everything before the loop. Running
it again at 2,000 draw calls a frame separates the frame from the call.

| | before the loop | per frame | per draw call |
| --- | --- | --- | --- |
| `frames.c` | 223.3M | 167.4k | 980 |
| `frames.ts` | 236.7M | 185.3k | 1,050 |

Both present every frame they draw: 360 of 360, no texture reused. Before
presentation moved to the end of the turn that acquired the texture, a program
drawing once per frame presented 31 of 60.

A draw call through the binding costs seventy instructions more than the C one,
which is the checked conversion of four counts from `double` and the receiver's
kind check. A frame costs eighteen thousand more, and the binding's own code is
about five per cent of the frame's instructions; the rest is Dawn and the
driver, which both programs share.

Opening a window is 29.1M instructions against the 28.1M an SDL window costs in
C. It was 206M until the gamepad subsystem stopped being part of opening one:
SDL enumerates every device udev knows about when that subsystem starts, which
is 173M instructions here and is what `new Window({ gamepads: true })` now asks
for.
