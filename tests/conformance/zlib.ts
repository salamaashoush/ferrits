// `node:zlib`'s synchronous half, which is the part node spells the same way.
//
// What is compared is behaviour and not bytes: this is zlib-ng and node is
// zlib, and the two produce different deflate streams at the same ratio, which
// is what a compressor is allowed to do. So every check here is a round trip,
// a framing byte, or a checksum, and each of those is defined by the format.
import {
  gzipSync, gunzipSync, deflateSync, inflateSync, deflateRawSync, inflateRawSync,
  unzipSync, crc32,
} from "node:zlib";

const enc = new TextEncoder();
const dec = new TextDecoder();

let text = "";
for (let i = 0; i < 200; i++) text += "the quick brown fox jumps over the lazy dog ";
const bytes = enc.encode(text);

// The gzip framing: the two magic bytes and the deflate method, which RFC 1952
// fixes and no implementation may choose differently.
const gz = gzipSync(bytes);
console.log("gzip magic:", gz[0], gz[1], gz[2]);
console.log("gzip shrinks:", gz.length < bytes.length);
console.log("gunzip:", dec.decode(gunzipSync(gz)) === text);

// The zlib framing, whose first byte is the window and the method: 0x78 for a
// 32 KB window and deflate, which is what every implementation writes.
const df = deflateSync(bytes);
console.log("zlib header:", df[0]);
console.log("inflate:", dec.decode(inflateSync(df)) === text);

// And the raw form, which carries neither header nor trailer and is therefore
// the shortest of the three.
const raw = deflateRawSync(bytes);
console.log("raw is shortest:", raw.length < df.length, df.length < gz.length);
console.log("inflateRaw:", dec.decode(inflateRawSync(raw)) === text);

// The level, which is node's own option shape.
console.log("levels:", gzipSync(bytes, { level: 1 }).length >= gzipSync(bytes, { level: 9 }).length);

// The empty input, which every framing still writes a header for.
const empty = enc.encode("");
console.log("empty:", gunzipSync(gzipSync(empty)).length, inflateSync(deflateSync(empty)).length);

// One byte, and the size boundary a chunked implementation gets wrong.
for (const n of [1, 15, 16, 16383, 16384, 16385]) {
  let s = "";
  for (let i = 0; i < n; i++) s += "a";
  const b = enc.encode(s);
  console.log(n, dec.decode(gunzipSync(gzipSync(b))) === s);
}

// Data that is not what it claims to be, which throws in both.
try {
  gunzipSync(enc.encode("not a gzip stream at all"));
  console.log("never reached");
} catch (e) {
  console.log("bad data:", e instanceof Error);
}

// The checksum, which is defined by the format and so is the same number
// everywhere. The seed is the caller's, so a sum over two chunks is the same
// call again.
console.log("crc32:", crc32(enc.encode("hello")));
console.log("crc32 seeded:", crc32(enc.encode("lo"), crc32(enc.encode("hel"))));
console.log("crc32 empty:", crc32(empty));

// `unzip`, which reads either framing by looking at the first bytes. The
// library does the looking, so a gzip member and a zlib stream both go in and
// the same text comes out.
console.log("unzip gzip:", dec.decode(unzipSync(gz)) === text);
console.log("unzip zlib:", dec.decode(unzipSync(df)) === text);
try {
  unzipSync(enc.encode("neither framing at all"));
  console.log("never reached");
} catch (e) {
  console.log("unzip refuses:", e instanceof Error);
}
