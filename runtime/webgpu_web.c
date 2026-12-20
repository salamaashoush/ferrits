#include "webgpu.h"
#include "webgpu_records.h"

#ifdef TS_BROWSER
#include "browser/webgpu.h"
#include "dom.h"
#include "except.h"
#include "text.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

typedef struct GpuRange GpuRange;
struct TsGpuValue {
  int32_t rc;
  int32_t kind;
  TsiGpuKind type;
  TsJsValue *object;
  TsGpuValue *parent;
  GpuRange *ranges;
  TsGpuValue *buffers;
  TsGpuValue *sibling;
};

struct GpuRange {
  GpuRange *next;
  TsGpuValue *owner;
  TsJsValue *object;
  TsBuffer *buffer;
  void *data;
  int64_t size;
  bool copied;
};

static void gpu_canvas_drop(TsGpuValue *value);

static int32_t gpu_handle(TsGpuValue *value, TsiGpuKind type) {
  if (!value || (void *)value == tsi_null || value->kind != TS_OBJ_GPU || value->type != type)
    tsi_throw_named("TypeError", "incompatible WebGPU receiver");
  return tsi_js_idx(value->object);
}

static TsGpuValue *gpu_wrap(TsJsValue *object, TsiGpuKind type, TsGpuValue *parent) {
  TsGpuValue *value = tsi_bump_k(sizeof(*value), TS_K_MISC);
  *value = (TsGpuValue){.rc = 1, .kind = TS_OBJ_GPU, .type = type, .object = object, .parent = parent};
  ts_gpu_dup(parent);
  if (type == TSI_GPU_BUFFER) {
    value->sibling = parent->buffers;
    parent->buffers = value;
  }
  return value;
}

