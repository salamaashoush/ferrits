# WebGPU coverage and ownership

`tsllvm:webgpu` (`@tsllvm/webgpu`) implements buffers and mapping, textures,
samplers, shaders and their diagnostics, bind groups, render and compute
pipelines, passes, bundles, queries and canvas presentation in TypeScript over
native Dawn and browser WebGPU bridges. Eight typed fixtures pass on native
Dawn hardware with RC checking. Browser execution is pending; neither these
tests nor the standalone C check establish full WebGPU parity or performance
parity, and the CTS has not been run.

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

These are eight passing fixtures, not CTS results. Browser compile/run results
are pending. Sanitizer coverage, additional descriptor/conversion edges,
indirect dispatch, nonempty dynamic offsets, device loss and cross-target
differential behavior remain verification work. Expected invalid-map validation
is not evidence of device-loss or uncaptured-event delivery.

## Countable interface ledger

`U` means an implemented path whose full cross-target behavior is unverified.
The native fixture evidence above applies to exercised subsets of these paths.
`P` means a specified subset exists; the missing part is stated.
`M` means missing from the typed package/bridge. A name in an SDK header or an
ambient declaration does not count as an implementation. No interface member
is classified as verified by the standalone C test.

The baseline contains 36 interfaces, seven mixins and five constant namespaces.
Three partial-interface blocks are merged into `GPUDevice` below. There are
190 direct IDL member declarations.

**The table below is 2026-09-20's and predates the rendering, texture, query,
bundle, canvas, capability and shader-diagnostic members.** Its aggregate is
therefore not what the compiler answers today and its rows are being recounted
against the pinned IDL; what a member does is the fixture list above and
`crates/tsllvm/src/api/webgpu.rs`, which the gate holds to the runtime. Each overload,
constructor, attribute, constant, and `setlike` declaration counts once.
Inherited/mixin members are counted at their declaration, not duplicated for
each consumer. Empty interfaces remain listed. Dictionaries, enums and members
inherited from external standards (`EventTarget`, `Event`, `DOMException`) are
tracked separately and are not hidden in this denominator.

