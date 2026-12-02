// Chrome's canvas drawing an image into a destination, for the one draw a
// video frame is: a copy at its own size under `SkBlendMode::kSrc` into
// unpremultiplied pixels.
//
// Which pixels come out is Skia's to decide, so this is Skia's code carried
// over. The colour spaces are `gfx::ColorSpace::ToSkColorSpace` of the
// frame's RGB space and `SkColorSpace::MakeRGB`'s snapping to the named
// ones, with skcms doing the matrix and transfer function arithmetic. The
// draw is `SkBlitter::ChooseSprite`: a copy where nothing changes and the
// orders match, and otherwise the raster pipeline, whose highp stages are
// written out below with a multiply-add fused where Skia's AVX2 and AVX-512
// builds fuse it.

#include "video_frame.h"

#include "skcms.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

#pragma STDC FP_CONTRACT OFF

#define FIXED(x) ((float)(x) * 1.52587890625e-5f)

static const skcms_TransferFunction SRGB_TF = {2.4f, (float)(1 / 1.055), (float)(0.055 / 1.055),
                                               (float)(1 / 12.92), 0.04045f, 0.0f, 0.0f};
static const skcms_TransferFunction LINEAR_TF = {1.0f, 1.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f};
static const skcms_TransferFunction TWO_DOT_TWO_TF = {2.2f, 1.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f};

static const skcms_Matrix3x3 SRGB_GAMUT = {{
    {FIXED(0x6FA2), FIXED(0x6299), FIXED(0x24A0)},
    {FIXED(0x38F5), FIXED(0xB785), FIXED(0x0F84)},
    {FIXED(0x0390), FIXED(0x18DA), FIXED(0xB6CF)},
}};
static const skcms_Matrix3x3 DISPLAY_P3_GAMUT = {{
    {0.515102f, 0.291965f, 0.157153f},
    {0.241182f, 0.692236f, 0.0665819f},
    {-0.00104941f, 0.0418818f, 0.784378f},
}};
static const skcms_Matrix3x3 REC2020_GAMUT = {{
    {0.673459f, 0.165661f, 0.125100f},
    {0.279033f, 0.675338f, 0.0456288f},
    {-0.00193139f, 0.0299794f, 0.797162f},
}};

// `gfx::ColorSpace::kDefaultSDRWhiteLevel`, and the peak and system gamma
// an HLG space takes when it names neither.
enum { SDR_WHITE = 203 };

typedef struct Space {
  skcms_TransferFunction tf;
  skcms_Matrix3x3 to_xyz;
} Space;

static bool almost(float a, float b, float within) { return fabsf(a - b) < within; }

static bool xyz_almost_equal(const skcms_Matrix3x3 *a, const skcms_Matrix3x3 *b) {
  for (int r = 0; r < 3; r++)
    for (int c = 0; c < 3; c++)
      if (!almost(a->vals[r][c], b->vals[r][c], 0.01f)) return false;
  return true;
}

static bool is_almost_srgb(const skcms_TransferFunction *t) {
  return almost(SRGB_TF.a, t->a, 0.001f) && almost(SRGB_TF.b, t->b, 0.001f) && almost(SRGB_TF.c, t->c, 0.001f) &&
         almost(SRGB_TF.d, t->d, 0.001f) && almost(SRGB_TF.e, t->e, 0.001f) && almost(SRGB_TF.f, t->f, 0.001f) &&
         almost(SRGB_TF.g, t->g, 0.001f);
}

static bool is_almost_2dot2(const skcms_TransferFunction *t) {
  return almost(1.0f, t->a, 0.001f) && almost(0.0f, t->b, 0.001f) && almost(0.0f, t->e, 0.001f) &&
         almost(2.2f, t->g, 0.001f) && t->d <= 0.0f;
}

static bool is_almost_linear(const skcms_TransferFunction *t) {
  const bool exp = almost(1.0f, t->a, 0.001f) && almost(0.0f, t->b, 0.001f) && almost(0.0f, t->e, 0.001f) &&
                   almost(1.0f, t->g, 0.001f) && t->d <= 0.0f;
  const bool fn = almost(1.0f, t->c, 0.001f) && almost(0.0f, t->f, 0.001f) && t->d >= 1.0f;
  return exp || fn;
}

