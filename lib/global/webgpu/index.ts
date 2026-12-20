// The WebGPU surface as globals, which is how a page and Deno both have it.
//
// The specification puts every one of these on the global object and gives no
// module to import them from: `navigator.gpu.requestAdapter()` and
// `GPUBufferUsage.STORAGE` are what a program written for the web says. Deno
// does the same, lazily, so that a program which never touches WebGPU does
// not pay for it (`runtime/js/98_global_scope_shared.js`).
//
// Here the laziness is the loader's and it is decided while compiling: this
// file is a dependency of a program only where one of these names is
// unresolved in it, so a program that never writes `GPUBufferUsage` never
// links the package. `ferrits:webgpu` is the same surface under a specifier,
// for a program that would rather import than lean on a global, and both
// spell one implementation: the objects are identical, not copies.

export {
  GPU,
  GPUAdapter,
  GPUAdapterInfo,
  GPUBindGroup,
  GPUBindGroupLayout,
  GPUBuffer,
  GPUBufferUsage,
  GPUCanvasContext,
  GPUColorWrite,
  GPUCommandBuffer,
  GPUCommandEncoder,
  GPUCompilationInfo,
  GPUCompilationMessage,
  GPUComputePassEncoder,
  GPUComputePipeline,
  GPUDevice,
  GPUDeviceLostInfo,
  GPUError,
  GPUExternalTexture,
  GPUInternalError,
  GPUMapMode,
  GPUOutOfMemoryError,
  GPUPipelineError,
  GPUPipelineLayout,
  GPUQuerySet,
  GPUQueue,
  GPURenderBundle,
  GPURenderBundleEncoder,
  GPURenderPassEncoder,
  GPURenderPipeline,
  GPUSampler,
  GPUShaderModule,
  GPUShaderStage,
  GPUSupportedFeatures,
  GPUSupportedLimits,
  GPUTexture,
  GPUTextureUsage,
  GPUTextureView,
  GPUUncapturedErrorEvent,
  GPUValidationError,
  WGSLLanguageFeatures,
} from "ferrits:webgpu";
