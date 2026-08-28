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
