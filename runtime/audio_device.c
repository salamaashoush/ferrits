// An `AudioContext`'s output, over SDL3's audio device.
//
// A unit of its own for the reason `webgpu_surface.c` is one: it is the only
// part of Web Audio that names SDL, and a program that renders offline should
// link neither. SDL's stream asks for bytes from its own thread; each request
// is filled a render quantum at a time, and whatever a quantum leaves over
// stays in the stream for the next request, so the graph always renders in
// whole quanta whatever size the hardware asks for.

#include "audio.h"

#include "collections.h"
#include "except.h"
#include "media.h"
#include "text.h"

#include <SDL3/SDL.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
  SDL_AudioStream *stream;
  float *planes[AUDIO_MAX_CHANNELS];
  float *interleaved;
  int32_t frames;
  // A callback's quanta, interleaved, where a worklet renders them: SDL holds
  // the stream's lock across the callback, so the put has to be on this
  // thread and the render may not be.
  float *batch;
  int32_t batch_quanta;
} Device;

void tsi_audio_attach(AudioEngine *e, const AudioDeviceOps *ops);

typedef struct {
  AudioEngine *e;
  Device *d;
  int32_t quanta;
} Batch;

// The quanta one callback asked for, interleaved into the batch, wherever the
// context renders.
static void render_batch(void *arg) {
  Batch *b = arg;
  AudioEngine *e = b->e;
  Device *d = b->d;
  const int32_t channels = e->channels;
  const int32_t n = e->quantum;
  float *out = d->batch;
  for (int32_t q = 0; q < b->quanta; q++) {
    tsi_audio_render(e, d->planes, channels);
    for (int32_t i = 0; i < n; i++)
      for (int32_t c = 0; c < channels; c++) *out++ = d->planes[c][i];
  }
}

static void SDLCALL pull(void *userdata, SDL_AudioStream *stream, int additional, int total) {
  (void)total;
  AudioEngine *e = userdata;
  Device *d = e->device_state;
  const int32_t channels = e->channels;
  const int32_t n = e->quantum;
  const int bytes = n * channels * (int)sizeof(float);
  if (additional <= 0) return;
  int32_t quanta = (additional + bytes - 1) / bytes;
  if (quanta > d->batch_quanta) {
    float *grown = realloc(d->batch, (size_t)quanta * (size_t)bytes);
    if (!grown) return;
    d->batch = grown;
    d->batch_quanta = quanta;
  }
  Batch b = {e, d, quanta};
  tsi_audio_on_render_thread(e, render_batch, &b);
  SDL_PutAudioStreamData(stream, d->batch, quanta * bytes);
}

// SDL's audio subsystem is counted: every init is paired with a quit. The
// probe a context makes before it knows its rate takes one reference, the
// device it then opens keeps that reference, and closing the device gives it
// back, so the last context to close shuts the subsystem down and a program
// that never makes one never starts it.
static bool acquire(void) {
  // The program's signals are its own: node's default action for a SIGTERM
  // nothing handles is to die of it, which SDL would otherwise intercept.
  SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, "1");
  return SDL_InitSubSystem(SDL_INIT_AUDIO);
}

static void release(void) { SDL_QuitSubSystem(SDL_INIT_AUDIO); }

static void device_pause(AudioEngine *e, bool paused) {
  Device *d = e->device_state;
  if (!d) return;
  if (paused) SDL_PauseAudioStreamDevice(d->stream);
  else SDL_ResumeAudioStreamDevice(d->stream);
}

static void device_close(AudioEngine *e) {
  Device *d = e->device_state;
  if (!d) return;
  // Destroying the stream waits for a callback in progress, so nothing
  // renders once this returns.
  SDL_DestroyAudioStream(d->stream);
  for (int32_t c = 0; c < AUDIO_MAX_CHANNELS; c++) free(d->planes[c]);
  free(d->interleaved);
  free(d->batch);
  free(d);
  e->device_state = NULL;
  release();
}

