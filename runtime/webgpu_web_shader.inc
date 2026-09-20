#include "collections.h"

typedef struct {
  TsPromise *input;
  TsPromise *output;
  TsGpuValue *parent;
  const TsElemOps *message_ops;
  TsiGpuKind result_kind;
} GpuInfoPending;

static void gpu_shader_messages(GpuInfoPending *pending, TsJsValue *info) {
  int32_t error = 0;
  double count = tsi_web_gpu_shader_message_count(tsi_js_idx(info), &error);
  if (error) {
    tsi_promise_reject_owned(pending->output, tsi_js_error(error));
    return;
  }
  if (!isfinite(count) || count < 0 || trunc(count) != count || count > (double)(SIZE_MAX / TS_PTR)) {
    tsi_promise_reject_owned(pending->output, tsi_error_named("RangeError", "too many GPU compilation messages"));
    return;
  }
  TsArray *messages = ts_array_new(TS_PTR, (int64_t)count, pending->message_ops);
  messages->len = 0;
  for (int64_t i = 0; i < (int64_t)count; i++) {
    double numbers[4] = {0};
    int32_t length = tsi_web_gpu_shader_message(tsi_js_idx(info), (double)i, numbers, &error);
    if (error) {
      void *failure = tsi_js_error(error);
      ts_array_drop(messages);
      tsi_promise_reject_owned(pending->output, failure);
      return;
    }
    TsArray *strings = tsi_js_str_array(length);
    if (strings->len != 2) {
      ts_array_drop(strings);
      ts_array_drop(messages);
      tsi_promise_reject_owned(pending->output, tsi_error_named("TypeError", "invalid GPU compilation message packet"));
      return;
    }
    TsString *message = ts_load_ptr(strings->data);
    TsString *type = ts_load_ptr(strings->data + TS_PTR);
    ts_str_dup(message);
    ts_str_dup(type);
    TsRecGPUCompilationMessageRaw *item = ts_alloc((int64_t)sizeof(*item));
    *item = (TsRecGPUCompilationMessageRaw){.length = numbers[0], .lineNum = numbers[1],
        .linePos = numbers[2], .message = message, .offset = numbers[3], .type = type};
    ts_store_ptr(ts_array_push_slot(messages), item);
    ts_array_drop(strings);
  }
  tsi_promise_settle_array(pending->output, messages);
}

static void gpu_pipeline_result(GpuInfoPending *pending, TsJsValue *object) {
  int32_t error = 0, handle = 0;
  int32_t length = tsi_web_gpu_pipeline_result(tsi_js_idx(object), &handle, &error);
  if (error) {
    void *failure = tsi_js_error(error);
    if (handle) tsi_web_js_drop(handle);
    tsi_promise_reject_owned(pending->output, failure);
    return;
  }
  TsArray *strings = tsi_js_str_array(length);
  if (strings->len != 2) {
    ts_array_drop(strings);
    if (handle) tsi_web_js_drop(handle);
    tsi_promise_reject_owned(pending->output, tsi_error_named("TypeError", "invalid GPU pipeline result packet"));
    return;
  }
  TsString *message = ts_load_ptr(strings->data);
  TsString *reason = ts_load_ptr(strings->data + TS_PTR);
  ts_str_dup(message);
  ts_str_dup(reason);
  TsRecGPUPipelineResultRaw *result = ts_alloc((int64_t)sizeof(*result));
  TsGpuValue *pipeline = handle ? gpu_wrap(tsi_js_wrap(handle), pending->result_kind, pending->parent) : NULL;
  *result = (TsRecGPUPipelineResultRaw){.errorMessage = message, .errorReason = reason,
      .pipeline = pipeline, .present = GPU_PIPELINE_RESULT_PRESENT(pipeline)};
  ts_array_drop(strings);
  tsi_promise_settle_ptr(pending->output, result);
}

static void gpu_info_done(void *context) {
  GpuInfoPending *pending = context;
  if (tsi_promise_state(pending->input) == 2) {
    tsi_promise_reject_owned(pending->output, ts_promise_take_error(pending->input));
    return;
  }
  uint64_t bits = ts_promise_take_value(pending->input);
  TsJsValue *object = NULL;
  memcpy(&object, &bits, sizeof(object));
  if (pending->result_kind != TSI_GPU_SHADER) gpu_pipeline_result(pending, object);
  else gpu_shader_messages(pending, object);
  ts_js_drop(object);
}

