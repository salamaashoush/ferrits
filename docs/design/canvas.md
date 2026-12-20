# Canvas 2D over Skia, on the device WebGPU already has

The surface is the browser's `CanvasRenderingContext2D`, checked against the
pinned `html.idl` the way `webgpu.idl` is checked. What draws it is Skia's
Graphite backend running on **the same `WGPUDevice` the WebGPU surface
created**, so a program has one adapter, one device, one queue and one
swapchain however many APIs it draws with.

Most of it is built: paths, styles, transforms, text, gradients, patterns,
images, `ImageData`, the compositing modes and `OffscreenCanvas` all draw on
the GPU from TypeScript today, and `tests/canvas/` holds them. `just check
canvas` checks every member the pinned `html.idl` declares for the 2D
surface against the package: **278 members across 34 declarations**. What
is left is named under **What is left** below. The measurements are from
programs that ran.

## One device, and why that is the whole design

Skia's Graphite backend takes a device rather than making one:

```cpp
skgpu::graphite::DawnBackendContext backend;
backend.fInstance = wgpu::Instance(instance);
backend.fDevice   = wgpu::Device(device);
backend.fQueue    = wgpu::Queue(queue);
auto context = skgpu::graphite::ContextFactory::MakeDawn(backend, options);
```

Those three handles are the ones `runtime/webgpu.c` already owns, and
`DawnTextureInfo(WGPUTexture)` wraps the texture `GpuCanvas::current`
already holds. So a 2D context is a Skia surface over the swapchain texture
a WebGPU context acquired, and the two draw into one frame in the order the
program calls them. A second device, a second swapchain or a second window
would each be the duplication this avoids.

**Chromium cannot do that and it is not a rule we have to inherit.**
`HTMLCanvasElement::GetCanvasRenderingContextInternal` refuses a second
context of a different type on one canvas, with the comment that the code
depends on a context never going away; `getContext("webgpu")` after
`getContext("2d")` is `null`. That is a lifetime constraint of the DOM, not
of the GPU. Here both contexts name the same window and the same texture,
and a HUD drawn in 2D over a scene drawn in WebGPU is one frame with no
copy between them.

## What the probe established

An NVIDIA GeForce RTX 5090, driver 610.57.04, Skia at tip of tree, Dawn at
`2f4b7a3`:

- Graphite comes up on a device made through Dawn's C API, which is how the
  runtime makes one: `graphite: context up, backend 0`.
- Antialiased paths, circles and text render on the GPU and read back
  correct pixels.
- Fonts resolve through fontconfig: 601 families, `Liberation Sans` as the
  default match. No font is bundled and none is hard coded.

Two things the device has to be asked for, both found by running it rather
than reading about it:

**The instance must carry `WGPUInstanceFeatureName_TimedWaitAny`.** Graphite
waits on futures with a timeout, and without the feature every pipeline
creation fails with `Timeout waits are either not enabled or not supported`
and the draw is dropped. `runtime/webgpu.c` creates the instance, so this is
a change there rather than in the shim.

**Readback is asynchronous or it does not happen.** `submit(SyncToCpu::kYes)`
fails on Dawn, which has no synchronous buffer mapping:
`Synchronous buffer mapping not supported in Dawn`. The working shape is
`asyncRescaleAndReadPixels`, then `submit(SyncToCpu::kNo)`, then
`checkAsyncWorkCompletion` and `wgpuInstanceProcessEvents` until the callback
lands. That is the same loop `getMappedRange` already drives for buffers, so
`getImageData` and `toDataURL` are a promise here the way everything else
that touches the GPU is.

## Skia is built beside Dawn, and links against it

`~/Workspace/vendor/skia`, fetched with the repository's own
`tools/git-sync-deps` rather than depot_tools, built with GN into
`target/skia-graphite/`, which mirrors `target/dawn-linux.*`:

```sh
bin/gn gen target/skia-graphite --args='
  is_official_build=true  is_component_build=false
  cc="clang"  cxx="clang++"  skia_use_partition_alloc=false
  skia_enable_ganesh=false  skia_enable_graphite=true  skia_use_dawn=true
  skia_use_icu=true  skia_use_system_icu=true
  skia_use_dng_sdk=false  skia_use_piex=false
  skia_use_freetype=true  skia_use_harfbuzz=true  skia_use_fontconfig=true
  skia_use_libpng_decode=true skia_use_libjpeg_turbo_decode=true skia_use_libwebp_decode=true
'
ninja -C target/skia-graphite libskia.a libskshaper.a libskunicode_core.a libskunicode_icu.a
```

**Skia is built by clang, not the system `cc`.** GN's default compiler is
`cc`, which is GCC here, and GCC turns the `std::fminf` in `SkRect::Bounds`
into a libm call per point: 65 instructions a point on every mesh's bounds,
and the vertex writer beside it no better. Built by clang, the sprite frame
went from 2.09M instructions to 1.70M and the whole overhead frame from 9.72M
to 9.01M. Clang also turns on `partition_alloc`, including it as `malloc`,
which inside a library the program loads would be a second allocator under
every `free`; `skia_use_partition_alloc=false` keeps the system's.

Skia pins its own Dawn, two days ahead of ours, and fetching it would put a
second Dawn in the process: handles from one do not cross into the other.
`third_party/externals/dawn` is therefore a symlink to
`~/Workspace/vendor/dawn`, so Skia compiles against the headers of the
library the runtime loads. GN still builds `libdawn_combined.a` from that
tree and nothing links it: `libskia.a` is an archive, so what Dawn it reaches
is decided when `libferrits_skia.so` is linked, and that is our shared
`libwebgpu_dawn.so`. Every one of the 187 Dawn symbols `libskia.a` leaves
undefined is a plain C procedure the shared library exports.

## The shim, and what it draws into

`runtime/skia.cc` is the boundary, and it is shaped like a canvas rather
than like Skia: the 2D context's state lives there beside `SkCanvas`,
because a fill style that crossed the boundary on every call would cross it
twenty thousand times a frame. Skia has no stable C ABI of its own, which is
the difference from Dawn and the reason this is a shim rather than a table
of procedures.

```sh
clang++ -std=c++20 -O2 -fPIC -shared runtime/skia.cc \
  -I ~/Workspace/vendor/skia -I "$FERRITS_DAWN_BUILD/gen/include" \
  -I ~/Workspace/vendor/dawn/include \
  -ffunction-sections -fdata-sections \
  -Wl,--start-group target/skia-graphite/libskia.a \
    target/skia-graphite/libskshaper.a \
    target/skia-graphite/libskunicode_icu.a \
    target/skia-graphite/libskunicode_core.a -Wl,--end-group \
  -L "$FERRITS_DAWN_BUILD/src/dawn/native" -lwebgpu_dawn \
  -lfontconfig -lfreetype \
  -Wl,--gc-sections -Wl,--version-script=skia.map \
  -o target/skia-shim/libferrits_skia.so
```

with `skia.map` naming the only surface anything outside reaches:

```
{ global: ts_skia_*; local: *; };
```

10.2 MB, loaded through `FERRITS_SKIA_LIBRARY` the way Dawn is loaded
through `FERRITS_DAWN_LIBRARY`. A program that never draws in two dimensions
never opens it.

**`--whole-archive` was 17.8 MB of that.** It takes every object in the
archive whether or not anything reaches it, which is the opposite of what a
static archive is for: 7.6 MB, 42%, was code no `ts_skia_*` entry point can
call. The version script is what makes the dead-stripping work, there being
no other roots in a shared library, and `--start-group` is what replaces it
safely: `libskunicode_icu.a` names `libskunicode_core.a`, an archive is
scanned once in order, and `--whole-archive` had been papering over that.

Turning the raw-camera decoders off is the other 0.9 MB. `skia_use_dng_sdk`
and `skia_use_piex` are on by default and a canvas decodes no DNG.

`tests/canvas/decode.ts` is what holds this: the image codecs register
through a static initialiser, which is the first thing `--gc-sections`
takes, and a dropped PNG decoder links cleanly and then answers nothing.

