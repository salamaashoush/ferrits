// Chrome's `H264AnnexBToAvcBitstreamConverter`, which turns OpenH264's Annex B
// into the length-prefixed NAL units a WebCodecs program gets unless it asked
// for Annex B, and writes the `AVCDecoderConfigurationRecord` a chunk's
// metadata describes it with whenever the parameter sets change.
//
// Only as much of `H264Parser` is here as the converter reads: the ids a
// slice and a parameter set name, and the profile, constraints, level,
// chroma format and depths the record carries. Where Chrome's parser would
// refuse the stream for one of those, this does too.

#include "h264_avc.h"

#include "except.h"

#include <stdlib.h>
#include <string.h>

enum { NAL_SLICE = 1, NAL_IDR = 5, NAL_SPS = 7, NAL_PPS = 8, NAL_AUD = 9, NAL_SPS_EXT = 13 };
enum { MAX_SPS = 32, MAX_PPS = 256 };

typedef struct {
  uint8_t *bytes;
  size_t size;
} Blob;

typedef struct {
  bool present;
  int profile_idc, constraints, level_idc, chroma_format_idc, depth_luma, depth_chroma;
} Sps;

typedef struct {
  bool present;
  int sps_id;
} Pps;

typedef struct {
  const uint8_t *data;
  size_t size;
} Unit;

struct TsiAvc {
  Blob sps[MAX_SPS], sps_ext[MAX_SPS], pps[MAX_PPS];
  Sps parsed_sps[MAX_SPS];
  Pps parsed_pps[MAX_PPS];
  int active_sps, active_pps;
  Unit *units;
  size_t units_cap;
  uint8_t *out;
  size_t out_cap;
  uint8_t *desc;
  size_t desc_size, desc_cap;
};

// `H264BitReader`: bits most significant first, with each emulation
// prevention byte, the 3 of a 0x000003, skipped.
typedef struct {
  const uint8_t *data;
  size_t left;
  unsigned curr, bits_in_curr, prev_two;
} Bits;

static void bits_init(Bits *b, const uint8_t *data, size_t size) {
  b->data = data;
  b->left = size;
  b->curr = 0;
  b->bits_in_curr = 0;
  b->prev_two = 0xffff;
}

static bool next_byte(Bits *b) {
  if (b->left < 1) return false;
  if (*b->data == 0x03 && (b->prev_two & 0xffff) == 0) {
    b->data++;
    b->left--;
    b->prev_two = 0xffff;
    if (b->left < 1) return false;
  }
  b->curr = *b->data++;
  b->left--;
  b->bits_in_curr = 8;
  b->prev_two = ((b->prev_two & 0xff) << 8) | b->curr;
  return true;
}

static bool read_bits(Bits *b, unsigned n, int *out) {
  unsigned v = 0;
  while (n > 0) {
    if (b->bits_in_curr == 0 && !next_byte(b)) return false;
    const unsigned take = n < b->bits_in_curr ? n : b->bits_in_curr;
    const unsigned shift = b->bits_in_curr - take;
    v = (v << take) | ((b->curr >> shift) & ((1u << take) - 1));
    b->bits_in_curr -= take;
    n -= take;
  }
  *out = (int)v;
  return true;
}

// Exp-Golomb, as `ReadUE` reads it: no more than 31 leading zeros.
static bool read_ue(Bits *b, int *out) {
  int bit = 0, zeros = -1;
  do {
    if (!read_bits(b, 1, &bit)) return false;
    zeros++;
  } while (bit == 0 && zeros < 32);
  if (zeros > 31) return false;
  int rest = 0;
  if (zeros > 0 && !read_bits(b, (unsigned)zeros, &rest)) return false;
  const long long value = (1LL << zeros) - 1 + rest;
  if (value > 0x7fffffff) return false;
  *out = (int)value;
  return true;
}

static void keep(Blob *blob, const uint8_t *data, size_t size) {
  uint8_t *bytes = realloc(blob->bytes, size ? size : 1);
  if (!bytes) tsi_throw_named("RangeError", "out of memory holding a parameter set");
  memcpy(bytes, data, size);
  blob->bytes = bytes;
  blob->size = size;
}

static void drop(Blob *blob) {
  free(blob->bytes);
  blob->bytes = NULL;
  blob->size = 0;
}

TsiAvc *tsi_avc_new(void) {
  TsiAvc *a = calloc(1, sizeof *a);
  if (!a) tsi_throw_named("RangeError", "out of memory making an H.264 converter");
  a->active_sps = a->active_pps = -1;
  return a;
}

void tsi_avc_free(TsiAvc *a) {
  if (!a) return;
  for (int i = 0; i < MAX_SPS; i++) {
    drop(&a->sps[i]);
    drop(&a->sps_ext[i]);
  }
  for (int i = 0; i < MAX_PPS; i++) drop(&a->pps[i]);
  free(a->units);
  free(a->out);
  free(a->desc);
  free(a);
}

