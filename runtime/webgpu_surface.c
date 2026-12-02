// A WebGPU canvas over a native window: the surface Dawn presents to, sized
// and configured the way the standard's `GPUCanvasContext` is. The one part of
// WebGPU that names SDL, which is why it is not in `webgpu.c`
// (`webgpu_native.h` says why that matters).
#include "webgpu.h"

#if !defined(TS_BROWSER) && !defined(__wasi__)

#include "webgpu_native.h"
#include "except.h"
#include "text.h"
#include "webgpu_enums.h"
#include "webgpu_records.h"
#include "window_client.h"
#include <SDL3/SDL_metal.h>

static void gpu_canvas_drop(TsGpuValue *value);
static void gpu_canvas_device_destroyed(TsGpuValue *device);

struct GpuCanvas {
  TsiWindow *window;
  WGPUSurface surface;
  SDL_MetalView metal_view;
  TsGpuValue *device;
  TsGpuValue *surface_device;
  WGPUTexture current;
  WGPUSurfaceConfiguration configuration;
  WGPUTextureFormat *view_formats;
  size_t view_formats_bytes;
  TsiLoopSource *present;
  double window_id;
  uint64_t generation;
  size_t retiring;
  uint64_t pixels;
  bool sized;
  bool dropping;
  bool claimed;
  bool presentable;
  bool reconfigure;
  WGPUSurfaceGetCurrentTextureStatus acquisition_status;
};

static void gpu_canvas_advance(GpuCanvas *canvas) {
  if (canvas->generation == UINT64_C(9007199254740991))
    trap("WebGPU canvas generation exhausted");
  canvas->generation++;
}

static GpuCanvas *gpu_canvas_require(TsGpuValue *value, bool open) {
  tsi_gpu_require(value, TSI_GPU_CANVAS);
  if (!value->canvas) tsi_throw_dom("InvalidStateError", "WebGPU canvas has been released");
  if (open && !tsi_window_is_open(value->canvas->window))
    tsi_throw_dom("InvalidStateError", "The WebGPU window is closed");
  return value->canvas;
}

static void gpu_canvas_expire(GpuCanvas *canvas) {
  if (canvas->present) tsi_loop_source_schedule(canvas->present, -1);
  WGPUTexture current = canvas->current;
  canvas->current = NULL;
  canvas->presentable = false;
  if (current) {
    tsi_gpu.TextureDestroy(current);
    tsi_gpu.TextureRelease(current);
  }
  gpu_canvas_advance(canvas);
}

static void gpu_canvas_free(GpuCanvas *canvas) {
  if (canvas->retiring || !canvas->dropping) return;
  if (canvas->present) tsi_loop_source_remove(canvas->present);
  canvas->present = NULL;
  if (canvas->metal_view) SDL_Metal_DestroyView(canvas->metal_view);
  if (canvas->claimed) tsi_window_unclaim_renderer(canvas->window, canvas);
  tsi_window_release(canvas->window);
  tsi_bump_free(canvas, sizeof(*canvas));
}