`libskshaper.a` carries HarfBuzz inside it, so passing `libharfbuzz.a`
beside it is a thousand duplicate symbols rather than a missing one. There
is no ICU archive to pass: `skia_use_system_icu` left those thirty-two
symbols undefined on purpose, and the program supplies them.

**What it draws into is the window's own swapchain texture.**
`BackendTextures::MakeDawn(WGPUTexture)` reads the size and format off the
texture `wgpuSurfaceGetCurrentTexture` handed out, `SkSurfaces::
WrapBackendTexture` puts a canvas over it, and the frame is presented by the
loop that owns the window. Nothing is copied and there is no second
swapchain. A probe drew antialiased shapes, a rotated square through the
transform stack, and two sizes of system-font text into an SDL3 window at
sixty frames a second on the device the WebGPU surface made.

One thing the probe did that the real thing must not: it wrapped the texture
afresh every frame. A swapchain hands out the same few textures in rotation,
so the wrap belongs in a small cache keyed on the texture.

## The surface, and what holds it

`ferrits:canvas` is the TypeScript, `crates/ferrits/src/api/canvas.rs` the
table under it, and `runtime/canvas.c` the counted handles: a context, a
canvas over a swapchain texture, and a `Path2D`. One opaque `SkiaValue`
carries all three, the kind being a field of the C struct, which is what
`GpuValue` already does for WebGPU's two dozen object kinds.

Three things are worth stating because they are what make it behave like a
page's canvas rather than like a drawing library.

**One context for the life of the canvas.** `begin()` answers the same
`CanvasRenderingContext2D` every frame and points it at the frame's surface,
writing the state back onto it. A page's context keeps its `fillStyle`
across frames and so does this one; a fresh context a frame would silently
reset to black.

**The wrap is made each frame.** Dawn answers a new `WGPUTexture` for every
acquisition even where the image under it is one it handed out before, so a
wrap cached on the handle grew by one surface a frame, kept every texture the
swapchain had handed out alive, and made Graphite flush all of them every
frame: 370,000 instructions at the hundredth frame and 1,140,000 at the
thousandth. One `SkSurfaces::WrapBackendTexture` a frame, let go at the next,
is a flat 257,000.

**A path member takes the canvas and a path, either of which may be absent.**
The standard's members come in pairs, one on the context using its own path
and one taking a `Path2D`; both are one call here with the handle there or
not, rather than two tables of the same thing.

A whole turn is two half turns: Skia's `arcTo` takes a sweep under three
hundred and sixty degrees, so `arc(x, y, r, 0, 2 * Math.PI)` drew nothing
until it was split. `tests/canvas/paths.ts` is what found that.

## Gradients, patterns and images

**A gradient is a description, not a shader.** The standard lets a program
add a stop to a gradient it has already drawn with, so `TsSkiaPaint` holds
the colours and their offsets and builds the `SkShader` when the paint is
used. `addColorStop` throws the built one away; a page that adds every stop
before it draws pays for one build.

`createRadialGradient` is the two-point conical shader rather than the
radial one, because the standard's radial gradient is two circles and
Skia's radial takes a single centre. `createConicGradient` is the sweep
shader under a rotation, the standard's angle being measured from the
positive x axis where Skia's sweep starts at zero degrees.

**A raster image has to reach the device before it can be drawn.** A decoded
image and an `ImageData` are both raster, and handing one to a Graphite
canvas produces `Couldn't convert SkImage to a Graphite-backed
representation` and a dropped draw rather than an error. So
`SkImages::TextureFromImage` runs on first use and the upload is kept beside
the image: one upload however many frames draw it.

**`getImageData` waits, because the standard says it answers.** Dawn cannot
map a buffer synchronously, so the read is queued with
`asyncRescaleAndReadPixels`, the recording is submitted, and the instance is
pumped until the callback lands. That blocks the thread; a page's
`getImageData` blocks too, and it is the reason a frame loop should not call
it. `putImageData` needs none of that: it is `SkBlendMode::kSrc` under a
reset matrix and a clip, which is the standard's rule that it ignores the
transform, the clip, the alpha and the compositing mode.

