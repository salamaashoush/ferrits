// Chrome's `H264Parser`, as far as its hardware decoders read it: NAL units
// out of Annex B, the parameter sets, and slice headers.

#ifndef FERRITS_H264_PARSE_H
#define FERRITS_H264_PARSE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

enum {
  H264_NAL_SLICE = 1,
  H264_NAL_IDR = 5,
  H264_NAL_SEI = 6,
  H264_NAL_SPS = 7,
  H264_NAL_PPS = 8,
  H264_NAL_AUD = 9,
  H264_NAL_END_SEQUENCE = 10,
  H264_NAL_END_STREAM = 11,
  H264_NAL_SLICE_EXTENSION = 20,
};

enum { H264_SLICE_P = 0, H264_SLICE_B = 1, H264_SLICE_I = 2, H264_SLICE_SP = 3, H264_SLICE_SI = 4 };

typedef enum { H264_OK, H264_INVALID, H264_UNSUPPORTED, H264_END } H264Result;

typedef struct {
  const uint8_t *data;
  size_t size;
  int ref_idc, type;
} H264Nalu;

typedef struct {
  int profile_idc;
  bool constraint_set0, constraint_set1, constraint_set2, constraint_set3, constraint_set4, constraint_set5;
  int level_idc, id, chroma_format_idc;
  bool separate_colour_plane;
  int bit_depth_luma_minus8, bit_depth_chroma_minus8;
  bool qpprime_y_zero_transform_bypass, seq_scaling_matrix_present;
  uint8_t scaling_list4x4[6][16], scaling_list8x8[6][64];
  int log2_max_frame_num_minus4, pic_order_cnt_type, log2_max_pic_order_cnt_lsb_minus4;
  bool delta_pic_order_always_zero;
  int offset_for_non_ref_pic, offset_for_top_to_bottom_field, num_ref_frames_in_pic_order_cnt_cycle;
  int expected_delta_per_pic_order_cnt_cycle;
  int offset_for_ref_frame[255];
  int max_num_ref_frames;
  bool gaps_in_frame_num_value_allowed;
  int pic_width_in_mbs_minus1, pic_height_in_map_units_minus1;
  bool frame_mbs_only, mb_adaptive_frame_field, direct_8x8_inference, frame_cropping;
  int crop_left, crop_right, crop_top, crop_bottom;
  bool vui_present;
  int sar_width, sar_height;
  bool bitstream_restriction;
  int max_num_reorder_frames, max_dec_frame_buffering;
  bool video_signal_type_present;
  int video_format;
  bool video_full_range, colour_description_present;
  int colour_primaries, transfer_characteristics, matrix_coefficients;
  int chroma_array_type;
} H264Sps;

typedef struct {
  int id, sps_id;
  bool entropy_coding_mode, bottom_field_pic_order_in_frame_present;
  int num_slice_groups_minus1, num_ref_idx_l0_default_active_minus1, num_ref_idx_l1_default_active_minus1;
  bool weighted_pred;
  int weighted_bipred_idc, pic_init_qp_minus26, pic_init_qs_minus26, chroma_qp_index_offset;
  bool deblocking_filter_control_present, constrained_intra_pred, redundant_pic_cnt_present;
  bool transform_8x8_mode, pic_scaling_matrix_present;
  uint8_t scaling_list4x4[6][16], scaling_list8x8[6][64];
  int second_chroma_qp_index_offset;
} H264Pps;

typedef struct {
  int idc, value;
} H264PicNumMod;

typedef struct {
  bool luma_weight_flag, chroma_weight_flag;
  int luma_weight[32], luma_offset[32], chroma_weight[32][2], chroma_offset[32][2];
} H264Weights;

typedef struct {
  int operation, difference_of_pic_nums_minus1, long_term_pic_num, long_term_frame_idx,
    max_long_term_frame_idx_plus1;
} H264Marking;

typedef struct {
  bool idr_pic_flag;
  int nal_ref_idc;
  const uint8_t *nalu_data;
  size_t nalu_size, header_bit_size;
  int first_mb_in_slice, slice_type, pps_id, frame_num;
  bool field_pic_flag;
  int idr_pic_id, pic_order_cnt_lsb, delta_pic_order_cnt_bottom, delta_pic_order_cnt0, delta_pic_order_cnt1;
  int redundant_pic_cnt;
  bool direct_spatial_mv_pred, num_ref_idx_active_override;
  int num_ref_idx_l0_active_minus1, num_ref_idx_l1_active_minus1;
  bool ref_pic_list_modification_l0, ref_pic_list_modification_l1;
  H264PicNumMod mods_l0[32], mods_l1[32];
  int luma_log2_weight_denom, chroma_log2_weight_denom;
  H264Weights weights_l0, weights_l1;
  bool no_output_of_prior_pics, long_term_reference, adaptive_ref_pic_marking;
  H264Marking marking[32];
  int cabac_init_idc, slice_qp_delta;
  bool sp_for_switch;
  int slice_qs_delta, disable_deblocking_filter_idc, slice_alpha_c0_offset_div2, slice_beta_offset_div2;
} H264Slice;

typedef struct H264Parser H264Parser;

H264Parser *h264_parser_new(void);
void h264_parser_free(H264Parser *p);
void h264_parser_reset(H264Parser *p);
void h264_parser_stream(H264Parser *p, const uint8_t *data, size_t size);
H264Result h264_next_nalu(H264Parser *p, H264Nalu *nalu);
H264Result h264_parse_sps(H264Parser *p, int *id);
H264Result h264_parse_pps(H264Parser *p, int *id);
H264Result h264_parse_slice(H264Parser *p, const H264Nalu *nalu, H264Slice *slice);
// The recovery frame count of a recovery point message in the SEI unit just
// found, or -1 where it has none.
H264Result h264_parse_sei_recovery(H264Parser *p, int *recovery_frame_cnt);
const H264Sps *h264_sps(const H264Parser *p, int id);
const H264Pps *h264_pps(const H264Parser *p, int id);

bool h264_slice_is_p(const H264Slice *s);
bool h264_slice_is_b(const H264Slice *s);
bool h264_slice_is_i(const H264Slice *s);
bool h264_slice_is_sp(const H264Slice *s);
bool h264_slice_is_si(const H264Slice *s);

// `GetCodedSize` and `GetVisibleRect`: false where the SPS names none.
bool h264_sps_coded_size(const H264Sps *sps, int *width, int *height);
bool h264_sps_visible_rect(const H264Sps *sps, int *x, int *y, int *width, int *height);
bool h264_is_key_frame(const uint8_t *data, size_t size);
// `H264LevelToMaxDpbMbs`.
int h264_level_max_dpb_mbs(int level);

#endif
