// `decodeAudioData`: an encoded file into an `AudioBuffer` at the context's
// rate, off the loop thread.
//
// Chrome decodes through FFmpeg and then resamples, and a page's answer is
// what those two make of the bytes, so each step here is the one that
// produces Chrome's numbers: the containers FFmpeg reads, the integer
// formats its decoders hand over, the conversion to float Chrome's
// `AudioBuffer` applies to each (scaled differently either side of zero),
// and `media::SincResampler` with the kernel and the instruction set Chrome
// picks on this machine.
//
// The program's `ArrayBuffer` is transferred into the job, so nothing else
// can write it while a pool thread reads it; the job builds plain memory
// only, and the loop wraps the answer as a counted value when it is done.

#include "audio.h"

#include "audio_aac.h"
#include "collections.h"
#include "vendor/dr_libs/dr_flac.h"
#include "vendor/dr_libs/dr_mp3.h"

#include "opus_multistream.h"

#define STB_VORBIS_HEADER_ONLY
#define STB_VORBIS_NO_STDIO
#define STB_VORBIS_NO_PUSHDATA_API
#include "vendor/stb/stb_vorbis.c"

#include <math.h>
#include <stdlib.h>
#include <string.h>

#if defined(__x86_64__) || defined(__i386__)
#include <immintrin.h>
#endif

#pragma STDC FP_CONTRACT OFF

enum { MIN_RATE = 3000, MAX_RATE = 768000 };

// ---- the samples a decoder hands over -------------------------------------------------------------

typedef struct {
  int32_t channels;
  int64_t frames;
  int64_t cap;
  double rate;
  float *ch[AUDIO_MAX_CHANNELS];
  // Where a page would decode the bytes and this cannot yet, which of the
  // `UNBUILT` formats they are.
  int32_t unbuilt;
} Pcm;

// Formats a page decodes that this does not yet, told apart so the
// rejection can say which. The TypeScript side's `UNBUILT` is this list.
static const char *const UNBUILT[] = {NULL, "ER AAC ELD"};
enum { UNBUILT_NONE = 0 };

static int32_t unbuilt_named(const char *name) {
  for (int32_t i = 1; name && i < (int32_t)(sizeof UNBUILT / sizeof *UNBUILT); i++)
    if (strcmp(UNBUILT[i], name) == 0) return i;
  return UNBUILT_NONE;
}

static void pcm_free(Pcm *p) {
  for (int32_t c = 0; c < AUDIO_MAX_CHANNELS; c++) free(p->ch[c]);
  memset(p, 0, sizeof *p);
}

static bool pcm_reserve(Pcm *p, int64_t frames) {
  if (frames <= p->cap) return true;
  int64_t cap = p->cap ? p->cap : 4096;
  while (cap < frames) cap *= 2;
  for (int32_t c = 0; c < p->channels; c++) {
    float *grown = realloc(p->ch[c], (size_t)cap * sizeof(float));
    if (!grown) return false;
    p->ch[c] = grown;
  }
  p->cap = cap;
  return true;
}

// `FixedSampleTypeTraits::ToFloat`: the offset from the zero point in float,
// then scaled by the reciprocal of the distance to the minimum below zero
// and to the maximum above it.
static float from_u8(uint8_t v) {
  const float offset = (float)((int32_t)v - 128);
  return offset < 0.0f ? offset * (1.0f / 128.0f) : offset * (1.0f / 127.0f);
}

static float from_s16(int16_t v) {
  const float offset = (float)v;
  return offset < 0.0f ? offset * (1.0f / 32768.0f) : offset * (1.0f / 32767.0f);
}

// For `int32_t` the maximum rounds to 2^31 in float, so both sides scale
// by the same power of two.
static float from_s32(int32_t v) {
  const float offset = (float)v;
  return offset * (1.0f / 2147483648.0f);
}

// ---- WAV --------------------------------------------------------------------------------------------

// FFmpeg's G.711 expansions, `pcm_tablegen.h`, into 16 bits.
static int16_t alaw_to_s16(uint8_t a) {
  a ^= 0x55;
  int32_t t = a & 0x0f;
  const int32_t seg = (a & 0x70) >> 4;
  if (seg) t = (t + t + 1 + 32) << (seg + 2);
  else t = (t + t + 1) << 3;
  return (int16_t)((a & 0x80) ? t : -t);
}

static int16_t ulaw_to_s16(uint8_t u) {
  u = (uint8_t)~u;
  int32_t t = ((u & 0x0f) << 3) + 0x84;
  t <<= (u & 0x70) >> 4;
  return (int16_t)((u & 0x80) ? (0x84 - t) : (t - 0x84));
}

static uint32_t le32(const uint8_t *p) {
  return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static uint16_t le16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }

// The PCM decoders of FFmpeg's that Chrome allows, by the codec's name.
typedef enum { PCM_U8, PCM_S16LE, PCM_S16BE, PCM_S24LE, PCM_S24BE, PCM_S32LE, PCM_F32LE, PCM_ALAW, PCM_MULAW } PcmFormat;

static int32_t pcm_width(PcmFormat f) {
  switch (f) {
    case PCM_U8: case PCM_ALAW: case PCM_MULAW: return 1;
    case PCM_S16LE: case PCM_S16BE: return 2;
    case PCM_S24LE: case PCM_S24BE: return 3;
    case PCM_S32LE: case PCM_F32LE: return 4;
  }
  return 0;
}

static float pcm_sample(PcmFormat f, const uint8_t *s) {
  switch (f) {
    case PCM_U8: return from_u8(s[0]);
    case PCM_S16LE: return from_s16((int16_t)le16(s));
    case PCM_S16BE: return from_s16((int16_t)(uint16_t)(s[0] << 8 | s[1]));
    // FFmpeg's 24-bit decoders widen into the top of 32 bits.
    case PCM_S24LE: return from_s32((int32_t)((uint32_t)s[0] << 8 | (uint32_t)s[1] << 16 | (uint32_t)s[2] << 24));
    case PCM_S24BE: return from_s32((int32_t)((uint32_t)s[2] << 8 | (uint32_t)s[1] << 16 | (uint32_t)s[0] << 24));
    case PCM_S32LE: return from_s32((int32_t)le32(s));
    case PCM_F32LE: {
      const uint32_t w = le32(s);
      float v;
      memcpy(&v, &w, sizeof v);
      return v;
    }
    case PCM_ALAW: return from_s16(alaw_to_s16(s[0]));
    case PCM_MULAW: return from_s16(ulaw_to_s16(s[0]));
  }
  return 0;
}

// `frames` interleaved frames `stride` bytes apart onto the end of `out`.
static bool pcm_append(Pcm *out, PcmFormat f, const uint8_t *p, int64_t frames, size_t stride) {
  if (!pcm_reserve(out, out->frames + frames)) return false;
  const int32_t width = pcm_width(f);
  for (int64_t i = 0; i < frames; i++) {
    const uint8_t *frame = p + (size_t)i * stride;
    for (int32_t c = 0; c < out->channels; c++) out->ch[c][out->frames + i] = pcm_sample(f, frame + c * width);
  }
  out->frames += frames;
  return true;
}

enum { WAV_PCM = 1, WAV_FLOAT = 3, WAV_ALAW = 6, WAV_ULAW = 7, WAV_EXTENSIBLE = 0xfffe };

// A `WAVEFORMATEX` tag and sample width as `ff_wav_codec_get_id` names the
// decoder, where Chrome allows that decoder.
static bool wave_format(int32_t format, int32_t bits, PcmFormat *out) {
  switch (format) {
    case WAV_PCM:
      if (bits == 8) *out = PCM_U8;
      else if (bits == 16) *out = PCM_S16LE;
      else if (bits == 24) *out = PCM_S24LE;
      else if (bits == 32) *out = PCM_S32LE;
      else return false;
      return true;
    case WAV_FLOAT:
      // FFmpeg's `pcm_f64le` answers doubles, which Chrome has no sample
      // format for, so a 64-bit file does not decode in a page either.
      if (bits != 32) return false;
      *out = PCM_F32LE;
      return true;
    case WAV_ALAW:
    case WAV_ULAW:
      if (bits != 8) return false;
      *out = format == WAV_ALAW ? PCM_ALAW : PCM_MULAW;
      return true;
    default: return false;
  }
}

// `WAVE_FORMAT_EXTENSIBLE`, read as FFmpeg's `parse_waveformatex` reads it:
// the format is the subformat GUID's first four bytes where the other twelve
// are one of the three bases FFmpeg knows, and any other GUID is no codec.
// FFmpeg takes the valid-bits field as the sample width, which misreads a
// sample narrower than its container, so that file is refused here rather
// than decoded differently.
static bool extensible(const uint8_t *body, uint32_t id_size, size_t avail, int32_t *format, int32_t bits) {
  static const uint8_t media[12] = {0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71};
  static const uint8_t ambisonic[12] = {0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0x00, 0x00, 0x00};
  static const uint8_t broken[12] = {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA};
  if (id_size < 40 || avail < 40 || le16(body + 16) < 22) return false;
  const uint16_t valid = le16(body + 18);
  const uint8_t *guid = body + 24;
  if (memcmp(guid + 4, media, 12) != 0 && memcmp(guid + 4, ambisonic, 12) != 0 && memcmp(guid + 4, broken, 12) != 0)
    return false;
  const uint32_t tag = le32(guid);
  if (tag > 0xffff || (valid != 0 && valid != bits)) return false;
  *format = (int32_t)tag;
  return true;
}

static bool decode_wav(const uint8_t *b, size_t n, Pcm *out) {
  if (n < 12 || memcmp(b, "RIFF", 4) != 0 || memcmp(b + 8, "WAVE", 4) != 0) return false;
  size_t at = 12;
  int32_t format = 0, channels = 0, bits = 0, align = 0;
  uint32_t rate = 0;
  const uint8_t *data = NULL;
  size_t size = 0;
  while (at + 8 <= n) {
    const uint32_t id_size = le32(b + at + 4);
    const uint8_t *body = b + at + 8;
    const size_t avail = n - (at + 8);
    if (memcmp(b + at, "fmt ", 4) == 0) {
      if (id_size < 16 || avail < 16) return false;
      format = le16(body);
      channels = le16(body + 2);
      rate = le32(body + 4);
      align = le16(body + 12);
      bits = le16(body + 14);
      if (format == WAV_EXTENSIBLE && !extensible(body, id_size, avail, &format, bits)) return false;
    } else if (memcmp(b + at, "data", 4) == 0) {
      data = body;
      // A size the writer left open, or larger than what is here, is read to
      // the end of the file, as FFmpeg reads it.
      size = id_size == 0 || id_size > avail ? avail : id_size;
      break;
    }
    const size_t step = (size_t)id_size + (id_size & 1);
    if (step > avail) return false;
    at += 8 + step;
  }
  PcmFormat pcm;
  if (!data || channels < 1 || channels > AUDIO_MAX_CHANNELS || align <= 0 || !wave_format(format, bits, &pcm)) return false;
  if (align < pcm_width(pcm) * channels) return false;
  out->channels = channels;
  out->rate = rate;
  return pcm_append(out, pcm, data, (int64_t)(size / (size_t)align), (size_t)align);
}

// ---- FLAC -------------------------------------------------------------------------------------------

// FFmpeg's FLAC decoder answers 16-bit samples up to 16 bits a sample and
// 32-bit ones past that, each left-justified; dr_flac's 32-bit output is
// justified the same way, so the top half of it is FFmpeg's 16-bit sample.
static bool decode_flac(const uint8_t *b, size_t n, Pcm *out) {
  drflac *flac = drflac_open_memory(b, n, NULL);
  if (!flac) return false;
  const int32_t channels = flac->channels;
  const int32_t bits = flac->bitsPerSample;
  if (channels < 1 || channels > AUDIO_MAX_CHANNELS) {
    drflac_close(flac);
    return false;
  }
  out->channels = channels;
  out->rate = flac->sampleRate;
  enum { CHUNK = 4096 };
  int32_t *block = malloc((size_t)CHUNK * (size_t)channels * sizeof(int32_t));
  if (!block) {
    drflac_close(flac);
    return false;
  }
  bool ok = true;
  for (;;) {
    const drflac_uint64 got = drflac_read_pcm_frames_s32(flac, CHUNK, block);
    if (got == 0) break;
    if (!pcm_reserve(out, out->frames + (int64_t)got)) {
      ok = false;
      break;
    }
    for (drflac_uint64 f = 0; f < got; f++) {
      for (int32_t c = 0; c < channels; c++) {
        const int32_t s = block[f * (drflac_uint64)channels + (drflac_uint64)c];
        out->ch[c][out->frames + (int64_t)f] = bits <= 16 ? from_s16((int16_t)(s >> 16)) : from_s32(s);
      }
    }
    out->frames += (int64_t)got;
  }
  free(block);
  drflac_close(flac);
  return ok;
}

// ---- MP3 --------------------------------------------------------------------------------------------

// FFmpeg's `mp3float` answers floats, which Chrome takes as they are, and
// its demuxer reads the LAME tag and drops the encoder's delay and padding,
// with the decoder's own 529 frames: dr_mp3 does the same arithmetic.
static bool decode_mp3(const uint8_t *b, size_t n, Pcm *out) {
  drmp3 mp3;
  if (!drmp3_init_memory(&mp3, b, n, NULL)) return false;
  const int32_t channels = (int32_t)mp3.channels;
  if (channels < 1 || channels > 2) {
    drmp3_uninit(&mp3);
    return false;
  }
  out->channels = channels;
  out->rate = mp3.sampleRate;
  enum { CHUNK = 4096 };
  float *block = malloc((size_t)CHUNK * (size_t)channels * sizeof(float));
  bool ok = block != NULL;
  while (ok) {
    const drmp3_uint64 got = drmp3_read_pcm_frames_f32(&mp3, CHUNK, block);
    if (got == 0) break;
    if (!pcm_reserve(out, out->frames + (int64_t)got)) {
      ok = false;
      break;
    }
    for (drmp3_uint64 f = 0; f < got; f++)
      for (int32_t c = 0; c < channels; c++)
        out->ch[c][out->frames + (int64_t)f] = block[f * (drmp3_uint64)channels + (drmp3_uint64)c];
    out->frames += (int64_t)got;
  }
  free(block);
  drmp3_uninit(&mp3);
  return ok;
}

// An MPEG audio file: an ID3v2 tag, or a frame sync whose header names
// layer III.
static bool is_mp3(const uint8_t *b, size_t n) {
  if (n >= 10 && memcmp(b, "ID3", 3) == 0) return true;
  return n >= 4 && b[0] == 0xff && (b[1] & 0xe0) == 0xe0 && (b[1] & 0x06) == 0x02 && (b[2] & 0xf0) != 0xf0;
}

// ---- Ogg Vorbis -------------------------------------------------------------------------------------
//
// stb_vorbis decodes; how many frames a page answers is FFmpeg's arithmetic,
// which is not the granule position's. FFmpeg's Ogg demuxer trims the last
// packet by what its own timestamps overshoot the final granule, counting
// the priming packet the decoder answers nothing for when the whole stream
// sits on one page, and Chrome drops that many frames from the last packet,
// all of it where the trim is longer. So a short file loses up to a packet
// in a page where it keeps them in a player.

typedef struct {
  const uint8_t *buf;
  size_t len;
  size_t bit;
} BackBits;

// FFmpeg's `get_bits` over the setup header reversed, which is the header's
// bit stream read from the end backwards.
static uint32_t back_bits(BackBits *r, int32_t count) {
  uint32_t v = 0;
  for (int32_t i = 0; i < count; i++) {
    const size_t at = r->bit++;
    const uint8_t byte = at / 8 < r->len ? r->buf[r->len - 1 - at / 8] : 0;
    v = v << 1 | (uint32_t)((byte >> (7 - at % 8)) & 1);
  }
  return v;
}

static size_t back_left(const BackBits *r) { return r->len * 8 > r->bit ? r->len * 8 - r->bit : 0; }

typedef struct {
  int32_t blocksize[2];
  int32_t mode_count;
  uint8_t mode_long[64];
  int32_t mode_mask;
  int32_t prev_mask;
  int32_t previous;
} VorbisParse;

// FFmpeg's `parse_setup_header`: the modes are the last thing in the setup
// header, so they are found by reading back from its framing bit.
static bool vorbis_parse_setup(VorbisParse *v, const uint8_t *buf, size_t len) {
  if (len < 7 || buf[0] != 5 || memcmp(buf + 1, "vorbis", 6) != 0) return false;
  BackBits r = {buf, len, 0};
  size_t framing = 0;
  while (back_left(&r) > 97)
    if (back_bits(&r, 1)) {
      framing = r.bit;
      break;
    }
  if (!framing) return false;
  int32_t modes = 0, last = 0;
  while (back_left(&r) >= 97) {
    if (back_bits(&r, 8) > 63 || back_bits(&r, 16) || back_bits(&r, 16)) break;
    back_bits(&r, 1);
    modes++;
    if (modes > 64) break;
    BackBits probe = r;
    if ((int32_t)back_bits(&probe, 6) + 1 == modes) last = modes;
  }
  if (!last || last > 63) return false;
  v->mode_count = last;
  int32_t log2 = 0;
  while ((1 << (log2 + 1)) <= last - 1) log2++;
  v->mode_mask = last - 1 > 0 ? ((1 << (log2 + 1)) - 1) << 1 : 2;
  v->prev_mask = (v->mode_mask | 1) + 1;
  r.bit = framing;
  for (int32_t i = last - 1; i >= 0; i--) {
    back_bits(&r, 40);
    v->mode_long[i] = (uint8_t)back_bits(&r, 1);
  }
  return true;
}

// `av_vorbis_parse_frame_flags`: a packet's duration from its first byte.
static int32_t vorbis_duration(VorbisParse *v, uint8_t first) {
  if (first & 1) return 0;
  const int32_t mode = v->mode_count == 1 ? 0 : (first & v->mode_mask) >> 1;
  if (mode >= v->mode_count) return -1;
  int32_t previous = v->previous;
  if (v->mode_long[mode]) previous = v->blocksize[(first & v->prev_mask) ? 1 : 0];
  const int32_t current = v->blocksize[v->mode_long[mode]];
  v->previous = current;
  return (previous + current) >> 2;
}

