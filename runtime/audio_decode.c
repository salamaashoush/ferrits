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

enum { WAV_PCM = 1, WAV_FLOAT = 3, WAV_ALAW = 6, WAV_ULAW = 7, WAV_EXTENSIBLE = 0xfffe };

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
  if (!data || channels < 1 || channels > AUDIO_MAX_CHANNELS || align <= 0) return false;
  int32_t width = 0;
  switch (format) {
    case WAV_PCM:
      if (bits != 8 && bits != 16 && bits != 24 && bits != 32) return false;
      width = bits / 8;
      break;
    case WAV_FLOAT:
      // FFmpeg's `pcm_f64le` answers doubles, which Chrome has no sample
      // format for, so a 64-bit file does not decode in a page either.
      if (bits != 32) return false;
      width = 4;
      break;
    case WAV_ALAW:
    case WAV_ULAW:
      if (bits != 8) return false;
      width = 1;
      break;
    default: return false;
  }
  if (align < width * channels) return false;
  const int64_t frames = (int64_t)(size / (size_t)align);
  out->channels = channels;
  out->rate = rate;
  if (!pcm_reserve(out, frames)) return false;
  for (int64_t f = 0; f < frames; f++) {
    const uint8_t *frame = data + (size_t)f * (size_t)align;
    for (int32_t c = 0; c < channels; c++) {
      const uint8_t *s = frame + c * width;
      float v;
      if (format == WAV_FLOAT) {
        uint32_t w = le32(s);
        memcpy(&v, &w, sizeof v);
      } else if (format == WAV_ALAW) {
        v = from_s16(alaw_to_s16(s[0]));
      } else if (format == WAV_ULAW) {
        v = from_s16(ulaw_to_s16(s[0]));
      } else if (bits == 8) {
        v = from_u8(s[0]);
      } else if (bits == 16) {
        v = from_s16((int16_t)le16(s));
      } else if (bits == 24) {
        // FFmpeg's `pcm_s24le` widens into the top of 32 bits.
        v = from_s32((int32_t)((uint32_t)s[0] << 8 | (uint32_t)s[1] << 16 | (uint32_t)s[2] << 24));
      } else {
        v = from_s32((int32_t)le32(s));
      }
      out->ch[c][f] = v;
    }
  }
  out->frames = frames;
  return true;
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

static bool decode_opus(const uint8_t *b, size_t n, Pcm *out) {
  OggStream s = {0};
  bool ok = ogg_packets(b, n, &s) && s.count >= 3;
  const uint8_t *head = ok ? s.bytes + s.packets[0].at : NULL;
  const size_t head_len = ok ? s.packets[0].len : 0;
  if (!ok || head_len < 19 || memcmp(head, "OpusHead", 8) != 0 || (head[8] & 0xf0) != 0) {
    ogg_stream_free(&s);
    return false;
  }
  const int32_t channels = head[9];
  const int32_t pre_skip = (int32_t)le16(head + 10);
  const int16_t gain = (int16_t)le16(head + 16);
  const int32_t family = head[18];
  int32_t streams = 1, coupled = channels > 1 ? 1 : 0;
  uint8_t mapping[255] = {0, 1};
  if (family != 0) {
    if (head_len < (size_t)21 + (size_t)channels) ok = false;
    else {
      streams = head[19];
      coupled = head[20];
      memcpy(mapping, head + 21, (size_t)channels);
    }
  } else if (channels > 2) {
    ok = false;
  }
  if (!ok || channels < 1 || channels > AUDIO_MAX_CHANNELS) {
    ogg_stream_free(&s);
    return false;
  }
  if (family == 1 && channels > 2 && channels <= 8) {
    uint8_t reordered[8];
    for (int32_t c = 0; c < channels; c++) reordered[c] = mapping[VORBIS_ORDER[channels - 1][c]];
    memcpy(mapping, reordered, (size_t)channels);
  }
  int err = 0;
  OpusMSDecoder *dec = opus_multistream_decoder_create(48000, channels, streams, coupled, mapping, &err);
  if (!dec || err != OPUS_OK) {
    ogg_stream_free(&s);
    return false;
  }
  if (gain) opus_multistream_decoder_ctl(dec, OPUS_SET_GAIN(gain));
  out->channels = channels;
  out->rate = 48000;
  float *frame = malloc((size_t)5760 * (size_t)channels * sizeof(float));
  ok = frame != NULL;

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
    if (duration < 0 || len > INT32_MAX) continue;
    dts += duration;
    if (s.packets[i].eos) {
      int64_t skip = dts - s.packets[i].granule + pre_skip;
      if (skip > duration) skip = duration;
      trim = skip > 0 ? skip : 0;
    }
    const int got = opus_multistream_decode_float(dec, p, (opus_int32)len, frame, 5760, 0);
    if (got < 0) continue;
    if (!pcm_reserve(out, out->frames + got)) {
      ok = false;
      break;
    }
    for (int32_t c = 0; c < channels; c++) {
      float *dst = out->ch[c] + out->frames;
      for (int f = 0; f < got; f++) dst[f] = frame[(size_t)f * (size_t)channels + (size_t)c];
    }
    out->frames += got;
  }
  free(frame);
  opus_multistream_decoder_destroy(dec);
  ogg_stream_free(&s);
  if (!ok) return false;
  int64_t keep = out->frames - pre_skip - trim;
  if (keep < 0) keep = 0;
  const int64_t drop = out->frames - keep < pre_skip ? out->frames - keep : pre_skip;
  if (drop > 0) {
    for (int32_t c = 0; c < channels; c++) memmove(out->ch[c], out->ch[c] + drop, (size_t)keep * sizeof(float));
  }
  out->frames = keep;
  return true;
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
// rejection can say which: WebM, and MP4 or ADTS, which is AAC. The numbers
// are the TypeScript side's `UNBUILT` table's.
enum { UNBUILT_NONE = 0, UNBUILT_WEBM, UNBUILT_MP4 };

static int32_t unbuilt_format(const uint8_t *b, size_t n) {
  if (n >= 4 && b[0] == 0x1a && b[1] == 0x45 && b[2] == 0xdf && b[3] == 0xa3) return UNBUILT_WEBM;
  if (n >= 8 && memcmp(b + 4, "ftyp", 4) == 0) return UNBUILT_MP4;
  if (n >= 2 && b[0] == 0xff && (b[1] & 0xf6) == 0xf0) return UNBUILT_MP4;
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
