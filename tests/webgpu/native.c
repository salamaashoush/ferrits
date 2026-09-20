#define _POSIX_C_SOURCE 200809L
#include <dawn/webgpu.h>

#include <errno.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

typedef struct {
  bool done;
  unsigned calls;
  WGPURequestAdapterStatus status;
  WGPUAdapter handle;
} AdapterReply;

typedef struct {
  bool done;
  unsigned calls;
  WGPURequestDeviceStatus status;
  WGPUDevice handle;
} DeviceReply;

typedef struct {
  bool done;
  unsigned calls;
  WGPUMapAsyncStatus status;
} MapReply;

typedef struct {
  bool done;
  unsigned calls;
  WGPUPopErrorScopeStatus status;
  WGPUErrorType type;
  bool has_message;
} ScopeReply;

typedef struct {
  _Atomic unsigned uncaptured;
  bool destroying;
  bool lost;
  WGPUDeviceLostReason reason;
} DeviceState;

static size_t text_length(WGPUStringView text) {
  if (!text.data) return 0;
  return text.length == WGPU_STRLEN ? strlen(text.data) : text.length;
}

static void print_text(FILE *stream, WGPUStringView text) {
  size_t length = text_length(text);
  if (length) fwrite(text.data, 1, length, stream);
}

static void report(const char *operation, WGPUStringView message) {
  fprintf(stderr, "%s: ", operation);
  print_text(stderr, message);
  fputc('\n', stderr);
}

static void adapter_ready(WGPURequestAdapterStatus status, WGPUAdapter adapter,
    WGPUStringView message, void *context, void *unused) {
  (void)unused;
  AdapterReply *reply = context;
  reply->calls++;
  reply->status = status;
  reply->handle = adapter;
  reply->done = true;
  if (status != WGPURequestAdapterStatus_Success) report("request adapter", message);
}

static void device_ready(WGPURequestDeviceStatus status, WGPUDevice device,
    WGPUStringView message, void *context, void *unused) {
  (void)unused;
  DeviceReply *reply = context;
  reply->calls++;
  reply->status = status;
  reply->handle = device;
  reply->done = true;
  if (status != WGPURequestDeviceStatus_Success) report("request device", message);
}

static void mapped(WGPUMapAsyncStatus status, WGPUStringView message, void *context, void *unused) {
  (void)unused;
  MapReply *reply = context;
  reply->calls++;
  reply->status = status;
  reply->done = true;
  if (status != WGPUMapAsyncStatus_Success) report("map readback", message);
}

static void scope_popped(WGPUPopErrorScopeStatus status, WGPUErrorType type,
    WGPUStringView message, void *context, void *unused) {
  (void)unused;
  ScopeReply *reply = context;
  reply->calls++;
  reply->status = status;
  reply->type = type;
  reply->has_message = text_length(message) != 0;
  reply->done = true;
  if (status != WGPUPopErrorScopeStatus_Success) report("pop error scope", message);
}

static void uncaptured(WGPUDevice const *device, WGPUErrorType type,
    WGPUStringView message, void *context, void *unused) {
  (void)device;
  (void)type;
  (void)unused;
  DeviceState *state = context;
  atomic_fetch_add_explicit(&state->uncaptured, 1, memory_order_relaxed);
  report("uncaptured device error", message);
}

static void device_lost(WGPUDevice const *device, WGPUDeviceLostReason reason,
    WGPUStringView message, void *context, void *unused) {
  (void)device;
  (void)unused;
  DeviceState *state = context;
  state->lost = true;
  state->reason = reason;
  if (!state->destroying || reason != WGPUDeviceLostReason_Destroyed)
    report("unexpected device loss", message);
}

static double seconds(void) {
  struct timespec now;
  if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return -1;
  return (double)now.tv_sec + (double)now.tv_nsec / 1000000000.0;
}

static bool pump(WGPUInstance instance, const bool *done, const char *operation) {
  double start = seconds();
  if (start < 0) return false;
  while (!*done) {
    wgpuInstanceProcessEvents(instance);
    if (*done) return true;
    double now = seconds();
    if (now < 0 || now - start >= 5) {
      fprintf(stderr, "%s did not complete within the test deadline\n", operation);
      return false;
    }
    struct timespec pause = {0, 1000000};
    while (nanosleep(&pause, &pause) != 0) {
      if (errno != EINTR) return false;
    }
  }
  return true;
}

#define REQUIRE(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #condition); \
    goto cleanup; \
  } \
} while (0)

