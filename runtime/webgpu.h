#ifndef TS_WEBGPU_H
#define TS_WEBGPU_H

#include "arraybuffer.h"
#include "async.h"

typedef struct TsGpuValue TsGpuValue;
// A page's object, which only the browser bridge ever dereferences: the two
// members that take one are refused on every other target, and a repeated
// typedef is what keeps `dom.h` out of a native translation unit.
typedef struct TsJsValue TsJsValue;
typedef struct {
  double kind;
  TsString *message;
} TsRecGPUErrorResult;
typedef enum {
  TSI_GPU_INSTANCE, TSI_GPU_ADAPTER, TSI_GPU_DEVICE, TSI_GPU_QUEUE,
  TSI_GPU_BUFFER, TSI_GPU_ENCODER, TSI_GPU_COMMANDS,
  TSI_GPU_SHADER, TSI_GPU_COMPUTE_PIPELINE, TSI_GPU_BIND_GROUP_LAYOUT,
  TSI_GPU_BIND_GROUP, TSI_GPU_COMPUTE_PASS,
  TSI_GPU_TEXTURE, TSI_GPU_TEXTURE_VIEW, TSI_GPU_SAMPLER,
  TSI_GPU_RENDER_PIPELINE, TSI_GPU_RENDER_PASS, TSI_GPU_BUNDLE_ENCODER,
  TSI_GPU_BUNDLE, TSI_GPU_QUERY_SET, TSI_GPU_PIPELINE_LAYOUT,
  TSI_GPU_CANVAS, TSI_GPU_EXTERNAL_TEXTURE,
} TsiGpuKind;
#include "webgpu_records.h"
extern const TsElemOps ts_elem_gpu;

void ts_gpu_dup(TsGpuValue *value);
void ts_gpu_drop(TsGpuValue *value);
TsGpuValue *ts_gpu_instance(void);
TsPromise *ts_gpu_request_adapter(TsGpuValue *instance, TsString *power,
    int32_t fallback, TsString *level, const TsElemOps *ops);
TsString *ts_gpu_adapter_text(TsGpuValue *adapter, double field);
int32_t ts_gpu_adapter_fallback(TsGpuValue *adapter);
TsPromise *ts_gpu_request_device(TsGpuValue *adapter, TsString *label,
    TsArray *features, TsArray *limit_names, TsArray *limit_values, TsString *queue_label);
TsGpuValue *ts_gpu_queue(TsGpuValue *device);
void ts_gpu_set_label(TsGpuValue *value, TsString *label);
void ts_gpu_destroy(TsGpuValue *value);
TsGpuValue *ts_gpu_create_buffer(TsGpuValue *device, TsString *label,
    double size, double usage, int32_t mapped);
double ts_gpu_buffer_info(TsGpuValue *buffer, double field);
TsPromise *ts_gpu_map_async(TsGpuValue *buffer, double mode, double offset,
    double size, int32_t size_given);
TsBuffer *ts_gpu_mapped_range(TsGpuValue *buffer, double offset,
    double size, int32_t size_given);
void ts_gpu_unmap(TsGpuValue *buffer);
void ts_gpu_write_buffer(TsGpuValue *queue, TsGpuValue *buffer, double offset,
    TsBuffer *data, double data_offset, double size);
TsGpuValue *ts_gpu_create_encoder(TsGpuValue *device, TsString *label);
void ts_gpu_copy_buffer(TsGpuValue *encoder, TsGpuValue *source, double source_offset,
    TsGpuValue *destination, double destination_offset, double size);
