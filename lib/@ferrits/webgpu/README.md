# @ferrits/webgpu

WebGPU as the standard spells it, over Dawn on a desktop and over
`navigator.gpu` in a page. The surface is the pinned `webgpu.idl`: `just
check webgpu` turns it into a TypeScript program naming every member it
declares and has the compiler check that against this package, so a member
that is missing, a method that became a property and an enumeration value
that drifted are each a diagnostic naming it. `docs/design/webgpu.md` says
which members are refused by name and why.

```ts
import { Window } from "ferrits:window";
import { gpu, GPUTextureUsage } from "ferrits:webgpu";

const adapter = await gpu.requestAdapter({ powerPreference: "high-performance" });
if (adapter === null) throw new Error("this machine has no WebGPU adapter");
const device = await adapter.requestDevice();

const window = new Window({ width: 960, height: 540, title: "Salama" });
const context = gpu.getContext(window);
context.configure({ device, format: gpu.getPreferredCanvasFormat(), alphaMode: "opaque" });

while (!window.closed) {
  if (await window.nextFrame() === null) break;
  const texture = context.getCurrentTexture();
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginRenderPass({ colorAttachments: [{ view: texture.createView(),
    clearValue: [0.02, 0.03, 0.06, 1], loadOp: "clear", storeOp: "store" }] });
  pass.end();
  device.queue.submit([encoder.finish()]);
}
```

`examples/webgpu/cubes.ts` is the same loop with ten thousand instanced cubes,
a depth attachment, four-sample multisampling and a sampled texture.

## What is different from a page

**A context comes from the `gpu` object, not from a canvas.** There is no
`document` on a desktop, so `gpu.getContext(window)` takes anything carrying a
window's `id`, and `@ferrits/window`'s `Window` is one. Every surface a device
presents to has to come from the instance its adapter came from, which is why
the singleton `gpu` is what answers.

**A frame is presented at the end of the turn that acquired its texture**,
which is where a page presents one. Draw and submit inside the turn that
called `getCurrentTexture`, as the loop above does, and every frame reaches
the surface.

**The two members whose sources are a page's live behind their own
specifier.** `importExternalTexture` and `copyExternalImageToTexture` take an
`HTMLVideoElement`, a `VideoFrame`, an `ImageBitmap` or a canvas, whose
handles a native build refuses to name at all:

```ts
import { importExternalTexture } from "ferrits:webgpu/browser";
```

A native program that imports that specifier is told so while compiling; one
that imports `ferrits:webgpu` never mentions a document.

## The globals are the same objects

Every name here is a global as well as an export, which is what a page and
Deno both have: `navigator.gpu`, `GPUBufferUsage.STORAGE`, `GPUDevice` as a
type and `GPUValidationError` after an `instanceof`. A program that imports
nothing compiles and runs:

```ts
const adapter = await navigator.gpu.requestAdapter();
const device = await adapter!.requestDevice();
const buffer = device.createBuffer({ size: 16, usage: GPUBufferUsage.MAP_READ });
```

`import { gpu }` and `navigator.gpu` answer one object rather than two, and a
program that never writes one of these names never links the package. The
navigator here is `NavigatorGPU`, whose one member is `gpu`; a page's own
`Navigator` is `window.navigator` in `ferrits:dom`.

## What it needs

A desktop build loads Dawn at run time: `FERRITS_DAWN_LIBRARY`, or
`libwebgpu_dawn.so` on the library path. Nothing links Dawn, so a program that
never reaches WebGPU carries no dependency on it, and a missing library is a
`NotSupportedError` rather than a link failure. A page needs nothing: the
browser's own `navigator.gpu` is the implementation.
