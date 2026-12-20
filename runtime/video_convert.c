// A frame converted and scaled into the planes an encoder takes, which is
// Chrome's `VideoFrameConverter::ConvertAndScale`: libyuv's box filter for a
// change of size, RGB converted under the matrix and range of the colour space
// the caller decided the result is in, ten bits written as ten, and a high bit
// depth frame scaled at sixteen before it is brought down to eight. The
// formats are numbered as `lib/@ferrits/webcodecs/video_frame.ts` numbers them.

#include "rt.h"
#include "arraybuffer.h"
#include "except.h"

#include "libyuv/convert.h"
#include "libyuv/convert_from_argb.h"
#include "libyuv/planar_functions.h"
#include "libyuv/scale.h"
#include "libyuv/scale_argb.h"

#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

enum {
  F_I420 = 0, F_I420P10 = 1, F_I420P12 = 2, F_I420A = 3, F_I420AP10 = 4,
  F_I422 = 6, F_I422P10 = 7, F_I422P12 = 8, F_I422A = 9, F_I422AP10 = 10,
  F_I444 = 12, F_I444P10 = 13, F_I444P12 = 14, F_I444A = 15, F_I444AP10 = 16,
  F_NV12 = 18, F_RGBA = 19, F_RGBX = 20, F_BGRA = 21, F_BGRX = 22,
};

// What `video_encoder.ts` hands over: the source's format, visible size,
// and where each of its four planes' visible data starts and its stride, then
// the same for the destination, then whether the two visible rectangles are
// the same rectangle, then the matrix and range an RGB source is converted
// under. A plane resampled only because the sampling changed is taken without
// a filter, which is `I4xxxScale`'s choice and not a size's.
enum {
  C_SRC_FORMAT, C_SRC_W, C_SRC_H, C_SRC_OFFSET, C_SRC_STRIDE = C_SRC_OFFSET + 4,
  C_DST_FORMAT = C_SRC_STRIDE + 4, C_DST_W, C_DST_H, C_DST_OFFSET, C_DST_STRIDE = C_DST_OFFSET + 4,
  C_SAME_RECT = C_DST_STRIDE + 4, C_MATRIX, C_FULL_RANGE, C_COUNT,
};

// The matrices `GetArgbConstantsForColorSpace` tells apart, as H.273 numbers.
enum { M_SMPTE170M = 6, M_BT2020_NCL = 9 };

typedef struct Plane {
  uint8_t *data;
  int stride;
} Plane;

typedef struct View {
  int format, width, height;
  Plane planes[4];
} View;

static bool is_rgb(int f) { return f >= F_RGBA && f <= F_BGRX; }
// libyuv's ABGR is Chrome's RGBA in memory.
static bool is_abgr(int f) { return f == F_RGBA || f == F_RGBX; }
static bool has_alpha(int f) { return f == F_I420A || f == F_I420AP10 || f == F_I422A || f == F_I422AP10
  || f == F_I444A || f == F_I444AP10 || f == F_RGBA || f == F_BGRA; }
static bool is_hbd(int f) { return f == F_I420P10 || f == F_I420P12 || f == F_I422P10 || f == F_I422P12
  || f == F_I444P10 || f == F_I444P12 || f == F_I420AP10 || f == F_I422AP10 || f == F_I444AP10; }
static bool is_12bit(int f) { return f == F_I420P12 || f == F_I422P12 || f == F_I444P12; }
static bool is_ten(int f) { return f == F_I420P10 || f == F_I444P10; }
static bool is_i4xxx(int f) { return f == F_I420 || f == F_I420A || f == F_I422 || f == F_I422A || f == F_I444
  || f == F_I444A; }

// Samples in a plane's row and rows in a plane, rounded up.
static int columns(int f, int plane, int width) {
  const bool sub = plane == 1 || plane == 2;
  if (f == F_NV12) return plane == 1 ? ((width + 1) / 2) * 2 : width;
  if (sub && !(f >= F_I444 && f <= F_I444AP10)) return (width + 1) / 2;
  return width;
}

static int rows(int f, int plane, int height) {
  const bool sub = plane == 1 || plane == 2;
  const bool half = f == F_NV12 ? plane == 1 : sub && ((f >= F_I420 && f <= F_I420AP10));
  return half ? (height + 1) / 2 : height;
}

static int plane_count(int f) {
  if (is_rgb(f)) return 1;
  if (f == F_NV12) return 2;
  return has_alpha(f) ? 4 : 3;
}

static int bytes_of(int f) { return is_hbd(f) ? 2 : 1; }

static View view_of(uint8_t *base, const double *p, int format, int width, int height) {
  View v = {.format = format, .width = width, .height = height};
  for (int i = 0; i < 4; i++) {
    v.planes[i].data = base + (size_t)p[C_SRC_OFFSET + i];
    v.planes[i].stride = (int)p[C_SRC_STRIDE + i];
  }
  return v;
}

