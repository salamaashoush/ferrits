typedef struct {
  char *data;
  size_t used;
  size_t capacity;
  alignas(max_align_t) char inline_buf[1024];
} GpuRenderArena;

static bool gpu_present(const void *value) { return value && value != tsi_null; }

static void *gpu_render_alloc(GpuRenderArena *arena, size_t count, size_t size) {
  if (!count) return NULL;
  size_t alignment = alignof(max_align_t);
  if (count > SIZE_MAX / size || arena->used > SIZE_MAX - (alignment - 1))
    tsi_throw_named("RangeError", "WebGPU descriptor is too large");
  size_t at = (arena->used + alignment - 1) & ~(alignment - 1);
  if (count * size > SIZE_MAX - at) tsi_throw_named("RangeError", "WebGPU descriptor is too large");
  arena->used = at + count * size;
  if (!arena->data) return NULL;
  if (arena->used > arena->capacity) trap("WebGPU descriptor changed during conversion");
  return arena->data + at;
}

static void gpu_render_reserve(GpuRenderArena *arena) {
  size_t need = arena->used ? arena->used : 1;
  if (need <= sizeof(arena->inline_buf)) {
    arena->data = arena->inline_buf;
    arena->capacity = sizeof(arena->inline_buf);
  } else {
    arena->capacity = need;
    arena->data = tsi_bump_k(arena->capacity, TS_K_MISC);
  }
  arena->used = 0;
}

static void gpu_render_release(GpuRenderArena *arena) {
  if (arena->data && arena->data != arena->inline_buf) {
    tsi_bump_free(arena->data, arena->capacity);
  }
}

static size_t gpu_render_count(TsArray *array, size_t element_size) {
  if (!gpu_present(array) || array->len < 0 || array->elem_size != (int64_t)element_size ||
      (uint64_t)array->len > SIZE_MAX / element_size)
    tsi_throw_named("TypeError", "Invalid WebGPU descriptor array");
  return (size_t)array->len;
}

static void *gpu_render_element(TsArray *array, size_t index) {
  void *value;
  memcpy(&value, array->data + index * sizeof(value), sizeof(value));
  return value;
}

static int32_t gpu_render_i32(double value) {
  value = trunc(value);
  if (!isfinite(value) || value < INT32_MIN || value > INT32_MAX)
    tsi_throw_named("TypeError", "WebGPU integer is outside the signed 32-bit range");
  return (int32_t)value;
}

static double gpu_render_double(double value) {
  if (!isfinite(value)) tsi_throw_named("TypeError", "WebGPU double must be finite");
  return value;
}

static WGPUColor gpu_render_color(TsRecGPUColorRaw *input) {
  if (!gpu_present(input)) tsi_throw_named("TypeError", "WebGPU color is required");
  WGPUColor color = WGPU_COLOR_INIT;
  color.r = gpu_render_double(input->r);
  color.g = gpu_render_double(input->g);
  color.b = gpu_render_double(input->b);
  color.a = gpu_render_double(input->a);
  return color;
}

static WGPUConstantEntry *gpu_render_constants(GpuRenderArena *arena,
    TsArray *names, TsArray *values, size_t *count) {
  *count = gpu_render_count(names, sizeof(TsString *));
  if (gpu_render_count(values, sizeof(double)) != *count)
    tsi_throw_named("TypeError", "WebGPU constants need matching names and values");
  tsi_view_validate(values);
  WGPUConstantEntry *entries = gpu_render_alloc(arena, *count, sizeof(*entries));
  for (size_t i = 0; i < *count; i++) {
    WGPUConstantEntry entry = WGPU_CONSTANT_ENTRY_INIT;
    entry.key = gpu_label(gpu_render_element(names, i));
    memcpy(&entry.value, values->data + i * sizeof(double), sizeof(double));
    entry.value = gpu_render_double(entry.value);
    if (entries) entries[i] = entry;
  }
  return entries;
}

static WGPUBlendComponent gpu_render_blend_component(TsRecGPUBlendComponentRaw *input) {
  if (!gpu_present(input)) tsi_throw_named("TypeError", "WebGPU blend component is required");
  WGPUBlendComponent component = WGPU_BLEND_COMPONENT_INIT;
  component.operation = tsi_gpu_blend_operation(input->operation);
  component.srcFactor = tsi_gpu_blend_factor(input->srcFactor);
  component.dstFactor = tsi_gpu_blend_factor(input->dstFactor);
  return component;
}

static WGPUStencilFaceState gpu_render_stencil_face(TsRecGPUStencilFaceStateRaw *input) {
  WGPUStencilFaceState face = WGPU_STENCIL_FACE_STATE_INIT;
  if (!gpu_present(input)) return face;
  face.compare = tsi_gpu_compare_function(input->compare);
  face.failOp = tsi_gpu_stencil_operation(input->failOp);
  face.depthFailOp = tsi_gpu_stencil_operation(input->depthFailOp);
  face.passOp = tsi_gpu_stencil_operation(input->passOp);
  return face;
}