static WGPUSurface gpu_canvas_surface(TsGpuValue *instance, GpuCanvas *canvas) {
  SDL_Window *window = tsi_window_sdl(canvas->window);
  SDL_PropertiesID properties = SDL_GetWindowProperties(window);
  if (!properties) return NULL;
  WGPUSurfaceDescriptor descriptor = WGPU_SURFACE_DESCRIPTOR_INIT;
  WGPUSurfaceSourceWindowsHWND win32 = WGPU_SURFACE_SOURCE_WINDOWS_HWND_INIT;
  WGPUSurfaceSourceWaylandSurface wayland = WGPU_SURFACE_SOURCE_WAYLAND_SURFACE_INIT;
  WGPUSurfaceSourceXlibWindow xlib = WGPU_SURFACE_SOURCE_XLIB_WINDOW_INIT;
  WGPUSurfaceSourceMetalLayer metal = WGPU_SURFACE_SOURCE_METAL_LAYER_INIT;
  win32.hwnd = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_WIN32_HWND_POINTER, NULL);
  win32.hinstance = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_WIN32_INSTANCE_POINTER, NULL);
  wayland.display = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER, NULL);
  wayland.surface = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER, NULL);
  xlib.display = SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_X11_DISPLAY_POINTER, NULL);
  xlib.window = (uint64_t)SDL_GetNumberProperty(properties, SDL_PROP_WINDOW_X11_WINDOW_NUMBER, 0);
  if (win32.hwnd && win32.hinstance) descriptor.nextInChain = &win32.chain;
  else if (wayland.display && wayland.surface) descriptor.nextInChain = &wayland.chain;
  else if (xlib.display && xlib.window) descriptor.nextInChain = &xlib.chain;
  else if (SDL_GetPointerProperty(properties, SDL_PROP_WINDOW_COCOA_WINDOW_POINTER, NULL)) {
    if (!canvas->metal_view) canvas->metal_view = SDL_Metal_CreateView(window);
    if (!canvas->metal_view) return NULL;
    metal.layer = SDL_Metal_GetLayer(canvas->metal_view);
    if (!metal.layer) return NULL;
    descriptor.nextInChain = &metal.chain;
  } else {
    SDL_SetError("This SDL backend has no supported Dawn surface source");
    return NULL;
  }
  if (!tsi_window_is_open(canvas->window)) {
    SDL_SetError("The WebGPU window closed while creating its surface");
    return NULL;
  }
  return tsi_gpu.InstanceCreateSurface(instance->handle.instance, &descriptor);
}

static bool gpu_canvas_pixels(GpuCanvas *canvas, uint32_t *width, uint32_t *height) {
  int w = 0, h = 0;
  if (!SDL_GetWindowSizeInPixels(tsi_window_sdl(canvas->window), &w, &h) || w < 0 || h < 0) return false;
  *width = (uint32_t)w;
  *height = (uint32_t)h;
  return tsi_window_is_open(canvas->window);
}

static void gpu_canvas_apply(GpuCanvas *canvas) {
  tsi_gpu.SurfaceUnconfigure(canvas->surface);
  tsi_gpu.SurfaceConfigure(canvas->surface, &canvas->configuration);
  canvas->reconfigure = false;
}

static void gpu_canvas_resize(GpuCanvas *canvas) {
  if (!canvas->device) return;
  // The window counts the pixel-size changes it delivered, so a frame that
  // did not resize asks the platform nothing. `SDL_GetWindowSizeInPixels` a
  // frame was four thousand instructions of the twenty this loop was over C.
  uint64_t pixels = tsi_window_pixels(canvas->window);
  if (canvas->sized && pixels == canvas->pixels && !canvas->reconfigure) return;
  canvas->pixels = pixels;
  canvas->sized = true;
  uint32_t width, height;
  if (!gpu_canvas_pixels(canvas, &width, &height))
    tsi_throw_dom("InvalidStateError", "Cannot query the WebGPU window pixel size");
  if (width != canvas->configuration.width || height != canvas->configuration.height ||
      (canvas->reconfigure && !canvas->current)) {
    gpu_canvas_expire(canvas);
    canvas->configuration.width = width;
    canvas->configuration.height = height;
    gpu_canvas_apply(canvas);
  }
}

// The end of the turn that acquired the texture, which is where a page
// presents one: the program has encoded and submitted its frame by the time
// the loop polls again, and the next acquisition answers a new texture.
//
// A frame-interval timer was the other option and lost half the frames. Its
// deadline is the next frame boundary, which is also when the reader waiting
// on `nextFrame` wakes, so a program drawing once per frame overwrote the
// texture it had not presented yet.
static double gpu_canvas_present(void *context) {
  TsGpuValue *value = context;
  ts_gpu_dup(value);
  GpuCanvas *canvas = value->canvas;
  if (canvas) {
    if (canvas->presentable && canvas->device && !canvas->device->destroyed &&
        tsi_window_is_open(canvas->window))
      (void)tsi_gpu.SurfacePresent(canvas->surface);
    gpu_canvas_expire(canvas);
  }
  ts_gpu_drop(value);
  return -1;
}

