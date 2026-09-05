// A buffer and its views, allocated and dropped every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/array_buffer.ts -o /tmp/t
//   /tmp/t 20000 && /tmp/t 40000
//
// `live=` on the last line has to be the same at both sizes. What this catches
// is the one link that is not an ordinary count: a view holds a counted
// reference to its buffer, and the buffer holds a raw pointer back so that it
// can patch what the view cached. The back pointer is not counted, so it is
// not a cycle, and the whole of what keeps it sound is that a view removes
// itself from that list as it dies.
//
// Both directions are here because they fail differently. A view that outlives
// its buffer and does not hold a reference reads freed bytes. A buffer that
// outlives its views and is never told they went keeps a list of pointers to
// released arrays and writes through them on the next resize.

const N = Number(process.argv[2] ?? "20000");

// A view outliving the binding that made the buffer. The buffer is unreachable
// from the program after the first line and has to stay alive anyway.
let checksum = 0;
for (let i = 0; i < N; i++) {
  const view = new Uint8Array(new ArrayBuffer(16));
  view[0] = i;
  checksum = (checksum + (view[0] ?? 0)) % 251;
}
console.log(checksum);

// A buffer outliving its views, which is the direction the raw back pointer
// makes dangerous: every view here is released inside the turn and the buffer
// is resized afterwards, so a list that was never trimmed writes through them.
let resized = 0;
for (let i = 0; i < N; i++) {
  const b = new ArrayBuffer(8, { maxByteLength: 32 });
  {
    const a = new Uint8Array(b);
    const c = new Uint16Array(b, 0, 2);
    a[0] = 1;
    resized = (resized + a.length + c.length) % 251;
  }
  b.resize(32);
  resized = (resized + b.byteLength) % 251;
}
console.log(resized);

// Several views over one buffer at once, released in an order that is not the
// one they were made in, which is what the constant-time removal has to
// survive.
let many = 0;
for (let i = 0; i < N; i++) {
  const b = new ArrayBuffer(32);
  const a = new Uint8Array(b);
  const c = new Uint8Array(b, 8);
  const d = new Uint32Array(b, 16, 2);
  a[0] = i;
  many = (many + a.length + c.length + d.length) % 251;
}
console.log(many);

// `subarray` builds a view of a view, so the buffer ends the turn with two
// references from arrays that are themselves counted.
let subs = 0;
for (let i = 0; i < N; i++) {
  const a = new Uint8Array(16);
  const s = a.subarray(4, 8);
  s[0] = i;
  subs = (subs + s.length + (a[4] ?? 0)) % 251;
}
console.log(subs);

// `.buffer` on an array that owned its payload: the array gives the bytes to a
// buffer it becomes a view of, and answers a second reference to it. Reading
// it twice must not build two.
let adopted = 0;
for (let i = 0; i < N; i++) {
  const a = new Uint8Array(8);
  adopted = (adopted + a.buffer.byteLength + a.buffer.byteLength) % 251;
  // Answered and dropped on the spot rather than bound, which is the case
  // with its own release path.
  a.buffer;
}
console.log(adopted);

// Transfer, which frees the old bytes and allocates the new, with a view still
// holding the detached buffer.
let moved = 0;
for (let i = 0; i < N; i++) {
  const b = new ArrayBuffer(16);
  const a = new Uint8Array(b);
  const next = b.transfer();
  moved = (moved + a.length + next.byteLength) % 251;
}
console.log(moved);

// A `DataView` is a view like any other and is counted as one, so what this
// adds is a second surface reaching the same list: a buffer with both kinds of
// view on it has to have both removed.
let viewed = 0;
for (let i = 0; i < N; i++) {
  const b = new ArrayBuffer(16);
  const dv = new DataView(b);
  const a = new Uint8Array(b, 8);
  dv.setUint32(0, i);
  viewed = (viewed + dv.byteLength + a.length + dv.getUint8(3)) % 251;
}
console.log(viewed);

// One buffer held to the end, so the number is a constant rather than zero.
const kept = new ArrayBuffer(64);
const keptView = new Uint8Array(kept, 8, 8);
console.log(kept.byteLength, keptView.length);
