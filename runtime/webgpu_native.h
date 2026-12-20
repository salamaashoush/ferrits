// What `webgpu.c` shares with the one unit beside it that needs a window.
//
// The surface a canvas presents to is `webgpu_surface.c` rather than part of
// `webgpu.c` because it is the only WebGPU code that names SDL. An archive
// member is linked whole where nothing strips its sections, which is every
// `--sanitize` build, so while the two were one object a program that only
// computed on the GPU needed the window library to link at all.
#ifndef TS_WEBGPU_NATIVE_H
#define TS_WEBGPU_NATIVE_H

#include "webgpu.h"
#include "async.h"
#include "vendor/dawn/include/dawn/webgpu.h"

#include <stdbool.h>

#define GPU_PROCS(X) \
  X(CreateInstance) X(HasInstanceFeature) X(InstanceRelease) X(InstanceProcessEvents) \
  X(InstanceRequestAdapter) X(AdapterRelease) X(AdapterGetInfo) \
  X(AdapterInfoFreeMembers) X(AdapterHasFeature) X(AdapterRequestDevice) X(DeviceRelease) \
  X(DeviceDestroy) X(DeviceGetQueue) X(DeviceCreateBuffer) \
  X(DeviceCreateCommandEncoder) X(DevicePushErrorScope) X(DevicePopErrorScope) \
  X(DeviceSetLabel) X(QueueRelease) X(QueueSetLabel) X(QueueWriteBuffer) \
  X(QueueSubmit) X(QueueOnSubmittedWorkDone) X(BufferRelease) X(BufferDestroy) \
  X(BufferSetLabel) X(BufferGetSize) X(BufferGetUsage) X(BufferGetMapState) \
  X(BufferMapAsync) X(BufferGetMappedRange) X(BufferGetConstMappedRange) \
  X(BufferUnmap) X(CommandEncoderRelease) X(CommandEncoderSetLabel) \
  X(CommandEncoderCopyBufferToBuffer) X(CommandEncoderFinish) \
  X(CommandBufferRelease) X(CommandBufferSetLabel) \
  X(DeviceCreateShaderModule) X(ShaderModuleRelease) X(ShaderModuleSetLabel) \
  X(DeviceCreateComputePipeline) X(ComputePipelineRelease) X(ComputePipelineSetLabel) \
  X(ComputePipelineGetBindGroupLayout) X(BindGroupLayoutRelease) X(BindGroupLayoutSetLabel) \
  X(DeviceCreateBindGroup) X(BindGroupRelease) X(BindGroupSetLabel) \
  X(CommandEncoderBeginComputePass) X(ComputePassEncoderRelease) X(ComputePassEncoderSetLabel) \
  X(ComputePassEncoderSetPipeline) X(ComputePassEncoderSetBindGroup) \
  X(ComputePassEncoderDispatchWorkgroups) X(ComputePassEncoderDispatchWorkgroupsIndirect) \
  X(ComputePassEncoderEnd) \
  X(DeviceCreateTexture) X(TextureRelease) X(TextureSetLabel) X(TextureDestroy) \
  X(TextureCreateView) X(TextureCreateErrorView) X(TextureViewRelease) X(TextureViewSetLabel) \
  X(TextureGetWidth) X(TextureGetHeight) X(TextureGetDepthOrArrayLayers) \
  X(TextureGetMipLevelCount) X(TextureGetSampleCount) X(TextureGetUsage) \
  X(TextureGetDimension) X(TextureGetFormat) X(TextureGetTextureBindingViewDimension) \
  X(DeviceCreateSampler) X(SamplerRelease) X(SamplerSetLabel) \
  X(CommandEncoderCopyBufferToTexture) X(CommandEncoderCopyTextureToBuffer) \
  X(CommandEncoderCopyTextureToTexture) X(QueueWriteTexture) \
  X(DeviceInjectError) X(CommandEncoderInjectValidationError) \
  X(DeviceCreateRenderPipeline) X(RenderPipelineRelease) X(RenderPipelineSetLabel) X(RenderPipelineGetBindGroupLayout) \
  X(CommandEncoderBeginRenderPass) X(RenderPassEncoderRelease) X(RenderPassEncoderSetLabel) \
  X(DeviceCreateRenderBundleEncoder) X(RenderBundleEncoderRelease) X(RenderBundleEncoderSetLabel) \
  X(RenderBundleEncoderFinish) X(RenderBundleRelease) X(RenderBundleSetLabel) \
  X(RenderPassEncoderSetPipeline) X(RenderPassEncoderSetBindGroup) X(RenderPassEncoderSetVertexBuffer) \
  X(RenderPassEncoderSetIndexBuffer) X(RenderPassEncoderDraw) X(RenderPassEncoderDrawIndexed) \
  X(RenderPassEncoderDrawIndirect) X(RenderPassEncoderDrawIndexedIndirect) X(RenderPassEncoderSetViewport) \
  X(RenderPassEncoderSetScissorRect) X(RenderPassEncoderSetBlendConstant) X(RenderPassEncoderSetStencilReference) \
  X(RenderPassEncoderBeginOcclusionQuery) X(RenderPassEncoderEndOcclusionQuery) X(RenderPassEncoderExecuteBundles) \
  X(RenderPassEncoderEnd) X(RenderPassEncoderPushDebugGroup) X(RenderPassEncoderPopDebugGroup) X(RenderPassEncoderInsertDebugMarker) \
  X(RenderBundleEncoderSetPipeline) X(RenderBundleEncoderSetBindGroup) X(RenderBundleEncoderSetVertexBuffer) \
  X(RenderBundleEncoderSetIndexBuffer) X(RenderBundleEncoderDraw) X(RenderBundleEncoderDrawIndexed) \
  X(RenderBundleEncoderDrawIndirect) X(RenderBundleEncoderDrawIndexedIndirect) \
  X(RenderBundleEncoderPushDebugGroup) X(RenderBundleEncoderPopDebugGroup) X(RenderBundleEncoderInsertDebugMarker) \
  X(CommandEncoderClearBuffer) X(CommandEncoderResolveQuerySet) X(CommandEncoderPushDebugGroup) \
  X(CommandEncoderPopDebugGroup) X(CommandEncoderInsertDebugMarker) \
  X(ComputePassEncoderPushDebugGroup) X(ComputePassEncoderPopDebugGroup) X(ComputePassEncoderInsertDebugMarker) \
  X(DeviceCreateQuerySet) X(QuerySetRelease) X(QuerySetSetLabel) X(QuerySetDestroy) X(QuerySetGetType) X(QuerySetGetCount) \
  X(DeviceCreatePipelineLayout) X(PipelineLayoutRelease) X(PipelineLayoutSetLabel) \
  X(AdapterGetFeatures) X(DeviceGetFeatures) X(SupportedFeaturesFreeMembers) \
  X(AdapterGetLimits) X(DeviceGetLimits) X(InstanceGetWGSLLanguageFeatures) X(SupportedWGSLLanguageFeaturesFreeMembers) \
  X(InstanceCreateSurface) X(SurfaceGetCapabilities) X(SurfaceConfigure) X(SurfaceUnconfigure) \
  X(SurfaceGetCurrentTexture) X(SurfacePresent) X(SurfaceRelease) X(SurfaceCapabilitiesFreeMembers) \
  X(TextureAddRef) X(DeviceCreateErrorTexture) X(DeviceGetLostFuture) X(InstanceWaitAny) X(DeviceTick) \
  X(ShaderModuleGetCompilationInfo) X(DeviceCreateRenderPipelineAsync) X(DeviceCreateComputePipelineAsync) \
  X(DeviceCreateBindGroupLayout) X(ComputePassEncoderSetImmediates) \
  X(RenderPassEncoderSetImmediates) X(RenderBundleEncoderSetImmediates) \
  X(DeviceCreateExternalTexture) X(ExternalTextureRelease) X(ExternalTextureSetLabel)

