#include "collections.h"

typedef struct {
  GpuPending *request;
  const TsElemOps *message_ops;
} GpuShaderInfoPending;

static const WGPUDawnCompilationMessageUtf16 *gpu_message_utf16(const WGPUCompilationMessage *message) {
  const WGPUDawnCompilationMessageUtf16 *result = NULL;
  for (const WGPUChainedStruct *chain = message->nextInChain; chain; chain = chain->next) {
    if (chain->sType != WGPUSType_DawnCompilationMessageUtf16) continue;
    if (result) return NULL;
    result = (const WGPUDawnCompilationMessageUtf16 *)chain;
  }
  return result;
}

static const char *gpu_message_type(WGPUCompilationMessageType type) {
  switch (type) {
    case WGPUCompilationMessageType_Error: return "error";
    case WGPUCompilationMessageType_Warning: return "warning";
    case WGPUCompilationMessageType_Info: return "info";
    default: return NULL;
  }
}

static void gpu_shader_info_ready(WGPUCompilationInfoRequestStatus status,
    const WGPUCompilationInfo *info, void *context, void *unused) {
  (void)unused;
  GpuShaderInfoPending *pending = context;
  GpuPending *request = pending->request;
  const char *failure = NULL;
  if (status != WGPUCompilationInfoRequestStatus_Success || !info)
    failure = "Cannot read WebGPU compilation information";
  else if (info->messageCount > INT64_MAX || info->messageCount > SIZE_MAX / TS_PTR ||
           (info->messageCount && !info->messages))
    failure = "Invalid WebGPU compilation information";
  else {
    for (size_t i = 0; i < info->messageCount; i++) {
      if (!gpu_message_utf16(&info->messages[i]) || !gpu_message_type(info->messages[i].type)) {
        failure = "WebGPU compilation information lacks valid UTF-16 diagnostics";
        break;
      }
    }
  }
  if (failure) {
    reject_gpu(request->promise, "OperationError", (WGPUStringView){failure, WGPU_STRLEN});
  } else {
    TsArray *messages = ts_array_new(TS_PTR, (int64_t)info->messageCount, pending->message_ops);
    for (size_t i = 0; i < info->messageCount; i++) {
      const WGPUCompilationMessage *source = &info->messages[i];
      const WGPUDawnCompilationMessageUtf16 *utf16 = gpu_message_utf16(source);
      TsRecGPUCompilationMessageRaw *message = ts_alloc(sizeof(*message));
      *message = (TsRecGPUCompilationMessageRaw){
        .length = (double)utf16->length, .lineNum = (double)source->lineNum,
        .linePos = (double)utf16->linePos, .message = gpu_string(source->message),
        .offset = (double)utf16->offset, .type = ts_str_new_lit(gpu_message_type(source->type)),
      };
      ts_store_ptr(messages->data + i * TS_PTR, message);
    }
    tsi_promise_settle_array(request->promise, messages);
  }
  tsi_bump_free(pending, sizeof(*pending));
  tsi_gpu_finish_pending(request);
}

TsPromise *ts_gpu_shader_info(TsGpuValue *shader, const TsElemOps *message_ops) {
  tsi_gpu_require(shader, TSI_GPU_SHADER);
  TsPromise *promise = tsi_promise_for_array();
  GpuShaderInfoPending *pending = tsi_bump_k(sizeof(*pending), TS_K_MISC);
  *pending = (GpuShaderInfoPending){tsi_gpu_pending(shader, promise), message_ops};
  WGPUCompilationInfoCallbackInfo callback = WGPU_COMPILATION_INFO_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = gpu_shader_info_ready;
  callback.userdata1 = pending;
  tsi_gpu.ShaderModuleGetCompilationInfo(shader->handle.shader, callback);
  return promise;
}

static void gpu_pipeline_complete(GpuPending *pending, WGPUCreatePipelineAsyncStatus status,
    TsGpuValue *pipeline, WGPUStringView message) {
  if ((status == WGPUCreatePipelineAsyncStatus_Success && !pipeline) ||
      (status != WGPUCreatePipelineAsyncStatus_Success &&
       status != WGPUCreatePipelineAsyncStatus_ValidationError &&
       status != WGPUCreatePipelineAsyncStatus_InternalError)) {
    reject_gpu(pending->promise, "OperationError", message);
  } else {
    TsRecGPUPipelineResultRaw *result = ts_alloc(sizeof(*result));
    const char *reason = status == WGPUCreatePipelineAsyncStatus_ValidationError ? "validation"
                       : status == WGPUCreatePipelineAsyncStatus_InternalError ? "internal" : "";
    *result = (TsRecGPUPipelineResultRaw){
      .errorMessage = pipeline ? ts_str_new_lit("") : gpu_string(message),
      .errorReason = ts_str_new_lit(reason), .pipeline = pipeline,
      .present = GPU_PIPELINE_RESULT_PRESENT(pipeline),
    };
    tsi_promise_settle_ptr(pending->promise, result);
  }
  tsi_gpu_finish_pending(pending);
}