**`clearRect` clears rather than fills.** The standard makes those pixels
transparent black, ignoring the compositing mode and the shadow and
respecting the transform and the clip, which is `SkBlendMode::kClear` and
not a fill with a transparent colour: under `lighter` a transparent fill
does nothing at all. `tests/canvas/paint.ts` reads the alpha back.

**`globalAlpha` is worked out from the colours, not from the paints.** Skia
has one alpha per paint, so scaling the paint's own would compound and
setting the alpha twice would darken twice. The surface keeps both colours
as the program set them and recomputes.

## Text: fallback is built, shaping is not

**A family with no glyph for a character drew a box.** The platform's match
for `sans-serif` is a Latin face, and nothing looked further, so Arabic and
Devanagari were rows of tofu. The string is split into runs now, one per
face, and `matchFamilyStyleCharacter` answers which family has a character
the chosen one lacks; the answer is cached on the context, a run of one
script asking for the same family on every code point and every frame.
`fillText`, `strokeText`, `measureText` and `TextMetrics` all go through the
runs, so a measure is the width the string actually takes rather than the
width of the boxes.

**Text is shaped, through HarfBuzz over this program's own ICU.** It used
to go through `SkFont::unicharToGlyph`, which is a cmap read a code point:
no ligatures, no kerning from the font's tables, no Arabic joining forms, no
Indic reordering and no bidirectional reordering, so `שלום` drew reversed
and `مرحبا` drew as five isolated letters backwards. `SkShaper` with
`SkUnicode` under it fixes all of it, and it is also where font fallback
comes from now, the run iterator asking the font manager for a family that
has each character: the hand-rolled cache that answered that is gone, one
mechanism rather than two.

**The ICU under it is this program's, not a second copy.** Skia is built
`skia_use_icu = true` with `skia_use_system_icu = true`, which leaves the
thirty-two `ubidi`, `ubrk`, `uloc`, `uscript`, `u_` and `utext` symbols
`SkUnicode` calls undefined in `libferrits_skia.so`. The program publishes
them: `canvas_link` in `crates/ferrits/src/driver.rs` names them to
`--undefined` so the archive members are taken, and to
`--export-dynamic-symbol` so `dlopen` can see them. ICU is compiled
`-fvisibility=hidden` with `U_STATIC_IMPLEMENTATION`, which empties
`U_EXPORT` and leaves nothing to export, so a program that draws in two
dimensions compiles it with `-DU_EXPORT=__attribute__((visibility("default")))`
instead: the public surface is visible and the rest stays hidden.

The trigger is `@ts_canvas_context` rather than drawing a string, because
the shim is opened `RTLD_NOW`: every symbol it names resolves then. So
`Surfaces::shaping` in `crates/ferrits/src/icu.rs` is a canvas the way
`segmenter` is `Intl.Segmenter`, and it carries `brkitr/` for the same
reason.

What that costs, `--release` on this machine:

```
console.log("hello world")                576,912
a window and a WebGPU adapter           1,183,888
a canvas, drawing nothing               7,450,928
tests/canvas/paint.ts                   7,573,872
Intl.Segmenter over Japanese            6,426,160
```

A canvas pays about what a `Segmenter` pays, and for the same data: both are
break iterators over ICU. `libferrits_skia.so` is 17.8 MB with the shaper in
it, against 13.4 MB without, and carries no ICU at all.

## One context a thread, and canvases with no window

**The device is made the first time a canvas asks for one.** `new
OffscreenCanvas(w, h).getContext("2d")` answers on the spot, so there is no
`await` to hang a device request on. `tsi_gpu_device_blocking` in
`runtime/webgpu.c` is the ordinary adapter and device requests with the
instance pumped until each lands, which is the wait `getImageData` already
makes. `ts_canvas_shared_context` keeps the Skia context over that device in
a thread-local, and `getContext(window)` configures the window's surface on
the same device rather than making its own. That is what lets an
`OffscreenCanvas` be drawn into the window: a Graphite image belongs to the
recorder that made it, and two devices would be two recorders.

One a thread, because a recorder is not shared between threads and a worker
drawing into its own `OffscreenCanvas` is the ordinary case.

