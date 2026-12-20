import type { i32, Pure, Readonly, u8_slice } from "ferrits:native";

/* Diagnostics & worst-case sizing (pure, nounwind, no_callbacks) */
export declare function lz4w_version_number(): Pure<i32>;
export declare function lz4w_compress_bound(input_size: i32): Pure<i32>;

/* Zero-copy block compression & decompression (nounwind, no_callbacks, nocapture) */
export declare function lz4w_compress_default(
  src: Readonly<u8_slice>,
  dst: u8_slice,
): i32;
export declare function lz4w_compress_fast(
  src: Readonly<u8_slice>,
  dst: u8_slice,
  acceleration: i32,
): i32;
export declare function lz4w_decompress_safe(
  src: Readonly<u8_slice>,
  dst: u8_slice,
): i32;
export declare function lz4w_decompress_safe_partial(
  src: Readonly<u8_slice>,
  dst: u8_slice,
  target_output_size: i32,
): i32;
