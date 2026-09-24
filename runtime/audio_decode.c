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
} Pcm;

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
} Webm;

static void webm_free(Webm *w) {
  free(w->frames);
  free(w->restored);
  free(w->restored_private);
}

static bool webm_frame(Webm *w, size_t at, size_t len, int64_t discard_ns) {
  if (w->count == w->room) {
    int32_t room = w->room ? w->room * 2 : 64;
    WebmFrame *grown = realloc(w->frames, (size_t)room * sizeof *grown);
    if (!grown) return false;
    w->frames = grown;
    w->room = room;
  }
  w->frames[w->count++] = (WebmFrame){at, len, discard_ns};
  return true;
}

// A block's frames, as its lacing lays them out: none, Xiph's, fixed, or
// EBML's, whose sizes after the first are signed differences. Each frame
// carries the block's padding, as each packet FFmpeg makes of a lace does.
static bool webm_block(const uint8_t *b, size_t at, size_t end, Webm *w, int64_t discard_ns) {
  uint64_t track = 0;
  if (!ebml_vint(b, end, &at, &track, NULL, NULL) || at + 3 > end) return false;
  if (!w->found || track != w->track.number) return true;
  const uint8_t flags = b[at + 2];
  at += 3;
  const int32_t lacing = (flags >> 1) & 3;
  if (lacing == 0) {
    if (!webm_frame(w, at, end - at, discard_ns)) return false;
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
      if (!webm_frame(w, at, sizes[i], discard_ns)) return false;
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
          if (!webm_block(b, in, in + (size_t)csize, w, 0)) return false;
        } else if (cid == EBML_BLOCK_GROUP) {
          size_t g = in;
          const size_t gend = in + (size_t)csize;
          size_t block_at = 0, block_end = 0;
          int64_t discard = 0;
          while (g < gend) {
            uint32_t gid = 0;
            uint64_t gsize = 0;
            if (!ebml_id(b, gend, &g, &gid) || !ebml_vint(b, gend, &g, &gsize, NULL, NULL) || gsize > gend - g) break;
            if (gid == EBML_BLOCK) {
              block_at = g;
              block_end = g + (size_t)gsize;
            } else if (gid == EBML_DISCARD_PADDING) {
              discard = ebml_sint(b + g, gsize);
            }
            g += gsize;
          }
          if (block_end && !webm_block(b, block_at, block_end, w, discard)) return false;
        }
        in += csize;
      }
      at = unknown ? in : end;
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

