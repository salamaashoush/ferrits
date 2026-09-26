// Chrome's `H264Parser` and `H264BitReader`, for the decoder that drives a
// hardware H.264 decoder: every syntax element such a decoder is handed,
// read with the same range checks, and refused where Chrome refuses it, so a
// stream this rejects is one a page's hardware path rejects too. Interlaced
// pictures, slice groups and the extensions of annexes G and H are refused
// by name, as there.

#include "h264_parse.h"

#include "except.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

enum { MAX_SPS = 32, MAX_PPS = 256 };

typedef struct {
  const uint8_t *data;
  size_t left;
  unsigned curr, bits_in_curr, prev_two;
  size_t epb;
} Bits;

struct H264Parser {
  const uint8_t *stream;
  size_t stream_left;
  Bits br;
  H264Sps *sps[MAX_SPS];
  H264Pps *pps[MAX_PPS];
};

static void br_init(Bits *b, const uint8_t *data, size_t size) {
  b->data = data;
  b->left = size;
  b->curr = 0;
  b->bits_in_curr = 0;
  b->prev_two = 0xffff;
  b->epb = 0;
}

// `UpdateCurrByte`: the next byte, with an emulation prevention byte, the 3
// of a 0x000003, skipped and counted.
static bool br_next(Bits *b) {
  if (b->left < 1) return false;
  if (*b->data == 0x03 && (b->prev_two & 0xffff) == 0) {
    b->data++;
    b->left--;
    b->epb++;
    b->prev_two = 0xffff;
    if (b->left < 1) return false;
  }
  b->curr = *b->data++;
  b->left--;
  b->bits_in_curr = 8;
  b->prev_two = ((b->prev_two & 0xff) << 8) | b->curr;
  return true;
}

static bool br_bits(Bits *b, unsigned n, int *out) {
  unsigned left = n, v = 0;
  while (b->bits_in_curr < left) {
    v |= (b->curr & ((1u << b->bits_in_curr) - 1u)) << (left - b->bits_in_curr);
    left -= b->bits_in_curr;
    if (!br_next(b)) return false;
  }
  v |= b->curr >> (b->bits_in_curr - left);
  v &= n == 32 ? 0xffffffffu : (1u << n) - 1u;
  b->bits_in_curr -= left;
  *out = (int)v;
  return true;
}

static bool br_bool(Bits *b, bool *out) {
  int v = 0;
  if (!br_bits(b, 1, &v)) return false;
  *out = v != 0;
  return true;
}

static size_t br_bits_left(const Bits *b) {
  return b->bits_in_curr + b->left * 8;
}

// `HasMoreRBSPData`: anything before the stop bit, or any byte after it that
// is not zero.
static bool br_more(Bits *b) {
  if (b->bits_in_curr == 0 && !br_next(b)) return false;
  if ((b->curr & ((1u << (b->bits_in_curr - 1)) - 1)) != 0) return true;
  for (size_t i = 0; i < b->left; i++) {
    if (b->data[i] != 0) return true;
  }
  b->left = 0;
  return false;
}

static bool br_ue(Bits *b, int *out) {
  int bit = 0, zeros = -1, rest = 0;
  do {
    if (!br_bits(b, 1, &bit)) return false;
    zeros++;
  } while (bit == 0);
  if (zeros > 31) return false;
  unsigned value = (1u << zeros) - 1u;
  if (zeros == 31) {
    if (!br_bits(b, 31, &rest)) return false;
    if (rest != 0) return false;
    *out = (int)value;
    return true;
  }
  if (zeros > 0) {
    if (!br_bits(b, (unsigned)zeros, &rest)) return false;
    value += (unsigned)rest;
  }
  *out = (int)value;
  return true;
}

static bool br_se(Bits *b, int *out) {
  int ue = 0;
  if (!br_ue(b, &ue)) return false;
  *out = ue % 2 == 0 ? -(ue / 2) : ue / 2 + 1;
  return true;
}

#define BITS(n, out) do { if (!br_bits(br, (n), (out))) return H264_INVALID; } while (0)
#define FLAG(out) do { if (!br_bool(br, (out))) return H264_INVALID; } while (0)
#define UE(out) do { if (!br_ue(br, (out))) return H264_INVALID; } while (0)
#define SE(out) do { if (!br_se(br, (out))) return H264_INVALID; } while (0)
#define CHECK(cond) do { if (!(cond)) return H264_INVALID; } while (0)
#define RANGE(v, lo, hi) CHECK((v) >= (lo) && (v) <= (hi))

H264Parser *h264_parser_new(void) {
  H264Parser *p = calloc(1, sizeof *p);
  if (!p) tsi_throw_named("RangeError", "out of memory making an H.264 parser");
  return p;
}