static void gpu_info_drop(void *context) {
  GpuInfoPending *pending = context;
  ts_promise_drop(pending->input);
  ts_promise_drop(pending->output);
  ts_gpu_drop(pending->parent);
  tsi_bump_free(pending, sizeof(*pending));
}

static TsPromise *gpu_info_promise(int32_t id, TsGpuValue *parent, const TsElemOps *ops, TsiGpuKind result_kind) {
  bool pipeline = result_kind != TSI_GPU_SHADER;
  TsPromise *input = tsi_js_promise(id, TS_JSP_OBJ);
  TsPromise *output = pipeline ? tsi_promise_for(ops) : tsi_promise_for_array();
  GpuInfoPending *pending = tsi_bump_k(sizeof(*pending), TS_K_MISC);
  *pending = (GpuInfoPending){.input = input, .output = output, .parent = parent,
      .message_ops = pipeline ? NULL : ops, .result_kind = result_kind};
  ts_promise_dup(output);
  ts_gpu_dup(parent);
  tsi_promise_handled(input);
  tsi_promise_continue(input, gpu_info_done, pending, gpu_info_drop);
  return output;
}

TsPromise *ts_gpu_shader_info(TsGpuValue *shader, const TsElemOps *message_ops) {
  int32_t error = 0;
  int32_t promise = tsi_web_gpu_shader_info(gpu_handle(shader, TSI_GPU_SHADER), &error);
  tsi_js_check(error);
  return gpu_info_promise(promise, shader, message_ops, TSI_GPU_SHADER);
}

TsPromise *ts_gpu_render_pipeline_async(TsGpuValue *device,
    TsRecGPURenderPipelineDescriptorRaw *descriptor, const TsElemOps *result_ops) {
  int32_t parent = gpu_handle(device, TSI_GPU_DEVICE);
  if (!gpu_present(descriptor)) tsi_throw_named("TypeError", "GPU render pipeline descriptor is required");
  GpuDescriptorArena arena = {0};
  int32_t object = gpu_descriptor_render_pipeline(&arena, descriptor);
  int32_t error = 0;
  int32_t promise = arena.error ? 0 : tsi_web_gpu_render_pipeline_async(parent, object, &error);
  gpu_descriptor_finish(&arena, error);
  return gpu_info_promise(promise, device, result_ops, TSI_GPU_RENDER_PIPELINE);
}

TsPromise *ts_gpu_compute_pipeline_async(TsGpuValue *device,
    TsRecGPUComputePipelineDescriptorRaw *descriptor, const TsElemOps *result_ops) {
  int32_t parent = gpu_handle(device, TSI_GPU_DEVICE);
  if (!gpu_present(descriptor)) tsi_throw_named("TypeError", "GPU compute pipeline descriptor is required");
  GpuDescriptorArena arena = {0};
  int32_t object = gpu_descriptor_new(&arena, false);
  gpu_descriptor_text(&arena, object, "label", descriptor->label);
  if (gpu_present(descriptor->layout)) {
    gpu_descriptor_object(&arena, object, "layout", gpu_descriptor_gpu(&arena, descriptor->layout, TSI_GPU_PIPELINE_LAYOUT));
  } else if (!arena.error) {
    int32_t error = 0;
    tsi_web_gpu_descriptor_text(object, "layout", 6, "auto", 4, &error);
    gpu_descriptor_error(&arena, error);
  }
  int32_t compute = gpu_descriptor_new(&arena, false);
  gpu_descriptor_object(&arena, compute, "module", gpu_descriptor_gpu(&arena, descriptor->module, TSI_GPU_SHADER));
  if (descriptor->hasEntryPoint) gpu_descriptor_text(&arena, compute, "entryPoint", descriptor->entryPoint);
  gpu_descriptor_object(&arena, compute, "constants", gpu_descriptor_constants(&arena, descriptor->constantNames, descriptor->constantValues));
  gpu_descriptor_object(&arena, object, "compute", compute);
  int32_t error = 0;
  int32_t promise = arena.error ? 0 : tsi_web_gpu_compute_pipeline_async(parent, object, &error);
  gpu_descriptor_finish(&arena, error);
  return gpu_info_promise(promise, device, result_ops, TSI_GPU_COMPUTE_PIPELINE);
}

typedef struct {
  TsPromise *input;
  TsPromise *output;
  TsGpuValue *device;
} GpuLostPending;