static bool webm_vorbis(const Webm *w, Pcm *out) {
  // `CodecPrivate` is the three headers under Xiph lacing.
  const uint8_t *p = w->track.private_data;
  size_t left = (size_t)w->track.private_len;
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
  for (int32_t i = 0; ok && i < w->count; i++) {
    const uint8_t *packet = w->base + w->frames[i].at;
    const size_t len = w->frames[i].len;
    const int32_t d = len ? vorbis_duration(&v, packet[0]) : 0;
    if (d > 0) total += d;
    ok = ogg_page_out(&ogg, (uint32_t)i + 2, -1, i == w->count - 1 ? 4 : 0, &packet, &len, 1);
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
  if (!ok) return false;
  // FFmpeg's decoder answers every packet's duration, the first's included,
  // and stb_vorbis the same samples up to where its last window closes. The
  // end is measured from FFmpeg's count, which the padding is relative to.
  const int64_t front = ns_samples((int64_t)w->track.delay_ns, info.sample_rate);
  const int64_t back = w->discard_ns > 0 ? ns_samples(w->discard_ns, info.sample_rate) : 0;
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
} Buffer;

typedef struct {
  Buffer *items;
  int32_t count, room;
} Buffers;

static bool buffers_push(Buffers *b, int64_t frames, int64_t front, int64_t end) {
  if (b->count == b->room) {
    int32_t room = b->room ? b->room * 2 : 64;
    Buffer *grown = realloc(b->items, (size_t)room * sizeof *grown);
    if (!grown) return false;
    b->items = grown;
    b->room = room;
  }
  b->items[b->count++] = (Buffer){frames, front, end};
  return true;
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
static int64_t discard_buffer(Discard *d, Pcm *out, int64_t at, int64_t n, int64_t front, int64_t end) {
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
static void discard_all(Pcm *out, const Buffers *buffers, int64_t delay) {
  Discard d = {delay, delay, 0};
  int64_t from = 0, to = 0;
  for (int32_t i = 0; i < buffers->count; i++) {
    const Buffer *b = &buffers->items[i];
    int64_t n = b->frames;
    if (n > out->frames - from) n = out->frames - from;
    if (n <= 0) break;
    if (to != from)
      for (int32_t c = 0; c < out->channels; c++) memmove(out->ch[c] + to, out->ch[c] + from, (size_t)n * sizeof(float));
    to += discard_buffer(&d, out, to, n, b->front, b->end);
    from += n;
  }
  out->frames = to;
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
      default: ok = false; break;
    }
  }
  webm_free(&w);
  return ok;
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

// Formats a page decodes that this does not yet, told apart so the
// rejection can say which: the MP4 container, AAC in whichever container
// carries it, and the QuickTime sample descriptions Matroska can wrap. The
// numbers are the TypeScript side's `UNBUILT` table's.
enum { UNBUILT_NONE = 0, UNBUILT_MP4, UNBUILT_AAC, UNBUILT_QUICKTIME };

static int32_t unbuilt_format(const uint8_t *b, size_t n) {
  if (n >= 4 && b[0] == 0x1a && b[1] == 0x45 && b[2] == 0xdf && b[3] == 0xa3) {
    Webm w = {0};
    int32_t unbuilt = UNBUILT_NONE;
    if (webm_read(b, n, &w)) {
      const int32_t codec = mka_codec(&w.track);
      if (codec == MKA_AAC) unbuilt = UNBUILT_AAC;
      else if (codec == MKA_QUICKTIME) unbuilt = UNBUILT_QUICKTIME;
    }
    webm_free(&w);
    return unbuilt;
  }
  if (n >= 8 && memcmp(b + 4, "ftyp", 4) == 0) return UNBUILT_MP4;
  if (n >= 2 && b[0] == 0xff && (b[1] & 0xf6) == 0xf0) return UNBUILT_AAC;
  return UNBUILT_NONE;
}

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
// would decode either.
AudioData *tsi_audio_decode_memory(const uint8_t *b, size_t n, float rate) {
  Pcm pcm = {0};
  bool ok = false;
  if (n >= 12 && memcmp(b, "RIFF", 4) == 0) ok = decode_wav(b, n, &pcm);
  else if (n >= 4 && memcmp(b, "fLaC", 4) == 0) ok = decode_flac(b, n, &pcm);
  else if (n >= 33 && memcmp(b, "OggS", 4) == 0 && memcmp(b + 28, "\x7f" "FLAC", 5) == 0) ok = decode_flac(b, n, &pcm);
  else if (n >= 35 && memcmp(b, "OggS", 4) == 0 && memcmp(b + 28, "\x01" "vorbis", 7) == 0) ok = decode_vorbis(b, n, &pcm);
  else if (n >= 36 && memcmp(b, "OggS", 4) == 0 && memcmp(b + 28, "OpusHead", 8) == 0) ok = decode_opus(b, n, &pcm);
  else if (n >= 4 && b[0] == 0x1a && b[1] == 0x45 && b[2] == 0xdf && b[3] == 0xa3) ok = decode_webm(b, n, &pcm);
  else if (is_mp3(b, n)) ok = decode_mp3(b, n, &pcm);
  if (!ok || pcm.frames == 0 || pcm.channels < 1 || pcm.rate < MIN_RATE || pcm.rate > MAX_RATE) {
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
  job->result = tsi_audio_decode_memory(b, n, job->rate);
  if (!job->result) job->unbuilt = unbuilt_format(b, n);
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
