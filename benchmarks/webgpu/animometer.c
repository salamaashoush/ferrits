// Animometer against Dawn's C ABI, which is what `animometer.ts` is measured
// against.
//
// The same passes in the same order as the TypeScript beside it and as the
// sample both came from, and the same two averages: the processor time inside
// the frame's encoding, and the wall time between frames. `README.md` has the
// command that builds it.
//
// `FERRITS_TRIANGLES`, `FERRITS_FRAMES` and `FERRITS_MODE` are read here too, so
// one command line runs both sides.
#define _POSIX_C_SOURCE 200809L
#include <dawn/webgpu.h>

#include <SDL3/SDL.h>

#include <errno.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct {
  bool done;
  WGPURequestAdapterStatus status;
  WGPUAdapter handle;
} AdapterReply;

typedef struct {
  bool done;
  WGPURequestDeviceStatus status;
  WGPUDevice handle;
} DeviceReply;

static void report(const char *operation, WGPUStringView message) {
  size_t length = 0;
  if (message.data) length = message.length == WGPU_STRLEN ? strlen(message.data) : message.length;
  fprintf(stderr, "%s: %.*s\n", operation, (int)length, message.data ? message.data : "");
}

static void adapter_ready(WGPURequestAdapterStatus status, WGPUAdapter adapter,
    WGPUStringView message, void *context, void *unused) {
  (void)unused;
  AdapterReply *reply = context;
  reply->status = status;
  reply->handle = adapter;
  reply->done = true;
  if (status != WGPURequestAdapterStatus_Success) report("request adapter", message);
}

static void device_ready(WGPURequestDeviceStatus status, WGPUDevice device,
    WGPUStringView message, void *context, void *unused) {
  (void)unused;
  DeviceReply *reply = context;
  reply->status = status;
  reply->handle = device;
  reply->done = true;
  if (status != WGPURequestDeviceStatus_Success) report("request device", message);
}

static void uncaptured(WGPUDevice const *device, WGPUErrorType type,
    WGPUStringView message, void *context, void *unused) {
  (void)device;
  (void)type;
  (void)context;
  (void)unused;
  report("uncaptured device error", message);
}

static double clock_seconds(clockid_t which) {
  struct timespec now;
  if (clock_gettime(which, &now) != 0) return -1;
  return (double)now.tv_sec + (double)now.tv_nsec / 1000000000.0;
}

/// Milliseconds on the same clock `performance.now()` reads, which is what
/// both of the other two sides measure with.
static double now_ms(void) {
  return clock_seconds(CLOCK_MONOTONIC) * 1000.0;
}

static bool pump(WGPUInstance instance, const bool *done, const char *operation) {
  double start = clock_seconds(CLOCK_MONOTONIC);
  while (!*done) {
    wgpuInstanceProcessEvents(instance);
    if (*done) break;
    double now = clock_seconds(CLOCK_MONOTONIC);
    if (start < 0 || now < 0 || now - start >= 5) {
      fprintf(stderr, "%s did not complete within the deadline\n", operation);
      return false;
    }
    struct timespec pause = {0, 1000000};
    while (nanosleep(&pause, &pause) != 0 && errno == EINTR) {}
  }
  return true;
}

static WGPUStringView text(const char *value) {
  return (WGPUStringView){value, WGPU_STRLEN};
}

static WGPUSurface make_surface(WGPUInstance instance, SDL_Window *window) {
  SDL_PropertiesID properties = SDL_GetWindowProperties(window);
  if (!properties) return NULL;
  WGPUSurfaceDescriptor descriptor = WGPU_SURFACE_DESCRIPTOR_INIT;
  WGPUSurfaceSourceWaylandSurface wayland = WGPU_SURFACE_SOURCE_WAYLAND_SURFACE_INIT;
  WGPUSurfaceSourceXlibWindow xlib = WGPU_SURFACE_SOURCE_XLIB_WINDOW_INIT;
  wayland.display = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER, NULL);
  wayland.surface = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER, NULL);
  xlib.display = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_X11_DISPLAY_POINTER, NULL);
  xlib.window = (uint64_t)SDL_GetNumberProperty(properties, SDL_PROP_WINDOW_X11_WINDOW_NUMBER, 0);
  if (wayland.display && wayland.surface) descriptor.nextInChain = &wayland.chain;
  else if (xlib.display && xlib.window) descriptor.nextInChain = &xlib.chain;
  else {
    fprintf(stderr, "this SDL backend has no supported Dawn surface source\n");
    return NULL;
  }
  return wgpuInstanceCreateSurface(instance, &descriptor);
}

