// The same frame loop as `frames.ts`, written against Dawn's C ABI and SDL3.
//
// One triangle a frame, a uniform written per frame, FIFO presentation, and
// the same three numbers at the end: frames presented, the rate the display
// paced them at, and the processor time one frame cost. `README.md` has the
// command that builds it.
#define _POSIX_C_SOURCE 200809L
#include <dawn/webgpu.h>

#include <SDL3/SDL.h>

#include <errno.h>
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
    "@group(0) @binding(0) var<uniform> tint: vec4f;\n"
    "@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {\n"
    "  let corners = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));\n"
    "  return vec4f(corners[i], 0.0, 1.0);\n"
    "}\n"
    "@fragment fn fragment() -> @location(0) vec4f { return tint; }\n";

int main(void) {
  long total = 600;
  const char *asked = getenv("FERRITS_WEBGPU_FRAMES");
  if (asked && *asked) total = strtol(asked, NULL, 10);
  if (total <= 0) total = 600;
  long draws = 1;
  const char *wanted = getenv("FERRITS_WEBGPU_DRAWS");
  if (wanted && *wanted) draws = strtol(wanted, NULL, 10);
  if (draws <= 0) draws = 1;

  if (!SDL_Init(SDL_INIT_VIDEO)) {
    fprintf(stderr, "SDL_Init: %s\n", SDL_GetError());
    return 1;
  }
  SDL_Window *window = SDL_CreateWindow("salama webgpu frames", 960, 540, SDL_WINDOW_HIGH_PIXEL_DENSITY);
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

  WGPUShaderSourceWGSL wgsl = WGPU_SHADER_SOURCE_WGSL_INIT;
  wgsl.code = text(SHADER);
  WGPUShaderModuleDescriptor module_descriptor = WGPU_SHADER_MODULE_DESCRIPTOR_INIT;
  module_descriptor.nextInChain = &wgsl.chain;
  WGPUShaderModule shader = wgpuDeviceCreateShaderModule(device, &module_descriptor);

  WGPUColorTargetState target = WGPU_COLOR_TARGET_STATE_INIT;
  target.format = format;
  WGPUFragmentState fragment = WGPU_FRAGMENT_STATE_INIT;
  fragment.module = shader;
  fragment.entryPoint = text("fragment");
  fragment.targetCount = 1;
  fragment.targets = &target;
  WGPURenderPipelineDescriptor pipeline_descriptor = WGPU_RENDER_PIPELINE_DESCRIPTOR_INIT;
  pipeline_descriptor.vertex.module = shader;
  pipeline_descriptor.vertex.entryPoint = text("vertex");
  pipeline_descriptor.fragment = &fragment;
  WGPURenderPipeline pipeline = wgpuDeviceCreateRenderPipeline(device, &pipeline_descriptor);

  WGPUBufferDescriptor uniform_descriptor = WGPU_BUFFER_DESCRIPTOR_INIT;
  uniform_descriptor.size = 16;
  uniform_descriptor.usage = WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst;
  WGPUBuffer uniform = wgpuDeviceCreateBuffer(device, &uniform_descriptor);

  WGPUBindGroupLayout layout = wgpuRenderPipelineGetBindGroupLayout(pipeline, 0);
  WGPUBindGroupEntry entry = WGPU_BIND_GROUP_ENTRY_INIT;
  entry.binding = 0;
  entry.buffer = uniform;
  entry.size = 16;
  WGPUBindGroupDescriptor group_descriptor = WGPU_BIND_GROUP_DESCRIPTOR_INIT;
  group_descriptor.layout = layout;
  group_descriptor.entryCount = 1;
  group_descriptor.entries = &entry;
  WGPUBindGroup group = wgpuDeviceCreateBindGroup(device, &group_descriptor);

  long presented = 0;
  float tint[4] = {0, 0.25f, 0, 1};
  double start = clock_seconds(CLOCK_MONOTONIC);
  double cpu_before = clock_seconds(CLOCK_PROCESS_CPUTIME_ID);
  for (long frame = 0; frame < total; frame++) {
    SDL_Event event;
    while (SDL_PollEvent(&event)) {
      if (event.type == SDL_EVENT_QUIT) frame = total;
    }
    WGPUSurfaceTexture acquired = WGPU_SURFACE_TEXTURE_INIT;
    wgpuSurfaceGetCurrentTexture(surface, &acquired);
    if (!acquired.texture) break;
    if (acquired.status == WGPUSurfaceGetCurrentTextureStatus_Outdated) {
      wgpuTextureRelease(acquired.texture);
      SDL_GetWindowSizeInPixels(window, &width, &height);
      configuration.width = (uint32_t)width;
      configuration.height = (uint32_t)height;
      wgpuSurfaceUnconfigure(surface);
      wgpuSurfaceConfigure(surface, &configuration);
      continue;
    }
    tint[0] = (float)(frame % 120) / 120.0f;
    tint[2] = 1.0f - (float)(frame % 120) / 120.0f;
    wgpuQueueWriteBuffer(queue, uniform, 0, tint, sizeof(tint));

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
    wgpuRenderPassEncoderSetPipeline(pass, pipeline);
    wgpuRenderPassEncoderSetBindGroup(pass, 0, group, 0, NULL);
    for (long draw = 0; draw < draws; draw++) wgpuRenderPassEncoderDraw(pass, 3, 1, 0, 0);
    wgpuRenderPassEncoderEnd(pass);
    WGPUCommandBufferDescriptor buffer_descriptor = WGPU_COMMAND_BUFFER_DESCRIPTOR_INIT;
    WGPUCommandBuffer commands = wgpuCommandEncoderFinish(encoder, &buffer_descriptor);
    wgpuQueueSubmit(queue, 1, &commands);
    wgpuSurfacePresent(surface);
    presented++;

    wgpuCommandBufferRelease(commands);
    wgpuRenderPassEncoderRelease(pass);
    wgpuCommandEncoderRelease(encoder);
    wgpuTextureViewRelease(view);
    wgpuTextureRelease(acquired.texture);
    wgpuInstanceProcessEvents(instance);
  }
  double seconds = clock_seconds(CLOCK_MONOTONIC) - start;
  double cpu = clock_seconds(CLOCK_PROCESS_CPUTIME_ID) - cpu_before;

  printf("frames:    %ld presented, 0 reused in %.2fs\n", presented, seconds);
  printf("rate:      %.1f fps\n", (double)presented / seconds);
  printf("processor: %.1f us per frame\n", cpu * 1000000.0 / (double)(presented ? presented : 1));

  wgpuBindGroupRelease(group);
  wgpuBindGroupLayoutRelease(layout);
  wgpuBufferDestroy(uniform);
  wgpuBufferRelease(uniform);
  wgpuRenderPipelineRelease(pipeline);
  wgpuShaderModuleRelease(shader);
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
