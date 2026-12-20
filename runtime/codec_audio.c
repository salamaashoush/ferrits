// WebCodecs' `AudioDecoder`: an encoded chunk at a time into samples, with
// the numbers a page's decoder answers.
//
// Chrome decodes Opus with libopus, MP3 and FLAC with Symphonia, and AAC,
// Vorbis and PCM with FFmpeg, and each hands its output through
// `AudioDiscardHelper`: the first chunk's timestamp, clamped at zero, is the
// base, and every output's timestamp is the base plus the frames before it,
// whatever the chunks said after the first. So this is the same decoders
// this runtime's `decodeAudioData` uses, a chunk at a time, in the sample
// format each of Chrome's answers in, under that helper.

#include "media.h"

#include "audio_aac.h"
#include "audio_tables.h"
#include "except.h"
#include "vendor/dr_libs/dr_flac.h"
#include "vendor/dr_libs/dr_mp3.h"

#include "opus_multistream.h"

#define STB_VORBIS_HEADER_ONLY
#define STB_VORBIS_NO_STDIO
#include "vendor/stb/stb_vorbis.c"

#include <math.h>
#include <stdlib.h>
#include <string.h>

// The codecs, as `lib/@ferrits/webcodecs/` numbers them.
enum {
  CODEC_OPUS = 1,
  CODEC_AAC,
  CODEC_MP3,
  CODEC_FLAC,
  CODEC_VORBIS,
  CODEC_PCM_U8,
  CODEC_PCM_S16,
  CODEC_PCM_S24,
  CODEC_PCM_S32,
  CODEC_PCM_F32,
  CODEC_ULAW,
  CODEC_ALAW,
};

// `AudioSampleFormat`, in the IDL's order.
enum { FMT_U8, FMT_S16, FMT_S32, FMT_F32, FMT_U8P, FMT_S16P, FMT_S32P, FMT_F32P };

enum { MAX_CHANNELS = 32, OPUS_MAX_FRAMES = 960 * 6 };

typedef struct Decoded {
  struct Decoded *next;
  int32_t format;
  int32_t frames;
  int32_t channels;
  int32_t rate;
  int64_t timestamp;
  size_t size;
  uint8_t bytes[];
} Decoded;

typedef struct {
  int32_t codec;
  int32_t rate;
  int32_t channels;
  // `AudioDiscardHelper` with its `AudioTimestampHelper`.
  bool based;
  int64_t base_us;
  int64_t counted;
  int64_t discard;
  int64_t delay;
  OpusMSDecoder *opus;
  AacDecoder *aac;
  drmp3dec mp3;
  float *scratch;
  // FLAC's marker and metadata, which every frame is decoded behind.
  uint8_t *flac_head;
  size_t flac_head_len;
  // Vorbis's three headers as the Ogg pages stb_vorbis reads, and the
  // decoder made from them, made again on a reset.
  uint8_t *vorbis_head;
  size_t vorbis_head_len;
  stb_vorbis *vorbis;
  uint32_t ogg_sequence;
  Decoded *head, *tail;
} AudioDecoder;

static int32_t sample_width(int32_t format) {
  switch (format) {
    case FMT_U8: case FMT_U8P: return 1;
    case FMT_S16: case FMT_S16P: return 2;
    default: return 4;
  }
}

static void decoded_clear(AudioDecoder *d) {
  for (Decoded *o = d->head; o;) {
    Decoded *next = o->next;
    free(o);
    o = next;
  }
  d->head = d->tail = NULL;
}

static void helper_reset(AudioDecoder *d) {
  d->based = false;
  d->base_us = 0;
  d->counted = 0;
  d->discard = d->delay;
}

