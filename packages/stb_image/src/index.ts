import * as raw from "./raw.d.ts";

/** Maximum byte length representable by the 32-bit C shim return code. */
const MAX_BYTE_LENGTH = 0x7fffffff;

const FMT_PNG = 0;
const FMT_BMP = 1;
const FMT_TGA = 2;
const FMT_JPEG = 3;

/** Module-local scratch buffer for `[width, height, channels]` out-parameters. */
const metaBuf = new Int32Array(3);

/** Image dimensions and source channel count parsed from an encoded image header. */
export interface ImageInfo {
  width: number;
  height: number;
  channels: number;
}

/** Decoded 4-channel RGBA8888 image pixels and metadata. */
export interface DecodedImage {
  width: number;
  height: number;
  channels: number;
  pixels: Uint8Array;
}

/**
 * Parse an encoded image header (PNG, JPEG, BMP, TGA, GIF, PSD, PIC, PNM)
 * without decoding pixels.
 * Throws `Error` if `data` is not a recognized/valid image.
 */
export function info(data: Uint8Array): ImageInfo {
  if (raw.stbw_info(data, metaBuf) !== 1) {
    throw new Error("stb_image: failed to parse image header");
  }
  return {
    width: metaBuf[0]!,
    height: metaBuf[1]!,
    channels: metaBuf[2]!,
  };
}

/**
 * Decode an encoded image (PNG, JPEG, BMP, TGA, GIF, PSD, PIC, PNM) into a newly
 * allocated 4-channel RGBA8888 `Uint8Array`.
 * `channels` reports the source image's original channel count; `pixels` is always RGBA8888.
 */
export function decodeRGBA(data: Uint8Array): DecodedImage {
  if (raw.stbw_info(data, metaBuf) !== 1) {
    throw new Error("stb_image: failed to decode image");
  }
  const width = metaBuf[0]!;
  const height = metaBuf[1]!;
  const byteLen = width * height * 4;
  if (byteLen <= 0 || byteLen > MAX_BYTE_LENGTH) {
    throw new RangeError("stb_image: decoded RGBA size exceeds maximum buffer length");
  }

  let pixels = new Uint8Array(byteLen);
  let written = raw.stbw_decode_rgba_into(data, pixels, metaBuf);
  if (written === -2) {
    const exactLen = metaBuf[0]! * metaBuf[1]! * 4;
    if (exactLen <= 0 || exactLen > MAX_BYTE_LENGTH) {
      throw new RangeError("stb_image: decoded RGBA size exceeds maximum buffer length");
    }
    pixels = new Uint8Array(exactLen);
    written = raw.stbw_decode_rgba_into(data, pixels, metaBuf);
  }
  if (written < 0) {
    throw new Error("stb_image: failed to decode image");
  }

  return {
    width: metaBuf[0]!,
    height: metaBuf[1]!,
    channels: metaBuf[2]!,
    pixels: written === pixels.length ? pixels : pixels.slice(0, written),
  };
}

/**
 * Decode an encoded image into a caller-provided RGBA8888 buffer `outPixels`.
 * Throws `RangeError` if `outPixels` is smaller than `width * height * 4`,
 * or `Error` if `data` cannot be decoded.
 */
export function decodeRGBAInto(data: Uint8Array, outPixels: Uint8Array): ImageInfo {
  const rc = raw.stbw_decode_rgba_into(data, outPixels, metaBuf);
  if (rc === -2) {
    const needed = metaBuf[0]! * metaBuf[1]! * 4;
    throw new RangeError(
      "stb_image: output pixel buffer too small (" + outPixels.length + " < " + needed + ")",
    );
  }
  if (rc < 0) {
    throw new Error("stb_image: failed to decode image");
  }
  return {
    width: metaBuf[0]!,
    height: metaBuf[1]!,
    channels: metaBuf[2]!,
  };
}

function encodeInternal(
  format: number,
  label: string,
  pixels: Uint8Array,
  width: number,
  height: number,
  channels: number,
  quality: number,
): Uint8Array {
  if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0) {
    throw new RangeError("stb_image: " + label + " width and height must be positive integers");
  }
  if (!Number.isInteger(channels) || channels < 1 || channels > 4) {
    throw new RangeError("stb_image: " + label + " channels must be 1, 2, 3, or 4");
  }
  const neededInput = width * height * channels;
  if (pixels.length < neededInput) {
    throw new RangeError(
      "stb_image: " + label + " pixel buffer too small (" + pixels.length + " < " + neededInput + ")",
    );
  }

  const estimate = width * height * Math.max(channels, 3) + height * 4 + 1024;
  const initialCap = Math.min(MAX_BYTE_LENGTH, Math.max(4096, estimate));
  const out = new Uint8Array(initialCap);

  const written = raw.stbw_encode_to_buf(
    format,
    width,
    height,
    channels,
    quality,
    pixels,
    out,
  );
  if (written > 0) {
    return written === out.length ? out : out.slice(0, written);
  }
  if (written < 0) {
    const exactCap = -written;
    const exactBuf = new Uint8Array(exactCap);
    const written2 = raw.stbw_encode_to_buf(
      format,
      width,
      height,
      channels,
      quality,
      pixels,
      exactBuf,
    );
    if (written2 <= 0) {
      throw new Error("stb_image: failed to encode " + label);
    }
    return written2 === exactBuf.length ? exactBuf : exactBuf.slice(0, written2);
  }
  throw new Error("stb_image: failed to encode " + label);
}