void h264_parser_reset(H264Parser *p) {
  for (int i = 0; i < MAX_SPS; i++) {
    free(p->sps[i]);
    p->sps[i] = NULL;
  }
  for (int i = 0; i < MAX_PPS; i++) {
    free(p->pps[i]);
    p->pps[i] = NULL;
  }
  p->stream = NULL;
  p->stream_left = 0;
}

void h264_parser_free(H264Parser *p) {
  if (!p) return;
  h264_parser_reset(p);
  free(p);
}

void h264_parser_stream(H264Parser *p, const uint8_t *data, size_t size) {
  p->stream = data;
  p->stream_left = size;
}

const H264Sps *h264_sps(const H264Parser *p, int id) {
  return id >= 0 && id < MAX_SPS ? p->sps[id] : NULL;
}

const H264Pps *h264_pps(const H264Parser *p, int id) {
  return id >= 0 && id < MAX_PPS ? p->pps[id] : NULL;
}

// `FindStartCode`: the next 0x000001, one zero before it taken into a
// four-byte start code.
static bool find_start(const uint8_t *data, size_t size, size_t *offset, size_t *code) {
  for (size_t i = 2; i < size; i++) {
    const uint8_t *one = memchr(data + i, 1, size - i);
    if (!one) break;
    i = (size_t)(one - data);
    if (data[i - 2] == 0 && data[i - 1] == 0) {
      *offset = i - 2;
      *code = 3;
      if (*offset > 0 && data[*offset - 1] == 0) {
        (*offset)--;
        (*code)++;
      }
      return true;
    }
  }
  return false;
}

H264Result h264_next_nalu(H264Parser *p, H264Nalu *nalu) {
  size_t offset = 0, code = 0;
  if (!find_start(p->stream, p->stream_left, &offset, &code)) {
    p->stream_left = 0;
    return H264_END;
  }
  p->stream += offset;
  p->stream_left -= offset;
  if (p->stream_left <= code) {
    p->stream_left = 0;
    return H264_END;
  }
  size_t length = p->stream_left - code, next = 0, next_code = 0;
  if (find_start(p->stream + code, p->stream_left - code, &next, &next_code)) length = next;
  nalu->data = p->stream + code;
  nalu->size = length;
  p->stream += code + length;
  p->stream_left -= code + length;
  if (length == 0) {
    p->stream_left = 0;
    return H264_END;
  }
  Bits *br = &p->br;
  br_init(br, nalu->data, nalu->size);
  int forbidden = 0;
  BITS(1, &forbidden);
  CHECK(forbidden == 0);
  BITS(2, &nalu->ref_idc);
  BITS(5, &nalu->type);
  return H264_OK;
}

static const uint8_t DEFAULT_4X4_INTRA[16] = {6, 13, 13, 20, 20, 20, 28, 28, 28, 28, 32, 32, 32, 37, 37, 42};
static const uint8_t DEFAULT_4X4_INTER[16] = {10, 14, 14, 20, 20, 20, 24, 24, 24, 24, 27, 27, 27, 30, 30, 34};
static const uint8_t DEFAULT_8X8_INTRA[64] = {
  6,  10, 10, 13, 11, 13, 16, 16, 16, 16, 18, 18, 18, 18, 18, 23, 23, 23, 23, 23, 23, 25,
  25, 25, 25, 25, 25, 25, 27, 27, 27, 27, 27, 27, 27, 27, 29, 29, 29, 29, 29, 29, 29, 31,
  31, 31, 31, 31, 31, 33, 33, 33, 33, 33, 36, 36, 36, 36, 38, 38, 38, 40, 40, 42,
};
static const uint8_t DEFAULT_8X8_INTER[64] = {
  9,  13, 13, 15, 13, 15, 17, 17, 17, 17, 19, 19, 19, 19, 19, 21, 21, 21, 21, 21, 21, 22,
  22, 22, 22, 22, 22, 22, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 27,
  27, 27, 27, 27, 27, 28, 28, 28, 28, 28, 30, 30, 30, 30, 32, 32, 32, 33, 33, 35,
};

static void default_4x4(int i, uint8_t lists[6][16]) {
  memcpy(lists[i], i < 3 ? DEFAULT_4X4_INTRA : DEFAULT_4X4_INTER, 16);
}

static void default_8x8(int i, uint8_t lists[6][64]) {
  memcpy(lists[i], i % 2 == 0 ? DEFAULT_8X8_INTRA : DEFAULT_8X8_INTER, 64);
}

// Table 7-2's fall-back rules: the first of a kind from `intra` or `inter`,
// each after it from the one before.
static void fallback_4x4(int i, const uint8_t *intra, const uint8_t *inter, uint8_t lists[6][16]) {
  if (i == 0) memcpy(lists[0], intra, 16);
  else if (i == 3) memcpy(lists[3], inter, 16);
  else memcpy(lists[i], lists[i - 1], 16);
}

