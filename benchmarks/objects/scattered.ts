// The same five million particles as `millions.ts`, walked in an order that is
// not the order they were allocated in.
//
// That is the difference between the best case for an array of pointers and
// the case an entity array is actually in: after a few frames of making and
// dropping entities, index order and address order have nothing to do with
// each other, and every element is a cache miss the prefetcher cannot see
// coming. `values.ts` is the same walk over a layout that has no pointers in
// it at all, and is the same speed whatever the order.
class Particle {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}

const N = 5000000;
const ps: Particle[] = [];
for (let i = 0; i < N; i++) ps.push(new Particle(i, i + 1));

// A fixed permutation, so every engine walks the same order and the checksum
// is the one `millions.ts` prints.
let seed = 12345;
for (let i = N - 1; i > 0; i--) {
  seed = (seed * 1103515245 + 12345) % 2147483648;
  const j = seed % (i + 1);
  const t = ps[i]!;
  ps[i] = ps[j]!;
  ps[j] = t;
}

const start = Date.now();
let s = 0;
for (let pass = 0; pass < 4; pass++) {
  for (let i = 0; i < N; i++) { const p = ps[i]!; s += p.x + p.y; }
}
console.log("scattered:" + (Date.now() - start));
console.log("check:" + s);