static WGPUVertexState gpu_render_vertex_state(GpuRenderArena *arena, TsRecGPUVertexStateRaw *input) {
  if (!gpu_present(input)) tsi_throw_named("TypeError", "WebGPU vertex state is required");
  tsi_gpu_require(input->module, TSI_GPU_SHADER);
  WGPUVertexState state = WGPU_VERTEX_STATE_INIT;
  state.module = input->module->handle.shader;
  if (input->hasEntryPoint) state.entryPoint = gpu_label(input->entryPoint);
  state.constants = gpu_render_constants(arena, input->constantNames, input->constantValues, &state.constantCount);
  state.bufferCount = gpu_render_count(input->buffers, sizeof(void *));
  WGPUVertexBufferLayout *buffers = gpu_render_alloc(arena, state.bufferCount, sizeof(*buffers));
  state.buffers = buffers;
  for (size_t i = 0; i < state.bufferCount; i++) {
    TsRecGPUVertexBufferLayoutRaw *source = gpu_render_element(input->buffers, i);
    WGPUVertexBufferLayout layout = WGPU_VERTEX_BUFFER_LAYOUT_INIT;
    if (gpu_present(source)) {
      layout.arrayStride = gpu_integer(source->arrayStride);
      layout.stepMode = tsi_gpu_vertex_step_mode(source->stepMode);
      layout.attributeCount = gpu_render_count(source->attributes, sizeof(void *));
      WGPUVertexAttribute *attributes = gpu_render_alloc(arena, layout.attributeCount, sizeof(*attributes));
      layout.attributes = attributes;
      for (size_t j = 0; j < layout.attributeCount; j++) {
        TsRecGPUVertexAttributeRaw *field = gpu_render_element(source->attributes, j);
        if (!gpu_present(field)) tsi_throw_named("TypeError", "WebGPU vertex attribute is required");
        WGPUVertexAttribute attribute = WGPU_VERTEX_ATTRIBUTE_INIT;
        attribute.format = tsi_gpu_vertex_format(field->format);
        attribute.offset = gpu_integer(field->offset);
        attribute.shaderLocation = tsi_gpu_flags(field->shaderLocation);
        if (attributes) attributes[j] = attribute;
      }
    }
    if (buffers) buffers[i] = layout;
  }
  return state;
}

static WGPUFragmentState gpu_render_fragment(GpuRenderArena *arena, TsRecGPUFragmentStateRaw *input) {
  tsi_gpu_require(input->module, TSI_GPU_SHADER);
  WGPUFragmentState state = WGPU_FRAGMENT_STATE_INIT;
  state.module = input->module->handle.shader;
  if (input->hasEntryPoint) state.entryPoint = gpu_label(input->entryPoint);
  state.constants = gpu_render_constants(arena, input->constantNames, input->constantValues, &state.constantCount);
  state.targetCount = gpu_render_count(input->targets, sizeof(void *));
  WGPUColorTargetState *targets = gpu_render_alloc(arena, state.targetCount, sizeof(*targets));
  state.targets = targets;
  for (size_t i = 0; i < state.targetCount; i++) {
    TsRecGPUColorTargetStateRaw *source = gpu_render_element(input->targets, i);
    WGPUColorTargetState target = WGPU_COLOR_TARGET_STATE_INIT;
    if (gpu_present(source)) {
      target.format = tsi_gpu_texture_format(source->format);
      target.writeMask = tsi_gpu_flags(source->writeMask);
      if (gpu_present(source->blend)) {
        WGPUBlendState blend = WGPU_BLEND_STATE_INIT;
        blend.color = gpu_render_blend_component(source->blend->color);
        blend.alpha = gpu_render_blend_component(source->blend->alpha);
        WGPUBlendState *stored = gpu_render_alloc(arena, 1, sizeof(*stored));
        if (stored) *stored = blend;
        target.blend = stored;
      }
    }
    if (targets) targets[i] = target;
  }
  return state;
}