// `AudioDiscardHelper::ProcessBuffers` for a chunk that decoded to `frames`,
// none of it a chunk's discard padding, which WebCodecs has no way to carry.
// Answers the frames to drop off the front, or -1 where the whole output
// goes; the timestamp the output takes is written to `*timestamp`.
static int64_t helper_process(AudioDecoder *d, int64_t chunk_us, int64_t frames, int64_t *timestamp) {
  if (frames <= 0) return -1;
  if (!d->based) {
    d->based = true;
    d->base_us = chunk_us;
    d->counted = 0;
  }
  int64_t front = 0;
  if (d->discard > 0) {
    front = d->discard < frames ? d->discard : frames;
    d->discard -= front;
    if (front == frames) {
      if (d->base_us < 0) d->counted += front;
      return -1;
    }
  }
  if (front > 0 && d->base_us < 0) d->counted += front;
  const double us_per_frame = 1e6 / (double)d->rate;
  *timestamp = d->base_us + (int64_t)(us_per_frame * (double)d->counted);
  d->counted += frames - front;
  return front;
}

// One output, `frames` of them after `front` are dropped, in `format`, from
// channel pointers or one interleaved block.
static bool emit(AudioDecoder *d, int64_t chunk_us, int32_t format, int32_t channels, int64_t frames,
                 const void *interleaved, const float *const *planes) {
  int64_t timestamp = 0;
  const int64_t front = helper_process(d, chunk_us, frames, &timestamp);
  if (front < 0) return true;
  const int64_t kept = frames - front;
  const size_t width = (size_t)sample_width(format);
  const size_t size = (size_t)kept * (size_t)channels * width;
  Decoded *o = malloc(sizeof *o + size);
  if (!o) return false;
  o->next = NULL;
  o->format = format;
  o->frames = (int32_t)kept;
  o->channels = channels;
  o->rate = d->rate;
  o->timestamp = timestamp;
  o->size = size;
  if (planes) {
    for (int32_t c = 0; c < channels; c++)
      memcpy(o->bytes + (size_t)c * (size_t)kept * width, planes[c] + front, (size_t)kept * width);
  } else {
    memcpy(o->bytes, (const uint8_t *)interleaved + (size_t)front * (size_t)channels * width, size);
  }
  if (d->tail) d->tail->next = o;
  else d->head = o;
  d->tail = o;
  return true;
}

static bool emit_f32p_deinterleaved(AudioDecoder *d, int64_t chunk_us, int32_t channels, int64_t frames,
                                    const float *interleaved) {
  if (channels < 1 || channels > MAX_CHANNELS) return false;
  float *planar = malloc((size_t)frames * (size_t)channels * sizeof(float));
  if (!planar) return false;
  const float *planes[MAX_CHANNELS];
  for (int32_t c = 0; c < channels; c++) {
    float *dst = planar + (size_t)c * (size_t)frames;
    for (int64_t i = 0; i < frames; i++) dst[i] = interleaved[(size_t)i * (size_t)channels + (size_t)c];
    planes[c] = dst;
  }
  const bool ok = emit(d, chunk_us, FMT_F32P, channels, frames, NULL, planes);
  free(planar);
  return ok;
}

// ---- Opus -------------------------------------------------------------------------------------