// The frames FFmpeg and Chrome answer for the first logical stream: every
// data packet's duration but the priming one's, less the end trim FFmpeg's
// `vorbis_packet` sets on the last packet of the EOS page. -1 where the
// stream is not one FFmpeg frames this way.
static int64_t vorbis_chrome_frames(const uint8_t *b, size_t n) {
  VorbisParse v = {0};
  uint8_t *packet = NULL;
  size_t packet_len = 0, packet_cap = 0;
  int32_t headers = 0;
  uint32_t serial = 0;
  bool have_serial = false, bos_seen = false, first_data = true;
  int64_t last_page_granule = 0, eos_duration = 0, total = 0, last_duration = 0, trim = 0;
  size_t at = 0;
  while (at + 27 <= n) {
    if (memcmp(b + at, "OggS", 4) != 0) break;
    const uint8_t flags = b[at + 5];
    int64_t granule = 0;
    for (size_t i = 8; i-- > 0;) granule = granule << 8 | b[at + 6 + i];
    const uint32_t page_serial = le32(b + at + 14);
    const uint8_t segments = b[at + 26];
    if (at + 27 + segments > n) break;
    const uint8_t *lacing = b + at + 27;
    size_t body = at + 27 + segments;
    size_t page_len = 0;
    for (int i = 0; i < segments; i++) page_len += lacing[i];
    if (body + page_len > n) break;
    if (!have_serial) {
      serial = page_serial;
      have_serial = true;
    }
    if (page_serial != serial) {
      at = body + page_len;
      continue;
    }
    const bool continued = (flags & 1) != 0;
    const bool eos = (flags & 4) != 0;
    int32_t seg = 0;
    if (!continued) packet_len = 0;
    while (seg < segments) {
      const int32_t start_seg = seg;
      size_t len = 0;
      bool complete = false;
      while (seg < segments) {
        const uint8_t l = lacing[seg++];
        len += l;
        if (l < 255) {
          complete = true;
          break;
        }
      }
      if (packet_len + len > packet_cap) {
        packet_cap = (packet_len + len) * 2;
        uint8_t *grown = realloc(packet, packet_cap);
        if (!grown) {
          free(packet);
          return -1;
        }
        packet = grown;
      }
      memcpy(packet + packet_len, b + body, len);
      packet_len += len;
      body += len;
      if (!complete) break;
      const bool page_start = start_seg == 0;
      if (headers < 3) {
        if (headers == 0 && (packet_len < 30 || packet[0] != 1)) {
          free(packet);
          return -1;
        }
        if (headers == 0) {
          v.blocksize[0] = 1 << (packet[28] & 0xf);
          v.blocksize[1] = 1 << (packet[28] >> 4);
        }
        if (headers == 2 && !vorbis_parse_setup(&v, packet, packet_len)) {
          free(packet);
          return -1;
        }
        headers++;
        packet_len = 0;
        continue;
      }
      const bool bos = page_start && !bos_seen;
      if (!bos_seen) bos_seen = true;
      if (bos) {
        v.previous = v.blocksize[0];
        last_page_granule = 0;
      }
      const int32_t duration = packet_len ? vorbis_duration(&v, packet[0]) : 0;
      if (duration < 0) {
        free(packet);
        return -1;
      }
      if (eos) {
        if (page_start) eos_duration = 0;
        if (seg != segments) eos_duration += duration;
        else {
          const int64_t skip = eos_duration + duration - (granule - last_page_granule);
          trim = skip > 0 ? skip : 0;
        }
      } else {
        last_page_granule = granule;
      }
      if (!first_data) total += duration;
      first_data = false;
      last_duration = duration;
      packet_len = 0;
    }
    at = body;
    if (eos) break;
  }
  free(packet);
  if (headers < 3) return -1;
  return total - (trim < last_duration ? trim : last_duration);
}

static bool decode_vorbis(const uint8_t *b, size_t n, Pcm *out) {
  if (n > INT32_MAX) return false;
  int error = 0;
  stb_vorbis *v = stb_vorbis_open_memory(b, (int)n, &error, NULL);
  if (!v) return false;
  const stb_vorbis_info info = stb_vorbis_get_info(v);
  if (info.channels < 1 || info.channels > AUDIO_MAX_CHANNELS) {
    stb_vorbis_close(v);
    return false;
  }
  out->channels = info.channels;
  out->rate = info.sample_rate;
  bool ok = true;
  for (;;) {
    int channels = 0;
    float **frame = NULL;
    const int got = stb_vorbis_get_frame_float(v, &channels, &frame);
    if (got <= 0) break;
    if (!pcm_reserve(out, out->frames + got)) {
      ok = false;
      break;
    }
    for (int32_t c = 0; c < out->channels; c++)
      memcpy(out->ch[c] + out->frames, frame[c], (size_t)got * sizeof(float));
    out->frames += got;
  }
  stb_vorbis_close(v);
  const int64_t chrome = vorbis_chrome_frames(b, n);
  if (ok && chrome >= 0 && chrome < out->frames) out->frames = chrome;
  return ok;
}

// ---- Ogg Opus ---------------------------------------------------------------------------------------
//
// libopus at the commit Chromium pins, which is what Chrome decodes Opus with.
// How many frames come out is FFmpeg's `oggparseopus.c`: the packets of the
// first data page place the stream's start below that page's granule, the
// header's pre-skip is dropped from the front, and the page that ends the
// stream trims its last packet by what the running total overshoots the
// granule, never by more than that packet. The header's output gain is the
// decoder's, and more than two channels come out in the order FFmpeg's wrapper
// asks for, which is Vorbis's mapped onto its own.

typedef struct {
  size_t at, len;
  int64_t granule;
  int32_t page;
  bool eos;
} OggPacket;

typedef struct {
  uint8_t *bytes;
  size_t len, cap;
  OggPacket *packets;
  int32_t count, room;
} OggStream;

static void ogg_stream_free(OggStream *s) {
  free(s->bytes);
  free(s->packets);
}

static bool ogg_append(OggStream *s, const uint8_t *from, size_t len) {
  if (s->len + len > s->cap) {
    size_t cap = (s->len + len) * 2;
    uint8_t *grown = realloc(s->bytes, cap);
    if (!grown) return false;
    s->bytes = grown;
    s->cap = cap;
  }
  memcpy(s->bytes + s->len, from, len);
  s->len += len;
  return true;
}

// Every complete packet of the first logical stream, each with the granule
// and the end-of-stream flag of the page it completes on.
static bool ogg_packets(const uint8_t *b, size_t n, OggStream *s) {
  uint32_t serial = 0;
  bool have_serial = false;
  size_t start = 0;
  int32_t page_no = 0;
  size_t at = 0;
  while (at + 27 <= n) {
    if (memcmp(b + at, "OggS", 4) != 0) break;
    const uint8_t flags = b[at + 5];
    int64_t granule = 0;
    for (size_t i = 8; i-- > 0;) granule = granule << 8 | b[at + 6 + i];
    const uint32_t page_serial = le32(b + at + 14);
    const uint8_t segments = b[at + 26];
    if (at + 27 + segments > n) break;
    const uint8_t *lacing = b + at + 27;
    size_t body = at + 27 + segments;
    size_t page_len = 0;
    for (int i = 0; i < segments; i++) page_len += lacing[i];
    if (body + page_len > n) break;
    if (!have_serial) {
      serial = page_serial;
      have_serial = true;
    }
    if (page_serial != serial) {
      at = body + page_len;
      continue;
    }
    if (!(flags & 1)) {
      s->len = start;
    }
    for (int i = 0; i < segments; i++) {
      if (!ogg_append(s, b + body, lacing[i])) return false;
      body += lacing[i];
      if (lacing[i] == 255) continue;
      if (s->count == s->room) {
        int32_t room = s->room ? s->room * 2 : 64;
        OggPacket *grown = realloc(s->packets, (size_t)room * sizeof *grown);
        if (!grown) return false;
        s->packets = grown;
        s->room = room;
      }
      s->packets[s->count++] = (OggPacket){start, s->len - start, granule, page_no, (flags & 4) != 0};
      start = s->len;
    }
    page_no++;
    at = body;
    if (flags & 4) break;
  }
  return true;
}

// `opus_duration` in `oggparseopus.c`: the frames a packet decodes to, read
// off its table-of-contents byte.
static int32_t opus_frames(const uint8_t *p, size_t len) {
  if (len < 1) return -1;
  const uint32_t toc = p[0];
  const uint32_t config = toc >> 3;
  const uint32_t count = toc & 3;
  const uint32_t size = config < 12   ? (960 * (config & 3) > 480 ? 960 * (config & 3) : 480)
                        : config < 16 ? 480u << (config & 1)
                                      : 120u << (config & 3);
  uint32_t frames = 1;
  if (count == 3) {
    if (len < 2) return -1;
    frames = p[1] & 0x3f;
  } else if (count) {
    frames = 2;
  }
  return (int32_t)(size * frames);
}

// FFmpeg's `ff_vorbis_channel_layout_offsets`, by which its wrapper reorders
// a mapping-family-one stream of up to eight channels.
static const uint8_t VORBIS_ORDER[8][8] = {
    {0}, {0, 1}, {0, 2, 1}, {0, 1, 2, 3}, {0, 2, 1, 3, 4}, {0, 2, 1, 5, 3, 4}, {0, 2, 1, 6, 5, 3, 4}, {0, 2, 1, 7, 5, 6, 3, 4},
};

// A multistream decoder for an `OpusHead`, opened as FFmpeg's wrapper opens
// one: the header's channels and mapping, family one's reordered, and its
// output gain set on the decoder.
static OpusMSDecoder *opus_open(const uint8_t *head, size_t head_len, int32_t *channels_out, int32_t *pre_skip_out) {
  if (head_len < 19 || memcmp(head, "OpusHead", 8) != 0 || (head[8] & 0xf0) != 0) return NULL;
  const int32_t channels = head[9];
  const int16_t gain = (int16_t)le16(head + 16);
  const int32_t family = head[18];
  int32_t streams = 1, coupled = channels > 1 ? 1 : 0;
  uint8_t mapping[255] = {0, 1};
  if (family != 0) {
    if (head_len < (size_t)21 + (size_t)channels) return NULL;
    streams = head[19];
    coupled = head[20];
    memcpy(mapping, head + 21, (size_t)channels);
  } else if (channels > 2) {
    return NULL;
  }
  if (channels < 1 || channels > AUDIO_MAX_CHANNELS) return NULL;
  if (family == 1 && channels > 2 && channels <= 8) {
    uint8_t reordered[8];
    for (int32_t c = 0; c < channels; c++) reordered[c] = mapping[VORBIS_ORDER[channels - 1][c]];
    memcpy(mapping, reordered, (size_t)channels);
  }
  int err = 0;
  OpusMSDecoder *dec = opus_multistream_decoder_create(48000, channels, streams, coupled, mapping, &err);
  if (!dec || err != OPUS_OK) {
    if (dec) opus_multistream_decoder_destroy(dec);
    return NULL;
  }
  if (gain) opus_multistream_decoder_ctl(dec, OPUS_SET_GAIN(gain));
  *channels_out = channels;
  *pre_skip_out = (int32_t)le16(head + 10);
  return dec;
}

// One packet decoded onto the end of `out`, through `frame`, which holds the
// longest packet Opus has. A packet the decoder refuses adds nothing.
static bool opus_append(OpusMSDecoder *dec, const uint8_t *p, size_t len, float *frame, Pcm *out) {
  if (len > INT32_MAX) return true;
  const int got = opus_multistream_decode_float(dec, p, (opus_int32)len, frame, 5760, 0);
  if (got <= 0) return true;
  if (!pcm_reserve(out, out->frames + got)) return false;
  for (int32_t c = 0; c < out->channels; c++) {
    float *dst = out->ch[c] + out->frames;
    for (int f = 0; f < got; f++) dst[f] = frame[(size_t)f * (size_t)out->channels + (size_t)c];
  }
  out->frames += got;
  return true;
}

// `front` frames off the start and `back` off the end, where there are that
// many; what is left of them where there are not.
static void pcm_trim(Pcm *out, int64_t front, int64_t back) {
  if (front < 0) front = 0;
  if (back < 0) back = 0;
  if (front > out->frames) front = out->frames;
  int64_t keep = out->frames - front - back;
  if (keep < 0) keep = 0;
  if (front > 0) {
    for (int32_t c = 0; c < out->channels; c++) memmove(out->ch[c], out->ch[c] + front, (size_t)keep * sizeof(float));
  }
  out->frames = keep;
}

static bool decode_opus(const uint8_t *b, size_t n, Pcm *out) {
  OggStream s = {0};
  if (!ogg_packets(b, n, &s) || s.count < 3) {
    ogg_stream_free(&s);
    return false;
  }
  int32_t channels = 0, pre_skip = 0;
  OpusMSDecoder *dec = opus_open(s.bytes + s.packets[0].at, s.packets[0].len, &channels, &pre_skip);
  if (!dec) {
    ogg_stream_free(&s);
    return false;
  }
  out->channels = channels;
  out->rate = 48000;
  float *frame = malloc((size_t)5760 * (size_t)channels * sizeof(float));
  bool ok = frame != NULL;

  // The stream's start, from the packets that complete on the first data
  // page, and the running total the end-of-stream page is measured against.
  int32_t first = 2;
  while (first < s.count && s.packets[first].page == s.packets[1].page) first++;
  int64_t start = 0;
  if (first < s.count && !s.packets[first].eos) {
    int64_t on_page = 0;
    for (int32_t i = first; i < s.count && s.packets[i].page == s.packets[first].page; i++) {
      const int32_t d = opus_frames(s.bytes + s.packets[i].at, s.packets[i].len);
      if (d > 0) on_page += d;
    }
    start = s.packets[first].granule - on_page;
  }
  int64_t dts = start - pre_skip;
  int64_t trim = 0;
  for (int32_t i = first; ok && i < s.count; i++) {
    const uint8_t *p = s.bytes + s.packets[i].at;
    const size_t len = s.packets[i].len;
    const int32_t duration = opus_frames(p, len);
    if (duration < 0) continue;
    dts += duration;
    if (s.packets[i].eos) {
      int64_t skip = dts - s.packets[i].granule + pre_skip;
      if (skip > duration) skip = duration;
      trim = skip > 0 ? skip : 0;
    }
    ok = opus_append(dec, p, len, frame, out);
  }
  free(frame);
  opus_multistream_decoder_destroy(dec);
  ogg_stream_free(&s);
  if (!ok) return false;
  pcm_trim(out, pre_skip, trim);
  return true;
}

// ---- Matroska ---------------------------------------------------------------------------------------
//
// Matroska and WebM as FFmpeg's `matroskadec.c` reads them for Chrome: the
// first audio track, and every frame of every block however the block laces
// them, each carrying its block's `DiscardPadding`. Of the content encodings
// Chromium's FFmpeg undoes only header stripping; a frame compressed any
// other way, or encrypted, reaches the decoder as the bytes it is, and a page
// decodes those bytes as though they were audio.

enum {
  EBML_SEGMENT = 0x18538067,
  EBML_TRACKS = 0x1654AE6B,
  EBML_TRACK = 0xAE,
  EBML_TRACK_NUMBER = 0xD7,
  EBML_TRACK_TYPE = 0x83,
  EBML_CODEC_ID = 0x86,
  EBML_CODEC_PRIVATE = 0x63A2,
  EBML_CODEC_DELAY = 0x56AA,
  EBML_AUDIO = 0xE1,
  EBML_RATE = 0xB5,
  EBML_OUTPUT_RATE = 0x78B5,
  EBML_CHANNELS = 0x9F,
  EBML_BIT_DEPTH = 0x6264,
  EBML_CONTENT_ENCODINGS = 0x6D80,
  EBML_CONTENT_ENCODING = 0x6240,
  EBML_ENCODING_SCOPE = 0x5032,
  EBML_ENCODING_TYPE = 0x5033,
  EBML_COMPRESSION = 0x5034,
  EBML_COMPRESSION_ALGO = 0x4254,
  EBML_COMPRESSION_SETTINGS = 0x4255,
  EBML_CLUSTER = 0x1F43B675,
  EBML_SIMPLE_BLOCK = 0xA3,
  EBML_BLOCK_GROUP = 0xA0,
  EBML_BLOCK = 0xA1,
  EBML_DISCARD_PADDING = 0x75A2,
  EBML_BLOCK_DURATION = 0x9B,
  EBML_DEFAULT_DURATION = 0x23E383,
  EBML_TIMESTAMP_SCALE = 0x2AD7B1,
  EBML_DURATION = 0x4489,
  EBML_CUES = 0x1C53BB6B,
  EBML_TAGS = 0x1254C367,
  EBML_INFO = 0x1549A966,
  EBML_SEEK_HEAD = 0x114D9B74,
  EBML_CHAPTERS = 0x1043A770,
  EBML_ATTACHMENTS = 0x1941A469,
};

// An element's id, its marker kept, which is how the ids above are written.
static bool ebml_id(const uint8_t *b, size_t end, size_t *at, uint32_t *id) {
  if (*at >= end) return false;
  const uint8_t first = b[*at];
  int32_t len = first & 0x80 ? 1 : first & 0x40 ? 2 : first & 0x20 ? 3 : first & 0x10 ? 4 : 0;
  if (!len || *at + (size_t)len > end) return false;
  uint32_t v = 0;
  for (int32_t i = 0; i < len; i++) v = v << 8 | b[*at + (size_t)i];
  *id = v;
  *at += (size_t)len;
  return true;
}