static WGPURenderPipelineDescriptor gpu_render_descriptor(GpuRenderArena *arena,
    TsRecGPURenderPipelineDescriptorRaw *input) {
  if (!gpu_present(input)) tsi_throw_named("TypeError", "WebGPU render pipeline descriptor is required");
  WGPURenderPipelineDescriptor descriptor = WGPU_RENDER_PIPELINE_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(input->label);
  if (gpu_present(input->layout)) {
    tsi_gpu_require(input->layout, TSI_GPU_PIPELINE_LAYOUT);
    descriptor.layout = input->layout->handle.pipeline_layout;
  }
  descriptor.vertex = gpu_render_vertex_state(arena, input->vertex);
  if (gpu_present(input->primitive)) {
    TsRecGPUPrimitiveStateRaw *state = input->primitive;
    descriptor.primitive.topology = tsi_gpu_primitive_topology(state->topology);
    if (state->stripIndexFormat->len) descriptor.primitive.stripIndexFormat = tsi_gpu_index_format(state->stripIndexFormat);
    descriptor.primitive.frontFace = tsi_gpu_front_face(state->frontFace);
    descriptor.primitive.cullMode = tsi_gpu_cull_mode(state->cullMode);
    descriptor.primitive.unclippedDepth = state->unclippedDepth;
  }
  if (gpu_present(input->multisample)) {
    descriptor.multisample.count = tsi_gpu_flags(input->multisample->count);
    descriptor.multisample.mask = tsi_gpu_flags(input->multisample->mask);
    descriptor.multisample.alphaToCoverageEnabled = input->multisample->alphaToCoverageEnabled;
  }
  if (gpu_present(input->depthStencil)) {
    TsRecGPUDepthStencilStateRaw *input_depth = input->depthStencil;
    WGPUDepthStencilState depth = WGPU_DEPTH_STENCIL_STATE_INIT;
    depth.format = tsi_gpu_texture_format(input_depth->format);
    if (input_depth->hasDepthWriteEnabled)
      depth.depthWriteEnabled = input_depth->depthWriteEnabled ? WGPUOptionalBool_True : WGPUOptionalBool_False;
    if (input_depth->depthCompare->len) depth.depthCompare = tsi_gpu_compare_function(input_depth->depthCompare);
    depth.stencilFront = gpu_render_stencil_face(input_depth->stencilFront);
    depth.stencilBack = gpu_render_stencil_face(input_depth->stencilBack);
    depth.stencilReadMask = tsi_gpu_flags(input_depth->stencilReadMask);
    depth.stencilWriteMask = tsi_gpu_flags(input_depth->stencilWriteMask);
    depth.depthBias = gpu_render_i32(input_depth->depthBias);
    depth.depthBiasSlopeScale = gpu_float(input_depth->depthBiasSlopeScale);
    depth.depthBiasClamp = gpu_float(input_depth->depthBiasClamp);
    WGPUDepthStencilState *stored = gpu_render_alloc(arena, 1, sizeof(*stored));
    if (stored) *stored = depth;
    descriptor.depthStencil = stored;
  }
  if (gpu_present(input->fragment)) {
    WGPUFragmentState fragment = gpu_render_fragment(arena, input->fragment);
    WGPUFragmentState *stored = gpu_render_alloc(arena, 1, sizeof(*stored));
    if (stored) *stored = fragment;
    descriptor.fragment = stored;
  }
  return descriptor;
}

TsGpuValue *ts_gpu_create_render_pipeline(TsGpuValue *device, TsRecGPURenderPipelineDescriptorRaw *input) {
  tsi_gpu_require(device, TSI_GPU_DEVICE);
  GpuRenderArena arena = {0};
  (void)gpu_render_descriptor(&arena, input);
  gpu_render_reserve(&arena);
  WGPURenderPipelineDescriptor descriptor = gpu_render_descriptor(&arena, input);
  WGPURenderPipeline handle = tsi_gpu.DeviceCreateRenderPipeline(device->handle.device, &descriptor);
  gpu_render_release(&arena);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU render pipeline");
  TsGpuValue *value = tsi_gpu_new(TSI_GPU_RENDER_PIPELINE, device);
  value->handle.render_pipeline = handle;
  return value;
}

