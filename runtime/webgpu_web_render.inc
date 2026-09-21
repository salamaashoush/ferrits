typedef struct GpuDescriptorHandle {
  struct GpuDescriptorHandle *next;
  int32_t handle;
} GpuDescriptorHandle;

typedef struct {
  GpuDescriptorHandle *handles;
  void *error;
} GpuDescriptorArena;

static bool gpu_present(const void *value) { return value && value != tsi_null; }

static void gpu_descriptor_error(GpuDescriptorArena *arena, int32_t error) {
  if (!error) return;
  void *value = tsi_js_error(error);
  if (arena->error) tsi_error_ops->drop(value);
  else arena->error = value;
}

static void gpu_descriptor_invalid(GpuDescriptorArena *arena, const char *message) {
  if (!arena->error) arena->error = tsi_error_named("TypeError", message);
}

static void gpu_descriptor_finish(GpuDescriptorArena *arena, int32_t error) {
  gpu_descriptor_error(arena, error);
  while (arena->handles) {
    GpuDescriptorHandle *entry = arena->handles;
    arena->handles = entry->next;
    tsi_web_js_drop(entry->handle);
    tsi_bump_free(entry, sizeof(*entry));
  }
  if (arena->error) ts_throw(arena->error, tsi_error_ops);
}

static int32_t gpu_descriptor_new(GpuDescriptorArena *arena, bool array) {
  if (arena->error) return 0;
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_descriptor_new(array, &error);
  gpu_descriptor_error(arena, error);
  if (arena->error) return 0;
  GpuDescriptorHandle *entry = tsi_bump_k(sizeof(*entry), TS_K_MISC);
  *entry = (GpuDescriptorHandle){.next = arena->handles, .handle = handle};
  arena->handles = entry;
  return handle;
}

static void gpu_descriptor_number(GpuDescriptorArena *arena, int32_t object, const char *key, double value) {
  if (arena->error) return;
  int32_t error = 0;
  tsi_web_gpu_descriptor_number(object, key, (int32_t)strlen(key), value, &error);
  gpu_descriptor_error(arena, error);
}

static void gpu_descriptor_boolean(GpuDescriptorArena *arena, int32_t object, const char *key, bool value) {
  if (arena->error) return;
  int32_t error = 0;
  tsi_web_gpu_descriptor_boolean(object, key, (int32_t)strlen(key), value, &error);
  gpu_descriptor_error(arena, error);
}

static bool gpu_descriptor_string(GpuDescriptorArena *arena, TsString *value) {
  if (arena->error) return false;
  if (!gpu_present(value) || value->len > INT32_MAX) {
    gpu_descriptor_invalid(arena, "invalid GPU descriptor string");
    return false;
  }
  return true;
}

static void gpu_descriptor_text(GpuDescriptorArena *arena, int32_t object, const char *key, TsString *value) {
  if (!gpu_descriptor_string(arena, value)) return;
  int32_t error = 0;
  tsi_web_gpu_descriptor_text(object, key, (int32_t)strlen(key), tsi_bytes(value), (int32_t)value->len, &error);
  gpu_descriptor_error(arena, error);
}

static void gpu_descriptor_optional_text(GpuDescriptorArena *arena, int32_t object, const char *key, TsString *value) {
  if (gpu_present(value) && value->len) gpu_descriptor_text(arena, object, key, value);
}

static void gpu_descriptor_object(GpuDescriptorArena *arena, int32_t object, const char *key, int32_t value) {
  if (arena->error) return;
  int32_t error = 0;
  tsi_web_gpu_descriptor_object(object, key, (int32_t)strlen(key), value, &error);
  gpu_descriptor_error(arena, error);
}

static void gpu_descriptor_push(GpuDescriptorArena *arena, int32_t array, int32_t value) {
  if (arena->error) return;
  int32_t error = 0;
  tsi_web_gpu_descriptor_push(array, value, &error);
  gpu_descriptor_error(arena, error);
}

static int32_t gpu_descriptor_gpu(GpuDescriptorArena *arena, TsGpuValue *value, TsiGpuKind kind) {
  if (arena->error) return 0;
  if (!gpu_present(value) || value->kind != TS_OBJ_GPU || value->type != kind) {
    gpu_descriptor_invalid(arena, "incompatible GPU descriptor resource");
    return 0;
  }
  return tsi_js_idx(value->object);
}

static bool gpu_descriptor_array(GpuDescriptorArena *arena, TsArray *array, int64_t size) {
  if (arena->error) return false;
  if (!gpu_present(array) || array->len < 0 || array->elem_size != size) {
    gpu_descriptor_invalid(arena, "invalid GPU descriptor array storage");
    return false;
  }
  return true;
}

