# WebGPU coverage and ownership

`ferrits:webgpu` (`@ferrits/webgpu`) implements the pinned `webgpu.idl` over
native Dawn and browser WebGPU bridges: buffers and mapping, textures,
samplers, shaders and their diagnostics, explicit and automatic layouts, bind
groups over every resource kind, render and compute pipelines both
synchronous and asynchronous, passes, bundles, immediates, queries, canvas
presentation, device loss and uncaptured errors. `just check webgpu` checks
every member the IDL declares against the package with the compiler, and runs
fifteen typed fixtures and an example against a real device under
`--rc-check`.

The names are globals as well as exports, so a program written for a page or
for Deno compiles here unchanged:
[tests/webgpu/globals.ts](../../tests/webgpu/globals.ts) imports nothing at
all, and `deno run --unstable-webgpu` on that same file prints the same line
(Deno 2.9.6).

A page runs the same package over its own `navigator.gpu`:
[tests/browser/webgpu.ts](../../tests/browser/webgpu.ts) computes, reads back,
takes an uncaptured error and loses its device in headless Chromium under
SwiftShader, which the browser group runs with `FERRITS_WEBGPU_SOFTWARE=1`.
A software adapter is a real implementation of the surface and not a hardware
measurement.

What that does not establish: the CTS has not been run, and one frame loop
against [`benchmarks/webgpu/frames.c`](../../benchmarks/webgpu/frames.c) is
not a statement about every workload.

## Version and evidence

Coverage baseline: 2026-09-20, pinned `gpuweb/webgpu.idl`.

- Dawn: `2f4b7a3c5ca386efcef670bd96ebc320be18a392`.
- GPUWeb: `e95743d3940e0ff3c267ab55ced9ae6120c7d416`, pinned by Dawn's `DEPS`.
- CTS dependency: `81aeeb49e5b15587ec6c1f59b2fdcb4074ffcf63`, also pinned by
  Dawn. The CTS has not been run against this binding.
- The unmodified generated C header is
  [runtime/vendor/dawn/include/dawn/webgpu.h](../../runtime/vendor/dawn/include/dawn/webgpu.h);
  [NOTICE](../../runtime/vendor/dawn/NOTICE) records its origin and required
  matching shared-library revision.

The primary sources are Dawn's `src/dawn/dawn.json`, generated C header,
`src/dawn/node/binding/{GPU,GPUAdapter,GPUBuffer,GPUQueue}.cpp`, and the pinned
GPUWeb IDL. The local source checkouts are outside this repository; their paths
are not SDK installation contracts.

[tests/webgpu/native.c](../../tests/webgpu/native.c) passed against the real
Vulkan backend on an NVIDIA GeForce RTX 5090, driver 610.57.04. It requests an
adapter and device, uploads 1,024 bytes, encodes a buffer copy, submits, maps
staging storage, compares every word, captures a deliberate validation error,
and releases the handles. It rejects a missing adapter or Null backend.
[Its README](../../tests/webgpu/README.md) gives the standalone command.
This tests Dawn's C ABI, not the compiler, runtime ownership, TypeScript library,
browser bridge, rendering, or performance.

The following typed fixtures passed on native Dawn hardware with `--rc-check`:

- [buffers.ts](../../tests/webgpu/buffers.ts): buffer upload/copy/readback,
  descriptor labels, mapping states, overlap rejection, protected transfer,
  unmap detachment, typed validation scopes, and device-destruction detachment.
- [compute.ts](../../tests/webgpu/compute.ts): WGSL compilation, an automatic-layout
  compute pipeline with an override constant, storage-buffer binding, dispatch,
  exact readback of all 64 output words, and invalid-shader validation.
- [lifetimes.ts](../../tests/webgpu/lifetimes.ts): reservations outliving dropped
  views, mapped-write persistence, immediate abort and replacement mapping,
  buffer-destruction detachment, DOMException identity, and rejection paths.
- [render.ts](../../tests/webgpu/render.ts): a render pipeline, a pass with
  viewport, scissor, blend constant, stencil reference, debug groups and an
  occlusion query, a bundle, exact pixel readback, and a rejected draw count.
- [textures.ts](../../tests/webgpu/textures.ts): textures, views, samplers and
  the copies between a buffer and a texture.
- [validation.ts](../../tests/webgpu/validation.ts): the typed error classes an
  error scope answers with.