// `OpusAudioDecoder::ConfigureDecoder`: the header's channels, gain and
// mapping where there is a header, and one stream, coupled where the config
// says two channels, where there is none or its mapping is family zero.
static bool opus_start(AudioDecoder *d, const uint8_t *head, size_t len) {
  int32_t streams = 1;
  int32_t coupled = d->channels > 1 ? 1 : 0;
  int16_t gain = 0;
  uint16_t skip = 0;
  uint8_t mapping[MAX_CHANNELS] = {0, 1};
  if (len > 0) {
    if (len < 19) return false;
    const int32_t channels = head[9];
    if (channels <= 0 || channels > 8) return false;
    skip = (uint16_t)(head[10] | head[11] << 8);
    gain = (int16_t)(head[16] | head[17] << 8);
    const int32_t family = head[18];
    if (family == 0) {
      if (channels > 2) return false;
    } else {
      if (len < 21 + (size_t)channels) return false;
      streams = head[19];
      coupled = head[20];
      uint8_t map[8];
      memcpy(map, head + 21, (size_t)channels);
      if (d->channels > 2) {
        if (d->channels > 8) return false;
        for (int32_t c = 0; c < d->channels; c++) mapping[c] = map[TSI_VORBIS_ORDER[d->channels - 1][c]];
      }
    }
  } else if (d->channels > 2) {
    return false;
  }
  if (d->channels > 8) return false;
  int err = OPUS_INVALID_STATE;
  d->opus = opus_multistream_decoder_create(d->rate, d->channels, streams, coupled, mapping, &err);
  if (!d->opus || err != OPUS_OK) return false;
  if (opus_multistream_decoder_ctl(d->opus, OPUS_SET_GAIN(gain)) != OPUS_OK) return false;
  d->delay = skip;
  d->scratch = malloc((size_t)OPUS_MAX_FRAMES * (size_t)d->channels * sizeof(float));
  return d->scratch != NULL;
}

static bool chunk_opus(AudioDecoder *d, const uint8_t *p, size_t len, int64_t chunk_us) {
  if (len > INT32_MAX) return false;
  const int got = opus_multistream_decode_float(d->opus, p, (opus_int32)len, d->scratch, OPUS_MAX_FRAMES, 0);
  if (got < 0) return false;
  return emit(d, chunk_us, FMT_F32, d->channels, got, d->scratch, NULL);
}

// ---- AAC --------------------------------------------------------------------------------------

// FFmpeg's decoder answers planar floats, and a stream whose rate the
// decoder learns differs from the config's is Chrome's configuration
// change: the helper starts again at the next chunk's timestamp.
static bool chunk_aac(AudioDecoder *d, const uint8_t *p, size_t len, int64_t chunk_us) {
  const int32_t got = tsi_aac_decode(d->aac, p, len);
  if (got < 0) return false;
  if (got == 0) {
    int64_t unused = 0;
    helper_process(d, chunk_us, 0, &unused);
    return true;
  }
  const int32_t rate = tsi_aac_rate(d->aac);
  const int32_t channels = tsi_aac_channels(d->aac);
  if (rate != d->rate) {
    d->rate = rate;
    helper_reset(d);
  }
  if (channels < 1 || channels > MAX_CHANNELS) return false;
  const float *planes[MAX_CHANNELS];
  for (int32_t c = 0; c < channels; c++) planes[c] = tsi_aac_channel(d->aac, c);
  return emit(d, chunk_us, FMT_F32P, channels, got, NULL, planes);
}

// ---- MP3 --------------------------------------------------------------------------------------

// Symphonia's answer is interleaved floats, a frame a chunk, with nothing
// taken off the front.
static bool chunk_mp3(AudioDecoder *d, const uint8_t *p, size_t len, int64_t chunk_us) {
  if (len > INT32_MAX) return false;
  drmp3dec_frame_info info;
  memset(&info, 0, sizeof info);
  const int got = drmp3dec_decode_frame(&d->mp3, p, (int)len, d->scratch, &info);
  if (got <= 0) {
    if (info.frame_bytes == 0) return false;
    int64_t unused = 0;
    helper_process(d, chunk_us, 0, &unused);
    return true;
  }
  if (info.channels != d->channels) return false;
  return emit_f32p_deinterleaved(d, chunk_us, info.channels, got, d->scratch);
}

// ---- FLAC -------------------------------------------------------------------------------------

typedef struct {
  const uint8_t *parts[2];
  size_t lens[2];
  size_t at;
} FlacStream;

static size_t flac_read(void *user, void *out, size_t n) {
  FlacStream *s = user;
  size_t done = 0;
  while (done < n) {
    size_t at = s->at;
    int part = 0;
    if (at >= s->lens[0]) {
      at -= s->lens[0];
      part = 1;
      if (at >= s->lens[1]) break;
    }
    size_t take = s->lens[part] - at;
    if (take > n - done) take = n - done;
    memcpy((uint8_t *)out + done, s->parts[part] + at, take);
    done += take;
    s->at += take;
  }
  return done;
}

