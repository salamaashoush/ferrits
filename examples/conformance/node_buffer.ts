// Node's `Buffer`, which is a `Uint8Array` and a surface of its own.
//
// A width rather than a type: the payload, the counting, the element
// operations and every member that moves bytes are a byte array's, and what
// differs is which prototypes a lookup walks and what `console.log` writes.
// The chain is `Buffer.prototype`, then `Uint8Array.prototype`, then the
// shared `%TypedArray%.prototype`, which is the one the specification has.
//
// The encodings are most of it, and no two of node's seven are the same
// operation. `latin1` is a byte per code unit and `ascii` is the same on the
// way in and masks the high bit on the way out. `hex` stops at the first pair
// that is not hex where `Uint8Array.fromHex` throws. `base64` skips anything
// outside the alphabet rather than refusing it, and `base64url` is written
// without padding where the ES2026 method pads unless asked not to.
//
// The `read`/`write` pairs are a `DataView`'s accessors under older names, so
// they are the same helpers: the offset is unaligned either way and the byte
// order is in the name here instead of in a flag.

import { Buffer as ImportedBuffer } from "node:buffer";

const text = "héllo€😀";

function roundTrip(enc: "utf8" | "utf16le" | "latin1" | "ascii" | "base64" | "hex"): void {
  const b = Buffer.from(text, enc);
  console.log(enc.padEnd(8), b.length, b.toString("hex"), JSON.stringify(b.toString(enc)));
}
roundTrip("utf8");
roundTrip("utf16le");
roundTrip("latin1");
roundTrip("ascii");
roundTrip("base64");
roundTrip("hex");
console.log(
  "lengths ",
  Buffer.byteLength(text, "utf8"),
  Buffer.byteLength(text, "utf16le"),
  Buffer.byteLength(text, "latin1"),
  Buffer.byteLength(text, "hex"),
);

// The same bytes read every way, which is where the decodes differ rather
// than the encodes: `ascii` masks and `latin1` does not, and an invalid UTF-8
// sequence is replaced rather than refused.
const raw = Buffer.from("ff4180c3a9", "hex");
function decode(
  enc: "utf8" | "latin1" | "ascii" | "utf16le" | "base64" | "base64url" | "hex",
): void {
  console.log("decode  ", enc.padEnd(10), JSON.stringify(raw.toString(enc)));
}
decode("utf8");
decode("latin1");
decode("ascii");
decode("utf16le");
decode("base64");
decode("base64url");
decode("hex");
console.log("range   ", JSON.stringify(raw.toString("hex", 1, 3)));

console.log("alloc   ", Buffer.alloc(3).toString("hex"), Buffer.alloc(2, 7).toString("hex"));
console.log("unsafe  ", Buffer.allocUnsafe(2).length);
console.log("concat  ", Buffer.concat([Buffer.from("ab"), Buffer.from("cd")]).toString());
console.log("cut     ", Buffer.concat([Buffer.from("ab"), Buffer.from("cd")], 3).toString());
console.log("isEnc   ", Buffer.isEncoding("UTF-8"), Buffer.isEncoding("ucs2"), Buffer.isEncoding("nope"));
console.log("isBuffer", Buffer.isBuffer(Buffer.alloc(1)), Buffer.isBuffer(new Uint8Array(1)));

console.log("equals  ", Buffer.from("ab").equals(Buffer.from("ab")), Buffer.from("ab").equals(Buffer.from("ac")));
console.log("compare ", Buffer.from("ab").compare(Buffer.from("ac")), Buffer.from("ac").compare(Buffer.from("ab")));
console.log("compare ", Buffer.from("ab").compare(Buffer.from("ab")), Buffer.compare(Buffer.from("a"), Buffer.from("ab")));

const target = Buffer.alloc(6);
console.log("copy    ", Buffer.from("abcd").copy(target, 1, 1, 3), target.toString("hex"));
const written = Buffer.alloc(6);
console.log("write   ", written.write("hé", 1), written.toString("hex"));

// The accessors, which are unaligned and name their byte order.
const acc = Buffer.alloc(8);
console.log("wrote   ", acc.writeUInt32BE(0x01020304, 0), acc.toString("hex"));
console.log("read    ", acc.readUInt32BE(0), acc.readUInt32LE(0), acc.readInt8(0), acc.readUInt8(0));
acc.writeInt16LE(-2, 4);
console.log("int16   ", acc.toString("hex"), acc.readInt16LE(4), acc.readUInt16LE(4));
const fl = Buffer.alloc(8);
fl.writeDoubleLE(0.1, 0);
console.log("double  ", fl.readDoubleLE(0), fl.toString("hex"));
const big = Buffer.alloc(8);
big.writeBigInt64BE(-2n, 0);
console.log("bigint  ", big.readBigInt64BE(0), big.readBigUInt64BE(0), big.toString("hex"));