TsGpuValue *ts_gpu_canvas(TsGpuValue *instance, double window_id) {
  tsi_gpu_require(instance, TSI_GPU_INSTANCE);
  TsiWindow *window = tsi_window_acquire_id(window_id);
  if (SDL_GetWindowFlags(tsi_window_sdl(window)) & SDL_WINDOW_OPENGL) {
    tsi_window_release(window);
    tsi_throw_dom("InvalidStateError", "An OpenGL window cannot acquire a WebGPU context");
  }
  TsGpuValue *value = tsi_gpu_new(TSI_GPU_CANVAS, instance);
  GpuCanvas *canvas = tsi_bump_k(sizeof(*canvas), TS_K_MISC);
  *canvas = (GpuCanvas){.window = window, .window_id = window_id};
  value->canvas = canvas;
  value->cleanup = gpu_canvas_drop;
  if (!tsi_window_claim_renderer(window, canvas)) {
    void *error = tsi_dom_exception("InvalidStateError", SDL_GetError());
    ts_gpu_drop(value);
    ts_throw(error, tsi_error_ops);
  }
  canvas->claimed = true;
  canvas->surface = gpu_canvas_surface(instance, canvas);
  if (!canvas->surface) {
    void *error = tsi_dom_exception("NotSupportedError", SDL_GetError());
    ts_gpu_drop(value);
    ts_throw(error, tsi_error_ops);
  }
  return value;
}

void ts_gpu_canvas_unconfigure(TsGpuValue *value) {
  GpuCanvas *canvas = gpu_canvas_require(value, false);
  gpu_canvas_expire(canvas);
  if (canvas->device) tsi_gpu.SurfaceUnconfigure(canvas->surface);
  TsGpuValue *device = canvas->device;
  canvas->device = NULL;
  if (canvas->view_formats) tsi_bump_free(canvas->view_formats, canvas->view_formats_bytes);
  canvas->view_formats = NULL;
  canvas->view_formats_bytes = 0;
  canvas->configuration = WGPU_SURFACE_CONFIGURATION_INIT;
  canvas->reconfigure = false;
  ts_gpu_drop(device);
}

// The acquisition resizes; this only says whether the texture a program holds
// is still the frame's, which a resize has already expired through the
// present that ended the last one.
double ts_gpu_canvas_generation(TsGpuValue *value) {
  return (double)gpu_canvas_require(value, true)->generation;
}

static void gpu_canvas_texture_destroyed(TsGpuValue *texture) {
  GpuCanvas *canvas = texture->parent->canvas;
  if (canvas && canvas->current == texture->handle.texture) {
    canvas->presentable = false;
    canvas->reconfigure = true;
  }
}

