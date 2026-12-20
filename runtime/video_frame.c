// A `VideoFrame`'s pixels copied, and converted to RGB the way Chrome's
// `copyTo` converts them: libyuv into Skia's native order, premultiplied
// where the format has alpha, then Skia's draw of that image into the
// destination, which is a swizzle, an unpremultiply or a colour space
// conversion depending on what the two are.

#include "media.h"

#include "except.h"
#include "video_frame.h"

#include "libyuv/convert_argb.h"
#include "libyuv/convert_from_argb.h"
#include "libyuv/planar_functions.h"

#include <stdlib.h>
#include <string.h>

// The order of `VideoPixelFormat` in the standard's enum, which is how
// `lib/@ferrits/webcodecs/video_frame.ts` numbers them.
enum {
  F_I420, F_I420P10, F_I420P12, F_I420A, F_I420AP10, F_I420AP12,
  F_I422, F_I422P10, F_I422P12, F_I422A, F_I422AP10, F_I422AP12,
  F_I444, F_I444P10, F_I444P12, F_I444A, F_I444AP10, F_I444AP12,
  F_NV12, F_RGBA, F_RGBX, F_BGRA, F_BGRX,
};

static bool rgb_format(int f) { return f >= F_RGBA; }
static bool opaque_format(int f) {
  switch (f) {
    case F_I420A: case F_I420AP10: case F_I420AP12: case F_I422A: case F_I422AP10: case F_I422AP12:
    case F_I444A: case F_I444AP10: case F_I444AP12: case F_RGBA: case F_BGRA:
      return false;
    default:
      return true;
  }
}

void ts_video_copy_plane(TsArray *src, double from, double src_stride, TsArray *dst, double to,
                         double dst_stride, double row_bytes, double rows) {
  tsi_view_validate(src);
  tsi_view_validate(dst);
  const int64_t n = (int64_t)rows, w = (int64_t)row_bytes, ss = (int64_t)src_stride, ds = (int64_t)dst_stride;
  const int64_t s0 = (int64_t)from, d0 = (int64_t)to;
  if (n <= 0 || w <= 0) return;
  if (s0 < 0 || d0 < 0 || s0 + (n - 1) * ss + w > src->len || d0 + (n - 1) * ds + w > dst->len) {
    tsi_throw_named("RangeError", "a video plane reaches outside its buffer");
  }
  const uint8_t *s = (const uint8_t *)src->data + s0;
  uint8_t *d = (uint8_t *)dst->data + d0;
  for (int64_t y = 0; y < n; y++) memmove(d + y * ds, s + y * ss, (size_t)w);
}

// `GetYuvContantsForColorSpace` of what `gfx::ColorSpace::ToSkYUVColorSpace`
// answers: a matrix it does not know, or none, is BT.601's limited range.
static const struct YuvConstants *yuv_matrix(int matrix, bool full) {
  switch (matrix) {
    case TSI_MATRIX_BT709: return full ? &kYuvF709Constants : &kYuvH709Constants;
    case TSI_MATRIX_BT470BG:
    case TSI_MATRIX_SMPTE170M: return full ? &kYuvJPEGConstants : &kYuvI601Constants;
    case TSI_MATRIX_BT2020: return full ? &kYuvV2020Constants : &kYuv2020Constants;
    default: return &kYuvI601Constants;
  }
}

// Skia's `RGBA_to_rgbA` and its swapped twin, rounding a product by adding
// 127 before the division.
static void premultiply(uint8_t *px, int64_t count) {
  for (int64_t i = 0; i < count; i++, px += 4) {
    const unsigned a = px[3];
    px[0] = (uint8_t)((px[0] * a + 127) / 255);
    px[1] = (uint8_t)((px[1] * a + 127) / 255);
    px[2] = (uint8_t)((px[2] * a + 127) / 255);
  }
}

static bool high_depth(int f) {
  switch (f) {
    case F_I420P10: case F_I420P12: case F_I420AP10: case F_I420AP12: case F_I422P10: case F_I422P12:
    case F_I422AP10: case F_I422AP12: case F_I444P10: case F_I444P12: case F_I444AP10: case F_I444AP12:
      return true;
    default:
      return false;
  }
}

static int planes_of(int f) {
  if (rgb_format(f)) return 1;
  if (f == F_NV12) return 2;
  return opaque_format(f) ? 3 : 4;
}

static int plane_rows(int f, int plane, int h) {
  const bool halved = plane == 1 || plane == 2;
  return halved && (f <= F_I420AP12 || f == F_NV12) ? (h + 1) / 2 : h;
}

static int plane_columns(int f, int plane, int w) {
  const bool halved = plane == 1 || plane == 2;
  return halved && f < F_I444 ? (w + 1) / 2 : w;
}