void ts_gpu_dup(TsGpuValue *value) {
  if (!value || (void *)value == tsi_null || value->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (value->rc < 0 || value->kind != TS_OBJ_GPU) rc_fail("dup of an invalid GPU object", value);
#endif
  value->rc++;
}

static void range_free(GpuRange *range) {
  ts_js_drop(range->object);
  if (range->data) {
    tsi_stat_release((size_t)(range->size > 0 ? range->size : 1));
    free(range->data);
  }
  tsi_bump_free(range, sizeof(*range));
}

void ts_gpu_drop(TsGpuValue *value) {
  if (!value || (void *)value == tsi_null || value->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (value->rc < 0 || value->kind != TS_OBJ_GPU) rc_fail("drop of an invalid GPU object", value);
#endif
  if (--value->rc > 0) return;
  if (value->type == TSI_GPU_BUFFER) {
    TsGpuValue **at = &value->parent->buffers;
    while (*at != value) at = &(*at)->sibling;
    *at = value->sibling;
  }
  while (value->ranges) {
    GpuRange *range = value->ranges;
    value->ranges = range->next;
    if (range->buffer) trap("a live GPU mapping lost its owner reference");
    range_free(range);
  }
  if (value->type == TSI_GPU_CANVAS) gpu_canvas_drop(value);
  ts_js_drop(value->object);
  ts_gpu_drop(value->parent);
  tsi_bump_free(value, sizeof(*value));
}

TS_ELEM_OPS(ts_elem_gpu, TsGpuValue, ts_gpu_dup, ts_gpu_drop);

typedef struct {
  TsPromise *input;
  TsPromise *output;
  TsGpuValue *parent;
  int type;
} GpuPending;

enum { GPU_RESULT_ERROR = -1, GPU_RESULT_VOID = -2 };

static void gpu_pending_done(void *context) {
  GpuPending *pending = context;
  if (tsi_promise_state(pending->input) == 2) {
    tsi_promise_reject_owned(pending->output, ts_promise_take_error(pending->input));
    return;
  }
  if (pending->type == GPU_RESULT_VOID) {
    tsi_promise_settle_void(pending->output);
    return;
  }
  uint64_t bits = ts_promise_take_value(pending->input);
  TsJsValue *object = NULL;
  memcpy(&object, &bits, sizeof(object));
  if ((void *)object == tsi_null || !object) {
    tsi_promise_settle_ptr(pending->output, tsi_null);
    return;
  }
  if (pending->type == GPU_RESULT_ERROR) {
    double kind = 0;
    int32_t error = 0;
    int32_t length = tsi_web_gpu_error_info(tsi_js_idx(object), &kind, &error);
    if (error) {
      void *failure = tsi_js_error(error);
      ts_js_drop(object);
      tsi_promise_reject_owned(pending->output, failure);
      return;
    }
    TsRecGPUErrorResult *result = ts_alloc((int64_t)sizeof(*result));
    *result = (TsRecGPUErrorResult){.kind = kind, .message = tsi_js_string(length)};
    ts_js_drop(object);
    tsi_promise_settle_ptr(pending->output, result);
    return;
  }
  tsi_promise_settle_ptr(pending->output, gpu_wrap(object, (TsiGpuKind)pending->type, pending->parent));
}

static void gpu_pending_drop(void *context) {
  GpuPending *pending = context;
  ts_promise_drop(pending->input);
  ts_promise_drop(pending->output);
  ts_gpu_drop(pending->parent);
  tsi_bump_free(pending, sizeof(*pending));
}

static TsPromise *gpu_promise(int32_t id, int type, TsGpuValue *parent, const TsElemOps *ops) {
  TsPromise *input = tsi_js_promise(id, type == GPU_RESULT_VOID ? TS_JSP_VOID : TS_JSP_OBJ);
  TsPromise *output = tsi_promise_for(ops);
  GpuPending *pending = tsi_bump_k(sizeof(*pending), TS_K_MISC);
  *pending = (GpuPending){.input = input, .output = output, .parent = parent, .type = type};
  ts_promise_dup(output);
  ts_gpu_dup(parent);
  tsi_promise_handled(input);
  tsi_promise_continue(input, gpu_pending_done, pending, gpu_pending_drop);
  return output;
}

TsGpuValue *ts_gpu_instance(void) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_instance(&error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_INSTANCE, NULL);
}

TsPromise *ts_gpu_request_adapter(TsGpuValue *instance, TsString *power,
    int32_t fallback, TsString *level, const TsElemOps *ops) {
  int32_t error = 0;
  int32_t promise = tsi_web_gpu_request_adapter(gpu_handle(instance, TSI_GPU_INSTANCE),
      tsi_bytes(power), (int32_t)power->len, fallback, tsi_bytes(level), (int32_t)level->len, &error);
  tsi_js_check(error);
  return gpu_promise(promise, TSI_GPU_ADAPTER, instance, ops);
}

TsString *ts_gpu_adapter_text(TsGpuValue *adapter, double field) {
  if (field < 0 || field > 3 || trunc(field) != field)
    tsi_throw_named("RangeError", "invalid GPU adapter information field");
  int32_t error = 0;
  int32_t length = tsi_web_gpu_adapter_text(gpu_handle(adapter, TSI_GPU_ADAPTER), (int32_t)field, &error);
  tsi_js_check(error);
  return tsi_js_string(length);
}

int32_t ts_gpu_adapter_fallback(TsGpuValue *adapter) {
  int32_t error = 0;
  int32_t value = tsi_web_gpu_adapter_fallback(gpu_handle(adapter, TSI_GPU_ADAPTER), &error);
  tsi_js_check(error);
  return value;
}

static void descriptor_names(TsArray *names) {
  if (names->len < 0 || names->len > INT32_MAX || (uint64_t)names->len > SIZE_MAX / (2 * sizeof(int32_t)))
    tsi_throw_named("RangeError", "too many GPU descriptor entries");
  for (int64_t i = 0; i < names->len; i++) {
    TsString *name = ts_load_ptr(names->data + i * names->elem_size);
    if (!name || (void *)name == tsi_null)
      tsi_throw_named("TypeError", "GPU descriptor names must be strings");
    if (name->len > INT32_MAX) tsi_throw_named("RangeError", "GPU descriptor name is too long");
  }
}

static int32_t descriptor_object(TsArray *names, TsArray *values, void **failure) {
  size_t bytes = (size_t)names->len * 2 * sizeof(int32_t);
  int32_t *strings = tsi_bump_k(bytes, TS_K_MISC);
  for (int64_t i = 0; i < names->len; i++) {
    TsString *name = ts_load_ptr(names->data + i * names->elem_size);
    strings[i * 2] = (int32_t)(uintptr_t)tsi_bytes(name);
    strings[i * 2 + 1] = (int32_t)name->len;
  }
  int32_t error = 0;
  int32_t handle = values
      ? tsi_web_gpu_limits(strings, (const double *)(const void *)values->data, (int32_t)names->len, &error)
      : tsi_web_gpu_features(strings, (int32_t)names->len, &error);
  *failure = error ? tsi_js_error(error) : NULL;
  tsi_bump_free(strings, bytes);
  return handle;
}

TsPromise *ts_gpu_request_device(TsGpuValue *adapter, TsString *label, TsArray *features,
    TsArray *limit_names, TsArray *limit_values, TsString *queue_label) {
  int32_t handle = gpu_handle(adapter, TSI_GPU_ADAPTER);
  descriptor_names(features);
  descriptor_names(limit_names);
  if (limit_values->len != limit_names->len || limit_values->elem_size != (int64_t)sizeof(double))
    tsi_throw_named("TypeError", "GPU limits need matching names and Float64 values");
  void *failure = NULL;
  int32_t feature_handle = descriptor_object(features, NULL, &failure);
  if (failure) ts_throw(failure, tsi_error_ops);
  int32_t limit_handle = descriptor_object(limit_names, limit_values, &failure);
  if (failure) {
    tsi_web_js_drop(feature_handle);
    ts_throw(failure, tsi_error_ops);
  }
  int32_t error = 0;
  int32_t promise = tsi_web_gpu_request_device(handle, tsi_bytes(label), (int32_t)label->len,
      feature_handle, limit_handle, tsi_bytes(queue_label), (int32_t)queue_label->len, &error);
  failure = error ? tsi_js_error(error) : NULL;
  tsi_web_js_drop(feature_handle);
  tsi_web_js_drop(limit_handle);
  if (failure) ts_throw(failure, tsi_error_ops);
  return gpu_promise(promise, TSI_GPU_DEVICE, adapter, &ts_elem_gpu);
}

TsGpuValue *ts_gpu_queue(TsGpuValue *device) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_queue(gpu_handle(device, TSI_GPU_DEVICE), &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_QUEUE, device);
}

void ts_gpu_set_label(TsGpuValue *value, TsString *label) {
  if (!value || (void *)value == tsi_null || value->kind != TS_OBJ_GPU)
    tsi_throw_named("TypeError", "incompatible WebGPU receiver");
  int32_t error = 0;
  tsi_web_gpu_set_label(tsi_js_idx(value->object), tsi_bytes(label), (int32_t)label->len, &error);
  tsi_js_check(error);
}

TsGpuValue *ts_gpu_create_buffer(TsGpuValue *device, TsString *label,
    double size, double usage, int32_t mapped) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_buffer(gpu_handle(device, TSI_GPU_DEVICE),
      tsi_bytes(label), (int32_t)label->len, size, usage, mapped, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_BUFFER, device);
}

double ts_gpu_buffer_info(TsGpuValue *buffer, double field) {
  if (field < 0 || field > 2 || trunc(field) != field)
    tsi_throw_named("RangeError", "invalid GPU buffer information field");
  int32_t error = 0;
  double value = tsi_web_gpu_buffer_info(gpu_handle(buffer, TSI_GPU_BUFFER), (int32_t)field, &error);
  tsi_js_check(error);
  return value;
}