// A size or a lacing number, its marker taken off. Every bit set is the
// unknown size a live stream writes, which `unknown` says.
static bool ebml_vint(const uint8_t *b, size_t end, size_t *at, uint64_t *value, int32_t *width, bool *unknown) {
  if (*at >= end) return false;
  const uint8_t first = b[*at];
  int32_t len = 1;
  uint8_t mask = 0x80;
  while (len <= 8 && !(first & mask)) {
    mask >>= 1;
    len++;
  }
  if (len > 8 || *at + (size_t)len > end) return false;
  uint64_t v = first & (uint8_t)(mask - 1);
  bool all = v == (uint64_t)(mask - 1);
  for (int32_t i = 1; i < len; i++) {
    v = v << 8 | b[*at + (size_t)i];
    all = all && b[*at + (size_t)i] == 0xff;
  }
  *value = v;
  if (width) *width = len;
  if (unknown) *unknown = all;
  *at += (size_t)len;
  return true;
}

static uint64_t ebml_uint(const uint8_t *p, uint64_t len) {
  uint64_t v = 0;
  for (uint64_t i = 0; i < len && i < 8; i++) v = v << 8 | p[i];
  return v;
}

static int64_t ebml_sint(const uint8_t *p, uint64_t len) {
  if (len == 0 || len > 8) return 0;
  uint64_t v = ebml_uint(p, len);
  const uint64_t sign = (uint64_t)1 << (len * 8 - 1);
  return (v & sign) && len < 8 ? (int64_t)(v | ~(sign * 2 - 1)) : (int64_t)v;
}

static double ebml_float(const uint8_t *p, uint64_t len) {
  if (len == 4) {
    uint32_t bits = (uint32_t)ebml_uint(p, 4);
    float f;
    memcpy(&f, &bits, sizeof f);
    return (double)f;
  }
  if (len == 8) {
    uint64_t bits = ebml_uint(p, 8);
    double d;
    memcpy(&d, &bits, sizeof d);
    return d;
  }
  return 0;
}

// Whether an id is one of the segment's own children, which is where a
// cluster of unknown size ends.
static bool ebml_top_level(uint32_t id) {
  switch (id) {
    case EBML_CLUSTER: case EBML_CUES: case EBML_TAGS: case EBML_INFO: case EBML_TRACKS:
    case EBML_SEEK_HEAD: case EBML_CHAPTERS: case EBML_ATTACHMENTS: return true;
    default: return false;
  }
}

typedef struct {
  uint64_t number;
  uint64_t type;
  char codec[32];
  bool has_codec;
  const uint8_t *private_data;
  size_t private_len;
  uint64_t delay_ns;
  uint64_t default_duration_ns;
  double rate;
  double output_rate;
  uint64_t channels;
  uint64_t bit_depth;
  int32_t encodings;
  uint64_t encoding_type;
  uint64_t encoding_scope;
  uint64_t compression;
  const uint8_t *strip;
  size_t strip_len;
} WebmTrack;

typedef struct {
  size_t at, len;
  int64_t discard_ns;
  // What FFmpeg says the packet lasts, in `timestamp_scale` ticks: its share
  // of the block's duration, or zero where the block has none.
  int64_t duration;
} WebmFrame;

typedef struct {
  WebmTrack track;
  bool found;
  // What the frames' offsets are into: the file, or a copy of the frames
  // with their stripped header put back.
  const uint8_t *base;
  uint8_t *restored;
  uint8_t *restored_private;
  WebmFrame *frames;
  int32_t count, room;
  int64_t discard_ns;
  uint64_t timestamp_scale;
  // The segment's `Duration` in ticks, zero where it has none.
  double duration;
} Webm;

static void webm_free(Webm *w) {
  free(w->frames);
  free(w->restored);
  free(w->restored_private);
}

static bool webm_frame(Webm *w, size_t at, size_t len, int64_t discard_ns, int64_t duration) {
  if (w->count == w->room) {
    int32_t room = w->room ? w->room * 2 : 64;
    WebmFrame *grown = realloc(w->frames, (size_t)room * sizeof *grown);
    if (!grown) return false;
    w->frames = grown;
    w->room = room;
  }
  w->frames[w->count++] = (WebmFrame){at, len, discard_ns, duration};
  return true;
}

// A block's frames, as its lacing lays them out: none, Xiph's, fixed, or
// EBML's, whose sizes after the first are signed differences. Each frame
// carries the block's padding, as each packet FFmpeg makes of a lace does,
// and its share of the block's duration, the track's default one per frame
// where the block gives none.
static bool webm_block(const uint8_t *b, size_t at, size_t end, Webm *w, int64_t discard_ns, uint64_t duration) {
  uint64_t track = 0;
  if (!ebml_vint(b, end, &at, &track, NULL, NULL) || at + 3 > end) return false;
  if (!w->found || track != w->track.number) return true;
  const uint8_t flags = b[at + 2];
  at += 3;
  const int32_t lacing = (flags >> 1) & 3;
  const int32_t laces = lacing == 0 ? 1 : at < end ? b[at] + 1 : 1;
  const uint64_t scale = w->timestamp_scale ? w->timestamp_scale : 1000000;
  if (!duration && w->track.default_duration_ns) duration = w->track.default_duration_ns * (uint64_t)laces / scale;
  if (duration > INT64_MAX) duration = INT64_MAX;
  if (lacing == 0) {
    if (!webm_frame(w, at, end - at, discard_ns, (int64_t)duration)) return false;
  } else {
    if (at >= end) return false;
    const int32_t count = b[at++] + 1;
    size_t sizes[256];
    size_t total = 0;
    if (lacing == 1) {
      for (int32_t i = 0; i < count - 1; i++) {
        size_t size = 0;
        for (;;) {
          if (at >= end) return false;
          const uint8_t v = b[at++];
          size += v;
          if (v != 255) break;
        }
        sizes[i] = size;
        total += size;
      }
    } else if (lacing == 3) {
      uint64_t first = 0;
      if (!ebml_vint(b, end, &at, &first, NULL, NULL)) return false;
      sizes[0] = (size_t)first;
      total = sizes[0];
      for (int32_t i = 1; i < count - 1; i++) {
        uint64_t raw = 0;
        int32_t width = 0;
        if (!ebml_vint(b, end, &at, &raw, &width, NULL)) return false;
        const int64_t bias = ((int64_t)1 << (7 * width - 1)) - 1;
        const int64_t size = (int64_t)sizes[i - 1] + (int64_t)raw - bias;
        if (size < 0) return false;
        sizes[i] = (size_t)size;
        total += sizes[i];
      }
    } else {
      const size_t each = (end - at) / (size_t)count;
      for (int32_t i = 0; i < count - 1; i++) sizes[i] = each;
      total = each * (size_t)(count - 1);
    }
    if (at + total > end) return false;
    sizes[count - 1] = end - at - total;
    for (int32_t i = 0; i < count; i++) {
      const int64_t share = (int64_t)(duration * (uint64_t)(i + 1) / (uint64_t)count - duration * (uint64_t)i / (uint64_t)count);
      if (!webm_frame(w, at, sizes[i], discard_ns, share)) return false;
      at += sizes[i];
    }
  }
  if (discard_ns) w->discard_ns = discard_ns;
  return true;
}

// `ContentEncodings`, of which FFmpeg applies one and ignores the element
// where there are more.
static void webm_encodings(const uint8_t *b, size_t at, size_t end, WebmTrack *t) {
  while (at < end) {
    uint32_t id = 0;
    uint64_t size = 0;
    if (!ebml_id(b, end, &at, &id) || !ebml_vint(b, end, &at, &size, NULL, NULL) || size > end - at) return;
    if (id == EBML_CONTENT_ENCODING && t->encodings++ == 0) {
      size_t in = at;
      const size_t stop = at + (size_t)size;
      while (in < stop) {
        uint32_t eid = 0;
        uint64_t esize = 0;
        if (!ebml_id(b, stop, &in, &eid) || !ebml_vint(b, stop, &in, &esize, NULL, NULL) || esize > stop - in) break;
        if (eid == EBML_ENCODING_SCOPE) t->encoding_scope = ebml_uint(b + in, esize);
        else if (eid == EBML_ENCODING_TYPE) t->encoding_type = ebml_uint(b + in, esize);
        else if (eid == EBML_COMPRESSION) {
          size_t c = in;
          const size_t cstop = in + (size_t)esize;
          while (c < cstop) {
            uint32_t cid = 0;
            uint64_t csize = 0;
            if (!ebml_id(b, cstop, &c, &cid) || !ebml_vint(b, cstop, &c, &csize, NULL, NULL) || csize > cstop - c) break;
            if (cid == EBML_COMPRESSION_ALGO) t->compression = ebml_uint(b + c, csize);
            else if (cid == EBML_COMPRESSION_SETTINGS) {
              t->strip = b + c;
              t->strip_len = (size_t)csize;
            }
            c += csize;
          }
        }
        in += esize;
      }
    }
    at += size;
  }
}

// A `TrackEntry` with the defaults FFmpeg's syntax table gives what it
// leaves out: 8000 Hz, one channel, and an encoding that is zlib over the
// frames.
static void webm_track(const uint8_t *b, size_t at, size_t end, Webm *w) {
  WebmTrack t = {.rate = 8000.0, .channels = 1, .encoding_scope = 1};
  while (at < end) {
    uint32_t id = 0;
    uint64_t size = 0;
    bool unknown = false;
    if (!ebml_id(b, end, &at, &id) || !ebml_vint(b, end, &at, &size, NULL, &unknown) || unknown || size > end - at) return;
    const uint8_t *p = b + at;
    switch (id) {
      case EBML_TRACK_NUMBER: t.number = ebml_uint(p, size); break;
      case EBML_TRACK_TYPE: t.type = ebml_uint(p, size); break;
      case EBML_CODEC_ID: {
        const size_t len = size < sizeof t.codec - 1 ? (size_t)size : sizeof t.codec - 1;
        memcpy(t.codec, p, len);
        t.codec[len] = 0;
        t.has_codec = true;
        break;
      }
      case EBML_CODEC_PRIVATE: t.private_data = p; t.private_len = (size_t)size; break;
      case EBML_CODEC_DELAY: t.delay_ns = ebml_uint(p, size); break;
      case EBML_DEFAULT_DURATION: t.default_duration_ns = ebml_uint(p, size); break;
      case EBML_CONTENT_ENCODINGS: webm_encodings(b, at, at + (size_t)size, &t); break;
      case EBML_AUDIO: {
        size_t in = at;
        while (in < at + size) {
          uint32_t aid = 0;
          uint64_t asize = 0;
          if (!ebml_id(b, at + size, &in, &aid) || !ebml_vint(b, at + size, &in, &asize, NULL, NULL) || asize > at + size - in) break;
          if (aid == EBML_RATE) t.rate = ebml_float(b + in, asize);
          else if (aid == EBML_OUTPUT_RATE) t.output_rate = ebml_float(b + in, asize);
          else if (aid == EBML_CHANNELS) t.channels = ebml_uint(b + in, asize);
          else if (aid == EBML_BIT_DEPTH) t.bit_depth = ebml_uint(b + in, asize);
          in += asize;
        }
        break;
      }
      default: break;
    }
    at += size;
  }
  // FFmpeg passes over a track with no codec, or an audio track whose codec
  // is not an audio one, and Chrome takes the first audio stream left.
  if (t.type == 2 && t.has_codec && t.codec[0] == 'A' && !w->found) {
    if (t.rate < 0 || t.rate > INT32_MAX || isnan(t.rate)) t.rate = 8000;
    if (t.output_rate == 0) t.output_rate = t.rate;
    w->track = t;
    w->found = true;
  }
}

// Header stripping put back: the settings' bytes before every frame and,
// where its scope says so, before `CodecPrivate`.
static bool webm_restore(Webm *w, const uint8_t *b) {
  w->base = b;
  WebmTrack *t = &w->track;
  if (t->encodings != 1 || t->encoding_type != 0 || t->compression != 3 || !t->strip_len) return true;
  if ((t->encoding_scope & 2) && t->private_len) {
    w->restored_private = malloc(t->strip_len + t->private_len);
    if (!w->restored_private) return false;
    memcpy(w->restored_private, t->strip, t->strip_len);
    memcpy(w->restored_private + t->strip_len, t->private_data, t->private_len);
    t->private_data = w->restored_private;
    t->private_len += t->strip_len;
  }
  if (!(t->encoding_scope & 1)) return true;
  size_t total = 0;
  for (int32_t i = 0; i < w->count; i++) total += t->strip_len + w->frames[i].len;
  w->restored = malloc(total ? total : 1);
  if (!w->restored) return false;
  size_t at = 0;
  for (int32_t i = 0; i < w->count; i++) {
    memcpy(w->restored + at, t->strip, t->strip_len);
    memcpy(w->restored + at + t->strip_len, b + w->frames[i].at, w->frames[i].len);
    w->frames[i].at = at;
    w->frames[i].len += t->strip_len;
    at += w->frames[i].len;
  }
  w->base = w->restored;
  return true;
}

static bool webm_read(const uint8_t *b, size_t n, Webm *w) {
  size_t at = 0;
  uint32_t id = 0;
  uint64_t size = 0;
  bool unknown = false;
  // The EBML header, then the segment, whose size may be unknown.
  if (!ebml_id(b, n, &at, &id) || id != 0x1A45DFA3 || !ebml_vint(b, n, &at, &size, NULL, NULL) || size > n - at) return false;
  at += size;
  if (!ebml_id(b, n, &at, &id) || id != EBML_SEGMENT || !ebml_vint(b, n, &at, &size, NULL, &unknown)) return false;
  const size_t segment_end = unknown || size > n - at ? n : at + (size_t)size;
  while (at < segment_end) {
    if (!ebml_id(b, segment_end, &at, &id) || !ebml_vint(b, segment_end, &at, &size, NULL, &unknown)) break;
    const size_t end = unknown || size > segment_end - at ? segment_end : at + (size_t)size;
    if (id == EBML_TRACKS) {
      size_t in = at;
      while (in < end) {
        uint32_t tid = 0;
        uint64_t tsize = 0;
        if (!ebml_id(b, end, &in, &tid) || !ebml_vint(b, end, &in, &tsize, NULL, NULL) || tsize > end - in) break;
        if (tid == EBML_TRACK) webm_track(b, in, in + (size_t)tsize, w);
        in += tsize;
      }
      at = end;
    } else if (id == EBML_CLUSTER) {
      size_t in = at;
      while (in < end) {
        const size_t element = in;
        uint32_t cid = 0;
        uint64_t csize = 0;
        bool cunknown = false;
        if (!ebml_id(b, end, &in, &cid)) break;
        if (unknown && ebml_top_level(cid)) {
          in = element;
          break;
        }
        if (!ebml_vint(b, end, &in, &csize, NULL, &cunknown) || cunknown || csize > end - in) {
          in = end;
          break;
        }
        if (cid == EBML_SIMPLE_BLOCK) {
          if (!webm_block(b, in, in + (size_t)csize, w, 0, 0)) return false;
        } else if (cid == EBML_BLOCK_GROUP) {
          size_t g = in;
          const size_t gend = in + (size_t)csize;
          size_t block_at = 0, block_end = 0;
          int64_t discard = 0;
          uint64_t duration = 0;
          while (g < gend) {
            uint32_t gid = 0;
            uint64_t gsize = 0;
            if (!ebml_id(b, gend, &g, &gid) || !ebml_vint(b, gend, &g, &gsize, NULL, NULL) || gsize > gend - g) break;
            if (gid == EBML_BLOCK) {
              block_at = g;
              block_end = g + (size_t)gsize;
            } else if (gid == EBML_DISCARD_PADDING) {
              discard = ebml_sint(b + g, gsize);
            } else if (gid == EBML_BLOCK_DURATION) {
              duration = ebml_uint(b + g, gsize);
            }
            g += gsize;
          }
          if (block_end && !webm_block(b, block_at, block_end, w, discard, duration)) return false;
        }
        in += csize;
      }
      at = unknown ? in : end;
    } else if (id == EBML_INFO) {
      size_t in = at;
      while (in < end) {
        uint32_t iid = 0;
        uint64_t isize = 0;
        if (!ebml_id(b, end, &in, &iid) || !ebml_vint(b, end, &in, &isize, NULL, NULL) || isize > end - in) break;
        if (iid == EBML_TIMESTAMP_SCALE) w->timestamp_scale = ebml_uint(b + in, isize);
        else if (iid == EBML_DURATION) w->duration = ebml_float(b + in, isize);
        in += isize;
      }
      at = end;
    } else {
      at = end;
    }
  }
  return w->found && webm_restore(w, b);
}


// Nanoseconds as samples at `rate`, rounded half away from zero, which is
// `av_rescale_q`'s default.
static int64_t ns_samples(int64_t ns, double rate) {
  const double v = (double)ns * rate / 1e9;
  return (int64_t)(v < 0 ? v - 0.5 : v + 0.5);
}

// Vorbis in Matroska, decoded by writing its packets back out as the Ogg stream
// stb_vorbis reads: the identification header on a page of its own, the other
// two on the next, and a page a packet after them. Every page's checksum is
// made, since a reader may check it.
static uint32_t ogg_crc(const uint8_t *p, size_t len) {
  static uint32_t table[256];
  static bool ready = false;
  if (!ready) {
    for (uint32_t i = 0; i < 256; i++) {
      uint32_t r = i << 24;
      for (int k = 0; k < 8; k++) r = r & 0x80000000u ? (r << 1) ^ 0x04c11db7u : r << 1;
      table[i] = r;
    }
    ready = true;
  }
  uint32_t crc = 0;
  for (size_t i = 0; i < len; i++) crc = (crc << 8) ^ table[((crc >> 24) ^ p[i]) & 0xff];
  return crc;
}

