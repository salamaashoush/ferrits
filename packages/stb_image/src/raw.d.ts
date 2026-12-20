import type { i32, i32_slice, Readonly, u8_slice } from "ferrits:native";

/* Header inspection without decoding pixels (nounwind, no_callbacks, nocapture) */
export declare function stbw_info(
  data: Readonly<u8_slice>,
  out3: i32_slice,
): i32;

/* Decode image bytes into RGBA8888 output buffer (nounwind, no_callbacks, nocapture) */
export declare function stbw_decode_rgba_into(
  data: Readonly<u8_slice>,
  out_pixels: u8_slice,
  out3: i32_slice,
): i32;

/* Encode raw pixels into output buffer (0=PNG, 1=BMP, 2=TGA, 3=JPEG) */
export declare function stbw_encode_to_buf(
  format: i32,
  width: i32,
  height: i32,
  channels: i32,
  quality: i32,
  pixels: Readonly<u8_slice>,
  out_buf: u8_slice,
): i32;

/* High-quality RGBA8888 image resize into caller-provided output buffer */
export declare function stbw_resize_rgba_into(
  src: Readonly<u8_slice>,
  src_w: i32,
  src_h: i32,
  dst: u8_slice,
  dst_w: i32,
  dst_h: i32,
): i32;