TsPromise *ts_gpu_map_async(TsGpuValue *buffer, double mode, double offset,
    double size, int32_t size_given) {
  int32_t error = 0;
  int32_t promise = tsi_web_gpu_map_async(gpu_handle(buffer, TSI_GPU_BUFFER), mode, offset, size, size_given, &error);
  tsi_js_check(error);
  return gpu_promise(promise, GPU_RESULT_VOID, buffer, NULL);
}

static void mapped_buffer_drop(void *context) {
  GpuRange *range = context;
  range->buffer = NULL;
  // The reservation and bytes outlive the ArrayBuffer until GPU unmap.
  ts_gpu_drop(range->owner);
}

TsBuffer *ts_gpu_mapped_range(TsGpuValue *buffer, double offset,
    double size, int32_t size_given) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_mapped_range(gpu_handle(buffer, TSI_GPU_BUFFER), offset, size, size_given, &error);
  tsi_js_check(error);
  GpuRange *range = tsi_bump_k(sizeof(*range), TS_K_MISC);
  *range = (GpuRange){.next = buffer->ranges, .owner = buffer, .object = tsi_js_wrap(handle)};
  buffer->ranges = range;
  double length = tsi_web_gpu_range_size(handle, &error);
  tsi_js_check(error);
  if (!isfinite(length) || length < 0 || trunc(length) != length || length > (double)SIZE_MAX)
    tsi_throw_named("RangeError", "GPU mapped range exceeds addressable memory");
  range->size = (int64_t)length;
  range->data = tsi_xalloc_k((size_t)(range->size > 0 ? range->size : 1), TS_K_ARRAY_DATA);
  tsi_web_gpu_range_copy(handle, range->data, length, 0, &error);
  tsi_js_check(error);
  range->copied = true;
  ts_gpu_dup(buffer);
  range->buffer = tsi_buffer_external(range->data, range->size, mapped_buffer_drop, range, range);
  return range->buffer;
}

static void *release_ranges(TsGpuValue *buffer, bool flush) {
  void *failure = NULL;
  GpuRange *ranges = buffer->ranges;
  buffer->ranges = NULL;
  // Keep the owner alive while detach runs each ArrayBuffer finalizer.
  ts_gpu_dup(buffer);
  for (GpuRange *range = ranges; range;) {
    GpuRange *next = range->next;
    if (flush && range->copied) {
      int32_t error = 0;
      tsi_web_gpu_range_copy(tsi_js_idx(range->object), range->data, (double)range->size, 1, &error);
      if (error) {
        void *current = tsi_js_error(error);
        if (!failure) failure = current;
        else tsi_error_ops->drop(current);
      }
    }
    if (range->buffer) tsi_buffer_detach(range->buffer, range);
    range_free(range);
    range = next;
  }
  ts_gpu_drop(buffer);
  return failure;
}

void ts_gpu_unmap(TsGpuValue *buffer) {
  int32_t handle = gpu_handle(buffer, TSI_GPU_BUFFER);
  void *failure = release_ranges(buffer, true);
  int32_t error = 0;
  tsi_web_gpu_unmap(handle, &error);
  if (failure) {
    if (error) tsi_error_ops->drop(tsi_js_error(error));
    ts_throw(failure, tsi_error_ops);
  }
  tsi_js_check(error);
}

void ts_gpu_destroy(TsGpuValue *value) {
  if (!value || (void *)value == tsi_null || value->kind != TS_OBJ_GPU
      || (value->type != TSI_GPU_BUFFER && value->type != TSI_GPU_DEVICE && value->type != TSI_GPU_TEXTURE && value->type != TSI_GPU_QUERY_SET))
    tsi_throw_named("TypeError", "only GPU buffers, textures and devices can be destroyed");
  if (value->type == TSI_GPU_BUFFER) (void)release_ranges(value, false);
  else if (value->type == TSI_GPU_DEVICE) {
    for (TsGpuValue *buffer = value->buffers; buffer;) {
      TsGpuValue *next = buffer->sibling;
      ts_gpu_dup(buffer);
      (void)release_ranges(buffer, false);
      ts_gpu_drop(buffer);
      buffer = next;
    }
  }
  int32_t error = 0;
  tsi_web_gpu_destroy(tsi_js_idx(value->object), &error);
  tsi_js_check(error);
}

void ts_gpu_write_buffer(TsGpuValue *queue, TsGpuValue *buffer, double offset,
    TsBuffer *data, double data_offset, double size) {
  int32_t queue_handle = gpu_handle(queue, TSI_GPU_QUEUE);
  int32_t buffer_handle = gpu_handle(buffer, TSI_GPU_BUFFER);
  if (!isfinite(data_offset) || !isfinite(size))
    tsi_throw_named("TypeError", "GPU writeBuffer offsets must be finite");
  data_offset = trunc(data_offset);
  size = trunc(size);
  if (data_offset < 0 || size < 0 || data_offset >= 18446744073709551616.0 || size >= 18446744073709551616.0)
    tsi_throw_named("TypeError", "GPU writeBuffer offset is outside its integer range");
  if (!data || (void *)data == tsi_null || data->detached)
    tsi_throw_named("TypeError", "Cannot write a detached ArrayBuffer");
  if (data_offset > (double)data->len
      || size > (double)data->len - data_offset || fmod(size, 4) != 0)
    tsi_throw_dom("OperationError", "GPU writeBuffer data is out of bounds or not a multiple of four bytes");
  int32_t error = 0;
  tsi_web_gpu_write_buffer(queue_handle, buffer_handle, offset,
      data->data + (int64_t)data_offset, size, &error);
  tsi_js_check(error);
}

TsGpuValue *ts_gpu_create_encoder(TsGpuValue *device, TsString *label) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_encoder(gpu_handle(device, TSI_GPU_DEVICE),
      tsi_bytes(label), (int32_t)label->len, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_ENCODER, device);
}