static void fallback_8x8(int i, const uint8_t *intra, const uint8_t *inter, uint8_t lists[6][64]) {
  if (i == 0) memcpy(lists[0], intra, 64);
  else if (i == 1) memcpy(lists[1], inter, 64);
  else memcpy(lists[i], lists[i - 2], 64);
}

static H264Result scaling_list(Bits *br, uint8_t *list, int size, bool *use_default) {
  int last = 8, next = 8, delta = 0;
  *use_default = false;
  for (int j = 0; j < size; j++) {
    if (next != 0) {
      SE(&delta);
      RANGE(delta, -128, 127);
      next = (last + delta + 256) & 0xff;
      if (j == 0 && next == 0) {
        *use_default = true;
        return H264_OK;
      }
    }
    list[j] = (uint8_t)(next == 0 ? last : next);
    last = list[j];
  }
  return H264_OK;
}

static H264Result sps_scaling_lists(Bits *br, H264Sps *sps) {
  bool present = false, use_default = false;
  for (int i = 0; i < 6; i++) {
    FLAG(&present);
    if (present) {
      H264Result r = scaling_list(br, sps->scaling_list4x4[i], 16, &use_default);
      if (r != H264_OK) return r;
      if (use_default) default_4x4(i, sps->scaling_list4x4);
    } else {
      fallback_4x4(i, DEFAULT_4X4_INTRA, DEFAULT_4X4_INTER, sps->scaling_list4x4);
    }
  }
  for (int i = 0; i < (sps->chroma_format_idc != 3 ? 2 : 6); i++) {
    FLAG(&present);
    if (present) {
      H264Result r = scaling_list(br, sps->scaling_list8x8[i], 64, &use_default);
      if (r != H264_OK) return r;
      if (use_default) default_8x8(i, sps->scaling_list8x8);
    } else {
      fallback_8x8(i, DEFAULT_8X8_INTRA, DEFAULT_8X8_INTER, sps->scaling_list8x8);
    }
  }
  return H264_OK;
}

static H264Result pps_scaling_lists(Bits *br, const H264Sps *sps, H264Pps *pps) {
  bool present = false, use_default = false;
  for (int i = 0; i < 6; i++) {
    FLAG(&present);
    if (present) {
      H264Result r = scaling_list(br, pps->scaling_list4x4[i], 16, &use_default);
      if (r != H264_OK) return r;
      if (use_default) default_4x4(i, pps->scaling_list4x4);
    } else if (!sps->seq_scaling_matrix_present) {
      fallback_4x4(i, DEFAULT_4X4_INTRA, DEFAULT_4X4_INTER, pps->scaling_list4x4);
    } else {
      fallback_4x4(i, sps->scaling_list4x4[0], sps->scaling_list4x4[3], pps->scaling_list4x4);
    }
  }
  if (!pps->transform_8x8_mode) return H264_OK;
  for (int i = 0; i < (sps->chroma_format_idc != 3 ? 2 : 6); i++) {
    FLAG(&present);
    if (present) {
      H264Result r = scaling_list(br, pps->scaling_list8x8[i], 64, &use_default);
      if (r != H264_OK) return r;
      if (use_default) default_8x8(i, pps->scaling_list8x8);
    } else if (!sps->seq_scaling_matrix_present) {
      fallback_8x8(i, DEFAULT_8X8_INTRA, DEFAULT_8X8_INTER, pps->scaling_list8x8);
    } else {
      fallback_8x8(i, sps->scaling_list8x8[0], sps->scaling_list8x8[1], pps->scaling_list8x8);
    }
  }
  return H264_OK;
}

static H264Result skip_hrd(Bits *br, bool *present) {
  bool flag = false;
  int data = 0, count = 0;
  FLAG(&flag);
  if (!flag) return H264_OK;
  *present = true;
  UE(&count);
  RANGE(count, 0, 31);
  BITS(8, &data);
  for (int i = 0; i <= count; i++) {
    UE(&data);
    UE(&data);
    FLAG(&flag);
  }
  BITS(20, &data);
  return H264_OK;
}

static const int SAR_WIDTH[] = {0, 1, 12, 10, 16, 40, 24, 20, 32, 80, 18, 15, 64, 160, 4, 3, 2};
static const int SAR_HEIGHT[] = {0, 1, 11, 11, 11, 33, 11, 11, 11, 33, 11, 11, 33, 99, 3, 2, 1};