typedef struct {
#define GPU_MEMBER(name) WGPUProc##name name;
  GPU_PROCS(GPU_MEMBER)
#undef GPU_MEMBER
} TsiGpuProcs;

// Dawn's entry points, loaded once from the library `FERRITS_DAWN_LIBRARY`
// names.
extern TsiGpuProcs tsi_gpu;

typedef struct GpuPending GpuPending;
typedef struct GpuRange GpuRange;
typedef struct GpuCanvas GpuCanvas;
typedef struct GpuLost GpuLost;

struct TsGpuValue {
  int32_t rc;
  int32_t kind;
  TsiGpuKind type;
  TsGpuValue *parent;
  TsGpuValue *instance;
  TsGpuValue *resource_device;
  GpuCanvas *canvas;
  GpuLost *lost;
  bool destroyed;
  void (*cleanup)(TsGpuValue *);
  void (*destroy_notify)(TsGpuValue *);
  union {
    WGPUInstance instance;
    WGPUAdapter adapter;
    WGPUDevice device;
    WGPUQueue queue;
    WGPUBuffer buffer;
    WGPUCommandEncoder encoder;
    WGPUCommandBuffer commands;
    WGPUShaderModule shader;
    WGPUComputePipeline compute_pipeline;
    WGPUBindGroupLayout bind_group_layout;
    WGPUBindGroup bind_group;
    WGPUComputePassEncoder compute_pass;
    WGPUTexture texture;
    WGPUTextureView texture_view;
    WGPUSampler sampler;
    WGPURenderPipeline render_pipeline;
    WGPURenderPassEncoder render_pass;
    WGPURenderBundleEncoder bundle_encoder;
    WGPURenderBundle bundle;
    WGPUQuerySet query_set;
    WGPUPipelineLayout pipeline_layout;
    WGPUExternalTexture external_texture;
  } handle;
  TsiLoopSource *source;
  size_t pending;
  GpuPending *map;
  GpuRange *ranges;
  TsGpuValue *buffers;
  TsGpuValue *buffer_next;
  TsGpuValue *buffer_previous;
};


struct GpuPending {
  TsGpuValue *owner;
  TsPromise *promise;
};

void tsi_gpu_require(TsGpuValue *value, TsiGpuKind type);
uint32_t tsi_gpu_flags(double value);
bool tsi_gpu_text_is(TsString *text, const char *value);
TsGpuValue *tsi_gpu_new(TsiGpuKind type, TsGpuValue *parent);
GpuPending *tsi_gpu_pending(TsGpuValue *owner, TsPromise *promise);
void tsi_gpu_finish_pending(GpuPending *pending);
TsString *tsi_gpu_array_string(TsArray *array, int64_t index);

#endif
