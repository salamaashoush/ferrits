// `windowBits`, `memLevel` and `strategy`, each of which changes the bytes:
// a raw stream deflated at a window of 9 inflates at 9, a zlib stream's
// header says which window it was written with, and a window too small for
// the framing is node's `RangeError`.
import { constants, deflateRawSync, deflateSync, gunzipSync, gzipSync, inflateRawSync, inflateSync } from "node:zlib";

const text = new TextEncoder().encode("a window narrower than the default ".repeat(40));

const raw = deflateRawSync(text, { windowBits: 9 });
console.log("raw at 9:", inflateRawSync(raw, { windowBits: 9 }).length === text.length);

const narrow = deflateSync(text, { windowBits: 10, memLevel: 2 });
console.log("header names 10:", narrow[0] === 0x28, inflateSync(narrow).length === text.length);

const huffman = gzipSync(text, { strategy: constants.Z_HUFFMAN_ONLY });
const plain = gzipSync(text);
console.log("huffman only is larger:", huffman.length > plain.length, gunzipSync(huffman).length === text.length);

try {
  gzipSync(text, { windowBits: 8 });
} catch (e) {
  const err = e as NodeJS.ErrnoException;
  console.log("gzip at 8:", err.name, err.code, err.message);
}
try {
  deflateSync(text, { memLevel: 10 });
} catch (e) {
  console.log("memLevel 10:", (e as Error).message);
}
