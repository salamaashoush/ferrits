# Canvas 2D over Skia, on the device WebGPU already has

The surface is the browser's `CanvasRenderingContext2D`, checked against the
pinned `html.idl` the way `webgpu.idl` is checked. What draws it is Skia's
Graphite backend running on **the same `WGPUDevice` the WebGPU surface
created**, so a program has one adapter, one device, one queue and one
swapchain however many APIs it draws with.

Most of it is built: paths, styles, transforms, text, gradients, patterns,
images, `ImageData` and the compositing modes all draw on the GPU from
TypeScript today, and `tests/canvas/` holds them. What is left is named
under **What is left** below. The measurements are from programs that ran.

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
  skia_enable_ganesh=false  skia_enable_graphite=true  skia_use_dawn=true
  skia_use_freetype=true  skia_use_harfbuzz=true  skia_use_fontconfig=true
  skia_use_libpng_decode=true skia_use_libjpeg_turbo_decode=true skia_use_libwebp_decode=true
'
ninja -C target/skia-graphite skia
```

Skia pins its own Dawn, two days ahead of ours, and fetching it would put a
second Dawn in the process: handles from one do not cross into the other.
`third_party/externals/dawn` is therefore a symlink to
`~/Workspace/vendor/dawn`, so Skia compiles against the headers of the
library the runtime loads. GN still builds `libdawn_combined.a` from that
tree and nothing links it: `libskia.a` is an archive, so what Dawn it reaches
is decided when `libtsllvm_skia.so` is linked, and that is our shared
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
  -I ~/Workspace/vendor/skia -I "$TSLLVM_DAWN_BUILD/gen/include" \
  -I ~/Workspace/vendor/dawn/include \
  -Wl,--whole-archive target/skia-graphite/libskia.a -Wl,--no-whole-archive \
  -L "$TSLLVM_DAWN_BUILD/src/dawn/native" -lwebgpu_dawn \
  -lfontconfig -lfreetype -o target/skia-shim/libtsllvm_skia.so
```

13.3 MB, loaded through `TSLLVM_SKIA_LIBRARY` the way Dawn is loaded through
`TSLLVM_DAWN_LIBRARY`. A program that never draws in two dimensions never
opens it.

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

`tsllvm:canvas` is the TypeScript, `crates/tsllvm/src/api/canvas.rs` the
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

**The wrap is cached on the texture.** A swapchain hands out the same two or
three textures for the life of a configuration, so `SkSurfaces::
WrapBackendTexture` is called once for each rather than once a frame.
`resized()` empties that cache, which is what a reconfigured swapchain needs.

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

**Shaping and bidi are not built, and that is what is still wrong.** Text
goes through `SkFont::unicharToGlyph`, which is a cmap read a code point:
there are no ligatures, no kerning from the font's own tables, no Arabic
joining forms, no Indic reordering, and no bidirectional reordering, so
`שלום` draws reversed. The fix is HarfBuzz through `SkShaper` with
`SkUnicode` under it, and the Skia build here has `skia_use_harfbuzz = true`
with `skia_use_icu = false`, which is why only the primitive shaper is
built. Turning ICU on puts a second copy of it in the binary beside the one
`docs/design/intl.md` already slices per program, which is the decision to
take before the text properties that depend on shaping go in:
`letterSpacing`, `wordSpacing`, `direction`, `lang`, `fontKerning`,
`fontVariantCaps` and `textRendering`.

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

- `letterSpacing`, `wordSpacing`, `direction`, `lang`, `fontKerning`,
  `fontVariantCaps` and `textRendering`, which want the shaper above.
- `fontStretch`, which is a `SkFontStyle` width and wants no shaper.
- `canvas` and `drawFocusIfNeeded`, which name an element there is none of
  here: a canvas is a window.
- `DOMMatrix` as the geometry standard's global, with `DOMPoint`, `DOMRect`
  and `DOMQuad` beside it. The 2D half of it is exported from
  `tsllvm:canvas` until then, which is what `getTransform` answers.
- The `canvas` group in the gate reading `runtime/vendor/whatwg/html.idl`
  through the `Probe` that `crates/gate/src/idl.rs` already takes. It goes
  on when the list above is short enough to pass it.
