// `node:buffer` overlay over `ferrits:internal/buffer`.
// Adds `transcode`, `resolveObjectURL`, `isLatin1`, and `Buffer.stringLength`
// while keeping all byte kernels on `runtime/buffer.c`.

import { NodeTypeError, invalidArgType } from "./internal/errors.ts";

export function transcode(
  source: Uint8Array,
  fromEnc: "ascii" | "latin1" | "binary" | "utf8" | "utf-8" | "utf16le" | "ucs2" | "ucs-2" | "hex" | "base64" | "base64url",
  toEnc: "ascii" | "latin1" | "binary" | "utf8" | "utf-8" | "utf16le" | "ucs2" | "ucs-2" | "hex" | "base64" | "base64url",
): Buffer {
  const buf = Buffer.from(source);
  const text = buf.toString(fromEnc);
  return Buffer.from(text, toEnc);
}

export function resolveObjectURL(_id: string): Blob | undefined {
  return undefined;
}

export function isLatin1(input: string): boolean {
  if (typeof input !== "string") {
    throw invalidArgType("input", "string", input);
  }
  for (let i = 0; i < input.length; i++) {
    if (input.charCodeAt(i) > 0xff) return false;
  }
  return true;
}

function utf8StringLength(bytes: Uint8Array): number {
  const len = bytes.length;
  let units = 0;
  let i = 0;
  while (i < len) {
    const b0 = bytes[i]!;
    if (b0 < 0x80) {
      units += 1;
      i += 1;
    } else if (b0 >= 0xc2 && b0 <= 0xdf) {
      if (i + 1 < len && (bytes[i + 1]! & 0xc0) === 0x80) {
        units += 1;
        i += 2;
      } else {
        units += 1;
        i += 1;
      }
    } else if (b0 >= 0xe0 && b0 <= 0xef) {
      const b1 = i + 1 < len ? bytes[i + 1]! : 0;
      const b2 = i + 2 < len ? bytes[i + 2]! : 0;
      const validB1 =
        b0 === 0xe0
          ? b1 >= 0xa0 && b1 <= 0xbf
          : b0 === 0xed
            ? b1 >= 0x80 && b1 <= 0x9f
            : (b1 & 0xc0) === 0x80;
      if (i + 2 < len && validB1 && (b2 & 0xc0) === 0x80) {
        units += 1;
        i += 3;
      } else if (i + 1 < len && validB1) {
        units += 1;
        i += 2;
      } else {
        units += 1;
        i += 1;
      }
    } else if (b0 >= 0xf0 && b0 <= 0xf4) {
      const b1 = i + 1 < len ? bytes[i + 1]! : 0;
      const b2 = i + 2 < len ? bytes[i + 2]! : 0;
      const b3 = i + 3 < len ? bytes[i + 3]! : 0;
      const validB1 =
        b0 === 0xf0
          ? b1 >= 0x90 && b1 <= 0xbf
          : b0 === 0xf4
            ? b1 >= 0x80 && b1 <= 0x8f
            : (b1 & 0xc0) === 0x80;
      if (i + 3 < len && validB1 && (b2 & 0xc0) === 0x80 && (b3 & 0xc0) === 0x80) {
        units += 2;
        i += 4;
      } else if (i + 2 < len && validB1 && (b2 & 0xc0) === 0x80) {
        units += 1;
        i += 3;
      } else if (i + 1 < len && validB1) {
        units += 1;
        i += 2;
      } else {
        units += 1;
        i += 1;
      }
    } else {
      units += 1;
      i += 1;
    }
  }
  return units;
}

declare global {
  interface BufferConstructor {
    stringLength(input: ArrayBuffer | ArrayBufferView, encoding?: string): number;
  }
}

Buffer.stringLength = function (input: ArrayBuffer | ArrayBufferView, encoding = "utf8"): number {
  let bytes: Uint8Array;
  if (input instanceof Uint8Array) {
    bytes = input;
  } else if (ArrayBuffer.isView(input)) {
    bytes = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  } else if (input instanceof ArrayBuffer) {
    bytes = new Uint8Array(input);
  } else {
    throw invalidArgType("input", "ArrayBuffer, Buffer, or TypedArray", input);
  }
  if (typeof encoding !== "string") {
    throw invalidArgType("encoding", "string", encoding);
  }
  const length = bytes.byteLength;
  const enc = encoding.toLowerCase();
  if (enc === "utf8" || enc === "utf-8") {
    return length === 0 ? 0 : utf8StringLength(bytes);
  }
  if (enc === "utf16le" || enc === "utf-16le" || enc === "ucs2" || enc === "ucs-2") {
    return Math.floor(length / 2);
  }
  if (enc === "hex") {
    return length * 2;
  }
  if (enc === "base64") {
    return Math.ceil(length / 3) * 4;
  }
  if (enc === "base64url") {
    return Math.ceil((length * 4) / 3);
  }
  if (enc === "latin1" || enc === "binary" || enc === "ascii") {
    return length;
  }
  throw new NodeTypeError("ERR_UNKNOWN_ENCODING", `Unknown encoding: ${encoding}`);
};