static H264Result vui(Bits *br, H264Sps *sps) {
  bool flag = false;
  int data = 0;
  FLAG(&flag);
  if (flag) {
    int idc = 0;
    BITS(8, &idc);
    if (idc == 255) {
      BITS(16, &sps->sar_width);
      BITS(16, &sps->sar_height);
    } else {
      RANGE(idc, 0, 16);
      sps->sar_width = SAR_WIDTH[idc];
      sps->sar_height = SAR_HEIGHT[idc];
    }
  }
  FLAG(&flag);
  if (flag) FLAG(&flag);
  FLAG(&sps->video_signal_type_present);
  if (sps->video_signal_type_present) {
    BITS(3, &sps->video_format);
    FLAG(&sps->video_full_range);
    FLAG(&sps->colour_description_present);
    if (sps->colour_description_present) {
      BITS(8, &sps->colour_primaries);
      BITS(8, &sps->transfer_characteristics);
      BITS(8, &sps->matrix_coefficients);
    }
  }
  FLAG(&flag);
  if (flag) {
    UE(&data);
    UE(&data);
  }
  FLAG(&flag);
  if (flag) {
    BITS(16, &data);
    BITS(16, &data);
    BITS(16, &data);
    BITS(16, &data);
    FLAG(&flag);
  }
  bool hrd = false;
  H264Result r = skip_hrd(br, &hrd);
  if (r != H264_OK) return r;
  r = skip_hrd(br, &hrd);
  if (r != H264_OK) return r;
  if (hrd) FLAG(&flag);
  FLAG(&flag);
  FLAG(&sps->bitstream_restriction);
  if (sps->bitstream_restriction) {
    FLAG(&flag);
    UE(&data);
    UE(&data);
    UE(&data);
    UE(&data);
    UE(&sps->max_num_reorder_frames);
    UE(&sps->max_dec_frame_buffering);
    CHECK(sps->max_dec_frame_buffering >= sps->max_num_ref_frames);
    RANGE(sps->max_num_reorder_frames, 0, sps->max_dec_frame_buffering);
  }
  return H264_OK;
}

static H264Result parse_sps(Bits *br, H264Sps *sps) {
  int data = 0;
  BITS(8, &sps->profile_idc);
  FLAG(&sps->constraint_set0);
  FLAG(&sps->constraint_set1);
  FLAG(&sps->constraint_set2);
  FLAG(&sps->constraint_set3);
  FLAG(&sps->constraint_set4);
  FLAG(&sps->constraint_set5);
  BITS(2, &data);
  BITS(8, &sps->level_idc);
  UE(&sps->id);
  CHECK(sps->id < MAX_SPS);
  const int p = sps->profile_idc;
  if (p == 100 || p == 110 || p == 122 || p == 244 || p == 44 || p == 83 || p == 86 || p == 118 || p == 128) {
    UE(&sps->chroma_format_idc);
    CHECK(sps->chroma_format_idc < 4);
    if (sps->chroma_format_idc == 3) FLAG(&sps->separate_colour_plane);
    UE(&sps->bit_depth_luma_minus8);
    CHECK(sps->bit_depth_luma_minus8 < 7);
    UE(&sps->bit_depth_chroma_minus8);
    CHECK(sps->bit_depth_chroma_minus8 < 7);
    FLAG(&sps->qpprime_y_zero_transform_bypass);
    FLAG(&sps->seq_scaling_matrix_present);
    if (sps->seq_scaling_matrix_present) {
      H264Result r = sps_scaling_lists(br, sps);
      if (r != H264_OK) return r;
    } else {
      memset(sps->scaling_list4x4, 16, sizeof sps->scaling_list4x4);
      memset(sps->scaling_list8x8, 16, sizeof sps->scaling_list8x8);
    }
  } else {
    sps->chroma_format_idc = 1;
    memset(sps->scaling_list4x4, 16, sizeof sps->scaling_list4x4);
    memset(sps->scaling_list8x8, 16, sizeof sps->scaling_list8x8);
  }
  sps->chroma_array_type = sps->separate_colour_plane ? 0 : sps->chroma_format_idc;
  UE(&sps->log2_max_frame_num_minus4);
  CHECK(sps->log2_max_frame_num_minus4 < 13);
  UE(&sps->pic_order_cnt_type);
  CHECK(sps->pic_order_cnt_type < 3);
  if (sps->pic_order_cnt_type == 0) {
    UE(&sps->log2_max_pic_order_cnt_lsb_minus4);
    CHECK(sps->log2_max_pic_order_cnt_lsb_minus4 < 13);
    sps->expected_delta_per_pic_order_cnt_cycle = 0;
  } else if (sps->pic_order_cnt_type == 1) {
    FLAG(&sps->delta_pic_order_always_zero);
    SE(&sps->offset_for_non_ref_pic);
    SE(&sps->offset_for_top_to_bottom_field);
    UE(&sps->num_ref_frames_in_pic_order_cnt_cycle);
    CHECK(sps->num_ref_frames_in_pic_order_cnt_cycle < 255);
    long long sum = 0;
    for (int i = 0; i < sps->num_ref_frames_in_pic_order_cnt_cycle; i++) {
      SE(&sps->offset_for_ref_frame[i]);
      sum += sps->offset_for_ref_frame[i];
    }
    CHECK(sum >= INT_MIN && sum <= INT_MAX);
    sps->expected_delta_per_pic_order_cnt_cycle = (int)sum;
  }
  UE(&sps->max_num_ref_frames);
  FLAG(&sps->gaps_in_frame_num_value_allowed);
  UE(&sps->pic_width_in_mbs_minus1);
  RANGE(sps->pic_width_in_mbs_minus1, 0, 543);
  UE(&sps->pic_height_in_map_units_minus1);
  RANGE(sps->pic_height_in_map_units_minus1, 0, 543);
  FLAG(&sps->frame_mbs_only);
  if (!sps->frame_mbs_only) FLAG(&sps->mb_adaptive_frame_field);
  FLAG(&sps->direct_8x8_inference);
  FLAG(&sps->frame_cropping);
  if (sps->frame_cropping) {
    UE(&sps->crop_left);
    UE(&sps->crop_right);
    UE(&sps->crop_top);
    UE(&sps->crop_bottom);
  }
  FLAG(&sps->vui_present);
  if (sps->vui_present) return vui(br, sps);
  return H264_OK;
}

