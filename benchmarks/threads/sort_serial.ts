// A sort on one thread, which is what the parallel one has to beat.
//
// The same eight million doubles as `sort.ts` and the same generator, so the
// checksum below is one number both have to answer: it samples every 1024th
// element, which depends on the order rather than on the multiset.
const N = 8_000_000;
const a = new Float64Array(N);
// A thirty-two bit xorshift rather than a multiplying generator: every step is
// a bitwise operation, which is exact in both of this compiler's
// representation modes and in an engine. A multiply here would land on the
// documented 2^53 divergence and the columns would not agree.
let x = 123456789;
for (let i = 0; i < N; i++) {
  x ^= x << 13;
  x >>>= 0;
  x ^= x >>> 17;
  x ^= x << 5;
  x >>>= 0;
  a[i] = x;
}
const start = Date.now();
a.sort();
const ms = Date.now() - start;
let check = 0;
for (let i = 0; i < N; i += 1024) check += a[i]!;
console.log("serial_sort_ms:" + ms);
console.log("check:" + Math.round(check));