- [capabilities.ts](../../tests/webgpu/capabilities.ts): the adapter's and the
  device's features and limits, a requested limit against an unrequested one,
  the consumed adapter's second request, subgroup sizes, the preferred canvas
  format, WGSL language features, shader compilation messages, and both
  asynchronous pipeline creators including the `GPUPipelineError` an invalid
  module rejects with.
- [surface.ts](../../tests/webgpu/surface.ts): a context over a native window,
  its configuration and defaults, one texture a frame across eight frames, a
  resize, unconfiguration and reconfiguration.
- [layouts.ts](../../tests/webgpu/layouts.ts): an explicit bind group layout
  over all four resource shapes, a pipeline layout, a bind group the layout
  rejects, an entry naming two resources, and a dispatch with a dynamic
  offset through the explicit layout.
- [lost.ts](../../tests/webgpu/lost.ts): one promise a device, pending while
  it lives, and the reason and message a destroy answers with.
- [errors.ts](../../tests/webgpu/errors.ts): an uncaptured error reaching
  both a handler and a listener, typed, and the event's own constructor.
- [immediates.ts](../../tests/webgpu/immediates.ts): a pipeline layout with an
  immediate block, a shader reading it, and a source range that is refused.
- [ranges.ts](../../tests/webgpu/ranges.ts): the edges of an enforced range,
  a NaN and an infinity among them, against a fraction that truncates.
- [globals.ts](../../tests/webgpu/globals.ts): the same surface with nothing
  imported, which is what a page's and Deno's programs write:
  `navigator.gpu`, the five constant namespaces and every interface by its own
  name, through to a dispatch and a lost device.
- [timestamps.ts](../../tests/webgpu/timestamps.ts): a query set of
  timestamps, a pass that writes one at each end, the resolve into a buffer
  and a write index past the end of the set. Dawn quantises a timestamp to a
  hundred microseconds, so what the readings are held to is that both were
  written and that time did not run backwards.
- [examples/webgpu/cubes.ts](../../examples/webgpu/cubes.ts): ten thousand
  instanced cubes with a depth attachment, four-sample multisampling resolved
  into the surface, a sampled texture and a camera written every frame.

These are fifteen passing fixtures and an example, not CTS results. Sanitizer
coverage, cross-target differential behaviour and external image sources
against real video frames remain verification work.

## Countable interface ledger