static drflac_bool32 flac_seek(void *user, int offset, drflac_seek_origin origin) {
  FlacStream *s = user;
  int64_t to = origin == DRFLAC_SEEK_SET ? offset : (int64_t)s->at + offset;
  if (origin == DRFLAC_SEEK_END) to = (int64_t)(s->lens[0] + s->lens[1]) + offset;
  if (to < 0 || (size_t)to > s->lens[0] + s->lens[1]) return DRFLAC_FALSE;
  s->at = (size_t)to;
  return DRFLAC_TRUE;
}

static drflac_bool32 flac_tell(void *user, drflac_int64 *at) {
  *at = (drflac_int64)((FlacStream *)user)->at;
  return DRFLAC_TRUE;
}

// A frame decoded behind the description, which is a stream of one frame to
// dr_flac. Symphonia answers interleaved 32-bit samples with the frame's
// bits at the top, which is what dr_flac's `s32` is.
static bool chunk_flac(AudioDecoder *d, const uint8_t *p, size_t len, int64_t chunk_us) {
  FlacStream s = {.parts = {d->flac_head, p}, .lens = {d->flac_head_len, len}, .at = 0};
  drflac *flac = drflac_open(flac_read, flac_seek, flac_tell, &s, NULL);
  if (!flac) return false;
  const int32_t channels = (int32_t)flac->channels;
  if (channels != d->channels) {
    drflac_close(flac);
    return false;
  }
  const size_t block = 65536;
  int32_t *samples = malloc(block * (size_t)channels * sizeof(int32_t));
  if (!samples) {
    drflac_close(flac);
    return false;
  }
  const drflac_uint64 got = drflac_read_pcm_frames_s32(flac, block, samples);
  drflac_close(flac);
  const bool ok = got > 0 ? emit(d, chunk_us, FMT_S32, channels, (int64_t)got, samples, NULL) : false;
  free(samples);
  return ok;
}

// ---- Vorbis -----------------------------------------------------------------------------------

// One page holding one packet, which is how stb_vorbis's push API is fed.
static uint8_t *ogg_page(uint32_t sequence, uint8_t flags, const uint8_t *const *packets, const size_t *lens,
                         int32_t count, size_t *out_len) {
  uint8_t lacing[255];
  int32_t segments = 0;
  size_t body = 0;
  for (int32_t i = 0; i < count; i++) {
    size_t left = lens[i];
    for (;;) {
      if (segments == 255) return NULL;
      const uint8_t v = left >= 255 ? 255 : (uint8_t)left;
      lacing[segments++] = v;
      if (v < 255) break;
      left -= 255;
    }
    body += lens[i];
  }
  const size_t size = 27 + (size_t)segments + body;
  uint8_t *page = malloc(size);
  if (!page) return NULL;
  memcpy(page, "OggS", 4);
  page[4] = 0;
  page[5] = flags;
  memset(page + 6, 0xff, 8);
  memset(page + 14, 0x5a, 4);
  for (int i = 0; i < 4; i++) page[18 + i] = (uint8_t)(sequence >> (8 * i));
  memset(page + 22, 0, 4);
  page[26] = (uint8_t)segments;
  memcpy(page + 27, lacing, (size_t)segments);
  size_t at = 27 + (size_t)segments;
  for (int32_t i = 0; i < count; i++) {
    memcpy(page + at, packets[i], lens[i]);
    at += lens[i];
  }
  const uint32_t crc = tsi_ogg_crc(page, size);
  for (int i = 0; i < 4; i++) page[22 + i] = (uint8_t)(crc >> (8 * i));
  *out_len = size;
  return page;
}