H264Result h264_parse_sps(H264Parser *p, int *id) {
  *id = -1;
  H264Sps *sps = calloc(1, sizeof *sps);
  if (!sps) tsi_throw_named("RangeError", "out of memory parsing H.264");
  const H264Result r = parse_sps(&p->br, sps);
  if (r != H264_OK) {
    free(sps);
    return r;
  }
  *id = sps->id;
  free(p->sps[sps->id]);
  p->sps[sps->id] = sps;
  return H264_OK;
}

static H264Result parse_pps(H264Parser *p, H264Pps *pps) {
  Bits *br = &p->br;
  UE(&pps->id);
  RANGE(pps->id, 0, 255);
  UE(&pps->sps_id);
  CHECK(pps->sps_id < MAX_SPS);
  const H264Sps *sps = p->sps[pps->sps_id];
  CHECK(sps);
  FLAG(&pps->entropy_coding_mode);
  FLAG(&pps->bottom_field_pic_order_in_frame_present);
  UE(&pps->num_slice_groups_minus1);
  if (pps->num_slice_groups_minus1 > 1) return H264_UNSUPPORTED;
  UE(&pps->num_ref_idx_l0_default_active_minus1);
  CHECK(pps->num_ref_idx_l0_default_active_minus1 < 32);
  UE(&pps->num_ref_idx_l1_default_active_minus1);
  CHECK(pps->num_ref_idx_l1_default_active_minus1 < 32);
  FLAG(&pps->weighted_pred);
  BITS(2, &pps->weighted_bipred_idc);
  CHECK(pps->weighted_bipred_idc < 3);
  SE(&pps->pic_init_qp_minus26);
  RANGE(pps->pic_init_qp_minus26, -26, 25);
  SE(&pps->pic_init_qs_minus26);
  RANGE(pps->pic_init_qs_minus26, -26, 25);
  SE(&pps->chroma_qp_index_offset);
  RANGE(pps->chroma_qp_index_offset, -12, 12);
  pps->second_chroma_qp_index_offset = pps->chroma_qp_index_offset;
  FLAG(&pps->deblocking_filter_control_present);
  FLAG(&pps->constrained_intra_pred);
  FLAG(&pps->redundant_pic_cnt_present);
  // Baseline and main have nothing past this, and Chrome ignores what a
  // stream puts there anyway.
  if (br_more(br) && sps->profile_idc != 66 && sps->profile_idc != 77) {
    FLAG(&pps->transform_8x8_mode);
    FLAG(&pps->pic_scaling_matrix_present);
    if (pps->pic_scaling_matrix_present) {
      H264Result r = pps_scaling_lists(br, sps, pps);
      if (r != H264_OK) return r;
    }
    SE(&pps->second_chroma_qp_index_offset);
    RANGE(pps->second_chroma_qp_index_offset, -12, 12);
  }
  return H264_OK;
}

H264Result h264_parse_pps(H264Parser *p, int *id) {
  *id = -1;
  H264Pps *pps = calloc(1, sizeof *pps);
  if (!pps) tsi_throw_named("RangeError", "out of memory parsing H.264");
  const H264Result r = parse_pps(p, pps);
  if (r != H264_OK) {
    free(pps);
    return r;
  }
  *id = pps->id;
  free(p->pps[pps->id]);
  p->pps[pps->id] = pps;
  return H264_OK;
}

bool h264_slice_is_p(const H264Slice *s) { return s->slice_type % 5 == H264_SLICE_P; }
bool h264_slice_is_b(const H264Slice *s) { return s->slice_type % 5 == H264_SLICE_B; }
bool h264_slice_is_i(const H264Slice *s) { return s->slice_type % 5 == H264_SLICE_I; }
bool h264_slice_is_sp(const H264Slice *s) { return s->slice_type % 5 == H264_SLICE_SP; }
bool h264_slice_is_si(const H264Slice *s) { return s->slice_type % 5 == H264_SLICE_SI; }