TsGpuValue *ts_gpu_canvas_texture(TsGpuValue *value) {
  GpuCanvas *canvas = gpu_canvas_require(value, true);
  if (!canvas->device) tsi_throw_dom("InvalidStateError", "WebGPU canvas is not configured");
  gpu_canvas_resize(canvas);
  if (!canvas->current) {
    WGPUSurfaceTexture acquired = WGPU_SURFACE_TEXTURE_INIT;
    tsi_gpu.SurfaceGetCurrentTexture(canvas->surface, &acquired);
    if (acquired.status == WGPUSurfaceGetCurrentTextureStatus_Outdated) {
      if (acquired.texture) tsi_gpu.TextureRelease(acquired.texture);
      acquired = WGPU_SURFACE_TEXTURE_INIT;
      uint32_t width, height;
      if (gpu_canvas_pixels(canvas, &width, &height)) {
        canvas->configuration.width = width;
        canvas->configuration.height = height;
        gpu_canvas_apply(canvas);
        tsi_gpu.SurfaceGetCurrentTexture(canvas->surface, &acquired);
      }
    }
    canvas->acquisition_status = acquired.status;
    canvas->presentable = acquired.texture &&
      (acquired.status == WGPUSurfaceGetCurrentTextureStatus_SuccessOptimal ||
       acquired.status == WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal);
    canvas->reconfigure = acquired.status == WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal;
    if (canvas->presentable) canvas->current = acquired.texture;
    else {
      if (acquired.texture) tsi_gpu.TextureRelease(acquired.texture);
      WGPUTextureDescriptor descriptor = WGPU_TEXTURE_DESCRIPTOR_INIT;
      descriptor.dimension = WGPUTextureDimension_2D;
      descriptor.format = canvas->configuration.format;
      descriptor.usage = canvas->configuration.usage;
      descriptor.size = (WGPUExtent3D){canvas->configuration.width, canvas->configuration.height, 1};
      descriptor.viewFormatCount = canvas->configuration.viewFormatCount;
      descriptor.viewFormats = canvas->configuration.viewFormats;
      canvas->current = tsi_gpu.DeviceCreateErrorTexture(canvas->device->handle.device, &descriptor);
    }
    if (!canvas->current) tsi_throw_dom("OperationError", "Dawn did not return a surface texture");
    if (!canvas->present) {
      // Unreferenced, as the frame request it replaces was: a pending present
      // is not a reason to keep the loop alive.
      canvas->present = tsi_loop_source_new(gpu_canvas_present, NULL, value);
      if (!canvas->present) {
        gpu_canvas_expire(canvas);
        tsi_throw_dom("OperationError", "Cannot register the WebGPU presentation source");
      }
      tsi_loop_source_ref(canvas->present, 0);
    }
    tsi_loop_source_schedule(canvas->present, 0);
  }
  tsi_gpu.TextureAddRef(canvas->current);
  TsGpuValue *texture = tsi_gpu_new(TSI_GPU_TEXTURE, value);
  texture->handle.texture = canvas->current;
  texture->resource_device = canvas->device;
  texture->destroy_notify = gpu_canvas_texture_destroyed;
  ts_gpu_dup(texture->resource_device);
  return texture;
}

typedef struct GpuCanvasRetired {
  struct GpuCanvasRetired *next;
  GpuCanvas *canvas;
  TsGpuValue *device;
  GpuPending *pending;
} GpuCanvasRetired;

static GpuCanvasRetired *gpu_canvas_lost;

static void gpu_canvas_finish_retirement(GpuCanvasRetired *retired) {
  GpuCanvas *canvas = retired->canvas;
  TsGpuValue *device = retired->device;
  canvas->retiring--;
  tsi_bump_free(retired, sizeof(*retired));
  ts_gpu_drop(device);
  gpu_canvas_free(canvas);
}

static void gpu_canvas_retired(void *context) {
  GpuCanvasRetired *retired = context;
  retired->next = gpu_canvas_lost;
  gpu_canvas_lost = retired;
  fputs("WebGPU window lease retained until its lost device is destroyed\n", stderr);
}

static void gpu_canvas_work_done(WGPUQueueWorkDoneStatus status, WGPUStringView message,
    void *context, void *unused) {
  (void)message;
  (void)unused;
  GpuCanvasRetired *retired = context;
  GpuPending *pending = retired->pending;
  retired->pending = NULL;
  tsi_promise_settle_void(pending->promise);
  tsi_gpu_finish_pending(pending);
  if (status == WGPUQueueWorkDoneStatus_Success || retired->device->destroyed)
    gpu_canvas_finish_retirement(retired);
  else gpu_canvas_retired(retired);
}

