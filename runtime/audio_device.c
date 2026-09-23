// An `AudioContext`'s output, over SDL3's audio device.
//
// A unit of its own for the reason `webgpu_surface.c` is one: it is the only
// part of Web Audio that names SDL, and a program that renders offline should
// link neither. SDL's stream asks for bytes from its own thread; each request
// is filled a render quantum at a time, and whatever a quantum leaves over
// stays in the stream for the next request, so the graph always renders in
// whole quanta whatever size the hardware asks for.

#include "audio.h"

#include "except.h"

#include <SDL3/SDL.h>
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