| Interface or namespace | U: implemented, not full parity | P or M: incomplete/missing |
| --- | --- | --- |
| `GPU` | `requestAdapter` | M: `getPreferredCanvasFormat`, `wgslLanguageFeatures` |
| `GPUAdapter` | `info`, `requestDevice` | M: `features`, `limits` |
| `GPUAdapterInfo` | `vendor`, `architecture`, `device`, `description`, `isFallbackAdapter` | M: `subgroupMinSize`, `subgroupMaxSize` |
| `GPUSupportedLimits` | None | M: all 36 attributes listed below |
| `GPUSupportedFeatures` | None | M: `readonly setlike<DOMString>` |
| `WGSLLanguageFeatures` | None | M: `readonly setlike<DOMString>` |
| `GPUDevice` (including all partial blocks) | `queue`, `destroy`, `createBuffer`, `createCommandEncoder`, `pushErrorScope`, `popErrorScope` | P: `createShaderModule` lacks compilation hints; `createComputePipeline` supports only automatic layout; `createBindGroup` takes buffers, texture views and samplers, not external textures. M: `features`, `limits`, `adapterInfo`, `createTexture`, `createSampler`, `importExternalTexture`, `createBindGroupLayout`, `createPipelineLayout`, `createRenderPipeline`, `createComputePipelineAsync`, `createRenderPipelineAsync`, `createRenderBundleEncoder`, `createQuerySet`, `lost`, `onuncapturederror` |
| `GPUBuffer` | `size`, `usage`, `mapState`, `mapAsync`, `getMappedRange`, `unmap`, `destroy` | None |
| `GPUBufferUsage` | `MAP_READ`, `MAP_WRITE`, `COPY_SRC`, `COPY_DST`, `INDEX`, `VERTEX`, `UNIFORM`, `STORAGE`, `INDIRECT`, `QUERY_RESOLVE` | None |
| `GPUMapMode` | `READ`, `WRITE` | None |
| `GPUTexture` | None | M: `createView`, `destroy`, `width`, `height`, `depthOrArrayLayers`, `mipLevelCount`, `sampleCount`, `dimension`, `format`, `usage`, `textureBindingViewDimension` |
| `GPUTextureUsage` | None | M: `COPY_SRC`, `COPY_DST`, `TEXTURE_BINDING`, `STORAGE_BINDING`, `RENDER_ATTACHMENT`, `TRANSIENT_ATTACHMENT` |
| `GPUTextureView` | None | M: interface and inherited label; no direct members |
| `GPUExternalTexture` | None | M: interface and inherited label; no direct members |
| `GPUSampler` | None | M: interface and inherited label; no direct members |
| `GPUBindGroupLayout` | Interface exists; no direct members | Obtained from compute pipelines; explicit layout construction is missing |
| `GPUBindGroup` | Interface exists; no direct members | Creation accepts buffers, texture views and samplers |
| `GPUPipelineLayout` | None | M: interface and inherited label; no direct members |
| `GPUShaderStage` | None | M: `VERTEX`, `FRAGMENT`, `COMPUTE` |
| `GPUShaderModule` | Interface exists | M: `getCompilationInfo` |
| `GPUCompilationMessage` | None | M: `message`, `type`, `lineNum`, `linePos`, `offset`, `length` |
| `GPUCompilationInfo` | None | M: `messages` |
| `GPUPipelineError` | None | M: constructor, `reason`; DOMException inheritance |
| `GPUComputePipeline` | Interface exists; no direct members | Automatic layout only; mixin coverage below |
| `GPURenderPipeline` | None | M: interface and mixins; no direct members |
| `GPUColorWrite` | None | M: `RED`, `GREEN`, `BLUE`, `ALPHA`, `ALL` |
| `GPUCommandBuffer` | Interface exists; no direct members | Label is accounted for under `GPUObjectBase` |
| `GPUCommandEncoder` | `finish` | P: offset-taking `copyBufferToBuffer` requires explicit size; `beginComputePass` lacks timestamp writes. M: short `copyBufferToBuffer(source, destination, size?)` overload, `beginRenderPass`, `copyBufferToTexture`, `copyTextureToBuffer`, `copyTextureToTexture`, `clearBuffer`, `resolveQuerySet` |
| `GPUComputePassEncoder` | `setPipeline`, `dispatchWorkgroups`, `dispatchWorkgroupsIndirect`, `end` | Mixin coverage below |
| `GPURenderPassEncoder` | None | M: `setViewport`, `setScissorRect`, `setBlendConstant`, `setStencilReference`, `beginOcclusionQuery`, `endOcclusionQuery`, `executeBundles`, `end` |
| `GPURenderBundle` | None | M: interface and inherited label; no direct members |
| `GPURenderBundleEncoder` | None | M: `finish` |
| `GPUQueue` | `submit`, `onSubmittedWorkDone`, `writeBuffer` | M: `writeTexture`, `copyExternalImageToTexture` |
| `GPUQuerySet` | None | M: `destroy`, `type`, `count` |
| `GPUCanvasContext` | None | M: `canvas`, `configure`, `unconfigure`, `getConfiguration`, `getCurrentTexture` |
| `GPUDeviceLostInfo` | None | M: `reason`, `message` |
| `GPUError` | `message` | None |
| `GPUValidationError` | Constructor | None |
| `GPUOutOfMemoryError` | Constructor | None |
| `GPUInternalError` | Constructor | None |
| `GPUUncapturedErrorEvent` | None | M: constructor, `error`; Event inheritance |

The missing `GPUSupportedLimits` attributes, in IDL order:

```text
maxTextureDimension1D, maxTextureDimension2D, maxTextureDimension3D,
maxTextureArrayLayers, maxBindGroups, maxBindGroupsPlusVertexBuffers,
maxImmediateSize, maxBindingsPerBindGroup,
maxDynamicUniformBuffersPerPipelineLayout,
maxDynamicStorageBuffersPerPipelineLayout, maxSampledTexturesPerShaderStage,
maxSamplersPerShaderStage, maxStorageBuffersPerShaderStage,
maxStorageBuffersInVertexStage, maxStorageBuffersInFragmentStage,
maxStorageTexturesPerShaderStage, maxStorageTexturesInVertexStage,
maxStorageTexturesInFragmentStage, maxUniformBuffersPerShaderStage,
maxUniformBufferBindingSize, maxStorageBufferBindingSize,
minUniformBufferOffsetAlignment, minStorageBufferOffsetAlignment,
maxVertexBuffers, maxBufferSize, maxVertexAttributes, maxVertexBufferArrayStride,
maxInterStageShaderVariables, maxColorAttachments,
maxColorAttachmentBytesPerSample, maxComputeWorkgroupStorageSize,
maxComputeInvocationsPerWorkgroup, maxComputeWorkgroupSizeX,
maxComputeWorkgroupSizeY, maxComputeWorkgroupSizeZ,
maxComputeWorkgroupsPerDimension
```

Accepting these names in `requiredLimits` does not implement reading them from
`adapter.limits` or `device.limits`.

