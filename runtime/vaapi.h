// H.264 decoding on the machine's own decoder through VA-API, for
// `codec_video.c`.

#ifndef FERRITS_VAAPI_H
#define FERRITS_VAAPI_H

#include "h264_decode.h"

// One decoded picture, as the surface holds it: NV12 at the coded size.
typedef struct {
  const H264Pic *pic;
  int width, height;
  const uint8_t *y, *uv;
  size_t y_stride, uv_stride;
} TsiVaPicture;

typedef bool (*TsiVaOutput)(void *ctx, const TsiVaPicture *picture);

typedef struct TsiVa TsiVa;

// Whether a render node's driver decodes H.264 of `profile_idc` at 8 bits.
bool tsi_va_h264_supported(int profile_idc);
// A decoder on the first render node that decodes H.264, its accelerator
// written into `accel`; NULL where there is none or libva is not installed.
TsiVa *tsi_va_h264_open(TsiVaOutput output, void *ctx, H264Accel *accel);
void tsi_va_close(TsiVa *va);

#endif
