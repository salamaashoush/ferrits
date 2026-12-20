/* stb_image_shim.c — Zero-OS-dependency, bounds-checked C11 shim for `@ferrits/stb_image`.
 *
 * Vendors `nothings/stb` (`stb_image.h` v2.34, `stb_image_write.h` v1.19) and
 * `nothings/stb_image_resize` (`stb_image_resize2.h` v2.51) with static linkage
 * and `STBI_NO_STDIO` / `STBI_WRITE_NO_STDIO` so:
 *   - zero `FILE*` / stdio symbols are referenced (clean on wasm32-wasip1 & wasm32-browser);
 *   - zero `stbi_*` / `stbir_*` symbols are exported (zero collision with `@ferrits/raylib` or
 *     other native packages that also bundle stb headers).
 */
#include "stb_image_shim.h"

#include <limits.h>
#include <stddef.h>
#include <stdint.h>

#if defined(__wasm__) && !defined(STBI_NO_THREAD_LOCALS)
  #define STBI_NO_THREAD_LOCALS
#endif

#ifndef STBI_NO_STDIO
  #define STBI_NO_STDIO
#endif
#ifndef STBI_WRITE_NO_STDIO
  #define STBI_WRITE_NO_STDIO
#endif

#define STB_IMAGE_STATIC
#define STB_IMAGE_IMPLEMENTATION
#define STB_IMAGE_WRITE_STATIC
#define STB_IMAGE_WRITE_IMPLEMENTATION
#define STB_IMAGE_RESIZE_STATIC
#define STB_IMAGE_RESIZE_IMPLEMENTATION

#if defined(__clang__)
  #pragma clang diagnostic push
  #pragma clang diagnostic ignored "-Wall"
  #pragma clang diagnostic ignored "-Wextra"
  #pragma clang diagnostic ignored "-Wunused-function"
  #pragma clang diagnostic ignored "-Wunused-parameter"
  #pragma clang diagnostic ignored "-Wsign-compare"
  #pragma clang diagnostic ignored "-Wsign-conversion"
  #pragma clang diagnostic ignored "-Wmissing-field-initializers"
#elif defined(__GNUC__)
  #pragma GCC diagnostic push
  #pragma GCC diagnostic ignored "-Wall"
  #pragma GCC diagnostic ignored "-Wextra"
  #pragma GCC diagnostic ignored "-Wunused-function"
  #pragma GCC diagnostic ignored "-Wunused-parameter"
  #pragma GCC diagnostic ignored "-Wsign-compare"
  #pragma GCC diagnostic ignored "-Wmissing-field-initializers"
#endif

#include <stb_image.h>
#include <stb_image_write.h>
#include <stb_image_resize2.h>

#if defined(__clang__)
  #pragma clang diagnostic pop
#elif defined(__GNUC__)
  #pragma GCC diagnostic pop
#endif

enum {
  STBW_FMT_PNG  = 0,
  STBW_FMT_BMP  = 1,
  STBW_FMT_TGA  = 2,
  STBW_FMT_JPEG = 3
};

int32_t stbw_info(const uint8_t * STBW_RESTRICT data, size_t data_len,
                  int32_t * STBW_RESTRICT out3, size_t out3_len) {
  if (FERRITS_UNLIKELY(data == NULL || data_len == 0 || data_len > (size_t)INT32_MAX)) {
    return 0;
  }
  if (FERRITS_UNLIKELY(out3 == NULL || out3_len < 3)) {
    return 0;
  }

  int w = 0;
  int h = 0;
  int comp = 0;
  int ok = stbi_info_from_memory(data, (int)data_len, &w, &h, &comp);
  if (!ok || w <= 0 || h <= 0 || comp <= 0) {
    return 0;
  }

  out3[0] = (int32_t)w;
  out3[1] = (int32_t)h;
  out3[2] = (int32_t)comp;
  return 1;
}

int32_t stbw_decode_rgba_into(const uint8_t * STBW_RESTRICT data, size_t data_len,
                              uint8_t * STBW_RESTRICT out_pixels, size_t out_len,
                              int32_t * STBW_RESTRICT out3, size_t out3_len) {
  if (FERRITS_UNLIKELY(data == NULL || data_len == 0 || data_len > (size_t)INT32_MAX)) {
    return -1;
  }
  if (FERRITS_UNLIKELY(out3 == NULL || out3_len < 3)) {
    return -1;
  }
  if (FERRITS_UNLIKELY(out_pixels == NULL && out_len > 0)) {
    return -1;
  }

  int w = 0;
  int h = 0;
  int comp = 0;
  stbi_uc *decoded = stbi_load_from_memory(data, (int)data_len, &w, &h, &comp, 4);
  if (decoded == NULL) {
    return -1;
  }
  if (FERRITS_UNLIKELY(w <= 0 || h <= 0 || comp <= 0)) {
    stbi_image_free(decoded);
    return -1;
  }

  uint64_t total_u64 = (uint64_t)(uint32_t)w * (uint64_t)(uint32_t)h * 4u;
  if (FERRITS_UNLIKELY(total_u64 == 0 || total_u64 > (uint64_t)INT32_MAX)) {
    stbi_image_free(decoded);
    return -1;
  }

  out3[0] = (int32_t)w;
  out3[1] = (int32_t)h;
  out3[2] = (int32_t)comp;

  size_t total = (size_t)total_u64;
  if (FERRITS_UNLIKELY(out_pixels == NULL || out_len < total)) {
    stbi_image_free(decoded);
    return -2;
  }

  ferrits_memcpy(out_pixels, decoded, total);
  stbi_image_free(decoded);
  return (int32_t)total;
}

