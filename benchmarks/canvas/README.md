# Canvas 2D, against Skia in C++

`shapes.ts` and `shapes.cc` draw the same frame into a 1024 by 768 canvas
with no window: 4,000 circles built with `arc` and filled, a rectangle for
every eight, and forty strings shaped the way `fillText` shapes them. The
C++ is the same draws against Skia Graphite and Dawn directly, which is the
program a C++ author would write, and the baseline the TypeScript is
measured against. Nothing paces either: there is no display.

```sh
export TSLLVM_DAWN_BUILD=/path/to/dawn/build
export TSLLVM_DAWN_LIBRARY="$TSLLVM_DAWN_BUILD/src/dawn/native/libwebgpu_dawn.so"
export TSLLVM_SKIA_LIBRARY=/path/to/libtsllvm_skia.so
SKIA=~/Workspace/vendor/skia; OUT=target/skia-graphite

clang++ -std=c++20 -O2 benchmarks/canvas/shapes.cc \
  -I "$SKIA" -I "$TSLLVM_DAWN_BUILD/gen/include" -I ~/Workspace/vendor/dawn/include \
  -Wl,--start-group $OUT/libskia.a $OUT/libskshaper.a $OUT/libskunicode_icu.a \
    $OUT/libskunicode_core.a -Wl,--end-group \
  -L "$TSLLVM_DAWN_BUILD/src/dawn/native" -Wl,-rpath,"$TSLLVM_DAWN_BUILD/src/dawn/native" \
  -lwebgpu_dawn -lfontconfig -lfreetype -licuuc -licui18n -o /tmp/shapes-native
target/release/tsllvm build --release benchmarks/canvas/shapes.ts -o /tmp/shapes-ts

for f in 40 120; do
  TSLLVM_FRAMES=$f perf stat -e instructions:u,cycles:u /tmp/shapes-native
  TSLLVM_FRAMES=$f perf stat -e instructions:u,cycles:u /tmp/shapes-ts
done
```

The slope between 40 and 120 frames is what a frame costs, with starting up
taken out; each figure is the least of three interleaved runs.

## What it measured

An NVIDIA GeForce RTX 5090 on driver 610.57.04, Skia at tip of tree, Dawn at
`2f4b7a3`.

| a frame | instructions | cycles |
| --- | --- | --- |
| C++ and Skia | 51.17M | 18.66M |
| first reading | 58.6M, +14.6% | 21.9M, +17.6% |
| a colour string parsed once, not per `fillStyle` | 53.6M, +4.9% | 20.0M |
| the context's handle borrowed, not counted | 53.42M, +4.4% | 20.18M, +8.1% |

**Parsing the colour was two thirds of the gap.** The frame cycles through
eight colour strings, so `fillStyle` changes on every circle, and each
change lower-cased the string and walked it: `parseColour`,
`ts_str_char_code_at` and the string frees were the top of the program's
own profile. The context keeps the strings it has parsed, as Chromium's
does, and a palette is eight map lookups a frame after the first.

**The handle was counted on every call.** `raw.fillRect(this._handle, ...)`
paid an increment and a release per call, because `_handle` was
reassigned every frame and so was not a field the borrow pass could
freeze. The shim now swaps the frame's surface under one handle, which the
context holds `readonly` for its life, and a draw borrows it. That also
stopped the twenty calls a frame that re-sent the context's state onto a
fresh surface.

**What is left** is about 2.3M instructions a frame. A quarter of it is
`Math.sin` and `Math.cos`, which are V8's own `ieee754` port rather than
glibc's so that a program prints the digits node prints; that is the
benchmark's arithmetic, not the canvas. The rest is the calls themselves:
four crossings a circle through the runtime helper and the shim's table of
procedures, which the C++ makes as direct calls into the same library.
Skia's own share is the same in both programs to within the noise.

Tried and taken back: detaching the current path into the `SkPath` a
`fill` draws, rather than copying it, which the C++ does. It cost more than
it saved, because the builder then allocates its storage again on the next
path where a copy leaves it in place: 54.1M against 53.4M.