// The three headers under Xiph lacing, as the two pages that begin a stream.
static bool vorbis_headers(AudioDecoder *d, const uint8_t *p, size_t len) {
  if (len < 3 || p[0] != 2) return false;
  size_t at = 1;
  size_t sizes[3] = {0, 0, 0};
  for (int k = 0; k < 2; k++) {
    for (;;) {
      if (at >= len) return false;
      const uint8_t v = p[at++];
      sizes[k] += v;
      if (v < 255) break;
    }
  }
  if (sizes[0] + sizes[1] > len - at) return false;
  sizes[2] = len - at - sizes[0] - sizes[1];
  const uint8_t *ident = p + at;
  const uint8_t *comment = ident + sizes[0];
  const uint8_t *setup = comment + sizes[1];
  size_t first_len = 0, second_len = 0;
  const uint8_t *one[1] = {ident};
  uint8_t *first = ogg_page(0, 0x02, one, sizes, 1, &first_len);
  const uint8_t *two[2] = {comment, setup};
  uint8_t *second = ogg_page(1, 0, two, sizes + 1, 2, &second_len);
  if (!first || !second) {
    free(first);
    free(second);
    return false;
  }
  d->vorbis_head = malloc(first_len + second_len);
  if (!d->vorbis_head) {
    free(first);
    free(second);
    return false;
  }
  memcpy(d->vorbis_head, first, first_len);
  memcpy(d->vorbis_head + first_len, second, second_len);
  d->vorbis_head_len = first_len + second_len;
  free(first);
  free(second);
  return true;
}

static bool vorbis_open(AudioDecoder *d) {
  if (d->vorbis) stb_vorbis_close(d->vorbis);
  int used = 0, error = 0;
  d->vorbis = stb_vorbis_open_pushdata(d->vorbis_head, (int)d->vorbis_head_len, &used, &error, NULL);
  d->ogg_sequence = 2;
  return d->vorbis != NULL && used == (int)d->vorbis_head_len;
}

// FFmpeg's decoder answers nothing for the first packet and the overlap of
// each packet with the one before after that, which is what the push API
// answers for a packet on a page of its own.
static bool chunk_vorbis(AudioDecoder *d, const uint8_t *p, size_t len, int64_t chunk_us) {
  const uint8_t *one[1] = {p};
  size_t page_len = 0;
  uint8_t *page = ogg_page(d->ogg_sequence++, 0, one, &len, 1, &page_len);
  if (!page) return false;
  int channels = 0, frames = 0;
  float **output = NULL;
  const int used = stb_vorbis_decode_frame_pushdata(d->vorbis, page, (int)page_len, &channels, &output, &frames);
  free(page);
  if (used <= 0) return false;
  if (frames == 0) {
    int64_t unused = 0;
    helper_process(d, chunk_us, 0, &unused);
    return true;
  }
  if (channels != d->channels || channels > MAX_CHANNELS) return false;
  const float *planes[MAX_CHANNELS];
  for (int c = 0; c < channels; c++) planes[c] = output[c];
  return emit(d, chunk_us, FMT_F32P, channels, frames, NULL, planes);
}

// ---- PCM --------------------------------------------------------------------------------------