static double device_latency(AudioEngine *e) {
  Device *d = e->device_state;
  if (!d) return 0;
  SDL_AudioSpec spec;
  int frames = 0;
  if (!SDL_GetAudioDeviceFormat(SDL_GetAudioStreamDevice(d->stream), &spec, &frames)) return 0;
  return (double)frames / (double)e->rate;
}

static const AudioDeviceOps sdl_device = {
    .pause = device_pause, .close = device_close, .latency = device_latency};

// The default device's preferred rate and channel count into `out`, which is
// what an `AudioContext` made without a rate runs at and what its
// destination's `maxChannelCount` is. The reference this takes is the one the
// device opened next keeps; false, with nothing held, where there is no
// device to ask.
int32_t ts_audio_device_probe(TsArray *out) {
  tsi_view_validate(out);
  if (out->len < 2 || !acquire()) return 0;
  SDL_AudioSpec spec;
  int frames = 0;
  if (!SDL_GetAudioDeviceFormat(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, &frames)) {
    release();
    return 0;
  }
  double *o = __builtin_assume_aligned(out->data, _Alignof(double));
  o[0] = spec.freq;
  o[1] = spec.channels;
  return 1;
}

// Opens the default device for this context at its rate and channel count,
// asking for a buffer of about `latency` seconds, with the reference the probe
// took. False where there is no device, which the caller answers with the
// null sink, and the reference is given back then.
int32_t ts_audio_device_open(TsAudioValue *context, double latency) {
  AudioEngine *e = tsi_audio_engine_of(context);
  if (e->device) {
    release();
    return 1;
  }
  char frames[32];
  int requested = (int)(latency * (double)e->rate);
  if (requested < e->quantum) requested = e->quantum;
  SDL_snprintf(frames, sizeof frames, "%d", requested);
  SDL_SetHint(SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES, frames);
  Device *d = calloc(1, sizeof *d);
  if (!d) {
    release();
    return 0;
  }
  for (int32_t c = 0; c < e->channels; c++) {
    d->planes[c] = aligned_alloc(64, ((size_t)e->quantum * sizeof(float) + 63) & ~(size_t)63);
    if (!d->planes[c]) {
      for (int32_t k = 0; k < c; k++) free(d->planes[k]);
      free(d);
      release();
      return 0;
    }
  }
  d->interleaved = malloc((size_t)e->quantum * (size_t)e->channels * sizeof(float));
  const SDL_AudioSpec spec = {.format = SDL_AUDIO_F32, .channels = e->channels, .freq = (int)e->rate};
  e->device_state = d;
  d->stream = d->interleaved
                  ? SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, pull, e)
                  : NULL;
  if (!d->stream) {
    e->device_state = NULL;
    for (int32_t c = 0; c < e->channels; c++) free(d->planes[c]);
    free(d->interleaved);
    free(d);
    release();
    return 0;
  }
  tsi_audio_attach(e, &sdl_device);
  SDL_ResumeAudioStreamDevice(d->stream);
  return 1;
}

// ---- Media Capture (microphone & camera via SDL3) --------------------------

static void push_device_entry(TsArray *out, const char *kind, uint32_t id, const char *name) {
  char buf[512];
  int n = snprintf(buf, sizeof buf, "%s\t%u\t%s", kind, (unsigned)id, name ? name : "");
  if (n < 0) return;
  TsString *s = ts_str_new_lit(buf);
  ts_store_ptr(ts_array_push_slot(out), s);
}