static const char *SHADER =
    "struct Time { value : f32 }\n"
    "struct Uniforms {\n"
    "  scale : f32,\n"
    "  offsetX : f32,\n"
    "  offsetY : f32,\n"
    "  scalar : f32,\n"
    "  scalarOffset : f32,\n"
    "}\n"
    "\n"
    "@binding(0) @group(0) var<uniform> time : Time;\n"
    "@binding(0) @group(1) var<uniform> uniforms : Uniforms;\n"
    "\n"
    "struct VertexOutput {\n"
    "  @builtin(position) Position : vec4f,\n"
    "  @location(0) v_color : vec4f,\n"
    "}\n"
    "\n"
    "@vertex\n"
    "fn vert_main(\n"
    "  @location(0) position : vec4f,\n"
    "  @location(1) color : vec4f\n"
    ") -> VertexOutput {\n"
    "  var fade = (uniforms.scalarOffset + time.value * uniforms.scalar / 10.0) % 1.0;\n"
    "  if (fade < 0.5) {\n"
    "    fade = fade * 2.0;\n"
    "  } else {\n"
    "    fade = (1.0 - fade) * 2.0;\n"
    "  }\n"
    "  var xpos = position.x * uniforms.scale;\n"
    "  var ypos = position.y * uniforms.scale;\n"
    "  var angle = 3.14159 * 2.0 * fade;\n"
    "  var xrot = xpos * cos(angle) - ypos * sin(angle);\n"
    "  var yrot = xpos * sin(angle) + ypos * cos(angle);\n"
    "  xpos = xrot + uniforms.offsetX;\n"
    "  ypos = yrot + uniforms.offsetY;\n"
    "\n"
    "  var output : VertexOutput;\n"
    "  output.v_color = vec4(fade, 1.0 - fade, 0.0, 1.0) + color;\n"
    "  output.Position = vec4(xpos, ypos, 0.0, 1.0);\n"
    "  return output;\n"
    "}\n"
    "\n"
    "@fragment\n"
    "fn frag_main(@location(0) v_color : vec4f) -> @location(0) vec4f {\n"
    "  return v_color;\n"
    "}\n";

enum Mode { MODE_BINDGROUPS, MODE_DYNAMIC, MODE_BUNDLES };