static WGPURenderPassDescriptor gpu_render_pass_descriptor(GpuRenderArena *arena,
    TsRecGPURenderPassDescriptorRaw *input, bool *invalid_sentinel) {
  if (!gpu_present(input)) tsi_throw_named("TypeError", "WebGPU render pass descriptor is required");
  WGPURenderPassDescriptor descriptor = WGPU_RENDER_PASS_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(input->label);
  descriptor.colorAttachmentCount = gpu_render_count(input->colorAttachments, sizeof(void *));
  WGPURenderPassColorAttachment *colors = gpu_render_alloc(arena, descriptor.colorAttachmentCount, sizeof(*colors));
  descriptor.colorAttachments = colors;
  for (size_t i = 0; i < descriptor.colorAttachmentCount; i++) {
    TsRecGPURenderPassColorRaw *source = gpu_render_element(input->colorAttachments, i);
    WGPURenderPassColorAttachment color = WGPU_RENDER_PASS_COLOR_ATTACHMENT_INIT;
    if (gpu_present(source)) {
      tsi_gpu_require(source->view, TSI_GPU_TEXTURE_VIEW);
      color.view = source->view->handle.texture_view;
      if (gpu_present(source->resolveTarget)) {
        tsi_gpu_require(source->resolveTarget, TSI_GPU_TEXTURE_VIEW);
        color.resolveTarget = source->resolveTarget->handle.texture_view;
      }
      if (source->hasDepthSlice) {
        color.depthSlice = tsi_gpu_flags(source->depthSlice);
        if (color.depthSlice == WGPU_DEPTH_SLICE_UNDEFINED) *invalid_sentinel = true;
      }
      color.loadOp = tsi_gpu_load_op(source->loadOp);
      color.storeOp = tsi_gpu_store_op(source->storeOp);
      if (gpu_present(source->clearValue)) color.clearValue = gpu_render_color(source->clearValue);
    }
    if (colors) colors[i] = color;
  }
  if (gpu_present(input->depthStencilAttachment)) {
    TsRecGPURenderPassDepthStencilRaw *source = input->depthStencilAttachment;
    tsi_gpu_require(source->view, TSI_GPU_TEXTURE_VIEW);
    WGPURenderPassDepthStencilAttachment depth = WGPU_RENDER_PASS_DEPTH_STENCIL_ATTACHMENT_INIT;
    depth.view = source->view->handle.texture_view;
    if (source->depthLoadOp->len) depth.depthLoadOp = tsi_gpu_load_op(source->depthLoadOp);
    if (source->depthStoreOp->len) depth.depthStoreOp = tsi_gpu_store_op(source->depthStoreOp);
    if (source->hasDepthClearValue) depth.depthClearValue = gpu_float(source->depthClearValue);
    depth.depthReadOnly = source->depthReadOnly;
    if (source->stencilLoadOp->len) depth.stencilLoadOp = tsi_gpu_load_op(source->stencilLoadOp);
    if (source->stencilStoreOp->len) depth.stencilStoreOp = tsi_gpu_store_op(source->stencilStoreOp);
    depth.stencilClearValue = tsi_gpu_flags(source->stencilClearValue);
    depth.stencilReadOnly = source->stencilReadOnly;
    WGPURenderPassDepthStencilAttachment *stored = gpu_render_alloc(arena, 1, sizeof(*stored));
    if (stored) *stored = depth;
    descriptor.depthStencilAttachment = stored;
  }
  if (gpu_present(input->occlusionQuerySet)) {
    tsi_gpu_require(input->occlusionQuerySet, TSI_GPU_QUERY_SET);
    descriptor.occlusionQuerySet = input->occlusionQuerySet->handle.query_set;
  }
  if (gpu_present(input->timestampWrites)) {
    TsRecGPUTimestampWritesRaw *source = input->timestampWrites;
    tsi_gpu_require(source->querySet, TSI_GPU_QUERY_SET);
    WGPUPassTimestampWrites writes = WGPU_PASS_TIMESTAMP_WRITES_INIT;
    writes.querySet = source->querySet->handle.query_set;
    if (source->hasBeginning) {
      writes.beginningOfPassWriteIndex = tsi_gpu_flags(source->beginningOfPassWriteIndex);
      if (writes.beginningOfPassWriteIndex == WGPU_QUERY_SET_INDEX_UNDEFINED) *invalid_sentinel = true;
    }
    if (source->hasEnd) {
      writes.endOfPassWriteIndex = tsi_gpu_flags(source->endOfPassWriteIndex);
      if (writes.endOfPassWriteIndex == WGPU_QUERY_SET_INDEX_UNDEFINED) *invalid_sentinel = true;
    }
    WGPUPassTimestampWrites *stored = gpu_render_alloc(arena, 1, sizeof(*stored));
    if (stored) *stored = writes;
    descriptor.timestampWrites = stored;
  }
  WGPURenderPassMaxDrawCount count = WGPU_RENDER_PASS_MAX_DRAW_COUNT_INIT;
  count.maxDrawCount = gpu_integer(input->maxDrawCount);
  WGPURenderPassMaxDrawCount *stored = gpu_render_alloc(arena, 1, sizeof(*stored));
  if (stored) *stored = count;
  descriptor.nextInChain = stored ? &stored->chain : NULL;
  return descriptor;
}

TsGpuValue *ts_gpu_begin_render_pass(TsGpuValue *encoder, TsRecGPURenderPassDescriptorRaw *input) {
  tsi_gpu_require(encoder, TSI_GPU_ENCODER);
  GpuRenderArena arena = {0};
  bool invalid_sentinel = false;
  (void)gpu_render_pass_descriptor(&arena, input, &invalid_sentinel);
  gpu_render_reserve(&arena);
  WGPURenderPassDescriptor descriptor = gpu_render_pass_descriptor(&arena, input, &invalid_sentinel);
  if (invalid_sentinel)
    tsi_gpu.CommandEncoderInjectValidationError(encoder->handle.encoder,
        (WGPUStringView){"Explicit texture slice or query index is out of range", WGPU_STRLEN});
  WGPURenderPassEncoder handle = tsi_gpu.CommandEncoderBeginRenderPass(encoder->handle.encoder, &descriptor);
  gpu_render_release(&arena);
  if (!handle) tsi_throw_dom("OperationError", "Cannot begin WebGPU render pass");
  TsGpuValue *value = tsi_gpu_new(TSI_GPU_RENDER_PASS, encoder);
  value->handle.render_pass = handle;
  return value;
}