static H264Result list_modification(Bits *br, int active_minus1, H264PicNumMod *mods) {
  if (active_minus1 >= 32) return H264_INVALID;
  for (int i = 0; i < 32; i++) {
    UE(&mods[i].idc);
    CHECK(mods[i].idc < 4);
    if (mods[i].idc == 0 || mods[i].idc == 1 || mods[i].idc == 2) {
      UE(&mods[i].value);
    } else {
      return i == 0 ? H264_INVALID : H264_OK;
    }
  }
  int end = 0;
  UE(&end);
  CHECK(end == 3);
  return H264_OK;
}

static H264Result weights(Bits *br, int active_minus1, int chroma_array_type, int luma_denom, int chroma_denom,
    H264Weights *w) {
  const int luma_default = 1 << luma_denom, chroma_default = 1 << chroma_denom;
  for (int i = 0; i < active_minus1 + 1; i++) {
    FLAG(&w->luma_weight_flag);
    if (w->luma_weight_flag) {
      SE(&w->luma_weight[i]);
      RANGE(w->luma_weight[i], -128, 127);
      SE(&w->luma_offset[i]);
      RANGE(w->luma_offset[i], -128, 127);
    } else {
      w->luma_weight[i] = luma_default;
      w->luma_offset[i] = 0;
    }
    if (chroma_array_type != 0) {
      FLAG(&w->chroma_weight_flag);
      for (int j = 0; j < 2; j++) {
        if (w->chroma_weight_flag) {
          SE(&w->chroma_weight[i][j]);
          RANGE(w->chroma_weight[i][j], -128, 127);
          SE(&w->chroma_offset[i][j]);
          RANGE(w->chroma_offset[i][j], -128, 127);
        } else {
          w->chroma_weight[i][j] = chroma_default;
          w->chroma_offset[i][j] = 0;
        }
      }
    }
  }
  return H264_OK;
}

static H264Result marking(Bits *br, H264Slice *s) {
  if (s->idr_pic_flag) {
    FLAG(&s->no_output_of_prior_pics);
    FLAG(&s->long_term_reference);
    return H264_OK;
  }
  FLAG(&s->adaptive_ref_pic_marking);
  if (!s->adaptive_ref_pic_marking) return H264_OK;
  for (int i = 0; i < 32; i++) {
    H264Marking *m = &s->marking[i];
    UE(&m->operation);
    if (m->operation == 0) return H264_OK;
    if (m->operation == 1 || m->operation == 3) UE(&m->difference_of_pic_nums_minus1);
    if (m->operation == 2) UE(&m->long_term_pic_num);
    if (m->operation == 3 || m->operation == 6) UE(&m->long_term_frame_idx);
    if (m->operation == 4) UE(&m->max_long_term_frame_idx_plus1);
    if (m->operation > 6) return H264_INVALID;
  }
  return H264_UNSUPPORTED;
}