// FFmpeg's PCM decoders, interleaved: 24 bits widened into the top of 32,
// and G.711 expanded to 16.
static bool chunk_pcm(AudioDecoder *d, const uint8_t *p, size_t len, int64_t chunk_us) {
  const int32_t channels = d->channels;
  int32_t in_width = 1;
  int32_t format = FMT_U8;
  switch (d->codec) {
    case CODEC_PCM_U8: in_width = 1; format = FMT_U8; break;
    case CODEC_PCM_S16: in_width = 2; format = FMT_S16; break;
    case CODEC_PCM_S24: in_width = 3; format = FMT_S32; break;
    case CODEC_PCM_S32: in_width = 4; format = FMT_S32; break;
    case CODEC_PCM_F32: in_width = 4; format = FMT_F32; break;
    case CODEC_ULAW: case CODEC_ALAW: in_width = 1; format = FMT_S16; break;
    default: return false;
  }
  const int64_t frames = (int64_t)(len / ((size_t)in_width * (size_t)channels));
  if (frames == 0) {
    int64_t unused = 0;
    helper_process(d, chunk_us, 0, &unused);
    return true;
  }
  const int64_t samples = frames * channels;
  if (d->codec == CODEC_PCM_S24) {
    int32_t *out = malloc((size_t)samples * sizeof(int32_t));
    if (!out) return false;
    for (int64_t i = 0; i < samples; i++) {
      const uint8_t *s = p + i * 3;
      out[i] = (int32_t)((uint32_t)s[0] << 8 | (uint32_t)s[1] << 16 | (uint32_t)s[2] << 24);
    }
    const bool ok = emit(d, chunk_us, format, channels, frames, out, NULL);
    free(out);
    return ok;
  }
  if (d->codec == CODEC_ULAW || d->codec == CODEC_ALAW) {
    int16_t *out = malloc((size_t)samples * sizeof(int16_t));
    if (!out) return false;
    for (int64_t i = 0; i < samples; i++) out[i] = d->codec == CODEC_ULAW ? tsi_ulaw_to_s16(p[i]) : tsi_alaw_to_s16(p[i]);
    const bool ok = emit(d, chunk_us, format, channels, frames, out, NULL);
    free(out);
    return ok;
  }
  if (d->codec == CODEC_PCM_F32) {
    float *src = malloc((size_t)samples * sizeof(float));
    if (!src) return false;
    memcpy(src, p, (size_t)samples * sizeof(float));
    const bool ok = emit_f32p_deinterleaved(d, chunk_us, channels, frames, src);
    free(src);
    return ok;
  }
  return emit(d, chunk_us, format, channels, frames, p, NULL);
}

// ---- the handle -------------------------------------------------------------------------------

static void decoder_close(AudioDecoder *d) {
  if (d->opus) opus_multistream_decoder_destroy(d->opus);
  if (d->aac) tsi_aac_close(d->aac);
  if (d->vorbis) stb_vorbis_close(d->vorbis);
  d->opus = NULL;
  d->aac = NULL;
  d->vorbis = NULL;
}

static void decoder_release(void *state) {
  AudioDecoder *d = state;
  decoder_close(d);
  decoded_clear(d);
  free(d->scratch);
  free(d->flac_head);
  free(d->vorbis_head);
  free(d);
}

static bool decoder_open(AudioDecoder *d, const uint8_t *desc, size_t desc_len) {
  switch (d->codec) {
    case CODEC_OPUS: return opus_start(d, desc, desc_len);
    case CODEC_AAC:
      d->aac = tsi_aac_open(desc, desc_len, d->rate, d->channels);
      return d->aac != NULL;
    case CODEC_MP3:
      drmp3dec_init(&d->mp3);
      d->scratch = malloc(sizeof(float) * DRMP3_MAX_SAMPLES_PER_FRAME);
      return d->scratch != NULL;
    case CODEC_FLAC:
      if (desc_len < 4 || memcmp(desc, "fLaC", 4) != 0) return false;
      d->flac_head = malloc(desc_len);
      if (!d->flac_head) return false;
      memcpy(d->flac_head, desc, desc_len);
      d->flac_head_len = desc_len;
      return true;
    case CODEC_VORBIS: return vorbis_headers(d, desc, desc_len) && vorbis_open(d);
    case CODEC_PCM_U8: case CODEC_PCM_S16: case CODEC_PCM_S24: case CODEC_PCM_S32:
    case CODEC_PCM_F32: case CODEC_ULAW: case CODEC_ALAW: return true;
    default: return false;
  }
}

