// `AudioBuffer`'s samples, and the counted handle every Web Audio value is.
//
// A unit of its own because a buffer needs no context: `new AudioBuffer()`
// and `decodeAudioData`'s answer are plain memory, and a program that makes
// one should not link the engine or its event loop to do it.
//
// The samples are one allocation, each channel starting on a cache line, and
// shared by count: a node playing a buffer holds a reference to the same
// block the program's `Float32Array`s view, as Chrome's does, so a thousand
// sources playing one sound share one block.

#include "audio.h"

#include "except.h"

#include <stdlib.h>
#include <string.h>

enum { LINE = 64 };

void (*tsi_audio_free_engine_value)(TsAudioValue *value);

TsAudioValue *tsi_audio_value(AudioKind type, TsAudioValue *parent) {
  TsAudioValue *value = tsi_xalloc_k(sizeof *value, TS_K_MISC);
  value->rc = 1;
  value->kind = TS_OBJ_AUDIO;
  value->type = (int32_t)type;
  value->parent = parent;
  if (parent) ts_audio_dup(parent);
  return value;
}

void ts_audio_dup(TsAudioValue *value) {
  if (!value || (void *)value == tsi_null) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_AUDIO) rc_fail("invalid audio dup", value);
#endif
  value->rc++;
}

// Split so the count that does not reach zero inlines into the caller, as
// `ts_gpu_drop` is.
__attribute__((noinline)) static void audio_free(TsAudioValue *value);

void ts_audio_drop(TsAudioValue *value) {
  if (!value || (void *)value == tsi_null) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_AUDIO) rc_fail("invalid audio drop", value);
#endif
  if (--value->rc > 0) return;
  audio_free(value);
}

__attribute__((noinline)) static void audio_free(TsAudioValue *value) {
  switch (value->type) {
    case AUDIO_DATA: tsi_audio_data_release(value->u.data); break;
    case AUDIO_WAVE: tsi_audio_wave_release(value->u.wave); break;
    default: tsi_audio_free_engine_value(value); break;
  }
  TsAudioValue *parent = value->parent;
  tsi_stat_release(sizeof *value);
  free(value);
  if (parent) ts_audio_drop(parent);
}

TS_ELEM_OPS(ts_elem_audio, TsAudioValue, ts_audio_dup, ts_audio_drop);

[[noreturn]] void tsi_audio_throw(const char *name, const char *message) {
  if (strcmp(name, "RangeError") == 0 || strcmp(name, "TypeError") == 0)
    tsi_throw_named(name, message);
  tsi_throw_dom(name, message);
}

static size_t channel_stride(int64_t length) {
  size_t bytes = (size_t)length * sizeof(float);
  return (bytes + LINE - 1) & ~(size_t)(LINE - 1);
}

static AudioData *data_alloc(int32_t channels, int64_t length, float rate) {
  AudioData *data = calloc(1, sizeof *data);
  size_t stride = channel_stride(length);
  size_t total = stride * (size_t)channels;
  float *block = NULL;
  if (total && posix_memalign((void **)&block, LINE, total) != 0) block = NULL;
  if (!data || (total && !block)) {
    free(data);
    free(block);
    return NULL;
  }
  if (total) memset(block, 0, total);
  tsi_stat_reserve(sizeof *data + total);
  atomic_init(&data->refs, 1);
  data->channels = channels;
  data->length = length;
  data->rate = rate;
  for (int32_t c = 0; c < channels; c++)
    data->ch[c] = (float *)(void *)((char *)block + stride * (size_t)c);
  return data;
}

AudioData *tsi_audio_data_new(int32_t channels, int64_t length, float rate) {
  AudioData *data = data_alloc(channels, length, rate);
  if (!data) tsi_audio_throw("NotSupportedError", "not enough memory for the audio buffer");
  return data;
}

// The same off the loop thread, where there is nothing to throw to: NULL
// when memory ran out.
AudioData *tsi_audio_data_try(int32_t channels, int64_t length, float rate) {
  return data_alloc(channels, length, rate);
}