TsGpuValue *ts_gpu_create_bundle_encoder(TsGpuValue *device, TsRecGPURenderBundleEncoderDescriptorRaw *input) {
  tsi_gpu_require(device, TSI_GPU_DEVICE);
  WGPURenderBundleEncoderDescriptor descriptor = WGPU_RENDER_BUNDLE_ENCODER_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(input->label);
  descriptor.sampleCount = tsi_gpu_flags(input->sampleCount);
  descriptor.depthReadOnly = input->depthReadOnly;
  descriptor.stencilReadOnly = input->stencilReadOnly;
  if (input->depthStencilFormat->len) descriptor.depthStencilFormat = tsi_gpu_texture_format(input->depthStencilFormat);
  descriptor.colorFormatCount = gpu_render_count(input->colorFormats, sizeof(void *));
  GpuRenderArena arena = {0};
  (void)gpu_render_alloc(&arena, descriptor.colorFormatCount, sizeof(WGPUTextureFormat));
  for (size_t i = 0; i < descriptor.colorFormatCount; i++) {
    TsString *format = gpu_render_element(input->colorFormats, i);
    if (gpu_present(format)) (void)tsi_gpu_texture_format(format);
  }
  gpu_render_reserve(&arena);
  WGPUTextureFormat *formats = gpu_render_alloc(&arena, descriptor.colorFormatCount, sizeof(*formats));
  for (size_t i = 0; i < descriptor.colorFormatCount; i++) {
    TsString *format = gpu_render_element(input->colorFormats, i);
    formats[i] = gpu_present(format) ? tsi_gpu_texture_format(format) : WGPUTextureFormat_Undefined;
  }
  descriptor.colorFormats = formats;
  WGPURenderBundleEncoder handle = tsi_gpu.DeviceCreateRenderBundleEncoder(device->handle.device, &descriptor);
  gpu_render_release(&arena);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU render bundle encoder");
  TsGpuValue *value = tsi_gpu_new(TSI_GPU_BUNDLE_ENCODER, device);
  value->handle.bundle_encoder = handle;
  return value;
}