**Dawn is loaded before the shim.** The shim names `libwebgpu_dawn.so` with
no path to it and was only ever found because a window had loaded Dawn
first. A `Path2D` or an `OffscreenCanvas` can be the first thing a program
touches, so `load_skia` loads Dawn through `tsi_gpu_load` before opening
the shim. For the same reason the ICU export in `driver.rs` and the break
data in `icu.rs` are keyed on any `ts_canvas_` helper rather than on the
window's.

**`willReadFrequently` is a canvas in memory.** The standard's hint is
exactly the choice between `SkSurfaces::RenderTarget` and
`SkSurfaces::Raster`: a canvas read back every frame should not round-trip
through the queue. The two kinds draw into each other, the source's
snapshot uploaded or read back once and kept beside it until the source is
drawn into again, so a sprite sheet drawn every frame costs one upload.

**A canvas with no window commits at the end of the turn.** A window's
frame reaches the device when it is presented; an `OffscreenCanvas` has no
present, and a program drawing into one without reading back grew
Graphite's recorder without bound. The first draw after a flush schedules
an unreferenced loop source for the end of the turn, which is when a page's
`OffscreenCanvas` commits too, and every later draw pays a load and a
branch.

**The context's state lives in the shim and stays there.** One
`TsSkiaSurface` serves a context for its life: a window's next frame and an
offscreen canvas's new size are swapped under it, so the handle the
TypeScript holds is `readonly` and every draw borrows it rather than
counting it. `benchmarks/canvas/README.md` has what that and the colour
cache were worth against the same frame in C++: +4.4% instructions a frame
from +14.6%.

`convertToBlob` encodes PNG, JPEG and WebP, the three encoders the Skia
build carries; `transferToImageBitmap` is a snapshot and a clear;
`createImageBitmap` crops, resizes, flips and unpremultiplies by drawing
into a raster surface, one routine for every option.

## WebGPU and the 2D context, on one device or two

The standard joins the two surfaces in four places, and all four are built:
`copyExternalImageToTexture` from any 2D image, an `OffscreenCanvas` with a
`webgpu` context, `drawImage` of one, and `transferToImageBitmap` and
`convertToBlob` of one. `tests/canvas/interop.ts` runs every one of them
twice, on the canvas's device and on one the program requested.

**One Skia context a device, not one a thread.** A Graphite image belongs to
the recorder that made it, so `canvas.c` keeps a context for every
`GPUDevice` a canvas has touched. Every `TsSkiaImage` records the context
that owns it. `image_on` answers an image for any context: itself where it is
already there, its pixels read back once and uploaded once where it is not.
A texture a program rendered is wrapped as an image on its own device's
context with `SkImages::WrapTexture`, and drawing it into a canvas on that
device copies nothing.

**A copy into a texture is a draw on the destination's device.** Skia wraps
the destination as a surface and draws the image into it under `kSrc`,
flipped by the matrix, and unpremultiplied, which the standard's default
asks for and a premultiplying renderer cannot write directly, by a runtime
colour filter that divides by alpha. Where Skia does not render to the
format, a mip level other than nought, or anything else the wrap refuses,
the pixels are read in the destination's own texel layout and written with
`writeTexture`: Skia's colour types cover nine of the thirteen formats, and
the other four are read as four floats and narrowed in TypeScript.

`canvasDevice()` answers the device the canvases share, beyond the standard
and named so: a program that does its WebGPU work there meets its canvases
without a copy.

**Graphite has no copy on write.** Its `makeImageSnapshot` copies every
time, and a surface read back while a legacy snapshot is cached makes Skia
warn. Snapshots go through `SkSurfaces::AsImageCopy`, and `drawImage` of a
2D canvas keeps its copy until the surface's generation moves.

## Globals, frames of video, and the errors a page throws

`OffscreenCanvas`, its context, `ImageBitmap`, `ImageData`, `Path2D` and
`createImageBitmap` are globals as they are in a page and a worker,
`lib/global/canvas/`, the same objects `ferrits:canvas` exports. A
`VideoFrame` is a `CanvasImageSource` through `CanvasVideoFrame`, the three
methods it answers its picture and its display size by, and
`docs/design/media.md` has what that picture is. A refusal is a
`DOMException` under the standard's name, as a page's is, rather than an
`Error` whose message starts with the name.

