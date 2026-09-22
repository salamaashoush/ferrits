#include "webgpu.h"
#include "collections.h"

#if !defined(TS_BROWSER) && !defined(__wasi__)

#include "except.h"
#include "text.h"
#include "webgpu_enums.h"
#include "webgpu_records.h"
#include "vendor/dawn/include/dawn/webgpu.h"

#include <dlfcn.h>
#include <math.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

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
  X(RenderPassEncoderSetImmediates) X(RenderBundleEncoderSetImmediates)

static struct {
#define GPU_MEMBER(name) WGPUProc##name name;
  GPU_PROCS(GPU_MEMBER)
#undef GPU_MEMBER
} gpu;
static pthread_once_t gpu_once = PTHREAD_ONCE_INIT;
static const char *gpu_load_error;

static void load_gpu(void) {
  const char *path = getenv("TSLLVM_DAWN_LIBRARY");
  void *library = dlopen(path && *path ? path : "libwebgpu_dawn.so", RTLD_NOW | RTLD_LOCAL);
  if (!library) {
    gpu_load_error = "Cannot load Dawn; set TSLLVM_DAWN_LIBRARY to the pinned libwebgpu_dawn.so";
    return;
  }
  void *address = dlsym(library, "wgpuGetProcAddress");
  WGPUProcGetProcAddress get_proc;
  static_assert(sizeof(get_proc) == sizeof(address));
  memcpy(&get_proc, &address, sizeof(get_proc));
  if (!get_proc) {
    gpu_load_error = "Dawn does not export wgpuGetProcAddress";
    return;
  }
#define GPU_LOAD(name) do { \
    WGPUProc proc = get_proc((WGPUStringView){"wgpu" #name, WGPU_STRLEN}); \
    static_assert(sizeof(proc) == sizeof(gpu.name)); \
    if (!proc) { gpu_load_error = "Dawn is missing wgpu" #name; return; } \
    memcpy(&gpu.name, &proc, sizeof(proc)); \
  } while (0);
  GPU_PROCS(GPU_LOAD)
#undef GPU_LOAD
}

typedef struct GpuPending GpuPending;
typedef struct GpuRange GpuRange;
typedef struct GpuCanvas GpuCanvas;
// What a device answers `lost` with, filled by Dawn's callback whether the
// program has asked for the promise yet or not: the loss is the device's and
// happens once, and `ts_gpu_device_lost` may be called before or after it.
typedef struct {
  TsPromise *signal;
  TsGpuValue *owner;
  TsString *reason;
  TsString *message;
  // `onuncapturederror`, owned. Dawn reports an uncaptured error from inside
  // `InstanceProcessEvents`, where a loop source may not call a program's
  // code, so the report is deferred to a turn of the loop's own.
  void *handler;
  // Dawn reports the loss from the instance's event queue, which outlives the
  // device: releasing the device while the report is still coming left the
  // callback reading freed memory. Two owners hold this, the device and
  // Dawn's callback, and the last one to let go frees it.
  int32_t refs;
  bool lost;
  // Whether the loss is being waited for by a reference on the instance's
  // loop source. `destroy` is what takes it: a device that is going away
  // reports the loss in a turn or two, while a device that may never be lost
  // is not a reason to keep a program alive.
  bool pumping;
} GpuLost;

static void gpu_lost_release(GpuLost *state);
static void gpu_lost_pump(TsGpuValue *device, bool on);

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

struct GpuRange {
  GpuRange *next;
  TsGpuValue *owner;
  TsBuffer *buffer;
  uint64_t offset;
  uint64_t size;
};

static const char gpu_detach_key;

static void require_gpu(TsGpuValue *value, TsiGpuKind type) {
  if (!value || value == tsi_null || value->kind != TS_OBJ_GPU || value->type != type)
    tsi_throw_named("TypeError", "Invalid WebGPU receiver");
}

static TsGpuValue *gpu_device(TsGpuValue *value) {
  for (TsGpuValue *at = value; at; at = at->parent) {
    if (at->resource_device) return at->resource_device;
    if (at->type == TSI_GPU_DEVICE) return at;
  }
  tsi_throw_named("TypeError", "This WebGPU object has no device");
}

// WebIDL's `[EnforceRange]` truncates towards zero and refuses what is then
// out of range, which the cast already does: what is left is the range, and
// writing it as one pair of comparisons rather than `trunc` plus `isfinite`
// takes a libm call out of every count a draw carries. A NaN fails both.
static uint64_t gpu_integer(double value) {
  if (!(value > -1.0 && value < 0x1p64))
    tsi_throw_named("TypeError", "WebGPU integer is outside the unsigned 64-bit range");
  return (uint64_t)value;
}

static uint32_t gpu_flags(double value) {
  if (!(value > -1.0 && value < 0x1p32))
    tsi_throw_named("TypeError", "WebGPU flags are outside the unsigned 32-bit range");
  return (uint32_t)value;
}

static WGPUStringView gpu_label(TsString *label) {
  return (WGPUStringView){tsi_bytes(label), (size_t)label->len};
}

static bool gpu_text_is(TsString *text, const char *value) {
  size_t n = strlen(value);
  return (uint64_t)text->len == n && memcmp(tsi_bytes(text), value, n) == 0;
}

static TsString *gpu_string(WGPUStringView text) {
  size_t n = !text.data ? 0 : text.length == WGPU_STRLEN ? strlen(text.data) : text.length;
  char *data = tsi_bump_k(n + 1, TS_K_STR_DATA);
  if (n) memcpy(data, text.data, n);
  data[n] = 0;
  return tsi_str_alloc(data, (int64_t)n);
}

static void reject_gpu(TsPromise *promise, const char *name, WGPUStringView message) {
  TsString *n = ts_str_new_lit(name);
  TsString *m = gpu_string(message);
  const char *type = strcmp(name, "OperationError") == 0 || strcmp(name, "AbortError") == 0
    ? "DOMException" : name;
  void *error = tsi_error_strings(type, n, m);
  ts_str_drop(n);
  ts_str_drop(m);
  if (!error) trap("WebGPU rejection requires the Error layout");
  tsi_promise_reject_owned(promise, error);
}

static TsGpuValue *new_gpu(TsiGpuKind type, TsGpuValue *parent) {
  TsGpuValue *value = tsi_bump_k(sizeof(*value), TS_K_MISC);
  *value = (TsGpuValue){.rc = 1, .kind = TS_OBJ_GPU, .type = type, .parent = parent};
  value->instance = parent ? parent->instance : value;
  ts_gpu_dup(parent);
  if (type == TSI_GPU_BUFFER) {
    value->buffer_next = parent->buffers;
    if (parent->buffers) parent->buffers->buffer_previous = value;
    parent->buffers = value;
  }
  return value;
}

void ts_gpu_dup(TsGpuValue *value) {
  if (!value || value == tsi_null || value->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_GPU) rc_fail("invalid WebGPU dup", value);
#endif
  value->rc++;
}

// Split so the count that does not reach zero inlines into the caller, as
// `ts_array_drop` is: the switch over what the value holds is what makes the
// whole too big to inline, and a release per draw call paid a call and the
// spills around it for a decrement.
__attribute__((noinline)) static void gpu_free(TsGpuValue *value);

void ts_gpu_drop(TsGpuValue *value) {
  if (!value || value == tsi_null || value->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_GPU) rc_fail("invalid WebGPU drop", value);
#endif
  if (--value->rc) return;
  gpu_free(value);
}

__attribute__((noinline)) static void gpu_free(TsGpuValue *value) {
  TsGpuValue *parent = value->parent;
  switch (value->type) {
    case TSI_GPU_INSTANCE:
      tsi_loop_source_remove(value->source);
      gpu.InstanceRelease(value->handle.instance);
      break;
    case TSI_GPU_ADAPTER: gpu.AdapterRelease(value->handle.adapter); break;
    case TSI_GPU_DEVICE:
      // The poll this device asked for goes back before the state does, or
      // the loop keeps a reference to work nothing will report.
      gpu_lost_pump(value, false);
      if (value->lost) value->lost->owner = NULL;
      gpu_lost_release(value->lost);
      value->lost = NULL;
      gpu.DeviceRelease(value->handle.device);
      break;
    case TSI_GPU_QUEUE: gpu.QueueRelease(value->handle.queue); break;
    case TSI_GPU_BUFFER:
      if (value->buffer_previous) value->buffer_previous->buffer_next = value->buffer_next;
      else parent->buffers = value->buffer_next;
      if (value->buffer_next) value->buffer_next->buffer_previous = value->buffer_previous;
      while (value->ranges) {
        GpuRange *range = value->ranges;
        value->ranges = range->next;
        tsi_bump_free(range, sizeof(*range));
      }
      gpu.BufferRelease(value->handle.buffer);
      break;
    case TSI_GPU_ENCODER: gpu.CommandEncoderRelease(value->handle.encoder); break;
    case TSI_GPU_COMMANDS: gpu.CommandBufferRelease(value->handle.commands); break;
    case TSI_GPU_SHADER: gpu.ShaderModuleRelease(value->handle.shader); break;
    case TSI_GPU_COMPUTE_PIPELINE: gpu.ComputePipelineRelease(value->handle.compute_pipeline); break;
    case TSI_GPU_BIND_GROUP_LAYOUT: gpu.BindGroupLayoutRelease(value->handle.bind_group_layout); break;
    case TSI_GPU_BIND_GROUP: gpu.BindGroupRelease(value->handle.bind_group); break;
    case TSI_GPU_COMPUTE_PASS: gpu.ComputePassEncoderRelease(value->handle.compute_pass); break;
    case TSI_GPU_TEXTURE: gpu.TextureRelease(value->handle.texture); break;
    case TSI_GPU_TEXTURE_VIEW: gpu.TextureViewRelease(value->handle.texture_view); break;
    case TSI_GPU_SAMPLER: gpu.SamplerRelease(value->handle.sampler); break;
    case TSI_GPU_RENDER_PIPELINE: gpu.RenderPipelineRelease(value->handle.render_pipeline); break;
    case TSI_GPU_RENDER_PASS: gpu.RenderPassEncoderRelease(value->handle.render_pass); break;
    case TSI_GPU_BUNDLE_ENCODER: gpu.RenderBundleEncoderRelease(value->handle.bundle_encoder); break;
    case TSI_GPU_BUNDLE: gpu.RenderBundleRelease(value->handle.bundle); break;
    case TSI_GPU_QUERY_SET: gpu.QuerySetRelease(value->handle.query_set); break;
    case TSI_GPU_PIPELINE_LAYOUT: gpu.PipelineLayoutRelease(value->handle.pipeline_layout); break;
    // A native build has no image source to import one from, so nothing
    // ever reaches this arm; the enumeration is shared with the page's.
    case TSI_GPU_EXTERNAL_TEXTURE: break;
    case TSI_GPU_CANVAS: break;
  }
  if (value->cleanup) value->cleanup(value);
  ts_gpu_drop(value->resource_device);
  tsi_bump_free(value, sizeof(*value));
  ts_gpu_drop(parent);
}

TS_ELEM_OPS(ts_elem_gpu, TsGpuValue, ts_gpu_dup, ts_gpu_drop);

static double poll_gpu(void *context) {
  TsGpuValue *instance = context;
  ts_gpu_dup(instance);
  gpu.InstanceProcessEvents(instance->handle.instance);
  double delay = instance->pending ? 1 : -1;
  ts_gpu_drop(instance);
  return delay;
}

/// Dawn loaded, or why it could not be. The Skia shim names Dawn's library
/// as a dependency without a path to it, so loading Dawn first, from where
/// `TSLLVM_DAWN_LIBRARY` says it is, is what lets the shim's load find it.
const char *tsi_gpu_load(void) {
  pthread_once(&gpu_once, load_gpu);
  return gpu_load_error;
}

TsGpuValue *ts_gpu_instance(void) {
  pthread_once(&gpu_once, load_gpu);
  if (gpu_load_error) tsi_throw_dom("NotSupportedError", gpu_load_error);
  WGPUInstanceDescriptor descriptor = WGPU_INSTANCE_DESCRIPTOR_INIT;
  // Waiting on a future with a timeout is a feature an instance asks for,
  // and Skia's Graphite backend waits that way: without it every pipeline it
  // creates fails with `Timeout waits are either not enabled or not
  // supported` and the draw is dropped rather than refused. Asked for only
  // where the implementation has it, because a required feature it has not
  // got is an instance that does not come back at all.
  //
  // Nothing in WebGPU's own surface reaches it. It is here because the
  // instance is made once, before anything knows whether this program will
  // draw in two dimensions.
  WGPUInstanceFeatureName timed = WGPUInstanceFeatureName_TimedWaitAny;
  if (gpu.HasInstanceFeature(timed)) {
    descriptor.requiredFeatureCount = 1;
    descriptor.requiredFeatures = &timed;
  }
  WGPUInstance handle = gpu.CreateInstance(&descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Dawn could not create a WebGPU instance");
  TsGpuValue *value = new_gpu(TSI_GPU_INSTANCE, NULL);
  value->handle.instance = handle;
  value->source = tsi_loop_source_new(poll_gpu, NULL, value);
  if (!value->source) {
    ts_gpu_drop(value);
    tsi_throw_dom("OperationError", "Cannot register WebGPU event source");
  }
  tsi_loop_source_ref(value->source, 0);
  tsi_loop_source_schedule(value->source, -1);
  return value;
}

static GpuPending *pending_gpu(TsGpuValue *owner, TsPromise *promise) {
  GpuPending *pending = tsi_bump_k(sizeof(*pending), TS_K_MISC);
  *pending = (GpuPending){owner, promise};
  ts_gpu_dup(owner);
  ts_promise_dup(promise);
  TsGpuValue *instance = owner->instance;
  if (instance->pending++ == 0) tsi_loop_source_ref(instance->source, 1);
  tsi_loop_source_schedule(instance->source, 0);
  return pending;
}

static void finish_pending(GpuPending *pending) {
  TsGpuValue *owner = pending->owner;
  TsGpuValue *instance = owner->instance;
  if (--instance->pending == 0) {
    tsi_loop_source_ref(instance->source, 0);
    tsi_loop_source_schedule(instance->source, -1);
  }
  ts_promise_drop(pending->promise);
  tsi_bump_free(pending, sizeof(*pending));
  ts_gpu_drop(owner);
}

static void adapter_ready(WGPURequestAdapterStatus status, WGPUAdapter handle,
    WGPUStringView message, void *context, void *unused) {
  (void)unused;
  GpuPending *pending = context;
  if (status == WGPURequestAdapterStatus_Success && handle) {
    TsGpuValue *value = new_gpu(TSI_GPU_ADAPTER, pending->owner);
    value->handle.adapter = handle;
    tsi_promise_settle_ptr(pending->promise, value);
  } else {
    if (handle) gpu.AdapterRelease(handle);
    if (status == WGPURequestAdapterStatus_Unavailable)
      tsi_promise_settle_ptr(pending->promise, tsi_null);
    else reject_gpu(pending->promise, "OperationError", message);
  }
  finish_pending(pending);
}

TsPromise *ts_gpu_request_adapter(TsGpuValue *instance, TsString *power,
    int32_t fallback, TsString *level, const TsElemOps *ops) {
  require_gpu(instance, TSI_GPU_INSTANCE);
  WGPURequestAdapterOptions options = WGPU_REQUEST_ADAPTER_OPTIONS_INIT;
  if (gpu_text_is(power, "high-performance")) options.powerPreference = WGPUPowerPreference_HighPerformance;
  else if (gpu_text_is(power, "low-power")) options.powerPreference = WGPUPowerPreference_LowPower;
  else if (!gpu_text_is(power, "")) tsi_throw_named("TypeError", "Invalid WebGPU powerPreference");
  if (gpu_text_is(level, "core")) options.featureLevel = WGPUFeatureLevel_Core;
  else if (gpu_text_is(level, "compatibility")) options.featureLevel = WGPUFeatureLevel_Compatibility;
  else {
    TsPromise *promise = ts_promise_new_of(ops);
    tsi_promise_settle_ptr(promise, tsi_null);
    return promise;
  }
  options.forceFallbackAdapter = fallback != 0;
  TsPromise *promise = ts_promise_new_of(ops);
  WGPURequestAdapterCallbackInfo callback = WGPU_REQUEST_ADAPTER_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = adapter_ready;
  callback.userdata1 = pending_gpu(instance, promise);
  gpu.InstanceRequestAdapter(instance->handle.instance, &options, callback);
  return promise;
}

TsString *ts_gpu_adapter_text(TsGpuValue *adapter, double field) {
  require_gpu(adapter, TSI_GPU_ADAPTER);
  if (field < 0 || field > 3 || trunc(field) != field)
    tsi_throw_named("TypeError", "Invalid WebGPU adapter field");
  WGPUAdapterInfo info = WGPU_ADAPTER_INFO_INIT;
  if (gpu.AdapterGetInfo(adapter->handle.adapter, &info) != WGPUStatus_Success)
    tsi_throw_dom("OperationError", "Cannot read WebGPU adapter information");
  WGPUStringView fields[] = {info.vendor, info.architecture, info.device, info.description};
  TsString *text = gpu_string(fields[(int)field]);
  gpu.AdapterInfoFreeMembers(info);
  return text;
}

int32_t ts_gpu_adapter_fallback(TsGpuValue *adapter) {
  require_gpu(adapter, TSI_GPU_ADAPTER);
  WGPUAdapterInfo info = WGPU_ADAPTER_INFO_INIT;
  if (gpu.AdapterGetInfo(adapter->handle.adapter, &info) != WGPUStatus_Success)
    tsi_throw_dom("OperationError", "Cannot read WebGPU adapter information");
  int32_t fallback = info.adapterType == WGPUAdapterType_CPU;
  gpu.AdapterInfoFreeMembers(info);
  return fallback;
}

typedef struct {
  GpuLost *state;
  TsString *message;
  double kind;
} GpuUncaptured;

static void gpu_uncaptured_deliver(void *context) {
  GpuUncaptured *item = context;
  void *handler = item->state->handler;
  if (!handler) return;
  TsClosureRef *closure = handler;
  ((void (*)(void *, double, TsString *, int64_t))closure->code)(
      closure->env, item->kind, item->message, 2);
}

static void gpu_uncaptured_drop(void *context) {
  GpuUncaptured *item = context;
  ts_str_drop(item->message);
  gpu_lost_release(item->state);
  tsi_bump_free(item, sizeof(*item));
}

static void uncaptured_error(WGPUDevice const *device, WGPUErrorType type,
    WGPUStringView message, void *context, void *unused) {
  (void)device;
  (void)unused;
  GpuLost *state = context;
  if (state && state->handler) {
    GpuUncaptured *item = tsi_bump_k(sizeof(*item), TS_K_MISC);
    *item = (GpuUncaptured){
      .state = state, .message = gpu_string(message),
      .kind = type == WGPUErrorType_Validation ? 1 : type == WGPUErrorType_OutOfMemory ? 2 : 3,
    };
    state->refs++;
    tsi_defer(gpu_uncaptured_deliver, item, gpu_uncaptured_drop);
    return;
  }
  // Node prints what nothing handled, which is what a page's console does.
  fprintf(stderr, "WebGPU uncaptured error (%u): ", (unsigned)type);
  if (message.data) fwrite(message.data, 1,
      message.length == WGPU_STRLEN ? strlen(message.data) : message.length, stderr);
  fputc('\n', stderr);
}

// The handler a device carries, which is `onuncapturederror` and whatever
// `addEventListener` the package keeps behind it: one closure, replaced.
void ts_gpu_on_uncaptured(TsGpuValue *device, void *handler) {
  require_gpu(device, TSI_GPU_DEVICE);
  GpuLost *state = device->lost;
  if (!state) return;
  if (handler == tsi_null) handler = NULL;
  if (handler) ts_obj_dup(handler);
  void *previous = state->handler;
  state->handler = handler;
  if (previous) ts_closure_drop(previous);
}

static void gpu_lost_release(GpuLost *state) {
  if (!state || --state->refs > 0) return;
  if (state->handler) ts_closure_drop(state->handler);
  ts_promise_drop(state->signal);
  if (state->reason) ts_str_drop(state->reason);
  if (state->message) ts_str_drop(state->message);
  tsi_bump_free(state, sizeof(*state));
}

static void device_lost(WGPUDevice const *device, WGPUDeviceLostReason reason,
    WGPUStringView message, void *context, void *unused) {
  (void)device;
  (void)unused;
  GpuLost *state = context;
  if (!state || state->lost) return;
  state->lost = true;
  const char *name = reason == WGPUDeviceLostReason_Destroyed ? "destroyed" : "unknown";
  state->reason = ts_str_new_lit(name);
  state->message = gpu_string(message);
  tsi_promise_settle_void(state->signal);
  // Whether or not a program asked for the promise: the poll this took was
  // for the report, and the report has arrived.
  if (state->owner) gpu_lost_pump(state->owner, false);
  gpu_lost_release(state);
}

// The instance polls while a destroyed device has not reported its loss yet.
static void gpu_lost_pump(TsGpuValue *device, bool on) {
  GpuLost *state = device->lost;
  if (!state || state->pumping == on) return;
  TsGpuValue *instance = device->instance;
  state->pumping = on;
  if (on) {
    if (instance->pending++ == 0) tsi_loop_source_ref(instance->source, 1);
    tsi_loop_source_schedule(instance->source, 0);
    return;
  }
  if (--instance->pending == 0) {
    tsi_loop_source_ref(instance->source, 0);
    tsi_loop_source_schedule(instance->source, -1);
  }
}

static void device_ready(WGPURequestDeviceStatus status, WGPUDevice handle,
    WGPUStringView message, void *context, void *state) {
  GpuPending *pending = context;
  if (status == WGPURequestDeviceStatus_Success && handle) {
    TsGpuValue *value = new_gpu(TSI_GPU_DEVICE, pending->owner);
    value->handle.device = handle;
    value->lost = state;
    if (state) ((GpuLost *)state)->owner = value;
    tsi_promise_settle_ptr(pending->promise, value);
  } else {
    if (handle) gpu.DeviceRelease(handle);
    // Dawn completes a device-lost event for a request it refused too, so
    // the callback's hold is the callback's to let go: this is the device's.
    gpu_lost_release(state);
    reject_gpu(pending->promise, "OperationError", message);
  }
  finish_pending(pending);
}

typedef struct {
  TsGpuValue *device;
  TsPromise *out;
  const TsElemOps *ops;
} GpuLostWait;

static void gpu_lost_settle(TsPromise *out, GpuLost *state) {
  TsRecGPUDeviceLostRaw *record = ts_alloc(sizeof(*record));
  ts_str_dup(state->reason);
  ts_str_dup(state->message);
  *record = (TsRecGPUDeviceLostRaw){.message = state->message, .reason = state->reason};
  tsi_promise_settle_ptr(out, record);
}

static void gpu_lost_ready(void *context) {
  GpuLostWait *wait = context;
  if (wait->device->lost && wait->device->lost->lost) {
    gpu_lost_settle(wait->out, wait->device->lost);
    gpu_lost_pump(wait->device, false);
  }
}

static void gpu_lost_drop(void *context) {
  GpuLostWait *wait = context;
  ts_promise_drop(wait->out);
  ts_gpu_drop(wait->device);
  tsi_bump_free(wait, sizeof(*wait));
}

// `GPUDevice.lost`, which the specification settles rather than rejects: a
// destroyed device is a lost device with a reason of its own.
TsPromise *ts_gpu_device_lost(TsGpuValue *device, const TsElemOps *ops) {
  require_gpu(device, TSI_GPU_DEVICE);
  TsPromise *out = tsi_promise_for(ops);
  GpuLost *state = device->lost;
  if (!state) return out;
  if (state->lost) {
    gpu_lost_settle(out, state);
    return out;
  }
  GpuLostWait *wait = tsi_bump_k(sizeof(*wait), TS_K_MISC);
  *wait = (GpuLostWait){.device = device, .out = out, .ops = ops};
  ts_gpu_dup(device);
  ts_promise_dup(out);
  tsi_promise_handled(state->signal);
  tsi_promise_continue(state->signal, gpu_lost_ready, wait, gpu_lost_drop);
  return out;
}

static const struct {
  const char *name;
  WGPUFeatureName feature;
} gpu_features[] = {
  {"core-features-and-limits", WGPUFeatureName_CoreFeaturesAndLimits},
  {"depth-clip-control", WGPUFeatureName_DepthClipControl},
  {"depth32float-stencil8", WGPUFeatureName_Depth32FloatStencil8},
  {"texture-compression-bc", WGPUFeatureName_TextureCompressionBC},
  {"texture-compression-bc-sliced-3d", WGPUFeatureName_TextureCompressionBCSliced3D},
  {"texture-compression-etc2", WGPUFeatureName_TextureCompressionETC2},
  {"texture-compression-astc", WGPUFeatureName_TextureCompressionASTC},
  {"texture-compression-astc-sliced-3d", WGPUFeatureName_TextureCompressionASTCSliced3D},
  {"timestamp-query", WGPUFeatureName_TimestampQuery},
  {"indirect-first-instance", WGPUFeatureName_IndirectFirstInstance},
  {"shader-f16", WGPUFeatureName_ShaderF16},
  {"rg11b10ufloat-renderable", WGPUFeatureName_RG11B10UfloatRenderable},
  {"bgra8unorm-storage", WGPUFeatureName_BGRA8UnormStorage},
  {"float32-filterable", WGPUFeatureName_Float32Filterable},
  {"float32-blendable", WGPUFeatureName_Float32Blendable},
  {"clip-distances", WGPUFeatureName_ClipDistances},
  {"dual-source-blending", WGPUFeatureName_DualSourceBlending},
  {"subgroups", WGPUFeatureName_Subgroups},
  {"texture-formats-tier1", WGPUFeatureName_TextureFormatsTier1},
  {"texture-formats-tier2", WGPUFeatureName_TextureFormatsTier2},
  {"primitive-index", WGPUFeatureName_PrimitiveIndex},
  {"texture-component-swizzle", WGPUFeatureName_TextureComponentSwizzle},
  {"subgroup-size-control", WGPUFeatureName_SubgroupSizeControl},
};

static const struct {
  const char *name;
  size_t offset;
  size_t size;
  bool compatibility;
} gpu_limits[] = {
#define GPU_LIMIT(member) {#member, offsetof(WGPULimits, member), sizeof(((WGPULimits *)0)->member), false}
  GPU_LIMIT(maxTextureDimension1D),
  GPU_LIMIT(maxTextureDimension2D),
  GPU_LIMIT(maxTextureDimension3D),
  GPU_LIMIT(maxTextureArrayLayers),
  GPU_LIMIT(maxBindGroups),
  GPU_LIMIT(maxBindGroupsPlusVertexBuffers),
  GPU_LIMIT(maxImmediateSize),
  GPU_LIMIT(maxBindingsPerBindGroup),
  GPU_LIMIT(maxDynamicUniformBuffersPerPipelineLayout),
  GPU_LIMIT(maxDynamicStorageBuffersPerPipelineLayout),
  GPU_LIMIT(maxSampledTexturesPerShaderStage),
  GPU_LIMIT(maxSamplersPerShaderStage),
  GPU_LIMIT(maxStorageBuffersPerShaderStage),
  GPU_LIMIT(maxStorageTexturesPerShaderStage),
  GPU_LIMIT(maxUniformBuffersPerShaderStage),
  GPU_LIMIT(maxUniformBufferBindingSize),
  GPU_LIMIT(maxStorageBufferBindingSize),
  GPU_LIMIT(minUniformBufferOffsetAlignment),
  GPU_LIMIT(minStorageBufferOffsetAlignment),
  GPU_LIMIT(maxVertexBuffers),
  GPU_LIMIT(maxBufferSize),
  GPU_LIMIT(maxVertexAttributes),
  GPU_LIMIT(maxVertexBufferArrayStride),
  GPU_LIMIT(maxInterStageShaderVariables),
  GPU_LIMIT(maxColorAttachments),
  GPU_LIMIT(maxColorAttachmentBytesPerSample),
  GPU_LIMIT(maxComputeWorkgroupStorageSize),
  GPU_LIMIT(maxComputeInvocationsPerWorkgroup),
  GPU_LIMIT(maxComputeWorkgroupSizeX),
  GPU_LIMIT(maxComputeWorkgroupSizeY),
  GPU_LIMIT(maxComputeWorkgroupSizeZ),
  GPU_LIMIT(maxComputeWorkgroupsPerDimension),
#undef GPU_LIMIT
#define GPU_LIMIT(member) {#member, offsetof(WGPUCompatibilityModeLimits, member), sizeof(uint32_t), true}
  GPU_LIMIT(maxStorageBuffersInVertexStage),
  GPU_LIMIT(maxStorageBuffersInFragmentStage),
  GPU_LIMIT(maxStorageTexturesInVertexStage),
  GPU_LIMIT(maxStorageTexturesInFragmentStage),
#undef GPU_LIMIT
};

static TsString *gpu_array_string(TsArray *array, int64_t index) {
  TsString *value;
  memcpy(&value, array->data + (size_t)index * sizeof(value), sizeof(value));
  return value;
}

static double gpu_array_number(TsArray *values, int64_t index) {
  double value;
  memcpy(&value, values->data + (size_t)index * sizeof(value), sizeof(value));
  return value;
}

static uint64_t gpu_limit_value(TsArray *values, int64_t index) {
  return gpu_integer(gpu_array_number(values, index));
}

TsPromise *ts_gpu_request_device(TsGpuValue *adapter, TsString *label,
    TsArray *features, TsArray *limit_names, TsArray *limit_values, TsString *queue_label) {
  require_gpu(adapter, TSI_GPU_ADAPTER);
  if (features->elem_size != sizeof(TsString *) || features->len < 0 ||
      limit_names->elem_size != sizeof(TsString *) || limit_names->len < 0 ||
      limit_values->elem_size != sizeof(double) || limit_values->len != limit_names->len)
    tsi_throw_named("TypeError", "Invalid WebGPU device descriptor arrays");
  WGPUFeatureName required[sizeof(gpu_features) / sizeof(gpu_features[0])];
  size_t count = 0;
  for (int64_t i = 0; i < features->len; i++) {
    TsString *name = gpu_array_string(features, i);
    size_t f;
    for (f = 0; f < sizeof(gpu_features) / sizeof(gpu_features[0]); f++) {
      if (gpu_text_is(name, gpu_features[f].name)) break;
    }
    if (f == sizeof(gpu_features) / sizeof(gpu_features[0]))
      tsi_throw_named("TypeError", "Unknown GPUFeatureName");
    size_t j;
    for (j = 0; j < count; j++) if (required[j] == gpu_features[f].feature) break;
    if (j == count) required[count++] = gpu_features[f].feature;
  }
  // WebIDL converts every record value before requestDevice can reject its promise.
  for (int64_t i = 0; i < limit_values->len; i++) (void)gpu_limit_value(limit_values, i);
  TsPromise *promise = ts_promise_new_of(&ts_elem_gpu);
  WGPULimits limits = WGPU_LIMITS_INIT;
  WGPUCompatibilityModeLimits compatibility = WGPU_COMPATIBILITY_MODE_LIMITS_INIT;
  for (int64_t i = 0; i < limit_names->len; i++) {
    TsString *name = gpu_array_string(limit_names, i);
    uint64_t value = gpu_limit_value(limit_values, i);
    size_t l;
    for (l = 0; l < sizeof(gpu_limits) / sizeof(gpu_limits[0]); l++) {
      if (gpu_text_is(name, gpu_limits[l].name)) break;
    }
    if (l == sizeof(gpu_limits) / sizeof(gpu_limits[0])) {
      reject_gpu(promise, "OperationError", (WGPUStringView){"Unknown WebGPU limit", WGPU_STRLEN});
      return promise;
    }
    bool narrow = gpu_limits[l].size == sizeof(uint32_t);
    if (value >= (narrow ? UINT32_MAX : UINT64_MAX)) {
      reject_gpu(promise, "OperationError", (WGPUStringView){"WebGPU limit is out of range", WGPU_STRLEN});
      return promise;
    }
    char *destination = gpu_limits[l].compatibility ? (char *)&compatibility : (char *)&limits;
    destination += gpu_limits[l].offset;
    if (narrow) {
      uint32_t n = (uint32_t)value;
      memcpy(destination, &n, sizeof(n));
    } else memcpy(destination, &value, sizeof(value));
    if (gpu_limits[l].compatibility) limits.nextInChain = &compatibility.chain;
  }
  for (size_t i = 0; i < count; i++) {
    if (!gpu.AdapterHasFeature(adapter->handle.adapter, required[i])) {
      reject_gpu(promise, "TypeError", (WGPUStringView){"Required WebGPU feature is not supported by the adapter", WGPU_STRLEN});
      return promise;
    }
  }
  WGPUDeviceDescriptor descriptor = WGPU_DEVICE_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  descriptor.defaultQueue.label = gpu_label(queue_label);
  descriptor.requiredFeatureCount = count;
  descriptor.requiredFeatures = required;
  descriptor.requiredLimits = &limits;
  GpuLost *state = tsi_bump_k(sizeof(*state), TS_K_MISC);
  *state = (GpuLost){.signal = tsi_promise_for_void(), .refs = 2};
  descriptor.uncapturedErrorCallbackInfo.callback = uncaptured_error;
  descriptor.uncapturedErrorCallbackInfo.userdata1 = state;
  descriptor.deviceLostCallbackInfo.mode = WGPUCallbackMode_AllowProcessEvents;
  descriptor.deviceLostCallbackInfo.callback = device_lost;
  descriptor.deviceLostCallbackInfo.userdata1 = state;
  WGPURequestDeviceCallbackInfo callback = WGPU_REQUEST_DEVICE_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = device_ready;
  callback.userdata1 = pending_gpu(adapter, promise);
  callback.userdata2 = state;
  gpu.AdapterRequestDevice(adapter->handle.adapter, &descriptor, callback);
  return promise;
}

TsGpuValue *ts_gpu_queue(TsGpuValue *device) {
  require_gpu(device, TSI_GPU_DEVICE);
  TsGpuValue *value = new_gpu(TSI_GPU_QUEUE, device);
  value->handle.queue = gpu.DeviceGetQueue(device->handle.device);
  return value;
}

void ts_gpu_set_label(TsGpuValue *value, TsString *label) {
  if (!value || value == tsi_null || value->kind != TS_OBJ_GPU)
    tsi_throw_named("TypeError", "Invalid WebGPU receiver");
  WGPUStringView text = gpu_label(label);
  switch (value->type) {
    case TSI_GPU_DEVICE: gpu.DeviceSetLabel(value->handle.device, text); return;
    case TSI_GPU_QUEUE: gpu.QueueSetLabel(value->handle.queue, text); return;
    case TSI_GPU_BUFFER: gpu.BufferSetLabel(value->handle.buffer, text); return;
    case TSI_GPU_ENCODER: gpu.CommandEncoderSetLabel(value->handle.encoder, text); return;
    case TSI_GPU_COMMANDS: gpu.CommandBufferSetLabel(value->handle.commands, text); return;
    case TSI_GPU_SHADER: gpu.ShaderModuleSetLabel(value->handle.shader, text); return;
    case TSI_GPU_COMPUTE_PIPELINE: gpu.ComputePipelineSetLabel(value->handle.compute_pipeline, text); return;
    case TSI_GPU_BIND_GROUP_LAYOUT: gpu.BindGroupLayoutSetLabel(value->handle.bind_group_layout, text); return;
    case TSI_GPU_BIND_GROUP: gpu.BindGroupSetLabel(value->handle.bind_group, text); return;
    case TSI_GPU_COMPUTE_PASS: gpu.ComputePassEncoderSetLabel(value->handle.compute_pass, text); return;
    case TSI_GPU_TEXTURE: gpu.TextureSetLabel(value->handle.texture, text); return;
    case TSI_GPU_TEXTURE_VIEW: gpu.TextureViewSetLabel(value->handle.texture_view, text); return;
    case TSI_GPU_SAMPLER: gpu.SamplerSetLabel(value->handle.sampler, text); return;
    case TSI_GPU_RENDER_PIPELINE: gpu.RenderPipelineSetLabel(value->handle.render_pipeline, text); return;
    case TSI_GPU_RENDER_PASS: gpu.RenderPassEncoderSetLabel(value->handle.render_pass, text); return;
    case TSI_GPU_BUNDLE_ENCODER: gpu.RenderBundleEncoderSetLabel(value->handle.bundle_encoder, text); return;
    case TSI_GPU_BUNDLE: gpu.RenderBundleSetLabel(value->handle.bundle, text); return;
    case TSI_GPU_QUERY_SET: gpu.QuerySetSetLabel(value->handle.query_set, text); return;
    case TSI_GPU_PIPELINE_LAYOUT: gpu.PipelineLayoutSetLabel(value->handle.pipeline_layout, text); return;
    default: tsi_throw_named("TypeError", "This WebGPU object has no label");
  }
}

TsGpuValue *ts_gpu_create_buffer(TsGpuValue *device, TsString *label,
    double size, double usage, int32_t mapped) {
  require_gpu(device, TSI_GPU_DEVICE);
  WGPUBufferDescriptor descriptor = WGPU_BUFFER_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  descriptor.size = gpu_integer(size);
  descriptor.usage = gpu_flags(usage);
  descriptor.mappedAtCreation = mapped != 0;
  if (mapped && descriptor.size % 4)
    tsi_throw_named("RangeError", "A mapped-at-creation buffer size must be a multiple of four");
  WGPUBuffer handle = gpu.DeviceCreateBuffer(device->handle.device, &descriptor);
  if (!handle) {
    if (mapped) tsi_throw_named("RangeError", "Cannot create WebGPU buffer");
    tsi_throw_dom("OperationError", "Cannot create WebGPU buffer");
  }
  TsGpuValue *value = new_gpu(TSI_GPU_BUFFER, device);
  value->handle.buffer = handle;
  return value;
}

double ts_gpu_buffer_info(TsGpuValue *buffer, double field) {
  require_gpu(buffer, TSI_GPU_BUFFER);
  if (field == 0) return (double)gpu.BufferGetSize(buffer->handle.buffer);
  if (field == 1) return (double)gpu.BufferGetUsage(buffer->handle.buffer);
  if (field == 2) {
    switch (gpu.BufferGetMapState(buffer->handle.buffer)) {
      case WGPUBufferMapState_Unmapped: return 0;
      case WGPUBufferMapState_Pending: return 1;
      case WGPUBufferMapState_Mapped: return 2;
      default: trap("Invalid Dawn buffer map state");
    }
  }
  tsi_throw_named("TypeError", "Invalid WebGPU buffer field");
}

static void map_ready(WGPUMapAsyncStatus status, WGPUStringView message,
    void *context, void *unused) {
  (void)unused;
  GpuPending *pending = context;
  if (!tsi_promise_state(pending->promise)) {
    if (status == WGPUMapAsyncStatus_Success) tsi_promise_settle_void(pending->promise);
    else reject_gpu(pending->promise,
        status == WGPUMapAsyncStatus_Aborted || status == WGPUMapAsyncStatus_CallbackCancelled
          ? "AbortError" : "OperationError", message);
  }
  if (pending->owner->map == pending) pending->owner->map = NULL;
  finish_pending(pending);
}

TsPromise *ts_gpu_map_async(TsGpuValue *buffer, double mode, double offset,
    double size, int32_t size_given) {
  require_gpu(buffer, TSI_GPU_BUFFER);
  uint32_t flags = gpu_flags(mode);
  uint64_t start = gpu_integer(offset);
  uint64_t length = size_given ? gpu_integer(size) : gpu.BufferGetSize(buffer->handle.buffer);
  TsPromise *promise = tsi_promise_for_void();
  if (buffer->map || (!size_given && start > length)) {
    reject_gpu(promise, "OperationError", (WGPUStringView){"Invalid or pending buffer mapping", WGPU_STRLEN});
    return promise;
  }
  if (!size_given) length -= start;
  WGPUBufferMapCallbackInfo callback = WGPU_BUFFER_MAP_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = map_ready;
  buffer->map = pending_gpu(buffer, promise);
  callback.userdata1 = buffer->map;
  gpu.BufferMapAsync(buffer->handle.buffer, flags, (size_t)start, (size_t)length, callback);
  return promise;
}

static void release_range(void *context) {
  GpuRange *range = context;
  TsGpuValue *owner = range->owner;
  range->buffer = NULL;
  ts_gpu_drop(owner);
}

TsBuffer *ts_gpu_mapped_range(TsGpuValue *buffer, double offset, double size, int32_t size_given) {
  require_gpu(buffer, TSI_GPU_BUFFER);
  uint64_t start = gpu_integer(offset);
  uint64_t length = size_given ? gpu_integer(size) : gpu.BufferGetSize(buffer->handle.buffer);
  if (!size_given) {
    if (start > length) tsi_throw_dom("OperationError", "Mapped range is outside the buffer");
    length -= start;
  }
  if (length > UINT64_MAX - start)
    tsi_throw_dom("OperationError", "Mapped range overflows the buffer");
  if (length > UINT64_C(9007199254740991))
    tsi_throw_named("RangeError", "Mapped range exceeds the maximum ArrayBuffer length");
  for (GpuRange *range = buffer->ranges; range; range = range->next) {
    if (start < range->offset + range->size && range->offset < start + length)
      tsi_throw_dom("OperationError", "Mapped ranges must not overlap");
  }
  void *data;
  if (gpu.BufferGetUsage(buffer->handle.buffer) & WGPUBufferUsage_MapWrite)
    data = gpu.BufferGetMappedRange(buffer->handle.buffer, (size_t)start, (size_t)length);
  else {
    // Dawn's node binding also exposes read mappings as writable ArrayBuffers.
    const void *read = gpu.BufferGetConstMappedRange(buffer->handle.buffer, (size_t)start, (size_t)length);
    data = (void *)(uintptr_t)read;
  }
  if (!data) tsi_throw_dom("OperationError", "Buffer range is not mapped");
  GpuRange *range = tsi_bump_k(sizeof(*range), TS_K_MISC);
  *range = (GpuRange){.next = buffer->ranges, .owner = buffer, .offset = start, .size = length};
  ts_gpu_dup(buffer);
  range->buffer = tsi_buffer_external(data, (int64_t)length, release_range, range, &gpu_detach_key);
  buffer->ranges = range;
  return range->buffer;
}

static void clear_mapping(TsGpuValue *buffer) {
  if (buffer->map) {
    reject_gpu(buffer->map->promise, "AbortError", (WGPUStringView){"Buffer mapping was aborted", WGPU_STRLEN});
    buffer->map = NULL;
  }
  GpuRange *range = buffer->ranges;
  buffer->ranges = NULL;
  while (range) {
    GpuRange *next = range->next;
    if (range->buffer) tsi_buffer_detach(range->buffer, &gpu_detach_key);
    tsi_bump_free(range, sizeof(*range));
    range = next;
  }
}

void ts_gpu_unmap(TsGpuValue *buffer) {
  require_gpu(buffer, TSI_GPU_BUFFER);
  ts_gpu_dup(buffer);
  clear_mapping(buffer);
  gpu.BufferUnmap(buffer->handle.buffer);
  ts_gpu_drop(buffer);
}

void ts_gpu_destroy(TsGpuValue *value) {
  if (!value || value == tsi_null || value->kind != TS_OBJ_GPU)
    tsi_throw_named("TypeError", "Invalid WebGPU receiver");
  if (value->type == TSI_GPU_BUFFER) {
    ts_gpu_dup(value);
    clear_mapping(value);
    gpu.BufferDestroy(value->handle.buffer);
    ts_gpu_drop(value);
  } else if (value->type == TSI_GPU_TEXTURE) {
    value->destroyed = true;
    gpu.TextureDestroy(value->handle.texture);
    if (value->destroy_notify) value->destroy_notify(value);
  }
  else if (value->type == TSI_GPU_QUERY_SET) gpu.QuerySetDestroy(value->handle.query_set);
  else if (value->type == TSI_GPU_DEVICE) {
    ts_gpu_dup(value);
    TsGpuValue *buffer = value->buffers;
    while (buffer) {
      ts_gpu_dup(buffer);
      clear_mapping(buffer);
      TsGpuValue *next = buffer->buffer_next;
      ts_gpu_drop(buffer);
      buffer = next;
    }
    value->destroyed = true;
    gpu.DeviceDestroy(value->handle.device);
    // Dawn reports the loss from its own event processing, so the instance
    // polls until it has.
    if (value->lost && !value->lost->lost) gpu_lost_pump(value, true);
    if (value->destroy_notify) value->destroy_notify(value);
    ts_gpu_drop(value);
  }
  else tsi_throw_named("TypeError", "This WebGPU object cannot be destroyed");
}

void ts_gpu_write_buffer(TsGpuValue *queue, TsGpuValue *buffer, double offset,
    TsBuffer *data, double data_offset, double size) {
  require_gpu(queue, TSI_GPU_QUEUE);
  require_gpu(buffer, TSI_GPU_BUFFER);
  uint64_t destination = gpu_integer(offset);
  uint64_t start = gpu_integer(data_offset);
  uint64_t length = gpu_integer(size);
  if (data->detached) tsi_throw_named("TypeError", "Cannot write a detached ArrayBuffer");
  if (start > (uint64_t)data->len || length > (uint64_t)data->len - start || length % 4)
    tsi_throw_dom("OperationError", "Invalid WebGPU writeBuffer source range");
  gpu.QueueWriteBuffer(queue->handle.queue, buffer->handle.buffer, destination,
      data->data + start, (size_t)length);
}

// `setImmediates`, which is the small block a pass carries beside its bind
// groups: the three encoders that take one take it the same way.
// An external texture is a frame of a video or a canvas, which a native
// process has neither of: Dawn imports one from planes a browser decoded.
// Refused by name rather than answered with an empty texture.
TsGpuValue *ts_gpu_import_external_texture(TsGpuValue *device, TsJsValue *source,
    TsString *label, TsString *color_space) {
  (void)source;
  (void)label;
  (void)color_space;
  require_gpu(device, TSI_GPU_DEVICE);
  tsi_throw_dom("NotSupportedError",
      "GPUDevice.importExternalTexture needs a browser image source");
}

[[noreturn]] void ts_gpu_copy_external_image(TsGpuValue *queue, TsJsValue *source,
    TsRecGPUExternalCopyRaw *layout, TsRecGPUTextureCopyRaw *destination,
    TsRecGPUExtentRaw *size) {
  (void)source;
  (void)destination;
  (void)size;
  // Read one field of each record the browser's half takes, so the layouts
  // are in this build's IR: `abi-check` compares them against the table here
  // and a struct nothing touches is a struct clang leaves out.
  if (layout && (void *)layout != tsi_null) (void)layout->flipY;
  require_gpu(queue, TSI_GPU_QUEUE);
  tsi_throw_dom("NotSupportedError",
      "GPUQueue.copyExternalImageToTexture needs a browser image source");
}

void ts_gpu_set_immediates(TsGpuValue *encoder, double range_offset,
    TsBuffer *data, double data_offset, double size) {
  if (!encoder || encoder == tsi_null || encoder->kind != TS_OBJ_GPU)
    tsi_throw_named("TypeError", "Invalid WebGPU receiver");
  uint32_t at = gpu_flags(range_offset);
  uint64_t start = gpu_integer(data_offset);
  uint64_t length = gpu_integer(size);
  if (data->detached) tsi_throw_named("TypeError", "Cannot read a detached ArrayBuffer");
  if (start > (uint64_t)data->len || length > (uint64_t)data->len - start || length % 4)
    tsi_throw_dom("OperationError", "Invalid WebGPU setImmediates source range");
  const void *bytes = data->data + start;
  switch (encoder->type) {
    case TSI_GPU_COMPUTE_PASS:
      gpu.ComputePassEncoderSetImmediates(encoder->handle.compute_pass, at, bytes, (size_t)length);
      return;
    case TSI_GPU_RENDER_PASS:
      gpu.RenderPassEncoderSetImmediates(encoder->handle.render_pass, at, bytes, (size_t)length);
      return;
    case TSI_GPU_BUNDLE_ENCODER:
      gpu.RenderBundleEncoderSetImmediates(encoder->handle.bundle_encoder, at, bytes, (size_t)length);
      return;
    default:
      tsi_throw_named("TypeError", "Expected a WebGPU pass or bundle encoder");
  }
}

TsGpuValue *ts_gpu_create_texture(TsGpuValue *device, TsRecGPUTextureDescriptorRaw *input) {
  require_gpu(device, TSI_GPU_DEVICE);
  WGPUTextureDescriptor descriptor = WGPU_TEXTURE_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(input->label);
  descriptor.dimension = tsi_gpu_texture_dimension(input->dimension);
  descriptor.format = tsi_gpu_texture_format(input->format);
  descriptor.size.width = gpu_flags(input->width);
  descriptor.size.height = gpu_flags(input->height);
  descriptor.size.depthOrArrayLayers = gpu_flags(input->depthOrArrayLayers);
  descriptor.mipLevelCount = gpu_flags(input->mipLevelCount);
  descriptor.sampleCount = gpu_flags(input->sampleCount);
  descriptor.usage = gpu_flags(input->usage);
  WGPUTextureBindingViewDimension binding = WGPU_TEXTURE_BINDING_VIEW_DIMENSION_INIT;
  if (input->textureBindingViewDimension->len) {
    binding.textureBindingViewDimension = tsi_gpu_texture_view_dimension(input->textureBindingViewDimension);
    descriptor.nextInChain = &binding.chain;
  }
  TsArray *formats = input->viewFormats;
  if (formats->len < 0 || formats->elem_size != (int64_t)sizeof(TsString *) ||
      (uint64_t)formats->len > SIZE_MAX / sizeof(WGPUTextureFormat))
    tsi_throw_named("TypeError", "Invalid texture viewFormats array");
  for (int64_t i = 0; i < formats->len; i++)
    (void)tsi_gpu_texture_format(gpu_array_string(formats, i));
  size_t bytes = (size_t)formats->len * sizeof(WGPUTextureFormat);
  WGPUTextureFormat *view_formats = bytes ? tsi_bump_k(bytes, TS_K_MISC) : NULL;
  for (int64_t i = 0; i < formats->len; i++)
    view_formats[i] = tsi_gpu_texture_format(gpu_array_string(formats, i));
  descriptor.viewFormatCount = (size_t)formats->len;
  descriptor.viewFormats = view_formats;
  WGPUTexture handle = gpu.DeviceCreateTexture(device->handle.device, &descriptor);
  if (view_formats) tsi_bump_free(view_formats, bytes);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU texture");
  TsGpuValue *value = new_gpu(TSI_GPU_TEXTURE, device);
  value->handle.texture = handle;
  return value;
}

static WGPUComponentSwizzle gpu_swizzle_component(char value) {
  switch (value) {
    case 'r': return WGPUComponentSwizzle_R;
    case 'g': return WGPUComponentSwizzle_G;
    case 'b': return WGPUComponentSwizzle_B;
    case 'a': return WGPUComponentSwizzle_A;
    case '0': return WGPUComponentSwizzle_Zero;
    case '1': return WGPUComponentSwizzle_One;
    default: tsi_throw_named("TypeError", "Texture swizzle components must be r, g, b, a, 0, or 1");
  }
}

TsGpuValue *ts_gpu_texture_view(TsGpuValue *texture, TsRecGPUTextureViewDescriptorRaw *input) {
  require_gpu(texture, TSI_GPU_TEXTURE);
  WGPUTextureViewDescriptor descriptor = WGPU_TEXTURE_VIEW_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(input->label);
  if (input->format->len) descriptor.format = tsi_gpu_texture_format(input->format);
  if (input->dimension->len) descriptor.dimension = tsi_gpu_texture_view_dimension(input->dimension);
  descriptor.aspect = tsi_gpu_texture_aspect(input->aspect);
  descriptor.baseMipLevel = gpu_flags(input->baseMipLevel);
  descriptor.baseArrayLayer = gpu_flags(input->baseArrayLayer);
  descriptor.usage = gpu_flags(input->usage);
  if (input->hasMipLevelCount) descriptor.mipLevelCount = gpu_flags(input->mipLevelCount);
  if (input->hasArrayLayerCount) descriptor.arrayLayerCount = gpu_flags(input->arrayLayerCount);
  if (input->swizzle->len != 4)
    tsi_throw_named("TypeError", "Texture swizzle must contain exactly four components");
  const char *text = tsi_bytes(input->swizzle);
  WGPUTextureComponentSwizzleDescriptor swizzle = WGPU_TEXTURE_COMPONENT_SWIZZLE_DESCRIPTOR_INIT;
  swizzle.swizzle.r = gpu_swizzle_component(text[0]);
  swizzle.swizzle.g = gpu_swizzle_component(text[1]);
  swizzle.swizzle.b = gpu_swizzle_component(text[2]);
  swizzle.swizzle.a = gpu_swizzle_component(text[3]);
  // Chaining even the identity swizzle would require the optional feature.
  if (memcmp(text, "rgba", 4) != 0) descriptor.nextInChain = &swizzle.chain;
  WGPUTextureView handle;
  if ((input->hasMipLevelCount && descriptor.mipLevelCount == WGPU_MIP_LEVEL_COUNT_UNDEFINED) ||
      (input->hasArrayLayerCount && descriptor.arrayLayerCount == WGPU_ARRAY_LAYER_COUNT_UNDEFINED)) {
    // An explicit UINT32_MAX cannot fit a texture, but Dawn reserves it for omission.
    gpu.DeviceInjectError(gpu_device(texture)->handle.device, WGPUErrorType_Validation,
        (WGPUStringView){"Texture view count exceeds the texture range", WGPU_STRLEN});
    handle = gpu.TextureCreateErrorView(texture->handle.texture, &descriptor);
  } else handle = gpu.TextureCreateView(texture->handle.texture, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU texture view");
  TsGpuValue *value = new_gpu(TSI_GPU_TEXTURE_VIEW, texture);
  value->handle.texture_view = handle;
  return value;
}

static float gpu_float(double value) {
  if (!isfinite(value)) tsi_throw_named("TypeError", "WebGPU float must be finite");
  float result = (float)value;
  if (!isfinite(result)) tsi_throw_named("TypeError", "WebGPU float is outside the finite float32 range");
  return result;
}

static uint16_t gpu_clamp_u16(double value) {
  if (!(value > 0)) return 0;
  if (value >= UINT16_MAX) return UINT16_MAX;
  double integral = floor(value);
  double fraction = value - integral;
  uint16_t result = (uint16_t)integral;
  if (fraction > 0.5 || (fraction == 0.5 && (result & 1))) result++;
  return result;
}

TsGpuValue *ts_gpu_create_sampler(TsGpuValue *device, TsRecGPUSamplerDescriptorRaw *input) {
  require_gpu(device, TSI_GPU_DEVICE);
  WGPUSamplerDescriptor descriptor = WGPU_SAMPLER_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(input->label);
  descriptor.addressModeU = tsi_gpu_address_mode(input->addressModeU);
  descriptor.addressModeV = tsi_gpu_address_mode(input->addressModeV);
  descriptor.addressModeW = tsi_gpu_address_mode(input->addressModeW);
  descriptor.magFilter = tsi_gpu_filter_mode(input->magFilter);
  descriptor.minFilter = tsi_gpu_filter_mode(input->minFilter);
  descriptor.mipmapFilter = tsi_gpu_mipmap_filter_mode(input->mipmapFilter);
  descriptor.lodMinClamp = gpu_float(input->lodMinClamp);
  descriptor.lodMaxClamp = gpu_float(input->lodMaxClamp);
  descriptor.maxAnisotropy = gpu_clamp_u16(input->maxAnisotropy);
  if (input->compare->len) descriptor.compare = tsi_gpu_compare_function(input->compare);
  WGPUSampler handle = gpu.DeviceCreateSampler(device->handle.device, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU sampler");
  TsGpuValue *value = new_gpu(TSI_GPU_SAMPLER, device);
  value->handle.sampler = handle;
  return value;
}

double ts_gpu_texture_number(TsGpuValue *texture, double field) {
  require_gpu(texture, TSI_GPU_TEXTURE);
  if (field == 0) return gpu.TextureGetWidth(texture->handle.texture);
  if (field == 1) return gpu.TextureGetHeight(texture->handle.texture);
  if (field == 2) return gpu.TextureGetDepthOrArrayLayers(texture->handle.texture);
  if (field == 3) return gpu.TextureGetMipLevelCount(texture->handle.texture);
  if (field == 4) return gpu.TextureGetSampleCount(texture->handle.texture);
  if (field == 5) return (double)gpu.TextureGetUsage(texture->handle.texture);
  tsi_throw_named("TypeError", "Invalid WebGPU texture numeric field");
}

TsString *ts_gpu_texture_text(TsGpuValue *texture, double field) {
  require_gpu(texture, TSI_GPU_TEXTURE);
  if (field == 0) return tsi_gpu_texture_dimension_name(gpu.TextureGetDimension(texture->handle.texture));
  if (field == 1) return tsi_gpu_texture_format_name(gpu.TextureGetFormat(texture->handle.texture));
  if (field == 2) {
    WGPUTextureViewDimension dimension = gpu.TextureGetTextureBindingViewDimension(texture->handle.texture);
    return dimension == WGPUTextureViewDimension_Undefined ? ts_str_new_lit("")
      : tsi_gpu_texture_view_dimension_name(dimension);
  }
  tsi_throw_named("TypeError", "Invalid WebGPU texture text field");
}

static WGPUExtent3D gpu_extent(TsRecGPUExtentRaw *input) {
  WGPUExtent3D extent = WGPU_EXTENT_3D_INIT;
  extent.width = gpu_flags(input->width);
  extent.height = gpu_flags(input->height);
  extent.depthOrArrayLayers = gpu_flags(input->depthOrArrayLayers);
  return extent;
}

static WGPUTexelCopyTextureInfo gpu_texture_copy(TsRecGPUTextureCopyRaw *input) {
  require_gpu(input->texture, TSI_GPU_TEXTURE);
  WGPUTexelCopyTextureInfo copy = WGPU_TEXEL_COPY_TEXTURE_INFO_INIT;
  copy.texture = input->texture->handle.texture;
  copy.mipLevel = gpu_flags(input->mipLevel);
  copy.origin.x = gpu_flags(input->originX);
  copy.origin.y = gpu_flags(input->originY);
  copy.origin.z = gpu_flags(input->originZ);
  copy.aspect = tsi_gpu_texture_aspect(input->aspect);
  return copy;
}

static WGPUTexelCopyBufferLayout gpu_buffer_layout(TsRecGPUBufferCopyRaw *input) {
  WGPUTexelCopyBufferLayout layout = WGPU_TEXEL_COPY_BUFFER_LAYOUT_INIT;
  layout.offset = gpu_integer(input->offset);
  if (input->hasBytesPerRow) layout.bytesPerRow = gpu_flags(input->bytesPerRow);
  if (input->hasRowsPerImage) layout.rowsPerImage = gpu_flags(input->rowsPerImage);
  return layout;
}

typedef struct {
  uint32_t bytes;
  uint32_t width;
  uint32_t height;
} GpuBlock;

static bool gpu_copy_block(WGPUTextureFormat format, WGPUTextureAspect aspect, GpuBlock *block) {
  *block = (GpuBlock){.width = 1, .height = 1};
  switch (format) {
    case WGPUTextureFormat_Stencil8:
      if (aspect != WGPUTextureAspect_All && aspect != WGPUTextureAspect_StencilOnly) return false;
      block->bytes = 1;
      return true;
    case WGPUTextureFormat_Depth16Unorm:
    case WGPUTextureFormat_Depth32Float:
      if (aspect != WGPUTextureAspect_All && aspect != WGPUTextureAspect_DepthOnly) return false;
      block->bytes = format == WGPUTextureFormat_Depth16Unorm ? 2 : 4;
      return true;
    case WGPUTextureFormat_Depth24PlusStencil8:
    case WGPUTextureFormat_Depth32FloatStencil8:
      if (aspect == WGPUTextureAspect_StencilOnly) { block->bytes = 1; return true; }
      if (format == WGPUTextureFormat_Depth32FloatStencil8 && aspect == WGPUTextureAspect_DepthOnly) {
        block->bytes = 4;
        return true;
      }
      return false;
    case WGPUTextureFormat_Depth24Plus: return false;
    default: break;
  }
  if (aspect != WGPUTextureAspect_All) return false;
  // Copy footprints follow Dawn's Format.cpp, including compressed block dimensions.
  static const struct { WGPUTextureFormat format; uint32_t bytes, width, height; } formats[] = {
    {WGPUTextureFormat_R8Unorm, 1, 1, 1},
    {WGPUTextureFormat_R8Snorm, 1, 1, 1},
    {WGPUTextureFormat_R8Uint, 1, 1, 1},
    {WGPUTextureFormat_R8Sint, 1, 1, 1},
    {WGPUTextureFormat_R16Uint, 2, 1, 1},
    {WGPUTextureFormat_R16Sint, 2, 1, 1},
    {WGPUTextureFormat_R16Float, 2, 1, 1},
    {WGPUTextureFormat_RG8Unorm, 2, 1, 1},
    {WGPUTextureFormat_RG8Snorm, 2, 1, 1},
    {WGPUTextureFormat_RG8Uint, 2, 1, 1},
    {WGPUTextureFormat_RG8Sint, 2, 1, 1},
    {WGPUTextureFormat_R32Uint, 4, 1, 1},
    {WGPUTextureFormat_R32Sint, 4, 1, 1},
    {WGPUTextureFormat_R32Float, 4, 1, 1},
    {WGPUTextureFormat_RG16Uint, 4, 1, 1},
    {WGPUTextureFormat_RG16Sint, 4, 1, 1},
    {WGPUTextureFormat_RG16Float, 4, 1, 1},
    {WGPUTextureFormat_RGBA8Unorm, 4, 1, 1},
    {WGPUTextureFormat_RGBA8UnormSrgb, 4, 1, 1},
    {WGPUTextureFormat_RGBA8Snorm, 4, 1, 1},
    {WGPUTextureFormat_RGBA8Uint, 4, 1, 1},
    {WGPUTextureFormat_RGBA8Sint, 4, 1, 1},
    {WGPUTextureFormat_BGRA8Unorm, 4, 1, 1},
    {WGPUTextureFormat_BGRA8UnormSrgb, 4, 1, 1},
    {WGPUTextureFormat_RGB10A2Uint, 4, 1, 1},
    {WGPUTextureFormat_RGB10A2Unorm, 4, 1, 1},
    {WGPUTextureFormat_RG11B10Ufloat, 4, 1, 1},
    {WGPUTextureFormat_RGB9E5Ufloat, 4, 1, 1},
    {WGPUTextureFormat_OpaqueYCbCrAndroid, 1, 1, 1},
    {WGPUTextureFormat_RG32Uint, 8, 1, 1},
    {WGPUTextureFormat_RG32Sint, 8, 1, 1},
    {WGPUTextureFormat_RG32Float, 8, 1, 1},
    {WGPUTextureFormat_RGBA16Uint, 8, 1, 1},
    {WGPUTextureFormat_RGBA16Sint, 8, 1, 1},
    {WGPUTextureFormat_RGBA16Float, 8, 1, 1},
    {WGPUTextureFormat_RGBA32Uint, 16, 1, 1},
    {WGPUTextureFormat_RGBA32Sint, 16, 1, 1},
    {WGPUTextureFormat_RGBA32Float, 16, 1, 1},
    {WGPUTextureFormat_R16Unorm, 2, 1, 1},
    {WGPUTextureFormat_RG16Unorm, 4, 1, 1},
    {WGPUTextureFormat_RGBA16Unorm, 8, 1, 1},
    {WGPUTextureFormat_R16Snorm, 2, 1, 1},
    {WGPUTextureFormat_RG16Snorm, 4, 1, 1},
    {WGPUTextureFormat_RGBA16Snorm, 8, 1, 1},
    {WGPUTextureFormat_BC1RGBAUnorm, 8, 4, 4},
    {WGPUTextureFormat_BC1RGBAUnormSrgb, 8, 4, 4},
    {WGPUTextureFormat_BC4RSnorm, 8, 4, 4},
    {WGPUTextureFormat_BC4RUnorm, 8, 4, 4},
    {WGPUTextureFormat_BC2RGBAUnorm, 16, 4, 4},
    {WGPUTextureFormat_BC2RGBAUnormSrgb, 16, 4, 4},
    {WGPUTextureFormat_BC3RGBAUnorm, 16, 4, 4},
    {WGPUTextureFormat_BC3RGBAUnormSrgb, 16, 4, 4},
    {WGPUTextureFormat_BC5RGSnorm, 16, 4, 4},
    {WGPUTextureFormat_BC5RGUnorm, 16, 4, 4},
    {WGPUTextureFormat_BC6HRGBFloat, 16, 4, 4},
    {WGPUTextureFormat_BC6HRGBUfloat, 16, 4, 4},
    {WGPUTextureFormat_BC7RGBAUnorm, 16, 4, 4},
    {WGPUTextureFormat_BC7RGBAUnormSrgb, 16, 4, 4},
    {WGPUTextureFormat_ETC2RGB8Unorm, 8, 4, 4},
    {WGPUTextureFormat_ETC2RGB8UnormSrgb, 8, 4, 4},
    {WGPUTextureFormat_ETC2RGB8A1Unorm, 8, 4, 4},
    {WGPUTextureFormat_ETC2RGB8A1UnormSrgb, 8, 4, 4},
    {WGPUTextureFormat_ETC2RGBA8Unorm, 16, 4, 4},
    {WGPUTextureFormat_ETC2RGBA8UnormSrgb, 16, 4, 4},
    {WGPUTextureFormat_EACR11Unorm, 8, 4, 4},
    {WGPUTextureFormat_EACR11Snorm, 8, 4, 4},
    {WGPUTextureFormat_EACRG11Unorm, 16, 4, 4},
    {WGPUTextureFormat_EACRG11Snorm, 16, 4, 4},
    {WGPUTextureFormat_ASTC4x4Unorm, 16, 4, 4},
    {WGPUTextureFormat_ASTC4x4UnormSrgb, 16, 4, 4},
    {WGPUTextureFormat_ASTC5x4Unorm, 16, 5, 4},
    {WGPUTextureFormat_ASTC5x4UnormSrgb, 16, 5, 4},
    {WGPUTextureFormat_ASTC5x5Unorm, 16, 5, 5},
    {WGPUTextureFormat_ASTC5x5UnormSrgb, 16, 5, 5},
    {WGPUTextureFormat_ASTC6x5Unorm, 16, 6, 5},
    {WGPUTextureFormat_ASTC6x5UnormSrgb, 16, 6, 5},
    {WGPUTextureFormat_ASTC6x6Unorm, 16, 6, 6},
    {WGPUTextureFormat_ASTC6x6UnormSrgb, 16, 6, 6},
    {WGPUTextureFormat_ASTC8x5Unorm, 16, 8, 5},
    {WGPUTextureFormat_ASTC8x5UnormSrgb, 16, 8, 5},
    {WGPUTextureFormat_ASTC8x6Unorm, 16, 8, 6},
    {WGPUTextureFormat_ASTC8x6UnormSrgb, 16, 8, 6},
    {WGPUTextureFormat_ASTC8x8Unorm, 16, 8, 8},
    {WGPUTextureFormat_ASTC8x8UnormSrgb, 16, 8, 8},
    {WGPUTextureFormat_ASTC10x5Unorm, 16, 10, 5},
    {WGPUTextureFormat_ASTC10x5UnormSrgb, 16, 10, 5},
    {WGPUTextureFormat_ASTC10x6Unorm, 16, 10, 6},
    {WGPUTextureFormat_ASTC10x6UnormSrgb, 16, 10, 6},
    {WGPUTextureFormat_ASTC10x8Unorm, 16, 10, 8},
    {WGPUTextureFormat_ASTC10x8UnormSrgb, 16, 10, 8},
    {WGPUTextureFormat_ASTC10x10Unorm, 16, 10, 10},
    {WGPUTextureFormat_ASTC10x10UnormSrgb, 16, 10, 10},
    {WGPUTextureFormat_ASTC12x10Unorm, 16, 12, 10},
    {WGPUTextureFormat_ASTC12x10UnormSrgb, 16, 12, 10},
    {WGPUTextureFormat_ASTC12x12Unorm, 16, 12, 12},
    {WGPUTextureFormat_ASTC12x12UnormSrgb, 16, 12, 12},
  };
  for (size_t i = 0; i < sizeof(formats) / sizeof(formats[0]); i++) {
    if (formats[i].format == format) {
      *block = (GpuBlock){formats[i].bytes, formats[i].width, formats[i].height};
      return true;
    }
  }
  return false;
}

static bool gpu_copy_geometry(const WGPUTexelCopyTextureInfo *copy,
    const WGPUExtent3D *extent, GpuBlock block) {
  uint32_t level = copy->mipLevel;
  if (level >= 32 || level >= gpu.TextureGetMipLevelCount(copy->texture)) return false;
  uint64_t width = gpu.TextureGetWidth(copy->texture) >> level;
  uint64_t height = gpu.TextureGetHeight(copy->texture) >> level;
  uint64_t depth = gpu.TextureGetDepthOrArrayLayers(copy->texture);
  if (gpu.TextureGetDimension(copy->texture) == WGPUTextureDimension_3D) depth >>= level;
  if (!width) width = 1;
  if (!height) height = 1;
  if (!depth) depth = 1;
  width = (width + block.width - 1) / block.width * block.width;
  height = (height + block.height - 1) / block.height * block.height;
  return (uint64_t)copy->origin.x + extent->width <= width &&
    (uint64_t)copy->origin.y + extent->height <= height &&
    (uint64_t)copy->origin.z + extent->depthOrArrayLayers <= depth &&
    copy->origin.x % block.width == 0 && copy->origin.y % block.height == 0 &&
    extent->width % block.width == 0 && extent->height % block.height == 0;
}

typedef struct {
  uint64_t row_bytes;
  uint64_t image_stride;
  uint64_t packed_bytes;
  uint32_t rows;
} GpuLinearCopy;

static bool gpu_linear_copy(const WGPUTexelCopyBufferLayout *layout, bool has_row,
    bool has_image, uint64_t byte_size, GpuBlock block, const WGPUExtent3D *extent,
    GpuLinearCopy *copy) {
  if (extent->width % block.width || extent->height % block.height || layout->offset > byte_size)
    return false;
  uint64_t row_bytes = (uint64_t)(extent->width / block.width) * block.bytes;
  uint32_t rows = extent->height / block.height;
  if ((rows > 1 && !has_row) || (extent->depthOrArrayLayers > 1 && (!has_row || !has_image)) ||
      (has_row && layout->bytesPerRow < row_bytes) || (has_image && layout->rowsPerImage < rows))
    return false;
  uint64_t stride = has_row ? layout->bytesPerRow : 0;
  uint64_t image_stride = stride * (has_image ? layout->rowsPerImage : 0);
  uint64_t available = byte_size - layout->offset;
  uint64_t required = 0;
  if (extent->depthOrArrayLayers) {
    uint64_t images = extent->depthOrArrayLayers - 1;
    if (images && image_stride > available / images) return false;
    required = image_stride * images;
    if (rows) {
      uint64_t preceding_rows = stride * (rows - 1);
      if (preceding_rows > available - required) return false;
      required += preceding_rows;
      if (row_bytes > available - required) return false;
    }
  }
  uint64_t packed = row_bytes * rows;
  if (extent->depthOrArrayLayers && packed > UINT64_MAX / extent->depthOrArrayLayers) return false;
  packed *= extent->depthOrArrayLayers;
  *copy = (GpuLinearCopy){row_bytes, image_stride, packed, rows};
  return true;
}

void ts_gpu_copy_buffer_texture(TsGpuValue *encoder, TsRecGPUBufferCopyRaw *buffer,
    TsRecGPUTextureCopyRaw *texture, TsRecGPUExtentRaw *size, int32_t to_texture) {
  require_gpu(encoder, TSI_GPU_ENCODER);
  require_gpu(buffer->buffer, TSI_GPU_BUFFER);
  WGPUTexelCopyBufferInfo buffer_copy = WGPU_TEXEL_COPY_BUFFER_INFO_INIT;
  buffer_copy.buffer = buffer->buffer->handle.buffer;
  buffer_copy.layout = gpu_buffer_layout(buffer);
  WGPUTexelCopyTextureInfo texture_copy = gpu_texture_copy(texture);
  WGPUExtent3D extent = gpu_extent(size);
  if (buffer->hasBytesPerRow && buffer_copy.layout.bytesPerRow == WGPU_COPY_STRIDE_UNDEFINED) {
    gpu.CommandEncoderInjectValidationError(encoder->handle.encoder,
        (WGPUStringView){"Explicit bytesPerRow is not a multiple of 256", WGPU_STRLEN});
    return;
  }
  if (buffer->hasRowsPerImage && buffer_copy.layout.rowsPerImage == WGPU_COPY_STRIDE_UNDEFINED) {
    GpuBlock block;
    GpuLinearCopy linear;
    if (!gpu_copy_block(gpu.TextureGetFormat(texture_copy.texture), texture_copy.aspect, &block) ||
        !gpu_copy_geometry(&texture_copy, &extent, block) ||
        !gpu_linear_copy(&buffer_copy.layout, buffer->hasBytesPerRow, true,
          gpu.BufferGetSize(buffer_copy.buffer), block, &extent, &linear)) {
      gpu.CommandEncoderInjectValidationError(encoder->handle.encoder,
          (WGPUStringView){"Texture copy layout or range is invalid", WGPU_STRLEN});
      return;
    }
    buffer_copy.layout.rowsPerImage = linear.rows;
    if (extent.depthOrArrayLayers > 1 && extent.width && extent.height) {
      // Explicit UINT32_MAX is a real stride, not Dawn's omitted-stride sentinel.
      WGPUExtent3D layer = extent;
      layer.depthOrArrayLayers = 1;
      for (uint32_t z = 0; z < extent.depthOrArrayLayers; z++) {
        if (to_texture)
          gpu.CommandEncoderCopyBufferToTexture(encoder->handle.encoder, &buffer_copy, &texture_copy, &layer);
        else gpu.CommandEncoderCopyTextureToBuffer(encoder->handle.encoder, &texture_copy, &buffer_copy, &layer);
        if (z + 1 < extent.depthOrArrayLayers) {
          buffer_copy.layout.offset += linear.image_stride;
          texture_copy.origin.z++;
        }
      }
      return;
    }
  }
  if (to_texture)
    gpu.CommandEncoderCopyBufferToTexture(encoder->handle.encoder, &buffer_copy, &texture_copy, &extent);
  else gpu.CommandEncoderCopyTextureToBuffer(encoder->handle.encoder, &texture_copy, &buffer_copy, &extent);
}

void ts_gpu_copy_texture(TsGpuValue *encoder, TsRecGPUTextureCopyRaw *source,
    TsRecGPUTextureCopyRaw *destination, TsRecGPUExtentRaw *size) {
  require_gpu(encoder, TSI_GPU_ENCODER);
  WGPUTexelCopyTextureInfo from = gpu_texture_copy(source);
  WGPUTexelCopyTextureInfo to = gpu_texture_copy(destination);
  WGPUExtent3D extent = gpu_extent(size);
  gpu.CommandEncoderCopyTextureToTexture(encoder->handle.encoder, &from, &to, &extent);
}

void ts_gpu_write_texture(TsGpuValue *queue, TsRecGPUTextureCopyRaw *destination,
    TsBuffer *data, double data_offset, double data_length,
    TsRecGPUBufferCopyRaw *input_layout, TsRecGPUExtentRaw *size) {
  require_gpu(queue, TSI_GPU_QUEUE);
  WGPUTexelCopyTextureInfo copy = gpu_texture_copy(destination);
  WGPUTexelCopyBufferLayout layout = gpu_buffer_layout(input_layout);
  WGPUExtent3D extent = gpu_extent(size);
  uint64_t start = gpu_integer(data_offset);
  uint64_t length = gpu_integer(data_length);
  if (!data || (void *)data == tsi_null || data->detached)
    tsi_throw_named("TypeError", "Cannot write texture data from a detached ArrayBuffer");
  if (start > (uint64_t)data->len || length > (uint64_t)data->len - start)
    tsi_throw_dom("OperationError", "Invalid WebGPU writeTexture source range");
  bool max_row = input_layout->hasBytesPerRow && layout.bytesPerRow == WGPU_COPY_STRIDE_UNDEFINED;
  bool max_image = input_layout->hasRowsPerImage && layout.rowsPerImage == WGPU_COPY_STRIDE_UNDEFINED;
  if (max_row || max_image) {
    GpuBlock block;
    GpuLinearCopy linear;
    if (!gpu_copy_block(gpu.TextureGetFormat(copy.texture), copy.aspect, &block) ||
        !gpu_copy_geometry(&copy, &extent, block) ||
        !gpu_linear_copy(&layout, input_layout->hasBytesPerRow, input_layout->hasRowsPerImage,
          length, block, &extent, &linear) || linear.row_bytes >= WGPU_COPY_STRIDE_UNDEFINED ||
        linear.packed_bytes > SIZE_MAX) {
      gpu.DeviceInjectError(queue->parent->handle.device, WGPUErrorType_Validation,
          (WGPUStringView){"Texture upload layout or range is invalid", WGPU_STRLEN});
      return;
    }
    if (!max_row && extent.depthOrArrayLayers <= 1) {
      layout.rowsPerImage = linear.rows;
    } else {
      // Repack before one SDK write so failed validation cannot leave a partial upload.
      size_t bytes = (size_t)linear.packed_bytes;
      char *packed = bytes ? tsi_bump_k(bytes, TS_K_MISC) : NULL;
      uint64_t out = 0;
      if (bytes) {
        const char *source = data->data + start + layout.offset;
        for (uint32_t z = 0; z < extent.depthOrArrayLayers; z++) {
          for (uint32_t y = 0; y < linear.rows; y++) {
            uint64_t at = (uint64_t)z * linear.image_stride + (uint64_t)y * layout.bytesPerRow;
            memcpy(packed + out, source + at, (size_t)linear.row_bytes);
            out += linear.row_bytes;
          }
        }
      }
      layout.offset = 0;
      layout.bytesPerRow = (uint32_t)linear.row_bytes;
      layout.rowsPerImage = linear.rows;
      gpu.QueueWriteTexture(queue->handle.queue, &copy, packed, bytes, &layout, &extent);
      if (packed) tsi_bump_free(packed, bytes);
      return;
    }
  }
  gpu.QueueWriteTexture(queue->handle.queue, &copy, data->data + start, (size_t)length, &layout, &extent);
}

TsGpuValue *ts_gpu_create_encoder(TsGpuValue *device, TsString *label) {
  require_gpu(device, TSI_GPU_DEVICE);
  WGPUCommandEncoderDescriptor descriptor = WGPU_COMMAND_ENCODER_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  WGPUCommandEncoder handle = gpu.DeviceCreateCommandEncoder(device->handle.device, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU command encoder");
  TsGpuValue *value = new_gpu(TSI_GPU_ENCODER, device);
  value->handle.encoder = handle;
  return value;
}

TsGpuValue *ts_gpu_create_shader(TsGpuValue *device, TsString *label, TsString *code) {
  require_gpu(device, TSI_GPU_DEVICE);
  WGPUShaderSourceWGSL source = WGPU_SHADER_SOURCE_WGSL_INIT;
  source.code = gpu_label(code);
  WGPUShaderModuleDescriptor descriptor = WGPU_SHADER_MODULE_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  descriptor.nextInChain = &source.chain;
  WGPUShaderModule handle = gpu.DeviceCreateShaderModule(device->handle.device, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU shader module");
  TsGpuValue *value = new_gpu(TSI_GPU_SHADER, device);
  value->handle.shader = handle;
  return value;
}

TsGpuValue *ts_gpu_create_compute_pipeline(TsGpuValue *device, TsString *label,
    TsGpuValue *shader, TsString *entry, int32_t entry_given,
    TsArray *constant_names, TsArray *constant_values, TsGpuValue *layout) {
  require_gpu(device, TSI_GPU_DEVICE);
  require_gpu(shader, TSI_GPU_SHADER);
  if (constant_names->elem_size != sizeof(TsString *) || constant_names->len < 0 ||
      constant_values->elem_size != sizeof(double) || constant_values->len != constant_names->len ||
      (uint64_t)constant_names->len > SIZE_MAX / sizeof(WGPUConstantEntry))
    tsi_throw_named("TypeError", "Invalid WebGPU pipeline constants");
  for (int64_t i = 0; i < constant_values->len; i++) {
    if (!isfinite(gpu_array_number(constant_values, i)))
      tsi_throw_named("TypeError", "WebGPU pipeline constants must be finite");
  }
  WGPUComputePipelineDescriptor descriptor = WGPU_COMPUTE_PIPELINE_DESCRIPTOR_INIT;
  if (layout && layout != tsi_null) {
    require_gpu(layout, TSI_GPU_PIPELINE_LAYOUT);
    descriptor.layout = layout->handle.pipeline_layout;
  }
  descriptor.label = gpu_label(label);
  descriptor.compute.module = shader->handle.shader;
  if (entry_given) descriptor.compute.entryPoint = gpu_label(entry);
  size_t count = (size_t)constant_names->len;
  WGPUConstantEntry *constants = count ? tsi_xalloc_uninit_k(count * sizeof(*constants), TS_K_MISC) : NULL;
  for (size_t i = 0; i < count; i++) {
    constants[i] = WGPU_CONSTANT_ENTRY_INIT;
    constants[i].key = gpu_label(gpu_array_string(constant_names, (int64_t)i));
    constants[i].value = gpu_array_number(constant_values, (int64_t)i);
  }
  descriptor.compute.constantCount = count;
  descriptor.compute.constants = constants;
  WGPUComputePipeline handle = gpu.DeviceCreateComputePipeline(device->handle.device, &descriptor);
  if (constants) { tsi_stat_release(count * sizeof(*constants)); free(constants); }
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU compute pipeline");
  TsGpuValue *value = new_gpu(TSI_GPU_COMPUTE_PIPELINE, device);
  value->handle.compute_pipeline = handle;
  return value;
}

TsGpuValue *ts_gpu_bind_group_layout(TsGpuValue *pipeline, double index) {
  WGPUBindGroupLayout handle;
  if (pipeline && pipeline != tsi_null && pipeline->kind == TS_OBJ_GPU && pipeline->type == TSI_GPU_RENDER_PIPELINE)
    handle = gpu.RenderPipelineGetBindGroupLayout(pipeline->handle.render_pipeline, gpu_flags(index));
  else {
    require_gpu(pipeline, TSI_GPU_COMPUTE_PIPELINE);
    handle = gpu.ComputePipelineGetBindGroupLayout(pipeline->handle.compute_pipeline, gpu_flags(index));
  }
  if (!handle) tsi_throw_dom("OperationError", "Cannot obtain WebGPU bind group layout");
  TsGpuValue *value = new_gpu(TSI_GPU_BIND_GROUP_LAYOUT, pipeline);
  value->handle.bind_group_layout = handle;
  return value;
}

// Five numbers an entry: the binding, which of the three resources it holds,
// and a buffer's offset, size and whether the size was written.
static WGPUBindGroupEntry gpu_binding(TsArray *resources, TsArray *bindings, int64_t index) {
  TsGpuValue *resource;
  memcpy(&resource, resources->data + (size_t)index * sizeof(resource), sizeof(resource));
  WGPUBindGroupEntry entry = WGPU_BIND_GROUP_ENTRY_INIT;
  entry.binding = gpu_flags(gpu_array_number(bindings, index * 5));
  double kind = gpu_array_number(bindings, index * 5 + 1);
  if (kind == 1) {
    require_gpu(resource, TSI_GPU_TEXTURE_VIEW);
    entry.textureView = resource->handle.texture_view;
    return entry;
  }
  if (kind == 2) {
    require_gpu(resource, TSI_GPU_SAMPLER);
    entry.sampler = resource->handle.sampler;
    return entry;
  }
  if (kind != 0) tsi_throw_named("TypeError", "Invalid WebGPU binding resource");
  require_gpu(resource, TSI_GPU_BUFFER);
  entry.buffer = resource->handle.buffer;
  entry.offset = gpu_integer(gpu_array_number(bindings, index * 5 + 2));
  if (gpu_array_number(bindings, index * 5 + 4) != 0)
    entry.size = gpu_integer(gpu_array_number(bindings, index * 5 + 3));
  return entry;
}

// `createBindGroupLayout`, which is what a program writes instead of taking
// `layout: "auto"`: a layout of its own is what lets one bind group serve two
// pipelines and one pipeline layout serve a whole renderer.
TsGpuValue *ts_gpu_create_bind_group_layout(TsGpuValue *device, TsString *label, TsArray *entries) {
  require_gpu(device, TSI_GPU_DEVICE);
  if (!entries || (void *)entries == tsi_null || entries->len < 0 ||
      entries->elem_size != (int64_t)sizeof(void *) ||
      (uint64_t)entries->len > SIZE_MAX / sizeof(WGPUBindGroupLayoutEntry))
    tsi_throw_named("TypeError", "Invalid WebGPU bind group layout entries");
  size_t count = (size_t)entries->len;
  // Converted before anything is allocated, so a refused enum leaks nothing.
  for (size_t i = 0; i < count; i++) {
    TsRecGPUBindGroupLayoutEntryRaw *source = ts_load_ptr(entries->data + i * sizeof(void *));
    if (!source || (void *)source == tsi_null)
      tsi_throw_named("TypeError", "WebGPU bind group layout entry is required");
    (void)gpu_flags(source->binding);
    (void)gpu_flags(source->visibility);
    switch ((int)source->kind) {
      case 0:
        (void)tsi_gpu_buffer_binding_type(source->bufferType);
        (void)gpu_integer(source->minBindingSize);
        break;
      case 1: (void)tsi_gpu_sampler_binding_type(source->samplerType); break;
      case 2:
        (void)tsi_gpu_texture_sample_type(source->sampleType);
        (void)tsi_gpu_texture_view_dimension(source->viewDimension);
        break;
      case 3:
        (void)tsi_gpu_storage_texture_access(source->access);
        (void)tsi_gpu_texture_format(source->format);
        (void)tsi_gpu_texture_view_dimension(source->viewDimension);
        break;
      case 4:
        tsi_throw_dom("NotSupportedError",
            "A GPUExternalTexture binding needs a browser image source");
      default: tsi_throw_named("TypeError", "Invalid WebGPU binding layout resource");
    }
  }
  WGPUBindGroupLayoutEntry *layout = count
      ? tsi_xalloc_uninit_k(count * sizeof(*layout), TS_K_MISC) : NULL;
  for (size_t i = 0; i < count; i++) {
    TsRecGPUBindGroupLayoutEntryRaw *source = ts_load_ptr(entries->data + i * sizeof(void *));
    WGPUBindGroupLayoutEntry item = WGPU_BIND_GROUP_LAYOUT_ENTRY_INIT;
    item.binding = gpu_flags(source->binding);
    item.visibility = gpu_flags(source->visibility);
    switch ((int)source->kind) {
      case 0:
        item.buffer.type = tsi_gpu_buffer_binding_type(source->bufferType);
        item.buffer.hasDynamicOffset = source->hasDynamicOffset;
        item.buffer.minBindingSize = gpu_integer(source->minBindingSize);
        break;
      case 1: item.sampler.type = tsi_gpu_sampler_binding_type(source->samplerType); break;
      case 2:
        item.texture.sampleType = tsi_gpu_texture_sample_type(source->sampleType);
        item.texture.viewDimension = tsi_gpu_texture_view_dimension(source->viewDimension);
        item.texture.multisampled = source->multisampled;
        break;
      default:
        item.storageTexture.access = tsi_gpu_storage_texture_access(source->access);
        item.storageTexture.format = tsi_gpu_texture_format(source->format);
        item.storageTexture.viewDimension = tsi_gpu_texture_view_dimension(source->viewDimension);
        break;
    }
    layout[i] = item;
  }
  WGPUBindGroupLayoutDescriptor descriptor = WGPU_BIND_GROUP_LAYOUT_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  descriptor.entryCount = count;
  descriptor.entries = layout;
  WGPUBindGroupLayout handle = gpu.DeviceCreateBindGroupLayout(device->handle.device, &descriptor);
  if (layout) { tsi_stat_release(count * sizeof(*layout)); free(layout); }
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU bind group layout");
  TsGpuValue *value = new_gpu(TSI_GPU_BIND_GROUP_LAYOUT, device);
  value->handle.bind_group_layout = handle;
  return value;
}

TsGpuValue *ts_gpu_create_bind_group(TsGpuValue *device, TsString *label,
    TsGpuValue *layout, TsArray *resources, TsArray *bindings) {
  require_gpu(device, TSI_GPU_DEVICE);
  require_gpu(layout, TSI_GPU_BIND_GROUP_LAYOUT);
  if (resources->elem_size != sizeof(TsGpuValue *) || resources->len < 0 ||
      bindings->elem_size != sizeof(double) || bindings->len < 0 ||
      bindings->len % 5 || bindings->len / 5 != resources->len ||
      (uint64_t)resources->len > SIZE_MAX / sizeof(WGPUBindGroupEntry))
    tsi_throw_named("TypeError", "Invalid WebGPU bindings");
  // Convert before allocating: WebIDL failures must not leak descriptor arrays.
  for (int64_t i = 0; i < resources->len; i++) (void)gpu_binding(resources, bindings, i);
  WGPUBindGroupDescriptor descriptor = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  descriptor.layout = layout->handle.bind_group_layout;
  size_t count = (size_t)resources->len;
  WGPUBindGroupEntry *entries = count ? tsi_xalloc_uninit_k(count * sizeof(*entries), TS_K_MISC) : NULL;
  for (size_t i = 0; i < count; i++) entries[i] = gpu_binding(resources, bindings, (int64_t)i);
  descriptor.entryCount = count;
  descriptor.entries = entries;
  WGPUBindGroup handle = gpu.DeviceCreateBindGroup(device->handle.device, &descriptor);
  if (entries) { tsi_stat_release(count * sizeof(*entries)); free(entries); }
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU bind group");
  TsGpuValue *value = new_gpu(TSI_GPU_BIND_GROUP, device);
  value->handle.bind_group = handle;
  return value;
}

TsGpuValue *ts_gpu_begin_compute_pass(TsGpuValue *encoder, TsString *label, TsRecGPUTimestampWritesRaw *timestamps) {
  require_gpu(encoder, TSI_GPU_ENCODER);
  WGPUComputePassDescriptor descriptor = WGPU_COMPUTE_PASS_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  WGPUPassTimestampWrites writes = WGPU_PASS_TIMESTAMP_WRITES_INIT;
  if (timestamps && (void *)timestamps != tsi_null) {
    require_gpu(timestamps->querySet, TSI_GPU_QUERY_SET);
    writes.querySet = timestamps->querySet->handle.query_set;
    if (timestamps->hasBeginning) writes.beginningOfPassWriteIndex = gpu_flags(timestamps->beginningOfPassWriteIndex);
    if (timestamps->hasEnd) writes.endOfPassWriteIndex = gpu_flags(timestamps->endOfPassWriteIndex);
    if ((timestamps->hasBeginning && writes.beginningOfPassWriteIndex == UINT32_MAX)
        || (timestamps->hasEnd && writes.endOfPassWriteIndex == UINT32_MAX))
      gpu.CommandEncoderInjectValidationError(encoder->handle.encoder,
          (WGPUStringView){"Timestamp index is out of range", WGPU_STRLEN});
    descriptor.timestampWrites = &writes;
  }
  WGPUComputePassEncoder handle = gpu.CommandEncoderBeginComputePass(encoder->handle.encoder, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot begin WebGPU compute pass");
  TsGpuValue *value = new_gpu(TSI_GPU_COMPUTE_PASS, encoder);
  value->handle.compute_pass = handle;
  return value;
}

void ts_gpu_compute_pipeline(TsGpuValue *pass, TsGpuValue *pipeline) {
  require_gpu(pass, TSI_GPU_COMPUTE_PASS);
  require_gpu(pipeline, TSI_GPU_COMPUTE_PIPELINE);
  gpu.ComputePassEncoderSetPipeline(pass->handle.compute_pass, pipeline->handle.compute_pipeline);
}

void ts_gpu_compute_group(TsGpuValue *pass, double index, TsGpuValue *group,
    TsArray *offsets, double start, double length, int32_t given) {
  require_gpu(pass, TSI_GPU_COMPUTE_PASS);
  WGPUBindGroup binding = NULL;
  uint32_t slot = gpu_flags(index);
  if (group && group != tsi_null) {
    require_gpu(group, TSI_GPU_BIND_GROUP);
    binding = group->handle.bind_group;
  }
  // The call named no offsets, so there is no array to read a range out of
  // and none to check one against. Nearly every call is this one.
  if (!given) {
    gpu.ComputePassEncoderSetBindGroup(pass->handle.compute_pass, slot, binding, 0, NULL);
    return;
  }
  uint64_t first = gpu_integer(start);
  uint32_t count = gpu_flags(length);
  if (offsets->elem_size != sizeof(uint32_t) || offsets->len < 0)
    tsi_throw_named("TypeError", "Invalid WebGPU dynamic offset array");
  tsi_view_validate(offsets);
  if (first > (uint64_t)offsets->len || count > (uint64_t)offsets->len - first ||
      (uint64_t)count > SIZE_MAX / sizeof(uint32_t))
    tsi_throw_named("RangeError", "WebGPU dynamic offset range is out of bounds");
  size_t bytes = (size_t)count * sizeof(uint32_t);
  uint32_t inline_values[GPU_INLINE_OFFSETS];
  bool heap = count > GPU_INLINE_OFFSETS;
  uint32_t *values = count ? (heap ? tsi_xalloc_uninit_k(bytes, TS_K_MISC) : inline_values) : NULL;
  if (count) memcpy(values, offsets->data + (size_t)first * sizeof(uint32_t), bytes);
  gpu.ComputePassEncoderSetBindGroup(pass->handle.compute_pass, slot, binding, count, values);
  if (heap && values) { tsi_stat_release(bytes); free(values); }
}

void ts_gpu_set_bind_group(TsGpuValue *encoder, double index, TsGpuValue *group, TsArray *offsets, double start, double length, int32_t given) {
  if (encoder && encoder != tsi_null && encoder->kind == TS_OBJ_GPU && encoder->type == TSI_GPU_COMPUTE_PASS)
    ts_gpu_compute_group(encoder, index, group, offsets, start, length, given);
  else ts_gpu_render_set_group(encoder, index, group, offsets, start, length, given);
}

/// `setBindGroup` handed a `number[]`, converted here.
///
/// The standard's sequence overload is `sequence<GPUBufferDynamicOffset>`,
/// each entry `[EnforceRange] unsigned long`. Converting them in TypeScript
/// was a loop of range checks writing into a `Uint32Array` and then this
/// call reading them back out; `benchmarks/webgpu/animometer.ts` makes
/// twenty thousand of these a frame. Each double goes through the same
/// check `gpu_flags` makes for every other `unsigned long`, straight into
/// the words Dawn reads.
void ts_gpu_set_bind_group_numbers(TsGpuValue *encoder, double index, TsGpuValue *group,
    TsArray *numbers, double start, double length) {
  if (!numbers || (void *)numbers == tsi_null || numbers->elem_size != (int64_t)sizeof(double)
      || numbers->len < 0)
    tsi_throw_named("TypeError", "Invalid WebGPU dynamic offset list");
  uint64_t first = gpu_integer(start);
  uint32_t count = gpu_flags(length);
  if (first > (uint64_t)numbers->len || count > (uint64_t)numbers->len - first)
    tsi_throw_named("RangeError", "WebGPU dynamic offset range is out of bounds");
  uint32_t inline_values[GPU_INLINE_OFFSETS];
  size_t bytes = (size_t)count * sizeof(uint32_t);
  bool heap = count > GPU_INLINE_OFFSETS;
  uint32_t *values = heap ? tsi_xalloc_uninit_k(bytes, TS_K_MISC) : inline_values;
  for (uint32_t i = 0; i < count; i++) {
    double value;
    memcpy(&value, numbers->data + (size_t)(first + i) * sizeof(double), sizeof value);
    if (!(value > -1.0 && value < 0x1p32)) {
      if (heap) { tsi_stat_release(bytes); free(values); }
      tsi_throw_named("TypeError", "A WebGPU dynamic offset is outside the unsigned 32-bit range");
    }
    values[i] = (uint32_t)value;
  }
  uint32_t slot = gpu_flags(index);
  WGPUBindGroup binding = NULL;
  if (group && group != tsi_null) {
    require_gpu(group, TSI_GPU_BIND_GROUP);
    binding = group->handle.bind_group;
  }
  if (!encoder || encoder == tsi_null || encoder->kind != TS_OBJ_GPU) {
    if (heap) { tsi_stat_release(bytes); free(values); }
    tsi_throw_named("TypeError", "Expected a WebGPU pass or bundle encoder");
  }
  switch (encoder->type) {
    case TSI_GPU_COMPUTE_PASS:
      gpu.ComputePassEncoderSetBindGroup(encoder->handle.compute_pass, slot, binding, count, values);
      break;
    case TSI_GPU_RENDER_PASS:
      gpu.RenderPassEncoderSetBindGroup(encoder->handle.render_pass, slot, binding, count, values);
      break;
    case TSI_GPU_BUNDLE_ENCODER:
      gpu.RenderBundleEncoderSetBindGroup(encoder->handle.bundle_encoder, slot, binding, count, values);
      break;
    default:
      if (heap) { tsi_stat_release(bytes); free(values); }
      tsi_throw_named("TypeError", "Expected a WebGPU pass or bundle encoder");
  }
  if (heap) { tsi_stat_release(bytes); free(values); }
}

/// The three native handles Skia's Graphite backend is built from. Reading
/// them here rather than letting `runtime/canvas.c` see this struct is what
/// keeps the layout of a `TsGpuValue` one file's business.
/// A device now, for a caller the standard makes synchronous.
///
/// `new OffscreenCanvas(w, h).getContext("2d")` answers a context on the
/// spot and has to draw on something, so this is the ordinary adapter and
/// device requests with the instance pumped until each has landed, the way
/// `getImageData` waits on a read. Nothing about the device differs from one
/// a program asked for: it is lost, labelled and released the same way.
TsGpuValue *tsi_gpu_device_blocking(const char *label) {
  TsGpuValue *instance = ts_gpu_instance();
  TsString *empty = gpu_string((WGPUStringView){"", 0});
  TsString *core = gpu_string((WGPUStringView){"core", WGPU_STRLEN});
  TsPromise *asked = ts_gpu_request_adapter(instance, empty, 0, core, &ts_elem_gpu);
  ts_str_drop(core);
  while (!ts_promise_settled(asked)) gpu.InstanceProcessEvents(instance->handle.instance);
  TsGpuValue *adapter = tsi_promise_state(asked) == 1
      ? (TsGpuValue *)(uintptr_t)ts_promise_take_value(asked) : NULL;
  ts_promise_drop(asked);
  if (!adapter || (void *)adapter == tsi_null) {
    ts_str_drop(empty);
    ts_gpu_drop(instance);
    tsi_throw_dom("NotSupportedError", "No WebGPU adapter, and a canvas draws through one");
  }
  TsArray *names = ts_array_new(sizeof(TsString *), 0, &ts_elem_str);
  TsArray *features = ts_array_new(sizeof(TsString *), 0, &ts_elem_str);
  TsArray *values = ts_array_new(sizeof(double), 0, NULL);
  TsString *name = gpu_string((WGPUStringView){label, WGPU_STRLEN});
  TsPromise *made = ts_gpu_request_device(adapter, name, features, names, values, empty);
  ts_str_drop(name);
  ts_array_drop(names);
  ts_array_drop(features);
  ts_array_drop(values);
  ts_str_drop(empty);
  while (!ts_promise_settled(made)) gpu.InstanceProcessEvents(instance->handle.instance);
  TsGpuValue *device = tsi_promise_state(made) == 1
      ? (TsGpuValue *)(uintptr_t)ts_promise_take_value(made) : NULL;
  ts_promise_drop(made);
  ts_gpu_drop(adapter);
  ts_gpu_drop(instance);
  if (!device) tsi_throw_dom("OperationError", "WebGPU could not make a device for a canvas");
  return device;
}

/// The device a texture belongs to, counted. A swapchain's texture answers
/// the device its surface was configured with.
TsGpuValue *tsi_gpu_texture_device(TsGpuValue *texture) {
  require_gpu(texture, TSI_GPU_TEXTURE);
  TsGpuValue *device = gpu_device(texture);
  if (device->destroyed) tsi_throw_dom("InvalidStateError", "The WebGPU device is destroyed");
  ts_gpu_dup(device);
  return device;
}

/// A validation error raised on the device a value belongs to, which is how
/// a check the standard makes on the device timeline reports rather than
/// throws: it reaches an error scope or the uncaptured-error handler.
void ts_gpu_inject_validation_error(TsGpuValue *value, TsString *message) {
  if (!value || value == tsi_null || value->kind != TS_OBJ_GPU)
    tsi_throw_named("TypeError", "Invalid WebGPU receiver");
  gpu.DeviceInjectError(gpu_device(value)->handle.device, WGPUErrorType_Validation,
      (WGPUStringView){tsi_bytes(message), (size_t)message->len});
}

/// What a value was made from, counted: a device's is its adapter.
TsGpuValue *tsi_gpu_parent(TsGpuValue *value) {
  if (!value || value == tsi_null || value->kind != TS_OBJ_GPU || !value->parent)
    tsi_throw_named("TypeError", "This WebGPU value has no parent");
  ts_gpu_dup(value->parent);
  return value->parent;
}

void tsi_gpu_device_parts(TsGpuValue *device, void **instance, void **handle, void **queue) {
  require_gpu(device, TSI_GPU_DEVICE);
  if (device->destroyed) tsi_throw_dom("InvalidStateError", "The WebGPU device is destroyed");
  *instance = device->instance ? device->instance->handle.instance : NULL;
  *handle = device->handle.device;
  // The queue Dawn answers is the device's own and is not a new one, so it
  // is released again here: Skia keeps its own reference.
  WGPUQueue owned = gpu.DeviceGetQueue(device->handle.device);
  *queue = owned;
  if (owned) gpu.QueueRelease(owned);
}

void *tsi_gpu_texture_handle(TsGpuValue *texture) {
  require_gpu(texture, TSI_GPU_TEXTURE);
  return texture->handle.texture;
}

void ts_gpu_dispatch(TsGpuValue *pass, double x, double y, double z) {
  require_gpu(pass, TSI_GPU_COMPUTE_PASS);
  uint32_t nx = gpu_flags(x), ny = gpu_flags(y), nz = gpu_flags(z);
  gpu.ComputePassEncoderDispatchWorkgroups(pass->handle.compute_pass, nx, ny, nz);
}

void ts_gpu_dispatch_indirect(TsGpuValue *pass, TsGpuValue *buffer, double offset) {
  require_gpu(pass, TSI_GPU_COMPUTE_PASS);
  require_gpu(buffer, TSI_GPU_BUFFER);
  gpu.ComputePassEncoderDispatchWorkgroupsIndirect(pass->handle.compute_pass,
      buffer->handle.buffer, gpu_integer(offset));
}

void ts_gpu_compute_end(TsGpuValue *pass) {
  require_gpu(pass, TSI_GPU_COMPUTE_PASS);
  gpu.ComputePassEncoderEnd(pass->handle.compute_pass);
}

void ts_gpu_copy_buffer(TsGpuValue *encoder, TsGpuValue *source, double source_offset,
    TsGpuValue *destination, double destination_offset, double size) {
  require_gpu(encoder, TSI_GPU_ENCODER);
  require_gpu(source, TSI_GPU_BUFFER);
  require_gpu(destination, TSI_GPU_BUFFER);
  uint64_t from = gpu_integer(source_offset);
  uint64_t to = gpu_integer(destination_offset);
  uint64_t length = gpu_integer(size);
  gpu.CommandEncoderCopyBufferToBuffer(encoder->handle.encoder, source->handle.buffer,
      from, destination->handle.buffer, to, length);
}

TsGpuValue *ts_gpu_finish(TsGpuValue *encoder, TsString *label) {
  require_gpu(encoder, TSI_GPU_ENCODER);
  WGPUCommandBufferDescriptor descriptor = WGPU_COMMAND_BUFFER_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  WGPUCommandBuffer handle = gpu.CommandEncoderFinish(encoder->handle.encoder, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot finish WebGPU command encoder");
  TsGpuValue *value = new_gpu(TSI_GPU_COMMANDS, encoder->parent);
  value->handle.commands = handle;
  return value;
}

void ts_gpu_submit(TsGpuValue *queue, TsArray *commands) {
  require_gpu(queue, TSI_GPU_QUEUE);
  if (commands->elem_size != sizeof(TsGpuValue *) || commands->len < 0 ||
      (uint64_t)commands->len > SIZE_MAX / sizeof(WGPUCommandBuffer))
    tsi_throw_named("TypeError", "Invalid WebGPU command buffer array");
  for (int64_t i = 0; i < commands->len; i++) {
    TsGpuValue *value;
    memcpy(&value, commands->data + (size_t)i * sizeof(value), sizeof(value));
    require_gpu(value, TSI_GPU_COMMANDS);
  }
  size_t n = (size_t)commands->len;
  WGPUCommandBuffer *handles = n ? tsi_xalloc_uninit_k(n * sizeof(*handles), TS_K_MISC) : NULL;
  for (size_t i = 0; i < n; i++) {
    TsGpuValue *value;
    memcpy(&value, commands->data + i * sizeof(value), sizeof(value));
    handles[i] = value->handle.commands;
  }
  gpu.QueueSubmit(queue->handle.queue, n, handles);
  if (handles) { tsi_stat_release(n * sizeof(*handles)); free(handles); }
}

static void work_ready(WGPUQueueWorkDoneStatus status, WGPUStringView message,
    void *context, void *unused) {
  (void)unused;
  GpuPending *pending = context;
  if (status == WGPUQueueWorkDoneStatus_Success) tsi_promise_settle_void(pending->promise);
  else reject_gpu(pending->promise, "OperationError", message);
  finish_pending(pending);
}

TsPromise *ts_gpu_work_done(TsGpuValue *queue) {
  require_gpu(queue, TSI_GPU_QUEUE);
  TsPromise *promise = tsi_promise_for_void();
  WGPUQueueWorkDoneCallbackInfo callback = WGPU_QUEUE_WORK_DONE_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = work_ready;
  callback.userdata1 = pending_gpu(queue, promise);
  gpu.QueueOnSubmittedWorkDone(queue->handle.queue, callback);
  return promise;
}

void ts_gpu_push_error_scope(TsGpuValue *device, TsString *filter) {
  require_gpu(device, TSI_GPU_DEVICE);
  WGPUErrorFilter kind;
  if (gpu_text_is(filter, "validation")) kind = WGPUErrorFilter_Validation;
  else if (gpu_text_is(filter, "out-of-memory")) kind = WGPUErrorFilter_OutOfMemory;
  else if (gpu_text_is(filter, "internal")) kind = WGPUErrorFilter_Internal;
  else tsi_throw_named("TypeError", "Invalid WebGPU error filter");
  gpu.DevicePushErrorScope(device->handle.device, kind);
}

static void scope_ready(WGPUPopErrorScopeStatus status, WGPUErrorType type,
    WGPUStringView message, void *context, void *unused) {
  (void)unused;
  GpuPending *pending = context;
  if (status != WGPUPopErrorScopeStatus_Success) reject_gpu(pending->promise, "OperationError", message);
  else if (type == WGPUErrorType_NoError) tsi_promise_settle_ptr(pending->promise, tsi_null);
  else if (type == WGPUErrorType_Validation || type == WGPUErrorType_OutOfMemory || type == WGPUErrorType_Internal) {
    TsRecGPUErrorResult *record = ts_alloc(sizeof(*record));
    record->kind = type == WGPUErrorType_Validation ? 1 : type == WGPUErrorType_OutOfMemory ? 2 : 3;
    record->message = gpu_string(message);
    tsi_promise_settle_ptr(pending->promise, record);
  } else reject_gpu(pending->promise, "OperationError", message);
  finish_pending(pending);
}

TsPromise *ts_gpu_pop_error_scope(TsGpuValue *device, const TsElemOps *ops) {
  require_gpu(device, TSI_GPU_DEVICE);
  TsPromise *promise = ts_promise_new_of(ops);
  WGPUPopErrorScopeCallbackInfo callback = WGPU_POP_ERROR_SCOPE_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = scope_ready;
  callback.userdata1 = pending_gpu(device, promise);
  gpu.DevicePopErrorScope(device->handle.device, callback);
  return promise;
}

#include "webgpu_render.inc"
#include "webgpu_shader.inc"
#include "webgpu_info.inc"
#include "webgpu_surface.inc"

#endif