static int32_t gpu_descriptor_constants(GpuDescriptorArena *arena, TsArray *names, TsArray *values) {
  int32_t out = gpu_descriptor_new(arena, false);
  if (!gpu_descriptor_array(arena, names, TS_PTR) || !gpu_descriptor_array(arena, values, sizeof(double))) return out;
  if (names->len != values->len) {
    gpu_descriptor_invalid(arena, "GPU constant names and values differ in length");
    return out;
  }
  for (int64_t i = 0; i < names->len && !arena->error; i++) {
    TsString *name = ts_load_ptr(names->data + i * TS_PTR);
    if (!gpu_descriptor_string(arena, name)) break;
    double number;
    memcpy(&number, values->data + i * (int64_t)sizeof(double), sizeof(number));
    int32_t error = 0;
    tsi_web_gpu_descriptor_number(out, tsi_bytes(name), (int32_t)name->len, number, &error);
    gpu_descriptor_error(arena, error);
  }
  return out;
}

#define GPU_DESC_NUMBER(arena, object, record, field) gpu_descriptor_number(arena, object, #field, (record)->field)
#define GPU_DESC_BOOLEAN(arena, object, record, field) gpu_descriptor_boolean(arena, object, #field, (record)->field)
#define GPU_DESC_TEXT(arena, object, record, field) gpu_descriptor_text(arena, object, #field, (record)->field)
#define GPU_DESC_OPTIONAL_TEXT(arena, object, record, field) gpu_descriptor_optional_text(arena, object, #field, (record)->field)

// `createBindGroupLayout`, whose entries carry one resource each: `kind` says
// which, exactly as the native side reads it.
TsGpuValue *ts_gpu_create_bind_group_layout(TsGpuValue *device, TsString *label, TsArray *entries) {
  int32_t parent = gpu_handle(device, TSI_GPU_DEVICE);
  GpuDescriptorArena arena = {0};
  int32_t descriptor = gpu_descriptor_new(&arena, false);
  gpu_descriptor_text(&arena, descriptor, "label", label);
  int32_t list = gpu_descriptor_new(&arena, true);
  if (gpu_descriptor_array(&arena, entries, TS_PTR)) {
    for (int64_t i = 0; i < entries->len && !arena.error; i++) {
      TsRecGPUBindGroupLayoutEntryRaw *source = ts_load_ptr(entries->data + i * TS_PTR);
      if (!gpu_present(source)) {
        gpu_descriptor_invalid(&arena, "GPU bind group layout entry is required");
        break;
      }
      int32_t item = gpu_descriptor_new(&arena, false);
      GPU_DESC_NUMBER(&arena, item, source, binding);
      GPU_DESC_NUMBER(&arena, item, source, visibility);
      int32_t resource = gpu_descriptor_new(&arena, false);
      switch ((int)source->kind) {
        case 0:
          gpu_descriptor_text(&arena, resource, "type", source->bufferType);
          gpu_descriptor_boolean(&arena, resource, "hasDynamicOffset", source->hasDynamicOffset);
          gpu_descriptor_number(&arena, resource, "minBindingSize", source->minBindingSize);
          gpu_descriptor_object(&arena, item, "buffer", resource);
          break;
        case 1:
          gpu_descriptor_text(&arena, resource, "type", source->samplerType);
          gpu_descriptor_object(&arena, item, "sampler", resource);
          break;
        case 2:
          gpu_descriptor_text(&arena, resource, "sampleType", source->sampleType);
          gpu_descriptor_text(&arena, resource, "viewDimension", source->viewDimension);
          gpu_descriptor_boolean(&arena, resource, "multisampled", source->multisampled);
          gpu_descriptor_object(&arena, item, "texture", resource);
          break;
        case 3:
          gpu_descriptor_text(&arena, resource, "access", source->access);
          gpu_descriptor_text(&arena, resource, "format", source->format);
          gpu_descriptor_text(&arena, resource, "viewDimension", source->viewDimension);
          gpu_descriptor_object(&arena, item, "storageTexture", resource);
          break;
        case 4:
          gpu_descriptor_object(&arena, item, "externalTexture", resource);
          break;
        default:
          gpu_descriptor_invalid(&arena, "Invalid WebGPU binding layout resource");
          break;
      }
      gpu_descriptor_push(&arena, list, item);
    }
  }
  gpu_descriptor_object(&arena, descriptor, "entries", list);
  int32_t error = 0;
  int32_t handle = arena.error ? 0 : tsi_web_gpu_create_bind_group_layout(parent, descriptor, &error);
  gpu_descriptor_finish(&arena, error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_BIND_GROUP_LAYOUT, device);
}