// `FindStartCode`: the offset of the next 0x000001, taking one zero before
// it into a four-byte start code.
static bool find_start(const uint8_t *data, size_t size, size_t *offset, size_t *code_size) {
  for (size_t i = 2; i < size; i++) {
    const uint8_t *one = memchr(data + i, 1, size - i);
    if (!one) break;
    i = (size_t)(one - data);
    if (data[i - 2] == 0 && data[i - 1] == 0) {
      *offset = i - 2;
      *code_size = 3;
      if (*offset > 0 && data[*offset - 1] == 0) {
        (*offset)--;
        (*code_size)++;
      }
      return true;
    }
  }
  return false;
}

// `ParseSPS` as far as the record reads it.
static bool parse_sps(Bits *b, Sps *sps, int *id) {
  int flag = 0;
  if (!read_bits(b, 8, &sps->profile_idc)) return false;
  sps->constraints = 0;
  for (int i = 0; i < 6; i++) {
    if (!read_bits(b, 1, &flag)) return false;
    sps->constraints = (sps->constraints << 1) | flag;
  }
  if (!read_bits(b, 2, &flag) || !read_bits(b, 8, &sps->level_idc) || !read_ue(b, id) || *id >= MAX_SPS) return false;
  const int p = sps->profile_idc;
  sps->chroma_format_idc = 1;
  sps->depth_luma = sps->depth_chroma = 0;
  if (p == 100 || p == 110 || p == 122 || p == 244 || p == 44 || p == 83 || p == 86 || p == 118 || p == 128) {
    if (!read_ue(b, &sps->chroma_format_idc) || sps->chroma_format_idc >= 4) return false;
    if (sps->chroma_format_idc == 3 && !read_bits(b, 1, &flag)) return false;
    if (!read_ue(b, &sps->depth_luma) || sps->depth_luma >= 7) return false;
    if (!read_ue(b, &sps->depth_chroma) || sps->depth_chroma >= 7) return false;
  }
  sps->present = true;
  return true;
}

static bool grow(uint8_t **buffer, size_t *cap, size_t size) {
  if (size <= *cap) return true;
  size_t next = *cap ? *cap : 256;
  while (next < size) next *= 2;
  uint8_t *bytes = realloc(*buffer, next);
  if (!bytes) return false;
  *buffer = bytes;
  *cap = next;
  return true;
}

static void add_unit(TsiAvc *a, size_t *count, const uint8_t *data, size_t size) {
  if (*count == a->units_cap) {
    const size_t cap = a->units_cap ? a->units_cap * 2 : 16;
    Unit *units = realloc(a->units, cap * sizeof *units);
    if (!units) tsi_throw_named("RangeError", "out of memory converting H.264");
    a->units = units;
    a->units_cap = cap;
  }
  a->units[*count].data = data;
  a->units[*count].size = size;
  (*count)++;
}

// `AVCDecoderConfigurationRecord::Serialize`, with lengths of four bytes.
static bool serialize(TsiAvc *a, const bool *sps_in, const bool *pps_in) {
  const Sps *active = &a->parsed_sps[a->active_sps];
  const int p = active->profile_idc;
  // The four fields and the extensions after the lists are written for the
  // high profiles alone.
  const bool high = p == 100 || p == 110 || p == 122 || p == 144;
  size_t sps_count = 0, pps_count = 0, ext_count = 0, size = 7;
  for (int i = 0; i < MAX_SPS; i++) {
    if (!sps_in[i]) continue;
    sps_count++;
    size += 2 + a->sps[i].size;
    if (high && a->sps_ext[i].bytes) {
      ext_count++;
      size += 2 + a->sps_ext[i].size;
    }
  }
  for (int i = 0; i < MAX_PPS; i++) {
    if (!pps_in[i]) continue;
    pps_count++;
    size += 2 + a->pps[i].size;
  }
  if (sps_count > 0x1f || pps_count > 0xff) return false;
  if (high) {
    if (active->depth_luma > 4 || active->depth_chroma > 4 || ext_count > 0xff) return false;
    size += 4;
  }
  if (!grow(&a->desc, &a->desc_cap, size)) return false;
  uint8_t *w = a->desc;
  *w++ = 1;
  *w++ = (uint8_t)p;
  *w++ = (uint8_t)(active->constraints << 2);
  *w++ = (uint8_t)active->level_idc;
  *w++ = 0xfc | 3;
  *w++ = (uint8_t)(0xe0 | sps_count);
  for (int i = 0; i < MAX_SPS; i++) {
    if (!sps_in[i]) continue;
    *w++ = (uint8_t)(a->sps[i].size >> 8);
    *w++ = (uint8_t)a->sps[i].size;
    memcpy(w, a->sps[i].bytes, a->sps[i].size);
    w += a->sps[i].size;
  }
  *w++ = (uint8_t)pps_count;
  for (int i = 0; i < MAX_PPS; i++) {
    if (!pps_in[i]) continue;
    *w++ = (uint8_t)(a->pps[i].size >> 8);
    *w++ = (uint8_t)a->pps[i].size;
    memcpy(w, a->pps[i].bytes, a->pps[i].size);
    w += a->pps[i].size;
  }
  if (high) {
    *w++ = (uint8_t)(active->chroma_format_idc | 0xfc);
    *w++ = (uint8_t)(active->depth_luma | 0xf8);
    *w++ = (uint8_t)(active->depth_chroma | 0xf8);
    *w++ = (uint8_t)ext_count;
    for (int i = 0; i < MAX_SPS; i++) {
      if (!sps_in[i] || !a->sps_ext[i].bytes) continue;
      *w++ = (uint8_t)(a->sps_ext[i].size >> 8);
      *w++ = (uint8_t)a->sps_ext[i].size;
      memcpy(w, a->sps_ext[i].bytes, a->sps_ext[i].size);
      w += a->sps_ext[i].size;
    }
  }
  a->desc_size = (size_t)(w - a->desc);
  return true;
}