TsGpuValue *ts_gpu_finish(TsGpuValue *encoder, TsString *label);
void ts_gpu_submit(TsGpuValue *queue, TsArray *commands);
TsPromise *ts_gpu_work_done(TsGpuValue *queue);
void ts_gpu_push_error_scope(TsGpuValue *device, TsString *filter);
TsPromise *ts_gpu_pop_error_scope(TsGpuValue *device, const TsElemOps *ops);
TsGpuValue *ts_gpu_create_shader(TsGpuValue *device, TsString *label, TsString *code);
TsGpuValue *ts_gpu_create_compute_pipeline(TsGpuValue *device, TsString *label,
    TsGpuValue *shader, TsString *entry, int32_t entry_given,
    TsArray *constant_names, TsArray *constant_values, TsGpuValue *layout);
TsGpuValue *ts_gpu_bind_group_layout(TsGpuValue *pipeline, double index);
TsGpuValue *ts_gpu_create_bind_group(TsGpuValue *device, TsString *label,
    TsGpuValue *layout, TsArray *buffers, TsArray *bindings);
TsGpuValue *ts_gpu_begin_compute_pass(TsGpuValue *encoder, TsString *label, TsRecGPUTimestampWritesRaw *timestamps);
void ts_gpu_compute_pipeline(TsGpuValue *pass, TsGpuValue *pipeline);
/// How many dynamic offsets a call carries before the copy Dawn reads from
/// has to be allocated. Every binding layout in the fixtures and in the
/// WebGPU samples names one or two.
#define GPU_INLINE_OFFSETS 8

void ts_gpu_compute_group(TsGpuValue *pass, double index, TsGpuValue *group,
    TsArray *offsets, double start, double length, int32_t given);
void ts_gpu_set_bind_group(TsGpuValue *encoder, double index, TsGpuValue *group, TsArray *offsets, double start, double length, int32_t given);
void ts_gpu_set_bind_group_numbers(TsGpuValue *encoder, double index, TsGpuValue *group, TsArray *numbers, double start, double length);
/// The three native handles Skia's Graphite backend is built from, read off
/// the device a program already has. Internal: nothing in the API table
/// names it, and `runtime/canvas.c` is the only caller.
const char *tsi_gpu_load(void);
TsGpuValue *tsi_gpu_device_blocking(const char *label);
TsGpuValue *tsi_gpu_parent(TsGpuValue *value);
TsGpuValue *tsi_gpu_texture_device(TsGpuValue *texture);
void ts_gpu_inject_validation_error(TsGpuValue *value, TsString *message);
void tsi_gpu_device_parts(TsGpuValue *device, void **instance, void **handle, void **queue);

/// The `WGPUTexture` behind a texture handle, for the canvas that draws into
/// the one the swapchain handed out.
void *tsi_gpu_texture_handle(TsGpuValue *texture);

void ts_gpu_dispatch(TsGpuValue *pass, double x, double y, double z);
void ts_gpu_dispatch_indirect(TsGpuValue *pass, TsGpuValue *buffer, double offset);
void ts_gpu_compute_end(TsGpuValue *pass);
TsGpuValue *ts_gpu_create_texture(TsGpuValue *device, TsRecGPUTextureDescriptorRaw *descriptor);
TsGpuValue *ts_gpu_texture_view(TsGpuValue *texture, TsRecGPUTextureViewDescriptorRaw *descriptor);
TsGpuValue *ts_gpu_create_sampler(TsGpuValue *device, TsRecGPUSamplerDescriptorRaw *descriptor);
double ts_gpu_texture_number(TsGpuValue *texture, double field);
TsString *ts_gpu_texture_text(TsGpuValue *texture, double field);
void ts_gpu_copy_buffer_texture(TsGpuValue *encoder, TsRecGPUBufferCopyRaw *buffer,
    TsRecGPUTextureCopyRaw *texture, TsRecGPUExtentRaw *extent, int32_t to_texture);
void ts_gpu_copy_texture(TsGpuValue *encoder, TsRecGPUTextureCopyRaw *source,
    TsRecGPUTextureCopyRaw *destination, TsRecGPUExtentRaw *extent);
void ts_gpu_write_texture(TsGpuValue *queue, TsRecGPUTextureCopyRaw *destination,
    TsBuffer *data, double data_offset, double data_length,
    TsRecGPUBufferCopyRaw *layout, TsRecGPUExtentRaw *extent);