static void gpu_canvas_retire_surface(GpuCanvas *canvas) {
  WGPUSurface surface = canvas->surface;
  canvas->surface = NULL;
  if (surface) tsi_gpu.SurfaceRelease(surface);
  TsGpuValue *device = canvas->surface_device;
  canvas->surface_device = NULL;
  if (!device) return;
  if (device->destroyed) { ts_gpu_drop(device); return; }
  GpuCanvasRetired *retired = tsi_bump_k(sizeof(*retired), TS_K_MISC);
  *retired = (GpuCanvasRetired){.canvas = canvas, .device = device};
  canvas->retiring++;
  WGPUFutureWaitInfo lost = WGPU_FUTURE_WAIT_INFO_INIT;
  lost.future = tsi_gpu.DeviceGetLostFuture(device->handle.device);
  WGPUWaitStatus status = tsi_gpu.InstanceWaitAny(device->instance->handle.instance, 1, &lost, 0);
  if (status != WGPUWaitStatus_TimedOut || lost.completed) {
    gpu_canvas_retired(retired);
    return;
  }
  TsPromise *promise = tsi_promise_for_void();
  retired->pending = tsi_gpu_pending(device, promise);
  ts_promise_drop(promise);
  WGPUQueue queue = tsi_gpu.DeviceGetQueue(device->handle.device);
  // Vulkan retires the surface at the pending serial, not the last submitted one.
  tsi_gpu.QueueSubmit(queue, 0, NULL);
  WGPUQueueWorkDoneCallbackInfo callback = WGPU_QUEUE_WORK_DONE_CALLBACK_INFO_INIT;
  callback.mode = WGPUCallbackMode_AllowProcessEvents;
  callback.callback = gpu_canvas_work_done;
  callback.userdata1 = retired;
  tsi_gpu.QueueOnSubmittedWorkDone(queue, callback);
  tsi_gpu.QueueRelease(queue);
}

static void gpu_canvas_device_destroyed(TsGpuValue *device) {
  GpuCanvasRetired *finished = NULL;
  GpuCanvasRetired **at = &gpu_canvas_lost;
  while (*at) {
    GpuCanvasRetired *retired = *at;
    if (retired->device != device) { at = &retired->next; continue; }
    *at = retired->next;
    retired->next = finished;
    finished = retired;
  }
  while (finished) {
    GpuCanvasRetired *retired = finished;
    finished = retired->next;
    gpu_canvas_finish_retirement(retired);
  }
}

static void gpu_canvas_drop(TsGpuValue *value) {
  GpuCanvas *canvas = value->canvas;
  if (!canvas) return;
  ts_gpu_canvas_unconfigure(value);
  value->canvas = NULL;
  canvas->dropping = true;
  gpu_canvas_retire_surface(canvas);
  gpu_canvas_free(canvas);
}