static bool ogg_page_out(OggStream *out, uint32_t sequence, int64_t granule, uint8_t flags, const uint8_t *const *packets,
                         const size_t *lens, int32_t count) {
  uint8_t lacing[255];
  int32_t segments = 0;
  size_t body = 0;
  for (int32_t i = 0; i < count; i++) {
    size_t left = lens[i];
    for (;;) {
      if (segments == 255) return false;
      const uint8_t v = left >= 255 ? 255 : (uint8_t)left;
      lacing[segments++] = v;
      if (v < 255) break;
      left -= 255;
    }
    body += lens[i];
  }
  uint8_t header[27];
  memcpy(header, "OggS", 4);
  header[4] = 0;
  header[5] = flags;
  for (int i = 0; i < 8; i++) header[6 + i] = (uint8_t)((uint64_t)granule >> (8 * i));
  memset(header + 14, 0x5a, 4);
  for (int i = 0; i < 4; i++) header[18 + i] = (uint8_t)(sequence >> (8 * i));
  memset(header + 22, 0, 4);
  header[26] = (uint8_t)segments;
  const size_t start = out->len;
  if (!ogg_append(out, header, 27) || !ogg_append(out, lacing, (size_t)segments)) return false;
  for (int32_t i = 0; i < count; i++)
    if (!ogg_append(out, packets[i], lens[i])) return false;
  const uint32_t crc = ogg_crc(out->bytes + start, 27 + (size_t)segments + body);
  for (int i = 0; i < 4; i++) out->bytes[start + 22 + (size_t)i] = (uint8_t)(crc >> (8 * i));
  return true;
}

// Vorbis from its three headers under Xiph lacing, which is how Matroska's
// `CodecPrivate` and an MP4's decoder configuration both hold them, and its
// packets. `durations`, where given, is what FFmpeg's decoder answers for
// each packet, and `*total` their sum, which is how far into what
// stb_vorbis decodes FFmpeg's samples reach.
static bool xiph_vorbis(const uint8_t *p, size_t left, const uint8_t *base, const WebmFrame *frames, int32_t count,
                        Pcm *out, int32_t *durations, int64_t *total_out) {
  if (!p || left < 3 || p[0] != 2) return false;
  size_t at = 1;
  size_t sizes[3];
  for (int32_t i = 0; i < 2; i++) {
    size_t size = 0;
    for (;;) {
      if (at >= left) return false;
      const uint8_t v = p[at++];
      size += v;
      if (v != 255) break;
    }
    sizes[i] = size;
  }
  if (at + sizes[0] + sizes[1] > left) return false;
  sizes[2] = left - at - sizes[0] - sizes[1];
  const uint8_t *headers[3] = {p + at, p + at + sizes[0], p + at + sizes[0] + sizes[1]};
  if (sizes[0] < 30 || headers[0][0] != 1) return false;
  VorbisParse v = {0};
  v.blocksize[0] = 1 << (headers[0][28] & 0xf);
  v.blocksize[1] = 1 << (headers[0][28] >> 4);
  if (!vorbis_parse_setup(&v, headers[2], sizes[2])) return false;
  v.previous = v.blocksize[0];

  // No page says where it is, which is the granule of all bits set: a
  // position stb_vorbis would believe would have it trim the last packet.
  OggStream ogg = {0};
  bool ok = ogg_page_out(&ogg, 0, 0, 2, headers, sizes, 1) && ogg_page_out(&ogg, 1, 0, 0, headers + 1, sizes + 1, 2);
  int64_t total = 0;
  for (int32_t i = 0; ok && i < count; i++) {
    const uint8_t *packet = base + frames[i].at;
    const size_t len = frames[i].len;
    const int32_t d = len ? vorbis_duration(&v, packet[0]) : 0;
    if (d > 0) total += d;
    if (durations) durations[i] = d > 0 ? d : 0;
    ok = ogg_page_out(&ogg, (uint32_t)i + 2, -1, i == count - 1 ? 4 : 0, &packet, &len, 1);
  }
  if (!ok || ogg.len > INT32_MAX) {
    ogg_stream_free(&ogg);
    return false;
  }
  int error = 0;
  stb_vorbis *dec = stb_vorbis_open_memory(ogg.bytes, (int)ogg.len, &error, NULL);
  if (!dec) {
    ogg_stream_free(&ogg);
    return false;
  }
  const stb_vorbis_info info = stb_vorbis_get_info(dec);
  ok = info.channels >= 1 && info.channels <= AUDIO_MAX_CHANNELS;
  out->channels = info.channels;
  out->rate = info.sample_rate;
  while (ok) {
    int channels = 0;
    float **frame = NULL;
    const int got = stb_vorbis_get_frame_float(dec, &channels, &frame);
    if (got <= 0) break;
    if (!pcm_reserve(out, out->frames + got)) {
      ok = false;
      break;
    }
    for (int32_t c = 0; c < out->channels; c++) memcpy(out->ch[c] + out->frames, frame[c], (size_t)got * sizeof(float));
    out->frames += got;
  }
  stb_vorbis_close(dec);
  ogg_stream_free(&ogg);
  *total_out = total;
  return ok;
}

static bool webm_vorbis(const Webm *w, Pcm *out) {
  int64_t total = 0;
  if (!xiph_vorbis(w->track.private_data, (size_t)w->track.private_len, w->base, w->frames, w->count, out, NULL, &total))
    return false;
  // FFmpeg's decoder answers every packet's duration, the first's included,
  // and stb_vorbis the same samples up to where its last window closes. The
  // end is measured from FFmpeg's count, which the padding is relative to.
  const int64_t front = ns_samples((int64_t)w->track.delay_ns, (double)out->rate);
  const int64_t back = w->discard_ns > 0 ? ns_samples(w->discard_ns, (double)out->rate) : 0;
  int64_t keep = total - front - back;
  if (keep > out->frames - front) keep = out->frames - front;
  if (keep < 0) keep = 0;
  pcm_trim(out, front, out->frames - front - keep);
  return true;
}

static bool webm_opus(const Webm *w, Pcm *out) {
  int32_t channels = 0, pre_skip = 0;
  OpusMSDecoder *dec = opus_open(w->track.private_data, (size_t)w->track.private_len, &channels, &pre_skip);
  if (!dec) return false;
  out->channels = channels;
  out->rate = 48000;
  float *frame = malloc((size_t)5760 * (size_t)channels * sizeof(float));
  bool ok = frame != NULL;
  for (int32_t i = 0; ok && i < w->count; i++) ok = opus_append(dec, w->base + w->frames[i].at, w->frames[i].len, frame, out);
  free(frame);
  opus_multistream_decoder_destroy(dec);
  if (!ok) return false;
  pcm_trim(out, pre_skip, w->discard_ns > 0 ? ns_samples(w->discard_ns, 48000) : 0);
  return true;
}

// ---- what Chrome trims ------------------------------------------------------------------------------
//
// `AudioDiscardHelper` as a decode through Chrome's FFmpeg decoder meets it,
// one decoded packet at a time. The codec's delay, which is the track's
// `CodecDelay`, comes off the front of the stream; a packet's padding comes
// off its own front, on the first packet only, or its end. With a delay an
// end is taken that many frames later, and where the stream stops first it
// is not taken at all, which is how a page's MP3 in Matroska keeps its
// encoder's padding.

typedef struct {
  int64_t frames;
  int64_t front;
  int64_t end;
  // The packet's duration in frames, which a whole-packet discard measures
  // itself by where the codec has a delay.
  int64_t duration;
} Buffer;

// A front discard of the whole packet: what Chrome makes of a packet FFmpeg
// marked for discard and gave no skip of its own.
#define DISCARD_WHOLE INT64_MIN

typedef struct {
  Buffer *items;
  int32_t count, room;
} Buffers;

static bool buffers_push_packet(Buffers *b, int64_t frames, int64_t front, int64_t end, int64_t duration) {
  if (b->count == b->room) {
    int32_t room = b->room ? b->room * 2 : 64;
    Buffer *grown = realloc(b->items, (size_t)room * sizeof *grown);
    if (!grown) return false;
    b->items = grown;
    b->room = room;
  }
  b->items[b->count++] = (Buffer){frames, front, end, duration};
  return true;
}

static bool buffers_push(Buffers *b, int64_t frames, int64_t front, int64_t end) {
  return buffers_push_packet(b, frames, front, end, 0);
}

// A count of frames through the microseconds a `base::TimeDelta` holds and
// back, which is the way a packet's padding reaches the helper.
static int64_t through_time(int64_t frames, int32_t rate) {
  const int64_t us = frames * 1000000 / rate;
  return (int64_t)((double)us / 1e6 * rate + 0.5);
}

typedef struct {
  int64_t delay;
  int64_t discard;
  int64_t delayed_end;
} Discard;

// Frames `from` to `to` of the `n` at `at` taken out, those after them
// closing the gap.
static void region_cut(Pcm *out, int64_t at, int64_t n, int64_t from, int64_t to) {
  if (to > n) to = n;
  if (from >= to) return;
  for (int32_t c = 0; c < out->channels; c++)
    memmove(out->ch[c] + at + from, out->ch[c] + at + to, (size_t)(n - to) * sizeof(float));
}

// `ProcessBuffers` over the `n` frames at `at`, answering how many are left;
// none where Chrome would not hand the buffer on at all.
static int64_t discard_buffer(Discard *d, Pcm *out, int64_t at, int64_t n, int64_t front, int64_t end, int64_t duration) {
  const int64_t original = n;
  if (d->discard > 0) {
    const int64_t k = d->discard < n ? d->discard : n;
    d->discard -= k;
    if (k == n) return 0;
    region_cut(out, at, n, 0, k);
    n -= k;
  }
  if (d->delayed_end > 0) {
    const int64_t from = d->delay - d->delayed_end;
    region_cut(out, at, n, from, from + d->delayed_end);
    n -= d->delayed_end < n - from ? d->delayed_end : n - from;
    d->delayed_end = 0;
  }
  if (front == DISCARD_WHOLE) front = d->delay > 0 ? duration : n;
  if (front > 0) {
    const int64_t start = d->delay > 0 ? d->delay - (original - n) : 0;
    if (start >= n) return 0;
    const int64_t k = front < n - start ? front : n - start;
    d->discard = front - k;
    if (k == n) return 0;
    region_cut(out, at, n, start, start + k);
    n -= k;
  }
  if (end > 0) {
    if (d->delay) {
      if (d->delay >= original) return 0;
      if (end >= d->delay) {
        d->discard = d->delay;
        end -= d->delay;
      } else {
        d->delayed_end = end;
        end = 0;
      }
    }
    if (end >= n) return 0;
    n -= end;
  }
  return n;
}

// The helper over every buffer `out` holds, in order, closing it up.
// Answers how many frames the last buffer it kept any of has left.
static int64_t discard_all(Pcm *out, const Buffers *buffers, int64_t delay) {
  Discard d = {delay, delay, 0};
  int64_t from = 0, to = 0, last = 0;
  for (int32_t i = 0; i < buffers->count; i++) {
    const Buffer *b = &buffers->items[i];
    int64_t n = b->frames;
    if (n > out->frames - from) n = out->frames - from;
    if (n <= 0) break;
    if (to != from)
      for (int32_t c = 0; c < out->channels; c++) memmove(out->ch[c] + to, out->ch[c] + from, (size_t)n * sizeof(float));
    const int64_t kept = discard_buffer(&d, out, to, n, b->front, b->end, b->duration);
    if (kept) last = kept;
    to += kept;
    from += n;
  }
  out->frames = to;
  return last;
}

// A packet's `DiscardPadding` as the side data FFmpeg writes of it, in
// frames at the stream's rate, and as the helper then reads it.
static void padding_of(int64_t discard_ns, int32_t rate, bool first, int64_t *front, int64_t *end) {
  *front = *end = 0;
  const int64_t samples = ns_samples(discard_ns, rate);
  if (samples > 0) *end = through_time(samples, rate);
  else if (samples < 0 && first) *front = through_time(-samples, rate);
}

// The helper's delay, `CodecDelay` at the rate FFmpeg gives the stream.
static int64_t codec_delay(const Webm *w, int32_t rate) {
  return w->track.delay_ns ? ns_samples((int64_t)w->track.delay_ns, rate) : 0;
}

// ---- AAC --------------------------------------------------------------------------------------------
//
// Chrome gives FFmpeg's AAC decoder no delay of the codec's own, the
// container's padding being all there is to take off, and then trims the
// last buffer to what the last packet says it lasts
// (`MaybeTrimAacFinalBuffer`): the packet's duration in rounded microseconds
// against the buffer's in truncated ones, and failing that the file's
// duration, where the container is not ADTS.

static const int32_t AAC_RATES[16] = {96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050,
                                      16000, 12000, 11025, 8000,  7350,  0,     0,     0};

static int64_t mp4_rescale(int64_t v, int64_t mul, int64_t div);

// One packet decoded onto `out`: the frames it made, or -1 where it did not
// decode or changed the channels or the rate, either of which ends Chrome's
// read with what came before it.
static int64_t aac_append(AacDecoder *dec, const uint8_t *p, size_t len, Pcm *out) {
  const int32_t got = tsi_aac_decode(dec, p, len);
  if (got < 0) out->unbuilt = unbuilt_named(tsi_aac_unbuilt(dec));
  if (got <= 0) return got;
  const int32_t channels = tsi_aac_channels(dec), rate = tsi_aac_rate(dec);
  if (!out->channels) {
    if (channels < 1 || channels > AUDIO_MAX_CHANNELS) return -1;
    out->channels = channels;
    out->rate = rate;
  } else if (channels != out->channels || rate != (int32_t)out->rate) {
    return -1;
  }
  if (!pcm_reserve(out, out->frames + got)) return -1;
  for (int32_t c = 0; c < channels; c++) memcpy(out->ch[c] + out->frames, tsi_aac_channel(dec, c), (size_t)got * sizeof(float));
  out->frames += got;
  return got;
}

// `MaybeTrimAacFinalBuffer` over the `last` frames `out` ends with, the last
// packet having lasted `packet_us`, and the file `duration_us` where it is
// known and the container is not ADTS, negative where not.
static void aac_trim_final(Pcm *out, int64_t last, int64_t packet_us, int64_t duration_us) {
  if (last <= 0) return;
  const int32_t rate = (int32_t)out->rate;
  if (packet_us > 0) {
    const int64_t frame_us = last * 1000000 / rate;
    if (packet_us < frame_us) {
      const int64_t keep = (int64_t)floor((double)last * ((double)packet_us / (double)frame_us));
      out->frames -= last - keep;
      return;
    }
  }
  if (duration_us < 0) return;
  const int64_t expected = (int64_t)llround((double)duration_us / 1e6 * rate);
  int64_t room = expected - (out->frames - last);
  if (room < 0) room = 0;
  if (last > room) out->frames -= last - room;
}

// ---- Matroska's codecs ------------------------------------------------------------------------------

enum {
  MKA_UNKNOWN,
  MKA_OPUS,
  MKA_VORBIS,
  MKA_FLAC,
  MKA_MP3,
  MKA_PCM_LIT,
  MKA_PCM_BIG,
  MKA_PCM_FLOAT,
  MKA_ACM,
  MKA_AAC,
  MKA_QUICKTIME,
};

// `ff_mkv_codec_tags`, which FFmpeg matches by prefix, and the two ids its
// audio parser compares whole and reads `CodecPrivate` for.
static int32_t mka_codec(const WebmTrack *t) {
  if (strcmp(t->codec, "A_MS/ACM") == 0) return t->private_len >= 14 ? MKA_ACM : MKA_UNKNOWN;
  if (strcmp(t->codec, "A_QUICKTIME") == 0) return t->private_len >= 32 ? MKA_QUICKTIME : MKA_UNKNOWN;
  static const struct {
    const char *prefix;
    int32_t codec;
  } TAGS[] = {
      {"A_AAC", MKA_AAC},
      {"A_FLAC", MKA_FLAC},
      {"A_MPEG/L3", MKA_MP3},
      {"A_OPUS", MKA_OPUS},
      {"A_PCM/FLOAT/IEEE", MKA_PCM_FLOAT},
      {"A_PCM/INT/BIG", MKA_PCM_BIG},
      {"A_PCM/INT/LIT", MKA_PCM_LIT},
      {"A_VORBIS", MKA_VORBIS},
  };
  for (size_t i = 0; i < sizeof TAGS / sizeof *TAGS; i++)
    if (strncmp(t->codec, TAGS[i].prefix, strlen(TAGS[i].prefix)) == 0) return TAGS[i].codec;
  return MKA_UNKNOWN;
}

// PCM a packet at a time, as FFmpeg's decoder takes it: the whole frames a
// packet holds, and the decode ending at one too short to hold any.
static bool mka_pcm(const Webm *w, PcmFormat f, int32_t channels, int32_t rate, Pcm *out) {
  if (channels < 1 || channels > AUDIO_MAX_CHANNELS) return false;
  out->channels = channels;
  out->rate = rate;
  const size_t stride = (size_t)pcm_width(f) * (size_t)channels;
  Buffers buffers = {0};
  bool ok = true;
  for (int32_t i = 0; ok && i < w->count; i++) {
    const size_t len = w->frames[i].len;
    if (len < stride) break;
    int64_t front, end;
    padding_of(w->frames[i].discard_ns, rate, i == 0, &front, &end);
    const int64_t frames = (int64_t)(len / stride);
    ok = pcm_append(out, f, w->base + w->frames[i].at, frames, stride) && buffers_push(&buffers, frames, front, end);
  }
  if (ok) discard_all(out, &buffers, codec_delay(w, rate));
  free(buffers.items);
  return ok;
}

// `A_PCM/...`, whose `BitDepth` picks among the decoders the id names.
static bool mka_pcm_track(const Webm *w, int32_t codec, Pcm *out) {
  const uint64_t depth = w->track.bit_depth;
  PcmFormat f;
  if (codec == MKA_PCM_FLOAT) {
    // Sixty-four bits is `pcm_f64le`, which Chrome does not allow.
    if (depth == 64) return false;
    f = PCM_F32LE;
  } else if (codec == MKA_PCM_LIT) {
    f = depth == 8 ? PCM_U8 : depth == 24 ? PCM_S24LE : depth == 32 ? PCM_S32LE : PCM_S16LE;
  } else {
    // Big-endian 32-bit is `pcm_s32be`, which Chrome does not allow either.
    if (depth == 32) return false;
    f = depth == 8 ? PCM_U8 : depth == 24 ? PCM_S24BE : PCM_S16BE;
  }
  if (w->track.channels > AUDIO_MAX_CHANNELS) return false;
  return mka_pcm(w, f, (int32_t)w->track.channels, (int32_t)w->track.output_rate, out);
}