// A frame of `format` at `width` by `height` in memory of its own, planes
// packed row after row.
static View temp_of(int format, int width, int height, uint8_t **owned) {
  View v = {.format = format, .width = width, .height = height};
  size_t total = 0;
  size_t offsets[4] = {0};
  const int count = plane_count(format);
  for (int i = 0; i < count; i++) {
    const int stride = is_rgb(format) ? width * 4 : columns(format, i, width) * bytes_of(format);
    v.planes[i].stride = stride;
    offsets[i] = total;
    total += (size_t)stride * (size_t)rows(format, i, height);
  }
  *owned = malloc(total ? total : 1);
  if (!*owned) tsi_throw_named("RangeError", "out of memory converting a frame");
  for (int i = 0; i < count; i++) v.planes[i].data = *owned + offsets[i];
  return v;
}

// `I4xxxScale` and `I4xxxScale_16`: each of the destination's planes from
// the source's.
static void i4xxx_scale(const View *s, View *d, bool same) {
  const enum FilterMode filter = same ? kFilterNone : kFilterBox;
  for (int i = 0; i < plane_count(d->format); i++) {
    ScalePlane(s->planes[i].data, s->planes[i].stride, columns(s->format, i, s->width), rows(s->format, i, s->height),
      d->planes[i].data, d->planes[i].stride, columns(d->format, i, d->width), rows(d->format, i, d->height), filter);
  }
}

static void i4xxx_scale_16(const View *s, View *d, bool same) {
  const enum FilterMode filter = same ? kFilterNone : kFilterBox;
  for (int i = 0; i < plane_count(d->format); i++) {
    ScalePlane_16((const uint16_t *)(const void *)s->planes[i].data, s->planes[i].stride / 2,
      columns(s->format, i, s->width), rows(s->format, i, s->height),
      (uint16_t *)(void *)d->planes[i].data, d->planes[i].stride / 2,
      columns(d->format, i, d->width), rows(d->format, i, d->height), filter);
  }
}

// `Convert8To16Plane`: eight bits to ten, over the destination's planes.
static void widen(const View *s, View *d) {
  for (int i = 0; i < plane_count(d->format); i++) {
    Convert8To16Plane(s->planes[i].data, s->planes[i].stride, (uint16_t *)(void *)d->planes[i].data,
      d->planes[i].stride / 2, 1024, columns(d->format, i, d->width), rows(d->format, i, d->height));
  }
}

// The eight bit layout a ten bit destination is made through.
static int eight_of(int ten) { return ten == F_I420P10 ? F_I420 : F_I444; }

// `GetArgbConstantsForColorSpace`.
static const struct ArgbConstants *constants_of(int matrix, bool full, bool abgr) {
  if (matrix == M_BT2020_NCL) {
    if (abgr) return full ? &kAbgrV2020Constants : &kAbgrU2020Constants;
    return full ? &kArgbV2020Constants : &kArgbU2020Constants;
  }
  if (matrix == M_SMPTE170M) {
    if (abgr) return full ? &kAbgrJPEGConstants : &kAbgrI601Constants;
    return full ? &kArgbJPEGConstants : &kArgbI601Constants;
  }
  if (abgr) return full ? &kAbgrF709Constants : &kAbgrH709Constants;
  return full ? &kArgbF709Constants : &kArgbH709Constants;
}

static bool argb_to(const View *s, View *d, const struct ArgbConstants *m) {
  if (d->format == F_I420) {
    return ARGBToI420Matrix(s->planes[0].data, s->planes[0].stride, d->planes[0].data, d->planes[0].stride,
      d->planes[1].data, d->planes[1].stride, d->planes[2].data, d->planes[2].stride, m, d->width, d->height) == 0;
  }
  return ARGBToI444Matrix(s->planes[0].data, s->planes[0].stride, d->planes[0].data, d->planes[0].stride,
    d->planes[1].data, d->planes[1].stride, d->planes[2].data, d->planes[2].stride, m, d->width, d->height) == 0;
}

// `ConvertAndScaleRGB`.
static bool convert_rgb(const View *src, View *d, int matrix, bool full) {
  if (d->format != F_I420 && d->format != F_I444 && !is_ten(d->format)) return false;
  View s = *src;
  uint8_t *scaled = NULL, *eight = NULL;
  if (s.width != d->width || s.height != d->height) {
    View t = temp_of(s.format, d->width, d->height, &scaled);
    ARGBScale(s.planes[0].data, s.planes[0].stride, s.width, s.height, t.planes[0].data, t.planes[0].stride,
      t.width, t.height, kFilterBox);
    s = t;
  }
  const struct ArgbConstants *m = constants_of(matrix, full, is_abgr(s.format));
  bool ok;
  if (is_ten(d->format)) {
    View t = temp_of(eight_of(d->format), d->width, d->height, &eight);
    ok = argb_to(&s, &t, m);
    if (ok) widen(&t, d);
  } else {
    ok = argb_to(&s, d, m);
  }
  free(scaled);
  free(eight);
  return ok;
}

