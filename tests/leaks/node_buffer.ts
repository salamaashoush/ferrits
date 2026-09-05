// A `Buffer` allocated and dropped every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/node_buffer.ts -o /tmp/t
//   /tmp/t 20000 && /tmp/t 40000
//
// `live=` on the last line has to be the same at both sizes. A `Buffer` is a
// `Uint8Array` and is counted as one, so what this catches is the members
// rather than the type: every encode builds an array, every decode builds a
// string, and the two that walk a string build a working buffer of code units
// on top of that.

const N = Number(process.argv[2] ?? "20000");
const text = "héllo€😀";

// Every encoding both ways, which is where the intermediate buffers are.
let coded = 0;
for (let i = 0; i < N; i++) {
  coded = (coded + Buffer.from(text, "utf8").length) % 251;
  coded = (coded + Buffer.from(text, "utf16le").length) % 251;
  coded = (coded + Buffer.from(text, "latin1").length) % 251;
  coded = (coded + Buffer.from(text, "base64").length) % 251;
  coded = (coded + Buffer.from("0102", "hex").length) % 251;
  const b = Buffer.from(text);
  coded = (coded + b.toString("hex").length + b.toString("base64").length) % 251;
  coded = (coded + b.toString("latin1").length + b.toString().length) % 251;
  // The decode a string conversion reaches, which is that last one again by
  // another route: node gives `String(buf)` `Buffer.prototype.toString`.
  coded = (coded + String(b).length + `${b}`.length) % 251;
  // Answered and dropped on the spot rather than bound, which is the case
  // with its own release path.
  b.toString("utf16le");
  Buffer.from(text, "ascii");
}
console.log(coded);

// The members that allocate, and the two statics that walk a list.
let made = 0;
for (let i = 0; i < N; i++) {
  const a = Buffer.alloc(8, i);
  const c = Buffer.concat([a, Buffer.from("xy")]);
  made = (made + a.length + c.length) % 251;
  made = (made + Buffer.byteLength(text, "utf8")) % 251;
  made = (made + a.subarray(1, 3).length + a.slice(0, 2).length) % 251;
  const t = Buffer.alloc(4);
  made = (made + a.copy(t, 0, 0, 4) + t.write("ab", 0)) % 251;
  made = (made + (a.equals(t) ? 1 : 0) + a.compare(t)) % 251;
  a.swap16();
}
console.log(made);

// The accessors, one of which answers a counted value.
let read = 0n;
for (let i = 0; i < N; i++) {
  const a = Buffer.alloc(8);
  a.writeUInt32BE(i, 0);
  a.writeBigInt64BE(BigInt(i), 0);
  read = (read + a.readBigInt64BE(0) + BigInt(a.readUInt32BE(4))) % 251n;
  // Answered and dropped on the spot.
  a.readBigUInt64LE(0);
}
console.log(read);

// One held to the end, so the number is a constant rather than zero.
const kept = Buffer.from("kept");
console.log(kept.length, kept.toString());
