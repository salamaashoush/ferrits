// A `Buffer` held as `unknown` and read back at a union naming both `Buffer`
// and `Uint8Array`: it is the same object and still a `Buffer`, which is what
// a stream's `write` sees of a chunk handed through a slot of `unknown`.
const marker = Buffer.alloc(0);
const u: unknown = marker;
function back(x: unknown): Buffer | string | Uint8Array {
  return x as Buffer | string | Uint8Array;
}
const b = back(u);
console.log(b === marker, b instanceof Buffer, u instanceof Buffer, Buffer.isBuffer(u));

function sniff(x: Buffer | string | Uint8Array): string {
  if (typeof x === "string") return "string";
  if (x instanceof Buffer) return "buffer";
  return "uint8array";
}
console.log(sniff(back(u)), sniff(new Uint8Array(2)), sniff(back(new Uint8Array(1))), sniff(back("s")));

const u8: unknown = new Uint8Array(1);
const s: unknown = "x";
console.log(Buffer.isBuffer(u8), Buffer.isBuffer(s), Buffer.isBuffer(u));
