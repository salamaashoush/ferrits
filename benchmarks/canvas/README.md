# Canvas 2D, against Skia in C++

`shapes.ts` and `shapes.cc` draw the same frame into a 1024 by 768 canvas
with no window: 4,000 circles built with `arc` and filled, a rectangle for
every eight, and forty strings shaped the way `fillText` shapes them. The
C++ is the same draws against Skia Graphite and Dawn directly, which is the
program a C++ author would write, and the baseline the TypeScript is
measured against. Nothing paces either: there is no display.

```sh
export FERRITS_DAWN_BUILD=/path/to/dawn/build
export FERRITS_DAWN_LIBRARY="$FERRITS_DAWN_BUILD/src/dawn/native/libwebgpu_dawn.so"
export FERRITS_SKIA_LIBRARY=/path/to/libferrits_skia.so
SKIA=~/Workspace/vendor/skia; OUT=target/skia-graphite

clang++ -std=c++20 -O2 benchmarks/canvas/shapes.cc \
  -I "$SKIA" -I "$FERRITS_DAWN_BUILD/gen/include" -I ~/Workspace/vendor/dawn/include \
  -Wl,--start-group $OUT/libskia.a $OUT/libskshaper.a $OUT/libskunicode_icu.a \
    $OUT/libskunicode_core.a -Wl,--end-group \
  -L "$FERRITS_DAWN_BUILD/src/dawn/native" -Wl,-rpath,"$FERRITS_DAWN_BUILD/src/dawn/native" \
  -lwebgpu_dawn -lfontconfig -lfreetype -licuuc -licui18n -o /tmp/shapes-native
target/release/ferrits build --release benchmarks/canvas/shapes.ts -o /tmp/shapes-ts

for f in 40 120; do
  FERRITS_FRAMES=$f perf stat -e instructions:u,cycles:u /tmp/shapes-native
  FERRITS_FRAMES=$f perf stat -e instructions:u,cycles:u /tmp/shapes-ts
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

# The raylib frame, through Canvas 2D

`overhead.ts` is `benchmarks/raylib/overhead_shaped.ts`'s frame drawn through
Canvas 2D: 2,000 sprites, 500 circles, 300 rectangles and 100 labels into a
320 by 240 window. It is the measurement `docs/plans/graphics-foundation.md`
asks for before any of `ferrits:raylib` is replaced, and it takes one argument
naming the kind of draw to run alone.

```sh
target/release/ferrits build --release benchmarks/canvas/overhead.ts -o /tmp/overhead-canvas
target/release/ferrits build --release benchmarks/raylib/overhead_shaped.ts -o /tmp/overhead-gfx
for kind in all tex circle rect text empty; do
  for f in 60 300; do perf stat -e instructions:u /tmp/overhead-canvas $kind $f; done
done
```

Instructions a frame, the slope between 60 and 300 frames, the least of
three runs, the same machine:

| a frame of | raylib | Canvas 2D, first | Canvas 2D, now |
| --- | --- | --- | --- |
| everything | 10.32M | 40.02M | 8.75M |
| 2,000 sprites | 1.57M | 25.84M | 1.51M |
| 500 circles | 7.03M | 6.05M | 5.68M |
| 300 rectangles | 0.29M | 1.66M | 0.45M |
| 100 labels | 1.77M | 5.72M | 1.87M |
| the loop alone | 0.08M | 0.35M | 0.19M |

Each more of a kind costs less than raylib's: a sprite 657 instructions
against 746, a rectangle 664 against 712 (measured at 600 against 300), and a
label 16.8K against 16.9K. What is left of the gap on rectangles, labels and
the empty frame is fixed: the frame's first draw is 59K of buffers, barriers
and a pipeline before any rectangle, and the frame itself is the rest. `vkcube`
presents a frame on this driver and compositor in 84K instructions, which is
raylib's 83K, so Vulkan is not the difference: Graphite's snapshot, replay
and submit are about 50K, Dawn's two submits and its command recording about
40K, and wrapping the swapchain's texture as a surface 18K.

The frame clears the whole canvas, as raylib's `clear` clears the whole
framebuffer. A tiling compositor gives both windows the tile rather than the
320 by 240 they ask for, 1908 by 2103 pixels here, and a clear of 320 by 240
of that was a draw where a clear of all of it is the render pass's load.

**A sprite was a draw.** Graphite records each `drawImageRect` as a draw of
its own, with a clip visit, a paint key and a bind group, which came to
12,900 instructions a sprite where raylib batches its quads into one draw.
`drawImage` of a whole image under one paint now joins a batch the surface
holds, drawn as one triangle mesh with the image as its shader; every other
operation on the surface draws the batch first, so the order is the
program's. Graphite's own `drawAtlas` was tried first and is the per-sprite
loop inside, 13.4M a frame.

**A rectangle on whole pixels** joins the same kind of batch in its colour:
under a transform that moves only by whole pixels it covers every pixel it
touches, so it is the same pixels drawn with antialiasing or without. One
off the grid is drawn as it comes.

**A label was shaped every time.** The context now keeps the strings it has
shaped, keyed on the text, the face and every property shaping reads, in two
generations so that what a frame draws every frame is never evicted.
