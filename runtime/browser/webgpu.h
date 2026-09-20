#ifndef TS_BROWSER_WEBGPU_H
#define TS_BROWSER_WEBGPU_H

#include "host.h"

TS_WEB_IMPORT("gpu_instance") int32_t tsi_web_gpu_instance(int32_t *error);
TS_WEB_IMPORT("gpu_request_adapter") int32_t tsi_web_gpu_request_adapter(int32_t instance,
    const char *power, int32_t power_length, int32_t fallback,
    const char *level, int32_t level_length, int32_t *error);
TS_WEB_IMPORT("gpu_adapter_text") int32_t tsi_web_gpu_adapter_text(int32_t adapter, int32_t field, int32_t *error);
TS_WEB_IMPORT("gpu_adapter_fallback") int32_t tsi_web_gpu_adapter_fallback(int32_t adapter, int32_t *error);
TS_WEB_IMPORT("gpu_features") int32_t tsi_web_gpu_features(const int32_t *strings, int32_t count, int32_t *error);
TS_WEB_IMPORT("gpu_limits") int32_t tsi_web_gpu_limits(const int32_t *strings, const double *values, int32_t count, int32_t *error);
TS_WEB_IMPORT("gpu_request_device") int32_t tsi_web_gpu_request_device(int32_t adapter,
    const char *label, int32_t length, int32_t features, int32_t limits,
    const char *queue_label, int32_t queue_label_length, int32_t *error);
