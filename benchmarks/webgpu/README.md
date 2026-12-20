# WebGPU frames, against Dawn's C ABI

`frames.ts` and `frames.c` draw the same triangle into a native window: one
uniform written a frame, one render pass, one draw, FIFO presentation. The C
program is the baseline the TypeScript one is measured against, and both print
the same three lines.

```sh
export FERRITS_DAWN_BUILD=/path/to/dawn/build
export FERRITS_DAWN_LIBRARY="$FERRITS_DAWN_BUILD/src/dawn/native/libwebgpu_dawn.so"

clang -std=c23 -O2 -g -Wall -Wextra -Wpedantic -Werror \
  -I"$FERRITS_DAWN_BUILD/gen/include" -Iruntime/vendor/sdl3/include \
  benchmarks/webgpu/frames.c \
  -L"$FERRITS_DAWN_BUILD/src/dawn/native" -Wl,-rpath,"$FERRITS_DAWN_BUILD/src/dawn/native" \
  -lwebgpu_dawn -lSDL3 -o /tmp/frames-native
FERRITS_WEBGPU_FRAMES=300 /tmp/frames-native

FERRITS_WEBGPU_FRAMES=300 target/release/ferrits run --release benchmarks/webgpu/frames.ts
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

# Animometer, against native Dawn and against Chrome

`animometer.ts`, `animometer.c` and `animometer.html` are the same benchmark
three ways: the WebGPU samples' `animometer`, which draws one triangle per
bind group and is a draw-call benchmark rather than a pixel one. The
TypeScript and the C draw into a native window through Dawn; the HTML is the
sample's own drawing code with its settings UI and perf overlay taken out,
and it posts its answer back to the server that served it.

```sh
export FERRITS_DAWN_BUILD=/path/to/dawn/build
export FERRITS_DAWN_LIBRARY="$FERRITS_DAWN_BUILD/src/dawn/native/libwebgpu_dawn.so"

clang -std=c23 -O2 -g -Wall -Wextra -Wpedantic -Werror \
  -I"$FERRITS_DAWN_BUILD/gen/include" -Iruntime/vendor/sdl3/include \
  benchmarks/webgpu/animometer.c \
  -L"$FERRITS_DAWN_BUILD/src/dawn/native" -Wl,-rpath,"$FERRITS_DAWN_BUILD/src/dawn/native" \
  -lwebgpu_dawn -lSDL3 -o /tmp/animometer-native