static int32_t gpu_descriptor_vertex(GpuDescriptorArena *arena, TsRecGPUVertexStateRaw *vertex) {
  int32_t out = gpu_descriptor_new(arena, false);
  if (!gpu_present(vertex)) { gpu_descriptor_invalid(arena, "GPU vertex state is required"); return out; }
  gpu_descriptor_object(arena, out, "module", gpu_descriptor_gpu(arena, vertex->module, TSI_GPU_SHADER));
  if (vertex->hasEntryPoint) GPU_DESC_TEXT(arena, out, vertex, entryPoint);
  gpu_descriptor_object(arena, out, "constants", gpu_descriptor_constants(arena, vertex->constantNames, vertex->constantValues));
  int32_t buffers = gpu_descriptor_new(arena, true);
  if (gpu_descriptor_array(arena, vertex->buffers, TS_PTR)) {
    for (int64_t i = 0; i < vertex->buffers->len && !arena->error; i++) {
      TsRecGPUVertexBufferLayoutRaw *buffer = ts_load_ptr(vertex->buffers->data + i * TS_PTR);
      if (!gpu_present(buffer)) { gpu_descriptor_push(arena, buffers, 0); continue; }
      int32_t layout = gpu_descriptor_new(arena, false);
      GPU_DESC_NUMBER(arena, layout, buffer, arrayStride);
      GPU_DESC_TEXT(arena, layout, buffer, stepMode);
      int32_t attributes = gpu_descriptor_new(arena, true);
      if (gpu_descriptor_array(arena, buffer->attributes, TS_PTR)) {
        for (int64_t j = 0; j < buffer->attributes->len && !arena->error; j++) {
          TsRecGPUVertexAttributeRaw *attribute = ts_load_ptr(buffer->attributes->data + j * TS_PTR);
          if (!gpu_present(attribute)) { gpu_descriptor_invalid(arena, "GPU vertex attribute is required"); break; }
          int32_t item = gpu_descriptor_new(arena, false);
          GPU_DESC_TEXT(arena, item, attribute, format);
          GPU_DESC_NUMBER(arena, item, attribute, offset);
          GPU_DESC_NUMBER(arena, item, attribute, shaderLocation);
          gpu_descriptor_push(arena, attributes, item);
        }
      }
      gpu_descriptor_object(arena, layout, "attributes", attributes);
      gpu_descriptor_push(arena, buffers, layout);
    }
  }
  gpu_descriptor_object(arena, out, "buffers", buffers);
  return out;
}

static int32_t gpu_descriptor_blend_component(GpuDescriptorArena *arena, TsRecGPUBlendComponentRaw *component) {
  int32_t out = gpu_descriptor_new(arena, false);
  if (!gpu_present(component)) return out;
  GPU_DESC_TEXT(arena, out, component, operation);
  GPU_DESC_TEXT(arena, out, component, srcFactor);
  GPU_DESC_TEXT(arena, out, component, dstFactor);
  return out;
}

static int32_t gpu_descriptor_fragment(GpuDescriptorArena *arena, TsRecGPUFragmentStateRaw *fragment) {
  int32_t out = gpu_descriptor_new(arena, false);
  gpu_descriptor_object(arena, out, "module", gpu_descriptor_gpu(arena, fragment->module, TSI_GPU_SHADER));
  if (fragment->hasEntryPoint) GPU_DESC_TEXT(arena, out, fragment, entryPoint);
  gpu_descriptor_object(arena, out, "constants", gpu_descriptor_constants(arena, fragment->constantNames, fragment->constantValues));
  int32_t targets = gpu_descriptor_new(arena, true);
  if (gpu_descriptor_array(arena, fragment->targets, TS_PTR)) {
    for (int64_t i = 0; i < fragment->targets->len && !arena->error; i++) {
      TsRecGPUColorTargetStateRaw *target = ts_load_ptr(fragment->targets->data + i * TS_PTR);
      if (!gpu_present(target)) { gpu_descriptor_push(arena, targets, 0); continue; }
      int32_t item = gpu_descriptor_new(arena, false);
      GPU_DESC_TEXT(arena, item, target, format);
      GPU_DESC_NUMBER(arena, item, target, writeMask);
      if (gpu_present(target->blend)) {
        int32_t blend = gpu_descriptor_new(arena, false);
        gpu_descriptor_object(arena, blend, "color", gpu_descriptor_blend_component(arena, target->blend->color));
        gpu_descriptor_object(arena, blend, "alpha", gpu_descriptor_blend_component(arena, target->blend->alpha));
        gpu_descriptor_object(arena, item, "blend", blend);
      }
      gpu_descriptor_push(arena, targets, item);
    }
  }
  gpu_descriptor_object(arena, out, "targets", targets);
  return out;
}