int main(void) {
  long triangles = 20000;
  const char *asked = getenv("FERRITS_TRIANGLES");
  if (asked && *asked) triangles = strtol(asked, NULL, 10);
  if (triangles < 0) triangles = 0;
  long frames = 600;
  const char *wanted = getenv("FERRITS_FRAMES");
  if (wanted && *wanted) frames = strtol(wanted, NULL, 10);
  if (frames <= 0) frames = 600;
  const char *named = getenv("FERRITS_MODE");
  if (!named || !*named) named = "bindgroups";
  enum Mode mode;
  if (strcmp(named, "bindgroups") == 0) mode = MODE_BINDGROUPS;
  else if (strcmp(named, "dynamic") == 0) mode = MODE_DYNAMIC;
  else if (strcmp(named, "bundles") == 0) mode = MODE_BUNDLES;
  else {
    fprintf(stderr, "FERRITS_MODE is bindgroups, dynamic or bundles, not %s\n", named);
    return 1;
  }

  if (!SDL_Init(SDL_INIT_VIDEO)) {
    fprintf(stderr, "SDL_Init: %s\n", SDL_GetError());
    return 1;
  }
  SDL_Window *window = SDL_CreateWindow("salama animometer", 960, 540, SDL_WINDOW_HIGH_PIXEL_DENSITY);
  if (!window) {
    fprintf(stderr, "SDL_CreateWindow: %s\n", SDL_GetError());
    return 1;
  }

  WGPUInstanceDescriptor instance_descriptor = WGPU_INSTANCE_DESCRIPTOR_INIT;
  WGPUInstance instance = wgpuCreateInstance(&instance_descriptor);
  if (!instance) {
    fprintf(stderr, "Dawn could not create an instance\n");
    return 1;
  }
  WGPUSurface surface = make_surface(instance, window);
  if (!surface) return 1;

  AdapterReply adapter_reply = {0};
  WGPURequestAdapterOptions options = WGPU_REQUEST_ADAPTER_OPTIONS_INIT;
  options.compatibleSurface = surface;
  WGPURequestAdapterCallbackInfo adapter_callback = WGPU_REQUEST_ADAPTER_CALLBACK_INFO_INIT;
  adapter_callback.mode = WGPUCallbackMode_AllowProcessEvents;
  adapter_callback.callback = adapter_ready;
  adapter_callback.userdata1 = &adapter_reply;
  wgpuInstanceRequestAdapter(instance, &options, adapter_callback);
  if (!pump(instance, &adapter_reply.done, "request adapter")) return 1;
  if (adapter_reply.status != WGPURequestAdapterStatus_Success || !adapter_reply.handle) return 1;

  DeviceReply device_reply = {0};
  WGPUDeviceDescriptor device_descriptor = WGPU_DEVICE_DESCRIPTOR_INIT;
  device_descriptor.uncapturedErrorCallbackInfo.callback = uncaptured;
  WGPURequestDeviceCallbackInfo device_callback = WGPU_REQUEST_DEVICE_CALLBACK_INFO_INIT;
  device_callback.mode = WGPUCallbackMode_AllowProcessEvents;
  device_callback.callback = device_ready;
  device_callback.userdata1 = &device_reply;
  wgpuAdapterRequestDevice(adapter_reply.handle, &device_descriptor, device_callback);
  if (!pump(instance, &device_reply.done, "request device")) return 1;
  if (device_reply.status != WGPURequestDeviceStatus_Success || !device_reply.handle) return 1;
  WGPUDevice device = device_reply.handle;
  WGPUQueue queue = wgpuDeviceGetQueue(device);

  WGPUSurfaceCapabilities capabilities = WGPU_SURFACE_CAPABILITIES_INIT;
  if (wgpuSurfaceGetCapabilities(surface, adapter_reply.handle, &capabilities) != WGPUStatus_Success ||
      !capabilities.formatCount) {
    fprintf(stderr, "the surface reported no formats\n");
    return 1;
  }
  WGPUTextureFormat format = WGPUTextureFormat_BGRA8Unorm;
  bool supported = false;
  for (size_t i = 0; i < capabilities.formatCount; i++)
    if (capabilities.formats[i] == format) supported = true;
  if (!supported) format = capabilities.formats[0];
  wgpuSurfaceCapabilitiesFreeMembers(capabilities);

  int width = 0, height = 0;
  SDL_GetWindowSizeInPixels(window, &width, &height);
  WGPUSurfaceConfiguration configuration = WGPU_SURFACE_CONFIGURATION_INIT;
  configuration.device = device;
  configuration.format = format;
  configuration.usage = WGPUTextureUsage_RenderAttachment;
  configuration.width = (uint32_t)width;
  configuration.height = (uint32_t)height;
  configuration.alphaMode = WGPUCompositeAlphaMode_Opaque;
  configuration.presentMode = WGPUPresentMode_Fifo;
  wgpuSurfaceConfigure(surface, &configuration);

  WGPUBindGroupLayoutEntry time_entry = WGPU_BIND_GROUP_LAYOUT_ENTRY_INIT;
  time_entry.binding = 0;
  time_entry.visibility = WGPUShaderStage_Vertex;
  time_entry.buffer.type = WGPUBufferBindingType_Uniform;
  time_entry.buffer.minBindingSize = 4;
  WGPUBindGroupLayoutDescriptor time_layout_descriptor = WGPU_BIND_GROUP_LAYOUT_DESCRIPTOR_INIT;
  time_layout_descriptor.entryCount = 1;
  time_layout_descriptor.entries = &time_entry;
  WGPUBindGroupLayout time_layout = wgpuDeviceCreateBindGroupLayout(device, &time_layout_descriptor);

  WGPUBindGroupLayoutEntry uniform_entry = WGPU_BIND_GROUP_LAYOUT_ENTRY_INIT;
  uniform_entry.binding = 0;
  uniform_entry.visibility = WGPUShaderStage_Vertex;
  uniform_entry.buffer.type = WGPUBufferBindingType_Uniform;
  uniform_entry.buffer.minBindingSize = 20;
  WGPUBindGroupLayoutDescriptor uniform_layout_descriptor = WGPU_BIND_GROUP_LAYOUT_DESCRIPTOR_INIT;
  uniform_layout_descriptor.entryCount = 1;
  uniform_layout_descriptor.entries = &uniform_entry;
  WGPUBindGroupLayout uniform_layout = wgpuDeviceCreateBindGroupLayout(device, &uniform_layout_descriptor);

  WGPUBindGroupLayoutEntry dynamic_entry = uniform_entry;
  dynamic_entry.buffer.hasDynamicOffset = true;
  WGPUBindGroupLayoutDescriptor dynamic_layout_descriptor = WGPU_BIND_GROUP_LAYOUT_DESCRIPTOR_INIT;
  dynamic_layout_descriptor.entryCount = 1;
  dynamic_layout_descriptor.entries = &dynamic_entry;
  WGPUBindGroupLayout dynamic_layout = wgpuDeviceCreateBindGroupLayout(device, &dynamic_layout_descriptor);

  WGPUShaderSourceWGSL wgsl = WGPU_SHADER_SOURCE_WGSL_INIT;
  wgsl.code = text(SHADER);
  WGPUShaderModuleDescriptor module_descriptor = WGPU_SHADER_MODULE_DESCRIPTOR_INIT;
  module_descriptor.nextInChain = &wgsl.chain;
  WGPUShaderModule shader = wgpuDeviceCreateShaderModule(device, &module_descriptor);

  const uint64_t vec4_size = 16;
  WGPUVertexAttribute attributes[2] = {WGPU_VERTEX_ATTRIBUTE_INIT, WGPU_VERTEX_ATTRIBUTE_INIT};
  attributes[0].shaderLocation = 0;
  attributes[0].offset = 0;
  attributes[0].format = WGPUVertexFormat_Float32x4;
  attributes[1].shaderLocation = 1;
  attributes[1].offset = vec4_size;
  attributes[1].format = WGPUVertexFormat_Float32x4;
  WGPUVertexBufferLayout vertex_layout = WGPU_VERTEX_BUFFER_LAYOUT_INIT;
  vertex_layout.arrayStride = 2 * vec4_size;
  vertex_layout.stepMode = WGPUVertexStepMode_Vertex;
  vertex_layout.attributeCount = 2;
  vertex_layout.attributes = attributes;

  WGPUColorTargetState target = WGPU_COLOR_TARGET_STATE_INIT;
  target.format = format;
  WGPUFragmentState fragment = WGPU_FRAGMENT_STATE_INIT;
  fragment.module = shader;
  fragment.entryPoint = text("frag_main");
  fragment.targetCount = 1;
  fragment.targets = &target;

  WGPUBindGroupLayout static_layouts[2] = {time_layout, uniform_layout};
  WGPUPipelineLayoutDescriptor static_pipeline_layout = WGPU_PIPELINE_LAYOUT_DESCRIPTOR_INIT;
  static_pipeline_layout.bindGroupLayoutCount = 2;
  static_pipeline_layout.bindGroupLayouts = static_layouts;
  WGPUBindGroupLayout dynamic_layouts[2] = {time_layout, dynamic_layout};
  WGPUPipelineLayoutDescriptor dynamic_pipeline_layout = WGPU_PIPELINE_LAYOUT_DESCRIPTOR_INIT;
  dynamic_pipeline_layout.bindGroupLayoutCount = 2;
  dynamic_pipeline_layout.bindGroupLayouts = dynamic_layouts;

  WGPURenderPipelineDescriptor pipeline_descriptor = WGPU_RENDER_PIPELINE_DESCRIPTOR_INIT;
  pipeline_descriptor.vertex.module = shader;
  pipeline_descriptor.vertex.entryPoint = text("vert_main");
  pipeline_descriptor.vertex.bufferCount = 1;
  pipeline_descriptor.vertex.buffers = &vertex_layout;
  pipeline_descriptor.fragment = &fragment;
  pipeline_descriptor.primitive.topology = WGPUPrimitiveTopology_TriangleList;
  pipeline_descriptor.primitive.frontFace = WGPUFrontFace_CCW;
  pipeline_descriptor.primitive.cullMode = WGPUCullMode_None;

  pipeline_descriptor.layout = wgpuDeviceCreatePipelineLayout(device, &static_pipeline_layout);
  WGPURenderPipeline pipeline = wgpuDeviceCreateRenderPipeline(device, &pipeline_descriptor);
  pipeline_descriptor.layout = wgpuDeviceCreatePipelineLayout(device, &dynamic_pipeline_layout);
  WGPURenderPipeline dynamic_pipeline = wgpuDeviceCreateRenderPipeline(device, &pipeline_descriptor);

  WGPUBufferDescriptor vertex_descriptor = WGPU_BUFFER_DESCRIPTOR_INIT;
  vertex_descriptor.size = 2 * 3 * vec4_size;
  vertex_descriptor.usage = WGPUBufferUsage_Vertex;
  vertex_descriptor.mappedAtCreation = true;
  WGPUBuffer vertex_buffer = wgpuDeviceCreateBuffer(device, &vertex_descriptor);
  static const float VERTICES[24] = {
    0, 0.1f, 0, 1,      1, 0, 0, 1,
    -0.1f, -0.1f, 0, 1, 0, 1, 0, 1,
    0.1f, -0.1f, 0, 1,  0, 0, 1, 1,
  };
  memcpy(wgpuBufferGetMappedRange(vertex_buffer, 0, sizeof(VERTICES)), VERTICES, sizeof(VERTICES));
  wgpuBufferUnmap(vertex_buffer);

  const uint64_t aligned_uniform_bytes = 256;
  const size_t aligned_uniform_floats = aligned_uniform_bytes / 4;
  WGPUBufferDescriptor uniform_descriptor = WGPU_BUFFER_DESCRIPTOR_INIT;
  uniform_descriptor.size = (uint64_t)(triangles > 0 ? triangles : 1) * aligned_uniform_bytes + 4;
  uniform_descriptor.usage = WGPUBufferUsage_CopyDst | WGPUBufferUsage_Uniform;
  WGPUBuffer uniform_buffer = wgpuDeviceCreateBuffer(device, &uniform_descriptor);

  size_t floats = (size_t)triangles * aligned_uniform_floats;
  float *uniform_data = calloc(floats ? floats : 1, sizeof(float));
  WGPUBindGroup *bind_groups = calloc((size_t)(triangles ? triangles : 1), sizeof(WGPUBindGroup));
  if (!uniform_data || !bind_groups) {
    fprintf(stderr, "out of memory for %ld triangles\n", triangles);
    return 1;
  }
  for (long i = 0; i < triangles; i++) {
    float *slot = uniform_data + (size_t)i * aligned_uniform_floats;
    slot[0] = (float)rand() / (float)RAND_MAX * 0.2f + 0.2f;
    slot[1] = 0.9f * 2.0f * ((float)rand() / (float)RAND_MAX - 0.5f);
    slot[2] = 0.9f * 2.0f * ((float)rand() / (float)RAND_MAX - 0.5f);
    slot[3] = (float)rand() / (float)RAND_MAX * 1.5f + 0.5f;
    slot[4] = (float)rand() / (float)RAND_MAX * 10.0f;
    WGPUBindGroupEntry entry = WGPU_BIND_GROUP_ENTRY_INIT;
    entry.binding = 0;
    entry.buffer = uniform_buffer;
    entry.offset = (uint64_t)i * aligned_uniform_bytes;
    entry.size = 24;
    WGPUBindGroupDescriptor descriptor = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
    descriptor.layout = uniform_layout;
    descriptor.entryCount = 1;
    descriptor.entries = &entry;
    bind_groups[i] = wgpuDeviceCreateBindGroup(device, &descriptor);
  }

  WGPUBindGroupEntry dynamic_binding = WGPU_BIND_GROUP_ENTRY_INIT;
  dynamic_binding.binding = 0;
  dynamic_binding.buffer = uniform_buffer;
  dynamic_binding.offset = 0;
  dynamic_binding.size = 24;
  WGPUBindGroupDescriptor dynamic_group_descriptor = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
  dynamic_group_descriptor.layout = dynamic_layout;
  dynamic_group_descriptor.entryCount = 1;
  dynamic_group_descriptor.entries = &dynamic_binding;
  WGPUBindGroup dynamic_group = wgpuDeviceCreateBindGroup(device, &dynamic_group_descriptor);

  uint64_t time_offset = (uint64_t)triangles * aligned_uniform_bytes;
  WGPUBindGroupEntry time_binding = WGPU_BIND_GROUP_ENTRY_INIT;
  time_binding.binding = 0;
  time_binding.buffer = uniform_buffer;
  time_binding.offset = time_offset;
  time_binding.size = 4;
  WGPUBindGroupDescriptor time_group_descriptor = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
  time_group_descriptor.layout = time_layout;
  time_group_descriptor.entryCount = 1;
  time_group_descriptor.entries = &time_binding;
  WGPUBindGroup time_group = wgpuDeviceCreateBindGroup(device, &time_group_descriptor);

  wgpuQueueWriteBuffer(queue, uniform_buffer, 0, uniform_data, floats * sizeof(float));

  WGPURenderBundle bundle = NULL;
  if (mode == MODE_BUNDLES) {
    WGPURenderBundleEncoderDescriptor bundle_descriptor = WGPU_RENDER_BUNDLE_ENCODER_DESCRIPTOR_INIT;
    bundle_descriptor.colorFormatCount = 1;
    bundle_descriptor.colorFormats = &format;
    WGPURenderBundleEncoder encoder = wgpuDeviceCreateRenderBundleEncoder(device, &bundle_descriptor);
    wgpuRenderBundleEncoderSetPipeline(encoder, pipeline);
    wgpuRenderBundleEncoderSetVertexBuffer(encoder, 0, vertex_buffer, 0, WGPU_WHOLE_SIZE);
    wgpuRenderBundleEncoderSetBindGroup(encoder, 0, time_group, 0, NULL);
    for (long i = 0; i < triangles; i++) {
      wgpuRenderBundleEncoderSetBindGroup(encoder, 1, bind_groups[i], 0, NULL);
      wgpuRenderBundleEncoderDraw(encoder, 3, 1, 0, 0);
    }
    WGPURenderBundleDescriptor finish = WGPU_RENDER_BUNDLE_DESCRIPTOR_INIT;
    bundle = wgpuRenderBundleEncoderFinish(encoder, &finish);
    wgpuRenderBundleEncoderRelease(encoder);
  }

  float uniform_time = 0;
  double js_avg = -1, frame_avg = -1, previous = -1;
  long drawn = 0;
  double started_at = now_ms();
  for (long i = 0; i < frames; i++) {
    SDL_Event event;
    while (SDL_PollEvent(&event)) {
      if (event.type == SDL_EVENT_QUIT) i = frames;
    }
    // Acquiring blocks: FIFO presentation makes this the wait the display
    // paces the loop with, and it is what `requestAnimationFrame` waits for
    // in a page and what `window.nextFrame()` waits for in the TypeScript.
    // Timing it here rather than before the clock starts would put a vertical
    // blank inside the number, which reads as a flat 16.6 ms at every size.
    WGPUSurfaceTexture acquired = WGPU_SURFACE_TEXTURE_INIT;
    wgpuSurfaceGetCurrentTexture(surface, &acquired);
    if (!acquired.texture) break;

    double timestamp = now_ms();
    double frame_time = previous < 0 ? 0 : timestamp - previous;
    previous = timestamp;

    double start = now_ms();
    uniform_time = (float)((timestamp - started_at) / 1000.0);
    wgpuQueueWriteBuffer(queue, uniform_buffer, time_offset, &uniform_time, sizeof(uniform_time));

    WGPUTextureViewDescriptor view_descriptor = WGPU_TEXTURE_VIEW_DESCRIPTOR_INIT;
    WGPUTextureView view = wgpuTextureCreateView(acquired.texture, &view_descriptor);
    WGPURenderPassColorAttachment attachment = WGPU_RENDER_PASS_COLOR_ATTACHMENT_INIT;
    attachment.view = view;
    attachment.loadOp = WGPULoadOp_Clear;
    attachment.storeOp = WGPUStoreOp_Store;
    attachment.clearValue = (WGPUColor){0, 0, 0, 1};
    WGPURenderPassDescriptor pass_descriptor = WGPU_RENDER_PASS_DESCRIPTOR_INIT;
    pass_descriptor.colorAttachmentCount = 1;
    pass_descriptor.colorAttachments = &attachment;

    WGPUCommandEncoderDescriptor encoder_descriptor = WGPU_COMMAND_ENCODER_DESCRIPTOR_INIT;
    WGPUCommandEncoder encoder = wgpuDeviceCreateCommandEncoder(device, &encoder_descriptor);
    WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(encoder, &pass_descriptor);
    if (bundle) {
      wgpuRenderPassEncoderExecuteBundles(pass, 1, &bundle);
    } else {
      wgpuRenderPassEncoderSetPipeline(pass, mode == MODE_DYNAMIC ? dynamic_pipeline : pipeline);
      wgpuRenderPassEncoderSetVertexBuffer(pass, 0, vertex_buffer, 0, WGPU_WHOLE_SIZE);
      wgpuRenderPassEncoderSetBindGroup(pass, 0, time_group, 0, NULL);
      for (long t = 0; t < triangles; t++) {
        if (mode == MODE_DYNAMIC) {
          uint32_t offset = (uint32_t)((uint64_t)t * aligned_uniform_bytes);
          wgpuRenderPassEncoderSetBindGroup(pass, 1, dynamic_group, 1, &offset);
        } else {
          wgpuRenderPassEncoderSetBindGroup(pass, 1, bind_groups[t], 0, NULL);
        }
        wgpuRenderPassEncoderDraw(pass, 3, 1, 0, 0);
      }
    }
    wgpuRenderPassEncoderEnd(pass);
    WGPUCommandBufferDescriptor buffer_descriptor = WGPU_COMMAND_BUFFER_DESCRIPTOR_INIT;
    WGPUCommandBuffer commands = wgpuCommandEncoderFinish(encoder, &buffer_descriptor);
    wgpuQueueSubmit(queue, 1, &commands);
    double js_time = now_ms() - start;

    wgpuSurfacePresent(surface);
    wgpuCommandBufferRelease(commands);
    wgpuRenderPassEncoderRelease(pass);
    wgpuCommandEncoderRelease(encoder);
    wgpuTextureViewRelease(view);
    wgpuTextureRelease(acquired.texture);
    wgpuInstanceProcessEvents(instance);

    if (frame_avg < 0) frame_avg = frame_time;
    if (js_avg < 0) js_avg = js_time;
    const double w = 0.2;
    frame_avg = (1 - w) * frame_avg + w * frame_time;
    js_avg = (1 - w) * js_avg + w * js_time;
    drawn++;
  }

  printf("animometer: %ld triangles, %s, %ld frames\n", triangles, named, drawn);
  printf("Avg Javascript: %.2f ms\n", js_avg < 0 ? 0 : js_avg);
  printf("Avg Frame: %.2f ms\n", frame_avg < 0 ? 0 : frame_avg);

  if (bundle) wgpuRenderBundleRelease(bundle);
  for (long i = 0; i < triangles; i++) wgpuBindGroupRelease(bind_groups[i]);
  free(bind_groups);
  free(uniform_data);
  wgpuBindGroupRelease(dynamic_group);
  wgpuBindGroupRelease(time_group);
  wgpuBufferDestroy(uniform_buffer);
  wgpuBufferRelease(uniform_buffer);
  wgpuBufferDestroy(vertex_buffer);
  wgpuBufferRelease(vertex_buffer);
  wgpuRenderPipelineRelease(dynamic_pipeline);
  wgpuRenderPipelineRelease(pipeline);
  wgpuShaderModuleRelease(shader);
  wgpuBindGroupLayoutRelease(dynamic_layout);
  wgpuBindGroupLayoutRelease(uniform_layout);
  wgpuBindGroupLayoutRelease(time_layout);
  wgpuQueueRelease(queue);
  wgpuSurfaceUnconfigure(surface);
  wgpuSurfaceRelease(surface);
  wgpuDeviceDestroy(device);
  wgpuDeviceRelease(device);
  wgpuAdapterRelease(adapter_reply.handle);
  wgpuInstanceRelease(instance);
  SDL_DestroyWindow(window);
  SDL_Quit();
  return 0;
}