TsGpuValue *ts_gpu_finish_bundle(TsGpuValue *encoder, TsString *label) {
  tsi_gpu_require(encoder, TSI_GPU_BUNDLE_ENCODER);
  WGPURenderBundleDescriptor descriptor = WGPU_RENDER_BUNDLE_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  WGPURenderBundle handle = tsi_gpu.RenderBundleEncoderFinish(encoder->handle.bundle_encoder, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot finish WebGPU render bundle");
  TsGpuValue *value = tsi_gpu_new(TSI_GPU_BUNDLE, encoder->parent);
  value->handle.bundle = handle;
  return value;
}

static bool gpu_render_is_pass(TsGpuValue *encoder) {
  if (!gpu_present(encoder) || encoder->kind != TS_OBJ_GPU ||
      (encoder->type != TSI_GPU_RENDER_PASS && encoder->type != TSI_GPU_BUNDLE_ENCODER))
    tsi_throw_named("TypeError", "Expected a WebGPU render pass or bundle encoder");
  return encoder->type == TSI_GPU_RENDER_PASS;
}

void ts_gpu_render_set_pipeline(TsGpuValue *encoder, TsGpuValue *pipeline) {
  bool pass = gpu_render_is_pass(encoder);
  tsi_gpu_require(pipeline, TSI_GPU_RENDER_PIPELINE);
  if (pass) tsi_gpu.RenderPassEncoderSetPipeline(encoder->handle.render_pass, pipeline->handle.render_pipeline);
  else tsi_gpu.RenderBundleEncoderSetPipeline(encoder->handle.bundle_encoder, pipeline->handle.render_pipeline);
}

void ts_gpu_render_set_group(TsGpuValue *encoder, double index, TsGpuValue *group,
    TsArray *offsets, double start, double length, int32_t given) {
  bool pass = gpu_render_is_pass(encoder);
  uint32_t slot = tsi_gpu_flags(index);
  WGPUBindGroup binding = NULL;
  if (gpu_present(group)) { tsi_gpu_require(group, TSI_GPU_BIND_GROUP); binding = group->handle.bind_group; }
  // The call named no offsets, so there is no array to read a range out of
  // and none to check one against. Nearly every call is this one: twenty
  // thousand a frame in `benchmarks/webgpu/animometer.ts`.
  if (!given) {
    if (pass) tsi_gpu.RenderPassEncoderSetBindGroup(encoder->handle.render_pass, slot, binding, 0, NULL);
    else tsi_gpu.RenderBundleEncoderSetBindGroup(encoder->handle.bundle_encoder, slot, binding, 0, NULL);
    return;
  }
  uint32_t count = tsi_gpu_flags(length);
  uint64_t first = gpu_integer(start);
  size_t available = gpu_render_count(offsets, sizeof(uint32_t));
  tsi_view_validate(offsets);
  if (first > available || count > available - first || (uint64_t)count > SIZE_MAX / sizeof(uint32_t))
    tsi_throw_named("RangeError", "WebGPU dynamic offset range is out of bounds");
  size_t bytes = (size_t)count * sizeof(uint32_t);
  const uint8_t *src = (const uint8_t *)offsets->data + (size_t)first * sizeof(uint32_t);
  if (count == 0) {
    if (pass) tsi_gpu.RenderPassEncoderSetBindGroup(encoder->handle.render_pass, slot, binding, 0, NULL);
    else tsi_gpu.RenderBundleEncoderSetBindGroup(encoder->handle.bundle_encoder, slot, binding, 0, NULL);
    return;
  }
  if (((uintptr_t)src & (alignof(uint32_t) - 1)) == 0) {
    if (pass) tsi_gpu.RenderPassEncoderSetBindGroup(encoder->handle.render_pass, slot, binding, count,
        (const uint32_t *)(const void *)src);
    else tsi_gpu.RenderBundleEncoderSetBindGroup(encoder->handle.bundle_encoder, slot, binding, count,
        (const uint32_t *)(const void *)src);
    return;
  }
  // Misaligned fallback: copy into stack/heap buffer before handing to Dawn.
  uint32_t inline_values[GPU_INLINE_OFFSETS];
  bool heap = count > GPU_INLINE_OFFSETS;
  uint32_t *values = heap ? tsi_bump_k(bytes, TS_K_MISC) : inline_values;
  memcpy(values, src, bytes);
  if (pass) tsi_gpu.RenderPassEncoderSetBindGroup(encoder->handle.render_pass, slot, binding, count, values);
  else tsi_gpu.RenderBundleEncoderSetBindGroup(encoder->handle.bundle_encoder, slot, binding, count, values);
  if (heap && values) tsi_bump_free(values, bytes);
}

void ts_gpu_render_vertex(TsGpuValue *encoder, double slot, TsGpuValue *buffer,
    double offset, double size, int32_t given) {
  bool pass = gpu_render_is_pass(encoder);
  uint32_t index = tsi_gpu_flags(slot);
  uint64_t at = gpu_integer(offset), length = given ? gpu_integer(size) : WGPU_WHOLE_SIZE;
  WGPUBuffer handle = NULL;
  if (gpu_present(buffer)) { tsi_gpu_require(buffer, TSI_GPU_BUFFER); handle = buffer->handle.buffer; }
  if (pass) tsi_gpu.RenderPassEncoderSetVertexBuffer(encoder->handle.render_pass, index, handle, at, length);
  else tsi_gpu.RenderBundleEncoderSetVertexBuffer(encoder->handle.bundle_encoder, index, handle, at, length);
}

void ts_gpu_render_index(TsGpuValue *encoder, TsGpuValue *buffer, TsString *format,
    double offset, double size, int32_t given) {
  bool pass = gpu_render_is_pass(encoder);
  tsi_gpu_require(buffer, TSI_GPU_BUFFER);
  WGPUIndexFormat index = tsi_gpu_index_format(format);
  uint64_t at = gpu_integer(offset), length = given ? gpu_integer(size) : WGPU_WHOLE_SIZE;
  if (pass) tsi_gpu.RenderPassEncoderSetIndexBuffer(encoder->handle.render_pass, buffer->handle.buffer, index, at, length);
  else tsi_gpu.RenderBundleEncoderSetIndexBuffer(encoder->handle.bundle_encoder, buffer->handle.buffer, index, at, length);
}

void ts_gpu_draw(TsGpuValue *encoder, double count, double instances, double first, double first_instance) {
  bool pass = gpu_render_is_pass(encoder);
  uint32_t n = tsi_gpu_flags(count), ni = tsi_gpu_flags(instances), at = tsi_gpu_flags(first), ai = tsi_gpu_flags(first_instance);
  if (pass) tsi_gpu.RenderPassEncoderDraw(encoder->handle.render_pass, n, ni, at, ai);
  else tsi_gpu.RenderBundleEncoderDraw(encoder->handle.bundle_encoder, n, ni, at, ai);
}

void ts_gpu_draw_indexed(TsGpuValue *encoder, double count, double instances,
    double first, double base_vertex, double first_instance) {
  bool pass = gpu_render_is_pass(encoder);
  uint32_t n = tsi_gpu_flags(count), ni = tsi_gpu_flags(instances), at = tsi_gpu_flags(first), ai = tsi_gpu_flags(first_instance);
  int32_t base = gpu_render_i32(base_vertex);
  if (pass) tsi_gpu.RenderPassEncoderDrawIndexed(encoder->handle.render_pass, n, ni, at, base, ai);
  else tsi_gpu.RenderBundleEncoderDrawIndexed(encoder->handle.bundle_encoder, n, ni, at, base, ai);
}

void ts_gpu_draw_indirect(TsGpuValue *encoder, TsGpuValue *buffer, double offset, int32_t indexed) {
  bool pass = gpu_render_is_pass(encoder);
  tsi_gpu_require(buffer, TSI_GPU_BUFFER);
  uint64_t at = gpu_integer(offset);
  if (pass) {
    if (indexed) tsi_gpu.RenderPassEncoderDrawIndexedIndirect(encoder->handle.render_pass, buffer->handle.buffer, at);
    else tsi_gpu.RenderPassEncoderDrawIndirect(encoder->handle.render_pass, buffer->handle.buffer, at);
  } else {
    if (indexed) tsi_gpu.RenderBundleEncoderDrawIndexedIndirect(encoder->handle.bundle_encoder, buffer->handle.buffer, at);
    else tsi_gpu.RenderBundleEncoderDrawIndirect(encoder->handle.bundle_encoder, buffer->handle.buffer, at);
  }
}

void ts_gpu_viewport(TsGpuValue *pass, double x, double y, double width, double height,
    double min_depth, double max_depth) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  float fx = gpu_float(x), fy = gpu_float(y), fw = gpu_float(width), fh = gpu_float(height);
  float min = gpu_float(min_depth), max = gpu_float(max_depth);
  tsi_gpu.RenderPassEncoderSetViewport(pass->handle.render_pass, fx, fy, fw, fh, min, max);
}