TsGpuValue *ts_gpu_create_render_pipeline(TsGpuValue *device, TsRecGPURenderPipelineDescriptorRaw *descriptor);
TsGpuValue *ts_gpu_begin_render_pass(TsGpuValue *encoder, TsRecGPURenderPassDescriptorRaw *descriptor);
TsGpuValue *ts_gpu_create_bundle_encoder(TsGpuValue *device, TsRecGPURenderBundleEncoderDescriptorRaw *descriptor);
TsGpuValue *ts_gpu_finish_bundle(TsGpuValue *encoder, TsString *label);
void ts_gpu_render_set_pipeline(TsGpuValue *encoder, TsGpuValue *pipeline);
void ts_gpu_render_set_group(TsGpuValue *encoder, double index, TsGpuValue *group, TsArray *offsets, double start, double length, int32_t given);
void ts_gpu_render_vertex(TsGpuValue *encoder, double slot, TsGpuValue *buffer, double offset, double size, int32_t given);
void ts_gpu_render_index(TsGpuValue *encoder, TsGpuValue *buffer, TsString *format, double offset, double size, int32_t given);
void ts_gpu_draw(TsGpuValue *encoder, double count, double instances, double first, double first_instance);
void ts_gpu_draw_indexed(TsGpuValue *encoder, double count, double instances, double first, double base_vertex, double first_instance);
void ts_gpu_draw_indirect(TsGpuValue *encoder, TsGpuValue *buffer, double offset, int32_t indexed);
void ts_gpu_viewport(TsGpuValue *pass, double x, double y, double width, double height, double min_depth, double max_depth);
void ts_gpu_scissor(TsGpuValue *pass, double x, double y, double width, double height);
void ts_gpu_blend(TsGpuValue *pass, TsRecGPUColorRaw *color);
void ts_gpu_stencil(TsGpuValue *pass, double reference);
void ts_gpu_occlusion_begin(TsGpuValue *pass, double index);
void ts_gpu_occlusion_end(TsGpuValue *pass);
void ts_gpu_execute_bundles(TsGpuValue *pass, TsArray *bundles);
void ts_gpu_render_end(TsGpuValue *pass);
void ts_gpu_debug(TsGpuValue *encoder, int32_t op, TsString *text);
void ts_gpu_clear_buffer(TsGpuValue *encoder, TsGpuValue *buffer, double offset, double size, int32_t given);
TsGpuValue *ts_gpu_create_query(TsGpuValue *device, TsString *label, TsString *type, double count);
TsString *ts_gpu_query_type(TsGpuValue *query);
double ts_gpu_query_count(TsGpuValue *query);
void ts_gpu_resolve_queries(TsGpuValue *encoder, TsGpuValue *query, double first, double count, TsGpuValue *buffer, double offset);
TsGpuValue *ts_gpu_create_pipeline_layout(TsGpuValue *device, TsString *label, TsArray *layouts, double immediate_size);
TsGpuValue *ts_gpu_canvas(TsGpuValue *instance, double window_id);
void ts_gpu_canvas_configure(TsGpuValue *canvas, TsRecGPUCanvasConfigurationRaw *configuration);
void ts_gpu_canvas_unconfigure(TsGpuValue *canvas);
double ts_gpu_canvas_generation(TsGpuValue *canvas);
TsGpuValue *ts_gpu_canvas_texture(TsGpuValue *canvas);
TsArray *ts_gpu_features(TsGpuValue *value);
double ts_gpu_limit(TsGpuValue *value, TsString *name);
double ts_gpu_adapter_number(TsGpuValue *adapter, double field);
TsArray *ts_gpu_wgsl_features(TsGpuValue *instance);
TsGpuValue *ts_gpu_create_external_texture(TsGpuValue *device, TsGpuValue *view,
    TsString *label, double width, double height, TsString *color_space);

#endif