void ts_gpu_canvas_configure(TsGpuValue *value, TsRecGPUCanvasConfigurationRaw *input) {
  GpuCanvas *canvas = gpu_canvas_require(value, true);
  tsi_gpu_require(input->device, TSI_GPU_DEVICE);
  WGPUTextureFormat format = tsi_gpu_texture_format(input->format);
  WGPUCompositeAlphaMode alpha = tsi_gpu_canvas_alpha_mode(input->alphaMode);
  WGPUToneMappingMode tone = tsi_gpu_canvas_tone_mapping_mode(input->toneMappingMode);
  uint32_t usage = tsi_gpu_flags(input->usage);
  if (!tsi_gpu_text_is(input->colorSpace, "srgb") && !tsi_gpu_text_is(input->colorSpace, "display-p3"))
    tsi_throw_named("TypeError", "Invalid PredefinedColorSpace");
  if (!tsi_gpu_text_is(input->colorSpace, "srgb") || tone != WGPUToneMappingMode_Standard)
    tsi_throw_dom("NotSupportedError", "Pinned Dawn rejects SurfaceColorManagement; nondefault canvas color management is unavailable");
  if (format != WGPUTextureFormat_BGRA8Unorm && format != WGPUTextureFormat_RGBA8Unorm &&
      format != WGPUTextureFormat_RGBA16Float)
    tsi_throw_named("TypeError", "Unsupported WebGPU canvas context format");
  if (usage & WGPUTextureUsage_TransientAttachment)
    tsi_throw_named("TypeError", "Canvas usage cannot include TRANSIENT_ATTACHMENT");
  TsArray *formats = input->viewFormats;
  if (!formats || (void *)formats == tsi_null || formats->len < 0 ||
      formats->elem_size != (int64_t)sizeof(TsString *) ||
      (uint64_t)formats->len > SIZE_MAX / sizeof(WGPUTextureFormat))
    tsi_throw_named("TypeError", "Invalid canvas viewFormats array");
  for (int64_t i = 0; i < formats->len; i++)
    (void)tsi_gpu_texture_format(tsi_gpu_array_string(formats, i));
  if (!canvas->surface) {
    canvas->surface = gpu_canvas_surface(value->parent, canvas);
    if (!canvas->surface) tsi_throw_dom("NotSupportedError", "Cannot recreate the native WebGPU surface");
  }
  WGPUPresentMode present_mode = WGPUPresentMode_Fifo;
  if (input->presentMode && input->presentMode->len > 0) {
    if (tsi_gpu_text_is(input->presentMode, "fifo")) present_mode = WGPUPresentMode_Fifo;
    else if (tsi_gpu_text_is(input->presentMode, "fifo-relaxed")) present_mode = WGPUPresentMode_FifoRelaxed;
    else if (tsi_gpu_text_is(input->presentMode, "mailbox")) present_mode = WGPUPresentMode_Mailbox;
    else if (tsi_gpu_text_is(input->presentMode, "immediate")) present_mode = WGPUPresentMode_Immediate;
    else tsi_throw_named("TypeError", "Invalid WebGPU presentMode (expected fifo, fifo-relaxed, mailbox, or immediate)");
  }
  WGPUSurfaceCapabilities capabilities = WGPU_SURFACE_CAPABILITIES_INIT;
  WGPUStatus status = tsi_gpu.SurfaceGetCapabilities(canvas->surface,
      input->device->parent->handle.adapter, &capabilities);
  bool supported_format = false, supported_alpha = false, supported_present = false;
  for (size_t i = 0; i < capabilities.formatCount; i++)
    if (capabilities.formats[i] == format) supported_format = true;
  for (size_t i = 0; i < capabilities.alphaModeCount; i++)
    if (capabilities.alphaModes[i] == alpha) supported_alpha = true;
  for (size_t i = 0; i < capabilities.presentModeCount; i++)
    if (capabilities.presentModes[i] == present_mode) supported_present = true;
  tsi_gpu.SurfaceCapabilitiesFreeMembers(capabilities);
  if (status != WGPUStatus_Success || !supported_format || !supported_alpha || !supported_present)
    tsi_throw_dom("NotSupportedError", "The native surface does not support the requested canvas format, alpha mode, or presentation mode");
  uint32_t width, height;
  if (!gpu_canvas_pixels(canvas, &width, &height))
    tsi_throw_dom("InvalidStateError", "Cannot query the WebGPU window pixel size");
  size_t bytes = (size_t)formats->len * sizeof(WGPUTextureFormat);
  WGPUTextureFormat *view_formats = bytes ? tsi_bump_k(bytes, TS_K_MISC) : NULL;
  for (int64_t i = 0; i < formats->len; i++)
    view_formats[i] = tsi_gpu_texture_format(tsi_gpu_array_string(formats, i));
  bool new_device = canvas->surface_device && canvas->surface_device != input->device;
  ts_gpu_dup(input->device);
  ts_gpu_canvas_unconfigure(value);
  if (new_device) {
    gpu_canvas_retire_surface(canvas);
    canvas->surface = gpu_canvas_surface(value->parent, canvas);
    if (!canvas->surface) {
      void *error = tsi_dom_exception("NotSupportedError", SDL_GetError());
      if (view_formats) tsi_bump_free(view_formats, bytes);
      ts_gpu_drop(input->device);
      ts_throw(error, tsi_error_ops);
    }
  }
  canvas->device = input->device;
  canvas->device->destroy_notify = gpu_canvas_device_destroyed;
  if (!canvas->surface_device) {
    canvas->surface_device = input->device;
    ts_gpu_dup(canvas->surface_device);
  }
  canvas->view_formats = view_formats;
  canvas->view_formats_bytes = bytes;
  canvas->configuration = WGPU_SURFACE_CONFIGURATION_INIT;
  canvas->configuration.device = canvas->device->handle.device;
  canvas->configuration.format = format;
  canvas->configuration.usage = usage;
  canvas->configuration.width = width;
  canvas->configuration.height = height;
  canvas->configuration.viewFormats = view_formats;
  canvas->configuration.viewFormatCount = (size_t)formats->len;
  canvas->configuration.alphaMode = alpha;
  canvas->configuration.presentMode = present_mode;
  tsi_gpu.SurfaceConfigure(canvas->surface, &canvas->configuration);
}

#endif