// `SkColorSpace::MakeRGB`, snapping a transfer function near a named one to
// it and a space near sRGB or linear sRGB to that space.
static void make_rgb(const skcms_TransferFunction *tf, const skcms_Matrix3x3 *gamut, Space *out) {
  out->to_xyz = *gamut;
  out->tf = *tf;
  if (is_almost_srgb(tf)) {
    if (xyz_almost_equal(gamut, &SRGB_GAMUT)) out->to_xyz = SRGB_GAMUT;
    out->tf = SRGB_TF;
  } else if (is_almost_2dot2(tf)) {
    out->tf = TWO_DOT_TWO_TF;
  } else if (is_almost_linear(tf)) {
    if (xyz_almost_equal(gamut, &SRGB_GAMUT)) out->to_xyz = SRGB_GAMUT;
    out->tf = LINEAR_TF;
  }
}

bool tsi_color_make_rgb(const skcms_TransferFunction *tf, const skcms_Matrix3x3 *gamut, skcms_TransferFunction *tf_out,
                        skcms_Matrix3x3 *gamut_out) {
  if (skcms_TransferFunction_getType(tf) == skcms_TFType_Invalid) return false;
  Space space;
  make_rgb(tf, gamut, &space);
  *tf_out = space.tf;
  *gamut_out = space.to_xyz;
  return true;
}

// `VideoFrame::CompatRGBColorSpace` then `gfx::ColorSpace::ToSkColorSpace`.
// A space with any member unknown is sRGB, and BT.601's primaries and
// transfer are read as BT.709's and sRGB's.
static void frame_space(const TsiColorSpace *cs, Space *out) {
  if (!cs->primaries || !cs->transfer || !cs->matrix || !cs->range) {
    make_rgb(&SRGB_TF, &SRGB_GAMUT, out);
    return;
  }
  const int primaries = cs->primaries == TSI_PRIMARIES_SMPTE170M ? TSI_PRIMARIES_BT709 : cs->primaries;
  const int transfer = cs->transfer == TSI_TRANSFER_SMPTE170M ? TSI_TRANSFER_SRGB : cs->transfer;
  if (primaries == TSI_PRIMARIES_BT709 && transfer == TSI_TRANSFER_SRGB) {
    make_rgb(&SRGB_TF, &SRGB_GAMUT, out);
    return;
  }
  if (primaries == TSI_PRIMARIES_BT709 && transfer == TSI_TRANSFER_LINEAR) {
    make_rgb(&LINEAR_TF, &SRGB_GAMUT, out);
    return;
  }
  // Almost `SkNamedTransferFn::kSRGB`, which `MakeRGB` snaps to it.
  skcms_TransferFunction tf = {2.4f, 0.947867345704f, 0.052132654296f, 0.077399380805f, 0.040449937172f, 0, 0};
  switch (transfer) {
    case TSI_TRANSFER_SRGB: break;
    case TSI_TRANSFER_LINEAR: tf = LINEAR_TF; break;
    case TSI_TRANSFER_HLG: skcms_TransferFunction_makeHLG(&tf, SDR_WHITE, 1000.0f, 1.2f); break;
    case TSI_TRANSFER_PQ: skcms_TransferFunction_makePQ(&tf, SDR_WHITE); break;
    default: tf = SRGB_TF; break;
  }
  skcms_Matrix3x3 gamut = SRGB_GAMUT;
  switch (primaries) {
    case TSI_PRIMARIES_SMPTE432: gamut = DISPLAY_P3_GAMUT; break;
    case TSI_PRIMARIES_BT2020: gamut = REC2020_GAMUT; break;
    case TSI_PRIMARIES_BT470BG:
      skcms_PrimariesToXYZD50(0.64f, 0.33f, 0.29f, 0.60f, 0.15f, 0.06f, 0.3127f, 0.3290f, &gamut);
      break;
    default: break;
  }
  make_rgb(&tf, &gamut, out);
}