// `A_MS/ACM`: a `WAVEFORMATEX` in `CodecPrivate`, read as FFmpeg's
// `ff_get_wav_header` reads one, whose channel count stands and whose rate
// the track's replaces.
static bool mka_acm(const Webm *w, Pcm *out) {
  const uint8_t *p = w->track.private_data;
  const size_t len = w->track.private_len;
  int32_t format = le16(p);
  const int32_t channels = le16(p + 2);
  const int32_t bits = len >= 16 ? le16(p + 14) : 8;
  if (format == WAV_EXTENSIBLE && !extensible(p, (uint32_t)len, len, &format, bits)) return false;
  PcmFormat f;
  if (!wave_format(format, bits, &f)) return false;
  return mka_pcm(w, f, channels ? channels : (int32_t)w->track.channels, (int32_t)w->track.output_rate, out);
}

// The frames a FLAC frame header says its block holds.
static int64_t flac_block_frames(const uint8_t *p, size_t len) {
  if (len < 5 || p[0] != 0xff || (p[1] & 0xfe) != 0xf8) return -1;
  const int32_t code = p[2] >> 4;
  size_t at = 4;
  int32_t extra = 0;
  for (uint8_t lead = p[4]; lead & 0x80; lead = (uint8_t)(lead << 1)) extra++;
  at += extra ? (size_t)extra : 1;
  if (code == 1) return 192;
  if (code >= 2 && code <= 5) return 576 << (code - 2);
  if (code >= 8) return 256 << (code - 8);
  if (code == 6 && at < len) return p[at] + 1;
  if (code == 7 && at + 1 < len) return (p[at] << 8 | p[at + 1]) + 1;
  return -1;
}

// FLAC's frames behind the `CodecPrivate` metadata, as a native stream
// dr_flac reads. The stream's length in `STREAMINFO` is cleared, since
// FFmpeg decodes every packet whatever it says.
static bool mka_flac(const Webm *w, Pcm *out) {
  static const uint8_t HEADER[8] = {'f', 'L', 'a', 'C', 0x80, 0x00, 0x00, 0x22};
  const uint8_t *p = w->track.private_data;
  size_t plen = w->track.private_len;
  const bool bare = plen == 34;
  if (!bare && (plen < 42 || memcmp(p, "fLaC", 4) != 0 || (p[4] & 0x7f) != 0)) return false;
  size_t total = (bare ? 8 : 0) + plen;
  for (int32_t i = 0; i < w->count; i++) total += w->frames[i].len;
  uint8_t *stream = malloc(total);
  if (!stream) return false;
  size_t at = 0;
  if (bare) {
    memcpy(stream, HEADER, 8);
    at = 8;
  }
  memcpy(stream + at, p, plen);
  stream[at + (bare ? 0 : 8) + 13] &= 0xf0;
  memset(stream + at + (bare ? 0 : 8) + 14, 0, 4);
  at += plen;
  Buffers buffers = {0};
  bool ok = true;
  for (int32_t i = 0; ok && i < w->count; i++) {
    const uint8_t *frame = w->base + w->frames[i].at;
    memcpy(stream + at, frame, w->frames[i].len);
    at += w->frames[i].len;
    int64_t front, end;
    padding_of(w->frames[i].discard_ns, (int32_t)w->track.output_rate, i == 0, &front, &end);
    const int64_t frames = flac_block_frames(frame, w->frames[i].len);
    ok = frames < 0 || buffers_push(&buffers, frames, front, end);
  }
  ok = ok && decode_flac(stream, total, out);
  free(stream);
  if (ok) discard_all(out, &buffers, codec_delay(w, (int32_t)out->rate));
  free(buffers.items);
  return ok;
}

// MP3 a frame at a time over the packets laid end to end, which is what
// FFmpeg's parser makes of them: a packet's padding goes to the first frame
// that starts in it. No LAME tag is read, since FFmpeg's decoder reads none.
static bool mka_mp3(const Webm *w, Pcm *out) {
  size_t total = 0;
  for (int32_t i = 0; i < w->count; i++) total += w->frames[i].len;
  uint8_t *stream = malloc(total ? total : 1);
  size_t *starts = malloc((size_t)(w->count + 1) * sizeof *starts);
  drmp3dec *dec = malloc(sizeof *dec);
  float *pcm = malloc(sizeof(float) * DRMP3_MAX_SAMPLES_PER_FRAME);
  Buffers buffers = {0};
  bool ok = stream && starts && dec && pcm;
  if (ok) {
    size_t at = 0;
    for (int32_t i = 0; i < w->count; i++) {
      starts[i] = at;
      memcpy(stream + at, w->base + w->frames[i].at, w->frames[i].len);
      at += w->frames[i].len;
    }
    starts[w->count] = at;
    drmp3dec_init(dec);
  }
  size_t at = 0;
  int32_t packet = 0, padded = -1;
  while (ok && at < total) {
    drmp3dec_frame_info info = {0};
    const int got = drmp3dec_decode_frame(dec, stream + at, (int)(total - at > INT32_MAX ? INT32_MAX : total - at), pcm, &info);
    if (info.frame_bytes <= 0) break;
    const size_t frame_start = at;
    at += (size_t)info.frame_bytes;
    if (got <= 0) continue;
    if (out->channels == 0) {
      if (info.channels < 1 || info.channels > 2) {
        ok = false;
        break;
      }
      out->channels = info.channels;
      out->rate = info.sample_rate;
    }
    while (packet + 1 < w->count && starts[packet + 1] <= frame_start) packet++;
    int64_t front = 0, end = 0;
    if (packet != padded) {
      padded = packet;
      padding_of(w->frames[packet].discard_ns, (int32_t)out->rate, packet == 0, &front, &end);
    }
    ok = pcm_reserve(out, out->frames + got) && buffers_push(&buffers, got, front, end);
    for (int f = 0; ok && f < got; f++)
      for (int32_t c = 0; c < out->channels; c++)
        out->ch[c][out->frames + f] = pcm[(size_t)f * (size_t)info.channels + (size_t)(c < info.channels ? c : 0)];
    if (ok) out->frames += got;
  }
  if (ok && out->frames) discard_all(out, &buffers, codec_delay(w, (int32_t)out->rate));
  free(stream);
  free(starts);
  free(dec);
  free(pcm);
  free(buffers.items);
  return ok && out->frames > 0;
}

// AAC with `CodecPrivate` as its configuration or, where there is none, the
// two bytes FFmpeg makes of the codec id's profile, the track's rate and its
// channels, and three more naming the output rate for `/SBR`. A packet
// lasts its block's share of the block's duration or, with none, the frame
// in whole ticks, rounded down.
static bool mka_aac(const Webm *w, Pcm *out) {
  const WebmTrack *t = &w->track;
  uint8_t made[5];
  const uint8_t *config = t->private_data;
  size_t config_len = t->private_len;
  if (!config_len) {
    static const char *const PROFILES[3] = {"MAIN", "LC", "SSR"};
    int32_t profile = 0;
    while (profile < 3 && !strstr(t->codec, PROFILES[profile])) profile++;
    int32_t index = 0;
    while (index < 16 && AAC_RATES[index] != (int32_t)t->rate) index++;
    made[0] = (uint8_t)((profile + 1) << 3 | (index & 0x0e) >> 1);
    made[1] = (uint8_t)((index & 1) << 7 | (uint8_t)(t->channels << 3));
    config_len = 2;
    if (strstr(t->codec, "SBR")) {
      index = 0;
      while (index < 16 && AAC_RATES[index] != (int32_t)t->output_rate) index++;
      made[2] = 0x56;
      made[3] = 0xe5;
      made[4] = (uint8_t)(0x80 | index << 3);
      config_len = 5;
    }
    config = made;
  }
  AacDecoder *dec = tsi_aac_open(config, config_len, (int32_t)t->rate, (int32_t)t->channels);
  if (!dec) return false;
  Buffers buffers = {0};
  bool ok = true, ended = true;
  int64_t frame_size = 0, duration = 0;
  for (int32_t i = 0; ok && i < w->count; i++) {
    duration = w->frames[i].duration;
    const int64_t got = aac_append(dec, w->base + w->frames[i].at, w->frames[i].len, out);
    if (got < 0) {
      ended = false;
      break;
    }
    if (!got) continue;
    if (!frame_size) frame_size = got;
    int64_t front, end;
    padding_of(w->frames[i].discard_ns, (int32_t)out->rate, i == 0, &front, &end);
    ok = buffers_push(&buffers, got, front, end);
  }
  tsi_aac_close(dec);
  if (ok && out->frames) {
    const int64_t last = discard_all(out, &buffers, 0);
    const int64_t scale = w->timestamp_scale ? (int64_t)w->timestamp_scale : 1000000;
    if (!duration) duration = frame_size * 1000000000 / ((int64_t)out->rate * scale);
    const int64_t duration_us = w->duration > 0 ? (int64_t)(w->duration * (double)scale * 1000 / 1000000) : -1;
    if (ended) aac_trim_final(out, last, mp4_rescale(duration, scale, 1000), duration_us);
  }
  free(buffers.items);
  return ok && out->frames > 0;
}

// `A_QUICKTIME`: a QuickTime sound description in `CodecPrivate`, whose
// fourcc FFmpeg looks up in its QuickTime audio tags, the first match
// winning, with the track's channels and rate. What a page decodes of those
// is PCM and MP3; the rest have no decoder in Chrome's FFmpeg or no
// configuration a sound description can give them.
static bool mka_quicktime(const Webm *w, Pcm *out) {
  // Every fourcc in `ff_codec_movaudio_tags`, as it sits in memory.
  static const char KNOWN[][5] = {
      "mp4a", "apac", "ac-3", "sac3", "ac-4", "ima4", "alac", "samr", "sawb", "dtsc", "dtsh", "dtsl", "dtse",
      "DTS ", "ec-3", "vdva", "dvca", "agsm", "ilbc", "MAC3", "MAC6", ".mp1", ".mp2", ".mp3", "mp3 ", "U\0sm",
      "nmos", "NELL", "alaw", "fl32", "fl64", "ulaw", "twos", "sowt", "lpcm", "in24", "42ni", "in32", "23ni",
      "raw ", "NONE", "Qclp", "Qclq", "sqcp", "QDM2", "QDMC", "spex", "SPXN", "sevc", "ssmv", "fLaC", "mlpa",
      "Opus", "mhm1",
  };
  const uint8_t *p = w->track.private_data;
  // A description that starts with its fourcc rather than its size is read
  // as though the size were in front of it.
  bool shifted = false;
  for (size_t i = 0; i < sizeof KNOWN / sizeof *KNOWN; i++)
    if (memcmp(p, KNOWN[i], 4) == 0) shifted = true;
  const uint8_t *fourcc = shifted ? p : p + 4;
  const uint8_t *size_at = p + (shifted ? 22 : 26);
  const int32_t sample_size = size_at[0] << 8 | size_at[1];
  static const uint8_t ZERO[4] = {0, 0, 0, 0};
  if (memcmp(fourcc, ZERO, 4) == 0) fourcc = (const uint8_t *)(sample_size == 8 ? "raw " : sample_size == 16 ? "twos" : "");
  if (!fourcc[0]) return false;
  // Eight-bit `twos` and `sowt` are `pcm_s8`, which Chrome's FFmpeg has no
  // decoder for.
  if ((memcmp(fourcc, "twos", 4) == 0 || memcmp(fourcc, "sowt", 4) == 0) && sample_size == 8) return false;
  if (memcmp(fourcc, ".mp3", 4) == 0 || memcmp(fourcc, "mp3 ", 4) == 0 || memcmp(fourcc, "U\0sm", 4) == 0)
    return mka_mp3(w, out);
  static const struct {
    char fourcc[5];
    PcmFormat format;
  } PCM[] = {
      {"twos", PCM_S16BE}, {"sowt", PCM_S16LE}, {"lpcm", PCM_S16BE}, {"in24", PCM_S24BE}, {"42ni", PCM_S24LE},
      {"raw ", PCM_U8},    {"NONE", PCM_U8},    {"alaw", PCM_ALAW},  {"ulaw", PCM_MULAW},
  };
  for (size_t i = 0; i < sizeof PCM / sizeof *PCM; i++)
    if (memcmp(fourcc, PCM[i].fourcc, 4) == 0) {
      if (w->track.channels > AUDIO_MAX_CHANNELS) return false;
      return mka_pcm(w, PCM[i].format, (int32_t)w->track.channels, (int32_t)w->track.output_rate, out);
    }
  return false;
}

static bool decode_webm(const uint8_t *b, size_t n, Pcm *out) {
  Webm w = {0};
  bool ok = webm_read(b, n, &w) && w.count > 0;
  if (ok) {
    switch (mka_codec(&w.track)) {
      case MKA_OPUS: ok = webm_opus(&w, out); break;
      case MKA_VORBIS: ok = webm_vorbis(&w, out); break;
      case MKA_FLAC: ok = mka_flac(&w, out); break;
      case MKA_MP3: ok = mka_mp3(&w, out); break;
      case MKA_PCM_LIT:
      case MKA_PCM_BIG:
      case MKA_PCM_FLOAT: ok = mka_pcm_track(&w, mka_codec(&w.track), out); break;
      case MKA_ACM: ok = mka_acm(&w, out); break;
      case MKA_AAC: ok = mka_aac(&w, out); break;
      case MKA_QUICKTIME: ok = mka_quicktime(&w, out); break;
      default: ok = false; break;
    }
  }
  webm_free(&w);
  return ok;
}

// ---- MP4 and QuickTime ------------------------------------------------------------------------------
//
// FFmpeg's `mov` demuxer as Chrome's decode meets it. The first audio track's
// sample table becomes packets, a raw PCM track's in runs of at most 1024
// frames; its edit list is applied as `mov_fix_index` applies one, marking the
// packets before the edit for discard and counting what of the first one kept
// is to be skipped; and a fragmented file's `trun` samples follow. The first
// packet carries the skip and the last what runs past the edit's end, as
// `read_frame_internal` hands them over, and Chrome's `AudioDiscardHelper`
// takes both off with the codec's delay, which is the skip again.

#define FOURCC(a, b, c, d) ((uint32_t)(a) << 24 | (uint32_t)(b) << 16 | (uint32_t)(c) << 8 | (uint32_t)(d))

static uint16_t be16(const uint8_t *p) { return (uint16_t)(p[0] << 8 | p[1]); }
static uint32_t be32(const uint8_t *p) {
  return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | (uint32_t)p[3];
}
static uint64_t be64(const uint8_t *p) { return (uint64_t)be32(p) << 32 | be32(p + 4); }

// One box at `*at` before `end`: its type and where its body is. A size of
// zero runs to the end of what holds the box, and one of one is the 64-bit
// size after the type.
static bool mp4_box(const uint8_t *b, size_t end, size_t *at, uint32_t *type, size_t *body, size_t *body_end) {
  if (*at + 8 > end) return false;
  uint64_t size = be32(b + *at);
  *type = be32(b + *at + 4);
  size_t header = 8;
  if (size == 1) {
    if (*at + 16 > end) return false;
    size = be64(b + *at + 8);
    header = 16;
  } else if (size == 0) {
    size = end - *at;
  }
  if (size < header || size > end - *at) return false;
  *body = *at + header;
  *body_end = *at + (size_t)size;
  *at = *body_end;
  return true;
}

enum { MP4_NONE, MP4_AAC, MP4_MP3, MP4_OPUS, MP4_FLAC, MP4_VORBIS, MP4_PCM, MP4_REFUSED };

typedef struct {
  size_t at;
  uint32_t size;
  int64_t ts;
  int64_t duration;
  bool discard;
} Mp4Packet;

typedef struct {
  uint32_t id;
  uint32_t timescale;
  int64_t duration;
  int32_t codec;
  PcmFormat pcm;
  int32_t channels;
  double rate;
  uint32_t samples_per_frame;
  uint32_t bytes_per_frame;
  uint32_t frame_bytes;
  uint8_t oti;
  bool little_endian;
  const uint8_t *config;
  size_t config_len;
  const uint8_t *stts, *stsc, *stsz, *stco, *elst;
  size_t stts_len, stsc_len, stsz_len, stco_len, elst_len;
  bool co64, stz2;
  uint32_t trex_duration, trex_size;
} Mp4Track;

typedef struct {
  Mp4Track track;
  bool found;
  uint32_t movie_timescale;
  Mp4Packet *packets;
  int32_t count, room;
  bool fragmented;
  // FFmpeg's `skip_samples` and `initial_padding`, in the track's timescale
  // as FFmpeg keeps them, and the stream's duration after the edit list.
  int64_t skip;
  int64_t padding;
  int64_t duration;
  // A fragment's running decode time.
  int64_t fragment_dts;
} Mp4;

static void mp4_free(Mp4 *m) { free(m->packets); }

static bool mp4_push(Mp4 *m, Mp4Packet p) {
  if (m->count == m->room) {
    int32_t room = m->room ? m->room * 2 : 64;
    Mp4Packet *grown = realloc(m->packets, (size_t)room * sizeof *grown);
    if (!grown) return false;
    m->packets = grown;
    m->room = room;
  }
  m->packets[m->count++] = p;
  return true;
}

// A descriptor's length in `esds`: seven bits a byte, the high bit saying
// another follows, four at most.
static size_t mp4_desc_len(const uint8_t *b, size_t end, size_t *at) {
  size_t len = 0;
  for (int32_t i = 0; i < 4 && *at < end; i++) {
    const uint8_t c = b[(*at)++];
    len = len << 7 | (c & 0x7f);
    if (!(c & 0x80)) break;
  }
  return len;
}

