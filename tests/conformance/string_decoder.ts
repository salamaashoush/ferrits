// tsc-diverges: TS2339 -- `encoding` is an own property on a decoder at run
// time, `Object.keys(d)` answering `[ "encoding" ]`, and `@types/node` does
// not declare it.
// tsc-diverges: TS2345 -- node matches its labels without case and the
// declared parameter is a union of the canonical spellings, so `UCS2` is a
// type error against a decoder that accepts it, and so is the name node has
// not got at all, whose refusal is what the last case here is about.
// `node:string_decoder`, which is node own and predates the Encoding
// Standard.
//
// It is a `TextDecoder` with `{ stream: true }` in shape and not in surface,
// and the places they differ are what is pinned here: the label set is node
// own, its `latin1` is ISO-8859-1 rather than the windows-1252 the standard
// label table sends that name to, `hex` and `base64` are encodings where the
// standard has none, and `end` drops a trailing half code unit where the
// standard replaces it.
//
// Every chunk is written out as the bytes it is. A `Buffer` over a latin1
// string is the one spelling of an arbitrary byte sequence that both engines
// and `tsc` accept, and writing the numbers keeps this file ASCII, which
// matters for a file whose subject is bytes that are not.
import { StringDecoder } from "string_decoder";

function bytes(bs: number[]): Buffer {
  let s = "";
  for (const b of bs) {
    s += String.fromCharCode(b);
  }
  return Buffer.from(s, "latin1");
}

// A code point split across two chunks, which is the whole reason this exists:
// the first write has nothing to say and the second answers the character.
const utf8 = new StringDecoder("utf8");
console.log(JSON.stringify(utf8.write(bytes([0xe2, 0x82]))));
console.log(JSON.stringify(utf8.write(bytes([0xac]))));
console.log(JSON.stringify(utf8.end()));

// The same one byte at a time, over an astral code point, which is four.
const slow = new StringDecoder("utf8");
let out = "";
for (const b of [0xf0, 0x9f, 0x98, 0x80, 0x21]) {
  out += slow.write(bytes([b]));
}
console.log(JSON.stringify(out));

// An incomplete sequence at the end of a stream is one replacement character
// per maximal invalid subpart, which is the rule the standard decoder follows
// too and is not one per byte.
const cut = new StringDecoder("utf8");
console.log(JSON.stringify(cut.write(bytes([0xf0, 0x9f]))));
console.log(JSON.stringify(cut.end()));
console.log(JSON.stringify(new StringDecoder("utf8").write(bytes([0x41, 0xff, 0x42]))));
console.log(JSON.stringify(new StringDecoder("utf8").write(bytes([0xed, 0xa0, 0x80]))));

// UTF-16, where a chunk may end on half a code unit and where a lead surrogate
// is held back so the pair that follows decodes whole rather than becoming two
// replacement characters.
const u16 = new StringDecoder("utf16le");
console.log(JSON.stringify(u16.write(bytes([0x41, 0x00, 0x42]))));
console.log(JSON.stringify(u16.write(bytes([0x00]))));
console.log(JSON.stringify(u16.write(bytes([0x3d, 0xd8]))));
console.log(JSON.stringify(u16.write(bytes([0x00, 0xde]))));

// A trailing half code unit is dropped at the end of a stream. The standard
// `TextDecoder` answers a replacement character for the same bytes and node
// does not, and node is the contract.
const odd = new StringDecoder("utf16le");
console.log(JSON.stringify(odd.write(bytes([0x41, 0x00, 0x3d]))));
console.log(JSON.stringify(odd.end()));

// `latin1` is ISO-8859-1: every byte is the code point it numbers, including
// the thirty-two the Encoding Standard reads as typography.
console.log(JSON.stringify(new StringDecoder("latin1").write(bytes([0x80, 0x9f, 0xff, 0x41]))));
// `ascii` masks the high bit off rather than refusing the byte.
console.log(JSON.stringify(new StringDecoder("ascii").write(bytes([0x41, 0xc3, 0xa9, 0xff]))));

// `hex` and `base64` are encodings node has here and the standard does not.
// The first holds nothing back and the second holds what is left of a group of
// three; `base64` pads at the end of a stream and `base64url` does not.
console.log(JSON.stringify(new StringDecoder("hex").write(bytes([0x01, 0x02, 0xff]))));
const b64 = new StringDecoder("base64");
console.log(JSON.stringify(b64.write(bytes([0x01]))));
console.log(JSON.stringify(b64.write(bytes([0x02]))));
console.log(JSON.stringify(b64.write(bytes([0x03]))));
const half = new StringDecoder("base64");
console.log(JSON.stringify(half.write(bytes([0x01, 0x02]))));
console.log(JSON.stringify(half.end()));
console.log(JSON.stringify(new StringDecoder("base64url").write(bytes([0xfb, 0xff, 0xfe]))));
const urlhalf = new StringDecoder("base64url");
console.log(JSON.stringify(urlhalf.write(bytes([0x01, 0x02]))));
console.log(JSON.stringify(urlhalf.end()));

// Every label node has, each decoding the same two bytes, which is the
// shortest way to say which encoding each name reached. What `encoding` reads
// back is the canonical name rather than the label that was written.
console.log(JSON.stringify(new StringDecoder("utf8").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("utf-8").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("utf16le").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("utf-16le").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("ucs2").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("ucs-2").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("latin1").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("binary").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("ascii").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("hex").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("base64").write(bytes([0x41, 0x00]))));
console.log(JSON.stringify(new StringDecoder("base64url").write(bytes([0x41, 0x00]))));

// And the same labels written in another case, which node accepts and whose
// answer is one canonical name per encoding rather than what was written.
console.log(new StringDecoder("UTF-8").encoding);
console.log(new StringDecoder("UCS2").encoding);
console.log(new StringDecoder("utf-16LE").encoding);
console.log(new StringDecoder("BINARY").encoding);
console.log(new StringDecoder("Latin1").encoding);
console.log(new StringDecoder("ASCII").encoding);
console.log(new StringDecoder("HEX").encoding);
console.log(new StringDecoder("Base64").encoding);
console.log(new StringDecoder("BASE64URL").encoding);
console.log(new StringDecoder().encoding);

// A name node does not have is refused with node own message rather than
// answered as UTF-8.
try {
  new StringDecoder("shift_jis");
} catch (e) {
  console.log((e as Error).message);
}

// `end(bytes)` is a last write and then the flush, and a decoder is usable
// again afterwards.
const reused = new StringDecoder("utf8");
console.log(JSON.stringify(reused.end(bytes([0x68, 0xc3, 0xa9, 0x6c, 0x6c, 0x6f]))));
console.log(JSON.stringify(reused.write(bytes([0x61, 0x67, 0x61, 0x69, 0x6e]))));
export {};