static void gpu_lost_done(void *context) {
  GpuLostPending *pending = context;
  if (tsi_promise_state(pending->input) == 2) {
    // The page rejects nothing here, but a bridge that did would leave the
    // promise pending rather than answering a loss that did not happen.
    tsi_promise_reject_owned(pending->output, ts_promise_take_error(pending->input));
    return;
  }
  uint64_t bits = ts_promise_take_value(pending->input);
  TsJsValue *info = NULL;
  memcpy(&info, &bits, sizeof(info));
  int32_t error = 0;
  int32_t length = tsi_web_gpu_device_lost_info(tsi_js_idx(info), &error);
  if (error) {
    void *failure = tsi_js_error(error);
    ts_js_drop(info);
    tsi_promise_reject_owned(pending->output, failure);
    return;
  }
  TsArray *strings = tsi_js_str_array(length);
  if (strings->len != 2) {
    ts_array_drop(strings);
    ts_js_drop(info);
    tsi_promise_reject_owned(pending->output, tsi_error_named("TypeError", "invalid GPU device loss packet"));
    return;
  }
  TsString *reason = ts_load_ptr(strings->data);
  TsString *message = ts_load_ptr(strings->data + TS_PTR);
  ts_str_dup(reason);
  ts_str_dup(message);
  TsRecGPUDeviceLostRaw *record = ts_alloc((int64_t)sizeof(*record));
  *record = (TsRecGPUDeviceLostRaw){.message = message, .reason = reason};
  ts_array_drop(strings);
  ts_js_drop(info);
  tsi_promise_settle_ptr(pending->output, record);
}

static void gpu_lost_drop(void *context) {
  GpuLostPending *pending = context;
  ts_promise_drop(pending->input);
  ts_promise_drop(pending->output);
  ts_gpu_drop(pending->device);
  tsi_bump_free(pending, sizeof(*pending));
}

TsPromise *ts_gpu_device_lost(TsGpuValue *device, const TsElemOps *ops) {
  int32_t error = 0;
  int32_t promise = tsi_web_gpu_device_lost(gpu_handle(device, TSI_GPU_DEVICE), &error);
  tsi_js_check(error);
  TsPromise *input = tsi_js_promise(promise, TS_JSP_OBJ);
  TsPromise *output = tsi_promise_for(ops);
  GpuLostPending *pending = tsi_bump_k(sizeof(*pending), TS_K_MISC);
  *pending = (GpuLostPending){.input = input, .output = output, .device = device};
  ts_promise_dup(output);
  ts_gpu_dup(device);
  tsi_promise_handled(input);
  tsi_promise_continue(input, gpu_lost_done, pending, gpu_lost_drop);
  return output;
}

static int32_t gpu_capability_handle(TsGpuValue *value) {
  if (!gpu_present(value) || value->kind != TS_OBJ_GPU
      || (value->type != TSI_GPU_ADAPTER && value->type != TSI_GPU_DEVICE))
    tsi_throw_named("TypeError", "GPU features and limits require an adapter or device");
  return tsi_js_idx(value->object);
}

TsArray *ts_gpu_features(TsGpuValue *value) {
  int32_t error = 0;
  int32_t length = tsi_web_gpu_feature_names(gpu_capability_handle(value), 0, &error);
  tsi_js_check(error);
  return tsi_js_str_array(length);
}

double ts_gpu_limit(TsGpuValue *value, TsString *name) {
  int32_t error = 0;
  double limit = tsi_web_gpu_limit(gpu_capability_handle(value), tsi_bytes(name), (int32_t)name->len, &error);
  tsi_js_check(error);
  return limit;
}

double ts_gpu_adapter_number(TsGpuValue *adapter, double field) {
  if (field < 0 || field > 1 || trunc(field) != field)
    tsi_throw_named("RangeError", "invalid GPU adapter numeric field");
  int32_t error = 0;
  double value = tsi_web_gpu_adapter_number(gpu_handle(adapter, TSI_GPU_ADAPTER), (int32_t)field, &error);
  tsi_js_check(error);
  return value;
}

TsArray *ts_gpu_wgsl_features(TsGpuValue *instance) {
  int32_t error = 0;
  int32_t length = tsi_web_gpu_feature_names(gpu_handle(instance, TSI_GPU_INSTANCE), 1, &error);
  tsi_js_check(error);
  return tsi_js_str_array(length);
}

TsString *ts_gpu_preferred_format(TsGpuValue *instance) {
  int32_t error = 0;
  int32_t length = tsi_web_gpu_preferred_format(gpu_handle(instance, TSI_GPU_INSTANCE), &error);
  tsi_js_check(error);
  return tsi_js_string(length);
}