// `ES_Descriptor` down to its decoder configuration: the object type, which
// names the codec, and the decoder-specific information after it.
static void mp4_esds(const uint8_t *b, size_t at, size_t end, Mp4Track *t) {
  at += 4;
  if (at >= end || b[at] != 0x03) return;
  at++;
  mp4_desc_len(b, end, &at);
  if (at + 3 > end) return;
  const uint8_t flags = b[at + 2];
  at += 3;
  if (flags & 0x80) at += 2;
  if (flags & 0x40) {
    if (at >= end) return;
    at += 1 + (size_t)b[at];
  }
  if (flags & 0x20) at += 2;
  if (at >= end || b[at] != 0x04) return;
  at++;
  mp4_desc_len(b, end, &at);
  if (at + 13 > end) return;
  t->oti = b[at];
  at += 13;
  if (at < end && b[at] == 0x05) {
    at++;
    size_t len = mp4_desc_len(b, end, &at);
    if (len > end - at) len = end - at;
    t->config = b + at;
    t->config_len = len;
  }
}

// `ff_mp4_obj_type` for the object types a page's decode reaches.
static int32_t mp4_object_codec(uint8_t oti) {
  switch (oti) {
    case 0x40: case 0x66: case 0x67: case 0x68: return MP4_AAC;
    case 0x69: case 0x6b: return MP4_MP3;
    case 0xdd: return MP4_VORBIS;
    default: return MP4_NONE;
  }
}

// A sample entry's children, and a QuickTime `wave` box's, which is where
// `enda` says a format is little-endian and `esds` sits behind `frma`.
static void mp4_entry_children(const uint8_t *b, size_t at, size_t end, Mp4Track *t) {
  uint32_t type;
  size_t body, body_end;
  while (mp4_box(b, end, &at, &type, &body, &body_end)) {
    switch (type) {
      case FOURCC('e', 's', 'd', 's'): mp4_esds(b, body, body_end, t); break;
      case FOURCC('w', 'a', 'v', 'e'): mp4_entry_children(b, body, body_end, t); break;
      case FOURCC('e', 'n', 'd', 'a'):
        if (body + 2 <= body_end) t->little_endian = be16(b + body) != 0;
        break;
      case FOURCC('d', 'O', 'p', 's'):
      case FOURCC('d', 'f', 'L', 'a'):
      case FOURCC('p', 'c', 'm', 'C'):
        t->config = b + body;
        t->config_len = body_end - body;
        break;
      default: break;
    }
  }
}

// `ff_mov_get_lpcm_codec_id`: an `lpcm` entry's flags and width.
static int32_t mp4_lpcm(uint32_t bits, uint32_t flags, PcmFormat *f) {
  const bool is_float = flags & 1, big = flags & 2;
  if (is_float) {
    if (bits == 32 && !big) {
      *f = PCM_F32LE;
      return MP4_PCM;
    }
    return MP4_REFUSED;
  }
  switch (bits) {
    case 8: *f = PCM_U8; return (flags & 4) ? MP4_REFUSED : MP4_PCM;
    case 16: *f = big ? PCM_S16BE : PCM_S16LE; return MP4_PCM;
    case 24: *f = big ? PCM_S24BE : PCM_S24LE; return MP4_PCM;
    case 32: *f = PCM_S32LE; return big ? MP4_REFUSED : MP4_PCM;
    default: return MP4_REFUSED;
  }
}

// The first entry of `stsd`, read as `mov_parse_stsd_audio` reads a sound
// sample description in each of its three versions, and the codec its type
// names among those a page's decode reaches: a PCM Chrome has no decoder for
// is refused, and anything else is not audio this reads.
static void mp4_stsd(const uint8_t *b, size_t at, size_t end, Mp4Track *t) {
  if (at + 16 > end) return;
  uint32_t type;
  size_t body, body_end;
  at += 8;
  if (!mp4_box(b, end, &at, &type, &body, &body_end) || body + 28 > body_end) return;
  const uint8_t *e = b + body + 8;
  const uint16_t version = be16(e);
  uint32_t bits = be16(e + 10);
  t->channels = be16(e + 8);
  t->rate = be32(e + 16) >> 16;
  size_t children = body + 8 + 20;
  uint32_t lpcm_flags = 0;
  if (version == 1 && children + 16 <= body_end) {
    t->samples_per_frame = be32(e + 20);
    t->bytes_per_frame = be32(e + 28);
    children += 16;
  } else if (version == 2 && children + 36 <= body_end) {
    uint64_t rate_bits = be64(e + 24);
    double rate;
    memcpy(&rate, &rate_bits, sizeof rate);
    t->rate = rate;
    t->channels = (int32_t)be32(e + 32);
    bits = be32(e + 40);
    lpcm_flags = be32(e + 44);
    t->bytes_per_frame = be32(e + 48);
    t->samples_per_frame = be32(e + 52);
    children += 36;
  }
  mp4_entry_children(b, children, body_end, t);
  PcmFormat f = PCM_U8;
  switch (type) {
    case FOURCC('m', 'p', '4', 'a'): t->codec = t->oti ? mp4_object_codec(t->oti) : MP4_AAC; break;
    case FOURCC('.', 'm', 'p', '3'): case FOURCC('m', 's', 0, 0x55): t->codec = MP4_MP3; break;
    case FOURCC('O', 'p', 'u', 's'): t->codec = MP4_OPUS; break;
    case FOURCC('f', 'L', 'a', 'C'): t->codec = MP4_FLAC; break;
    case FOURCC('r', 'a', 'w', ' '): case FOURCC('N', 'O', 'N', 'E'): t->codec = MP4_PCM; f = PCM_U8; break;
    case FOURCC('t', 'w', 'o', 's'): t->codec = bits == 8 ? MP4_REFUSED : MP4_PCM; f = PCM_S16BE; break;
    case FOURCC('s', 'o', 'w', 't'): t->codec = bits == 8 ? MP4_REFUSED : MP4_PCM; f = PCM_S16LE; break;
    case FOURCC('i', 'n', '2', '4'): t->codec = MP4_PCM; f = t->little_endian ? PCM_S24LE : PCM_S24BE; break;
    case FOURCC('i', 'n', '3', '2'): t->codec = t->little_endian ? MP4_PCM : MP4_REFUSED; f = PCM_S32LE; break;
    case FOURCC('f', 'l', '3', '2'): t->codec = t->little_endian ? MP4_PCM : MP4_REFUSED; f = PCM_F32LE; break;
    case FOURCC('u', 'l', 'a', 'w'): t->codec = MP4_PCM; f = PCM_MULAW; break;
    case FOURCC('a', 'l', 'a', 'w'): t->codec = MP4_PCM; f = PCM_ALAW; break;
    case FOURCC('l', 'p', 'c', 'm'): t->codec = mp4_lpcm(bits, lpcm_flags, &f); break;
    case FOURCC('i', 'p', 'c', 'm'):
    case FOURCC('f', 'p', 'c', 'm'):
      if (t->config_len >= 6) {
        const bool little = t->config[4] & 1;
        const uint32_t size = t->config[5];
        t->codec = mp4_lpcm(size, (type == FOURCC('f', 'p', 'c', 'm') ? 1 : 0) | (little ? 0 : 2), &f);
      } else {
        t->codec = MP4_REFUSED;
      }
      break;
    case FOURCC('f', 'l', '6', '4'): case FOURCC('i', 'm', 'a', '4'): case FOURCC('s', 'a', 'm', 'r'):
      t->codec = MP4_REFUSED;
      break;
    default: t->codec = MP4_NONE; break;
  }
  t->pcm = f;
  if (t->codec == MP4_PCM) t->frame_bytes = (uint32_t)pcm_width(f) * (uint32_t)(t->channels > 0 ? t->channels : 1);
}

static void mp4_stbl(const uint8_t *b, size_t at, size_t end, Mp4Track *t) {
  uint32_t type;
  size_t body, body_end;
  while (mp4_box(b, end, &at, &type, &body, &body_end)) {
    const uint8_t *p = b + body;
    const size_t len = body_end - body;
    switch (type) {
      case FOURCC('s', 't', 's', 'd'): mp4_stsd(b, body, body_end, t); break;
      case FOURCC('s', 't', 't', 's'): t->stts = p; t->stts_len = len; break;
      case FOURCC('s', 't', 's', 'c'): t->stsc = p; t->stsc_len = len; break;
      case FOURCC('s', 't', 's', 'z'): t->stsz = p; t->stsz_len = len; t->stz2 = false; break;
      case FOURCC('s', 't', 'z', '2'): t->stsz = p; t->stsz_len = len; t->stz2 = true; break;
      case FOURCC('s', 't', 'c', 'o'): t->stco = p; t->stco_len = len; t->co64 = false; break;
      case FOURCC('c', 'o', '6', '4'): t->stco = p; t->stco_len = len; t->co64 = true; break;
      default: break;
    }
  }
}

static void mp4_trak(const uint8_t *b, size_t at, size_t end, Mp4Track *t, bool *audio) {
  uint32_t type;
  size_t body, body_end;
  while (mp4_box(b, end, &at, &type, &body, &body_end)) {
    const size_t len = body_end - body;
    switch (type) {
      case FOURCC('t', 'k', 'h', 'd'):
        if (len >= 24) t->id = be32(b + body + (b[body] == 1 ? 20 : 12));
        break;
      case FOURCC('e', 'd', 't', 's'): {
        size_t inner = body, ibody, iend;
        uint32_t itype;
        while (mp4_box(b, body_end, &inner, &itype, &ibody, &iend))
          if (itype == FOURCC('e', 'l', 's', 't')) {
            t->elst = b + ibody;
            t->elst_len = iend - ibody;
          }
        break;
      }
      case FOURCC('m', 'd', 'i', 'a'):
      case FOURCC('m', 'i', 'n', 'f'):
        mp4_trak(b, body, body_end, t, audio);
        break;
      case FOURCC('m', 'd', 'h', 'd'):
        if (b[body] == 1 && len >= 32) {
          t->timescale = be32(b + body + 20);
          t->duration = (int64_t)be64(b + body + 24);
        } else if (len >= 20) {
          t->timescale = be32(b + body + 12);
          t->duration = be32(b + body + 16);
        }
        break;
      case FOURCC('h', 'd', 'l', 'r'):
        if (len >= 12 && be32(b + body + 8) == FOURCC('s', 'o', 'u', 'n')) *audio = true;
        break;
      case FOURCC('s', 't', 'b', 'l'): mp4_stbl(b, body, body_end, t); break;
      default: break;
    }
  }
}

static void mp4_moov(const uint8_t *b, size_t at, size_t end, Mp4 *m) {
  uint32_t type;
  size_t body, body_end;
  while (mp4_box(b, end, &at, &type, &body, &body_end)) {
    const size_t len = body_end - body;
    if (type == FOURCC('m', 'v', 'h', 'd') && len >= 16) {
      m->movie_timescale = be32(b + body + (b[body] == 1 ? 20 : 12));
    } else if (type == FOURCC('t', 'r', 'a', 'k') && !m->found) {
      Mp4Track t = {0};
      bool audio = false;
      mp4_trak(b, body, body_end, &t, &audio);
      if (audio && t.codec != MP4_NONE) {
        m->track = t;
        m->found = true;
      }
    } else if (type == FOURCC('m', 'v', 'e', 'x')) {
      size_t inner = body, ibody, iend;
      uint32_t itype;
      while (mp4_box(b, body_end, &inner, &itype, &ibody, &iend))
        if (itype == FOURCC('t', 'r', 'e', 'x') && iend - ibody >= 24 && m->found && be32(b + ibody + 4) == m->track.id) {
          m->track.trex_duration = be32(b + ibody + 12);
          m->track.trex_size = be32(b + ibody + 16);
        }
    }
  }
}

// The sample table as FFmpeg's `mov_build_index` lays it out: a packet a
// sample, at the sample's offset and decode time, or where every sample lasts
// one tick, a raw track's chunks cut into runs of at most 1024 frames.
static bool mp4_index(Mp4 *m) {
  const Mp4Track *t = &m->track;
  if (!t->stts || !t->stsc || !t->stsz || !t->stco || t->stts_len < 8 || t->stsc_len < 8 || t->stco_len < 8) return true;
  const uint32_t stts_count = be32(t->stts + 4), stsc_count = be32(t->stsc + 4), chunk_count = be32(t->stco + 4);
  if ((uint64_t)stts_count * 8 + 8 > t->stts_len || (uint64_t)stsc_count * 12 + 8 > t->stsc_len ||
      (uint64_t)chunk_count * (t->co64 ? 8 : 4) + 8 > t->stco_len || !stsc_count)
    return true;
  uint32_t sample_size = 0, sample_count = 0, field = 32;
  if (t->stz2) {
    if (t->stsz_len < 12) return true;
    field = t->stsz[7];
    sample_count = be32(t->stsz + 8);
    if (field != 4 && field != 8 && field != 16) return true;
    if (((uint64_t)sample_count * field + 7) / 8 + 12 > t->stsz_len) return true;
  } else {
    if (t->stsz_len < 12) return true;
    sample_size = be32(t->stsz + 4);
    sample_count = be32(t->stsz + 8);
    if (!sample_size && (uint64_t)sample_count * 4 + 12 > t->stsz_len) return true;
  }
  const uint8_t *sizes = t->stsz + 12;
  const bool raw = stts_count == 1 && be32(t->stts + 12) == 1;
  uint32_t stsc_index = 0, stts_index = 0, stts_sample = 0, current = 0;
  int64_t dts = 0;
  for (uint32_t i = 0; i < chunk_count; i++) {
    size_t offset = t->co64 ? (size_t)be64(t->stco + 8 + (size_t)i * 8) : be32(t->stco + 8 + (size_t)i * 4);
    while (stsc_index + 1 < stsc_count && i + 1 == be32(t->stsc + 8 + (size_t)(stsc_index + 1) * 12)) stsc_index++;
    uint32_t in_chunk = be32(t->stsc + 8 + (size_t)stsc_index * 12 + 4);
    if (raw) {
      while (in_chunk > 0) {
        uint32_t samples;
        size_t size;
        if (t->samples_per_frame > 1) {
          if (!t->bytes_per_frame) return false;
          samples = (1024 / t->samples_per_frame) * t->samples_per_frame;
          if (samples > in_chunk) samples = in_chunk;
          size = (size_t)(samples / t->samples_per_frame) * t->bytes_per_frame;
        } else {
          samples = in_chunk < 1024 ? in_chunk : 1024;
          size = (size_t)samples * t->frame_bytes;
        }
        if (!samples || !mp4_push(m, (Mp4Packet){offset, (uint32_t)size, dts, samples, false})) return samples != 0;
        offset += size;
        dts += samples;
        in_chunk -= samples;
      }
      continue;
    }
    for (uint32_t j = 0; j < in_chunk && current < sample_count; j++, current++) {
      uint32_t size = sample_size;
      if (!sample_size) {
        if (!t->stz2) {
          size = be32(sizes + (size_t)current * 4);
        } else if (field == 16) {
          size = be16(sizes + (size_t)current * 2);
        } else if (field == 8) {
          size = sizes[current];
        } else {
          size = (sizes[current / 2] >> (current % 2 ? 0 : 4)) & 0xf;
        }
      }
      const uint32_t delta = stts_index < stts_count ? be32(t->stts + 8 + (size_t)stts_index * 8 + 4) : 0;
      if (!mp4_push(m, (Mp4Packet){offset, size, dts, delta, false})) return false;
      offset += size;
      dts += delta;
      if (stts_index < stts_count && ++stts_sample == be32(t->stts + 8 + (size_t)stts_index * 8)) {
        stts_sample = 0;
        stts_index++;
      }
    }
  }
  m->duration = t->duration;
  return true;
}

// `av_rescale` to nearest, halves away from zero.
static int64_t mp4_rescale(int64_t v, int64_t mul, int64_t div) {
  if (!div) return 0;
  const __int128 p = (__int128)v * mul;
  const __int128 half = div / 2;
  return (int64_t)(p >= 0 ? (p + half) / div : -((-p + half) / div));
}

// `mov_fix_index` for an audio track with no composition offsets: each edit's
// packets from a second before it on, those before and after it marked for
// discard, the part of the first one before the edit counted into the skip
// along with every whole packet before it, and the timestamps of the ones
// before the edit rewritten backwards from where it starts.
static bool mp4_fix_index(Mp4 *m) {
  const Mp4Track *t = &m->track;
  if (!t->elst || t->elst_len < 8 || m->count == 0 || !m->movie_timescale) return true;
  const int32_t version = t->elst[0];
  const uint32_t entries = be32(t->elst + 4);
  const size_t entry_len = version == 1 ? 20 : 12;
  if (!entries || (uint64_t)entries * entry_len + 8 > t->elst_len) return true;
  Mp4Packet *old = m->packets;
  const int32_t old_count = m->count;
  m->packets = NULL;
  m->count = m->room = 0;
  int64_t *begin = malloc((size_t)old_count * sizeof *begin);
  if (!begin) {
    free(old);
    return false;
  }
  int64_t dts_end = 0, empty = 0;
  int32_t first_audio_edit = -1;
  bool found_non_empty = false, ok = true;
  for (uint32_t k = 0; ok && k < entries; k++) {
    const uint8_t *e = t->elst + 8 + (size_t)k * entry_len;
    int64_t duration = version == 1 ? (int64_t)be64(e) : be32(e);
    const int64_t media_time = version == 1 ? (int64_t)be64(e + 8) : (int32_t)be32(e + 4);
    duration = mp4_rescale(duration, t->timescale, m->movie_timescale);
    int64_t dts_counter = dts_end;
    dts_end += duration;
    int32_t discarded_begin = 0;
    if (!found_non_empty && media_time == -1) {
      empty += duration;
      continue;
    }
    found_non_empty = true;
    first_audio_edit = first_audio_edit < 0 ? 1 : 0;
    if (first_audio_edit > 0) m->skip = m->padding = 0;
    int64_t search = media_time - t->timescale;
    if (search < old[0].ts) search = old[0].ts;
    int32_t index = 0;
    for (int32_t i = 0; i < old_count && old[i].ts <= search; i++) index = i;
    bool started = false;
    for (int32_t i = index; i < old_count; i++) {
      const int64_t frame_duration = i + 1 < old_count ? old[i + 1].ts - old[i].ts : duration;
      const int64_t cts = old[i].ts;
      bool discard = false;
      if (cts < media_time || cts >= duration + media_time) {
        if (t->codec != MP4_VORBIS && cts < media_time && cts + frame_duration > media_time && first_audio_edit > 0) {
          const int64_t skip = media_time - cts;
          m->skip += skip;
          dts_counter -= skip;
          if (!started) {
            started = true;
            int64_t end_ts = dts_counter;
            for (int32_t j = 0; j < discarded_begin; j++) {
              end_ts -= begin[discarded_begin - 1 - j];
              m->packets[m->count - 1 - j].ts = end_ts;
            }
          }
        } else {
          discard = true;
          if (!started) {
            begin[discarded_begin++] = frame_duration;
            if (first_audio_edit > 0 && t->codec != MP4_VORBIS) m->skip += frame_duration;
          }
        }
      } else if (!started) {
        started = true;
        int64_t end_ts = dts_counter;
        for (int32_t j = 0; j < discarded_begin; j++) {
          end_ts -= begin[discarded_begin - 1 - j];
          m->packets[m->count - 1 - j].ts = end_ts;
        }
      }
      if (!mp4_push(m, (Mp4Packet){old[i].at, old[i].size, dts_counter, old[i].duration, discard})) {
        ok = false;
        break;
      }
      if (started) dts_counter += frame_duration;
      if (cts + frame_duration >= duration + media_time) break;
    }
  }
  free(begin);
  free(old);
  (void)empty;
  if (dts_end < m->duration) m->duration = dts_end;
  m->padding = m->skip;
  return ok;
}