static bool convert(int format, const uint8_t *const *plane, const int *stride, const uint16_t *const *wide,
                    const int *wide_stride, const struct YuvConstants *m, uint8_t *n32, int ds, int w, int h);

// `ConvertVideoFrameToRGBPixelsTask` for one frame at once: the source's
// planes into `n32`, Skia's native order, which is BGRA in memory.
static bool to_n32(const uint8_t *base, const double *p, int format, int w, int h, uint8_t *n32) {
  const uint8_t *plane[4];
  int stride[4];
  for (int i = 0; i < 4; i++) {
    plane[i] = base + (int64_t)p[3 + i];
    stride[i] = (int)p[7 + i];
  }
  const struct YuvConstants *m = yuv_matrix((int)p[16], (int)p[17] == 2);
  const int ds = w * 4;
  // The 16-bit planes as libyuv reads them. A layout may put one at an odd
  // offset or give it an odd stride, and those rows are copied somewhere
  // aligned first.
  const uint16_t *wide[4] = {0};
  int wide_stride[4] = {0};
  uint8_t *copies[4] = {0};
  const bool deep = high_depth(format);
  if (deep) {
    for (int i = 0; i < planes_of(format); i++) {
      const int rows = plane_rows(format, i, h), bytes = plane_columns(format, i, w) * 2;
      if (((uintptr_t)plane[i] | (uintptr_t)stride[i]) & 1) {
        copies[i] = malloc((size_t)rows * (size_t)bytes);
        if (!copies[i]) {
          for (int j = 0; j < i; j++) free(copies[j]);
          return false;
        }
        for (int y = 0; y < rows; y++) memcpy(copies[i] + (size_t)y * (size_t)bytes, plane[i] + (int64_t)y * stride[i], (size_t)bytes);
        wide[i] = (const uint16_t *)(const void *)copies[i];
        wide_stride[i] = bytes / 2;
      } else {
        wide[i] = (const uint16_t *)(const void *)plane[i];
        wide_stride[i] = stride[i] / 2;
      }
    }
  }
  const bool ok = convert(format, plane, stride, wide, wide_stride, m, n32, ds, w, h);
  for (int i = 0; i < 4; i++) free(copies[i]);
  return ok;
}