The count is the gate's, not prose, and so is the checking: `just check
webgpu` reads the pinned `webgpu.idl` and writes a TypeScript program that
names every member it declares, which the compiler then checks.
**All 694 members across 139 declarations live on their exact standard
interfaces (zero `ELSEWHERE` exceptions).**

Reaching a member as a type rather than calling it is what makes that
possible: `GPUDevice["createBuffer"]` needs no arguments and no device, so
the whole standard is one file that compiles without a GPU. What each kind of
member turns into:

- An attribute or a dictionary member is an indexed access,
  `GPUBuffer["mapState"]`, which fails where the package does not declare it
  on that type.
- An operation is that and an assertion that what it found is callable, so a
  property standing where the standard declares a method is an error.
- An enumeration is checked in both directions: every string the standard
  declares is assignable to the package's union, and the union is assignable
  back, so a value the package invented fails as loudly as one it dropped.
- A flag constant is compared to the number the IDL gives it. These are the
  one part that runs, and reading them opens nothing.
- A `constructor` is an assertion that the exported class is newable.
- `setlike<DOMString>` is `has` and `size`.

This used to ask whether the member's name appeared anywhere in the package's
source, which `gpu` satisfies by accident and a member on the wrong class
satisfies on purpose. It counted 256 members because it read lines, and
`copyBufferToBuffer` is six of them.

One member is not on the interface the standard puts it on, and the check
names it rather than passing over it. It is held to existing by
[tests/browser/webgpu.ts](../../tests/browser/webgpu.ts), which imports it;
the exception fails if the IDL stops declaring the member or that file stops
naming it, so the list cannot become a place a gap hides.

What the check still does not answer is a signature: argument types, arity
and nullability are not compared to the IDL, and neither are extended
attributes beyond the two the fixtures cover, `[EnforceRange]` in
`ranges.ts` and `[SameObject]` in `lost.ts`. Behaviour is the fixtures, and
the CTS is what would hold the rest.

`importExternalTexture` takes a video, which only a page has, and its handle
is a `JsValue`, which a native build refuses to name at all, so it is in
`ferrits:webgpu/browser` rather than on `GPUDevice`. A native program that
imports that specifier is told what it reached for; one that imports
`ferrits:webgpu` never mentions a document. The page's
`copyExternalImageToTexture` over a page's images is there too.

**`GPUQueue.copyExternalImageToTexture` is on the queue natively**, over
`ferrits:canvas`'s `ImageBitmap`, `ImageData` and `OffscreenCanvas`. The
source type is a structural interface each of the three meets, with a
method that makes the copy: the copy is Skia's, and a program that never
draws in two dimensions never links it. The queue makes the standard's
checks, a throw for a source rectangle outside the image and a validation
error on the device, through `DeviceInjectError`, for a destination without
`RENDER_ATTACHMENT` and `COPY_DST`, not 2D, multisampled or of a format the
standard does not list. `docs/design/canvas.md` has how the copy is made.

**A `GPUCanvasContext` has two backings**: a window's swapchain, and for
`OffscreenCanvas.getContext("webgpu")` a texture of the canvas's size the
context makes on the configured device, with `COPY_SRC` and
`TEXTURE_BINDING` added so a 2D context can draw it. The class is generic
over its `canvas`, so a window's context answers the window and an
offscreen one the canvas, each by identity.

Three things the surface declares and refuses by name rather than answering
approximately:

- `GPUShaderModuleDescriptor.compilationHints`, which Dawn's C surface has
  nothing behind.
- `GPURequestAdapterOptions.xrCompatible`, there being no session to be
  compatible with.
- A windowed swapchain configuration whose colour space is not `srgb` or whose
  tone mapping is not `standard`, which the pinned Dawn declines through
  `SurfaceColorManagement`. (`OffscreenCanvas.getContext("webgpu")` supports
  `rgba16float`, `display-p3`, and `toneMapping: { mode: "extended" }`
  directly, verified in `tests/canvas/external_texture.ts`.)

`GPUDevice.importExternalTexture` and `GPUBindGroupLayout` / `GPUBindGroup`
`externalTexture` (`texture_external` in WGSL) are built natively over Dawn's
`wgpuDeviceCreateExternalTexture` for `VideoFrame`, `OffscreenCanvas`,
`ImageBitmap`, and `ImageData` (`tests/canvas/external_texture.ts`), while
`ferrits:webgpu/browser` provides the browser `JsValue` helpers beside them.
Worker-thread WebGPU compute is verified in `tests/webgpu/worker.ts`.

`GPUDevice.lost` settles rather than rejects and carries the reason Dawn
reports; `onuncapturederror` and `addEventListener` both reach the one
handler the runtime keeps, and what nothing handles is printed the way a
page's console prints it.

## The globals, and what a global is

The specification puts every one of these names on the global object and
gives no module to import them from. `navigator.gpu.requestAdapter()` and
`GPUBufferUsage.STORAGE` are what a program written for a page says, and Deno
says the same: it installs the whole surface on its global scope, lazily, so
that a program which never touches WebGPU does not pay for it
(`runtime/js/98_global_scope_shared.js`). The same program has to compile
here, so the names are globals here too.

[lib/global/webgpu/index.ts](../../lib/global/webgpu/index.ts) is the file
behind them, and its rows in `GLOBAL_SOURCES` are how the loader finds it: a
name is a dependency of the file that leaves it unresolved, so a program that
never writes `GPUBufferUsage` never links the package. That is the laziness
Deno pays for at run time, decided while compiling instead.

`ferrits:webgpu` is the same surface under a specifier, for a program that
would rather import than lean on a global, and the two spell one
implementation: `import { gpu }` and `navigator.gpu` are the same object, not
copies of it.

**A global is a value or a namespace, and which one is what its file
exports.** `Temporal` is a namespace: `Temporal.Instant` is the module's
export and the name itself is not a value. These are the other shape. The
file exports a binding of the global's own name, so the global *is* that
binding: `GPUBufferUsage.STORAGE` reads a property of an object, `x
instanceof GPUValidationError` names a class, and `const d: GPUDevice` names
a type. `bind_globals` in `crates/ferrits/src/infer/decl.rs` is where the two
part company, and it binds the export exactly as an `import` of the name
would: nothing in the program wrote one, so the reference resolves to no
symbol of its own and `Analysis::global_values` is where the exporting file's
is.

`navigator` carries one member, which is `NavigatorGPU`, the mixin the
specification defines. A page's own `Navigator`, with its user agent and its
clipboard, is `window.navigator` in `ferrits:dom` and is a different object;
reading anything else off this one is an error naming what was asked for.

## Backend and ownership

The source boundaries are
[the TypeScript package](../../lib/@ferrits/webgpu/index.ts),
[the globals over it](../../lib/global/webgpu/index.ts),
[compiler API table](../../crates/ferrits/src/api/webgpu.rs),
[shared C contract](../../runtime/webgpu.h),
[native bridge](../../runtime/webgpu.c),
[browser bridge](../../runtime/webgpu_web.c), and
[`Host.gpuImports`](../../runtime/browser/ferrits.js).

Native objects are counted `GPUValue` handles with per-kind Dawn handles and
strong parent references. The loader opens `FERRITS_DAWN_LIBRARY`, or
`libwebgpu_dawn.so`, then resolves the pinned C procedures dynamically. Ordinary
programs do not acquire a Dawn link dependency. A missing SDK is an explicit
`NotSupportedError`, not a Null-backend substitute.

Each native instance has an external loop source. Pending callback contexts
retain their initiating GPU object and promise. Only pending work references
the source; otherwise it is suspended and unreferenced. All operation callbacks
use `AllowProcessEvents`; a scheduled poll calls `InstanceProcessEvents` without
a blocking wait loop and temporarily retains the instance across callbacks.

Native mappings use externally backed ArrayBuffers with a private detach key.
Range records hold weak ArrayBuffer pointers; a live ArrayBuffer retains its
GPU buffer. Collecting the ArrayBuffer does not remove the overlap reservation.
Unmap/buffer destruction detaches mappings before Dawn invalidates storage.
Device destruction walks a weak child-buffer list and detaches their mappings
first. Map cancellation rejects immediately; stale completions must not clear
a replacement pending map. Native RC fixtures exercise these paths; browser
and sanitizer verification remain pending.

Browser operations use real `navigator.gpu` objects through checked imports
and promise continuations. Wasm cannot alias the browser's mapped ArrayBuffer:
the bridge copies mapped bytes into linear memory and flushes them back on
unmap, retaining reservations until then. Destroy discards mappings and detaches
the corresponding runtime buffers. This extra copy is a browser transport cost,
not a claimed zero-copy path.

Error scopes convert actual validation/out-of-memory/internal results to the
three typed GPU error classes. Native uncaptured errors currently produce
nonthrowing diagnostics. `GPUDevice.lost`, `GPUDeviceLostInfo`, the device
EventTarget surface and uncaptured-error events are missing. Native
operation/abort failures use DOMException identity, checked by the native
lifetime fixture. Full cross-target exception parity remains unverified. A
matching `.name` alone does not establish constructor identity.

## Remaining delivery requirements

Reproducible SDK acquisition, build and package metadata, revision checks and
cross-target distribution remain missing. The tested SDK is a local Linux
build; macOS/Metal, Windows/D3D12, other Vulkan drivers, fallback adapters and
worker lifetimes are unverified. WASI refuses the surface, having no GPU host.

Presentation is connected and measured. A canvas acquires the window's
renderer lease and holds it until the Dawn surface is released rather than
merely unconfigured, and it presents at the end of the turn that acquired its
texture, which is where a page presents one. A frame-interval timer was the
other option and lost half the frames: its deadline is the next frame
boundary, which is when the reader waiting on `nextFrame` wakes, so a program
drawing once per frame overwrote the texture it had not presented yet. Sixty
draws answered thirty-one textures then and answer sixty now.
[windowing.md](windowing.md) has the lease.

**Dawn is built with one patch**, `runtime/vendor/dawn/patches/`. Dawn's
Vulkan swapchain created a semaphore and a fence for every image it acquired
and destroyed both a few frames later. On the NVIDIA driver each of those is
several ioctls into the kernel's resource manager, about ten an acquisition,
and a window clearing itself at sixty frames a second spent 22% of a core in
the kernel doing it; `vkcube` in the same present mode spends nothing. The
patch hands an image's acquire fence, once waited on and reset, to the next
acquisition, and returns the acquire semaphore to a pool the queue keeps once
the submit that waited on it has completed. The frame pacing Dawn does with
the fence is unchanged. Five seconds of that window went from 1.12 seconds of
kernel time to 0.02, and the Canvas 2D empty frame from 1.36 to 0.01.

What is left is the CTS, a browser run of the fixtures rather than a browser
build of them, external image sources exercised against real video frames,
and the platforms above. A draw call through the binding costs seventy
instructions more than the C one and a frame sixteen thousand, both against
[`benchmarks/webgpu/frames.c`](../../benchmarks/webgpu/frames.c) on one
machine with one triangle; a renderer's own numbers are its own.
