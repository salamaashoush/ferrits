// WebCodecs' `AudioEncoder` over Opus: Chrome's `AudioOpusEncoder` with the
// `ConvertingAudioFifo` in front of it.
//
// What a page's encoder is handed is its input resampled to 48 kHz, where
// libopus does not take the rate as it is, by `media::SincResampler` asking
// 512 frames at a time and primed with silence, then cut into packets of the
// frame duration. A duration libopus has no packet for is made of shorter
// ones joined by the repacketizer. A flush pushes the encoder's lookahead in
// silence and pads the last packet with zeros. Every packet is timed from the
// first input's timestamp by the frames before it.

#include "media.h"

#include "except.h"
#include "sinc.h"

#include "opus.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

enum { MAX_PACKET = 4000, REQUEST = 512 };

typedef struct Encoded {
  struct Encoded *next;
  int64_t timestamp;
  int64_t duration;
  bool described;
  size_t size;
  uint8_t bytes[];
} Encoded;

// An input the FIFO holds until the resampler or a packet asks for it, as
// planar channels.
typedef struct Input {
  struct Input *next;
  int32_t frames;
  float *planes;
} Input;

typedef struct OpusEnc OpusEnc;

// `MultiChannelResampler::ProvideInput`: the first channel's read fetches
// every channel's request, and the second copies its own out of it.
typedef struct {
  OpusEnc *e;
  int32_t channel;
} ChannelRead;

struct OpusEnc {
  OpusEncoder *enc;
  OpusRepacketizer *repacketizer;
  int32_t in_rate;
  int32_t rate;
  int32_t channels;
  int64_t frame_us;
  // Frames a packet libopus is asked for, and how many make the duration.
  int32_t packet_frames;
  int32_t packets_per_output;
  int32_t in_repacketizer;
  uint8_t (*pending)[MAX_PACKET];
  // `ConvertingAudioFifo`: the inputs not yet converted, their frame count,
  // and how far into the first one the next read starts.
  Input *inputs, *inputs_tail;
  int64_t total;
  int32_t front;
  int32_t min_input;
  TsiSinc *resamplers[2];
  ChannelRead reads[2];
  float *request_planes;
  float *converted;
  float *interleaved;
  // `AudioTimestampHelper` at the encoder's rate.
  bool based;
  int64_t base_us;
  int64_t counted;
  bool has_data;
  bool extra_owed;
  Encoded *head, *tail;
};

static void input_pop(OpusEnc *e) {
  Input *in = e->inputs;
  e->inputs = in->next;
  if (!e->inputs) e->inputs_tail = NULL;
  free(in->planes);
  free(in);
}

// `ConvertingAudioFifo::ProvideInput`: the next frames of every channel from
// the inputs in order, zeros past the end, which only a flush reaches.
static void provide(OpusEnc *e, float *const *dst, int32_t frames) {
  int32_t written = 0;
  while (written < frames && e->total > 0) {
    Input *in = e->inputs;
    const int32_t left = in->frames - e->front;
    const int32_t n = frames - written < left ? frames - written : left;
    for (int32_t c = 0; c < e->channels; c++)
      memcpy(dst[c] + written, in->planes + (size_t)c * (size_t)in->frames + e->front, (size_t)n * sizeof(float));
    written += n;
    e->front += n;
    e->total -= n;
    if (e->front == in->frames) {
      input_pop(e);
      e->front = 0;
    }
  }
  if (written < frames)
    for (int32_t c = 0; c < e->channels; c++) memset(dst[c] + written, 0, (size_t)(frames - written) * sizeof(float));
}

static void resampler_read(void *ctx, float *dst, int32_t frames) {
  ChannelRead *r = ctx;
  OpusEnc *e = r->e;
  if (r->channel == 0) {
    float *planes[2] = {dst, e->request_planes};
    provide(e, planes, frames);
  } else {
    memcpy(dst, e->request_planes, (size_t)frames * sizeof(float));
  }
}

// One packet's worth at the encoder's rate, planar, into `e->converted`:
// `AudioConverter::Convert`, which resamples in chunks of the resampler's own
// size so each channel's reader is asked once a chunk.
static void convert(OpusEnc *e) {
  const int32_t n = e->packet_frames;
  if (!e->resamplers[0]) {
    float *planes[2] = {e->converted, e->converted + n};
    provide(e, planes, n);
    return;
  }
  const int32_t chunk = tsi_sinc_chunk_size(e->resamplers[0]);
  for (int32_t ready = 0; ready < n;) {
    const int32_t take = n - ready < chunk ? n - ready : chunk;
    for (int32_t c = 0; c < e->channels; c++) tsi_sinc_resample(e->resamplers[c], e->converted + (size_t)c * (size_t)n + (size_t)ready, take);
    ready += take;
  }
}

