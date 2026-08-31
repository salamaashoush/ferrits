// Node's `Buffer` at the two encodings a program actually round-trips: UTF-8,
// where the decode is the Encoding Standard's forgiving one, and hex, which is
// a table lookup per nibble.
const N = 200000;
const text = "the quick brown fox jumps over the lazy dog";
const start = Date.now();
let n = 0;
for (let i = 0; i < N; i++) {
  const b = Buffer.from(text, "utf8");
  n = (n + b.length + b.toString("utf8").length) & 0xffff;
}
for (let i = 0; i < N; i++) {
  const h = Buffer.from(text).toString("hex");
  n = (n + Buffer.from(h, "hex").length) & 0xffff;
}
console.log("nodebuf:" + (Date.now() - start));
console.log("check:" + n);