// A decoder for the config, or null where the codec will not open with it,
// which is Chrome's initialization failing.
TsMediaValue *ts_codec_audio_decoder(double codec, double rate, double channels, TsArray *description) {
  size_t desc_len = 0;
  const uint8_t *desc = tsi_media_bytes(description, &desc_len);
  if (!(rate >= 1 && rate <= 768000) || !(channels >= 1 && channels <= MAX_CHANNELS)) return tsi_null;
  AudioDecoder *d = calloc(1, sizeof *d);
  if (!d) tsi_throw_named("RangeError", "out of memory making an AudioDecoder");
  d->codec = (int32_t)codec;
  d->rate = (int32_t)rate;
  d->channels = (int32_t)channels;
  if (!decoder_open(d, desc, desc_len)) {
    decoder_release(d);
    return tsi_null;
  }
  helper_reset(d);
  return tsi_media_value(d, decoder_release);
}

static AudioDecoder *decoder_of(TsMediaValue *value) {
  if (!value || (void *)value == tsi_null || value->release != decoder_release)
    tsi_throw_named("TypeError", "not an AudioDecoder");
  return value->state;
}

// One chunk: 1 where it decoded, whether or not it answered anything, and
// 0 where the codec refused it.
double ts_codec_audio_decode(TsMediaValue *value, TsArray *bytes, double timestamp) {
  AudioDecoder *d = decoder_of(value);
  size_t len = 0;
  const uint8_t *p = tsi_media_bytes(bytes, &len);
  const int64_t chunk_us = (int64_t)timestamp;
  if (len == 0) {
    int64_t unused = 0;
    helper_process(d, chunk_us, 0, &unused);
    return 1;
  }
  bool ok = false;
  switch (d->codec) {
    case CODEC_OPUS: ok = chunk_opus(d, p, len, chunk_us); break;
    case CODEC_AAC: ok = chunk_aac(d, p, len, chunk_us); break;
    case CODEC_MP3: ok = chunk_mp3(d, p, len, chunk_us); break;
    case CODEC_FLAC: ok = chunk_flac(d, p, len, chunk_us); break;
    case CODEC_VORBIS: ok = chunk_vorbis(d, p, len, chunk_us); break;
    default: ok = chunk_pcm(d, p, len, chunk_us); break;
  }
  return ok ? 1 : 0;
}

// `reset()` and a configure over this one: the codec's own state and the
// helper's start again, and what was decoded and not handed over is dropped.
void ts_codec_audio_reset(TsMediaValue *value) {
  AudioDecoder *d = decoder_of(value);
  decoded_clear(d);
  switch (d->codec) {
    case CODEC_OPUS: opus_multistream_decoder_ctl(d->opus, OPUS_RESET_STATE); break;
    case CODEC_MP3: drmp3dec_init(&d->mp3); break;
    case CODEC_VORBIS: vorbis_open(d); break;
    default: break;
  }
  helper_reset(d);
}

// The next output's shape, into `meta` as its format, rate, frames,
// channels and timestamp, and its size in bytes; zero where there is none.
double ts_codec_audio_next(TsMediaValue *value, TsArray *meta) {
  AudioDecoder *d = decoder_of(value);
  tsi_view_validate(meta);
  const Decoded *o = d->head;
  if (!o) return 0;
  if (meta->len >= 5) {
    double *m = (double *)(void *)meta->data;
    m[0] = o->format;
    m[1] = o->rate;
    m[2] = o->frames;
    m[3] = o->channels;
    m[4] = (double)o->timestamp;
  }
  return (double)o->size;
}

// The next output's bytes into `dest`, which `ts_codec_audio_next` sized,
// and the output handed over.
void ts_codec_audio_take(TsMediaValue *value, TsArray *dest) {
  AudioDecoder *d = decoder_of(value);
  tsi_view_validate(dest);
  Decoded *o = d->head;
  if (!o) return;
  const size_t n = (size_t)dest->len < o->size ? (size_t)dest->len : o->size;
  if (n) memcpy(dest->data, o->bytes, n);
  d->head = o->next;
  if (!d->head) d->tail = NULL;
  free(o);
}