static bool convert(int format, const uint8_t *const *plane, const int *stride, const uint16_t *const *wide,
                    const int *wide_stride, const struct YuvConstants *m, uint8_t *n32, int ds, int w, int h) {
#define Y16(i) wide[i], wide_stride[i]
  switch (format) {
    case F_I420:
      return I420ToARGBMatrixFilter(plane[0], stride[0], plane[1], stride[1], plane[2], stride[2], n32, ds, m, w, h,
                                    kFilterNone) == 0;
    case F_I422:
      return I422ToARGBMatrixFilter(plane[0], stride[0], plane[1], stride[1], plane[2], stride[2], n32, ds, m, w, h,
                                    kFilterNone) == 0;
    case F_I444:
      return I444ToARGBMatrix(plane[0], stride[0], plane[1], stride[1], plane[2], stride[2], n32, ds, m, w, h) == 0;
    case F_I420P10:
      return I010ToARGBMatrixFilter(Y16(0), Y16(1), Y16(2), n32, ds, m, w, h, kFilterNone) == 0;
    case F_I422P10:
      return I210ToARGBMatrixFilter(Y16(0), Y16(1), Y16(2), n32, ds, m, w, h, kFilterNone) == 0;
    case F_I444P10:
      return I410ToARGBMatrix(Y16(0), Y16(1), Y16(2), n32, ds, m, w, h) == 0;
    case F_I420P12:
      return I012ToARGBMatrix(Y16(0), Y16(1), Y16(2), n32, ds, m, w, h) == 0;
    case F_I420A:
      return I420AlphaToARGBMatrixFilter(plane[0], stride[0], plane[1], stride[1], plane[2], stride[2], plane[3],
                                         stride[3], n32, ds, m, w, h, 1, kFilterNone) == 0;
    case F_I422A:
      return I422AlphaToARGBMatrixFilter(plane[0], stride[0], plane[1], stride[1], plane[2], stride[2], plane[3],
                                         stride[3], n32, ds, m, w, h, 1, kFilterNone) == 0;
    case F_I444A:
      return I444AlphaToARGBMatrix(plane[0], stride[0], plane[1], stride[1], plane[2], stride[2], plane[3],
                                   stride[3], n32, ds, m, w, h, 1) == 0;
    case F_I420AP10:
      return I010AlphaToARGBMatrixFilter(Y16(0), Y16(1), Y16(2), Y16(3), n32, ds, m, w, h, 1, kFilterNone) == 0;
    case F_I422AP10:
      return I210AlphaToARGBMatrixFilter(Y16(0), Y16(1), Y16(2), Y16(3), n32, ds, m, w, h, 1, kFilterNone) == 0;
    case F_I444AP10:
      return I410AlphaToARGBMatrix(Y16(0), Y16(1), Y16(2), Y16(3), n32, ds, m, w, h, 1) == 0;
    case F_I422P12:
    case F_I444P12: {
      // `DownShiftHighbitVideoFrame`: libyuv has no 12-bit 4:2:2 or 4:4:4
      // conversion, so the planes are taken to eight bits first.
      const bool i422 = format == F_I422P12;
      const int cw = i422 ? (w + 1) / 2 : w;
      uint8_t *y8 = malloc((size_t)w * (size_t)h + 2 * (size_t)cw * (size_t)h);
      if (!y8) return false;
      uint8_t *u8 = y8 + (size_t)w * (size_t)h, *v8 = u8 + (size_t)cw * (size_t)h;
      Convert16To8Plane(Y16(0), y8, w, 1 << 12, w, h);
      Convert16To8Plane(Y16(1), u8, cw, 1 << 12, cw, h);
      Convert16To8Plane(Y16(2), v8, cw, 1 << 12, cw, h);
      const bool ok = i422 ? I422ToARGBMatrixFilter(y8, w, u8, cw, v8, cw, n32, ds, m, w, h, kFilterNone) == 0
                           : I444ToARGBMatrix(y8, w, u8, cw, v8, cw, n32, ds, m, w, h) == 0;
      free(y8);
      return ok;
    }
    case F_NV12:
      return NV12ToARGBMatrix(plane[0], stride[0], plane[1], stride[1], n32, ds, m, w, h) == 0;
    case F_RGBA:
    case F_RGBX:
    case F_BGRA:
    case F_BGRX: {
      // `SkPixmap::readPixels` into N32: a swap where the order differs and a
      // premultiply where the format has alpha.
      for (int y = 0; y < h; y++) {
        const uint8_t *s = plane[0] + (int64_t)y * stride[0];
        uint8_t *d = n32 + (int64_t)y * ds;
        if (format == F_RGBA || format == F_RGBX) {
          for (int x = 0; x < w; x++) {
            d[x * 4 + 0] = s[x * 4 + 2];
            d[x * 4 + 1] = s[x * 4 + 1];
            d[x * 4 + 2] = s[x * 4 + 0];
            d[x * 4 + 3] = s[x * 4 + 3];
          }
        } else {
          memcpy(d, s, (size_t)w * 4);
        }
        if (!opaque_format(format)) premultiply(d, w);
      }
      return true;
    }
    default:
      return false;
  }
#undef Y16
}

void ts_video_to_rgb(TsArray *src, TsArray *params, TsArray *dst) {
  tsi_view_validate(src);
  tsi_view_validate(params);
  tsi_view_validate(dst);
  if (params->len < 19) tsi_throw_named("TypeError", "not a frame conversion");
  const double *p = (const double *)(const void *)params->data;
  const int format = (int)p[0], w = (int)p[1], h = (int)p[2];
  const int dst_format = (int)p[13];
  const int64_t dst_offset = (int64_t)p[11], dst_stride = (int64_t)p[12];
  if (w <= 0 || h <= 0) return;
  if (dst_offset < 0 || dst_offset + (int64_t)(h - 1) * dst_stride + (int64_t)w * 4 > dst->len) {
    tsi_throw_named("RangeError", "a video frame copy reaches outside its destination");
  }
  const TsiColorSpace from = {(int)p[14], (int)p[15], (int)p[16], (int)p[17]};
  const int target = (int)p[18];
  uint8_t *out = (uint8_t *)dst->data + dst_offset;

  // `ConvertAndCopyToRGB`'s shortcut: the same format in the same colour
  // space is a copy.
  if (rgb_format(format) && format == dst_format && tsi_color_is_target(&from, target)) {
    const uint8_t *s = (const uint8_t *)src->data + (int64_t)p[3];
    for (int y = 0; y < h; y++) memmove(out + (int64_t)y * dst_stride, s + (int64_t)y * (int64_t)p[7], (size_t)w * 4);
    return;
  }
  uint8_t *n32 = malloc((size_t)w * (size_t)h * 4);
  if (!n32) tsi_throw_named("RangeError", "out of memory converting a video frame");
  if (!to_n32((const uint8_t *)src->data, p, format, w, h, n32)) {
    free(n32);
    tsi_throw_named("TypeError", "this video frame cannot be converted to RGB");
  }
  const bool swap = dst_format == F_RGBA || dst_format == F_RGBX;
  tsi_color_draw(n32, w * 4, out, (int)dst_stride, w, h, !opaque_format(format), swap, &from, target);
  free(n32);
}