H264Result h264_parse_slice(H264Parser *p, const H264Nalu *nalu, H264Slice *s) {
  Bits *br = &p->br;
  memset(s, 0, sizeof *s);
  s->idr_pic_flag = nalu->type == H264_NAL_IDR;
  s->nal_ref_idc = nalu->ref_idc;
  s->nalu_data = nalu->data;
  s->nalu_size = nalu->size;
  UE(&s->first_mb_in_slice);
  UE(&s->slice_type);
  CHECK(s->slice_type < 10);
  UE(&s->pps_id);
  const H264Pps *pps = h264_pps(p, s->pps_id);
  CHECK(pps);
  const H264Sps *sps = h264_sps(p, pps->sps_id);
  CHECK(sps);
  if (sps->separate_colour_plane) return H264_UNSUPPORTED;
  BITS((unsigned)sps->log2_max_frame_num_minus4 + 4, &s->frame_num);
  if (!sps->frame_mbs_only) {
    FLAG(&s->field_pic_flag);
    if (s->field_pic_flag) return H264_UNSUPPORTED;
  }
  const long long mbs =
    (long long)(sps->pic_width_in_mbs_minus1 + 1) * (sps->pic_height_in_map_units_minus1 + 1) * (2 - sps->frame_mbs_only);
  RANGE((long long)s->first_mb_in_slice, 0, mbs - 1);
  if (s->idr_pic_flag) {
    UE(&s->idr_pic_id);
    RANGE(s->idr_pic_id, 0, 65535);
  }
  if (sps->pic_order_cnt_type == 0) {
    BITS((unsigned)sps->log2_max_pic_order_cnt_lsb_minus4 + 4, &s->pic_order_cnt_lsb);
    if (pps->bottom_field_pic_order_in_frame_present && !s->field_pic_flag) SE(&s->delta_pic_order_cnt_bottom);
  }
  if (sps->pic_order_cnt_type == 1 && !sps->delta_pic_order_always_zero) {
    SE(&s->delta_pic_order_cnt0);
    if (pps->bottom_field_pic_order_in_frame_present && !s->field_pic_flag) SE(&s->delta_pic_order_cnt1);
  }
  if (pps->redundant_pic_cnt_present) {
    UE(&s->redundant_pic_cnt);
    CHECK(s->redundant_pic_cnt < 128);
  }
  if (h264_slice_is_b(s)) FLAG(&s->direct_spatial_mv_pred);
  if (h264_slice_is_p(s) || h264_slice_is_sp(s) || h264_slice_is_b(s)) {
    FLAG(&s->num_ref_idx_active_override);
    if (s->num_ref_idx_active_override) {
      UE(&s->num_ref_idx_l0_active_minus1);
      if (h264_slice_is_b(s)) UE(&s->num_ref_idx_l1_active_minus1);
    } else {
      s->num_ref_idx_l0_active_minus1 = pps->num_ref_idx_l0_default_active_minus1;
      if (h264_slice_is_b(s)) s->num_ref_idx_l1_active_minus1 = pps->num_ref_idx_l1_default_active_minus1;
    }
  }
  CHECK(s->num_ref_idx_l0_active_minus1 < 16 && s->num_ref_idx_l1_active_minus1 < 16);
  if (nalu->type == H264_NAL_SLICE_EXTENSION) return H264_UNSUPPORTED;
  H264Result r = H264_OK;
  if (!h264_slice_is_i(s) && !h264_slice_is_si(s)) {
    FLAG(&s->ref_pic_list_modification_l0);
    if (s->ref_pic_list_modification_l0) {
      r = list_modification(br, s->num_ref_idx_l0_active_minus1, s->mods_l0);
      if (r != H264_OK) return r;
    }
  }
  if (h264_slice_is_b(s)) {
    FLAG(&s->ref_pic_list_modification_l1);
    if (s->ref_pic_list_modification_l1) {
      r = list_modification(br, s->num_ref_idx_l1_active_minus1, s->mods_l1);
      if (r != H264_OK) return r;
    }
  }
  if ((pps->weighted_pred && (h264_slice_is_p(s) || h264_slice_is_sp(s))) ||
      (pps->weighted_bipred_idc == 1 && h264_slice_is_b(s))) {
    UE(&s->luma_log2_weight_denom);
    CHECK(s->luma_log2_weight_denom < 8);
    if (sps->chroma_array_type != 0) UE(&s->chroma_log2_weight_denom);
    CHECK(s->chroma_log2_weight_denom < 8);
    r = weights(br, s->num_ref_idx_l0_active_minus1, sps->chroma_array_type, s->luma_log2_weight_denom,
                s->chroma_log2_weight_denom, &s->weights_l0);
    if (r != H264_OK) return r;
    if (h264_slice_is_b(s)) {
      r = weights(br, s->num_ref_idx_l1_active_minus1, sps->chroma_array_type, s->luma_log2_weight_denom,
                  s->chroma_log2_weight_denom, &s->weights_l1);
      if (r != H264_OK) return r;
    }
  }
  if (nalu->ref_idc != 0) {
    r = marking(br, s);
    if (r != H264_OK) return r;
  }
  if (pps->entropy_coding_mode && !h264_slice_is_i(s) && !h264_slice_is_si(s)) {
    UE(&s->cabac_init_idc);
    CHECK(s->cabac_init_idc < 3);
  }
  SE(&s->slice_qp_delta);
  const int qp_bd_offset = 6 * sps->bit_depth_luma_minus8, base_qp = 26 + pps->pic_init_qp_minus26;
  RANGE(s->slice_qp_delta, -qp_bd_offset - base_qp, 51 - base_qp);
  if (h264_slice_is_sp(s) || h264_slice_is_si(s)) {
    if (h264_slice_is_sp(s)) FLAG(&s->sp_for_switch);
    SE(&s->slice_qs_delta);
    const int base_qs = 26 + pps->pic_init_qs_minus26;
    RANGE(s->slice_qs_delta, -base_qs, 51 - base_qs);
  }
  if (pps->deblocking_filter_control_present) {
    UE(&s->disable_deblocking_filter_idc);
    CHECK(s->disable_deblocking_filter_idc < 3);
    if (s->disable_deblocking_filter_idc != 1) {
      SE(&s->slice_alpha_c0_offset_div2);
      RANGE(s->slice_alpha_c0_offset_div2, -6, 6);
      SE(&s->slice_beta_offset_div2);
      RANGE(s->slice_beta_offset_div2, -6, 6);
    }
  }
  if (pps->num_slice_groups_minus1 > 0) return H264_UNSUPPORTED;
  s->header_bit_size = (s->nalu_size - br->epb) * 8 - br_bits_left(br);
  return H264_OK;
}

