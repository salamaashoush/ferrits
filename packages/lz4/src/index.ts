import * as raw from "./raw.d.ts";

/** Maximum single-block uncompressed input size accepted by LZ4 (`0x7E000000`). */
export const MAX_INPUT_SIZE = 0x7e000000;

/** Default upper bound (64 MiB) on decompressed frame payload size in `decompressFrame`. */
export const DEFAULT_MAX_FRAME_SIZE = 64 * 1024 * 1024;

/** Return the linked LZ4 library version encoded as `major * 10000 + minor * 100 + release`. */
export function versionNumber(): number {
  return raw.lz4w_version_number();
}

/** Return the linked LZ4 library version string (e.g. `"1.10.0"`). */
export function versionString(): string {
  const v = raw.lz4w_version_number();
  const major = Math.floor(v / 10000);
  const minor = Math.floor((v % 10000) / 100);
  const release = v % 100;
  return `${major}.${minor}.${release}`;
}

/** Return the worst-case compressed size for an input of `inputSize` bytes (0 if out of range). */
export function compressBound(inputSize: number): number {
  return raw.lz4w_compress_bound(inputSize);
}

/**
 * Zero-allocation LZ4 block compression into caller-provided `dst`.
 * Returns the number of compressed bytes written.
 * Throws `RangeError` if `dst` is too small or `src` exceeds `MAX_INPUT_SIZE`.
 */
export function compressInto(src: Uint8Array, dst: Uint8Array, acceleration?: number): number {
  const written =
    acceleration === undefined
      ? raw.lz4w_compress_default(src, dst)
      : raw.lz4w_compress_fast(src, dst, acceleration);
  if (written < 0) {
    throw new RangeError("LZ4 compression failed: destination buffer too small or input too large");
  }
  return written;
}

/**
 * Zero-allocation LZ4 block decompression into caller-provided `dst`.
 * Returns the number of decompressed bytes written.
 * Throws `Error` if the compressed stream is corrupt/truncated or `dst` is too small.
 */
export function decompressInto(src: Uint8Array, dst: Uint8Array): number {
  const decoded = raw.lz4w_decompress_safe(src, dst);
  if (decoded < 0) {
    throw new Error("LZ4 decompression failed: corrupt stream or insufficient destination capacity");
  }
  return decoded;
}

/**
 * Zero-allocation partial LZ4 block decompression of up to `targetSize` prefix bytes into `dst`.
 * Returns the number of bytes decoded (may be less than `targetSize` if the block is shorter).
 * Throws `RangeError` if `targetSize < 0` or `Error` if the stream is corrupt or `dst` is too small.
 */
export function decompressPartialInto(
  src: Uint8Array,
  dst: Uint8Array,
  targetSize: number,
): number {
  if (targetSize < 0) {
    throw new RangeError("LZ4 partial decompression targetSize must be non-negative");
  }
  const decoded = raw.lz4w_decompress_safe_partial(src, dst, targetSize);
  if (decoded < 0) {
    throw new Error(
      "LZ4 partial decompression failed: corrupt stream or insufficient destination capacity",
    );
  }
  return decoded;
}

/** Compress `src` into a newly allocated, exact-sized LZ4 block. */
export function compress(src: Uint8Array, acceleration?: number): Uint8Array {
  if (src.length === 0) {
    return new Uint8Array(0);
  }
  const bound = raw.lz4w_compress_bound(src.length);
  if (bound <= 0) {
    throw new RangeError("LZ4 input exceeds maximum size");
  }
  const dst = new Uint8Array(bound);
  const written = compressInto(src, dst, acceleration);
  return written === dst.length ? dst : dst.slice(0, written);
}

/** Decompress LZ4 block `src` given an upper bound `maxDecompressedSize`, returning an exact-sized `Uint8Array`. */
export function decompress(src: Uint8Array, maxDecompressedSize: number): Uint8Array {
  if (maxDecompressedSize < 0) {
    throw new RangeError("LZ4 maxDecompressedSize must be non-negative");
  }
  if (src.length === 0) {
    return new Uint8Array(0);
  }
  const dst = new Uint8Array(maxDecompressedSize);
  const decoded = decompressInto(src, dst);
  return decoded === dst.length ? dst : dst.slice(0, decoded);
}

/**
 * Compress `src` with a 4-byte little-endian uncompressed-length prefix.
 * Convenient for self-describing packets, RPC payloads, and snapshots.
 */
export function compressFrame(src: Uint8Array, acceleration?: number): Uint8Array {
  const len = src.length;
  if (len > MAX_INPUT_SIZE) {
    throw new RangeError("LZ4 input exceeds maximum size");
  }
  if (len === 0) {
    return new Uint8Array(4);
  }
  const bound = raw.lz4w_compress_bound(len);
  if (bound <= 0) {
    throw new RangeError("LZ4 input exceeds maximum size");
  }
  const out = new Uint8Array(4 + bound);
  out[0] = len & 0xff;
  out[1] = (len >>> 8) & 0xff;
  out[2] = (len >>> 16) & 0xff;
  out[3] = (len >>> 24) & 0xff;
  const payload = out.subarray(4);
  const written =
    acceleration === undefined
      ? raw.lz4w_compress_default(src, payload)
      : raw.lz4w_compress_fast(src, payload, acceleration);
  if (written < 0) {
    throw new RangeError("LZ4 frame compression failed");
  }
  const total = 4 + written;
  return total === out.length ? out : out.slice(0, total);
}

/**
 * Decompress a length-prefixed frame produced by `compressFrame`.
 * Validates the 4-byte header against `maxSize` (default 64 MiB) before allocating.
 */
export function decompressFrame(
  frame: Uint8Array,
  maxSize = DEFAULT_MAX_FRAME_SIZE,
): Uint8Array {
  if (frame.length < 4) {
    throw new Error("LZ4 frame truncated: missing 4-byte length header");
  }
  const b0 = frame[0]!;
  const b1 = frame[1]!;
  const b2 = frame[2]!;
  const b3 = frame[3]!;
  const expectedLen = (b0 | (b1 << 8) | (b2 << 16) | (b3 << 24)) >>> 0;
  if (maxSize < 0 || expectedLen > maxSize || expectedLen > MAX_INPUT_SIZE) {
    throw new RangeError(
      "LZ4 frame uncompressed size " + expectedLen + " exceeds maxSize " + maxSize,
    );
  }
  if (expectedLen === 0) {
    if (frame.length !== 4) {
      throw new Error("LZ4 frame corrupt: unexpected trailing bytes for empty payload");
    }
    return new Uint8Array(0);
  }
  if (frame.length === 4) {
    throw new Error("LZ4 frame truncated: missing compressed payload");
  }
  const out = new Uint8Array(expectedLen);
  const decoded = raw.lz4w_decompress_safe(frame.subarray(4), out);
  if (decoded < 0) {
    throw new Error("LZ4 frame decompression failed: corrupt or truncated payload");
  }
  if (decoded !== expectedLen) {
    throw new Error(
      "LZ4 frame length mismatch: header declared " + expectedLen + " bytes, decoded " + decoded,
    );
  }
  return out;
}