TS_WEB_IMPORT("gpu_queue") int32_t tsi_web_gpu_queue(int32_t device, int32_t *error);
TS_WEB_IMPORT("gpu_set_label") void tsi_web_gpu_set_label(int32_t object, const char *label, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_destroy") void tsi_web_gpu_destroy(int32_t object, int32_t *error);
TS_WEB_IMPORT("gpu_create_buffer") int32_t tsi_web_gpu_create_buffer(int32_t device,
    const char *label, int32_t length, double size, double usage, int32_t mapped, int32_t *error);
TS_WEB_IMPORT("gpu_buffer_info") double tsi_web_gpu_buffer_info(int32_t buffer, int32_t field, int32_t *error);
TS_WEB_IMPORT("gpu_map_async") int32_t tsi_web_gpu_map_async(int32_t buffer, double mode,
    double offset, double size, int32_t size_given, int32_t *error);
TS_WEB_IMPORT("gpu_mapped_range") int32_t tsi_web_gpu_mapped_range(int32_t buffer,
    double offset, double size, int32_t size_given, int32_t *error);
TS_WEB_IMPORT("gpu_range_size") double tsi_web_gpu_range_size(int32_t range, int32_t *error);
TS_WEB_IMPORT("gpu_range_copy") void tsi_web_gpu_range_copy(int32_t range, void *data,
    double size, int32_t to_host, int32_t *error);
TS_WEB_IMPORT("gpu_unmap") void tsi_web_gpu_unmap(int32_t buffer, int32_t *error);
TS_WEB_IMPORT("gpu_write_buffer") void tsi_web_gpu_write_buffer(int32_t queue, int32_t buffer,
    double offset, const void *data, double size, int32_t *error);
TS_WEB_IMPORT("gpu_create_encoder") int32_t tsi_web_gpu_create_encoder(int32_t device,
    const char *label, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_copy_buffer") void tsi_web_gpu_copy_buffer(int32_t encoder,
    int32_t source, double source_offset, int32_t destination, double destination_offset,
    double size, int32_t *error);
TS_WEB_IMPORT("gpu_finish") int32_t tsi_web_gpu_finish(int32_t encoder, const char *label, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_submit") void tsi_web_gpu_submit(int32_t queue, const int32_t *commands, int32_t count, int32_t *error);
TS_WEB_IMPORT("gpu_work_done") int32_t tsi_web_gpu_work_done(int32_t queue, int32_t *error);
TS_WEB_IMPORT("gpu_push_error_scope") void tsi_web_gpu_push_error_scope(int32_t device,
    const char *filter, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_pop_error_scope") int32_t tsi_web_gpu_pop_error_scope(int32_t device, int32_t *error);
TS_WEB_IMPORT("gpu_error_info") int32_t tsi_web_gpu_error_info(int32_t error_object, double *kind, int32_t *error);
TS_WEB_IMPORT("gpu_create_shader") int32_t tsi_web_gpu_create_shader(int32_t device,
    const char *label, int32_t label_length, const char *code, int32_t code_length, int32_t *error);
TS_WEB_IMPORT("gpu_create_compute_pipeline") int32_t tsi_web_gpu_create_compute_pipeline(int32_t device,
    const char *label, int32_t label_length, int32_t shader, const char *entry,
    int32_t entry_length, int32_t entry_given, int32_t constants, int32_t layout, int32_t *error);
TS_WEB_IMPORT("gpu_bind_group_layout") int32_t tsi_web_gpu_bind_group_layout(int32_t pipeline, double index, int32_t *error);
TS_WEB_IMPORT("gpu_create_bind_group") int32_t tsi_web_gpu_create_bind_group(int32_t device,
    const char *label, int32_t label_length, int32_t layout, const int32_t *buffers,
    const double *bindings, int32_t count, int32_t *error);
TS_WEB_IMPORT("gpu_begin_compute_pass") int32_t tsi_web_gpu_begin_compute_pass(int32_t encoder,
    const char *label, int32_t label_length, int32_t timestamps, int32_t *error);
TS_WEB_IMPORT("gpu_compute_pipeline") void tsi_web_gpu_compute_pipeline(int32_t pass, int32_t pipeline, int32_t *error);
TS_WEB_IMPORT("gpu_compute_group") void tsi_web_gpu_compute_group(int32_t pass, double index,
    int32_t group, const uint32_t *offsets, int32_t count, double start, double length, int32_t *error);
TS_WEB_IMPORT("gpu_dispatch") void tsi_web_gpu_dispatch(int32_t pass, double x, double y, double z, int32_t *error);
TS_WEB_IMPORT("gpu_dispatch_indirect") void tsi_web_gpu_dispatch_indirect(int32_t pass,
    int32_t buffer, double offset, int32_t *error);
TS_WEB_IMPORT("gpu_compute_end") void tsi_web_gpu_compute_end(int32_t pass, int32_t *error);
TS_WEB_IMPORT("gpu_create_texture") int32_t tsi_web_gpu_create_texture(int32_t device,
    const int32_t *text, const double *numbers, int32_t view_formats, int32_t *error);
TS_WEB_IMPORT("gpu_texture_view") int32_t tsi_web_gpu_texture_view(int32_t texture,
    const int32_t *text, const double *numbers, int32_t *error);
TS_WEB_IMPORT("gpu_create_sampler") int32_t tsi_web_gpu_create_sampler(int32_t device,
    const int32_t *text, const double *numbers, int32_t *error);
TS_WEB_IMPORT("gpu_texture_number") double tsi_web_gpu_texture_number(int32_t texture, int32_t field, int32_t *error);
TS_WEB_IMPORT("gpu_texture_text") int32_t tsi_web_gpu_texture_text(int32_t texture, int32_t field, int32_t *error);
TS_WEB_IMPORT("gpu_copy_buffer_texture") void tsi_web_gpu_copy_buffer_texture(int32_t encoder,
    int32_t buffer, int32_t texture, const char *aspect, int32_t aspect_length,
    const double *numbers, int32_t to_texture, int32_t *error);
TS_WEB_IMPORT("gpu_copy_texture") void tsi_web_gpu_copy_texture(int32_t encoder,
    int32_t source, int32_t destination, const int32_t *aspects, const double *numbers, int32_t *error);
TS_WEB_IMPORT("gpu_write_texture") void tsi_web_gpu_write_texture(int32_t queue,
    int32_t texture, const char *aspect, int32_t aspect_length, const double *numbers,
    const void *data, double data_length, int32_t *error);
TS_WEB_IMPORT("gpu_descriptor_new") int32_t tsi_web_gpu_descriptor_new(int32_t array, int32_t *error);
TS_WEB_IMPORT("gpu_descriptor_number") void tsi_web_gpu_descriptor_number(int32_t object,
    const char *key, int32_t key_length, double value, int32_t *error);
TS_WEB_IMPORT("gpu_descriptor_boolean") void tsi_web_gpu_descriptor_boolean(int32_t object,
    const char *key, int32_t key_length, int32_t value, int32_t *error);
TS_WEB_IMPORT("gpu_descriptor_text") void tsi_web_gpu_descriptor_text(int32_t object,
    const char *key, int32_t key_length, const char *value, int32_t value_length, int32_t *error);
TS_WEB_IMPORT("gpu_descriptor_object") void tsi_web_gpu_descriptor_object(int32_t object,
    const char *key, int32_t key_length, int32_t child, int32_t *error);
TS_WEB_IMPORT("gpu_descriptor_push") void tsi_web_gpu_descriptor_push(int32_t array, int32_t child, int32_t *error);
TS_WEB_IMPORT("gpu_descriptor_push_text") void tsi_web_gpu_descriptor_push_text(int32_t array, const char *value, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_create_render_pipeline") int32_t tsi_web_gpu_create_render_pipeline(int32_t device, int32_t descriptor, int32_t *error);
TS_WEB_IMPORT("gpu_begin_render_pass") int32_t tsi_web_gpu_begin_render_pass(int32_t encoder, int32_t descriptor, int32_t *error);
TS_WEB_IMPORT("gpu_create_bundle_encoder") int32_t tsi_web_gpu_create_bundle_encoder(int32_t device, int32_t descriptor, int32_t *error);
TS_WEB_IMPORT("gpu_finish_bundle") int32_t tsi_web_gpu_finish_bundle(int32_t encoder, const char *label, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_render_set_pipeline") void tsi_web_gpu_render_set_pipeline(int32_t encoder, int32_t pipeline, int32_t *error);
TS_WEB_IMPORT("gpu_render_set_group") void tsi_web_gpu_render_set_group(int32_t encoder,
    double index, int32_t group, const uint32_t *offsets, int32_t count, double start, double length, int32_t *error);
TS_WEB_IMPORT("gpu_render_vertex") void tsi_web_gpu_render_vertex(int32_t encoder,
    double slot, int32_t buffer, double offset, double size, int32_t given, int32_t *error);
TS_WEB_IMPORT("gpu_render_index") void tsi_web_gpu_render_index(int32_t encoder, int32_t buffer,
    const char *format, int32_t length, double offset, double size, int32_t given, int32_t *error);
TS_WEB_IMPORT("gpu_draw") void tsi_web_gpu_draw(int32_t encoder, double count, double instances,
    double first, double first_instance, int32_t *error);
TS_WEB_IMPORT("gpu_draw_indexed") void tsi_web_gpu_draw_indexed(int32_t encoder, double count,
    double instances, double first, double base_vertex, double first_instance, int32_t *error);
TS_WEB_IMPORT("gpu_draw_indirect") void tsi_web_gpu_draw_indirect(int32_t encoder,
    int32_t buffer, double offset, int32_t indexed, int32_t *error);
TS_WEB_IMPORT("gpu_viewport") void tsi_web_gpu_viewport(int32_t pass, double x, double y,
    double width, double height, double min_depth, double max_depth, int32_t *error);
TS_WEB_IMPORT("gpu_scissor") void tsi_web_gpu_scissor(int32_t pass, double x, double y,
    double width, double height, int32_t *error);
TS_WEB_IMPORT("gpu_blend") void tsi_web_gpu_blend(int32_t pass, double r, double g, double b, double a, int32_t *error);
TS_WEB_IMPORT("gpu_stencil") void tsi_web_gpu_stencil(int32_t pass, double reference, int32_t *error);
TS_WEB_IMPORT("gpu_occlusion_begin") void tsi_web_gpu_occlusion_begin(int32_t pass, double index, int32_t *error);
TS_WEB_IMPORT("gpu_occlusion_end") void tsi_web_gpu_occlusion_end(int32_t pass, int32_t *error);
TS_WEB_IMPORT("gpu_execute_bundles") void tsi_web_gpu_execute_bundles(int32_t pass, const int32_t *bundles, int32_t count, int32_t *error);
TS_WEB_IMPORT("gpu_render_end") void tsi_web_gpu_render_end(int32_t pass, int32_t *error);
TS_WEB_IMPORT("gpu_debug") void tsi_web_gpu_debug(int32_t encoder, int32_t op, const char *text, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_clear_buffer") void tsi_web_gpu_clear_buffer(int32_t encoder,
    int32_t buffer, double offset, double size, int32_t given, int32_t *error);
TS_WEB_IMPORT("gpu_create_query") int32_t tsi_web_gpu_create_query(int32_t device,
    const char *label, int32_t label_length, const char *type, int32_t type_length, double count, int32_t *error);
TS_WEB_IMPORT("gpu_query_type") int32_t tsi_web_gpu_query_type(int32_t query, int32_t *error);
TS_WEB_IMPORT("gpu_query_count") double tsi_web_gpu_query_count(int32_t query, int32_t *error);
TS_WEB_IMPORT("gpu_resolve_queries") void tsi_web_gpu_resolve_queries(int32_t encoder,
    int32_t query, double first, double count, int32_t buffer, double offset, int32_t *error);
TS_WEB_IMPORT("gpu_create_pipeline_layout") int32_t tsi_web_gpu_create_pipeline_layout(int32_t device,
    const char *label, int32_t label_length, const int32_t *layouts, int32_t count, double immediate_size, int32_t *error);
TS_WEB_IMPORT("gpu_import_external_texture") int32_t tsi_web_gpu_import_external_texture(int32_t device,
    int32_t source, const char *label, int32_t label_length, const char *color_space, int32_t color_space_length, int32_t *error);
TS_WEB_IMPORT("gpu_copy_external_image") void tsi_web_gpu_copy_external_image(int32_t queue,
    int32_t source, int32_t destination, int32_t size, int32_t *error);
TS_WEB_IMPORT("gpu_set_immediates") void tsi_web_gpu_set_immediates(int32_t encoder, double offset, const void *data, double size, int32_t *error);
TS_WEB_IMPORT("gpu_on_uncaptured") void tsi_web_gpu_on_uncaptured(int32_t device, int32_t on, int32_t *error);
TS_WEB_IMPORT("gpu_device_lost") int32_t tsi_web_gpu_device_lost(int32_t device, int32_t *error);
TS_WEB_IMPORT("gpu_device_lost_info") int32_t tsi_web_gpu_device_lost_info(int32_t info, int32_t *error);
TS_WEB_IMPORT("gpu_create_bind_group_layout") int32_t tsi_web_gpu_create_bind_group_layout(int32_t device, int32_t descriptor, int32_t *error);
TS_WEB_IMPORT("gpu_feature_names") int32_t tsi_web_gpu_feature_names(int32_t handle, int32_t wgsl, int32_t *error);
TS_WEB_IMPORT("gpu_limit") double tsi_web_gpu_limit(int32_t handle, const char *name, int32_t length, int32_t *error);
TS_WEB_IMPORT("gpu_adapter_number") double tsi_web_gpu_adapter_number(int32_t adapter, int32_t field, int32_t *error);
TS_WEB_IMPORT("gpu_preferred_format") int32_t tsi_web_gpu_preferred_format(int32_t instance, int32_t *error);
TS_WEB_IMPORT("gpu_shader_info") int32_t tsi_web_gpu_shader_info(int32_t shader, int32_t *error);
TS_WEB_IMPORT("gpu_shader_message_count") double tsi_web_gpu_shader_message_count(int32_t info, int32_t *error);
TS_WEB_IMPORT("gpu_shader_message") int32_t tsi_web_gpu_shader_message(int32_t info, double index,
    double *numbers, int32_t *error);
TS_WEB_IMPORT("gpu_render_pipeline_async") int32_t tsi_web_gpu_render_pipeline_async(int32_t device,
    int32_t descriptor, int32_t *error);
TS_WEB_IMPORT("gpu_compute_pipeline_async") int32_t tsi_web_gpu_compute_pipeline_async(int32_t device,
    int32_t descriptor, int32_t *error);
TS_WEB_IMPORT("gpu_pipeline_result") int32_t tsi_web_gpu_pipeline_result(int32_t result, int32_t *pipeline, int32_t *error);
TS_WEB_IMPORT("gpu_canvas") int32_t tsi_web_gpu_canvas(int32_t window_owner, int32_t *error);
TS_WEB_IMPORT("gpu_canvas_configure") void tsi_web_gpu_canvas_configure(int32_t canvas, int32_t descriptor, int32_t *error);
TS_WEB_IMPORT("gpu_canvas_unconfigure") void tsi_web_gpu_canvas_unconfigure(int32_t canvas, int32_t *error);
TS_WEB_IMPORT("gpu_canvas_generation") double tsi_web_gpu_canvas_generation(int32_t canvas, int32_t *error);
TS_WEB_IMPORT("gpu_canvas_texture") int32_t tsi_web_gpu_canvas_texture(int32_t canvas, int32_t *error);
TS_WEB_IMPORT("gpu_canvas_drop") void tsi_web_gpu_canvas_drop(int32_t canvas, int32_t *error);

#endif