// A fragment's samples after the file's own, each at its offset from the
// fragment's base and its time from `tfdt` or from where the last ended.
static bool mp4_moof(const uint8_t *b, size_t moof, size_t at, size_t end, Mp4 *m) {
  uint32_t type;
  size_t body, body_end;
  while (mp4_box(b, end, &at, &type, &body, &body_end)) {
    if (type != FOURCC('t', 'r', 'a', 'f')) continue;
    size_t inner = body, ibody, iend;
    uint32_t itype;
    size_t base = moof;
    uint32_t default_duration = m->track.trex_duration, default_size = m->track.trex_size;
    bool ours = false;
    while (mp4_box(b, body_end, &inner, &itype, &ibody, &iend)) {
      const size_t len = iend - ibody;
      if (itype == FOURCC('t', 'f', 'h', 'd') && len >= 8) {
        const uint32_t flags = be32(b + ibody) & 0xffffff;
        ours = be32(b + ibody + 4) == m->track.id;
        size_t p = ibody + 8;
        if (flags & 0x01) {
          if (p + 8 > iend) return true;
          base = (size_t)be64(b + p);
          p += 8;
        }
        if (flags & 0x02) p += 4;
        if (flags & 0x08) {
          if (p + 4 > iend) return true;
          default_duration = be32(b + p);
          p += 4;
        }
        if (flags & 0x10) {
          if (p + 4 > iend) return true;
          default_size = be32(b + p);
        }
      } else if (ours && itype == FOURCC('t', 'f', 'd', 't') && len >= 8) {
        m->fragment_dts = b[ibody] == 1 && len >= 12 ? (int64_t)be64(b + ibody + 4) : be32(b + ibody + 4);
      } else if (ours && itype == FOURCC('t', 'r', 'u', 'n') && len >= 8) {
        const uint32_t flags = be32(b + ibody) & 0xffffff;
        const uint32_t samples = be32(b + ibody + 4);
        size_t p = ibody + 8;
        int64_t offset = 0;
        if (flags & 0x01) {
          if (p + 4 > iend) return true;
          offset = (int32_t)be32(b + p);
          p += 4;
        }
        if (flags & 0x04) p += 4;
        size_t at_data = (size_t)((int64_t)base + offset);
        for (uint32_t s = 0; s < samples; s++) {
          uint32_t duration = default_duration, size = default_size;
          if (flags & 0x100) {
            if (p + 4 > iend) return true;
            duration = be32(b + p);
            p += 4;
          }
          if (flags & 0x200) {
            if (p + 4 > iend) return true;
            size = be32(b + p);
            p += 4;
          }
          if (flags & 0x400) p += 4;
          if (flags & 0x800) p += 4;
          if (!mp4_push(m, (Mp4Packet){at_data, size, m->fragment_dts, duration, false})) return false;
          at_data += size;
          m->fragment_dts += duration;
        }
        m->fragmented = true;
      }
    }
  }
  return true;
}

static bool mp4_read(const uint8_t *b, size_t n, Mp4 *m) {
  size_t at = 0, body, body_end;
  uint32_t type;
  bool moov = false;
  for (size_t start = at; mp4_box(b, n, &at, &type, &body, &body_end); start = at) {
    if (type == FOURCC('m', 'o', 'o', 'v') && !moov) {
      moov = true;
      mp4_moov(b, body, body_end, m);
      if (m->found && (!mp4_index(m) || !mp4_fix_index(m))) return false;
    } else if (type == FOURCC('m', 'o', 'o', 'f') && m->found) {
      if (!mp4_moof(b, start, body, body_end, m)) return false;
    }
  }
  return m->found;
}

// A duration in the track's timescale as Chrome's discard helper counts it in
// frames: into the microseconds a `base::TimeDelta` holds, and back to the
// nearest frame.
static int64_t mp4_duration_frames(int64_t duration, uint32_t timescale, int32_t rate) {
  const int64_t us = mp4_rescale(duration, 1000000, timescale);
  return (int64_t)((double)us / 1e6 * rate + 0.5);
}

// What packet `i` hands Chrome's discard helper. The first carries FFmpeg's
// skip and the last, in a file that is not fragmented, what runs past the
// stream's end, both as `read_frame_internal` writes them: where the stream
// ends is reckoned from the sample table's duration for the packet, and how
// far the packet runs from the duration it reaches the decoder with, which
// for MP3 is its parser's frame and never less than `frame_size`. A packet
// FFmpeg marked for discard and gave neither is discarded whole.
static void mp4_padding(const Mp4 *m, int32_t i, int64_t frame_size, int32_t rate, int64_t *front, int64_t *end,
                        int64_t *duration) {
  const Mp4Packet *p = &m->packets[i];
  const uint32_t ts = m->track.timescale;
  int64_t length = p->duration;
  if (i + 1 == m->count && m->duration > p->ts && m->track.stts_len >= 16 && be32(m->track.stts + 4) == 1 &&
      be32(m->track.stts + 12) == 1)
    length = m->duration - p->ts;
  // A parsed stream's packets last a frame, rounded down into the timescale.
  const int64_t delivered = m->track.codec == MP4_MP3 && frame_size ? frame_size * (int64_t)ts / rate : length;
  *duration = mp4_duration_frames(delivered, ts, rate);
  const int64_t skip = i == 0 ? m->skip : 0;
  int64_t pad = 0;
  if (i + 1 == m->count && !m->fragmented && m->duration > 0) {
    int64_t d = length;
    if (p->ts + d > m->duration) d = m->duration - p->ts;
    const int64_t first = mp4_rescale(p->ts, rate, ts) + mp4_rescale(d, rate, ts);
    const int64_t last = mp4_rescale(m->duration, rate, ts);
    const int64_t sample = mp4_rescale(p->ts, rate, ts);
    int64_t span = mp4_rescale(delivered, rate, ts);
    if (span < frame_size) span = frame_size;
    if (first && span > 0 && sample + span >= first && sample < last) pad = sample + span - first < span ? sample + span - first : span;
  }
  *front = *end = 0;
  if (skip > 0 || pad > 0) {
    *front = skip > 0 ? through_time(skip, rate) : 0;
    *end = pad > 0 ? through_time(pad, rate) : 0;
  } else if (p->discard) {
    *front = DISCARD_WHOLE;
  }
}

// The codec's delay Chrome's helper is made with, which is FFmpeg's
// `initial_padding` and so the skip, except for AAC, whose padding the
// container already discards, and Opus, whose delay FFmpeg's decoder takes.
static int64_t mp4_delay(const Mp4 *m) {
  return m->track.codec == MP4_AAC || m->track.codec == MP4_OPUS ? 0 : m->padding;
}

static bool mp4_in_file(const Mp4Packet *p, size_t n) { return p->at <= n && p->size <= n - p->at; }

// MP3 a packet at a time, each answering its frame whether or not FFmpeg
// marked it for discard, which is what Chrome's Symphonia decoder does.
static bool mp4_mp3(const Mp4 *m, const uint8_t *b, size_t n, Pcm *out) {
  drmp3dec *dec = malloc(sizeof *dec);
  float *pcm = malloc(sizeof(float) * DRMP3_MAX_SAMPLES_PER_FRAME);
  Buffers buffers = {0};
  bool ok = dec && pcm;
  if (ok) drmp3dec_init(dec);
  int64_t frame_size = 0;
  for (int32_t i = 0; ok && i < m->count; i++) {
    const Mp4Packet *p = &m->packets[i];
    if (!mp4_in_file(p, n)) break;
    int64_t got_total = 0;
    size_t at = 0;
    while (ok && at < p->size) {
      drmp3dec_frame_info info = {0};
      const int got = drmp3dec_decode_frame(dec, b + p->at + at, (int)(p->size - at), pcm, &info);
      if (info.frame_bytes <= 0) break;
      at += (size_t)info.frame_bytes;
      if (got <= 0) continue;
      if (out->channels == 0) {
        if (info.channels < 1 || info.channels > 2) {
          ok = false;
          break;
        }
        out->channels = info.channels;
        out->rate = info.sample_rate;
      }
      if (!frame_size) frame_size = got;
      ok = pcm_reserve(out, out->frames + got);
      for (int f = 0; ok && f < got; f++)
        for (int32_t c = 0; c < out->channels; c++)
          out->ch[c][out->frames + f] = pcm[(size_t)f * (size_t)info.channels + (size_t)(c < info.channels ? c : 0)];
      if (ok) {
        out->frames += got;
        got_total += got;
      }
    }
    if (!ok || !got_total) continue;
    int64_t front, end, duration;
    mp4_padding(m, i, frame_size, (int32_t)out->rate, &front, &end, &duration);
    ok = buffers_push_packet(&buffers, got_total, front, end, duration);
  }
  if (ok && out->frames) discard_all(out, &buffers, mp4_delay(m));
  free(dec);
  free(pcm);
  free(buffers.items);
  return ok && out->frames > 0;
}

// FLAC from `dfLa`, whose metadata blocks are a native stream's once `fLaC`
// is put in front, the last marked last and `STREAMINFO`'s length cleared,
// since the packets are decoded whatever it says.
static bool mp4_flac(const Mp4 *m, const uint8_t *b, size_t n, Pcm *out) {
  const Mp4Track *t = &m->track;
  if (t->config_len < 4 + 4 + 34) return false;
  const uint8_t *blocks = t->config + 4;
  const size_t blocks_len = t->config_len - 4;
  size_t total = 4 + blocks_len;
  for (int32_t i = 0; i < m->count; i++)
    if (mp4_in_file(&m->packets[i], n)) total += m->packets[i].size;
  uint8_t *stream = malloc(total);
  if (!stream) return false;
  memcpy(stream, "fLaC", 4);
  memcpy(stream + 4, blocks, blocks_len);
  size_t last = 4;
  for (size_t at = 4; at + 4 <= 4 + blocks_len;) {
    last = at;
    const size_t len = (size_t)stream[at + 1] << 16 | (size_t)stream[at + 2] << 8 | stream[at + 3];
    stream[at] &= 0x7f;
    if ((stream[at] & 0x7f) == 0 && at + 4 + 18 <= 4 + blocks_len) {
      stream[at + 4 + 13] &= 0xf0;
      memset(stream + at + 4 + 14, 0, 4);
    }
    at += 4 + len;
  }
  stream[last] |= 0x80;
  size_t at = 4 + blocks_len;
  Buffers buffers = {0};
  bool ok = true;
  const int32_t rate = (int32_t)((uint32_t)blocks[4 + 10] << 12 | (uint32_t)blocks[4 + 11] << 4 | (uint32_t)blocks[4 + 12] >> 4);
  for (int32_t i = 0; ok && i < m->count; i++) {
    const Mp4Packet *p = &m->packets[i];
    if (!mp4_in_file(p, n)) break;
    memcpy(stream + at, b + p->at, p->size);
    at += p->size;
    const int64_t frames = flac_block_frames(b + p->at, p->size);
    if (frames < 0) continue;
    int64_t front, end, duration;
    mp4_padding(m, i, 0, rate, &front, &end, &duration);
    ok = buffers_push_packet(&buffers, frames, front, end, duration);
  }
  ok = ok && decode_flac(stream, at, out);
  free(stream);
  if (ok) discard_all(out, &buffers, mp4_delay(m));
  free(buffers.items);
  return ok && out->frames > 0;
}

// Opus from `dOps`, which is `OpusHead` with its fields big-endian and no
// magic, as FFmpeg's `mov_read_dops` turns it back into one. FFmpeg's
// decoder takes the pre-skip off the front itself, a packet it empties
// answering nothing, and Chrome's helper then takes the container's padding.
static bool mp4_opus(const Mp4 *m, const uint8_t *b, size_t n, Pcm *out) {
  const Mp4Track *t = &m->track;
  if (t->config_len < 11 || t->config[0] != 0) return false;
  const uint8_t *d = t->config;
  uint8_t head[19 + 2 + 255];
  const int32_t channels = d[1], family = d[10];
  size_t head_len = 19;
  memcpy(head, "OpusHead", 8);
  head[8] = 1;
  head[9] = (uint8_t)channels;
  head[10] = d[3];
  head[11] = d[2];
  head[12] = d[7];
  head[13] = d[6];
  head[14] = d[5];
  head[15] = d[4];
  head[16] = d[9];
  head[17] = d[8];
  head[18] = (uint8_t)family;
  if (family != 0) {
    if (t->config_len < (size_t)13 + (size_t)channels) return false;
    memcpy(head + 19, d + 11, (size_t)2 + (size_t)channels);
    head_len += (size_t)2 + (size_t)channels;
  }
  int32_t count = 0, pre_skip = 0;
  OpusMSDecoder *dec = opus_open(head, head_len, &count, &pre_skip);
  if (!dec) return false;
  out->channels = count;
  out->rate = 48000;
  float *frame = malloc((size_t)5760 * (size_t)count * sizeof(float));
  Buffers buffers = {0};
  bool ok = frame != NULL;
  int64_t skip = pre_skip;
  for (int32_t i = 0; ok && i < m->count; i++) {
    const Mp4Packet *p = &m->packets[i];
    if (!mp4_in_file(p, n)) break;
    const int64_t before = out->frames;
    ok = opus_append(dec, b + p->at, p->size, frame, out);
    int64_t got = out->frames - before;
    if (!ok || got == 0) continue;
    if (skip > 0) {
      const int64_t k = skip < got ? skip : got;
      region_cut(out, before, got, 0, k);
      out->frames -= k;
      got -= k;
      skip -= k;
      if (got == 0) continue;
    }
    int64_t front, end, duration;
    mp4_padding(m, i, 0, 48000, &front, &end, &duration);
    ok = buffers_push_packet(&buffers, got, front, end, duration);
  }
  free(frame);
  opus_multistream_decoder_destroy(dec);
  if (ok) discard_all(out, &buffers, mp4_delay(m));
  free(buffers.items);
  return ok && out->frames > 0;
}

// Vorbis from the Xiph-laced headers the decoder configuration holds, each
// packet answering what FFmpeg's decoder answers for it. The first answers
// nothing: FFmpeg's decoder skips what it decodes from it, as stb_vorbis does.
static bool mp4_vorbis(const Mp4 *m, const uint8_t *b, size_t n, Pcm *out) {
  WebmFrame *frames = malloc((size_t)(m->count ? m->count : 1) * sizeof *frames);
  int32_t *durations = malloc((size_t)(m->count ? m->count : 1) * sizeof *durations);
  int32_t count = 0;
  bool ok = frames && durations;
  for (int32_t i = 0; ok && i < m->count && mp4_in_file(&m->packets[i], n); i++)
    frames[count++] = (WebmFrame){m->packets[i].at, m->packets[i].size, 0, 0};
  int64_t total = 0;
  ok = ok && count > 0 && xiph_vorbis(m->track.config, m->track.config_len, b, frames, count, out, durations, &total);
  Buffers buffers = {0};
  if (ok) {
    if (out->frames > total - durations[0]) out->frames = total - durations[0];
    int64_t have = 0;
    for (int32_t i = 1; ok && i < count && have < out->frames; i++) {
      int64_t got = durations[i];
      if (got > out->frames - have) got = out->frames - have;
      have += got;
      if (!got) continue;
      int64_t front, end, duration;
      mp4_padding(m, i, 0, (int32_t)out->rate, &front, &end, &duration);
      ok = buffers_push_packet(&buffers, got, front, end, duration);
    }
    if (ok) discard_all(out, &buffers, mp4_delay(m));
  }
  free(frames);
  free(durations);
  free(buffers.items);
  return ok && out->frames > 0;
}

static bool mp4_pcm(const Mp4 *m, const uint8_t *b, size_t n, Pcm *out) {
  const Mp4Track *t = &m->track;
  if (t->channels < 1 || t->channels > AUDIO_MAX_CHANNELS || !t->frame_bytes) return false;
  out->channels = t->channels;
  out->rate = t->rate >= 1 ? t->rate : t->timescale;
  Buffers buffers = {0};
  bool ok = true;
  for (int32_t i = 0; ok && i < m->count; i++) {
    const Mp4Packet *p = &m->packets[i];
    if (!mp4_in_file(p, n)) break;
    const int64_t frames = p->size / t->frame_bytes;
    if (!frames) continue;
    int64_t front, end, duration;
    mp4_padding(m, i, 0, (int32_t)out->rate, &front, &end, &duration);
    ok = pcm_append(out, t->pcm, b + p->at, frames, t->frame_bytes) && buffers_push_packet(&buffers, frames, front, end, duration);
  }
  if (ok) discard_all(out, &buffers, mp4_delay(m));
  free(buffers.items);
  return ok && out->frames > 0;
}