static void gpu_render_pipeline_ready(WGPUCreatePipelineAsyncStatus status,
    WGPURenderPipeline handle, WGPUStringView message, void *context, void *unused) {
  (void)unused;
  GpuPending *pending = context;
  TsGpuValue *value = NULL;
  if (status == WGPUCreatePipelineAsyncStatus_Success && handle) {
    value = tsi_gpu_new(TSI_GPU_RENDER_PIPELINE, pending->owner);
    value->handle.render_pipeline = handle;
  } else if (handle) tsi_gpu.RenderPipelineRelease(handle);
  gpu_pipeline_complete(pending, status, value, message);
}

TsPromise *ts_gpu_render_pipeline_async(TsGpuValue *device,
    TsRecGPURenderPipelineDescriptorRaw *input, const TsElemOps *result_ops) {
  tsi_gpu_require(device, TSI_GPU_DEVICE);
  GpuRenderArena arena = {0};
  (void)gpu_render_descriptor(&arena, input);
  gpu_render_reserve(&arena);
  WGPURenderPipelineDescriptor descriptor = gpu_render_descriptor(&arena, input);
  TsPromise *promise = ts_promise_new_of(result_ops);
  WGPUCreateRenderPipelineAsyncCallbackInfo callback = WGPU_CREATE_RENDER_PIPELINE_ASYNC_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = gpu_render_pipeline_ready;
  callback.userdata1 = tsi_gpu_pending(device, promise);
  tsi_gpu.DeviceCreateRenderPipelineAsync(device->handle.device, &descriptor, callback);
  tsi_bump_free(arena.data, arena.capacity);
  return promise;
}

static WGPUComputePipelineDescriptor gpu_compute_descriptor(GpuRenderArena *arena,
    TsRecGPUComputePipelineDescriptorRaw *input) {
  if (!gpu_present(input)) tsi_throw_named("TypeError", "WebGPU compute pipeline descriptor is required");
  tsi_gpu_require(input->module, TSI_GPU_SHADER);
  WGPUComputePipelineDescriptor descriptor = WGPU_COMPUTE_PIPELINE_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(input->label);
  if (gpu_present(input->layout)) {
    tsi_gpu_require(input->layout, TSI_GPU_PIPELINE_LAYOUT);
    descriptor.layout = input->layout->handle.pipeline_layout;
  }
  descriptor.compute.module = input->module->handle.shader;
  if (input->hasEntryPoint) descriptor.compute.entryPoint = gpu_label(input->entryPoint);
  descriptor.compute.constants = gpu_render_constants(arena,
      input->constantNames, input->constantValues, &descriptor.compute.constantCount);
  return descriptor;
}

static void gpu_compute_pipeline_ready(WGPUCreatePipelineAsyncStatus status,
    WGPUComputePipeline handle, WGPUStringView message, void *context, void *unused) {
  (void)unused;
  GpuPending *pending = context;
  TsGpuValue *value = NULL;
  if (status == WGPUCreatePipelineAsyncStatus_Success && handle) {
    value = tsi_gpu_new(TSI_GPU_COMPUTE_PIPELINE, pending->owner);
    value->handle.compute_pipeline = handle;
  } else if (handle) tsi_gpu.ComputePipelineRelease(handle);
  gpu_pipeline_complete(pending, status, value, message);
}

TsPromise *ts_gpu_compute_pipeline_async(TsGpuValue *device,
    TsRecGPUComputePipelineDescriptorRaw *input, const TsElemOps *result_ops) {
  tsi_gpu_require(device, TSI_GPU_DEVICE);
  GpuRenderArena arena = {0};
  (void)gpu_compute_descriptor(&arena, input);
  gpu_render_reserve(&arena);
  WGPUComputePipelineDescriptor descriptor = gpu_compute_descriptor(&arena, input);
  TsPromise *promise = ts_promise_new_of(result_ops);
  WGPUCreateComputePipelineAsyncCallbackInfo callback = WGPU_CREATE_COMPUTE_PIPELINE_ASYNC_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = gpu_compute_pipeline_ready;
  callback.userdata1 = tsi_gpu_pending(device, promise);
  tsi_gpu.DeviceCreateComputePipelineAsync(device->handle.device, &descriptor, callback);
  tsi_bump_free(arena.data, arena.capacity);
  return promise;
}