## The geometry under it

`getTransform` answers a `DOMMatrix`, which is the Geometry Interfaces'
rather than a canvas's: `lib/@ferrits/geometry/` is the whole of
`runtime/vendor/w3c/geometry.idl`, pinned from webref, and the eight
interfaces are globals through `lib/global/geometry/` the way the WebGPU
names are, the five dictionaries beside them as the global types a page's
program writes, `DOMRectInit` being what a `VideoFrame`'s rectangles take. A matrix is sixteen numbers in the standard's column-major
order, with a flag for whether it is 2D that only a new matrix clears. A
transform list in a string, `new DOMMatrix("rotate(45deg)")`, is read the
way a page reads one, lengths in `px` and relative ones refused.
`just check canvas` holds all 160 members of the IDL's 13 declarations.

## What the strings mean

**A colour is the whole of CSS Color 4.** `lib/@ferrits/canvas/colour.ts`
reads the 148 named colours, the four hex forms, `rgb()`, `hsl()` and
`hwb()` in both syntaxes, `lab()`, `lch()`, `oklab()`, `oklch()` and
`color()` over the nine predefined spaces, with the matrices CSS Color 4's
own sample code carries. It used to know thirteen names and silently kept
the old colour for `cornflowerblue`. A colour outside sRGB is clipped into
it, the canvas being sRGB, and reads back as `#rrggbb` or `rgba(...)`, which
is the standard's serialisation. Setting the same string twice parses it
once.

**A font is the shorthand, weight and slant included.** `font.ts` reads
style, small caps, weight, stretch, the size in any of CSS's units and the
family list, and reads back with the size in pixels and the line height
gone. The shim tries each family in the list in order: fontconfig answers
nothing for a family it does not have, which is what lets the next be
tried. `bold` used to draw regular.

## Three compiler bugs this surface found

`switch` over a string compared pointers, so only a literal subject ever
matched a case; `colour.ts` dispatching on a sliced function name fell
through every case. A method overload narrower than its implementation read
the implementation's sum as the member, which `getContext("2d")` answering
`OffscreenCanvasRenderingContext2D | null` out of a three-way union needed.
Static overload signatures replaced the member rather than joining an
overload set. `tests/conformance/control_flow.ts` and
`overload_union_narrowing.ts` hold all three.

## Two counting bugs the fixtures found

Both are in the compiler rather than in this surface, and both are the kind
`--rc-check` exists for. `docs/design/refcount.md` is the pass.

**A frame object cannot be a sum's payload.** A sum is a tagged pointer, so
`SumNew` over a class instance takes the pointer and its drop frees what it
points at. The escape analysis had put `new CanvasGradient(...)` in the
frame, having seen nothing keep it, and the sum's release then freed the
frame. `mark_frame_locals` now takes any local reaching a `SumNew` to the
heap, and rewrites the allocation as well as the local, because `emit` reads
the rvalue.

**A re-tag stored into a container keeps what it names.** `this._fillPaint =
value`, where the parameter is one union and the field another, lowers to
`SumRetag`, which rewrites a pointer's low bits and answers the same
allocation. `retained_locals` did not count that as a keep, so the parameter
was borrowed and no reference was taken; the caller's release left the field
pointing at freed memory.

## What is left

- `drawFocusIfNeeded` is declared and draws nothing, correctly: its
  parameter is `never`, there being no element a program here could pass.

`display-p3`, `float16` canvases, `ImageData` with `pixelFormat: "rgba-float16"`
(`Uint8ClampedArray | Float16Array` with full compiler TypedArray-union indexing),
`OffscreenCanvas` 2D rendering inside `Worker` threads (`tests/canvas/worker.ts`),
and HDR `OffscreenCanvas` WebGPU (`rgba16float`, `display-p3`,
`toneMapping: { mode: "extended" }`) -> 2D interop (`tests/canvas/external_texture.ts`,
`tests/canvas/hdr_p3.ts`) are all built and verified live under `--rc-check`.