void ts_gpu_copy_buffer(TsGpuValue *encoder, TsGpuValue *source, double source_offset,
    TsGpuValue *destination, double destination_offset, double size) {
  int32_t error = 0;
  tsi_web_gpu_copy_buffer(gpu_handle(encoder, TSI_GPU_ENCODER), gpu_handle(source, TSI_GPU_BUFFER), source_offset,
      gpu_handle(destination, TSI_GPU_BUFFER), destination_offset, size, &error);
  tsi_js_check(error);
}

TsGpuValue *ts_gpu_finish(TsGpuValue *encoder, TsString *label) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_finish(gpu_handle(encoder, TSI_GPU_ENCODER),
      tsi_bytes(label), (int32_t)label->len, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_COMMANDS, encoder->parent);
}

void ts_gpu_submit(TsGpuValue *queue, TsArray *commands) {
  int32_t handle = gpu_handle(queue, TSI_GPU_QUEUE);
  if (commands->len > INT32_MAX || (uint64_t)commands->len > SIZE_MAX / sizeof(int32_t))
    tsi_throw_named("RangeError", "too many GPU command buffers");
  for (int64_t i = 0; i < commands->len; i++)
    (void)gpu_handle(ts_load_ptr(commands->data + i * commands->elem_size), TSI_GPU_COMMANDS);
  size_t bytes = (size_t)commands->len * sizeof(int32_t);
  int32_t *handles = tsi_bump_k(bytes, TS_K_MISC);
  for (int64_t i = 0; i < commands->len; i++) {
    TsGpuValue *command = ts_load_ptr(commands->data + i * commands->elem_size);
    handles[i] = tsi_js_idx(command->object);
  }
  int32_t error = 0;
  tsi_web_gpu_submit(handle, handles, (int32_t)commands->len, &error);
  void *failure = error ? tsi_js_error(error) : NULL;
  tsi_bump_free(handles, bytes);
  if (failure) ts_throw(failure, tsi_error_ops);
}

TsPromise *ts_gpu_work_done(TsGpuValue *queue) {
  int32_t error = 0;
  int32_t promise = tsi_web_gpu_work_done(gpu_handle(queue, TSI_GPU_QUEUE), &error);
  tsi_js_check(error);
  return gpu_promise(promise, GPU_RESULT_VOID, queue, NULL);
}

void ts_gpu_push_error_scope(TsGpuValue *device, TsString *filter) {
  int32_t error = 0;
  tsi_web_gpu_push_error_scope(gpu_handle(device, TSI_GPU_DEVICE), tsi_bytes(filter), (int32_t)filter->len, &error);
  tsi_js_check(error);
}

TsPromise *ts_gpu_pop_error_scope(TsGpuValue *device, const TsElemOps *ops) {
  int32_t error = 0;
  int32_t promise = tsi_web_gpu_pop_error_scope(gpu_handle(device, TSI_GPU_DEVICE), &error);
  tsi_js_check(error);
  return gpu_promise(promise, GPU_RESULT_ERROR, device, ops);
}

#include "webgpu_web_render.inc"
#include "webgpu_web_shader.inc"
#include "webgpu_web_surface.inc"

TsGpuValue *ts_gpu_create_shader(TsGpuValue *device, TsString *label, TsString *code) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_shader(gpu_handle(device, TSI_GPU_DEVICE),
      tsi_bytes(label), (int32_t)label->len, tsi_bytes(code), (int32_t)code->len, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_SHADER, device);
}

TsGpuValue *ts_gpu_create_compute_pipeline(TsGpuValue *device, TsString *label,
    TsGpuValue *shader, TsString *entry, int32_t entry_given,
    TsArray *constant_names, TsArray *constant_values, TsGpuValue *layout) {
  int32_t device_handle = gpu_handle(device, TSI_GPU_DEVICE);
  int32_t shader_handle = gpu_handle(shader, TSI_GPU_SHADER);
  int32_t layout_handle = layout && (void *)layout != tsi_null ? gpu_handle(layout, TSI_GPU_PIPELINE_LAYOUT) : 0;
  descriptor_names(constant_names);
  if (constant_values->elem_size != (int64_t)sizeof(double) || constant_values->len != constant_names->len)
    tsi_throw_named("TypeError", "GPU constants need matching names and Float64 values");
  for (int64_t i = 0; i < constant_values->len; i++) {
    double value;
    memcpy(&value, constant_values->data + (size_t)i * sizeof(value), sizeof(value));
    if (!isfinite(value)) tsi_throw_named("TypeError", "GPU pipeline constants must be finite");
  }
  void *failure = NULL;
  int32_t constants = descriptor_object(constant_names, constant_values, &failure);
  if (failure) ts_throw(failure, tsi_error_ops);
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_compute_pipeline(device_handle,
      tsi_bytes(label), (int32_t)label->len, shader_handle, tsi_bytes(entry),
      (int32_t)entry->len, entry_given, constants, layout_handle, &error);
  failure = error ? tsi_js_error(error) : NULL;
  tsi_web_js_drop(constants);
  if (failure) ts_throw(failure, tsi_error_ops);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_COMPUTE_PIPELINE, device);
}

TsGpuValue *ts_gpu_bind_group_layout(TsGpuValue *pipeline, double index) {
  int32_t error = 0;
  TsiGpuKind type = pipeline && (void *)pipeline != tsi_null && pipeline->type == TSI_GPU_RENDER_PIPELINE
      ? TSI_GPU_RENDER_PIPELINE : TSI_GPU_COMPUTE_PIPELINE;
  int32_t handle = tsi_web_gpu_bind_group_layout(gpu_handle(pipeline, type), index, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_BIND_GROUP_LAYOUT, pipeline);
}

