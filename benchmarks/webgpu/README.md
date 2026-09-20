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

## What 300 frames measured

An NVIDIA GeForce RTX 5090 on driver 610.57.04, Wayland, one 60 Hz display,
instructions counted with `perf stat -e instructions,cycles`:

| | frames presented | rate | instructions per frame |
| --- | --- | --- | --- |
| `frames.c` | 300 of 300 | 60.3 fps | 901k |
| `frames.ts` | 300 of 300 | 59.8 fps | 1,695k |
| `nextFrame` alone, drawing nothing | 300 | 60.0 fps | 700k |

Presentation is at parity: every frame the program draws reaches the surface.
Before presentation moved to the end of the turn that acquired the texture, a
program drawing once per frame presented 31 of 60.

The instruction counts are one program's, not a claim about the binding as a
whole. Their shape is what they are for: 700k of the TypeScript program's
1,695k are the frame wait itself, which is `tsllvm:window` rather than
anything WebGPU, leaving roughly 995k against the C program's 901k for the
same encoding work. The window provider is therefore where the next
measurement belongs; a single triangle is also not a draw-call-bound workload,
so neither number generalises to a renderer.
