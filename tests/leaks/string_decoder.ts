// A decoder fed chunks and let go of again, which is what a stream does.
//
//   ./target/release/tsllvm build --stats examples/leaks/string_decoder.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// Two things here are easy to get wrong and neither is something
// `--rc-check` can see. A decoder holds bytes between chunks in a buffer of
// its own, so a write that joins them allocates and has to give that back
// whether it decoded anything or not; and every `write` answers a string, most
// of them empty, which the caller drops on the next line. The empty ones are
// the interesting half: a shared constant that is counted anyway is a count
// that runs away, and a fresh string per call that is not released is a leak of
// a header apiece.
import { StringDecoder } from "string_decoder";

const TURNS = Number(process.argv[2] ?? "500");

// Three bytes of one code point and four of another, so a chunk boundary lands
// inside a sequence rather than between two.
function bytes(bs: number[]): Buffer {
  let s = "";
  for (const b of bs) {
    s += String.fromCharCode(b);
  }
  return Buffer.from(s, "latin1");
}

const chunks = [
  bytes([0xe2, 0x82]),
  bytes([0xac, 0xf0]),
  bytes([0x9f, 0x98]),
  bytes([0x80, 0x41]),
];

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const utf8 = new StringDecoder("utf8");
  for (const c of chunks) {
    sink += utf8.write(c).length;
  }
  sink += utf8.end().length;

  // The encodings that hold nothing back, so what is measured is the answer
  // rather than the carry.
  const hex = new StringDecoder("hex");
  sink += hex.write(chunks[0] ?? bytes([0])).length;
  const b64 = new StringDecoder("base64");
  sink += b64.write(chunks[1] ?? bytes([0])).length;
  sink += b64.end().length;

  // And one abandoned with bytes still held, which is the decoder nobody ever
  // calls `end` on: the carry has to go back when the decoder does.
  const dropped = new StringDecoder("utf16le");
  sink += dropped.write(bytes([0x41, 0x00, 0x3d])).length;
}
console.log("turns:", TURNS, "sink:", sink);
export {};