void tsi_audio_data_retain(AudioData *data) {
  if (data) atomic_fetch_add_explicit(&data->refs, 1, memory_order_relaxed);
}

void tsi_audio_data_release(AudioData *data) {
  if (!data) return;
  if (atomic_fetch_sub_explicit(&data->refs, 1, memory_order_acq_rel) != 1) return;
  tsi_stat_release(sizeof *data + channel_stride(data->length) * (size_t)data->channels);
  free(data->channels ? data->ch[0] : NULL);
  free(data);
}

TsAudioValue *tsi_audio_data_value(AudioData *data) {
  TsAudioValue *value = tsi_audio_value(AUDIO_DATA, NULL);
  value->u.data = data;
  return value;
}

// ---- what `lib/@ferrits/audio/` calls -------------------------------------------

static AudioData *data_of(TsAudioValue *value) {
  if (!value || (void *)value == tsi_null || value->type != AUDIO_DATA)
    tsi_throw_named("TypeError", "not an AudioBuffer's data");
  return value->u.data;
}

// The standard's own bounds: a channel count the engine can carry, a length
// of at least one frame and a rate in the range every context supports.
TsAudioValue *ts_audio_data_new(double channels, double length, double rate) {
  if (!(channels >= 1 && channels <= AUDIO_MAX_CHANNELS))
    tsi_audio_throw("NotSupportedError", "numberOfChannels must be between 1 and 32");
  if (!(length >= 1 && length <= 4294967295.0))
    tsi_audio_throw("NotSupportedError", "length must be at least 1");
  if (!(rate >= 3000 && rate <= 768000))
    tsi_audio_throw("NotSupportedError", "sampleRate must be between 3000 and 768000");
  return tsi_audio_data_value(tsi_audio_data_new((int32_t)channels, (int64_t)length, (float)rate));
}

double ts_audio_data_channels(TsAudioValue *value) { return data_of(value)->channels; }
double ts_audio_data_length(TsAudioValue *value) { return (double)data_of(value)->length; }
double ts_audio_data_rate(TsAudioValue *value) { return (double)data_of(value)->rate; }

static void release_view(void *context) { tsi_audio_data_release(context); }

// A `Float32Array` over one channel, sharing the samples. The array's buffer
// holds a reference, so the samples outlive the `AudioBuffer` for as long as
// the program keeps the array.
TsArray *ts_audio_data_channel(TsAudioValue *value, double channel) {
  AudioData *data = data_of(value);
  if (!(channel >= 0 && channel < data->channels))
    tsi_audio_throw("IndexSizeError", "channel index is out of range");
  tsi_audio_data_retain(data);
  TsBuffer *buffer = tsi_buffer_external(data->ch[(int32_t)channel],
                                         data->length * (int64_t)sizeof(float), release_view, data,
                                         NULL);
  TsArray *view = tsi_buffer_view_at(buffer, sizeof(float), 0, data->length, 1);
  ts_buffer_drop(buffer);
  return view;
}

void ts_audio_data_copy_from(TsAudioValue *value, TsArray *dest, double channel, double offset) {
  AudioData *data = data_of(value);
  if (!(channel >= 0 && channel < data->channels))
    tsi_audio_throw("IndexSizeError", "channel index is out of range");
  tsi_view_validate(dest);
  int64_t k = (int64_t)offset;
  int64_t n = data->length - k;
  if (n > dest->len) n = dest->len;
  if (n <= 0) return;
  memcpy(dest->data, data->ch[(int32_t)channel] + k, (size_t)n * sizeof(float));
}

void ts_audio_data_copy_to(TsAudioValue *value, TsArray *source, double channel, double offset) {
  AudioData *data = data_of(value);
  if (!(channel >= 0 && channel < data->channels))
    tsi_audio_throw("IndexSizeError", "channel index is out of range");
  tsi_view_validate(source);
  int64_t k = (int64_t)offset;
  int64_t n = data->length - k;
  if (n > source->len) n = source->len;
  if (n <= 0) return;
  memcpy(data->ch[(int32_t)channel] + k, source->data, (size_t)n * sizeof(float));
}