// `onuncapturederror` in a page: the listener is the host's, and it calls
// back into the module rather than the module polling for an event. One
// closure a device, replaced, and the device's handle is the key the host
// hands back.
void ts_gpu_set_immediates(TsGpuValue *encoder, double range_offset,
    TsBuffer *data, double data_offset, double size) {
  if (!gpu_present(encoder) || encoder->kind != TS_OBJ_GPU ||
      (encoder->type != TSI_GPU_COMPUTE_PASS && encoder->type != TSI_GPU_RENDER_PASS &&
       encoder->type != TSI_GPU_BUNDLE_ENCODER))
    tsi_throw_named("TypeError", "Expected a WebGPU pass or bundle encoder");
  double start = trunc(data_offset), length = trunc(size);
  if (!(start >= 0) || !(length >= 0) || data->detached ||
      start > (double)data->len || length > (double)data->len - start)
    tsi_throw_dom("OperationError", "Invalid WebGPU setImmediates source range");
  int32_t error = 0;
  tsi_web_gpu_set_immediates(tsi_js_idx(encoder->object), range_offset,
      data->data + (size_t)start, length, &error);
  tsi_js_check(error);
}

TsGpuValue *ts_gpu_import_external_texture(TsGpuValue *device, TsJsValue *source,
    TsString *label, TsString *color_space) {
  int32_t parent = gpu_handle(device, TSI_GPU_DEVICE);
  if (!source || (void *)source == tsi_null)
    tsi_throw_named("TypeError", "GPUExternalTextureDescriptor.source is required");
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_import_external_texture(parent, tsi_js_idx(source),
      tsi_bytes(label), (int32_t)label->len, tsi_bytes(color_space), (int32_t)color_space->len, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_EXTERNAL_TEXTURE, device);
}

TsGpuValue *ts_gpu_create_external_texture(TsGpuValue *device, TsGpuValue *view,
    TsString *label, double width, double height, TsString *color_space) {
  (void)view; (void)label; (void)width; (void)height; (void)color_space;
  (void)gpu_handle(device, TSI_GPU_DEVICE);
  tsi_throw_dom("NotSupportedError",
      "Use importExternalTexture from ferrits:webgpu/browser for browser image sources");
}

void ts_gpu_copy_external_image(TsGpuValue *queue, TsJsValue *source,
    TsRecGPUExternalCopyRaw *layout, TsRecGPUTextureCopyRaw *destination,
    TsRecGPUExtentRaw *size) {
  int32_t parent = gpu_handle(queue, TSI_GPU_QUEUE);
  if (!source || (void *)source == tsi_null)
    tsi_throw_named("TypeError", "GPUCopyExternalImageSourceInfo.source is required");
  if (!gpu_present(layout) || !gpu_present(destination) || !gpu_present(size))
    tsi_throw_named("TypeError", "GPU external image copy is incomplete");
  GpuDescriptorArena arena = {0};
  int32_t from = gpu_descriptor_new(&arena, false);
  gpu_descriptor_object(&arena, from, "source", tsi_js_idx(source));
  gpu_descriptor_boolean(&arena, from, "flipY", layout->flipY);
  int32_t origin = gpu_descriptor_new(&arena, false);
  gpu_descriptor_number(&arena, origin, "x", layout->originX);
  gpu_descriptor_number(&arena, origin, "y", layout->originY);
  gpu_descriptor_object(&arena, from, "origin", origin);
  int32_t into = gpu_descriptor_new(&arena, false);
  gpu_descriptor_object(&arena, into, "texture",
      gpu_descriptor_gpu(&arena, destination->texture, TSI_GPU_TEXTURE));
  gpu_descriptor_number(&arena, into, "mipLevel", destination->mipLevel);
  gpu_descriptor_text(&arena, into, "aspect", destination->aspect);
  int32_t target = gpu_descriptor_new(&arena, false);
  gpu_descriptor_number(&arena, target, "x", destination->originX);
  gpu_descriptor_number(&arena, target, "y", destination->originY);
  gpu_descriptor_number(&arena, target, "z", destination->originZ);
  gpu_descriptor_object(&arena, into, "origin", target);
  gpu_descriptor_text(&arena, into, "colorSpace", layout->colorSpace);
  gpu_descriptor_boolean(&arena, into, "premultipliedAlpha", layout->premultipliedAlpha);
  int32_t extent = gpu_descriptor_new(&arena, false);
  gpu_descriptor_number(&arena, extent, "width", size->width);
  gpu_descriptor_number(&arena, extent, "height", size->height);
  gpu_descriptor_number(&arena, extent, "depthOrArrayLayers", size->depthOrArrayLayers);
  int32_t error = 0;
  if (!arena.error) tsi_web_gpu_copy_external_image(parent, from, into, extent, &error);
  gpu_descriptor_finish(&arena, error);
}

typedef struct GpuWebHandler {
  struct GpuWebHandler *next;
  int32_t device;
  void *closure;
} GpuWebHandler;

static GpuWebHandler *gpu_web_handlers;

void ts_gpu_on_uncaptured(TsGpuValue *device, void *handler) {
  int32_t id = gpu_handle(device, TSI_GPU_DEVICE);
  if (handler == tsi_null) handler = NULL;
  GpuWebHandler **at = &gpu_web_handlers;
  while (*at && (*at)->device != id) at = &(*at)->next;
  GpuWebHandler *entry = *at;
  if (!entry) {
    if (!handler) return;
    entry = tsi_bump_k(sizeof(*entry), TS_K_MISC);
    *entry = (GpuWebHandler){.next = gpu_web_handlers, .device = id};
    gpu_web_handlers = entry;
  }
  if (handler) ts_obj_dup(handler);
  void *previous = entry->closure;
  entry->closure = handler;
  if (previous) ts_closure_drop(previous);
  int32_t error = 0;
  tsi_web_gpu_on_uncaptured(id, handler ? 1 : 0, &error);
  tsi_js_check(error);
}