// `ConvertAndScaleI4xxx`.
static bool convert_i4xxx(const View *s, View *d, bool same) {
  if (d->format == F_I420 || d->format == F_I444) {
    i4xxx_scale(s, d, same);
    return true;
  }
  if (!is_ten(d->format)) return false;
  const int eight = eight_of(d->format);
  if (s->format == eight && s->width == d->width && s->height == d->height) {
    widen(s, d);
    return true;
  }
  uint8_t *owned = NULL;
  View t = temp_of(eight, d->width, d->height, &owned);
  i4xxx_scale(s, &t, same);
  widen(&t, d);
  free(owned);
  return true;
}

// `ConvertAndScaleNVxx` for NV12: into I420 directly where only the layout
// changes, and otherwise the chroma split into planes of their own and the
// whole scaled as I420.
static bool convert_nv12(const View *s, View *d, bool same) {
  if (is_ten(d->format)) {
    uint8_t *owned = NULL;
    View t = temp_of(eight_of(d->format), d->width, d->height, &owned);
    const bool ok = convert_nv12(s, &t, same);
    if (ok) widen(&t, d);
    free(owned);
    return ok;
  }
  if (d->format != F_I420 && d->format != F_I444) return false;
  if (s->width == d->width && s->height == d->height && d->format == F_I420) {
    return NV12ToI420(s->planes[0].data, s->planes[0].stride, s->planes[1].data, s->planes[1].stride,
      d->planes[0].data, d->planes[0].stride, d->planes[1].data, d->planes[1].stride, d->planes[2].data,
      d->planes[2].stride, d->width, d->height) == 0;
  }
  uint8_t *owned = NULL;
  View t = temp_of(F_I420, s->width, s->height, &owned);
  t.planes[0] = s->planes[0];
  SplitUVPlane(s->planes[1].data, s->planes[1].stride, t.planes[1].data, t.planes[1].stride, t.planes[2].data,
    t.planes[2].stride, (s->width + 1) / 2, (s->height + 1) / 2);
  i4xxx_scale(&t, d, same);
  free(owned);
  return true;
}

static void shift_12_to_10(View *d) {
  for (int i = 0; i < plane_count(d->format); i++) {
    const int w = columns(d->format, i, d->width), h = rows(d->format, i, d->height);
    for (int y = 0; y < h; y++) {
      uint16_t *row = (uint16_t *)(void *)(d->planes[i].data + (size_t)y * (size_t)d->planes[i].stride);
      for (int x = 0; x < w; x++) row[x] = (uint16_t)(row[x] >> 2);
    }
  }
}

// `ConvertAndScaleHBD`: a ten bit destination scaled into directly, twelve
// bits shifted down after; an eight bit one scaled and resampled to its
// chroma at sixteen bits, then each plane brought down.
static bool convert_hbd(const View *src, View *d, bool same) {
  const bool twelve = is_12bit(src->format);
  if (is_ten(d->format)) {
    i4xxx_scale_16(src, d, same);
    if (twelve) shift_12_to_10(d);
    return true;
  }
  if (d->format != F_I420 && d->format != F_I444) return false;
  const bool alpha = has_alpha(src->format);
  const int target = d->format == F_I420 ? (alpha ? F_I420AP10 : twelve ? F_I420P12 : F_I420P10)
    : (alpha ? F_I444AP10 : twelve ? F_I444P12 : F_I444P10);
  View s = *src;
  uint8_t *owned = NULL;
  if (s.format != target || s.width != d->width || s.height != d->height) {
    View t = temp_of(target, d->width, d->height, &owned);
    i4xxx_scale_16(&s, &t, same);
    s = t;
  }
  const int scale = twelve ? 4096 : 16384;
  for (int i = 0; i < plane_count(d->format); i++) {
    Convert16To8Plane((const uint16_t *)(const void *)s.planes[i].data, s.planes[i].stride / 2, d->planes[i].data,
      d->planes[i].stride, scale, columns(s.format, i, s.width), rows(s.format, i, s.height));
  }
  free(owned);
  return true;
}

// Whether the source's format converts into the destination's, and when it
// does, the destination written.
double ts_video_convert_scale(TsArray *source, TsArray *params, TsArray *dest) {
  tsi_view_validate(source);
  tsi_view_validate(params);
  tsi_view_validate(dest);
  if (params->len < C_COUNT) tsi_throw_named("TypeError", "conversion parameters are too short");
  const double *p = (const double *)(const void *)params->data;
  View s = view_of((uint8_t *)source->data, p, (int)p[C_SRC_FORMAT], (int)p[C_SRC_W], (int)p[C_SRC_H]);
  View d = view_of((uint8_t *)dest->data, p + (C_DST_FORMAT - C_SRC_FORMAT), (int)p[C_DST_FORMAT], (int)p[C_DST_W],
    (int)p[C_DST_H]);
  const bool same = p[C_SAME_RECT] != 0;
  bool ok = false;
  if (is_rgb(s.format)) ok = convert_rgb(&s, &d, (int)p[C_MATRIX], p[C_FULL_RANGE] != 0);
  else if (s.format == F_NV12) ok = convert_nv12(&s, &d, same);
  else if (is_hbd(s.format)) ok = convert_hbd(&s, &d, same);
  else if (is_i4xxx(s.format)) ok = convert_i4xxx(&s, &d, same);
  return ok ? 1 : 0;
}