TsArray *ts_audio_device_list(void) {
  TsArray *out = ts_array_new(sizeof(void *), 0, &ts_elem_str);
  if (acquire()) {
    int count = 0;
    SDL_AudioDeviceID *rec = SDL_GetAudioRecordingDevices(&count);
    if (rec) {
      for (int i = 0; i < count; i++)
        push_device_entry(out, "audioinput", (uint32_t)rec[i], SDL_GetAudioDeviceName(rec[i]));
      SDL_free(rec);
    }
    count = 0;
    SDL_AudioDeviceID *play = SDL_GetAudioPlaybackDevices(&count);
    if (play) {
      for (int i = 0; i < count; i++)
        push_device_entry(out, "audiooutput", (uint32_t)play[i], SDL_GetAudioDeviceName(play[i]));
      SDL_free(play);
    }
    release();
  }
  SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, "1");
  if (SDL_InitSubSystem(SDL_INIT_CAMERA)) {
    int count = 0;
    SDL_CameraID *cams = SDL_GetCameras(&count);
    if (cams) {
      for (int i = 0; i < count; i++)
        push_device_entry(out, "videoinput", (uint32_t)cams[i], SDL_GetCameraName(cams[i]));
      SDL_free(cams);
    }
    SDL_QuitSubSystem(SDL_INIT_CAMERA);
  }
  return out;
}

typedef struct {
  SDL_AudioStream *stream;
  bool closed;
} AudioCapture;

static void capture_release(void *state) {
  AudioCapture *cap = state;
  if (!cap) return;
  if (!cap->closed) {
    cap->closed = true;
    if (cap->stream) SDL_DestroyAudioStream(cap->stream);
    cap->stream = NULL;
    release();
  }
  free(cap);
}

TsMediaValue *ts_audio_device_capture_open(double device_id, double sample_rate, double channels) {
  if (!acquire()) return tsi_null;
  int rate = (sample_rate >= 8000 && sample_rate <= 384000) ? (int)sample_rate : 48000;
  int ch = (channels >= 1 && channels <= 8) ? (int)channels : 1;
  SDL_AudioDeviceID id = device_id > 0 ? (SDL_AudioDeviceID)(uint32_t)device_id
                                       : SDL_AUDIO_DEVICE_DEFAULT_RECORDING;
  const SDL_AudioSpec spec = {.format = SDL_AUDIO_F32, .channels = ch, .freq = rate};
  SDL_AudioStream *stream = SDL_OpenAudioDeviceStream(id, &spec, NULL, NULL);
  if (!stream) {
    release();
    return tsi_null;
  }
  AudioCapture *cap = calloc(1, sizeof *cap);
  if (!cap) {
    SDL_DestroyAudioStream(stream);
    release();
    return tsi_null;
  }
  cap->stream = stream;
  SDL_ResumeAudioStreamDevice(stream);
  return tsi_media_value(cap, capture_release);
}

double ts_audio_device_capture_read(TsMediaValue *handle, TsArray *out) {
  if (!handle || (void *)handle == tsi_null || !out) return 0;
  tsi_view_validate(out);
  AudioCapture *cap = handle->state;
  if (!cap || cap->closed || !cap->stream || out->len <= 0) return 0;
  int max_bytes = (int)(out->len * (int64_t)sizeof(float));
  int got = SDL_GetAudioStreamData(cap->stream, out->data, max_bytes);
  if (got <= 0) return 0;
  return (double)(got / (int)sizeof(float));
}

void ts_audio_device_capture_close(TsMediaValue *handle) {
  if (!handle || (void *)handle == tsi_null) return;
  AudioCapture *cap = handle->state;
  if (!cap || cap->closed) return;
  cap->closed = true;
  if (cap->stream) SDL_DestroyAudioStream(cap->stream);
  cap->stream = NULL;
  release();
}

typedef struct {
  SDL_Camera *camera;
  bool closed;
} CameraCapture;

static void camera_release(void *state) {
  CameraCapture *cam = state;
  if (!cam) return;
  if (!cam->closed) {
    cam->closed = true;
    if (cam->camera) SDL_CloseCamera(cam->camera);
    cam->camera = NULL;
    SDL_QuitSubSystem(SDL_INIT_CAMERA);
  }
  free(cam);
}

