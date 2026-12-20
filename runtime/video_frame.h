// What a `VideoFrame`'s colour space is to the runtime, and the draw of an
// image in Skia's native order into a destination the way Chrome's canvas
// draws it, which `copyTo` and the 2D context's `drawImage` of a frame share.
#ifndef TS_VIDEO_FRAME_H
#define TS_VIDEO_FRAME_H

#include <stdbool.h>
#include <stdint.h>

#include "skcms.h"

// The numbers `lib/@ferrits/webcodecs/video_frame.ts` gives each member of
// the standard's enums; nought is a member the frame does not know.
enum {
  TSI_PRIMARIES_BT709 = 1, TSI_PRIMARIES_BT470BG, TSI_PRIMARIES_SMPTE170M, TSI_PRIMARIES_BT2020,
  TSI_PRIMARIES_SMPTE432,
};
enum {
  TSI_TRANSFER_BT709 = 1, TSI_TRANSFER_SMPTE170M, TSI_TRANSFER_SRGB, TSI_TRANSFER_LINEAR, TSI_TRANSFER_PQ,
  TSI_TRANSFER_HLG,
};
enum { TSI_MATRIX_RGB = 1, TSI_MATRIX_BT709, TSI_MATRIX_BT470BG, TSI_MATRIX_SMPTE170M, TSI_MATRIX_BT2020 };
enum { TSI_RANGE_LIMITED = 1, TSI_RANGE_FULL };
enum { TSI_TARGET_SRGB = 0, TSI_TARGET_DISPLAY_P3 = 1 };

typedef struct TsiColorSpace {
  int primaries, transfer, matrix, range;
} TsiColorSpace;

// Whether a frame in `cs` drawn into `target` changes no pixel, which is
// `SkColorSpace::Equals` of the frame's RGB colour space and the target's.
bool tsi_color_is_target(const TsiColorSpace *cs, int target);

// `src` is `w` by `h` pixels in Skia's native order, BGRA in memory,
// premultiplied where `premul` says the frame has alpha and opaque
// otherwise; `dst` receives them unpremultiplied, in BGRA or, with `rgba`,
// in RGBA order, converted from `cs` to `target`.
void tsi_color_draw(const uint8_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h, bool premul,
                    bool rgba, const TsiColorSpace *cs, int target);

// `SkColorSpace::MakeRGB`: false for a transfer function skcms calls
// invalid, and otherwise the space with a transfer function near sRGB's,
// 2.2's or linear snapped to it, and near sRGB's gamut too to sRGB's.
bool tsi_color_make_rgb(const skcms_TransferFunction *tf, const skcms_Matrix3x3 *gamut, skcms_TransferFunction *tf_out,
                        skcms_Matrix3x3 *gamut_out);

#endif