console.log("swap    ", Buffer.from("01020304", "hex").swap16().toString("hex"));
console.log("swap    ", Buffer.from("01020304", "hex").swap32().toString("hex"));

// What it inherits. `subarray`, `slice`, `fill`, `indexOf` and the callback
// methods are all a typed array's and need nothing of their own here.
const shared = Buffer.from("hello");
console.log("shared  ", shared.length, shared[0], shared.indexOf(108), shared.includes(111));
console.log("shared  ", shared.subarray(1, 3).toString(), shared.slice(0, 2).toString());
console.log("shared  ", [...shared].length, shared.at(-1), Buffer.alloc(3).fill(9).toString("hex"));

// A `Buffer` is a `Uint8Array`, and nothing goes the other way.
const asBytes: Uint8Array = Buffer.from("ab");
console.log("widened ", asBytes.length, asBytes[0]);

// The import binds the same surface the bare global does.
console.log("imported", ImportedBuffer.from("hi").toString());

// `<Buffer 01 02>`, which is not what a `Uint8Array` writes.
console.log(Buffer.from("ab"), Buffer.alloc(3));
console.log(new Uint8Array(2));

// `toString` over a range, which node clamps rather than counting a negative
// from the end the way `slice` does. This used to slice the range out first
// and so answered the last three bytes for `-3`.
const ranged = Buffer.from("héllo wörld", "utf8");
console.log(ranged.toString("utf8", -3), ranged.toString("utf8", 1, 4));
console.log(ranged.toString("hex", 0, 3), ranged.toString("base64", 0, 4));
console.log(JSON.stringify(ranged.toString("utf8", 4, 2)), ranged.toString("hex", 100));
console.log(ranged.toString("latin1", 0, 3), ranged.toString("utf16le", 0, 4));

// A sequence that is not valid UTF-8 takes the forgiving decode, and a byte
// order mark is kept where `TextDecoder` would strip one. The fast path above
// them answers only for bytes that are already valid.
const invalid = Buffer.alloc(6);
invalid[0] = 0xff;
invalid[1] = 0x61;
invalid[2] = 0xc3;
invalid[3] = 0x28;
invalid[4] = 0xe2;
invalid[5] = 0x82;
console.log(JSON.stringify(invalid.toString("utf8")), invalid.toString("utf8").length);
const marked = Buffer.alloc(5);
marked[0] = 0xef;
marked[1] = 0xbb;
marked[2] = 0xbf;
marked[3] = 0x68;
marked[4] = 0x69;
console.log(JSON.stringify(marked.toString("utf8")), marked.toString("utf8").length);

// `Buffer.from`'s four sources, which are four argument lists rather than one.
// A list of numbers takes each modulo 256, another view converts each element
// the way a store at this width converts, and an `ArrayBuffer` is the one that
// shares rather than copies: node answers a view over the buffer it was handed.
console.log(Buffer.from([1, 2, 300, -1]));
console.log(Buffer.from(new Uint16Array([256, 257])), Buffer.from(new Int8Array([-1, 2])));
const backing = new ArrayBuffer(4);
const through = new Uint8Array(backing);
through[0] = 9;
const over = Buffer.from(backing);
console.log(over, over.buffer === backing);
through[1] = 7;
console.log(over, Buffer.from(backing, 1, 2));
// A view is copied, so writing through the copy leaves the original alone.
const original = Buffer.from("hi");
const copied = Buffer.from(original);
copied[0] = 65;
console.log(original.toString(), copied.toString());
console.log(Buffer.from("aGk=", "base64").toString(), Buffer.from("6869", "hex").toString());
// A `Buffer`'s string form is its bytes decoded rather than listed, which is
// `Buffer.prototype.toString` and not the one it inherited from `Uint8Array`.
console.log("string  ", JSON.stringify(String(Buffer.from("late\n"))));
console.log("template", JSON.stringify(`${Buffer.from("hi")}`));
console.log("invalid ", JSON.stringify(String(Buffer.from([0xff, 0xfe]))));
console.log("empty   ", JSON.stringify(String(Buffer.alloc(0))));
