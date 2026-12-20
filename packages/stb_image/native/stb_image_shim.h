/* stb_image_shim.h — Compile-time ABI verification header for `@ferrits/stb_image`.
 *
 * Included by both `native/stb_image_shim.c` and `ferrits`'s `abi-headers` verifier
 * so the C definitions and `src/raw.d.ts` declarations are statically checked to match.
 */
#ifndef FERRITS_STB_IMAGE_SHIM_H
#define FERRITS_STB_IMAGE_SHIM_H

#include <ferrits.h>

#if defined(__cplusplus)
  #if defined(__GNUC__) || defined(__clang__)
    #define STBW_RESTRICT __restrict
  #else
    #define STBW_RESTRICT
  #endif
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 199901L
  #define STBW_RESTRICT restrict
#else
  #define STBW_RESTRICT
#endif

FERRITS_EXTERN_C_BEGIN

/* Parse image header without decoding pixels.
 * Writes [width, height, channels] into `out3` (requires out3_len >= 3).
 * Returns 1 on success, 0 on invalid/unsupported data or invalid arguments. */
int32_t stbw_info(const uint8_t * STBW_RESTRICT data, size_t data_len,
                  int32_t * STBW_RESTRICT out3, size_t out3_len);

/* Decode PNG/JPEG/BMP/TGA/GIF/PSD/PIC/PNM image into 4-channel RGBA8888 `out_pixels`.
 * Always writes [width, height, orig_channels] into `out3` when decoding succeeds.
 * Returns width * height * 4 on success, -2 if `out_len` is too small (after writing `out3`),
 * or -1 on decode error / invalid arguments. */
int32_t stbw_decode_rgba_into(const uint8_t * STBW_RESTRICT data, size_t data_len,
                              uint8_t * STBW_RESTRICT out_pixels, size_t out_len,
                              int32_t * STBW_RESTRICT out3, size_t out3_len);

/* Encode raw pixels (`channels` in 1..4) into `out_buf`.
 * `format`: 0 = PNG, 1 = BMP, 2 = TGA, 3 = JPEG (`quality` 1..100, used by JPEG).
 * Returns encoded byte count (> 0) on success, -required_bytes (< 0) if `out_len` is
 * smaller than the encoded output, or 0 on error / invalid arguments. */
int32_t stbw_encode_to_buf(int32_t format, int32_t width, int32_t height,
                           int32_t channels, int32_t quality,
                           const uint8_t * STBW_RESTRICT pixels, size_t pixels_len,
                           uint8_t * STBW_RESTRICT out_buf, size_t out_len);

/* Resize RGBA8888 pixels from (src_w, src_h) to (dst_w, dst_h) using stb_image_resize2.
 * Bounds-checked on both `src_len >= src_w * src_h * 4` and `dst_len >= dst_w * dst_h * 4`.
 * Returns dst_w * dst_h * 4 on success, or -1 on invalid arguments / resize failure. */
int32_t stbw_resize_rgba_into(const uint8_t * STBW_RESTRICT src, size_t src_len,
                              int32_t src_w, int32_t src_h,
                              uint8_t * STBW_RESTRICT dst, size_t dst_len,
                              int32_t dst_w, int32_t dst_h);

FERRITS_EXTERN_C_END

#endif /* FERRITS_STB_IMAGE_SHIM_H */