/** Encode raw pixel data (`channels`: 1=Y, 2=YA, 3=RGB, 4=RGBA; default 4) as lossless PNG. */
export function encodePNG(
  pixels: Uint8Array,
  width: number,
  height: number,
  channels = 4,
): Uint8Array {
  return encodeInternal(FMT_PNG, "PNG", pixels, width, height, channels, 0);
}

/** Encode raw pixel data (`channels`: 1..4; default 4) as BMP. */
export function encodeBMP(
  pixels: Uint8Array,
  width: number,
  height: number,
  channels = 4,
): Uint8Array {
  return encodeInternal(FMT_BMP, "BMP", pixels, width, height, channels, 0);
}

/** Encode raw pixel data (`channels`: 1..4; default 4) as lossless TGA. */
export function encodeTGA(
  pixels: Uint8Array,
  width: number,
  height: number,
  channels = 4,
): Uint8Array {
  return encodeInternal(FMT_TGA, "TGA", pixels, width, height, channels, 0);
}

/**
 * Encode raw pixel data (`channels`: 1..4; default 4) as JPEG.
 * `quality` is clamped to `[1, 100]` (default `90`).
 */
export function encodeJPEG(
  pixels: Uint8Array,
  width: number,
  height: number,
  channels = 4,
  quality = 90,
): Uint8Array {
  if (!Number.isFinite(quality)) {
    throw new RangeError("stb_image: JPEG quality must be a finite number");
  }
  const q = Math.max(1, Math.min(100, Math.round(quality)));
  return encodeInternal(FMT_JPEG, "JPEG", pixels, width, height, channels, q);
}

/**
 * Zero-allocation high-quality RGBA8888 resize from `(srcW, srcH)` into caller-provided `dst`
 * of dimensions `(dstW, dstH)`.
 * Returns the number of RGBA bytes written (`dstW * dstH * 4`).
 * Throws `RangeError` if dimensions are invalid or either buffer is too small.
 */
export function resizeRGBAInto(
  src: Uint8Array,
  srcW: number,
  srcH: number,
  dst: Uint8Array,
  dstW: number,
  dstH: number,
): number {
  if (
    !Number.isInteger(srcW) ||
    !Number.isInteger(srcH) ||
    !Number.isInteger(dstW) ||
    !Number.isInteger(dstH) ||
    srcW <= 0 ||
    srcH <= 0 ||
    dstW <= 0 ||
    dstH <= 0
  ) {
    throw new RangeError("stb_image: resize dimensions must be positive integers");
  }
  const srcNeed = srcW * srcH * 4;
  const dstNeed = dstW * dstH * 4;
  if (srcNeed > MAX_BYTE_LENGTH || dstNeed > MAX_BYTE_LENGTH) {
    throw new RangeError("stb_image: resize dimensions exceed maximum buffer length");
  }
  if (src.length < srcNeed) {
    throw new RangeError(
      "stb_image: source RGBA buffer too small (" + src.length + " < " + srcNeed + ")",
    );
  }
  if (dst.length < dstNeed) {
    throw new RangeError(
      "stb_image: destination RGBA buffer too small (" + dst.length + " < " + dstNeed + ")",
    );
  }
  const written = raw.stbw_resize_rgba_into(src, srcW, srcH, dst, dstW, dstH);
  if (written < 0) {
    throw new RangeError("stb_image: RGBA resize failed");
  }
  return written;
}

/**
 * High-quality RGBA8888 resize from `(srcW, srcH)` to `(dstW, dstH)`,
 * returning a newly allocated `Uint8Array` of length `dstW * dstH * 4`.
 */
export function resizeRGBA(
  pixels: Uint8Array,
  srcW: number,
  srcH: number,
  dstW: number,
  dstH: number,
): Uint8Array {
  if (
    !Number.isInteger(srcW) ||
    !Number.isInteger(srcH) ||
    !Number.isInteger(dstW) ||
    !Number.isInteger(dstH) ||
    srcW <= 0 ||
    srcH <= 0 ||
    dstW <= 0 ||
    dstH <= 0
  ) {
    throw new RangeError("stb_image: resize dimensions must be positive integers");
  }
  const dstNeed = dstW * dstH * 4;
  if (dstNeed > MAX_BYTE_LENGTH) {
    throw new RangeError("stb_image: resize output size exceeds maximum buffer length");
  }
  const dst = new Uint8Array(dstNeed);
  resizeRGBAInto(pixels, srcW, srcH, dst, dstW, dstH);
  return dst;
}