TsMediaValue *ts_audio_device_camera_open(double device_id, double width, double height, double fps) {
  SDL_SetHint(SDL_HINT_NO_SIGNAL_HANDLERS, "1");
  if (!SDL_InitSubSystem(SDL_INIT_CAMERA)) return tsi_null;
  SDL_CameraID id = device_id > 0 ? (SDL_CameraID)(uint32_t)device_id : 0;
  if (id == 0) {
    int count = 0;
    SDL_CameraID *cams = SDL_GetCameras(&count);
    if (!cams || count <= 0) {
      if (cams) SDL_free(cams);
      SDL_QuitSubSystem(SDL_INIT_CAMERA);
      return tsi_null;
    }
    id = cams[0];
    SDL_free(cams);
  }
  SDL_CameraSpec spec;
  memset(&spec, 0, sizeof spec);
  bool has_spec = false;
  if (width > 0 && height > 0) {
    spec.format = SDL_PIXELFORMAT_RGBA32;
    spec.width = (int)width;
    spec.height = (int)height;
    spec.framerate_numerator = fps > 0 ? (int)fps : 30;
    spec.framerate_denominator = 1;
    has_spec = true;
  }
  SDL_Camera *camera = SDL_OpenCamera(id, has_spec ? &spec : NULL);
  if (!camera && has_spec) camera = SDL_OpenCamera(id, NULL);
  if (!camera) {
    SDL_QuitSubSystem(SDL_INIT_CAMERA);
    return tsi_null;
  }
  CameraCapture *cam = calloc(1, sizeof *cam);
  if (!cam) {
    SDL_CloseCamera(camera);
    SDL_QuitSubSystem(SDL_INIT_CAMERA);
    return tsi_null;
  }
  cam->camera = camera;
  return tsi_media_value(cam, camera_release);
}

double ts_audio_device_camera_read(TsMediaValue *handle, TsArray *out, TsArray *meta) {
  if (!handle || (void *)handle == tsi_null || !out || !meta) return 0;
  tsi_view_validate(out);
  tsi_view_validate(meta);
  CameraCapture *cam = handle->state;
  if (!cam || cam->closed || !cam->camera || meta->len < 3) return 0;
  Uint64 ts_ns = 0;
  SDL_Surface *frame = SDL_AcquireCameraFrame(cam->camera, &ts_ns);
  if (!frame) return 0;
  SDL_Surface *rgba = frame->format == SDL_PIXELFORMAT_RGBA32
                          ? frame
                          : SDL_ConvertSurface(frame, SDL_PIXELFORMAT_RGBA32);
  if (!rgba) {
    SDL_ReleaseCameraFrame(cam->camera, frame);
    return 0;
  }
  int w = rgba->w;
  int h = rgba->h;
  double info[3] = {(double)w, (double)h, (double)(ts_ns / 1000)};
  memcpy(meta->data, info, sizeof info);
  int64_t need = (int64_t)w * (int64_t)h * 4;
  double status = -1;
  if (out->len >= need && rgba->pixels) {
    uint8_t *dst = (uint8_t *)out->data;
    const uint8_t *src = (const uint8_t *)rgba->pixels;
    size_t row = (size_t)w * 4;
    for (int y = 0; y < h; y++) {
      memcpy(dst + (size_t)y * row, src + (size_t)y * (size_t)rgba->pitch, row);
    }
    status = 1;
  }
  if (rgba != frame) SDL_DestroySurface(rgba);
  SDL_ReleaseCameraFrame(cam->camera, frame);
  return status;
}

void ts_audio_device_camera_close(TsMediaValue *handle) {
  if (!handle || (void *)handle == tsi_null) return;
  CameraCapture *cam = handle->state;
  if (!cam || cam->closed) return;
  cam->closed = true;
  if (cam->camera) SDL_CloseCamera(cam->camera);
  cam->camera = NULL;
  SDL_QuitSubSystem(SDL_INIT_CAMERA);
}