static bool emit(OpusEnc *e, const uint8_t *bytes, int32_t size) {
  Encoded *o = malloc(sizeof *o + (size_t)size);
  if (!o) return false;
  o->next = NULL;
  const double us_per_frame = 1e6 / (double)e->rate;
  o->timestamp = e->base_us + (int64_t)(us_per_frame * (double)e->counted);
  o->duration = e->frame_us;
  o->described = e->extra_owed;
  e->extra_owed = false;
  o->size = (size_t)size;
  memcpy(o->bytes, bytes, (size_t)size);
  if (e->tail) e->tail->next = o;
  else e->head = o;
  e->tail = o;
  e->counted += (int64_t)llround((double)e->frame_us * e->rate / 1e6);
  return true;
}

// `AudioOpusEncoder::DoEncode` over what `convert` made.
static bool encode_packet(OpusEnc *e, bool *emitted) {
  const int32_t n = e->packet_frames;
  for (int32_t i = 0; i < n; i++)
    for (int32_t c = 0; c < e->channels; c++) e->interleaved[i * e->channels + c] = e->converted[(size_t)c * (size_t)n + (size_t)i];
  uint8_t single[MAX_PACKET];
  uint8_t *out = e->repacketizer ? e->pending[e->in_repacketizer] : single;
  const opus_int32 got = opus_encode_float(e->enc, e->interleaved, n, out, MAX_PACKET);
  if (got < 0) return false;
  if (got <= 1) return true;
  if (!e->repacketizer) {
    *emitted = true;
    return emit(e, out, got);
  }
  if (opus_repacketizer_cat(e->repacketizer, out, got) != OPUS_OK) return false;
  if (++e->in_repacketizer == e->packets_per_output) {
    uint8_t joined[MAX_PACKET];
    const opus_int32 size = opus_repacketizer_out(e->repacketizer, joined, MAX_PACKET);
    opus_repacketizer_init(e->repacketizer);
    e->in_repacketizer = 0;
    if (size < 0) return false;
    *emitted = true;
    return emit(e, joined, size);
  }
  return true;
}

// `Push` and `DrainFifoOutput`: every packet the inputs are enough for.
static bool drain(OpusEnc *e) {
  while (e->total >= e->min_input) {
    convert(e);
    bool emitted = false;
    if (!encode_packet(e, &emitted)) return false;
  }
  return true;
}

static void push(OpusEnc *e, Input *in) {
  e->total += in->frames;
  if (e->inputs_tail) e->inputs_tail->next = in;
  else e->inputs = in;
  e->inputs_tail = in;
}

static void encoder_release(void *state) {
  OpusEnc *e = state;
  while (e->inputs) input_pop(e);
  for (Encoded *o = e->head; o;) {
    Encoded *next = o->next;
    free(o);
    o = next;
  }
  if (e->enc) opus_encoder_destroy(e->enc);
  if (e->repacketizer) opus_repacketizer_destroy(e->repacketizer);
  for (int c = 0; c < 2; c++) tsi_sinc_free(e->resamplers[c]);
  free(e->pending);
  free(e->request_planes);
  free(e->converted);
  free(e->interleaved);
  free(e);
}

static OpusEnc *encoder_of(TsMediaValue *value) {
  if (!value || (void *)value == tsi_null || value->release != encoder_release)
    tsi_throw_named("TypeError", "not an AudioEncoder");
  return value->state;
}