TS_WEB_EXPORT("ferrits_gpu_uncaptured")
void tsi_web_gpu_uncaptured(int32_t device, double kind, int32_t length) {
  TsString *message = tsi_js_string(length);
  for (GpuWebHandler *entry = gpu_web_handlers; entry; entry = entry->next) {
    if (entry->device != device || !entry->closure) continue;
    TsClosureRef *closure = entry->closure;
    ((void (*)(void *, double, TsString *, int64_t))closure->code)(closure->env, kind, message, 2);
    break;
  }
  ts_str_drop(message);
}

TsGpuValue *ts_gpu_create_bind_group(TsGpuValue *device, TsString *label,
    TsGpuValue *layout, TsArray *buffers, TsArray *bindings) {
  int32_t device_handle = gpu_handle(device, TSI_GPU_DEVICE);
  int32_t layout_handle = gpu_handle(layout, TSI_GPU_BIND_GROUP_LAYOUT);
  if (buffers->len < 0 || buffers->len > INT32_MAX ||
      (uint64_t)buffers->len > SIZE_MAX / sizeof(int32_t) ||
      buffers->elem_size != (int64_t)sizeof(TsGpuValue *) ||
      bindings->elem_size != (int64_t)sizeof(double) || bindings->len != buffers->len * 5)
    tsi_throw_named("TypeError", "Invalid WebGPU bind group entries");
  // The kind beside each binding says which of the three a resource is, and
  // the handle is checked against it before anything is allocated.
  for (int64_t i = 0; i < buffers->len; i++) {
    double kind = ((const double *)(const void *)bindings->data)[i * 5 + 1];
    TsiGpuKind wanted = kind == 1 ? TSI_GPU_TEXTURE_VIEW : kind == 2 ? TSI_GPU_SAMPLER : TSI_GPU_BUFFER;
    if (kind != 0 && kind != 1 && kind != 2)
      tsi_throw_named("TypeError", "Invalid WebGPU binding resource");
    (void)gpu_handle(ts_load_ptr(buffers->data + i * buffers->elem_size), wanted);
  }
  size_t bytes = (size_t)buffers->len * sizeof(int32_t);
  int32_t *handles = tsi_bump_k(bytes, TS_K_MISC);
  for (int64_t i = 0; i < buffers->len; i++) {
    TsGpuValue *resource = ts_load_ptr(buffers->data + i * buffers->elem_size);
    handles[i] = tsi_js_idx(resource->object);
  }
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_bind_group(device_handle,
      tsi_bytes(label), (int32_t)label->len, layout_handle, handles,
      (const double *)(const void *)bindings->data, (int32_t)buffers->len, &error);
  void *failure = error ? tsi_js_error(error) : NULL;
  tsi_bump_free(handles, bytes);
  if (failure) ts_throw(failure, tsi_error_ops);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_BIND_GROUP, device);
}

TsGpuValue *ts_gpu_begin_compute_pass(TsGpuValue *encoder, TsString *label, TsRecGPUTimestampWritesRaw *timestamps) {
  int32_t encoder_handle = gpu_handle(encoder, TSI_GPU_ENCODER);
  GpuDescriptorArena arena = {0};
  int32_t descriptor = timestamps && (void *)timestamps != tsi_null ? gpu_descriptor_timestamps(&arena, timestamps) : 0;
  int32_t error = 0;
  int32_t handle = arena.error ? 0 : tsi_web_gpu_begin_compute_pass(encoder_handle,
      tsi_bytes(label), (int32_t)label->len, descriptor, &error);
  gpu_descriptor_finish(&arena, error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_COMPUTE_PASS, encoder);
}

void ts_gpu_compute_pipeline(TsGpuValue *pass, TsGpuValue *pipeline) {
  int32_t error = 0;
  tsi_web_gpu_compute_pipeline(gpu_handle(pass, TSI_GPU_COMPUTE_PASS),
      gpu_handle(pipeline, TSI_GPU_COMPUTE_PIPELINE), &error);
  tsi_js_check(error);
}

void ts_gpu_compute_group(TsGpuValue *pass, double index, TsGpuValue *group,
    TsArray *offsets, double start, double length, int32_t given) {
  int32_t pass_handle = gpu_handle(pass, TSI_GPU_COMPUTE_PASS);
  int32_t group_handle = !group || (void *)group == tsi_null ? 0 : gpu_handle(group, TSI_GPU_BIND_GROUP);
  // The call named no offsets, so there is nothing to read a range out of.
  if (!given) {
    int32_t none = 0;
    tsi_web_gpu_compute_group(pass_handle, index, group_handle, NULL, 0, 0, 0, &none);
    tsi_js_check(none);
    return;
  }
  if (offsets->elem_size != (int64_t)sizeof(uint32_t) || offsets->len < 0 || offsets->len > INT32_MAX)
    tsi_throw_named("TypeError", "GPU dynamic offsets require a Uint32Array");
  tsi_view_validate(offsets);
  int32_t error = 0;
  tsi_web_gpu_compute_group(pass_handle, index, group_handle,
      (const uint32_t *)(const void *)offsets->data, (int32_t)offsets->len, start, length, &error);
  tsi_js_check(error);
}

void ts_gpu_set_bind_group(TsGpuValue *encoder, double index, TsGpuValue *group, TsArray *offsets, double start, double length, int32_t given) {
  if (encoder && (void *)encoder != tsi_null && encoder->kind == TS_OBJ_GPU && encoder->type == TSI_GPU_COMPUTE_PASS)
    ts_gpu_compute_group(encoder, index, group, offsets, start, length, given);
  else ts_gpu_render_set_group(encoder, index, group, offsets, start, length, given);
}

/// A device-timeline validation error. A page's WebGPU has no way to raise
/// one from outside the implementation, and the one caller, a native
/// `copyExternalImageToTexture` over a `ferrits:canvas` source, has no source
/// a page can hold, so reaching this is a program built for the wrong target.
_Noreturn void ts_gpu_inject_validation_error(TsGpuValue *value, TsString *message) {
  (void)value;
  (void)message;
  tsi_throw_dom("NotSupportedError",
      "a validation error cannot be raised on a page's WebGPU device from here");
}

