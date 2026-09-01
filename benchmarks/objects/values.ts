// The same walk as `millions.ts` and `scattered.ts`, over a layout with no
// pointers and no headers: one array per field, written by hand.
//
// This is what an array of values would lay out on its own, and it is here as
// the number that decides whether that feature is worth building: sixteen
// bytes an entity rather than thirty-two, one contiguous run rather than five
// million allocations, and no dereference between one entity and the next.
const N = 5000000;
const xs = new Float64Array(N);
const ys = new Float64Array(N);
for (let i = 0; i < N; i++) {
  xs[i] = i;
  ys[i] = i + 1;
}

const start = Date.now();
let s = 0;
for (let pass = 0; pass < 4; pass++) {
  for (let i = 0; i < N; i++) { s += xs[i]! + ys[i]!; }
}
console.log("values:" + (Date.now() - start));
console.log("check:" + s);