// The encoder for a config the TypeScript already checked, as the numbers
// `options` holds: rate, channels, bitrate (negative for libopus's own),
// VBR (negative where the config named no mode), frame duration in
// microseconds, complexity, packet loss, in-band FEC, DTX, the signal as
// `OPUS_AUTO` or libopus's constant, and the application's constant. Null
// where libopus refuses one of them.
TsMediaValue *ts_codec_opus_encoder(TsArray *options) {
  tsi_view_validate(options);
  if (options->len < 11) return tsi_null;
  const double *o = (const double *)(const void *)options->data;
  OpusEnc *e = calloc(1, sizeof *e);
  if (!e) tsi_throw_named("RangeError", "out of memory making an AudioEncoder");
  e->in_rate = (int32_t)o[0];
  e->channels = (int32_t)o[1];
  e->rate = (e->in_rate == 8000 || e->in_rate == 12000 || e->in_rate == 16000 || e->in_rate == 24000) ? e->in_rate : 48000;
  e->frame_us = (int64_t)o[4];
  e->extra_owed = true;
  // The largest of libopus's own durations that divides the one asked for,
  // and the repacketizer joining that many where it is not one of them.
  static const int64_t standard[] = {60000, 40000, 20000, 10000, 5000, 2500};
  int64_t packet_us = e->frame_us;
  bool is_standard = false;
  for (int i = 0; i < 6; i++) is_standard |= standard[i] == e->frame_us;
  if (!is_standard) {
    for (int i = 0; i < 6; i++)
      if (e->frame_us % standard[i] == 0) {
        packet_us = standard[i];
        break;
      }
    e->packets_per_output = (int32_t)(e->frame_us / packet_us);
    e->repacketizer = opus_repacketizer_create();
    e->pending = malloc((size_t)e->packets_per_output * sizeof *e->pending);
  }
  e->packet_frames = (int32_t)llround((double)packet_us * e->rate / 1e6);
  int err = 0;
  e->enc = opus_encoder_create(e->rate, e->channels, OPUS_APPLICATION_AUDIO, &err);
  bool ok = e->enc && err == OPUS_OK && (is_standard || (e->repacketizer && e->pending));
  ok = ok && opus_encoder_ctl(e->enc, OPUS_SET_BITRATE(o[2] < 0 ? OPUS_AUTO : (opus_int32)o[2])) == OPUS_OK;
  if (ok && o[3] >= 0) ok = opus_encoder_ctl(e->enc, OPUS_SET_VBR((opus_int32)o[3])) == OPUS_OK;
  ok = ok && opus_encoder_ctl(e->enc, OPUS_SET_COMPLEXITY((opus_int32)o[5])) == OPUS_OK;
  ok = ok && opus_encoder_ctl(e->enc, OPUS_SET_PACKET_LOSS_PERC((opus_int32)o[6])) == OPUS_OK;
  ok = ok && opus_encoder_ctl(e->enc, OPUS_SET_INBAND_FEC((opus_int32)o[7])) == OPUS_OK;
  ok = ok && opus_encoder_ctl(e->enc, OPUS_SET_SIGNAL((opus_int32)o[9])) == OPUS_OK;
  ok = ok && opus_encoder_ctl(e->enc, OPUS_SET_DTX((opus_int32)o[8])) == OPUS_OK;
  ok = ok && opus_encoder_ctl(e->enc, OPUS_SET_APPLICATION((opus_int32)o[10])) == OPUS_OK;
  const int32_t n = e->packet_frames;
  e->converted = malloc((size_t)n * 2 * sizeof(float));
  e->interleaved = malloc((size_t)n * 2 * sizeof(float));
  e->request_planes = malloc((size_t)REQUEST * sizeof(float));
  ok = ok && e->converted && e->interleaved && e->request_planes;
  if (ok && e->rate != e->in_rate) {
    for (int32_t c = 0; c < e->channels; c++) {
      e->reads[c] = (ChannelRead){.e = e, .channel = c};
      e->resamplers[c] = tsi_sinc_new((double)e->in_rate / e->rate, REQUEST, resampler_read, &e->reads[c]);
      ok = ok && e->resamplers[c];
    }
  }
  if (!ok) {
    encoder_release(e);
    return tsi_null;
  }
  for (int32_t c = 0; c < e->channels && e->resamplers[c]; c++) tsi_sinc_prime_with_silence(e->resamplers[c]);
  e->min_input = e->resamplers[0] ? tsi_sinc_max_input(e->resamplers[0], n) : n;
  return tsi_media_value(e, encoder_release);
}