H264Result h264_parse_sei_recovery(H264Parser *p, int *recovery_frame_cnt) {
  Bits *br = &p->br;
  *recovery_frame_cnt = -1;
  int messages = 0;
  do {
    long long type = 0, size = 0;
    int byte = 0;
    BITS(8, &byte);
    while (byte == 0xff) {
      type += 255;
      BITS(8, &byte);
    }
    type += byte;
    BITS(8, &byte);
    while (byte == 0xff) {
      size += 255;
      BITS(8, &byte);
    }
    size += byte;
    CHECK(type <= INT_MAX && size * 8 <= INT_MAX);
    long long remain = size * 8;
    const size_t before = br_bits_left(br);
    if (type == 6) {
      int count = 0, slice_group = 0;
      bool flag = false;
      UE(&count);
      FLAG(&flag);
      FLAG(&flag);
      BITS(2, &slice_group);
      RANGE(slice_group, 0, 2);
      if (*recovery_frame_cnt < 0) *recovery_frame_cnt = count;
    }
    remain -= (long long)(before - br_bits_left(br));
    CHECK(remain >= 0);
    while (remain > 0) {
      int skip = 0;
      const unsigned n = remain > 16 ? 16 : (unsigned)remain;
      BITS(n, &skip);
      remain -= n;
    }
    if (++messages > 64) return H264_INVALID;
  } while (br_more(br));
  return H264_OK;
}

bool h264_sps_coded_size(const H264Sps *sps, int *width, int *height) {
  const int map_unit = sps->frame_mbs_only ? 16 : 32;
  *width = 16 * (sps->pic_width_in_mbs_minus1 + 1);
  *height = map_unit * (sps->pic_height_in_map_units_minus1 + 1);
  return true;
}

bool h264_sps_visible_rect(const H264Sps *sps, int *x, int *y, int *width, int *height) {
  int w = 0, h = 0;
  h264_sps_coded_size(sps, &w, &h);
  if (!sps->frame_cropping) {
    *x = *y = 0;
    *width = w;
    *height = h;
    return true;
  }
  int unit_x = 1, unit_y = sps->frame_mbs_only ? 1 : 2;
  if (sps->chroma_array_type != 0) {
    unit_x = sps->chroma_format_idc > 2 ? 1 : 2;
    unit_y = (sps->chroma_format_idc > 1 ? 1 : 2) * (sps->frame_mbs_only ? 1 : 2);
  }
  if (w / unit_x < sps->crop_left || w / unit_x < sps->crop_right || h / unit_y < sps->crop_top ||
      h / unit_y < sps->crop_bottom) {
    return false;
  }
  const int left = unit_x * sps->crop_left, right = unit_x * sps->crop_right;
  const int top = unit_y * sps->crop_top, bottom = unit_y * sps->crop_bottom;
  if (w - left <= right || h - top <= bottom) return false;
  *x = left;
  *y = top;
  *width = w - left - right;
  *height = h - top - bottom;
  return true;
}

int h264_level_max_dpb_mbs(int level) {
  switch (level) {
    case 9: case 10: return 396;
    case 11: return 900;
    case 12: case 13: case 20: return 2376;
    case 21: return 4752;
    case 22: case 30: return 8100;
    case 31: return 18000;
    case 32: return 20480;
    case 40: case 41: return 32768;
    case 42: return 34816;
    case 50: return 110400;
    case 51: case 52: return 184320;
    case 60: case 61: case 62: return 696320;
    default: return 0;
  }
}

// `AVC::AnalyzeAnnexB`'s answer to whether a chunk can start a stream: its
// first slice is an IDR with an SPS and a PPS before it, or it carries a
// recovery point that recovers at once.
bool h264_is_key_frame(const uint8_t *data, size_t size) {
  H264Parser *p = h264_parser_new();
  h264_parser_stream(p, data, size);
  bool has_sps = false, has_pps = false, decided = false, key = false, recovery = false;
  for (;;) {
    H264Nalu nalu;
    const H264Result r = h264_next_nalu(p, &nalu);
    if (r == H264_INVALID) break;
    if (r != H264_OK) break;
    if (nalu.type == H264_NAL_SPS) has_sps = true;
    else if (nalu.type == H264_NAL_PPS) has_pps = true;
    else if (nalu.type == H264_NAL_SEI) {
      int count = -1;
      if (h264_parse_sei_recovery(p, &count) == H264_OK && count == 0) recovery = true;
    } else if (nalu.type >= 1 && nalu.type <= 5 && !decided) {
      decided = true;
      key = nalu.type == H264_NAL_IDR && has_sps && has_pps;
    }
  }
  h264_parser_free(p);
  return key || recovery;
}