// AAC from the decoder configuration `esds` carries, or from the sample
// description's rate and channels where it carries none.
static bool mp4_aac(const Mp4 *m, const uint8_t *b, size_t n, Pcm *out) {
  const Mp4Track *t = &m->track;
  AacDecoder *dec = tsi_aac_open(t->config, t->config_len, (int32_t)t->rate, t->channels);
  if (!dec) return false;
  Buffers buffers = {0};
  bool ok = true, ended = true;
  int64_t frame_size = 0, packet_us = 0;
  for (int32_t i = 0; ok && i < m->count; i++) {
    const Mp4Packet *p = &m->packets[i];
    if (!mp4_in_file(p, n)) break;
    packet_us = mp4_rescale(p->duration, 1000000, t->timescale);
    const int64_t got = aac_append(dec, b + p->at, p->size, out);
    if (got < 0) {
      ended = false;
      break;
    }
    if (!got) continue;
    if (!frame_size) frame_size = got;
    int64_t front, end, duration;
    mp4_padding(m, i, frame_size, (int32_t)out->rate, &front, &end, &duration);
    ok = buffers_push_packet(&buffers, got, front, end, duration);
  }
  tsi_aac_close(dec);
  if (ok && out->frames) {
    const int64_t last = discard_all(out, &buffers, 0);
    if (ended) aac_trim_final(out, last, packet_us, m->duration > 0 ? mp4_rescale(m->duration, 1000000, t->timescale) : -1);
  }
  free(buffers.items);
  return ok && out->frames > 0;
}

// Whether the bytes start as an ISO file or a QuickTime movie does: a box
// FFmpeg's `mov_probe` knows at the top.
static bool is_mp4(const uint8_t *b, size_t n) {
  if (n < 8) return false;
  static const char *const TOP[] = {"ftyp", "moov", "mdat", "wide", "free", "skip", "pnot", "junk"};
  for (size_t i = 0; i < sizeof TOP / sizeof TOP[0]; i++)
    if (memcmp(b + 4, TOP[i], 4) == 0) return true;
  return false;
}

static bool decode_mp4(const uint8_t *b, size_t n, Pcm *out) {
  Mp4 m = {0};
  bool ok = mp4_read(b, n, &m) && m.count > 0;
  if (ok) {
    switch (m.track.codec) {
      case MP4_MP3: ok = mp4_mp3(&m, b, n, out); break;
      case MP4_FLAC: ok = mp4_flac(&m, b, n, out); break;
      case MP4_OPUS: ok = mp4_opus(&m, b, n, out); break;
      case MP4_VORBIS: ok = mp4_vorbis(&m, b, n, out); break;
      case MP4_PCM: ok = mp4_pcm(&m, b, n, out); break;
      case MP4_AAC: ok = mp4_aac(&m, b, n, out); break;
      default: ok = false; break;
    }
  }
  mp4_free(&m);
  return ok;
}

// ---- ADTS -------------------------------------------------------------------------------------------
//
// FFmpeg's `aac` demuxer: ID3v2 tags skipped wherever they sit and a frame
// read by the length its header gives. Anything else between two frames the
// parser behind the demuxer runs together with what follows it into one
// packet, which does not decode, and a page keeps what came before. Every
// frame is a packet whose duration is the decoder's frame, so Chrome's
// last-buffer trim never takes anything.

// An ID3v2 tag's whole length at `at`, footer and all, or zero.
static size_t id3v2_len(const uint8_t *b, size_t n, size_t at) {
  if (n - at < 10 || memcmp(b + at, "ID3", 3) != 0 || b[at + 3] == 0xff || b[at + 4] == 0xff) return 0;
  if ((b[at + 6] | b[at + 7] | b[at + 8] | b[at + 9]) & 0x80) return 0;
  const size_t len = (size_t)b[at + 6] << 21 | (size_t)b[at + 7] << 14 | (size_t)b[at + 8] << 7 | b[at + 9];
  return 10 + len + (b[at + 5] & 0x10 ? 10 : 0);
}

static bool adts_sync(const uint8_t *b, size_t n, size_t at) {
  return n - at >= 2 && b[at] == 0xff && (b[at + 1] & 0xf6) == 0xf0;
}

static bool is_adts(const uint8_t *b, size_t n) {
  size_t at = 0;
  for (size_t len; (len = id3v2_len(b, n, at)) && len <= n - at;) at += len;
  return at < n && adts_sync(b, n, at) && n - at >= 7 && (((size_t)b[at + 3] & 3) << 11 | (size_t)b[at + 4] << 3 | b[at + 5] >> 5) >= 7;
}

static bool decode_adts(const uint8_t *b, size_t n, Pcm *out) {
  AacDecoder *dec = tsi_aac_open(NULL, 0, 0, 0);
  if (!dec) return false;
  size_t at = 0;
  while (at + 7 <= n) {
    if (!adts_sync(b, n, at)) {
      const size_t tag = id3v2_len(b, n, at);
      if (!tag) break;
      at += tag;
      continue;
    }
    const size_t size = ((size_t)b[at + 3] & 3) << 11 | (size_t)b[at + 4] << 3 | b[at + 5] >> 5;
    if (size < 7) break;
    const size_t len = size < n - at ? size : n - at;
    if (aac_append(dec, b + at, len, out) < 0) break;
    at += len;
  }
  tsi_aac_close(dec);
  return out->frames > 0;
}

// ---- media::SincResampler ---------------------------------------------------------------------------
//
// With the request size of 64 frames `AudioBus::CreateBySampleRateConverting`
// asks for, which selects Chrome's 32-tap kernel, and each output the two
// kernels either side of its sub-sample offset convolved and blended in the
// order Chrome's AVX2, SSE or NEON path takes, chosen as Chrome chooses.

enum { KERNEL = 32, OFFSETS = 32, REQUEST = 64 };

typedef float (*Convolve)(const float *input, const float *k1, const float *k2, double factor);

// Four lanes: each lane's products added in, the two sums blended lane by
// lane, then the lanes summed as `movehl` and one shuffle pair them.
static float blend4(const float s1[4], const float s2[4], double factor) {
  const float a = (float)(1.0 - factor), b = (float)factor;
  float m[4];
  for (int j = 0; j < 4; j++) m[j] = s1[j] * a + s2[j] * b;
  const float h0 = m[2] + m[0], h1 = m[3] + m[1];
  return h0 + h1;
}

static float convolve_sse(const float *input, const float *k1, const float *k2, double factor) {
  float s1[4] = {0}, s2[4] = {0};
  for (int32_t i = 0; i < KERNEL; i += 4)
    for (int j = 0; j < 4; j++) {
      s1[j] = s1[j] + input[i + j] * k1[i + j];
      s2[j] = s2[j] + input[i + j] * k2[i + j];
    }
  return blend4(s1, s2, factor);
}

#if defined(__x86_64__) || defined(__i386__)
// Chrome's AVX2 path accumulates with fused multiply-adds, which is a
// different last bit from a multiply and an add, so this one is written in
// the same instructions.
__attribute__((target("avx2,fma"))) static float convolve_avx2(const float *input, const float *k1, const float *k2,
                                                              double factor) {
  __m256 s1 = _mm256_setzero_ps(), s2 = _mm256_setzero_ps();
  for (int32_t i = 0; i < KERNEL; i += 8) {
    const __m256 x = _mm256_loadu_ps(input + i);
    s1 = _mm256_fmadd_ps(x, _mm256_loadu_ps(k1 + i), s1);
    s2 = _mm256_fmadd_ps(x, _mm256_loadu_ps(k2 + i), s2);
  }
  __m128 a = _mm_add_ps(_mm256_extractf128_ps(s1, 0), _mm256_extractf128_ps(s1, 1));
  __m128 b = _mm_add_ps(_mm256_extractf128_ps(s2, 0), _mm256_extractf128_ps(s2, 1));
  a = _mm_mul_ps(a, _mm_set_ps1((float)(1.0 - factor)));
  b = _mm_mul_ps(b, _mm_set_ps1((float)factor));
  a = _mm_add_ps(a, b);
  b = _mm_add_ps(_mm_movehl_ps(a, a), a);
  float result;
  _mm_store_ss(&result, _mm_add_ss(b, _mm_shuffle_ps(b, b, 1)));
  return result;
}
#endif

static Convolve pick_convolve(void) {
#if defined(__x86_64__) || defined(__i386__)
  if (__builtin_cpu_supports("avx2") && __builtin_cpu_supports("fma")) return convolve_avx2;
  return convolve_sse;
#else
  // NEON's four lanes take the same order as SSE's, and a machine with
  // neither is one Chrome runs its scalar loop on, which is not a target
  // this runtime builds for.
  return convolve_sse;
#endif
}

typedef struct {
  float kernels[KERNEL * (OFFSETS + 1)];
  float buffer[REQUEST + KERNEL];
  double ratio;
  double virtual_index;
  int32_t r0, r3, r4, block;
  bool primed;
  const float *source;
  int64_t source_len;
  int64_t source_at;
  Convolve convolve;
} Resampler;

static void resampler_regions(Resampler *r, bool second) {
  r->r0 = second ? KERNEL : KERNEL / 2;
  r->r3 = r->r0 + REQUEST - KERNEL;
  r->r4 = r->r0 + REQUEST - KERNEL / 2;
  r->block = r->r4 - KERNEL / 2;
}

static void resampler_init(Resampler *r, double ratio, const float *source, int64_t len) {
  memset(r, 0, sizeof *r);
  r->ratio = ratio;
  r->source = source;
  r->source_len = len;
  r->convolve = pick_convolve();
  resampler_regions(r, false);
  const double alpha = 0.16;
  const double a0 = 0.5 * (1.0 - alpha), a1 = 0.5, a2 = 0.5 * alpha;
  const double pi = 3.14159265358979323846;
  double scale = ratio > 1.0 ? 1.0 / ratio : 1.0;
  scale *= 0.90;
  for (int32_t o = 0; o <= OFFSETS; o++) {
    const float sub = (float)o / OFFSETS;
    for (int32_t i = 0; i < KERNEL; i++) {
      const float pre_sinc = 3.14159274f * ((float)(i - KERNEL / 2) - sub);
      const float x = ((float)i - sub) / KERNEL;
      const float window = (float)(a0 - a1 * cos(2.0 * pi * (double)x) + a2 * cos(4.0 * pi * (double)x));
      const double sinc = pre_sinc != 0 ? sin(scale * (double)pre_sinc) / (double)pre_sinc : scale;
      r->kernels[i + o * KERNEL] = (float)((double)window * sinc);
    }
  }
}

// The callback `CreateBySampleRateConverting` gives Chrome's resampler: the
// next `REQUEST` source frames, zeros past the end.
static void resampler_read(Resampler *r, float *dst) {
  int64_t n = r->source_len - r->source_at;
  if (n > REQUEST) n = REQUEST;
  if (n < 0) n = 0;
  if (n) memcpy(dst, r->source + r->source_at, (size_t)n * sizeof(float));
  if (n < REQUEST) memset(dst + n, 0, (size_t)(REQUEST - n) * sizeof(float));
  r->source_at += n;
}

static void resample(Resampler *r, float *dst, int64_t frames) {
  if (!frames) return;
  if (!r->primed) {
    resampler_read(r, r->buffer + r->r0);
    r->primed = true;
  }
  for (;;) {
    while (r->virtual_index < r->block) {
      const size_t source = (size_t)r->virtual_index;
      const double virtual_offset = (r->virtual_index - (double)source) * OFFSETS;
      const int32_t offset = (int32_t)virtual_offset;
      const float *k1 = r->kernels + offset * KERNEL;
      const float *k2 = k1 + KERNEL;
      *dst++ = r->convolve(r->buffer + source, k1, k2, virtual_offset - offset);
      r->virtual_index += r->ratio;
      if (!--frames) return;
    }
    r->virtual_index -= r->block;
    memcpy(r->buffer, r->buffer + r->r3, KERNEL * sizeof(float));
    if (r->r0 == KERNEL / 2) resampler_regions(r, true);
    resampler_read(r, r->buffer + r->r0);
  }
}

// ---- the job ----------------------------------------------------------------------------------------

typedef struct DecodeJob {
  TsWork work;
  AudioEngine *engine;
  TsArray *bytes;
  double id;
  float rate;
  AudioData *result;
  int32_t unbuilt;
  struct DecodeJob *next;
} DecodeJob;

// `AudioBus::CreateBySampleRateConverting` for one channel: `frames` of
// `source` at `ratio` times the output's rate into `out`, as long as the
// caller asks for.
void tsi_audio_resample(const float *source, int64_t frames, double ratio, float *out, int64_t out_frames) {
  Resampler *r = malloc(sizeof *r);
  if (!r) {
    memset(out, 0, (size_t)out_frames * sizeof(float));
    return;
  }
  resampler_init(r, ratio, source, frames);
  resample(r, out, out_frames);
  free(r);
}

// The decoded samples at `rate`, or NULL where the bytes are nothing Chrome
// would decode either, or are what `*unbuilt` names where it is not zero.
AudioData *tsi_audio_decode_memory(const uint8_t *b, size_t n, float rate, int32_t *unbuilt) {
  Pcm pcm = {0};
  bool ok = false;
  if (n >= 12 && memcmp(b, "RIFF", 4) == 0) ok = decode_wav(b, n, &pcm);
  else if (n >= 4 && memcmp(b, "fLaC", 4) == 0) ok = decode_flac(b, n, &pcm);
  else if (n >= 33 && memcmp(b, "OggS", 4) == 0 && memcmp(b + 28, "\x7f" "FLAC", 5) == 0) ok = decode_flac(b, n, &pcm);
  else if (n >= 35 && memcmp(b, "OggS", 4) == 0 && memcmp(b + 28, "\x01" "vorbis", 7) == 0) ok = decode_vorbis(b, n, &pcm);
  else if (n >= 36 && memcmp(b, "OggS", 4) == 0 && memcmp(b + 28, "OpusHead", 8) == 0) ok = decode_opus(b, n, &pcm);
  else if (n >= 4 && b[0] == 0x1a && b[1] == 0x45 && b[2] == 0xdf && b[3] == 0xa3) ok = decode_webm(b, n, &pcm);
  else if (is_mp4(b, n)) ok = decode_mp4(b, n, &pcm);
  else if (is_adts(b, n)) ok = decode_adts(b, n, &pcm);
  else if (is_mp3(b, n)) ok = decode_mp3(b, n, &pcm);
  if (unbuilt) *unbuilt = pcm.unbuilt;
  if (pcm.unbuilt || !ok || pcm.frames == 0 || pcm.channels < 1 || pcm.rate < MIN_RATE || pcm.rate > MAX_RATE) {
    pcm_free(&pcm);
    return NULL;
  }
  int64_t frames = pcm.frames;
  const double ratio = pcm.rate / (double)rate;
  if (pcm.rate != (double)rate) {
    const double length = (double)pcm.frames / ratio;
    if (!(length >= 0 && length <= (double)INT32_MAX)) {
      pcm_free(&pcm);
      return NULL;
    }
    frames = (int64_t)(int32_t)length;
  }
  AudioData *data = tsi_audio_data_try(pcm.channels, frames, rate);
  if (!data) {
    pcm_free(&pcm);
    return NULL;
  }
  if (pcm.rate == (double)rate) {
    for (int32_t c = 0; c < pcm.channels; c++) memcpy(data->ch[c], pcm.ch[c], (size_t)frames * sizeof(float));
  } else {
    for (int32_t c = 0; c < pcm.channels; c++) tsi_audio_resample(pcm.ch[c], pcm.frames, ratio, data->ch[c], frames);
  }
  pcm_free(&pcm);
  return data;
}

static void decode_run(TsWork *w) {
  DecodeJob *job = tsi_work_record(DecodeJob, w);
  const uint8_t *b = (const uint8_t *)job->bytes->data;
  const size_t n = (size_t)job->bytes->len;
  job->result = tsi_audio_decode_memory(b, n, job->rate, &job->unbuilt);
}

static void decode_done(TsWork *w) {
  DecodeJob *job = tsi_work_record(DecodeJob, w);
  AudioEngine *e = job->engine;
  ts_array_drop(job->bytes);
  job->next = e->decoded;
  e->decoded = job;
  tsi_audio_decoded(e, job->id, job->result ? -1 : job->unbuilt);
}

static void free_decoded(AudioEngine *e) {
  while (e->decoded) {
    DecodeJob *job = e->decoded;
    e->decoded = job->next;
    tsi_audio_data_release(job->result);
    free(job);
  }
}

// Starts decoding `bytes`, a view over the buffer `decodeAudioData`
// transferred, and answers false where no thread could take it.
int32_t ts_audio_decode(TsAudioValue *context, TsArray *bytes, double id) {
  AudioEngine *e = tsi_audio_engine_of(context);
  tsi_view_validate(bytes);
  tsi_audio_decode_free = free_decoded;
  DecodeJob *job = calloc(1, sizeof *job);
  if (!job) return 0;
  job->work.run = decode_run;
  job->work.done = decode_done;
  job->engine = e;
  job->bytes = bytes;
  job->id = id;
  job->rate = e->rate;
  ts_array_dup(bytes);
  if (!tsi_pool_submit(e->home, &job->work)) {
    ts_array_drop(bytes);
    free(job);
    return 0;
  }
  return 1;
}

// The samples decoding `id` made, handed over once; `null` where it failed.
TsAudioValue *ts_audio_decode_take(TsAudioValue *context, double id) {
  AudioEngine *e = tsi_audio_engine_of(context);
  for (DecodeJob **at = &e->decoded; *at; at = &(*at)->next) {
    DecodeJob *job = *at;
    if (job->id != id) continue;
    *at = job->next;
    AudioData *data = job->result;
    free(job);
    if (!data) break;
    TsAudioValue *value = tsi_audio_value(AUDIO_DATA, NULL);
    value->u.data = data;
    return value;
  }
  return tsi_null;
}