static void target_space(int target, Space *out) {
  make_rgb(&SRGB_TF, target == TSI_TARGET_DISPLAY_P3 ? &DISPLAY_P3_GAMUT : &SRGB_GAMUT, out);
}

static bool same_tf(const skcms_TransferFunction *a, const skcms_TransferFunction *b) {
  return memcmp(a, b, sizeof *a) == 0;
}

static bool same_gamut(const skcms_Matrix3x3 *a, const skcms_Matrix3x3 *b) { return memcmp(a, b, sizeof *a) == 0; }

bool tsi_color_is_target(const TsiColorSpace *cs, int target) {
  Space from, to;
  frame_space(cs, &from);
  target_space(target, &to);
  return same_tf(&from.tf, &to.tf) && same_gamut(&from.to_xyz, &to.to_xyz);
}

enum { AT_OPAQUE, AT_PREMUL, AT_UNPREMUL };

typedef struct Steps {
  bool unpremul, linearize, src_ootf, gamut, tone_map, dst_ootf, encode, premul;
  skcms_TransferFunction src_tf, dst_inv;
  float matrix[9];
  float src_ootf_y[4], dst_ootf_y[4];
  float tone_map_inv_peak2;
} Steps;

// `set_ootf_Y`: the luminance weights of linear Rec. 2020 as `cs` reads them.
static void ootf_y(const Space *cs, float y[4]) {
  skcms_Matrix3x3 from_xyz, m;
  if (!skcms_Matrix3x3_invert(&REC2020_GAMUT, &from_xyz)) return;
  m = skcms_Matrix3x3_concat(&from_xyz, &cs->to_xyz);
  static const float rec2020_y[3] = {0.262700f, 0.678000f, 0.059300f};
  for (int i = 0; i < 3; i++) {
    y[i] = 0.0f;
    for (int j = 0; j < 3; j++) y[i] += m.vals[j][i] * rec2020_y[j];
  }
}

// `SkColorSpaceXformSteps`' constructor.
static void make_steps(const Space *src, int src_at, const Space *dst, int dst_at, Steps *s) {
  memset(s, 0, sizeof *s);
  if (dst_at == AT_OPAQUE) dst_at = src_at;
  if (same_tf(&src->tf, &dst->tf) && same_gamut(&src->to_xyz, &dst->to_xyz) && src_at == dst_at) return;

  float scale = 1.0f;
  static const skcms_TransferFunction pqish = {-2.0f, -107 / 128.0f, 1.0f, 32 / 2523.0f, 2413 / 128.0f,
                                               -2392 / 128.0f, 8192 / 1305.0f};
  static const skcms_TransferFunction hlgish = {-3.0f, 2.0f, 2.0f, 1 / 0.17883277f, 0.28466892f, 0.55991073f, 0.0f};
  const skcms_TFType src_type = skcms_TransferFunction_getType(&src->tf);
  switch (src_type) {
    case skcms_TFType_PQ: {
      const float peak = 10000.f / src->tf.a;
      scale *= peak;
      s->src_tf = pqish;
      s->linearize = true;
      s->tone_map = true;
      s->tone_map_inv_peak2 = 1.0f / (peak * peak);
      break;
    }
    case skcms_TFType_HLG: {
      const float peak = src->tf.b / src->tf.a;
      scale *= peak;
      s->linearize = true;
      s->src_tf = hlgish;
      s->src_tf.f = 1 / 12.f - 1.f;
      if (src->tf.c != 1.f) {
        s->src_ootf = true;
        s->src_ootf_y[3] = src->tf.c - 1.f;
        ootf_y(src, s->src_ootf_y);
      }
      s->tone_map = true;
      s->tone_map_inv_peak2 = 1.0f / (peak * peak);
      break;
    }
    default:
      s->linearize = !same_tf(&src->tf, &LINEAR_TF);
      if (s->linearize) s->src_tf = src->tf;
      break;
  }
  // The destination is sRGB or Display P3, whose transfer function is sRGB's.
  s->encode = !same_tf(&dst->tf, &LINEAR_TF);
  if (s->encode && !skcms_TransferFunction_invert(&dst->tf, &s->dst_inv)) {
    skcms_TransferFunction_invert(&SRGB_TF, &s->dst_inv);
  }

  s->unpremul = src_at == AT_PREMUL;
  s->gamut = !same_gamut(&src->to_xyz, &dst->to_xyz) || scale != 1.f;
  s->premul = src_at != AT_OPAQUE && dst_at == AT_PREMUL;
  if (s->gamut) {
    skcms_Matrix3x3 from_xyz;
    if (!skcms_Matrix3x3_invert(&dst->to_xyz, &from_xyz)) skcms_Matrix3x3_invert(&SRGB_GAMUT, &from_xyz);
    const skcms_Matrix3x3 m = skcms_Matrix3x3_concat(&from_xyz, &src->to_xyz);
    for (int c = 0; c < 3; c++)
      for (int r = 0; r < 3; r++) s->matrix[c * 3 + r] = m.vals[r][c] * scale;
  }
  if (s->linearize && !s->src_ootf && !s->gamut && !s->dst_ootf && s->encode && same_tf(&src->tf, &dst->tf)) {
    s->linearize = false;
    s->encode = false;
  }
  if (s->unpremul && !s->linearize && !s->encode && s->premul) {
    s->unpremul = false;
    s->premul = false;
  }
}