/// `setBindGroup` handed a `number[]`: the page's `setBindGroup` takes the
/// words, so they are converted here with the check every `unsigned long`
/// gets, into a buffer the call reads from.
void ts_gpu_set_bind_group_numbers(TsGpuValue *encoder, double index, TsGpuValue *group,
    TsArray *numbers, double start, double length) {
  if (!numbers || (void *)numbers == tsi_null || numbers->elem_size != (int64_t)sizeof(double)
      || numbers->len < 0 || numbers->len > INT32_MAX)
    tsi_throw_named("TypeError", "Invalid WebGPU dynamic offset list");
  if (!(start >= 0 && start <= (double)numbers->len) || !(length >= 0)
      || length > (double)numbers->len - start)
    tsi_throw_named("RangeError", "WebGPU dynamic offset range is out of bounds");
  const int32_t first = (int32_t)start, count = (int32_t)length;
  uint32_t inline_values[GPU_INLINE_OFFSETS];
  const size_t bytes = (size_t)count * sizeof(uint32_t);
  const bool heap = count > GPU_INLINE_OFFSETS;
  uint32_t *values = heap ? tsi_xalloc_uninit_k(bytes, TS_K_MISC) : inline_values;
  for (int32_t i = 0; i < count; i++) {
    double value;
    memcpy(&value, numbers->data + (size_t)(first + i) * sizeof(double), sizeof value);
    if (!(value > -1.0 && value < 0x1p32)) {
      if (heap) { tsi_stat_release(bytes); free(values); }
      tsi_throw_named("TypeError", "A WebGPU dynamic offset is outside the unsigned 32-bit range");
    }
    values[i] = (uint32_t)value;
  }
  int32_t group_handle = !group || (void *)group == tsi_null ? 0 : gpu_handle(group, TSI_GPU_BIND_GROUP);
  int32_t error = 0;
  if (encoder && (void *)encoder != tsi_null && encoder->kind == TS_OBJ_GPU
      && encoder->type == TSI_GPU_COMPUTE_PASS) {
    tsi_web_gpu_compute_group(gpu_handle(encoder, TSI_GPU_COMPUTE_PASS), index, group_handle,
        values, count, 0, count, &error);
  } else {
    tsi_web_gpu_render_set_group(gpu_render_handle(encoder), index, group_handle, values, count,
        0, count, &error);
  }
  if (heap) { tsi_stat_release(bytes); free(values); }
  tsi_js_check(error);
}

void ts_gpu_dispatch(TsGpuValue *pass, double x, double y, double z) {
  int32_t error = 0;
  tsi_web_gpu_dispatch(gpu_handle(pass, TSI_GPU_COMPUTE_PASS), x, y, z, &error);
  tsi_js_check(error);
}

void ts_gpu_dispatch_indirect(TsGpuValue *pass, TsGpuValue *buffer, double offset) {
  int32_t error = 0;
  tsi_web_gpu_dispatch_indirect(gpu_handle(pass, TSI_GPU_COMPUTE_PASS),
      gpu_handle(buffer, TSI_GPU_BUFFER), offset, &error);
  tsi_js_check(error);
}

void ts_gpu_compute_end(TsGpuValue *pass) {
  int32_t error = 0;
  tsi_web_gpu_compute_end(gpu_handle(pass, TSI_GPU_COMPUTE_PASS), &error);
  tsi_js_check(error);
}

static void pack_text_fields(int32_t *out, TsString *const *strings, size_t count) {
  for (size_t i = 0; i < count; i++) {
    TsString *text = strings[i];
    if (!text || (void *)text == tsi_null)
      tsi_throw_named("TypeError", "GPU descriptor text must be a string");
    if (text->len > INT32_MAX) tsi_throw_named("RangeError", "GPU descriptor text is too long");
    out[i * 2] = (int32_t)(uintptr_t)tsi_bytes(text);
    out[i * 2 + 1] = (int32_t)text->len;
  }
}

TsGpuValue *ts_gpu_create_texture(TsGpuValue *device, TsRecGPUTextureDescriptorRaw *descriptor) {
  int32_t device_handle = gpu_handle(device, TSI_GPU_DEVICE);
  TsString *fields[] = {descriptor->label, descriptor->dimension, descriptor->format,
      descriptor->textureBindingViewDimension};
  int32_t strings[8];
  pack_text_fields(strings, fields, 4);
  double numbers[] = {descriptor->width, descriptor->height, descriptor->depthOrArrayLayers,
      descriptor->mipLevelCount, descriptor->sampleCount, descriptor->usage};
  descriptor_names(descriptor->viewFormats);
  void *failure = NULL;
  int32_t formats = descriptor_object(descriptor->viewFormats, NULL, &failure);
  if (failure) ts_throw(failure, tsi_error_ops);
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_texture(device_handle, strings, numbers, formats, &error);
  failure = error ? tsi_js_error(error) : NULL;
  tsi_web_js_drop(formats);
  if (failure) ts_throw(failure, tsi_error_ops);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_TEXTURE, device);
}

TsGpuValue *ts_gpu_texture_view(TsGpuValue *texture, TsRecGPUTextureViewDescriptorRaw *descriptor) {
  int32_t texture_handle = gpu_handle(texture, TSI_GPU_TEXTURE);
  TsString *fields[] = {descriptor->label, descriptor->format, descriptor->dimension,
      descriptor->aspect, descriptor->swizzle};
  int32_t strings[10];
  pack_text_fields(strings, fields, 5);
  double numbers[] = {descriptor->baseMipLevel, descriptor->mipLevelCount,
      descriptor->hasMipLevelCount ? 1 : 0, descriptor->baseArrayLayer,
      descriptor->arrayLayerCount, descriptor->hasArrayLayerCount ? 1 : 0, descriptor->usage};
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_texture_view(texture_handle, strings, numbers, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_TEXTURE_VIEW, texture);
}

