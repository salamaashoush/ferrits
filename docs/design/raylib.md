# Graphics: raylib bound whole

`ferrits:raylib` is raylib 6.1, rlgl and raygui, vendored and bound: windowing,
input, 2D and 3D drawing, textures, fonts, models, audio, shaders and 61
immediate-mode UI controls. The binding is generated from the three C headers
rather than written, and the generator is the one file to change. Three
layers sit over the generated table, and which one a program reaches for is
the whole of the design:

```
ferrits:raylib            lib/@ferrits/raylib/*.ts                 the shape: texture.draw(at)
ferrits:raylib/raylib     lib/@ferrits/raylib/raylib.ts            raylib's own names: drawTexturePro(...)
ferrits:raylib/raw/core   crates/ferrits/src/api/raylib/core.rs    the table: doubles and i64 handles
```

Nothing is hidden. A binding whose lower half a program may not reach is one
it cannot escape from when the upper half turns out to be wrong, so the eight
`raw` modules are importable under both of the layers above them.

Native window ownership now belongs to the shared SDL3 platform layer.
Raylib retains its OpenGL renderer, but no longer initializes an independent
GLFW backend or drains other windows' input. [windowing.md](windowing.md)
records ownership, dependency requirements and the remaining public API work.
The size and timing measurements below predate this backend change.

## The generator is the source of truth

`runtime/vendor/raylib/genshim.py` parses `raylib.h`, `rlgl.h` and `raygui.h`
once and writes five halves from that one parse:

```
runtime/gfx_<module>.c                 the C wrappers
crates/ferrits/src/rt/raylib/<module>.rs   what the compiler may call
crates/ferrits/src/api/raylib/<module>.rs  what a program may call, and how it lowers
lib/@ferrits/raylib/raw/<module>.ts        the TypeScript over the table
lib/@ferrits/raylib/all.ts                 every generated name, re-exported
```

It prints its tally on every run, and the tally at this writing is 843 entry
points: 779 generated, 38 written by hand, 8 with no entry point behind them,
92 struct field accessors, and 27 declared and refused by name with a reason
each. `just abi` proves the halves agree about arity, 3,158 members against
3,161 helpers, and with a table that size it is the only thing standing between
an edit and IR that verifies and then miscompiles. Regenerating is
`python3 runtime/vendor/raylib/genshim.py` followed by `cargo build`, because
`lib/` is packed into the compiler binary by `crates/ferrits/build.rs` and a
TypeScript edit that is not followed by a build is not in the next program
compiled.

**The marshalling.** raylib passes structs by value and more than half its
surface takes or returns one, over 35 struct types, while the runtime table's
whole vocabulary is `ptr`, `double`, `i64` and `void`. A struct is a value where
every leaf is arithmetic and a handle otherwise. A value struct of eight leaves
or fewer is flattened into scalar arguments, so `DrawCircleV(Vector2, float,
Color)` takes four and they arrive in registers; a bigger one, `Matrix` at
sixteen floats or `VrStereoConfig` at seventy-six, travels through a
`Float64Array` window, `f64` rather than `f32` because these structs mix `int`
and `float` and a double holds either exactly. A `T *` to a value struct is an
in-out window where raylib means one (`UpdateCamera`) and a `Float32Array`
where it means an array of them; `Vector2`, `Vector3`, `Matrix` and `Rectangle`
are float all the way down, so an array of them is a run of floats and nothing
converts. A value struct returned goes into a trailing `Float64Array`, and the
TypeScript keeps scratch windows at module scope so a `Vector2` answer
allocates on neither side. A `Color` is one `i64` as `0xRRGGBBAA` in both
directions and as one window slot, 176 parameters and 12 returns being a
colour, with exactly one encoder and one decoder. A handle struct is
`RL_MALLOC`'d into a box and travels as an `i64`.

**The box registry.** `tsi_gfx_box` remembers every pointer it hands out in an
open-addressed set, and `tsi_gfx_unbox` frees only a pointer that is in it.
That is what makes `model.meshes[0]` safe: an accessor answers an interior
pointer into memory the model owns, and `unloadMesh` on one gives raylib the
mesh back without handing the allocator a pointer it never issued. A header
word before each box was the alternative, and reading the word before a
borrowed interior pointer is a read outside the allocation.