| Mixin | Status and direct members | Consumers in the pinned IDL |
| --- | --- | --- |
| `GPUObjectBase` | P: `label` exists on device, buffer, queue, command encoder/buffer, shader module, compute pipeline/pass, bind group/layout; other consumers are missing | `GPUDevice`, `GPUBuffer`, `GPUTexture`, `GPUTextureView`, `GPUExternalTexture`, `GPUSampler`, `GPUBindGroupLayout`, `GPUBindGroup`, `GPUPipelineLayout`, `GPUShaderModule`, `GPUComputePipeline`, `GPURenderPipeline`, `GPUCommandBuffer`, `GPUCommandEncoder`, `GPUComputePassEncoder`, `GPURenderPassEncoder`, `GPURenderBundle`, `GPURenderBundleEncoder`, `GPUQueue`, `GPUQuerySet` |
| `NavigatorGPU` | M: `gpu`. The package export `gpu` is not this global property | `Navigator`, `WorkerNavigator` |
| `GPUPipelineBase` | P: `getBindGroupLayout` exists on compute pipelines, not render pipelines | `GPUComputePipeline`, `GPURenderPipeline` |
| `GPUCommandsMixin` | Empty marker; command and compute-pass encoders exist, other consumers missing | `GPUCommandEncoder`, `GPUComputePassEncoder`, `GPURenderPassEncoder`, `GPURenderBundleEncoder` |
| `GPUBindingCommandsMixin` | P: both `setBindGroup` overloads (sequence and shared Uint32Array) exist on compute passes only. M: `setImmediates` | `GPUComputePassEncoder`, `GPURenderPassEncoder`, `GPURenderBundleEncoder` |
| `GPUDebugCommandsMixin` | M: `pushDebugGroup`, `popDebugGroup`, `insertDebugMarker` | `GPUCommandEncoder`, `GPUComputePassEncoder`, `GPURenderPassEncoder`, `GPURenderBundleEncoder` |
| `GPURenderCommandsMixin` | M: `setPipeline`, `setIndexBuffer`, `setVertexBuffer`, `draw`, `drawIndexed`, `drawIndirect`, `drawIndexedIndirect` | `GPURenderPassEncoder`, `GPURenderBundleEncoder` |

Each missing readonly setlike also lacks its WebIDL-generated `size`, `has`,
`entries`, `keys`, `values`, `forEach`, and iterator behavior. Neither generates
mutable `add`, `delete`, or `clear` methods. The device's inherited EventTarget
methods are not connected to native/browser GPU error or loss delivery.

## Descriptor and type coverage

Of 62 dictionaries, eight have implemented field sets, seven are partial, and
47 are missing. Complete field sets are not a claim of full conversion parity:

- `GPUObjectDescriptorBase`: `label`.
- `GPUDeviceDescriptor`: inherited `label`, `requiredFeatures`, `requiredLimits`,
  `defaultQueue`. Native feature validation covers the 23 standard names;
  native required-limit conversion covers the 36 names above, including the
  four compatibility-mode limits in Dawn's chained limits structure.
- `GPUBufferDescriptor`: inherited `label`, `size`, `usage`, `mappedAtCreation`.
- `GPUCommandEncoderDescriptor`, `GPUCommandBufferDescriptor`,
  `GPUQueueDescriptor`: inherited `label`.
- `GPUProgrammableStage`: `module`, optional `entryPoint`, and finite `constants`.
- `GPUBufferBinding`: `buffer`, optional `offset` and `size`.

Partial dictionaries:

- `GPURequestAdapterOptions`: `featureLevel`, `powerPreference`,
  `forceFallbackAdapter`; `xrCompatible` is missing.
- `GPUShaderModuleDescriptor`: `label` and WGSL `code`; `compilationHints` is missing.
- `GPUPipelineDescriptorBase`: `label` and `layout: "auto"` are represented inline
  in the compute descriptor. The named base declaration and explicit
  `GPUPipelineLayout` alternative are missing.
- `GPUComputePipelineDescriptor`: `compute`; inherited layout is restricted to `"auto"`.
- `GPUBindGroupDescriptor`: `label`, `layout`, `entries`; entries are restricted
  to buffer-binding resources.
- `GPUBindGroupEntry`: `binding`, `resource`, where a resource is a
  `GPUBufferBinding`, a `GPUTextureView` or a `GPUSampler`. A
  `GPUExternalTexture` is the alternative that is missing.
- `GPUComputePassDescriptor`: inherited `label`; `timestampWrites` is missing.

The remaining 47 dictionaries have no typed implementation:

```text
GPUTextureDescriptor, GPUTextureViewDescriptor, GPUExternalTextureDescriptor,
GPUSamplerDescriptor, GPUBindGroupLayoutDescriptor, GPUBindGroupLayoutEntry,
GPUBufferBindingLayout, GPUSamplerBindingLayout, GPUTextureBindingLayout,
GPUStorageTextureBindingLayout, GPUExternalTextureBindingLayout,
GPUPipelineLayoutDescriptor, GPUShaderModuleCompilationHint,
GPUPipelineErrorInit, GPURenderPipelineDescriptor,
GPUPrimitiveState, GPUMultisampleState, GPUFragmentState, GPUColorTargetState,
GPUBlendState, GPUBlendComponent, GPUDepthStencilState, GPUStencilFaceState,
GPUVertexState, GPUVertexBufferLayout, GPUVertexAttribute,
GPUTexelCopyBufferLayout, GPUTexelCopyBufferInfo, GPUTexelCopyTextureInfo,
GPUCopyExternalImageDestInfo, GPUCopyExternalImageSourceInfo,
GPUComputePassTimestampWrites,
GPURenderPassTimestampWrites, GPURenderPassDescriptor,
GPURenderPassColorAttachment, GPURenderPassDepthStencilAttachment,
GPURenderPassLayout, GPURenderBundleDescriptor, GPURenderBundleEncoderDescriptor,
GPUQuerySetDescriptor, GPUCanvasToneMapping, GPUCanvasConfiguration,
GPUUncapturedErrorEventInit, GPUColorDict, GPUOrigin2DDict, GPUOrigin3DDict,
GPUExtent3DDict
```

Four of the 34 enums have package string-union declarations and consumer paths:
`GPUFeatureName`, `GPUPowerPreference`, `GPUBufferMapState`, `GPUErrorFilter`.
`GPUAutoLayoutMode` is represented by the inline literal `"auto"`, without a
named exported type. The other 29 are missing:

```text
GPUTextureDimension, GPUTextureViewDimension, GPUTextureAspect, GPUTextureFormat,
GPUAddressMode, GPUFilterMode, GPUMipmapFilterMode, GPUCompareFunction,
GPUBufferBindingType, GPUSamplerBindingType, GPUTextureSampleType,
GPUStorageTextureAccess, GPUCompilationMessageType, GPUPipelineErrorReason,
GPUPrimitiveTopology, GPUFrontFace, GPUCullMode,
GPUBlendFactor, GPUBlendOperation, GPUStencilOperation, GPUIndexFormat,
GPUVertexFormat, GPUVertexStepMode, GPULoadOp, GPUStoreOp, GPUQueryType,
GPUCanvasAlphaMode, GPUCanvasToneMappingMode, GPUDeviceLostReason
```

The package currently uses `number` for numeric WebIDL typedefs and a
`GPUAllowSharedBufferSource` union for buffer input. The specification's full
typedef declarations, dictionary conversions, overload selection, global
exposure, property descriptors and constructor restrictions are not established
as conformant by these type declarations.

## Backend and ownership

The source boundaries are
[the TypeScript package](../../lib/@tsllvm/webgpu/index.ts),
[compiler API table](../../crates/tsllvm/src/api/webgpu.rs),
[shared C contract](../../runtime/webgpu.h),
[native bridge](../../runtime/webgpu.c),
[browser bridge](../../runtime/webgpu_web.c), and
[`Host.gpuImports`](../../runtime/browser/tsllvm.js).

Native objects are counted `GPUValue` handles with per-kind Dawn handles and
strong parent references. The loader opens `TSLLVM_DAWN_LIBRARY`, or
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

Reproducible SDK acquisition, build/package metadata, revision checks and
cross-target distribution remain missing. The tested SDK is a local Linux
build; macOS/Metal, Windows/D3D12, additional Vulkan drivers, fallback adapters
and worker lifetimes are unverified. WASI deliberately refuses the surface
because it has no GPU host.

Window presentation is not connected. Native surfaces must acquire the shared
SDL window's renderer lease and retain it until the actual Dawn surface is
released, not merely unconfigured. Browser presentation must use the shared
canvas owner and context-type exclusivity. `GPUCanvasContext`, canvas/window
configuration, swapchain resizing, presentation and headless texture readback
are still missing. See [windowing.md](windowing.md).

Shader diagnostics and hints, WGSL feature reporting, explicit pipeline/bind
group layouts, non-buffer binding resources, asynchronous compute pipelines,
compute timestamps/debug commands, render pipelines/passes, textures/samplers,
render bundles, queries, external images, device loss/recovery, and the CTS
remain work. The passing transfer and compute fixtures do not establish
rendering capability, Rust performance parity, or readiness to replace
Saladin's renderer.