void ts_gpu_scissor(TsGpuValue *pass, double x, double y, double width, double height) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  uint32_t ix = tsi_gpu_flags(x), iy = tsi_gpu_flags(y), iw = tsi_gpu_flags(width), ih = tsi_gpu_flags(height);
  tsi_gpu.RenderPassEncoderSetScissorRect(pass->handle.render_pass, ix, iy, iw, ih);
}

void ts_gpu_blend(TsGpuValue *pass, TsRecGPUColorRaw *input) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  WGPUColor color = gpu_render_color(input);
  tsi_gpu.RenderPassEncoderSetBlendConstant(pass->handle.render_pass, &color);
}

void ts_gpu_stencil(TsGpuValue *pass, double reference) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  tsi_gpu.RenderPassEncoderSetStencilReference(pass->handle.render_pass, tsi_gpu_flags(reference));
}

void ts_gpu_occlusion_begin(TsGpuValue *pass, double index) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  tsi_gpu.RenderPassEncoderBeginOcclusionQuery(pass->handle.render_pass, tsi_gpu_flags(index));
}

void ts_gpu_occlusion_end(TsGpuValue *pass) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  tsi_gpu.RenderPassEncoderEndOcclusionQuery(pass->handle.render_pass);
}

void ts_gpu_execute_bundles(TsGpuValue *pass, TsArray *bundles) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  size_t count = gpu_render_count(bundles, sizeof(TsGpuValue *));
  GpuRenderArena arena = {0};
  (void)gpu_render_alloc(&arena, count, sizeof(WGPURenderBundle));
  for (size_t i = 0; i < count; i++) tsi_gpu_require(gpu_render_element(bundles, i), TSI_GPU_BUNDLE);
  gpu_render_reserve(&arena);
  WGPURenderBundle *handles = gpu_render_alloc(&arena, count, sizeof(*handles));
  for (size_t i = 0; i < count; i++) {
    TsGpuValue *bundle = gpu_render_element(bundles, i);
    handles[i] = bundle->handle.bundle;
  }
  tsi_gpu.RenderPassEncoderExecuteBundles(pass->handle.render_pass, count, handles);
  gpu_render_release(&arena);
}

void ts_gpu_render_end(TsGpuValue *pass) {
  tsi_gpu_require(pass, TSI_GPU_RENDER_PASS);
  tsi_gpu.RenderPassEncoderEnd(pass->handle.render_pass);
}

void ts_gpu_debug(TsGpuValue *encoder, int32_t operation, TsString *text) {
  if (!gpu_present(encoder) || encoder->kind != TS_OBJ_GPU || operation < 0 || operation > 2)
    tsi_throw_named("TypeError", "Invalid WebGPU debug command");
  WGPUStringView label = operation == 1 ? WGPU_STRING_VIEW_INIT : gpu_label(text);
#define GPU_DEBUG(kind, prefix, member) \
  case kind: \
    if (operation == 0) tsi_gpu.prefix##PushDebugGroup(encoder->handle.member, label); \
    else if (operation == 1) tsi_gpu.prefix##PopDebugGroup(encoder->handle.member); \
    else tsi_gpu.prefix##InsertDebugMarker(encoder->handle.member, label); \
    return
  switch (encoder->type) {
    GPU_DEBUG(TSI_GPU_ENCODER, CommandEncoder, encoder);
    GPU_DEBUG(TSI_GPU_COMPUTE_PASS, ComputePassEncoder, compute_pass);
    GPU_DEBUG(TSI_GPU_RENDER_PASS, RenderPassEncoder, render_pass);
    GPU_DEBUG(TSI_GPU_BUNDLE_ENCODER, RenderBundleEncoder, bundle_encoder);
    default: tsi_throw_named("TypeError", "This WebGPU object has no debug commands");
  }
#undef GPU_DEBUG
}

