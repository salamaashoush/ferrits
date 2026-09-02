# `tsllvm:gfx`: raylib, bound whole

What is built, why it is shaped the way it is, and which of the traps have
already been paid for. Read this before changing anything under `lib/gfx/`,
`runtime/gfx*.c`, `src/api/gfx/` or `src/rt/gfx/`.

## What exists

raylib 6.1-dev, rlgl and raygui, vendored and bound: **841 entry points, 778
generated, 37 written by hand, 92 struct field accessors, 27 declared `Todo`
by name.** `genshim.py` prints that tally on every run; it is here because a
reader wants it, and it is printed there because a comment carrying a number is
a comment that goes stale, as this one twice did. Three layers, and which one a program reaches for is the whole of
the design.

```
tsllvm:gfx            lib/gfx/*.ts          the shape: texture.draw(at)
tsllvm:gfx/raylib     lib/gfx/raylib.ts     raylib's own names: drawTexturePro(...)
tsllvm:gfx/raw/core   src/api/gfx/core.rs   the table: doubles and i64 handles
```

Nothing is hidden. A binding whose lower half a program may not reach is one it
cannot escape from when the upper half turns out to be wrong.

## The generator is the source of truth

`runtime/vendor/raylib/genshim.py` parses `raylib.h`, `rlgl.h` and `raygui.h`
once and writes **five** halves from that one parse:

```
runtime/gfx_<module>.c    the C wrappers
src/rt/gfx/<module>.rs    what the compiler may call
src/api/gfx/<module>.rs   what a program may call, and how it lowers
lib/gfx/raw/<module>.ts   the TypeScript over the table
lib/gfx/all.ts            every generated name, re-exported
```

Editing any of those five by hand is the mistake. Change the generator and run
it; `just abi` is what proves the halves still agree, and with 2,567 members it
is the only thing standing between a change and IR that verifies and then
miscompiles.

**Regenerating is `python3 runtime/vendor/raylib/genshim.py`, and then
`cargo build` — `lib/` is packed into the compiler binary by `build.rs`, so a
TypeScript edit that is not followed by a build is not in the next program you
compile.** That is half an hour of confusion available to anyone who forgets.

### The marshalling, which is the part to understand

A struct is a **value** where every leaf is arithmetic, and a **handle**
otherwise.

- **≤ 8 leaves: flattened** into scalar arguments. `DrawCircleV(Vector2, float,
  Color)` takes four. This is the hot path and flattened arguments arrive in
  registers.
- **more than 8: a `Float64Array` window.** `Matrix` is sixteen floats,
  `VrStereoConfig` seventy-six. `f64` and not `f32` because these structs mix
  `int` and `float` and a double holds either exactly.
- **`T *` to a value struct** is an in-out window where raylib means one
  (`UpdateCamera`, `GenTextureMipmaps`) and a `Float32Array` where it means an
  array of them. Vector2, Vector3, Matrix and Rectangle are float all the way
  down, so an array of them *is* a run of floats and nothing converts.
- **a value struct returned** goes into a trailing `Float64Array`. The
  TypeScript keeps scratch windows at module scope, so a `Vector2` answer
  allocates on neither side.
- **`Color` is one `i64`, `0xRRGGBBAA`,** in both directions and as one window
  slot. 176 parameters and 12 returns are a colour. `runtime/gfx.c` and
  `lib/gfx/math.ts` write the same order and there is exactly one of each
  direction; getting it backwards is a bug you chase through rendered output.
- **a handle struct** is `RL_MALLOC`'d into a box and travels as an `i64`.

### The box registry, which is not optional

`tsi_gfx_box` remembers every pointer it hands out, in an open-addressed set.
`tsi_gfx_unbox` frees only a pointer that is in it.

This is what makes `model.meshes[0]` safe. An accessor answers an **interior**
pointer, into memory the model owns; `unloadMesh` on one gives raylib the mesh
back without giving the allocator a pointer it never issued. A header word
before each box was the alternative, and reading the word before a borrowed
interior pointer is a read outside the allocation.

### What is refused, and why

`DENY` in the generator, 27 members, each with its reason in the table so a
program reaching one is told by name. Every one of them is a refusal on
purpose; nothing is left unbound for want of effort:

- **The audio callbacks.** miniaudio calls them on its own thread and a closure
  here is reference-counted by a scheduler that is not thread-safe. `Stream` in
  `lib/gfx/sound.ts` is the same capability pull-shaped: `stream.wants` and
  `stream.write`, on the thread everything else runs on. **Do not bind
  `SetAudioStreamCallback`.**
- **Every `Unload*` whose argument this runtime already owns.**
  `unloadFileText` would hand `free` a pointer into a `TsString`.
- **A non-const `char *` parameter** is refused by type, so the next output
  buffer raylib adds cannot silently be handed an immutable string. raygui's
  `GuiTextBox` is the exception and takes a `Uint8Array`; `TextBuffer` in
  `lib/gfx/gui.ts` is how one is kept.
- **`GetWindowHandle`, `MemAlloc`, `MemRealloc`, `MemFree` and
  `rlGetProcAddress`** answer or take a raw pointer, which a TypeScript program
  has nothing to do with.
- **`OWNED`** is the list of six `char *` answers the caller must free.
  `const` does not say which: master has `char *TextJoin` answering a static
  buffer. The list is written down and the default is to copy and free nothing,
  because a leak is survivable and freeing a static buffer is not.

## The frame loop, which is the one open design question and is settled

`lib/gfx/loop.ts`. Two obvious answers are both wrong:

- **Block in the swap.** Perfect pacing, and every socket waits a whole frame.
- **Pace with `setTimeout`.** Never blocks, and caps the rate at a number
  somebody picked. `setTimeout` clamps to a millisecond, so 144 Hz asking for
  6.94 ms gets 7 and loses 1% of its frames; 240 Hz loses 17%.

What it does instead: the deadline comes from `getMonitorRefreshRate`, and
`pumpLoop(ms)` waits **on the event loop's own descriptors** with what is left
of the frame as its timeout. A readable socket wakes it immediately, a timer
due sooner fires on time, and the deadline wins otherwise, to within the
nanosecond the last millisecond is slept for. `ts_loop_pump` in
`runtime/async.c` is that, and it is `LOOP`-flagged because it lives beside the
loop it pumps.

**A duration and not a deadline.** It was written as an absolute instant first:
`performance.now` counts from the process starting and `CLOCK_MONOTONIC` from
the machine booting, every deadline was already in the past, and a sixty-frame
budget ran at four thousand with the physics standing still.

`FLAG_VSYNC_HINT` is off by default for the first reason above. A program that
wants the driver to pace it can still set it.

`setFps` has **three** states and not two: unset is the monitor's rate, `0` is
uncapped, and anything else is the interval. It was two first, and `setFps(0)`
then quietly meant the display rate while the documentation said it meant
uncapped. Measured on a 60 Hz display:

```
default       60.0 fps       the monitor's own rate, exactly
setFps(240)  240   fps       4.17 ms, which setTimeout could not express
setFps(0)     48,402 fps     as fast as the GPU will clear a window
```

And `examples/gfx/coexist.ts`, which is the claim rather than the rate: 60.0
fps while a `setInterval(16)` fires 188 times against 187 expected and a
`fetch` over a local socket completes in **0.2 ms**. A loop blocking in the
swap would have answered that in a frame.

## Traps already paid for

- **An empty `TsArray` is not a null pointer** unless it is made one.
  `tsi_gfx_data` answers `NULL` for a zero-length array, because raylib pairs
  every buffer with its length and reads a null one as "use the default":
  `LoadFontEx(path, size, NULL, 0)` bakes 95 ASCII glyphs and the same call
  with a live pointer bakes two. That was a font with two glyphs in it and
  nothing to say why.
- **`takeScreenshot` inside a frame** sees the background colour and nothing
  else: rlgl batches draw calls until `endDrawing` submits them.
  `window.screenshot` flushes with `rlDrawRenderBatchActive` first.
- **`isWindowOpen` is not `windowShouldClose`.** raylib answers `true` to the
  second before a window exists, so a loop written against it alone exits
  before it starts. `ts_gfx_is_window_open` is the extra member for that.
- **The loop's promise has to be the loop's.** `frame()` returning a second
  promise that resolved immediately was an `await frame(...)` that came back
  before the first frame was drawn.
- **`Camera3D`'s `up` defaults to zero** in the generated class, and a camera
  with a zero up-vector renders nothing. `Camera3D.lookingAt` sets it.
- **A `Model`'s meshes are the model's.** `unloadMesh` on one is a double free
  when the model is unloaded, exactly as it is in C.
- **A `Music` needs `update()` every frame** or it stops after a fraction of a
  second. `frame()` does not do it for you; it does not know which music is
  yours.

## What it costs

Dead code is stripped. Measured, `--release`, stripped, on this machine:

```
no gfx at all               44,080 bytes    libm, libc
window and a circle        905,112          + libGL, libX11 and the X client stack
the same plus 3D and audio 1,077,016        + 116 miniaudio symbols
```

miniaudio is 3.9 MB of header and none of it is linked into a program that
opens no audio device. cgltf is zero in both of the above.

The vendored tree is 11 MB of raylib's 15 (no Android, DRM, RGFW, SDL, web or
win32 `rcore`; no Wayland or Win32 half of GLFW; no GLES loader; no software
rasteriser), and 1.9 MB of it compressed into the compiler binary. Every
`SUPPORT_FILEFORMAT_*` is **on**, which is the opposite trim and deliberate:
those formats are code that is already vendored, and a game whose textures
happen to be JPEG should not meet a refusal that exists only because raylib's
default build is sized for a demo.

## What is not bound, and should stay that way

- **raymath** is `static inline` in C. `lib/gfx/math.ts` is faster as well as
  nicer: the escape analysis puts every intermediate on the stack, so
  `a.add(b).scale(0.5)` costs what the raw scalars cost. **No `addInPlace`, no
  out-parameter forms, no scratch-vector API.** If one appears, the escape
  analysis has regressed and that is the bug.
- **rpng, rini, rres.** PNG chunk editing, INI files and a resource-pack
  format are things `node:fs`, `node:zlib` and `JSON` already do here, better.

## Where to go next

- **Wayland natively.** GLFW's Wayland backend needs `wayland-scanner` and the
  protocol XML at build time, which is a code generator this project would have
  to carry and run. X11 through XWayland is what a Wayland session gives a
  program that asks for X11, and that is what this does today.
- **Named function expressions.** `const f = function again() { ... again() }`
  is refused by name now, but still refused: lowering it is a closure whose
  environment holds a pointer to itself. A name that is never used inside the
  body -- the debugging case -- works and always did.
- **A builtin member as a value.** `[1, -2].map(Math.abs)` is refused:
  `Math.abs` is a row in a table and has no closure form, so it cannot be
  passed. An arrow around it works and says nothing about why.