static int32_t gpu_descriptor_stencil(GpuDescriptorArena *arena, TsRecGPUStencilFaceStateRaw *stencil) {
  int32_t out = gpu_descriptor_new(arena, false);
  if (!gpu_present(stencil)) return out;
  GPU_DESC_TEXT(arena, out, stencil, compare);
  GPU_DESC_TEXT(arena, out, stencil, failOp);
  GPU_DESC_TEXT(arena, out, stencil, depthFailOp);
  GPU_DESC_TEXT(arena, out, stencil, passOp);
  return out;
}

static int32_t gpu_descriptor_depth_stencil(GpuDescriptorArena *arena, TsRecGPUDepthStencilStateRaw *depth) {
  int32_t out = gpu_descriptor_new(arena, false);
  GPU_DESC_TEXT(arena, out, depth, format);
  if (depth->hasDepthWriteEnabled) GPU_DESC_BOOLEAN(arena, out, depth, depthWriteEnabled);
  GPU_DESC_OPTIONAL_TEXT(arena, out, depth, depthCompare);
  gpu_descriptor_object(arena, out, "stencilFront", gpu_descriptor_stencil(arena, depth->stencilFront));
  gpu_descriptor_object(arena, out, "stencilBack", gpu_descriptor_stencil(arena, depth->stencilBack));
  GPU_DESC_NUMBER(arena, out, depth, stencilReadMask);
  GPU_DESC_NUMBER(arena, out, depth, stencilWriteMask);
  GPU_DESC_NUMBER(arena, out, depth, depthBias);
  GPU_DESC_NUMBER(arena, out, depth, depthBiasSlopeScale);
  GPU_DESC_NUMBER(arena, out, depth, depthBiasClamp);
  return out;
}

static int32_t gpu_descriptor_render_pipeline(GpuDescriptorArena *arena, TsRecGPURenderPipelineDescriptorRaw *pipeline) {
  int32_t out = gpu_descriptor_new(arena, false);
  GPU_DESC_TEXT(arena, out, pipeline, label);
  if (gpu_present(pipeline->layout)) {
    gpu_descriptor_object(arena, out, "layout", gpu_descriptor_gpu(arena, pipeline->layout, TSI_GPU_PIPELINE_LAYOUT));
  } else if (!arena->error) {
    int32_t error = 0;
    tsi_web_gpu_descriptor_text(out, "layout", 6, "auto", 4, &error);
    gpu_descriptor_error(arena, error);
  }
  gpu_descriptor_object(arena, out, "vertex", gpu_descriptor_vertex(arena, pipeline->vertex));
  if (gpu_present(pipeline->fragment))
    gpu_descriptor_object(arena, out, "fragment", gpu_descriptor_fragment(arena, pipeline->fragment));
  if (gpu_present(pipeline->primitive)) {
    TsRecGPUPrimitiveStateRaw *primitive = pipeline->primitive;
    int32_t item = gpu_descriptor_new(arena, false);
    GPU_DESC_TEXT(arena, item, primitive, topology);
    GPU_DESC_OPTIONAL_TEXT(arena, item, primitive, stripIndexFormat);
    GPU_DESC_TEXT(arena, item, primitive, frontFace);
    GPU_DESC_TEXT(arena, item, primitive, cullMode);
    GPU_DESC_BOOLEAN(arena, item, primitive, unclippedDepth);
    gpu_descriptor_object(arena, out, "primitive", item);
  }
  if (gpu_present(pipeline->multisample)) {
    TsRecGPUMultisampleStateRaw *multisample = pipeline->multisample;
    int32_t item = gpu_descriptor_new(arena, false);
    GPU_DESC_NUMBER(arena, item, multisample, count);
    GPU_DESC_NUMBER(arena, item, multisample, mask);
    GPU_DESC_BOOLEAN(arena, item, multisample, alphaToCoverageEnabled);
    gpu_descriptor_object(arena, out, "multisample", item);
  }
  if (gpu_present(pipeline->depthStencil))
    gpu_descriptor_object(arena, out, "depthStencil", gpu_descriptor_depth_stencil(arena, pipeline->depthStencil));
  return out;
}

static int32_t gpu_descriptor_timestamps(GpuDescriptorArena *arena, TsRecGPUTimestampWritesRaw *timestamps) {
  int32_t out = gpu_descriptor_new(arena, false);
  gpu_descriptor_object(arena, out, "querySet", gpu_descriptor_gpu(arena, timestamps->querySet, TSI_GPU_QUERY_SET));
  if (timestamps->hasBeginning) GPU_DESC_NUMBER(arena, out, timestamps, beginningOfPassWriteIndex);
  if (timestamps->hasEnd) GPU_DESC_NUMBER(arena, out, timestamps, endOfPassWriteIndex);
  return out;
}