// One `AudioData`'s samples, planar floats a channel after another, handed
// to the FIFO and encoded as far as they go. The first after a flush is what
// the packets are timed from.
double ts_codec_opus_encode(TsMediaValue *value, TsArray *planes, double frames, double timestamp) {
  OpusEnc *e = encoder_of(value);
  tsi_view_validate(planes);
  const int32_t n = (int32_t)frames;
  if (n <= 0 || planes->len < (int64_t)n * e->channels) return 1;
  if (!e->based) {
    e->based = true;
    e->base_us = (int64_t)timestamp;
    e->counted = 0;
  }
  Input *in = calloc(1, sizeof *in);
  if (in) in->planes = malloc((size_t)n * (size_t)e->channels * sizeof(float));
  if (!in || !in->planes) {
    free(in);
    return 0;
  }
  in->frames = n;
  memcpy(in->planes, planes->data, (size_t)n * (size_t)e->channels * sizeof(float));
  push(e, in);
  e->has_data = true;
  return drain(e) ? 1 : 0;
}

// `AudioOpusEncoder::Flush`: the lookahead in silence at the input's rate,
// every frame left converted with zeros after it, and a packet the
// repacketizer holds finished with silence.
double ts_codec_opus_flush(TsMediaValue *value) {
  OpusEnc *e = encoder_of(value);
  bool ok = true;
  if (e->has_data) {
    opus_int32 delay = 0;
    opus_encoder_ctl(e->enc, OPUS_GET_LOOKAHEAD(&delay));
    if (delay) {
      const int32_t n = (int32_t)ceil((double)delay * e->in_rate / e->rate);
      Input *in = calloc(1, sizeof *in);
      if (in) in->planes = calloc((size_t)n * (size_t)e->channels, sizeof(float));
      if (!in || !in->planes) {
        free(in);
        return 0;
      }
      in->frames = n;
      push(e, in);
    }
    ok = drain(e);
    while (ok && e->total > 0) {
      convert(e);
      bool emitted = false;
      ok = encode_packet(e, &emitted);
    }
    for (int32_t c = 0; c < e->channels && e->resamplers[c]; c++) {
      tsi_sinc_flush(e->resamplers[c]);
      tsi_sinc_prime_with_silence(e->resamplers[c]);
    }
    while (e->inputs) input_pop(e);
    e->total = 0;
    e->front = 0;
    e->has_data = false;
    if (ok && e->in_repacketizer > 0) {
      memset(e->converted, 0, (size_t)e->packet_frames * 2 * sizeof(float));
      bool emitted = false;
      while (ok && !emitted) ok = encode_packet(e, &emitted);
    }
  }
  e->based = false;
  return ok ? 1 : 0;
}

// The next packet's time, duration and whether it is the first, which
// carries the description, into `meta`, and its size; zero where there is
// none.
double ts_codec_encoded_next(TsMediaValue *value, TsArray *meta) {
  OpusEnc *e = encoder_of(value);
  tsi_view_validate(meta);
  const Encoded *o = e->head;
  if (!o) return 0;
  if (meta->len >= 3) {
    double *m = (double *)(void *)meta->data;
    m[0] = (double)o->timestamp;
    m[1] = (double)o->duration;
    m[2] = o->described ? 1 : 0;
  }
  return (double)o->size;
}

void ts_codec_encoded_take(TsMediaValue *value, TsArray *dest) {
  OpusEnc *e = encoder_of(value);
  tsi_view_validate(dest);
  Encoded *o = e->head;
  if (!o) return;
  const size_t n = (size_t)dest->len < o->size ? (size_t)dest->len : o->size;
  if (n) memcpy(dest->data, o->bytes, n);
  e->head = o->next;
  if (!e->head) e->tail = NULL;
  free(o);
}

// `PrepareExtraData`: an identification header of nineteen bytes, the
// lookahead as its pre-skip and the input's rate in the low half of its
// rate, or 48000 where the rate does not fit sixteen bits.
void ts_codec_opus_description(TsMediaValue *value, TsArray *dest) {
  OpusEnc *e = encoder_of(value);
  tsi_view_validate(dest);
  uint8_t head[19] = {'O', 'p', 'u', 's', 'H', 'e', 'a', 'd', 1, 0};
  head[9] = (uint8_t)e->channels;
  opus_int32 skip = 0;
  opus_encoder_ctl(e->enc, OPUS_GET_LOOKAHEAD(&skip));
  head[10] = (uint8_t)skip;
  head[11] = (uint8_t)(skip >> 8);
  const int32_t rate = e->in_rate <= 65535 ? e->in_rate : 48000;
  head[12] = (uint8_t)rate;
  head[13] = (uint8_t)(rate >> 8);
  const size_t n = dest->len < 19 ? (size_t)dest->len : 19;
  memcpy(dest->data, head, n);
}
