// What colour space Chrome tags a decoded image with, from what the image
// carries: `skia::ColorProfile::ComputeSkColorSpace` over the profile a
// decoder read, `SkColorSpace::Make` inside it, and `gfx::ColorSpace`'s
// reading of the result, whose named members are the ones a
// `VideoColorSpace` can spell. skcms does the arithmetic, as it does in
// Chrome.

#include "image_decode.h"

#include "except.h"

#include <math.h>
#include <string.h>

#pragma STDC FP_CONTRACT OFF

#define FIXED(x) ((float)(x) * 1.52587890625e-5f)

static const skcms_TransferFunction SRGB_TF = {2.4f, (float)(1 / 1.055), (float)(0.055 / 1.055),
                                               (float)(1 / 12.92), 0.04045f, 0.0f, 0.0f};
static const skcms_Matrix3x3 SRGB_GAMUT = {{
    {FIXED(0x6FA2), FIXED(0x6299), FIXED(0x24A0)},
    {FIXED(0x38F5), FIXED(0xB785), FIXED(0x0F84)},
    {FIXED(0x0390), FIXED(0x18DA), FIXED(0xB6CF)},
}};

void tsi_image_profile_parametric(skcms_ICCProfile *out, const skcms_TransferFunction *tf, const skcms_Matrix3x3 *to_xyz) {
  skcms_Init(out);
  skcms_SetTransferFunction(out, tf);
  skcms_SetXYZD50(out, to_xyz);
}

// `SkColorSpace::Make(const skcms_ICCProfile&)`, which a profile carrying
// CICP code points reaches only through `refuse_cicp` for now.
static bool space_of(const skcms_ICCProfile *p, skcms_TransferFunction *tf, skcms_Matrix3x3 *to_xyz) {
  if (skcms_ApproximatelyEqualProfiles(p, skcms_sRGB_profile())) {
    *tf = SRGB_TF;
    *to_xyz = SRGB_GAMUT;
    return true;
  }
  skcms_Matrix3x3 inverse;
  if (!p->has_toXYZD50 || !skcms_Matrix3x3_invert(&p->toXYZD50, &inverse)) return false;
  skcms_TransferFunction fn;
  if (!p->has_trc) return false;
  const skcms_Curve *trc = p->trc;
  if (trc[0].table_entries == 0 && trc[1].table_entries == 0 && trc[2].table_entries == 0 &&
      !memcmp(&trc[0].parametric, &trc[1].parametric, sizeof trc[0].parametric) &&
      !memcmp(&trc[0].parametric, &trc[2].parametric, sizeof trc[0].parametric)) {
    fn = trc[0].parametric;
  } else if (skcms_TRCs_AreApproximateInverse(p, skcms_sRGB_Inverse_TransferFunction())) {
    fn = SRGB_TF;
  } else {
    return false;
  }
  return tsi_color_make_rgb(&fn, &p->toXYZD50, tf, to_xyz);
}

static void refuse_cicp(const skcms_ICCProfile *p) {
  if (p->has_CICP)
    tsi_throw_named("NotSupportedError", "ImageDecoder: a colour profile carrying CICP code points is not read yet");
}

void tsi_image_profile_compute(ImageProfile *p) {
  refuse_cicp(&p->icc);
  if (space_of(&p->icc, &p->tf, &p->to_xyz)) {
    p->exact = true;
    return;
  }
  // A space Skia cannot take keeps its gamut with sRGB's curve, and the
  // pixels are converted into it.
  if (p->icc.has_toXYZD50) {
    skcms_ICCProfile with_srgb = p->icc;
    skcms_SetTransferFunction(&with_srgb, skcms_sRGB_TransferFunction());
    if (space_of(&with_srgb, &p->tf, &p->to_xyz)) {
      p->exact = false;
      return;
    }
  }
  p->tf = SRGB_TF;
  p->to_xyz = SRGB_GAMUT;
  p->exact = false;
}

// ---- gfx::ColorSpace ------------------------------------------------------------

typedef struct Primaries {
  float rx, ry, gx, gy, bx, by, wx, wy;
} Primaries;