void ts_gpu_clear_buffer(TsGpuValue *encoder, TsGpuValue *buffer, double offset, double size, int32_t given) {
  tsi_gpu_require(encoder, TSI_GPU_ENCODER);
  tsi_gpu_require(buffer, TSI_GPU_BUFFER);
  uint64_t at = gpu_integer(offset), length = given ? gpu_integer(size) : WGPU_WHOLE_SIZE;
  tsi_gpu.CommandEncoderClearBuffer(encoder->handle.encoder, buffer->handle.buffer, at, length);
}

TsGpuValue *ts_gpu_create_query(TsGpuValue *device, TsString *label, TsString *type, double count) {
  tsi_gpu_require(device, TSI_GPU_DEVICE);
  WGPUQuerySetDescriptor descriptor = WGPU_QUERY_SET_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  descriptor.type = tsi_gpu_query_type(type);
  descriptor.count = tsi_gpu_flags(count);
  WGPUQuerySet handle = tsi_gpu.DeviceCreateQuerySet(device->handle.device, &descriptor);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU query set");
  TsGpuValue *value = tsi_gpu_new(TSI_GPU_QUERY_SET, device);
  value->handle.query_set = handle;
  return value;
}

TsString *ts_gpu_query_type(TsGpuValue *query) {
  tsi_gpu_require(query, TSI_GPU_QUERY_SET);
  return tsi_gpu_query_type_name(tsi_gpu.QuerySetGetType(query->handle.query_set));
}

double ts_gpu_query_count(TsGpuValue *query) {
  tsi_gpu_require(query, TSI_GPU_QUERY_SET);
  return tsi_gpu.QuerySetGetCount(query->handle.query_set);
}

void ts_gpu_resolve_queries(TsGpuValue *encoder, TsGpuValue *query, double first, double count,
    TsGpuValue *buffer, double offset) {
  tsi_gpu_require(encoder, TSI_GPU_ENCODER);
  tsi_gpu_require(query, TSI_GPU_QUERY_SET);
  tsi_gpu_require(buffer, TSI_GPU_BUFFER);
  uint32_t at = tsi_gpu_flags(first), length = tsi_gpu_flags(count);
  uint64_t destination = gpu_integer(offset);
  tsi_gpu.CommandEncoderResolveQuerySet(encoder->handle.encoder, query->handle.query_set,
      at, length, buffer->handle.buffer, destination);
}

TsGpuValue *ts_gpu_create_pipeline_layout(TsGpuValue *device, TsString *label,
    TsArray *layouts, double immediate_size) {
  tsi_gpu_require(device, TSI_GPU_DEVICE);
  WGPUPipelineLayoutDescriptor descriptor = WGPU_PIPELINE_LAYOUT_DESCRIPTOR_INIT;
  descriptor.label = gpu_label(label);
  descriptor.immediateSize = tsi_gpu_flags(immediate_size);
  descriptor.bindGroupLayoutCount = gpu_render_count(layouts, sizeof(TsGpuValue *));
  GpuRenderArena arena = {0};
  (void)gpu_render_alloc(&arena, descriptor.bindGroupLayoutCount, sizeof(WGPUBindGroupLayout));
  for (size_t i = 0; i < descriptor.bindGroupLayoutCount; i++) {
    TsGpuValue *layout = gpu_render_element(layouts, i);
    if (gpu_present(layout)) tsi_gpu_require(layout, TSI_GPU_BIND_GROUP_LAYOUT);
  }
  gpu_render_reserve(&arena);
  WGPUBindGroupLayout *handles = gpu_render_alloc(&arena, descriptor.bindGroupLayoutCount, sizeof(*handles));
  for (size_t i = 0; i < descriptor.bindGroupLayoutCount; i++) {
    TsGpuValue *layout = gpu_render_element(layouts, i);
    handles[i] = gpu_present(layout) ? layout->handle.bind_group_layout : NULL;
  }
  descriptor.bindGroupLayouts = handles;
  WGPUPipelineLayout handle = tsi_gpu.DeviceCreatePipelineLayout(device->handle.device, &descriptor);
  gpu_render_release(&arena);
  if (!handle) tsi_throw_dom("OperationError", "Cannot create WebGPU pipeline layout");
  TsGpuValue *value = tsi_gpu_new(TSI_GPU_PIPELINE_LAYOUT, device);
  value->handle.pipeline_layout = handle;
  return value;
}