**What is refused**, 27 members in the generator's `DENY` list, each with its
reason in the table so a program reaching one is told by name. The audio
callbacks, because miniaudio calls them on its own thread and a closure here is
counted by a scheduler that is not thread-safe; `Stream` in
`lib/@ferrits/raylib/sound.ts` is the same capability pull-shaped, `stream.wants`
and `stream.write` on the thread everything else runs on. Every `Unload*`
whose argument this runtime already owns, since `unloadFileText` would hand
`free` a pointer into a `TsString`. A non-const `char *` parameter, refused by
type so the next output buffer raylib adds cannot be handed an immutable
string; raygui's `GuiTextBox` takes a `Uint8Array` instead, and `TextBuffer`
in `lib/@ferrits/raylib/gui.ts` is how one is kept. `GetWindowHandle`, `MemAlloc`,
`MemRealloc`, `MemFree` and `rlGetProcAddress`, which answer or take a raw
pointer. And the six `char *` answers the caller must free are on an `OWNED`
list written down by hand, because `const` does not say which (`TextJoin`
answers a static buffer) and the default is to copy and free nothing: a leak
is survivable and freeing a static buffer is not.

## The frame loop

`lib/@ferrits/raylib/loop.ts` retains raylib's callback queue and begin/end drawing.
Its `frameGap` now uses `runtime/frame.c`, the same one-shot provider as the
shared Window API. Native waits are asynchronous fractional deadlines on the
existing scheduler; browser waits use the actual animation-frame provider.
The request returns without pumping a nested loop. Sockets, timers and microtasks
continue through the ordinary scheduler between frames.

Native deadlines come from `getMonitorRefreshRate` unless the caller overrides
the rate. A duration crosses the runtime boundary because `performance.now` and
the poller's monotonic clock have different origins. Deadline pacing is not
vblank synchronization and cannot guarantee tear-free presentation.
`FLAG_VSYNC_HINT` is off by default and a program that wants the driver to
pace it can set it. `setFps` has three states: unset is the monitor's rate, `0`
is uncapped, and anything else is the interval. Measurements below predate the
shared asynchronous provider, on a 60 Hz display:

```
default       60.0 fps      the monitor's own rate, exactly
setFps(240)  240   fps      4.17 ms, which setTimeout could not express
setFps(0)     48,402 fps    as fast as the GPU will clear a window
```

`examples/raylib/coexist.ts` is the claim rather than the rate: 60.0 fps while a
`setInterval(16)` fires 188 times against 187 expected and a `fetch` over a
local socket completes in 0.2 ms. A loop blocking in the swap would have
answered that in a frame.

## What the shaped layer settled

`lib/@ferrits/raylib/scene.ts` carries `Model`, `Mesh`, `Material` and
`Animation`; `assets.ts` carries `Texture`, `Image`, `Canvas`, `Font` and
`Shader`; `gl.ts` is rlgl's 162 entry points under the same shape. The noun
comes first (`texture.draw(at)`, `window.width`, `music.playing`) and what
varies goes in an options bag rather than in five function names. A raygui
control answers its new value instead of writing through an `int *`. And a pair
that must not be split takes what goes between it, so an early `return` cannot
leave the camera pushed or the render target bound.

An `Animation` carries the playhead rather than the model, because two
creatures playing one walk out of step is the ordinary case, so `frame` and
`fps` are the animation's and `step(model, dt)` takes the model it is posing.
`frame` is a fraction: raylib interpolates between the keyframes either side,
which is what makes a 24-frame animation smooth at 60, and a quarter of a
second at 30 frames a second has to be `7.5` and not `7`, which
`benchmarks/raylib/golden.ts` checks because an integer there is a compiler bug.
`Shader.skinning` exists because raylib is built here with
`SUPPORT_GPU_SKINNING`: `Animation.pose` writes bone matrices and the vertex
shader moves the vertices, so a model drawn with the default shader poses its
skeleton and renders its bind pose, which looks exactly like an animation that
is not playing. A skinning shader on a mesh with no bones collapses every
vertex to the origin. `Mesh.build` takes raylib's own flat layout, positions
deciding the vertex count and everything else having to agree, validated
before it copies so a half-copied mesh is never refused after the fact; an
indexed mesh past 65,536 vertices is refused because raylib's index is an
`unsigned short`. `drawInstanced` takes a `Matrix[]` and is one draw call.

`gl`'s state setters submit the batch first, which is the whole reason they are
in the shaped layer. rlgl batches, so a state change applies to what is
already described: `rlEnableDepthTest` talks to the driver now and the
geometry written before it is drawn later under whatever state is current
then. Every setter on `gl` calls `rlDrawRenderBatchActive` first, which is what
raylib's own `BeginBlendMode` does.

`Vector2`, `Vector3`, `Matrix`, `Color` and `Rectangle` are ordinary
TypeScript classes in `@ferrits/math/linear` and `@ferrits/math/colors`, shared
with non-graphics programs. Graphics consumers import these classes directly;
the graphics package does not duplicate or re-export them. The math is a port
of raymath rather than a binding, measured rather than assumed. Five million iterations,
`--release`, minimum of fifteen runs:

```
vec.ts     a.add(b).scale(0.5)      3.6 ms
flat.ts    only a.x / a.y reads     4.0
scalar.ts  no class at all          4.0
```

with zero allocations inside the loop in all three, because the escape
analysis puts every intermediate on the stack. A row in `ty::BUILTINS` carries
a `dup`/`drop` pair, which would have made each of them a counted heap object:
slower, and about 280 exhaustive match arms besides. There is therefore no
`addInPlace`, no out-parameter form and no scratch-vector API, and one
appearing would mean the escape analysis had regressed.

## Facts about raylib the binding rests on

Each of these was learned by running a program rather than by reading the
source, which gave a confident wrong answer six times. A regex matched a
commented-out line. A `bounds.width /= itemCount` sat inside an `if` the grep
did not show. `checksX` turned out to be a size rather than a count. And
`ImageAlphaClear` does the opposite of what its name reads as.

- An empty `TsArray` is not a null pointer unless made one. raylib pairs every
  buffer with its length and reads a null one as "use the default", so
  `LoadFontEx(path, size, NULL, 0)` bakes 95 ASCII glyphs and the same call
  with a live pointer bakes two; `tsi_gfx_data` answers `NULL` for a zero-length
  array.
- `takeScreenshot` inside a frame sees the background colour and nothing else,
  rlgl batching until `endDrawing` submits; `window.screenshot` flushes with
  `rlDrawRenderBatchActive` first.
- `isWindowOpen` is not `windowShouldClose`: raylib answers `true` to the
  second before a window exists, so a loop written against it alone exits
  before it starts, and `ts_gfx_is_window_open` is the extra member for that.
- `Camera3D`'s `up` defaults to zero, and a camera with a zero up-vector
  renders nothing; `Camera3D.lookingAt` sets it.
- A `Model`'s meshes are the model's, so `unloadMesh` on one is a double free
  when the model is unloaded, exactly as in C. A `Music` needs `update()` every
  frame or stops after a fraction of a second, and `frame()` does not know
  which music is a program's.
- A shader that does not link is raylib's own rather than a failure:
  `LoadShaderFromMemory` answers rlgl's default shader id rather than zero, so
  `Shader.load`, `.fragment`, `.fromSource` and `.skinning` refuse a shader that
  came back as the default. An empty half compiles an empty shader and fails
  on `gl_Position`, so `fromSource` substitutes `DEFAULT_VERTEX` and
  `DEFAULT_FRAGMENT`, both exported.
- A `Sound.alias` shares its samples: `UnloadSound` frees them and
  `UnloadSoundAlias` only the voice, so a `Sound` remembers which it is and
  `unload` picks. `LoadSoundFromWave` resamples to the device's rate, so a
  sound's `frameCount` is not the wave's; the duration is what survives.
- `ImageAlphaClear` fills every pixel whose alpha is at or below the threshold
  with the colour given, which is for the dark fringe around a cut-out sprite,
  and `GenImageChecked`'s two sizes are one square in pixels.
- raylib reads an IQM triangle's indices back to front and composes the bind
  pose from parents while reading keyframe poses as they come.
  `examples/raylib/rig.ts` writes both halves against that. A winding the other
  way is a model invisible from outside and solid from within, which backface
  culling makes silent; `gl_FrontFacing` is the driver's own answer and is
  what the gate asks.

## What it costs

Dead code is stripped, `--release`, stripped, measured on this machine:

```
no gfx at all               44,080 bytes    libm, libc
window and a circle        905,112          + libGL, libX11, the X client stack
the same plus 3D and audio 1,077,016        + 116 miniaudio symbols
```

miniaudio is 3.9 MB of header and none of it reaches a program that opens no
audio device; cgltf is zero in both. Those measurements used GLFW and direct
GL/X11 linkage. Native graphics now link GL and SDL3; a program with no
`ts_gfx_` call links neither, so compiling a command-line program needs no
display. The original raylib and raygui revisions are in `runtime/vendor/NOTICE`;
the added SDL adapter's provenance and changes are recorded separately in
`runtime/vendor/raylib/platforms/NOTICE`. Pinned SDL headers and their license
are under `runtime/vendor/sdl3`, while the implementation is the host library.
Every
`SUPPORT_FILEFORMAT_*` is on, deliberately: those formats are code already
vendored, and a game whose textures happen to be JPEG should not meet a
refusal that exists only because raylib's default build is sized for a demo.
`ferrits:raylib` is refused under every `--target` but one until native target
SDL3/GL SDK selection is implemented. The one supported cross target is
`wasm32-browser`, where the page is the window system, WebGL 2 the driver
and Web Audio the sound card. [wasm.md](wasm.md) under *The browser* is how
the same binding runs there: rlgl's 94 GL calls as imports, raylib's
platform over the canvas, the frame from `requestAnimationFrame`, raudio's
device as a worklet that asks the page for samples, and the shaped layer
rewriting a GLSL 330 header to ES 3.00 so a program writes its shaders
once. `pace.ts` in a page is 214,814 bytes of module and 50,030 of host
against 913,288 native.