typedef struct {
  uint8_t *dst;
  size_t cap;
  uint64_t total;
  int overflow;
} stbw_buf_sink;

static void stbw_sink_write(void *context, void *data, int size) {
  stbw_buf_sink *sink = (stbw_buf_sink *)context;
  if (FERRITS_UNLIKELY(size <= 0 || data == NULL)) {
    return;
  }

  size_t n = (size_t)size;
  if (sink->total <= (uint64_t)INT32_MAX) {
    if (sink->dst != NULL && sink->total < (uint64_t)sink->cap) {
      size_t pos = (size_t)sink->total;
      size_t avail = sink->cap - pos;
      size_t to_copy = n < avail ? n : avail;
      ferrits_memcpy(sink->dst + pos, data, to_copy);
    }
    if (n > (uint64_t)INT32_MAX - sink->total) {
      sink->overflow = 1;
      sink->total = (uint64_t)INT32_MAX + 1u;
    } else {
      sink->total += (uint64_t)n;
    }
  } else {
    sink->overflow = 1;
  }
}

int32_t stbw_encode_to_buf(int32_t format, int32_t width, int32_t height,
                           int32_t channels, int32_t quality,
                           const uint8_t * STBW_RESTRICT pixels, size_t pixels_len,
                           uint8_t * STBW_RESTRICT out_buf, size_t out_len) {
  if (FERRITS_UNLIKELY(format < STBW_FMT_PNG || format > STBW_FMT_JPEG)) {
    return 0;
  }
  if (FERRITS_UNLIKELY(width <= 0 || height <= 0 || channels < 1 || channels > 4)) {
    return 0;
  }

  uint64_t row_bytes_u64 = (uint64_t)(uint32_t)width * (uint64_t)(uint32_t)channels;
  uint64_t need_pixels_u64 = row_bytes_u64 * (uint64_t)(uint32_t)height;
  if (FERRITS_UNLIKELY(row_bytes_u64 == 0 || row_bytes_u64 > (uint64_t)INT32_MAX ||
                      need_pixels_u64 == 0 || need_pixels_u64 > (uint64_t)SIZE_MAX)) {
    return 0;
  }
  if (FERRITS_UNLIKELY(pixels == NULL || pixels_len < (size_t)need_pixels_u64)) {
    return 0;
  }
  if (FERRITS_UNLIKELY(out_buf == NULL && out_len > 0)) {
    return 0;
  }

  stbw_buf_sink sink;
  sink.dst = out_buf;
  sink.cap = out_len;
  sink.total = 0;
  sink.overflow = 0;

  int ok = 0;
  switch (format) {
    case STBW_FMT_PNG:
      ok = stbi_write_png_to_func(
        stbw_sink_write,
        &sink,
        (int)width,
        (int)height,
        (int)channels,
        pixels,
        (ptrdiff_t)row_bytes_u64
      );
      break;
    case STBW_FMT_BMP:
      ok = stbi_write_bmp_to_func(
        stbw_sink_write,
        &sink,
        (int)width,
        (int)height,
        (int)channels,
        pixels
      );
      break;
    case STBW_FMT_TGA:
      ok = stbi_write_tga_to_func(
        stbw_sink_write,
        &sink,
        (int)width,
        (int)height,
        (int)channels,
        pixels
      );
      break;
    case STBW_FMT_JPEG: {
      int q = quality < 1 ? 1 : (quality > 100 ? 100 : (int)quality);
      ok = stbi_write_jpg_to_func(
        stbw_sink_write,
        &sink,
        (int)width,
        (int)height,
        (int)channels,
        pixels,
        q
      );
      break;
    }
    default:
      return 0;
  }

  if (FERRITS_UNLIKELY(!ok || sink.overflow || sink.total == 0 || sink.total > (uint64_t)INT32_MAX)) {
    return 0;
  }
  if (sink.total > (uint64_t)out_len) {
    return -(int32_t)sink.total;
  }
  return (int32_t)sink.total;
}

int32_t stbw_resize_rgba_into(const uint8_t * STBW_RESTRICT src, size_t src_len,
                              int32_t src_w, int32_t src_h,
                              uint8_t * STBW_RESTRICT dst, size_t dst_len,
                              int32_t dst_w, int32_t dst_h) {
  if (FERRITS_UNLIKELY(src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0)) {
    return -1;
  }

  uint64_t src_row_u64 = (uint64_t)(uint32_t)src_w * 4u;
  uint64_t src_need_u64 = src_row_u64 * (uint64_t)(uint32_t)src_h;
  uint64_t dst_row_u64 = (uint64_t)(uint32_t)dst_w * 4u;
  uint64_t dst_need_u64 = dst_row_u64 * (uint64_t)(uint32_t)dst_h;
  if (FERRITS_UNLIKELY(src_need_u64 == 0 || src_need_u64 > (uint64_t)INT32_MAX ||
                      dst_need_u64 == 0 || dst_need_u64 > (uint64_t)INT32_MAX)) {
    return -1;
  }
  if (FERRITS_UNLIKELY(src == NULL || dst == NULL ||
                      src_len < (size_t)src_need_u64 || dst_len < (size_t)dst_need_u64)) {
    return -1;
  }

  unsigned char *res = stbir_resize_uint8_linear(
    src,
    (int)src_w,
    (int)src_h,
    (stbir_int64)src_row_u64,
    dst,
    (int)dst_w,
    (int)dst_h,
    (stbir_int64)dst_row_u64,
    STBIR_RGBA
  );
  if (FERRITS_UNLIKELY(res == NULL)) {
    return -1;
  }
  return (int32_t)dst_need_u64;
}