// `gfx::ColorSpace::PrimaryID`'s named sets in the order `SetCustomPrimaries`
// tries them, and what each is to a `VideoColorSpace`.
static const struct {
  Primaries p;
  int id;
} PRIMARIES[] = {
    {{0.64f, 0.33f, 0.3f, 0.6f, 0.15f, 0.06f, 0.3127f, 0.329f}, TSI_PRIMARIES_BT709},
    {{0.67f, 0.33f, 0.21f, 0.71f, 0.14f, 0.08f, 0.31f, 0.316f}, 0},
    {{0.64f, 0.33f, 0.29f, 0.60f, 0.15f, 0.06f, 0.3127f, 0.3290f}, TSI_PRIMARIES_BT470BG},
    {{0.630f, 0.340f, 0.310f, 0.595f, 0.155f, 0.070f, 0.3127f, 0.3290f}, TSI_PRIMARIES_SMPTE170M},
    {{0.630f, 0.340f, 0.310f, 0.595f, 0.155f, 0.070f, 0.3127f, 0.3290f}, 0},
    {{0.681f, 0.319f, 0.243f, 0.692f, 0.145f, 0.049f, 0.310f, 0.316f}, 0},
    {{0.708f, 0.292f, 0.170f, 0.797f, 0.131f, 0.046f, 0.3127f, 0.3290f}, TSI_PRIMARIES_BT2020},
    {{1.f, 0.f, 0.f, 1.f, 0.f, 0.f, 1.f / 3.f, 1.f / 3.f}, 0},
    {{0.680f, 0.320f, 0.265f, 0.690f, 0.150f, 0.060f, 0.314f, 0.351f}, 0},
    {{0.680f, 0.320f, 0.265f, 0.690f, 0.150f, 0.060f, 0.3127f, 0.3290f}, TSI_PRIMARIES_SMPTE432},
    {{1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f, 0.34567f, 0.35850f}, 0},
    {{0.64f, 0.33f, 0.21f, 0.71f, 0.15f, 0.06f, 0.3127f, 0.3290f}, 0},
    {{0.63002f, 0.34000f, 0.29505f, 0.60498f, 0.15501f, 0.07701f, 0.3127f, 0.3290f}, 0},
    {{0.01f, 0.98f, 0.01f, 0.01f, 0.98f, 0.01f, 0.3127f, 0.3290f}, 0},
    {{0.630f, 0.340f, 0.295f, 0.605f, 0.155f, 0.077f, 0.3127f, 0.3290f}, 0},
};

// And `TransferID`'s, in `SetCustomTransferFunction`'s order: sRGB, linear,
// the gammas 1.8, 2.2, 2.4 and 2.8, SMPTE 240M, Apple's BT.709 and SMPTE
// ST 428-1.
static const struct {
  skcms_TransferFunction tf;
  int id;
} TRANSFERS[] = {
    {{2.4f, (float)(1 / 1.055), (float)(0.055 / 1.055), (float)(1 / 12.92), 0.04045f, 0.0f, 0.0f}, TSI_TRANSFER_SRGB},
    {{1.0f, 1.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f}, TSI_TRANSFER_LINEAR},
    {{1.801f, 1, 0, 0, 0, 0, 0}, 0},
    {{2.2f, 1.f, 0.f, 0.f, 0.f, 0.f, 0.f}, 0},
    {{2.4f, 1, 0, 0, 0, 0, 0}, 0},
    {{2.8f, 1.f, 0.f, 0.f, 0.f, 0.f, 0.f}, 0},
    {{2.222222222222f, 0.899626676224f, 0.100373323776f, 0.25f, 0.091286342118f, 0.f, 0.f}, 0},
    {{1.961f, 1.f, 0, 0, 0, 0, 0}, TSI_TRANSFER_BT709},
    {{2.6f, 1.034080527699f, 0.f, 0.f, 0.f, 0.f, 0.f}, 0},
};

static bool within(float a, float b, float tol) { return fabsf(a - b) <= tol; }

static bool transfer_equal(const skcms_TransferFunction *a, const skcms_TransferFunction *b) {
  return within(a->a, b->a, 0.001f) && within(a->b, b->b, 0.001f) && within(a->c, b->c, 0.001f) &&
         within(a->d, b->d, 0.001f) && within(a->e, b->e, 0.001f) && within(a->f, b->f, 0.001f) &&
         within(a->g, b->g, 0.001f);
}

static bool matrix_equal(const skcms_Matrix3x3 *a, const skcms_Matrix3x3 *b) {
  for (int r = 0; r < 3; r++)
    for (int c = 0; c < 3; c++)
      if (fabsf(a->vals[r][c] - b->vals[r][c]) > 0.001f) return false;
  return true;
}

ImageColor tsi_image_profile_color(const ImageProfile *p) {
  ImageColor c = {0, 0, TSI_MATRIX_RGB, TSI_RANGE_FULL};
  skcms_TransferFunction fn = p->tf;
  if (skcms_TransferFunction_getType(&fn) == skcms_TFType_sRGBish) {
    c.transfer = 0;
    for (size_t i = 0; i < sizeof TRANSFERS / sizeof *TRANSFERS; i++) {
      if (transfer_equal(&fn, &TRANSFERS[i].tf)) {
        c.transfer = TRANSFERS[i].id;
        break;
      }
    }
  } else if (skcms_TransferFunction_isHLGish(&fn) || skcms_TransferFunction_isHLG(&fn)) {
    c.transfer = TSI_TRANSFER_HLG;
  } else if (skcms_TransferFunction_isPQish(&fn) || skcms_TransferFunction_isPQ(&fn)) {
    c.transfer = TSI_TRANSFER_PQ;
  } else {
    // No `gfx::ColorSpace` at all, which leaves the frame untagged.
    c.matrix = 0;
    c.range = 0;
    return c;
  }
  for (size_t i = 0; i < sizeof PRIMARIES / sizeof *PRIMARIES; i++) {
    const Primaries *q = &PRIMARIES[i].p;
    skcms_Matrix3x3 m;
    skcms_PrimariesToXYZD50(q->rx, q->ry, q->gx, q->gy, q->bx, q->by, q->wx, q->wy, &m);
    if (matrix_equal(&p->to_xyz, &m)) {
      c.primaries = PRIMARIES[i].id;
      break;
    }
  }
  return c;
}