Not bound, and to stay that way: raymath, whose operations belong to the shared
`@ferrits/math` package; and
rpng, rini and rres, whose jobs `node:fs`, `node:zlib` and `JSON` already do.

**The shaped layer costs nothing over the table**, and that is measured
rather than promised. `benchmarks/raylib/overhead_shaped.ts` draws a frame of
2,000 sprites, 500 circles, 300 rectangles and 100 labels through
`ferrits:raylib`, `overhead_raw.ts` draws the same frame through raylib's own
names in raylib's own loop, and a third twin draws it through raylib's names
inside `frame()`, which is what separates the loop from the calls.
Instructions retired over 100 frames, `perf stat -e instructions:u` pinned
on one core, interleaved, the minimum of three, on a 60 Hz X11 session with
the same binary against itself spreading by 0.3 million:

```
                          shaped      raw in frame()    raw, own loop
before                  1,180.1 M               -          1,158.5 M
after                   1,165.1 M       1,165.0 M          1,159.4 M
```

The 21.6 million before were three things, and each was a finding in the
compiler or the runtime rather than a rewrite of the TypeScript. A call
through a namespace import, `tex.drawTextureV(this.raw, at, WHITE)` in
`Texture.draw`, resolved to no body in the escape analysis, so every
argument was kept and the caller's `Vector2` went on the heap. The
analysis also started every summary empty, which read as "keeps
everything" in the first round; `keeps` only ever grows, so that stuck, and
an argument handed on through any method was heap-allocated where the same
argument to the function beneath was not. Both are fixed in
`own::storage`, and `benchmarks/values/handed.ts` holds them. A `readonly` field read off `this`
and handed to a call was counted, an increment and a release around a value
nothing could replace, nineteen instructions a sprite; `own::count` borrows a
field no body writes outside a constructor, off a parameter the body never
assigns, and the same fixture holds the method's code to no count. And
`GetFontDefault` was boxed on every `draw.text`, a malloc, a registry insert
and a leak per label, 370 instructions each: it is boxed once now, and
`drawTextDefault` and `measureTextDefault` are the two members with no entry
point behind them that make a label with no font the one call the raw
layer makes. What is left is `frame()` against raylib's own `while`, two to
four million a run that the symbol histogram places in the driver and the
kernel rather than in the loop's own code and that does not scale with the
frame count; the same-binary spread is a tenth of it, so it is real and not
yet explained.

## How it is checked

`benchmarks/raylib/golden.sh`, which `just raylib` runs and `just ready` runs the
display-free half of, is six things in order. The allocation count, where
chaining `Vector2` and `Color` adds nothing to a baseline. The shaped frame,
whose every vector and rectangle handed to a draw call is in the frame and
not on the heap, which is what the instruction counts above came down to.
103 maths identities. 193 pixel checks in `golden.ts` over 2D, 3D, collision, shaders,
rlgl and audio. The audio checks in `golden_audio.ts`, apart from the pixels
because a device is not a screen, the last of them being the device taking
samples, which natively is miniaudio's thread and in a page a worklet asking
the page for them. The frame loop in `coexist.ts`, and the same loop without the server in
`pace.ts`, which is what a page runs. And 33 interaction checks in
`interact.ts`, where raygui is clicked by automation events. Then every example
type-checks.
The first three need no display; the rest skip rather than fail on a machine
with none, and the device half of the audio skips where no device opens.
`just browser` runs `golden.ts`, `golden_audio.ts`, `interact.ts` and the
frame benchmark again in headless Chrome, held to the same verdicts, and
`just raylib` runs `pace.ts` in a page. Every pixel check
is on flat colour with no filtering, because a value the GPU decides differs
between two machines. `examples/raylib/bestiary.ts` draws every part of the
binding in one frame, and none of the examples' assets is a file in the
repository: the sounds are WAVs written byte by byte, the textures generated,
and the rigged model an IQM `rig.ts` writes from flat arrays.

## What is left

A lens profile for `VrStereo`, whose stereo mode is shaped and checked but
whose barrel distortion belongs to a device rather than a binding. A shape over
the compute shader entry points, which are bound in `raw/gl` and unshaped.
The shared TypeScript window API and complete desktop/browser platform
verification described in [windowing.md](windowing.md). And two
refusals that are the compiler's rather than the binding's: a named function
expression that calls itself, whose environment would hold a pointer to
itself, and a builtin member as a value, `[1, -2].map(Math.abs)`, since
`Math.abs` is a table row with no closure form.