static bool no_steps(const Steps *s) {
  return !s->unpremul && !s->linearize && !s->src_ootf && !s->gamut && !s->dst_ootf && !s->encode && !s->premul;
}

typedef void (*Run)(const Steps *s, const uint8_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h,
                    bool rgba);

// The highp stages once with each multiply-add as a multiply and an add, and
// once fused, which is what Skia's SSE and AVX2 builds of them differ by.
#define STAGES_NAME run_separate
#define STAGES_ATTR
#define MAD(f, m, a) ((f) * (m) + (a))
#define NMAD(f, m, a) ((a) - (f) * (m))
#include "video_color_stages.h"
#undef STAGES_NAME
#undef STAGES_ATTR
#undef MAD
#undef NMAD

#if defined(__x86_64__) || defined(__i386__)
#define STAGES_NAME run_fused
#define STAGES_ATTR __attribute__((target("fma")))
#define MAD(f, m, a) __builtin_fmaf((f), (m), (a))
#define NMAD(f, m, a) __builtin_fmaf(-(f), (m), (a))
#include "video_color_stages.h"
#undef STAGES_NAME
#undef STAGES_ATTR
#undef MAD
#undef NMAD
#endif

static Run pick_run(void) {
#if defined(__x86_64__) || defined(__i386__)
  if (__builtin_cpu_supports("avx2") && __builtin_cpu_supports("fma") && __builtin_cpu_supports("f16c") &&
      __builtin_cpu_supports("bmi") && __builtin_cpu_supports("bmi2"))
    return run_fused;
  return run_separate;
#else
  // NEON's `vfmaq_f32` is what Skia's ARM build multiplies and adds with.
  return run_separate;
#endif
}

void tsi_color_draw(const uint8_t *src, int src_stride, uint8_t *dst, int dst_stride, int w, int h, bool premul,
                    bool rgba, const TsiColorSpace *cs, int target) {
  Space from, to;
  frame_space(cs, &from);
  target_space(target, &to);
  const int src_at = premul ? AT_PREMUL : AT_OPAQUE;
  Steps s;
  // `SkSpriteBlitter_Memcpy`: nothing to convert into an unpremultiplied
  // destination of the same order.
  make_steps(&from, src_at, &to, AT_UNPREMUL, &s);
  if (no_steps(&s) && !rgba) {
    for (int y = 0; y < h; y++) memcpy(dst + (int64_t)y * dst_stride, src + (int64_t)y * src_stride, (size_t)w * 4);
    return;
  }
  // `SkRasterPipelineSpriteBlitter`: the image converted into the
  // destination's space premultiplied, clamped, then unpremultiplied as the
  // blitter stores into an unpremultiplied destination.
  make_steps(&from, src_at, &to, AT_PREMUL, &s);
  static Run run = NULL;
  if (!run) run = pick_run();
  run(&s, src, src_stride, dst, dst_stride, w, h, rgba);
}