// `ConvertChunk`, with the parameter sets kept out of the bitstream.
bool tsi_avc_convert(TsiAvc *a, const uint8_t *in, size_t size, const uint8_t **out, size_t *out_size,
                     bool *changed_out) {
  bool sps_in[MAX_SPS] = {false}, pps_in[MAX_PPS] = {false};
  bool changed = false;
  int new_sps = -1, new_pps = -1;
  size_t count = 0, data_size = 0, offset = 0, code = 0;
  const uint8_t *stream = in;
  size_t left = size;
  while (find_start(stream, left, &offset, &code)) {
    stream += offset;
    left -= offset;
    if (left <= code) break;
    size_t length = left - code, next = 0, next_code = 0;
    if (find_start(stream + code, left - code, &next, &next_code)) length = next;
    const uint8_t *nal = stream + code;
    stream += code + length;
    left -= code + length;
    if (length == 0) break;
    Bits b;
    bits_init(&b, nal, length);
    int forbidden = 0, ref = 0, type = 0;
    if (!read_bits(&b, 1, &forbidden) || forbidden != 0 || !read_bits(&b, 2, &ref) || !read_bits(&b, 5, &type)) {
      return false;
    }
    if (type == NAL_AUD) continue;
    if (type == NAL_SPS) {
      Sps sps;
      int id = -1;
      if (!parse_sps(&b, &sps, &id)) return false;
      a->parsed_sps[id] = sps;
      keep(&a->sps[id], nal, length);
      drop(&a->sps_ext[id]);
      sps_in[id] = true;
      changed = true;
      continue;
    }
    if (type == NAL_SPS_EXT) {
      int id = -1;
      if (!read_ue(&b, &id) || id >= MAX_SPS) return false;
      keep(&a->sps_ext[id], nal, length);
      changed = true;
      continue;
    }
    if (type == NAL_PPS) {
      int id = -1, sps_id = -1;
      if (!read_ue(&b, &id) || id >= MAX_PPS || !read_ue(&b, &sps_id) || sps_id >= MAX_SPS) return false;
      if (!a->parsed_sps[sps_id].present) return false;
      a->parsed_pps[id].present = true;
      a->parsed_pps[id].sps_id = sps_id;
      keep(&a->pps[id], nal, length);
      pps_in[id] = true;
      sps_in[sps_id] = true;
      changed = true;
      continue;
    }
    if (type >= NAL_SLICE && type <= NAL_IDR) {
      int first_mb = 0, slice_type = 0, pps_id = -1;
      if (!read_ue(&b, &first_mb) || !read_ue(&b, &slice_type) || slice_type >= 10 || !read_ue(&b, &pps_id) ||
          pps_id >= MAX_PPS || !a->parsed_pps[pps_id].present) {
        return false;
      }
      const int sps_id = a->parsed_pps[pps_id].sps_id;
      if (!a->parsed_sps[sps_id].present) return false;
      new_pps = pps_id;
      new_sps = sps_id;
      pps_in[pps_id] = true;
      sps_in[sps_id] = true;
      if (new_sps != a->active_sps) changed = true;
    }
    add_unit(a, &count, nal, length);
    data_size += 4 + length;
  }
  if (!grow(&a->out, &a->out_cap, data_size ? data_size : 1)) return false;
  uint8_t *w = a->out;
  for (size_t i = 0; i < count; i++) {
    const size_t n = a->units[i].size;
    *w++ = (uint8_t)(n >> 24);
    *w++ = (uint8_t)(n >> 16);
    *w++ = (uint8_t)(n >> 8);
    *w++ = (uint8_t)n;
    memcpy(w, a->units[i].data, n);
    w += n;
  }
  if (changed) {
    if (new_sps < 0) new_sps = a->active_sps;
    if (new_pps < 0) new_pps = a->active_pps;
    if (new_sps < 0 || !a->parsed_sps[new_sps].present) return false;
    a->active_sps = new_sps;
    a->active_pps = new_pps;
    for (int i = 0; i < MAX_SPS; i++) {
      if (sps_in[i] && !a->sps[i].bytes) return false;
    }
    for (int i = 0; i < MAX_PPS; i++) {
      if (pps_in[i] && !a->pps[i].bytes) return false;
    }
    if (!serialize(a, sps_in, pps_in)) return false;
  }
  *out = a->out;
  *out_size = data_size;
  *changed_out = changed;
  return true;
}

const uint8_t *tsi_avc_description(const TsiAvc *a, size_t *size) {
  *size = a->desc_size;
  return a->desc;
}
