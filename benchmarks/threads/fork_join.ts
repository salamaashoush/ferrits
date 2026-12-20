// A recursive fork-join sum, which is the shape a static split cannot do.
//
// `map.ts` and `map_par.ts` are one flat range divided once. This is the other
// half of what a parallel runtime is for: the halves are decided as the
// program runs, the tree is as deep as the data is large, and what balances it
// is that an idle thread takes work off a busy one's deque.
//
// The tree's shape is the program's rather than the pool's, so the answer is
// the same however many threads run it. That is what makes a floating-point
// fold reproducible here and it is rayon's property too; the answer is not the
// left fold's, summing in a different order being what a parallel reduction
// is.
//
//   FERRITS_PAR_THREADS=1 ./e   # the serial cost of the same tree
import { join } from "ferrits:parallel";

const N = 1 << 22;
const data = new Float64Array(N);
for (let i = 0; i < N; i++) data[i] = i % 97;

function work(x: number): number {
  let y = x;
  for (let k = 0; k < 8; k++) y = Math.sqrt(y + 1.0) * 1.5;
  return y;
}

// Eight thousand elements a leaf, which is where the call stops paying for
// itself: below it the two halves cost more to hand over than to run.
function sum(from: number, to: number): number {
  if (to - from <= 8192) {
    let s = 0;
    for (let i = from; i < to; i++) s += work(data[i]!);
    return s;
  }
  const mid = (from + to) >> 1;
  const [a, b] = join(() => sum(from, mid), () => sum(mid, to));
  return a + b;
}

const start = Date.now();
const total = sum(0, N);
console.log("fork_join_ms:" + (Date.now() - start));
console.log("check:" + Math.round(total * 1000));
