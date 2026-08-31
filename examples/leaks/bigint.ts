// A `bigint` allocated and dropped every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/bigint.ts -o /tmp/t
//   /tmp/t 20000 && /tmp/t 40000
//
// `live=` on the last line has to be the same at both sizes. Every operator
// here allocates, the value being a heap object with a limb array of its own,
// so an operation whose result nothing takes is two allocations to give back
// and a chain of them is one per link. What this catches is the shape of that
// mistake: an operator wired to a helper the release pass does not know
// answers a value nobody counts.

const N = Number(process.argv[2] ?? "20000");

// The arithmetic, with the result bound and the intermediates not.
let acc = 0n;
for (let i = 0n; i < 40n; i = i + 1n) {
  acc = acc + i * i - i / 2n;
}
console.log(acc);

let total = 0n;
for (let i = 0; i < N; i++) {
  const a = BigInt(i);
  const b = a * 1000000007n + 12345678901234567890n;
  // Answered and dropped on the spot rather than bound, which is the case
  // with its own release path.
  a + b;
  b % 97n;
  total = (total + b % 251n) % 251n;
}
console.log(total);

// The bitwise half, which allocates two working buffers per operation on top
// of the value it answers.
let bits = 0n;
for (let i = 0; i < N; i++) {
  const v = BigInt(i) - 500n;
  bits = (bits + (v & 255n) + (v | 1n) + (v ^ 3n) + ~v) % 251n;
  bits = (bits + (v << 4n) % 251n + (v >> 2n) % 251n) % 251n;
}
console.log(bits);

// The conversions, which allocate a string on one side and a value on the
// other, and the comparison, which allocates neither.
let text = 0;
let seen = 0;
for (let i = 0; i < N; i++) {
  const v = BigInt(i) * 98765432109876543210n;
  text = (text + String(v).length + `${v}`.length) % 251;
  if (v > 0n) seen = (seen + 1) % 251;
  BigInt.asIntN(64, v);
  BigInt.asUintN(32, v);
}
console.log(text, seen);

// Held in an array, which counts its elements through the pair the row in
// `ty::BUILTINS` names.
let held = 0n;
for (let i = 0; i < N; i++) {
  const list: bigint[] = [BigInt(i), BigInt(i) + 1n, BigInt(i) * 2n];
  for (const v of list) held = (held + v) % 251n;
}
console.log(held);

// One value held to the end, so the number is a constant rather than zero.
const kept = 2n ** 64n;
console.log(kept);