int main(void) {
  alarm(30);
  int result = 1;
  WGPUInstance instance = NULL;
  AdapterReply adapter = {0};
  DeviceReply device = {0};
  DeviceState state = {0};
  WGPUAdapterInfo info = WGPU_ADAPTER_INFO_INIT;
  bool info_owned = false;
  WGPUQueue queue = NULL;
  WGPUBuffer source = NULL, staging = NULL, invalid = NULL;
  WGPUCommandEncoder encoder = NULL;
  WGPUCommandBuffer commands = NULL;
  bool mapping = false;
  ScopeReply validation = {0}, empty_scope = {0};
  MapReply map = {0};
  enum { WORDS = 256 };
  uint32_t payload[WORDS];
  for (uint32_t i = 0; i < WORDS; i++)
    payload[i] = UINT32_C(0x9e3779b9) * i ^ (i << 24) ^ UINT32_C(0xa5a55a5a);
  payload[0] = 0;
  payload[1] = UINT32_MAX;
  payload[2] = UINT32_C(0x80000000);
  payload[3] = UINT32_C(0x01020304);

  WGPUInstanceDescriptor instance_desc = WGPU_INSTANCE_DESCRIPTOR_INIT;
  instance = wgpuCreateInstance(&instance_desc);
  REQUIRE(instance);
  WGPURequestAdapterOptions options = WGPU_REQUEST_ADAPTER_OPTIONS_INIT;
  options.backendType = WGPUBackendType_Vulkan;
  options.powerPreference = WGPUPowerPreference_HighPerformance;
  WGPURequestAdapterCallbackInfo adapter_callback = WGPU_REQUEST_ADAPTER_CALLBACK_INFO_INIT;
  adapter_callback.mode = WGPUCallbackMode_AllowProcessEvents;
  adapter_callback.callback = adapter_ready;
  adapter_callback.userdata1 = &adapter;
  wgpuInstanceRequestAdapter(instance, &options, adapter_callback);
  REQUIRE(pump(instance, &adapter.done, "adapter request"));
  REQUIRE(adapter.calls == 1 && adapter.status == WGPURequestAdapterStatus_Success && adapter.handle);
  REQUIRE(wgpuAdapterGetInfo(adapter.handle, &info) == WGPUStatus_Success);
  info_owned = true;
  REQUIRE(info.backendType == WGPUBackendType_Vulkan);
  printf("adapter: Vulkan type=%d vendor=%04" PRIx32 " device=%04" PRIx32 " ",
      (int)info.adapterType, info.vendorID, info.deviceID);
  print_text(stdout, info.device);
  fputs("; ", stdout);
  print_text(stdout, info.description);
  fputc('\n', stdout);

  WGPUDeviceDescriptor device_desc = WGPU_DEVICE_DESCRIPTOR_INIT;
  device_desc.deviceLostCallbackInfo.mode = WGPUCallbackMode_AllowProcessEvents;
  device_desc.deviceLostCallbackInfo.callback = device_lost;
  device_desc.deviceLostCallbackInfo.userdata1 = &state;
  device_desc.uncapturedErrorCallbackInfo.callback = uncaptured;
  device_desc.uncapturedErrorCallbackInfo.userdata1 = &state;
  WGPURequestDeviceCallbackInfo device_callback = WGPU_REQUEST_DEVICE_CALLBACK_INFO_INIT;
  device_callback.mode = WGPUCallbackMode_AllowProcessEvents;
  device_callback.callback = device_ready;
  device_callback.userdata1 = &device;
  wgpuAdapterRequestDevice(adapter.handle, &device_desc, device_callback);
  REQUIRE(pump(instance, &device.done, "device request"));
  REQUIRE(device.calls == 1 && device.status == WGPURequestDeviceStatus_Success && device.handle);

  wgpuDevicePushErrorScope(device.handle, WGPUErrorFilter_Validation);
  WGPUBufferDescriptor bad = WGPU_BUFFER_DESCRIPTOR_INIT;
  bad.size = 16;
  bad.usage = WGPUBufferUsage_MapRead | WGPUBufferUsage_Uniform;
  invalid = wgpuDeviceCreateBuffer(device.handle, &bad);
  WGPUPopErrorScopeCallbackInfo error_callback = WGPU_POP_ERROR_SCOPE_CALLBACK_INFO_INIT;
  error_callback.mode = WGPUCallbackMode_AllowProcessEvents;
  error_callback.callback = scope_popped;
  error_callback.userdata1 = &validation;
  wgpuDevicePopErrorScope(device.handle, error_callback);
  REQUIRE(pump(instance, &validation.done, "validation scope"));
  REQUIRE(validation.calls == 1 && validation.status == WGPUPopErrorScopeStatus_Success);
  REQUIRE(validation.type == WGPUErrorType_Validation && validation.has_message);
  REQUIRE(atomic_load_explicit(&state.uncaptured, memory_order_relaxed) == 0);
  if (invalid) { wgpuBufferRelease(invalid); invalid = NULL; }
  wgpuDevicePushErrorScope(device.handle, WGPUErrorFilter_Validation);
  error_callback.userdata1 = &empty_scope;
  wgpuDevicePopErrorScope(device.handle, error_callback);
  REQUIRE(pump(instance, &empty_scope.done, "empty validation scope"));
  REQUIRE(empty_scope.calls == 1 && empty_scope.status == WGPUPopErrorScopeStatus_Success);
  REQUIRE(empty_scope.type == WGPUErrorType_NoError);

  queue = wgpuDeviceGetQueue(device.handle);
  REQUIRE(queue);
  WGPUBufferDescriptor buffer_desc = WGPU_BUFFER_DESCRIPTOR_INIT;
  buffer_desc.size = sizeof(payload) + 32;
  buffer_desc.usage = WGPUBufferUsage_CopySrc | WGPUBufferUsage_CopyDst;
  source = wgpuDeviceCreateBuffer(device.handle, &buffer_desc);
  REQUIRE(source);
  buffer_desc.size = sizeof(payload);
  buffer_desc.usage = WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead;
  staging = wgpuDeviceCreateBuffer(device.handle, &buffer_desc);
  REQUIRE(staging);
  wgpuQueueWriteBuffer(queue, source, 16, payload, sizeof(payload));
  encoder = wgpuDeviceCreateCommandEncoder(device.handle, NULL);
  REQUIRE(encoder);
  wgpuCommandEncoderCopyBufferToBuffer(encoder, source, 16, staging, 0, sizeof(payload));
  commands = wgpuCommandEncoderFinish(encoder, NULL);
  REQUIRE(commands);
  wgpuQueueSubmit(queue, 1, &commands);
  WGPUBufferMapCallbackInfo map_callback = WGPU_BUFFER_MAP_CALLBACK_INFO_INIT;
  map_callback.mode = WGPUCallbackMode_AllowProcessEvents;
  map_callback.callback = mapped;
  map_callback.userdata1 = &map;
  wgpuBufferMapAsync(staging, WGPUMapMode_Read, 0, sizeof(payload), map_callback);
  REQUIRE(pump(instance, &map.done, "GPU buffer readback"));
  REQUIRE(map.calls == 1 && map.status == WGPUMapAsyncStatus_Success);
  mapping = true;
  REQUIRE(wgpuBufferGetMapState(staging) == WGPUBufferMapState_Mapped);
  const void *bytes = wgpuBufferGetConstMappedRange(staging, 0, sizeof(payload));
  REQUIRE(bytes && memcmp(bytes, payload, sizeof(payload)) == 0);
  wgpuBufferUnmap(staging);
  mapping = false;
  REQUIRE(wgpuBufferGetMapState(staging) == WGPUBufferMapState_Unmapped);
  REQUIRE(!state.lost);
  REQUIRE(atomic_load_explicit(&state.uncaptured, memory_order_relaxed) == 0);
  result = 0;

cleanup:
  if (mapping) wgpuBufferUnmap(staging);
  if (invalid) wgpuBufferRelease(invalid);
  if (commands) wgpuCommandBufferRelease(commands);
  if (encoder) wgpuCommandEncoderRelease(encoder);
  if (staging) wgpuBufferRelease(staging);
  if (source) wgpuBufferRelease(source);
  if (queue) wgpuQueueRelease(queue);
  if (device.handle) {
    state.destroying = true;
    wgpuDeviceDestroy(device.handle);
    if (!pump(instance, &state.lost, "device destruction") || state.reason != WGPUDeviceLostReason_Destroyed)
      result = 1;
    wgpuDeviceRelease(device.handle);
  }
  if (info_owned) wgpuAdapterInfoFreeMembers(info);
  if (adapter.handle) wgpuAdapterRelease(adapter.handle);
  if (instance) wgpuInstanceRelease(instance);
  if (atomic_load_explicit(&state.uncaptured, memory_order_relaxed) != 0) result = 1;
  alarm(0);
  if (result == 0) printf("native Vulkan WebGPU readback: ok (%zu bytes; validation captured)\n", sizeof(payload));
  return result;
}
