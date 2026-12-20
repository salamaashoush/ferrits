// raudio's device over a page: a miniaudio backend whose device thread is
// the page's own.
//
// miniaudio's Web Audio backend is written against Emscripten: `EM_ASM` for
// its JavaScript, and for an AudioWorklet a pthread stack and ASYNCIFY to
// wait for it. This one is the custom backend miniaudio has room for, and it
// is asynchronous, which is what lets a build with no threads have a device
// at all: with no read, write or loop callback miniaudio starts no worker
// thread and waits on no event, and the samples arrive when the backend asks
// for them. `raudio.c` includes this file under `TS_BROWSER`, after
// miniaudio's implementation, and names the backend in `InitAudioDevice`.
//
// Who asks is an AudioWorklet in the page. It plays what it has been sent,
// and before it runs out it posts the page a request; the page calls
// `ferrits_audio_pull`, which runs raudio's mixer into a buffer here, and
// posts the samples back. So the mixer runs on the thread the program runs
// on, between two of its tasks, exactly as input events arrive, and nothing
// in raudio is ever entered while the program is inside it. `ferrits.js` has
// the worklet and the depth it keeps queued.

#include "raylib_web_host.h"

// Frames per request: four of Web Audio's render quanta, 10.7 ms at 48 kHz.
// What is queued in the worklet starts at two of these and grows by one
// each time the page was busy long enough for the sound to run dry.
#define WEB_AUDIO_CHUNK 512

static ma_device *web_device;
static float *web_samples;
static size_t web_capacity;

static ma_result web_context_init(ma_context *context, const ma_context_config *config, ma_backend_callbacks *callbacks);

static ma_result web_context_uninit(ma_context *context) {
  (void)context;
  return MA_SUCCESS;
}

static ma_result web_enumerate(ma_context *context, ma_enum_devices_callback_proc callback, void *user) {
  ma_device_info info;
  MA_ZERO_OBJECT(&info);
  ma_strncpy_s(info.name, sizeof info.name, MA_DEFAULT_PLAYBACK_DEVICE_NAME, (size_t)-1);
  info.isDefault = MA_TRUE;
  callback(context, ma_device_type_playback, &info, user);
  return MA_SUCCESS;
}

// Web Audio mixes floats at whatever rate its context runs, with as many
// channels as a node declares, so the native format is `f32` and the rest
// is the page's to choose when the device opens.
static ma_result web_device_info(ma_context *context, ma_device_type type, const ma_device_id *id, ma_device_info *info) {
  (void)context;
  (void)id;
  if (type != ma_device_type_playback) return MA_NO_DEVICE;
  MA_ZERO_OBJECT(info);
  ma_strncpy_s(info->name, sizeof info->name, MA_DEFAULT_PLAYBACK_DEVICE_NAME, (size_t)-1);
  info->isDefault = MA_TRUE;
  info->nativeDataFormats[0].format = ma_format_f32;
  info->nativeDataFormats[0].channels = 0;
  info->nativeDataFormats[0].sampleRate = 0;
  info->nativeDataFormatCount = 1;
  return MA_SUCCESS;
}

static ma_result web_device_init(ma_device *device, const ma_device_config *config, ma_device_descriptor *playback,
                                 ma_device_descriptor *capture) {
  (void)capture;
  if (config->deviceType != ma_device_type_playback) return MA_DEVICE_TYPE_NOT_SUPPORTED;
  if (playback->shareMode == ma_share_mode_exclusive) return MA_SHARE_MODE_NOT_SUPPORTED;
  if (web_device != NULL) return MA_DEVICE_ALREADY_INITIALIZED;
  ma_uint32 channels = playback->channels != 0 ? playback->channels : 2;
  int32_t rate = tsi_web_audio_open((int32_t)channels, (int32_t)playback->sampleRate, WEB_AUDIO_CHUNK);
  if (rate <= 0) return MA_FAILED_TO_OPEN_BACKEND_DEVICE;
  playback->format = ma_format_f32;
  playback->channels = channels;
  playback->sampleRate = (ma_uint32)rate;
  ma_channel_map_init_standard(ma_standard_channel_map_webaudio, playback->channelMap, MA_MAX_CHANNELS, channels);
  playback->periodSizeInFrames = WEB_AUDIO_CHUNK;
  playback->periodCount = 1;
  web_device = device;
  return MA_SUCCESS;
}

static ma_result web_device_uninit(ma_device *device) {
  tsi_web_audio_close();
  ma_free(web_samples, &device->pContext->allocationCallbacks);
  web_samples = NULL;
  web_capacity = 0;
  web_device = NULL;
  return MA_SUCCESS;
}

static ma_result web_device_start(ma_device *device) {
  (void)device;
  tsi_web_audio_start();
  return MA_SUCCESS;
}

static ma_result web_device_stop(ma_device *device) {
  (void)device;
  tsi_web_audio_stop();
  return MA_SUCCESS;
}

static ma_result web_context_init(ma_context *context, const ma_context_config *config, ma_backend_callbacks *callbacks) {
  (void)context;
  (void)config;
  callbacks->onContextInit = web_context_init;
  callbacks->onContextUninit = web_context_uninit;
  callbacks->onContextEnumerateDevices = web_enumerate;
  callbacks->onContextGetDeviceInfo = web_device_info;
  callbacks->onDeviceInit = web_device_init;
  callbacks->onDeviceUninit = web_device_uninit;
  callbacks->onDeviceStart = web_device_start;
  callbacks->onDeviceStop = web_device_stop;
  return MA_SUCCESS;
}

// The samples for `frames` more frames, interleaved, or NULL with no device
// running, which the page answers with silence. The buffer is this file's
// and the page copies out of it before anything else runs, so a memory
// that grows later moves nothing the page still holds. An export is kept
// whatever a program does, and this one costs a page with no sound nothing:
// the device is set in one place, which is dead code there, so the release
// link folds the whole body to an answer of NULL.
TS_WEB_EXPORT("ferrits_audio_pull") float *tsi_web_audio_pull(int32_t frames) {
  ma_device *d = web_device;
  if (d == NULL || frames <= 0 || ma_device_get_state(d) != ma_device_state_started) return NULL;
  size_t need = (size_t)frames * d->playback.internalChannels;
  if (need > web_capacity) {
    float *grown = ma_realloc(web_samples, need * sizeof(float), &d->pContext->allocationCallbacks);
    if (grown == NULL) return NULL;
    web_samples = grown;
    web_capacity = need;
  }
  ma_device_handle_backend_data_callback(d, web_samples, NULL, (ma_uint32)frames);
  return web_samples;
}
