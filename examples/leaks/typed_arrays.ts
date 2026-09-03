// A typed array allocated and dropped every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/typed_arrays.ts -o /tmp/t
//   /tmp/t 50000 && /tmp/t 100000
//
// `live=` on the last line has to be the same at both sizes. A typed array is
// counted through the same pair as any other array, and its payload is a plain
// buffer rather than a run of counted slots, so the release walks nothing and
// frees the two allocations. What this catches is the shape of that mistake:
// a new heap kind that `rc::runtime_counts` does not name is dropped by
// nobody, and the leak is invisible in the output.
//
// The last line also holds one array live to the end, so the number is a
// constant rather than zero.

function build(n: number, seed: number): Uint8Array {
  const b = new Uint8Array(n);
  for (let i = 0; i < b.length; i++) b[i] = seed + i;
  return b;
}

function total(b: Uint8Array): number {
  let t = 0;
  for (let i = 0; i < b.length; i++) t += b[i] ?? 0;
  return t;
}

let kept = new Uint8Array(1);
let checksum = 0;

const N = Number(process.argv[2] ?? "50000");
for (let i = 0; i < N; i++) {
  // Allocated, read, and dropped at the end of the turn.
  checksum = (checksum + total(build(8, i))) % 251;
  // Overwriting a binding that already holds one: the old array has to be
  // released before the new one takes the slot.
  kept = build(4, i);
}

console.log(checksum, kept.length, total(kept) > 0);

// The methods allocate too: `slice` builds a new array every turn and `fill`
// answers the one it was given, so the count it takes has to come back.
let bytes = 0;
for (let i = 0; i < N; i++) {
  const t = new Uint8Array(8).fill(i);
  bytes += t.slice(2, 6).length + (t.includes(i) ? 1 : 0);
}
console.log(bytes);

// A result nobody wanted. `b.fill(0);` as a statement answers the array it was
// given with a reference taken, and `b.slice(0, 2);` builds one, and both used
// to leak: everything above binds what it calls, so nothing here caught it.
// A call that can unwind is a terminator with a destination and lands in a
// local the release pass watches; one that cannot stayed an rvalue evaluated in
// place, with nowhere for the reference to go.
let discarded = 0;
for (let i = 0; i < N; i++) {
  const t = new Uint8Array(8);
  t.fill(i);
  t.slice(2, 6);
  discarded = (discarded + (t[0] ?? 0)) % 251;
}
console.log(discarded);

// `at` is the one method that allocates something other than an array: it
// answers `number | undefined`, and a `number` with an `undefined` beside it
// has no spare bit pattern, so the value goes in a box on the heap. A box that
// nothing releases is invisible in the output and shows up only here.
let boxed = 0;
for (let i = 0; i < N; i++) {
  const t = new Uint8Array(4).fill(i);
  // The hit and the miss are different branches, and only one of them
  // allocates. Both have to leave nothing behind.
  boxed = (boxed + (t.at(1) ?? 0) + (t.at(9) ?? 0)) % 251;
  // Bound to a name rather than consumed in place, so the release is the
  // binding going out of scope rather than the temporary dying at the call.
  const held = t.at(-1);
  if (held !== undefined) boxed = (boxed + held) % 251;
}
console.log(boxed);

// Iterating and spreading: the first allocates nothing per turn and the second
// allocates one array, both of which have to come back.
let iterated = 0;
for (let i = 0; i < N; i++) {
  const t = new Uint8Array(4).fill(i);
  for (const v of t) iterated = (iterated + v) % 251;
  iterated = (iterated + [...t].length) % 251;
}
console.log(iterated);

// The same again at a width that is not a byte, which is where the arithmetic
// changes rather than the counting. `slice` allocates `elem_size` bytes an
// element and used to allocate one, so a leak here is a payload the release
// hands back at the wrong size rather than a reference nobody took.
let wide = 0;
for (let i = 0; i < N; i++) {
  const t = new Int32Array(8).fill(i);
  wide = (wide + t.slice(2, 6).length + (t.includes(i) ? 1 : 0)) % 251;
  for (const v of t) wide = (wide + v) % 251;
}
console.log(wide);

// A float width, which is the one that boxes. Its elements read back as
// doubles rather than integers, so `at` puts a double in a box, spreading
// builds an array of them, and both are allocations nothing else here makes.
let floats = 0;
for (let i = 0; i < N; i++) {
  const t = new Float64Array(4).fill(i + 0.5);
  floats = (floats + (t.at(1) ?? 0) + (t.at(9) ?? 0)) % 251;
  floats = (floats + [...t].length) % 251;
  const held = t.at(-1);
  if (held !== undefined) floats = (floats + held) % 251;
}
console.log(floats);

// The rest of the surface, every member of which allocates. `map` and `filter`
// build an array, the copying pair builds one, `with` builds one and `join`
// builds a string, and a callback method allocates a closure per turn on top
// of that. `filter` is the one to watch: it fills an array of the receiver's
// length and cuts it back, so what it hands over is longer than what it holds.
let methods = 0;
for (let i = 0; i < N; i++) {
  const t = new Int32Array(8).fill(i);
  methods = (methods + t.map((v) => v + 1).length) % 251;
  methods = (methods + t.filter((v) => v > 0).length) % 251;
  methods = (methods + t.toSorted().length + t.toReversed().length) % 251;
  methods = (methods + t.with(0, 1).length + t.join(",").length) % 251;
  methods = (methods + t.reduce((acc, v) => acc + v, 0)) % 251;
  // Answered and dropped on the spot rather than bound, which is the case
  // that has its own release path.
  t.toSorted();
  t.map((v) => v);
  methods = (methods + (t.find((v) => v > 0) ?? 0)) % 251;
}
console.log(methods);

// The base64 and hex pairs, which allocate on both sides: the two that write
// build a string and the two that read build an array, and the decodes
// allocate before they know how much they will keep, so what is handed back is
// shorter than what was reserved.
let coded = 0;
for (let i = 0; i < N; i++) {
  const t = new Uint8Array(6).fill(i);
  const hex = t.toHex();
  const b64 = t.toBase64();
  coded = (coded + hex.length + b64.length) % 251;
  coded = (coded + Uint8Array.fromHex(hex).length) % 251;
  coded = (coded + Uint8Array.fromBase64(b64).length) % 251;
  // Answered and dropped on the spot rather than bound.
  t.toBase64({ omitPadding: true });
  Uint8Array.fromHex(hex);
}
console.log(coded);

// The `BigInt64Array` pair, where the element is a counted value and the
// payload is not. Every read builds a `bigint` and every write consumes one,
// so a loop over one allocates per element where every other width allocates
// nothing, and the payload still has to release nothing: it is eight bytes an
// element and not eight bytes of pointer.
let wide64 = 0n;
for (let i = 0; i < N; i++) {
  const t = new BigInt64Array(4);
  t[0] = BigInt(i);
  t[1] = -1n;
  for (const v of t) wide64 = (wide64 + v) % 251n;
  wide64 = (wide64 + BigInt(t.indexOf(-1n)) + BigInt(t.join(",").length)) % 251n;
  // The string form, which is that join through a helper of its own.
  wide64 = (wide64 + BigInt(String(t).length)) % 251n;
  wide64 = (wide64 + t.map((v) => v + 1n)[0]!) % 251n;
  // Answered and dropped on the spot rather than bound.
  t.toSorted();
  t.at(0);
  t.with(0, 3n);
}
console.log(wide64);