TsGpuValue *ts_gpu_create_sampler(TsGpuValue *device, TsRecGPUSamplerDescriptorRaw *descriptor) {
  int32_t device_handle = gpu_handle(device, TSI_GPU_DEVICE);
  TsString *fields[] = {descriptor->label, descriptor->addressModeU, descriptor->addressModeV,
      descriptor->addressModeW, descriptor->magFilter, descriptor->minFilter,
      descriptor->mipmapFilter, descriptor->compare};
  int32_t strings[16];
  pack_text_fields(strings, fields, 8);
  double numbers[] = {descriptor->lodMinClamp, descriptor->lodMaxClamp, descriptor->maxAnisotropy};
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_sampler(device_handle, strings, numbers, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_SAMPLER, device);
}

double ts_gpu_texture_number(TsGpuValue *texture, double field) {
  if (field < 0 || field > 5 || trunc(field) != field)
    tsi_throw_named("RangeError", "invalid GPU texture information field");
  int32_t error = 0;
  double value = tsi_web_gpu_texture_number(gpu_handle(texture, TSI_GPU_TEXTURE), (int32_t)field, &error);
  tsi_js_check(error);
  return value;
}

TsString *ts_gpu_texture_text(TsGpuValue *texture, double field) {
  if (field < 0 || field > 2 || trunc(field) != field)
    tsi_throw_named("RangeError", "invalid GPU texture information field");
  int32_t error = 0;
  int32_t length = tsi_web_gpu_texture_text(gpu_handle(texture, TSI_GPU_TEXTURE), (int32_t)field, &error);
  tsi_js_check(error);
  return tsi_js_string(length);
}

static void copy_layout(double *numbers, const TsRecGPUBufferCopyRaw *buffer,
    const TsRecGPUTextureCopyRaw *texture, const TsRecGPUExtentRaw *extent) {
  const double fields[] = {buffer->offset, buffer->bytesPerRow, buffer->hasBytesPerRow ? 1 : 0,
      buffer->rowsPerImage, buffer->hasRowsPerImage ? 1 : 0,
      texture->mipLevel, texture->originX, texture->originY, texture->originZ,
      extent->width, extent->height, extent->depthOrArrayLayers};
  memcpy(numbers, fields, sizeof(fields));
}

void ts_gpu_copy_buffer_texture(TsGpuValue *encoder, TsRecGPUBufferCopyRaw *buffer,
    TsRecGPUTextureCopyRaw *texture, TsRecGPUExtentRaw *extent, int32_t to_texture) {
  int32_t encoder_handle = gpu_handle(encoder, TSI_GPU_ENCODER);
  int32_t buffer_handle = gpu_handle(buffer->buffer, TSI_GPU_BUFFER);
  int32_t texture_handle = gpu_handle(texture->texture, TSI_GPU_TEXTURE);
  double numbers[12];
  copy_layout(numbers, buffer, texture, extent);
  int32_t error = 0;
  tsi_web_gpu_copy_buffer_texture(encoder_handle, buffer_handle, texture_handle,
      tsi_bytes(texture->aspect), (int32_t)texture->aspect->len, numbers, to_texture, &error);
  tsi_js_check(error);
}

void ts_gpu_copy_texture(TsGpuValue *encoder, TsRecGPUTextureCopyRaw *source,
    TsRecGPUTextureCopyRaw *destination, TsRecGPUExtentRaw *extent) {
  int32_t encoder_handle = gpu_handle(encoder, TSI_GPU_ENCODER);
  int32_t source_handle = gpu_handle(source->texture, TSI_GPU_TEXTURE);
  int32_t destination_handle = gpu_handle(destination->texture, TSI_GPU_TEXTURE);
  TsString *fields[] = {source->aspect, destination->aspect};
  int32_t strings[4];
  pack_text_fields(strings, fields, 2);
  double numbers[] = {source->mipLevel, source->originX, source->originY, source->originZ,
      destination->mipLevel, destination->originX, destination->originY, destination->originZ,
      extent->width, extent->height, extent->depthOrArrayLayers};
  int32_t error = 0;
  tsi_web_gpu_copy_texture(encoder_handle, source_handle, destination_handle, strings, numbers, &error);
  tsi_js_check(error);
}

void ts_gpu_write_texture(TsGpuValue *queue, TsRecGPUTextureCopyRaw *texture, TsBuffer *data,
    double data_offset, double data_length, TsRecGPUBufferCopyRaw *layout, TsRecGPUExtentRaw *extent) {
  int32_t queue_handle = gpu_handle(queue, TSI_GPU_QUEUE);
  int32_t texture_handle = gpu_handle(texture->texture, TSI_GPU_TEXTURE);
  if (!isfinite(data_offset) || !isfinite(data_length))
    tsi_throw_named("TypeError", "GPU writeTexture data range must be finite");
  data_offset = trunc(data_offset);
  data_length = trunc(data_length);
  if (data_offset < 0 || data_length < 0 || data_offset >= 18446744073709551616.0 || data_length >= 18446744073709551616.0)
    tsi_throw_named("TypeError", "GPU writeTexture data range is outside its integer range");
  if (!data || (void *)data == tsi_null || data->detached)
    tsi_throw_named("TypeError", "Cannot write a detached ArrayBuffer");
  if (data_offset > (double)data->len || data_length > (double)data->len - data_offset)
    tsi_throw_dom("OperationError", "GPU writeTexture data range is out of bounds");
  double numbers[12];
  copy_layout(numbers, layout, texture, extent);
  int32_t error = 0;
  tsi_web_gpu_write_texture(queue_handle, texture_handle, tsi_bytes(texture->aspect),
      (int32_t)texture->aspect->len, numbers, data->data + (int64_t)data_offset, data_length, &error);
  tsi_js_check(error);
}

#endif