static int32_t gpu_descriptor_color(GpuDescriptorArena *arena, TsRecGPUColorRaw *color) {
  int32_t out = gpu_descriptor_new(arena, false);
  GPU_DESC_NUMBER(arena, out, color, r);
  GPU_DESC_NUMBER(arena, out, color, g);
  GPU_DESC_NUMBER(arena, out, color, b);
  GPU_DESC_NUMBER(arena, out, color, a);
  return out;
}

static int32_t gpu_descriptor_render_pass(GpuDescriptorArena *arena, TsRecGPURenderPassDescriptorRaw *pass) {
  int32_t out = gpu_descriptor_new(arena, false);
  GPU_DESC_TEXT(arena, out, pass, label);
  GPU_DESC_NUMBER(arena, out, pass, maxDrawCount);
  int32_t colors = gpu_descriptor_new(arena, true);
  if (gpu_descriptor_array(arena, pass->colorAttachments, TS_PTR)) {
    for (int64_t i = 0; i < pass->colorAttachments->len && !arena->error; i++) {
      TsRecGPURenderPassColorRaw *color = ts_load_ptr(pass->colorAttachments->data + i * TS_PTR);
      if (!gpu_present(color)) { gpu_descriptor_push(arena, colors, 0); continue; }
      int32_t item = gpu_descriptor_new(arena, false);
      gpu_descriptor_object(arena, item, "view", gpu_descriptor_gpu(arena, color->view, TSI_GPU_TEXTURE_VIEW));
      if (gpu_present(color->resolveTarget))
        gpu_descriptor_object(arena, item, "resolveTarget", gpu_descriptor_gpu(arena, color->resolveTarget, TSI_GPU_TEXTURE_VIEW));
      if (color->hasDepthSlice) GPU_DESC_NUMBER(arena, item, color, depthSlice);
      if (gpu_present(color->clearValue))
        gpu_descriptor_object(arena, item, "clearValue", gpu_descriptor_color(arena, color->clearValue));
      GPU_DESC_TEXT(arena, item, color, loadOp);
      GPU_DESC_TEXT(arena, item, color, storeOp);
      gpu_descriptor_push(arena, colors, item);
    }
  }
  gpu_descriptor_object(arena, out, "colorAttachments", colors);
  if (gpu_present(pass->depthStencilAttachment)) {
    TsRecGPURenderPassDepthStencilRaw *depth = pass->depthStencilAttachment;
    int32_t item = gpu_descriptor_new(arena, false);
    gpu_descriptor_object(arena, item, "view", gpu_descriptor_gpu(arena, depth->view, TSI_GPU_TEXTURE_VIEW));
    if (depth->hasDepthClearValue) GPU_DESC_NUMBER(arena, item, depth, depthClearValue);
    GPU_DESC_OPTIONAL_TEXT(arena, item, depth, depthLoadOp);
    GPU_DESC_OPTIONAL_TEXT(arena, item, depth, depthStoreOp);
    GPU_DESC_BOOLEAN(arena, item, depth, depthReadOnly);
    GPU_DESC_NUMBER(arena, item, depth, stencilClearValue);
    GPU_DESC_OPTIONAL_TEXT(arena, item, depth, stencilLoadOp);
    GPU_DESC_OPTIONAL_TEXT(arena, item, depth, stencilStoreOp);
    GPU_DESC_BOOLEAN(arena, item, depth, stencilReadOnly);
    gpu_descriptor_object(arena, out, "depthStencilAttachment", item);
  }
  if (gpu_present(pass->occlusionQuerySet))
    gpu_descriptor_object(arena, out, "occlusionQuerySet", gpu_descriptor_gpu(arena, pass->occlusionQuerySet, TSI_GPU_QUERY_SET));
  if (gpu_present(pass->timestampWrites))
    gpu_descriptor_object(arena, out, "timestampWrites", gpu_descriptor_timestamps(arena, pass->timestampWrites));
  return out;
}

static int32_t gpu_descriptor_bundle_encoder(GpuDescriptorArena *arena, TsRecGPURenderBundleEncoderDescriptorRaw *bundle) {
  int32_t out = gpu_descriptor_new(arena, false);
  GPU_DESC_TEXT(arena, out, bundle, label);
  GPU_DESC_NUMBER(arena, out, bundle, sampleCount);
  GPU_DESC_BOOLEAN(arena, out, bundle, depthReadOnly);
  GPU_DESC_BOOLEAN(arena, out, bundle, stencilReadOnly);
  GPU_DESC_OPTIONAL_TEXT(arena, out, bundle, depthStencilFormat);
  int32_t formats = gpu_descriptor_new(arena, true);
  if (gpu_descriptor_array(arena, bundle->colorFormats, TS_PTR)) {
    for (int64_t i = 0; i < bundle->colorFormats->len && !arena->error; i++) {
      TsString *format = ts_load_ptr(bundle->colorFormats->data + i * TS_PTR);
      if (!gpu_present(format)) { gpu_descriptor_push(arena, formats, 0); continue; }
      if (!gpu_descriptor_string(arena, format)) break;
      int32_t error = 0;
      tsi_web_gpu_descriptor_push_text(formats, tsi_bytes(format), (int32_t)format->len, &error);
      gpu_descriptor_error(arena, error);
    }
  }
  gpu_descriptor_object(arena, out, "colorFormats", formats);
  return out;
}

