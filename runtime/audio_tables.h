// What both of this runtime's audio decoders read the same way: FFmpeg's
// G.711 expansions and the order Vorbis puts channels in, which
// `decodeAudioData` and WebCodecs' `AudioDecoder` each answer by.
#ifndef TS_AUDIO_TABLES_H
#define TS_AUDIO_TABLES_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// FFmpeg's G.711 expansions, `pcm_tablegen.h`, into 16 bits.
static inline int16_t tsi_alaw_to_s16(uint8_t a) {
  a ^= 0x55;
  int32_t t = a & 0x0f;
  const int32_t seg = (a & 0x70) >> 4;
  if (seg) t = (t + t + 1 + 32) << (seg + 2);
  else t = (t + t + 1) << 3;
  return (int16_t)((a & 0x80) ? t : -t);
}

static inline int16_t tsi_ulaw_to_s16(uint8_t u) {
  u = (uint8_t)~u;
  int32_t t = ((u & 0x0f) << 3) + 0x84;
  t <<= (u & 0x70) >> 4;
  return (int16_t)((u & 0x80) ? (0x84 - t) : (t - 0x84));
}

// FFmpeg's `ff_vorbis_channel_layout_offsets`, which is Chrome's
// `kOpusVorbisChannelMap` too: how a mapping-family-one stream of up to
// eight channels is reordered.
static const uint8_t TSI_VORBIS_ORDER[8][8] = {
    {0}, {0, 1}, {0, 2, 1}, {0, 1, 2, 3}, {0, 2, 1, 3, 4}, {0, 2, 1, 5, 3, 4}, {0, 2, 1, 6, 5, 3, 4}, {0, 2, 1, 7, 5, 6, 3, 4},
};

// An Ogg page's checksum: CRC-32 over the page with its own field zeroed,
// polynomial 0x04c11db7, no reflection and no final inversion.
static inline uint32_t tsi_ogg_crc(const uint8_t *p, size_t len) {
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

#endif
