/* lz4_shim.c — Zero-overhead, bounds-checked C11 binding shim for `@ferrits/lz4`.
 *
 * Pure C with zero OS syscalls and zero heap allocation: compiles identically
 * for Linux, macOS, Windows, wasm32-wasip1, and wasm32-browser.
 */
#include "lz4_shim.h"

#include <limits.h>
#include <lz4.h>

int32_t lz4w_version_number(void) {
  return (int32_t)LZ4_versionNumber();
}

int32_t lz4w_compress_bound(int32_t input_size) {
  if (FERRITS_UNLIKELY(input_size < 0 || input_size > LZ4_MAX_INPUT_SIZE)) {
    return 0;
  }
  return (int32_t)LZ4_compressBound((int)input_size);
}

int32_t lz4w_compress_default(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                              uint8_t * LZ4W_RESTRICT dst, size_t dst_len) {
  if (src_len == 0) {
    return 0;
  }
  if (FERRITS_UNLIKELY(src == NULL || dst == NULL || dst_len == 0)) {
    return -1;
  }
  if (FERRITS_UNLIKELY(src_len > (size_t)LZ4_MAX_INPUT_SIZE || dst_len > (size_t)INT32_MAX)) {
    return -1;
  }
  int written = LZ4_compress_default(
    (const char *)src,
    (char *)dst,
    (int)src_len,
    (int)dst_len
  );
  return written > 0 ? (int32_t)written : -1;
}

int32_t lz4w_compress_fast(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                           uint8_t * LZ4W_RESTRICT dst, size_t dst_len,
                           int32_t acceleration) {
  if (src_len == 0) {
    return 0;
  }
  if (FERRITS_UNLIKELY(src == NULL || dst == NULL || dst_len == 0)) {
    return -1;
  }
  if (FERRITS_UNLIKELY(src_len > (size_t)LZ4_MAX_INPUT_SIZE || dst_len > (size_t)INT32_MAX)) {
    return -1;
  }
  int accel = acceleration < 1 ? 1 : (int)acceleration;
  int written = LZ4_compress_fast(
    (const char *)src,
    (char *)dst,
    (int)src_len,
    (int)dst_len,
    accel
  );
  return written > 0 ? (int32_t)written : -1;
}

int32_t lz4w_decompress_safe(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                             uint8_t * LZ4W_RESTRICT dst, size_t dst_len) {
  if (src_len == 0) {
    return 0;
  }
  if (FERRITS_UNLIKELY(src == NULL || src_len > (size_t)INT32_MAX || dst_len > (size_t)INT32_MAX)) {
    return -1;
  }
  if (FERRITS_UNLIKELY(dst == NULL && dst_len > 0)) {
    return -1;
  }
  char dummy = 0;
  char *out = dst != NULL ? (char *)dst : &dummy;
  int decoded = LZ4_decompress_safe(
    (const char *)src,
    out,
    (int)src_len,
    (int)dst_len
  );
  return (int32_t)decoded;
}

int32_t lz4w_decompress_safe_partial(const uint8_t * LZ4W_RESTRICT src, size_t src_len,
                                     uint8_t * LZ4W_RESTRICT dst, size_t dst_len,
                                     int32_t target_output_size) {
  if (FERRITS_UNLIKELY(target_output_size < 0)) {
    return -1;
  }
  if (src_len == 0 || target_output_size == 0) {
    return 0;
  }
  if (FERRITS_UNLIKELY(src == NULL || dst == NULL || src_len > (size_t)INT32_MAX || dst_len > (size_t)INT32_MAX)) {
    return -1;
  }
  if (FERRITS_UNLIKELY((size_t)target_output_size > dst_len)) {
    return -1;
  }
  int decoded = LZ4_decompress_safe_partial(
    (const char *)src,
    (char *)dst,
    (int)src_len,
    (int)target_output_size,
    (int)dst_len
  );
  return (int32_t)decoded;
}