#undef GPU_DESC_NUMBER
#undef GPU_DESC_BOOLEAN
#undef GPU_DESC_TEXT
#undef GPU_DESC_OPTIONAL_TEXT

TsGpuValue *ts_gpu_create_render_pipeline(TsGpuValue *device, TsRecGPURenderPipelineDescriptorRaw *descriptor) {
  int32_t parent = gpu_handle(device, TSI_GPU_DEVICE);
  if (!gpu_present(descriptor)) tsi_throw_named("TypeError", "GPU render pipeline descriptor is required");
  GpuDescriptorArena arena = {0};
  int32_t object = gpu_descriptor_render_pipeline(&arena, descriptor);
  int32_t error = 0;
  int32_t handle = arena.error ? 0 : tsi_web_gpu_create_render_pipeline(parent, object, &error);
  gpu_descriptor_finish(&arena, error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_RENDER_PIPELINE, device);
}

TsGpuValue *ts_gpu_begin_render_pass(TsGpuValue *encoder, TsRecGPURenderPassDescriptorRaw *descriptor) {
  int32_t parent = gpu_handle(encoder, TSI_GPU_ENCODER);
  if (!gpu_present(descriptor)) tsi_throw_named("TypeError", "GPU render pass descriptor is required");
  GpuDescriptorArena arena = {0};
  int32_t object = gpu_descriptor_render_pass(&arena, descriptor);
  int32_t error = 0;
  int32_t handle = arena.error ? 0 : tsi_web_gpu_begin_render_pass(parent, object, &error);
  gpu_descriptor_finish(&arena, error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_RENDER_PASS, encoder);
}

TsGpuValue *ts_gpu_create_bundle_encoder(TsGpuValue *device, TsRecGPURenderBundleEncoderDescriptorRaw *descriptor) {
  int32_t parent = gpu_handle(device, TSI_GPU_DEVICE);
  if (!gpu_present(descriptor)) tsi_throw_named("TypeError", "GPU render bundle descriptor is required");
  GpuDescriptorArena arena = {0};
  int32_t object = gpu_descriptor_bundle_encoder(&arena, descriptor);
  int32_t error = 0;
  int32_t handle = arena.error ? 0 : tsi_web_gpu_create_bundle_encoder(parent, object, &error);
  gpu_descriptor_finish(&arena, error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_BUNDLE_ENCODER, device);
}

TsGpuValue *ts_gpu_finish_bundle(TsGpuValue *encoder, TsString *label) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_finish_bundle(gpu_handle(encoder, TSI_GPU_BUNDLE_ENCODER),
      tsi_bytes(label), (int32_t)label->len, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_BUNDLE, encoder->parent);
}

static int32_t gpu_render_handle(TsGpuValue *encoder) {
  if (!gpu_present(encoder) || encoder->kind != TS_OBJ_GPU
      || (encoder->type != TSI_GPU_RENDER_PASS && encoder->type != TSI_GPU_BUNDLE_ENCODER))
    tsi_throw_named("TypeError", "expected a GPU render pass or bundle encoder");
  return tsi_js_idx(encoder->object);
}

void ts_gpu_render_set_pipeline(TsGpuValue *encoder, TsGpuValue *pipeline) {
  int32_t error = 0;
  tsi_web_gpu_render_set_pipeline(gpu_render_handle(encoder), gpu_handle(pipeline, TSI_GPU_RENDER_PIPELINE), &error);
  tsi_js_check(error);
}

void ts_gpu_render_set_group(TsGpuValue *encoder, double index, TsGpuValue *group,
    TsArray *offsets, double start, double length, int32_t given) {
  int32_t encoder_handle = gpu_render_handle(encoder);
  int32_t group_handle = gpu_present(group) ? gpu_handle(group, TSI_GPU_BIND_GROUP) : 0;
  // The call named no offsets, so there is nothing to read a range out of.
  if (!given) {
    int32_t none = 0;
    tsi_web_gpu_render_set_group(encoder_handle, index, group_handle, NULL, 0, 0, 0, &none);
    tsi_js_check(none);
    return;
  }
  if (!gpu_present(offsets) || offsets->elem_size != (int64_t)sizeof(uint32_t)
      || offsets->len < 0 || offsets->len > INT32_MAX)
    tsi_throw_named("TypeError", "GPU dynamic offsets require a Uint32Array");
  tsi_view_validate(offsets);
  int32_t error = 0;
  tsi_web_gpu_render_set_group(encoder_handle, index, group_handle,
      (const uint32_t *)(const void *)offsets->data, (int32_t)offsets->len, start, length, &error);
  tsi_js_check(error);
}

