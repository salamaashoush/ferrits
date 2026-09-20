#include "window_client.h"

static void gpu_canvas_drop(TsGpuValue *value) {
  int32_t error = 0;
  tsi_web_gpu_canvas_drop(tsi_js_idx(value->object), &error);
  if (error) {
    void *failure = tsi_js_error(error);
    tsi_print_error("GPU canvas cleanup failed", failure);
    tsi_error_ops->drop(failure);
  }
}

TsGpuValue *ts_gpu_canvas(TsGpuValue *instance, double window_id) {
  (void)gpu_handle(instance, TSI_GPU_INSTANCE);
  int32_t window = tsi_window_canvas(window_id);
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_canvas(window, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_CANVAS, instance);
}

void ts_gpu_canvas_configure(TsGpuValue *context, TsRecGPUCanvasConfigurationRaw *configuration) {
  int32_t canvas = gpu_handle(context, TSI_GPU_CANVAS);
  if (!gpu_present(configuration)) tsi_throw_named("TypeError", "GPU canvas configuration is required");
  GpuDescriptorArena arena = {0};
  int32_t descriptor = gpu_descriptor_new(&arena, false);
  gpu_descriptor_object(&arena, descriptor, "device", gpu_descriptor_gpu(&arena, configuration->device, TSI_GPU_DEVICE));
  gpu_descriptor_text(&arena, descriptor, "format", configuration->format);
  gpu_descriptor_text(&arena, descriptor, "alphaMode", configuration->alphaMode);
  gpu_descriptor_text(&arena, descriptor, "colorSpace", configuration->colorSpace);
  gpu_descriptor_number(&arena, descriptor, "usage", configuration->usage);
  int32_t tone = gpu_descriptor_new(&arena, false);
  gpu_descriptor_text(&arena, tone, "mode", configuration->toneMappingMode);
  gpu_descriptor_object(&arena, descriptor, "toneMapping", tone);
  int32_t formats = gpu_descriptor_new(&arena, true);
  if (gpu_descriptor_array(&arena, configuration->viewFormats, TS_PTR)) {
    for (int64_t i = 0; i < configuration->viewFormats->len && !arena.error; i++) {
      TsString *format = ts_load_ptr(configuration->viewFormats->data + i * TS_PTR);
      if (!gpu_descriptor_string(&arena, format)) break;
      int32_t error = 0;
      tsi_web_gpu_descriptor_push_text(formats, tsi_bytes(format), (int32_t)format->len, &error);
      gpu_descriptor_error(&arena, error);
    }
  }
  gpu_descriptor_object(&arena, descriptor, "viewFormats", formats);
  int32_t error = 0;
  if (!arena.error) tsi_web_gpu_canvas_configure(canvas, descriptor, &error);
  gpu_descriptor_finish(&arena, error);
}

void ts_gpu_canvas_unconfigure(TsGpuValue *context) {
  int32_t error = 0;
  tsi_web_gpu_canvas_unconfigure(gpu_handle(context, TSI_GPU_CANVAS), &error);
  tsi_js_check(error);
}

double ts_gpu_canvas_generation(TsGpuValue *context) {
  int32_t error = 0;
  double generation = tsi_web_gpu_canvas_generation(gpu_handle(context, TSI_GPU_CANVAS), &error);
  tsi_js_check(error);
  return generation;
}

TsGpuValue *ts_gpu_canvas_texture(TsGpuValue *context) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_canvas_texture(gpu_handle(context, TSI_GPU_CANVAS), &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_TEXTURE, context);
}
