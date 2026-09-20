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
the slope is the frame, the intercept is everything before the loop.

| | frames presented | per frame | before the loop |
| --- | --- | --- | --- |
| `frames.c` | 360 of 360 | 170.5k | 222.3M |
| `frames.ts` | 360 of 360 | 190.5k | 236.2M |

Presentation is at parity: every frame the program draws reaches the surface.
Before presentation moved to the end of the turn that acquired the texture, a
program drawing once per frame presented 31 of 60.

Opening a window alone is 29.1M instructions against the 28.1M an SDL window
costs in C. It was 206M until the gamepad subsystem stopped being part of
opening one: SDL enumerates every device udev knows about when that subsystem
starts, which is 173M instructions on this machine and is what
`new Window({ gamepads: true })` now asks for.

What is left is 20k instructions a frame, around twelve per cent. A single
triangle is not a draw-call-bound workload, so neither number generalises to a
renderer; the encoding path is where the remaining difference is, and hoisting
the render pass descriptor out of the loop accounts for about 6k of it.
