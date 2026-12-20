// Chrome's `H264Decoder` and `H264DPB`: what a hardware H.264 decoder needs
// done in software around it, which is everything but the macroblocks.

#ifndef FERRITS_H264_DECODE_H
#define FERRITS_H264_DECODE_H

#include "h264_parse.h"

enum { H264_DPB_MAX = 16 };

typedef struct H264Pic {
  int pic_order_cnt_type, top_field_order_cnt, bottom_field_order_cnt, pic_order_cnt;
  int pic_order_cnt_msb, pic_order_cnt_lsb, delta_pic_order_cnt_bottom, delta_pic_order_cnt0,
    delta_pic_order_cnt1;
  int pic_num, long_term_pic_num, frame_num, frame_num_offset, frame_num_wrap, long_term_frame_idx;
  bool idr;
  int idr_pic_id, nal_ref_idc;
  bool ref, long_term, outputted, mem_mgmt_5, nonexisting;
  bool long_term_reference_flag, adaptive_ref_pic_marking_mode_flag;
  H264Marking marking[32];
  // Where the accelerator decodes it, and which input it came from.
  unsigned surface;
  bool has_surface;
  int bitstream_id;
  int visible_x, visible_y, visible_w, visible_h;
  // What the SPS's VUI says of colour, as FFmpeg reads it onto a frame:
  // the three H.273 numbers, 2 where it names none, and the range, 1
  // limited, 2 full and 0 unnamed.
  int primaries, transfer, matrix, range;
  // The VUI's pixel aspect, nought where it gives none.
  int sar_w, sar_h;
} H264Pic;

// What the decoder drives. Every call answers false for a failure the
// decoder cannot go on from.
typedef struct {
  void *ctx;
  // A new stream shape: `surfaces` pictures of `width` by `height`.
  bool (*configure)(void *ctx, int profile_idc, int width, int height, int surfaces);
  bool (*create)(void *ctx, H264Pic *pic);
  void (*release)(void *ctx, H264Pic *pic);
  bool (*metadata)(void *ctx, const H264Sps *sps, const H264Pps *pps, H264Pic *const *refs, int count,
                   const H264Pic *pic);
  bool (*slice)(void *ctx, const H264Pps *pps, const H264Slice *slice, H264Pic *const *l0, int n0,
                H264Pic *const *l1, int n1, const uint8_t *data, size_t size);
  bool (*decode)(void *ctx, const H264Pic *pic);
  bool (*output)(void *ctx, const H264Pic *pic);
} H264Accel;

typedef struct H264Decoder H264Decoder;

typedef enum { H264_DECODE_OK, H264_DECODE_ERROR } H264DecodeResult;

H264Decoder *h264_decoder_new(H264Accel accel);
void h264_decoder_free(H264Decoder *d);
void h264_decoder_reset(H264Decoder *d);
// One chunk of Annex B, all of it.
H264DecodeResult h264_decode(H264Decoder *d, int bitstream_id, const uint8_t *data, size_t size);
bool h264_decoder_flush(H264Decoder *d);

#endif
