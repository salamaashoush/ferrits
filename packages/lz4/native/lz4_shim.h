/* lz4_shim.h — Compile-time ABI verification header for `@ferrits/lz4` (LZ4 v1.10.0).
 *
 * Included by both `native/lz4_shim.c` and `ferrits`'s `abi-headers` verifier so
 * the C definitions and `src/raw.d.ts` declarations are statically checked to match.
 */
#ifndef FERRITS_LZ4_SHIM_H
#define FERRITS_LZ4_SHIM_H

#include <ferrits.h>

#if defined(__cplusplus)
  #if defined(__GNUC__) || defined(__clang__)
    #define LZ4W_RESTRICT __restrict
  #else
    #define LZ4W_RESTRICT
  #endif
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 199901L
  #define LZ4W_RESTRICT restrict
#else
  #define LZ4W_RESTRICT
#endif

FERRITS_EXTERN_C_BEGIN

/* Library version encoded as major*10000 + minor*100 + release (e.g. 11000 for 1.10.0). */
int32_t lz4w_version_number(void);

/* Maximum compressed output size in worst case, or 0 if input_size < 0 or > LZ4_MAX_INPUT_SIZE. */
int32_t lz4w_compress_bound(int32_t input_size);

/* Compress `src` into `dst`. Returns 0 for empty input, >0 bytes written on success,
 * or -1 on insufficient dst capacity or out-of-range buffer lengths. */
int32_t lz4w_compress_default(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                              uint8_t * LZ4W_RESTRICT dst, size_t dst_len);

/* Compress `src` into `dst` with an acceleration factor (clamped to >= 1).
 * Returns 0 for empty input, >0 bytes written on success, or -1 on error. */
int32_t lz4w_compress_fast(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                           uint8_t * LZ4W_RESTRICT dst, size_t dst_len,
                           int32_t acceleration);

/* Safely decompress LZ4 block `src` into `dst`. Returns 0 for empty input,
 * >=0 decompressed byte count on success, or <0 on malformed stream / small dst. */
int32_t lz4w_decompress_safe(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                             uint8_t * LZ4W_RESTRICT dst, size_t dst_len);

/* Safely decompress up to `target_output_size` bytes from LZ4 block `src` into `dst`.
 * Returns >=0 decoded byte count on success, or <0 on invalid args / corrupt stream / small dst. */
int32_t lz4w_decompress_safe_partial(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                                     uint8_t * LZ4W_RESTRICT dst, size_t dst_len,
                                     int32_t target_output_size);

FERRITS_EXTERN_C_END

#endif /* FERRITS_LZ4_SHIM_H */