void ts_gpu_render_vertex(TsGpuValue *encoder, double slot, TsGpuValue *buffer,
    double offset, double size, int32_t given) {
  int32_t encoder_handle = gpu_render_handle(encoder);
  int32_t buffer_handle = gpu_present(buffer) ? gpu_handle(buffer, TSI_GPU_BUFFER) : 0;
  int32_t error = 0;
  tsi_web_gpu_render_vertex(encoder_handle, slot, buffer_handle, offset, size, given, &error);
  tsi_js_check(error);
}

void ts_gpu_render_index(TsGpuValue *encoder, TsGpuValue *buffer, TsString *format,
    double offset, double size, int32_t given) {
  int32_t error = 0;
  tsi_web_gpu_render_index(gpu_render_handle(encoder), gpu_handle(buffer, TSI_GPU_BUFFER),
      tsi_bytes(format), (int32_t)format->len, offset, size, given, &error);
  tsi_js_check(error);
}

void ts_gpu_draw(TsGpuValue *encoder, double count, double instances, double first, double first_instance) {
  int32_t error = 0;
  tsi_web_gpu_draw(gpu_render_handle(encoder), count, instances, first, first_instance, &error);
  tsi_js_check(error);
}

void ts_gpu_draw_indexed(TsGpuValue *encoder, double count, double instances, double first,
    double base_vertex, double first_instance) {
  int32_t error = 0;
  tsi_web_gpu_draw_indexed(gpu_render_handle(encoder), count, instances, first, base_vertex, first_instance, &error);
  tsi_js_check(error);
}

void ts_gpu_draw_indirect(TsGpuValue *encoder, TsGpuValue *buffer, double offset, int32_t indexed) {
  int32_t error = 0;
  tsi_web_gpu_draw_indirect(gpu_render_handle(encoder), gpu_handle(buffer, TSI_GPU_BUFFER), offset, indexed, &error);
  tsi_js_check(error);
}

void ts_gpu_viewport(TsGpuValue *pass, double x, double y, double width, double height, double min_depth, double max_depth) {
  int32_t error = 0;
  tsi_web_gpu_viewport(gpu_handle(pass, TSI_GPU_RENDER_PASS), x, y, width, height, min_depth, max_depth, &error);
  tsi_js_check(error);
}

void ts_gpu_scissor(TsGpuValue *pass, double x, double y, double width, double height) {
  int32_t error = 0;
  tsi_web_gpu_scissor(gpu_handle(pass, TSI_GPU_RENDER_PASS), x, y, width, height, &error);
  tsi_js_check(error);
}

void ts_gpu_blend(TsGpuValue *pass, TsRecGPUColorRaw *color) {
  int32_t handle = gpu_handle(pass, TSI_GPU_RENDER_PASS);
  if (!gpu_present(color)) tsi_throw_named("TypeError", "GPU blend color is required");
  int32_t error = 0;
  tsi_web_gpu_blend(handle, color->r, color->g, color->b, color->a, &error);
  tsi_js_check(error);
}

void ts_gpu_stencil(TsGpuValue *pass, double reference) {
  int32_t error = 0;
  tsi_web_gpu_stencil(gpu_handle(pass, TSI_GPU_RENDER_PASS), reference, &error);
  tsi_js_check(error);
}

void ts_gpu_occlusion_begin(TsGpuValue *pass, double index) {
  int32_t error = 0;
  tsi_web_gpu_occlusion_begin(gpu_handle(pass, TSI_GPU_RENDER_PASS), index, &error);
  tsi_js_check(error);
}

void ts_gpu_occlusion_end(TsGpuValue *pass) {
  int32_t error = 0;
  tsi_web_gpu_occlusion_end(gpu_handle(pass, TSI_GPU_RENDER_PASS), &error);
  tsi_js_check(error);
}

static int32_t *gpu_render_handles(TsArray *values, TsiGpuKind kind, bool nullable, size_t *bytes) {
  if (!gpu_present(values) || values->elem_size != TS_PTR || values->len < 0 || values->len > INT32_MAX
      || (uint64_t)values->len > SIZE_MAX / sizeof(int32_t))
    tsi_throw_named("TypeError", "invalid GPU resource array");
  for (int64_t i = 0; i < values->len; i++) {
    TsGpuValue *value = ts_load_ptr(values->data + i * TS_PTR);
    if (!nullable || gpu_present(value)) (void)gpu_handle(value, kind);
  }
  *bytes = (size_t)values->len * sizeof(int32_t);
  int32_t *handles = tsi_bump_k(*bytes, TS_K_MISC);
  for (int64_t i = 0; i < values->len; i++) {
    TsGpuValue *value = ts_load_ptr(values->data + i * TS_PTR);
    handles[i] = gpu_present(value) ? tsi_js_idx(value->object) : 0;
  }
  return handles;
}

