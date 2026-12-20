// `node:buffer` overlay over `ferrits:internal/buffer`.
// Adds `transcode` while keeping all byte kernels on `runtime/buffer.c`.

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