FERRITS_TRIANGLES=20000 FERRITS_FRAMES=360 /tmp/animometer-native
target/release/ferrits build --release benchmarks/webgpu/animometer.ts -o /tmp/animometer-ts
FERRITS_TRIANGLES=20000 FERRITS_FRAMES=360 /tmp/animometer-ts
```

**Measure the built binary, not `ferrits run`.** A `run` compiles and links
first, which is 42 billion instructions of compiler standing in front of a
program whose frame costs 74 million.

**Acquiring the texture is the wait and stays outside the clock.** FIFO
presentation makes `getCurrentTexture` block until the display is ready, which
is what `requestAnimationFrame` waits for in a page. Timing it puts a vertical
blank inside the number and every size reads a flat 16.6 ms.

## What it measured

An NVIDIA GeForce RTX 5090 on driver 610.57.04, Wayland, one 60 Hz display,
Chrome 153.0.8010.47, 20,000 triangles, which is 40,000 encoder calls a frame.
Instructions and processor time are both the slope between 120 and 360 frames,
so what a frame costs is separated from what starting costs. Chrome's figure
is the whole process tree, because its renderer only writes commands into a
wire buffer and Dawn encodes them in the GPU process.

| processor ms a frame | C and Dawn | this compiler | Chrome |
| --- | --- | --- | --- |
| a bind group per triangle | 4.66 | 5.75 | 6.17 |
| one dynamic offset per triangle | 4.96 | 5.89 | 6.50 |
| the pass recorded into a bundle | 2.32 | 2.56 | 2.42 |

| instructions a frame | C and Dawn | this compiler |
| --- | --- | --- |
| a bind group per triangle | 57.74M | 74.51M |
| one dynamic offset per triangle | 66.14M | 82.44M |
| the pass recorded into a bundle | 18.43M | 18.44M |

Those were the first reading. What the profile named, one thing at a time:

| a bind group per triangle | instructions a frame | against C |
| --- | --- | --- |
| C and Dawn | 57.73M | |
| first reading | 74.51M | +29.1% |
| `setBindGroup` allocates nothing where there are no offsets | 62.71M | +8.6% |
| the mode read out of the loop, as the C reads an enumeration | 62.03M | +7.4% |
| the runtime checks no range where no offsets were given | 61.19M | +6.0% |
| a `null` no longer ends a borrow | 60.25M | +4.4% |
| the converting half of `setBindGroup` moved out of it | 59.43M | +2.9% |

| all three settings | C and Dawn | this compiler | against C |
| --- | --- | --- | --- |
| a bind group per triangle | 57.73M | 59.43M | +2.9% |
| one dynamic offset per triangle | 66.14M | 73.88M | +11.7% |
| the pass recorded into a bundle | 18.43M | 18.44M | +0.1% |

**A bundle costs what C costs.** The per-triangle work happens once while the
bundle is recorded and the frame is one `executeBundles`, so what is left is
the binding's cost per call and nothing else.

**Four things were paying for it, and each was measured out.**

`setBindGroup`'s `dynamicOffsets` defaulted to `[]`, so every call allocated
an array and a `Uint32Array` over it: five per cent of the process's cycles
in `malloc`, `calloc` and `free`. The runtime copies the offsets it is handed
and keeps nothing, so a shared empty view serves every call that names none,
and a flag beside it says whether any were given, which is what lets the
runtime skip reading a range out of an array that is not there.

`x === null ? null : x.f` gave the local two definitions and
`mark_frozen_field_borrows` refuses a definition it cannot account for, so
every optional handle in the package was counted twice over: an increment, a
branch and a call to the release helper per read. A `null` owns nothing, so
it joins the borrow now, and `mark_held_field_borrows` asks the same question
of an array element rather than only of a parameter.

A method small enough to inline is worth more than the branch it saves.
Adding the conversion to `setBindGroup` stopped LLVM inlining it and cost
1.3M a frame, which moving that half into `_withOffsets` gave back.

**What the remaining 1.7M a frame is**, at 85 instructions a triangle: the
index bounds check, the `!` that asserts the element is there, the count on
the bind group itself, and the receiver's kind check inside the runtime
helper. Each is a thing the C does not do rather than a thing done slowly.

**One dynamic offset a triangle was 11.7 per cent above C**, which was the
conversion: a `number[]` of offsets was range-checked and written into a
`Uint32Array` per call, and the runtime then copied it out again. The array
now goes to `ts_gpu_set_bind_group_numbers` as it is, which checks each
entry as the `[EnforceRange] unsigned long` it is and narrows it straight
into the words Dawn reads; no table lowering was needed, a `number[]` being
a parameter the table already spells.

| one dynamic offset per triangle | instructions a frame | against C |
| --- | --- | --- |
| C and Dawn | 65.33M | |
| converted in TypeScript | 73.05M | +11.8% |
| converted by the runtime | 70.18M | +7.4% |

What is left there is the call's own work, about 65 instructions in the
helper and 60 in the loop body a triangle, against a C program whose loop
body is the Dawn call and nothing else.

All three hold sixty frames a second at every setting: the frame time is
16.67 ms on each, which is the display, and nothing dropped one.

**A bundle costs what C costs**, 18.44M against 18.43M, because the per-triangle
work happens once while the bundle is recorded and the frame is one
`executeBundles`. That is the whole of what the binding costs, stated the
other way round: the gap is per call and nothing else.

**A call costs about 840 instructions more than C's**, which over 20,000
`setBindGroup` and `draw` pairs is the 29 per cent. It is the checked
conversion of each argument from `double` and the receiver's kind check, the
same two things `frames.ts` measured at seventy instructions for a bare
`draw`.

**Chrome's own "Avg Javascript" is not this number.** It reads 0.79 ms against
our 5.75 because it measures writing 40,000 commands into a wire buffer and
not encoding them; the encoding is in the GPU process, outside its clock. Read
against the whole tree, which is the row above, Chrome costs more than either
native side.
