// The same sort with `ferrits:parallel`, which is rayon's `par_sort` under this
// project's own name.
//
// A merge sort whose two halves are a `join`, so the tree is the program's and
// the answer is the sequential sort's exactly, whatever the pool's width. The
// merge is the only code the sequential one does not have.
import { parSort } from "ferrits:parallel";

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
parSort(a);
const ms = Date.now() - start;
let check = 0;
for (let i = 0; i < N; i += 1024) check += a[i]!;
console.log("parallel_sort_ms:" + ms);
console.log("check:" + Math.round(check));