void ts_gpu_execute_bundles(TsGpuValue *pass, TsArray *bundles) {
  int32_t handle = gpu_handle(pass, TSI_GPU_RENDER_PASS);
  size_t bytes;
  int32_t *handles = gpu_render_handles(bundles, TSI_GPU_BUNDLE, false, &bytes);
  int32_t error = 0;
  tsi_web_gpu_execute_bundles(handle, handles, (int32_t)bundles->len, &error);
  void *failure = error ? tsi_js_error(error) : NULL;
  tsi_bump_free(handles, bytes);
  if (failure) ts_throw(failure, tsi_error_ops);
}

void ts_gpu_render_end(TsGpuValue *pass) {
  int32_t error = 0;
  tsi_web_gpu_render_end(gpu_handle(pass, TSI_GPU_RENDER_PASS), &error);
  tsi_js_check(error);
}

void ts_gpu_debug(TsGpuValue *encoder, int32_t op, TsString *text) {
  if (!gpu_present(encoder) || encoder->kind != TS_OBJ_GPU
      || (encoder->type != TSI_GPU_ENCODER && encoder->type != TSI_GPU_RENDER_PASS
          && encoder->type != TSI_GPU_COMPUTE_PASS && encoder->type != TSI_GPU_BUNDLE_ENCODER))
    tsi_throw_named("TypeError", "expected a GPU command or pass encoder");
  if (op < 0 || op > 2) tsi_throw_named("RangeError", "invalid GPU debug operation");
  int32_t error = 0;
  tsi_web_gpu_debug(tsi_js_idx(encoder->object), op, tsi_bytes(text), (int32_t)text->len, &error);
  tsi_js_check(error);
}

void ts_gpu_clear_buffer(TsGpuValue *encoder, TsGpuValue *buffer, double offset, double size, int32_t given) {
  int32_t error = 0;
  tsi_web_gpu_clear_buffer(gpu_handle(encoder, TSI_GPU_ENCODER), gpu_handle(buffer, TSI_GPU_BUFFER), offset, size, given, &error);
  tsi_js_check(error);
}

TsGpuValue *ts_gpu_create_query(TsGpuValue *device, TsString *label, TsString *type, double count) {
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_query(gpu_handle(device, TSI_GPU_DEVICE), tsi_bytes(label), (int32_t)label->len,
      tsi_bytes(type), (int32_t)type->len, count, &error);
  tsi_js_check(error);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_QUERY_SET, device);
}

TsString *ts_gpu_query_type(TsGpuValue *query) {
  int32_t error = 0;
  int32_t length = tsi_web_gpu_query_type(gpu_handle(query, TSI_GPU_QUERY_SET), &error);
  tsi_js_check(error);
  return tsi_js_string(length);
}

double ts_gpu_query_count(TsGpuValue *query) {
  int32_t error = 0;
  double value = tsi_web_gpu_query_count(gpu_handle(query, TSI_GPU_QUERY_SET), &error);
  tsi_js_check(error);
  return value;
}

void ts_gpu_resolve_queries(TsGpuValue *encoder, TsGpuValue *query, double first, double count,
    TsGpuValue *buffer, double offset) {
  int32_t error = 0;
  tsi_web_gpu_resolve_queries(gpu_handle(encoder, TSI_GPU_ENCODER), gpu_handle(query, TSI_GPU_QUERY_SET),
      first, count, gpu_handle(buffer, TSI_GPU_BUFFER), offset, &error);
  tsi_js_check(error);
}

TsGpuValue *ts_gpu_create_pipeline_layout(TsGpuValue *device, TsString *label, TsArray *layouts, double immediate_size) {
  int32_t parent = gpu_handle(device, TSI_GPU_DEVICE);
  size_t bytes;
  int32_t *handles = gpu_render_handles(layouts, TSI_GPU_BIND_GROUP_LAYOUT, true, &bytes);
  int32_t error = 0;
  int32_t handle = tsi_web_gpu_create_pipeline_layout(parent, tsi_bytes(label), (int32_t)label->len,
      handles, (int32_t)layouts->len, immediate_size, &error);
  void *failure = error ? tsi_js_error(error) : NULL;
  tsi_bump_free(handles, bytes);
  if (failure) ts_throw(failure, tsi_error_ops);
  return gpu_wrap(tsi_js_wrap(handle), TSI_GPU_PIPELINE_LAYOUT, device);
}
