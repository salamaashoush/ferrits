// A loop reading `a[i & mask]` asks once whether the array is longer than the
// mask and, where it is, runs a copy with every test of that index answered.
// Each read here must still answer what node answers: in range, past the end
// of a shorter array, from an empty one, and from one not yet made.

console.log("early", early(0));

const ring: number[] = [];
for (let i = 0; i < 8; i++) ring.push(i * 3);
const short: number[] = [1, 2, 3];

let a = 0;
let b = 0;
for (let i = 0; i < 20; i++) {
  a += ring[i & 7] ?? -1;
  b += short[i & 7] ?? -100;
}
console.log("sums", a, b);

function hash(xs: number[], n: number): number {
  let h = 0;
  for (let i = 0; i < n; i++) h = (h * 31 + (xs[i & 3] ?? 7)) | 0;
  return h;
}
console.log("hash", hash([5, 6, 7, 8], 50), hash([5, 6], 50), hash([], 3));

function bytes(view: Uint8Array, n: number): number {
  let s = 0;
  for (let i = 0; i < n; i++) s += view[i & 15] ?? 1000;
  return s;
}
const full = new Uint8Array(16).map((_, i) => i);
console.log("bytes", bytes(full, 100), bytes(new Uint8Array(4), 100));

function grows(xs: number[], n: number): number {
  let s = 0;
  for (let i = 0; i < n; i++) {
    s += xs[i & 7] ?? 0;
    if (i === 5) xs.push(9, 9, 9, 9, 9, 9);
  }
  return s;
}
console.log("grows", grows([1, 2, 3], 16));

const late: number[] = [4, 5];
function early(n: number): number {
  let s = 0;
  for (let i = 0; i < n; i++) s += late[i & 1] ?? 0;
  return s;
}
console.log("late", early(6));
