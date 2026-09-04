// What a parallel call still holds once it has returned.
//
//   ./target/release/tsllvm build --stats examples/leaks/parallel.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// Three things here are allocated per turn and none of them belongs to the
// thread that frees it, which is the shape a leak hides in.
//
// A `parMap`'s output array is allocated on the calling thread, written by
// every slice and released by the caller. Its bytes are one allocation and the
// slices write disjoint ranges of it, so nothing about it is counted twice; if
// the reference the lowering takes for it were wrong, this grows by an array a
// turn.
//
// The closure is built at the call and its environment holds whatever the body
// captured. Each slice calls through it and none of them owns it, the calling
// thread holding it for as long as the call runs, so a slice that took a
// reference and did not give it back would show here.
//
// And `parReduce`'s partials are an array the lowering makes and the program
// never sees. It is the one allocation here that no source expression names,
// which is exactly the kind nothing else would notice.
//
// The count is small on purpose. Sixteen elements is under the width at which
// a call is worth splitting, so most turns run on the calling thread and the
// pool's own threads are started once and reused; what is being measured is
// the per-call allocation and not the per-thread one.
import { parMap, parFor, parReduce } from "tsllvm:parallel";

const TURNS = Number(process.argv[2] ?? "500");

const N = 16;
const src = new Float64Array(N);
const out = new Float64Array(N);
for (let i = 0; i < N; i++) src[i] = i + 1;

// A body over arrays declared inside a function, which the closure captures
// rather than reaching as module bindings. Those reads are borrows, so the
// counting pass emits neither a dup nor a drop for them; what would show here
// is the escape test letting one out, which would be a reference nothing gives
// back.
function inFunction(by: number): number {
  const from = new Float64Array(N);
  const into = new Float64Array(N);
  for (let i = 0; i < N; i++) from[i] = i;
  parFor(0, N, (i) => {
    into[i] = from[i]! * by;
  });
  return into[N - 1]!;
}

let sink = 0;
for (let t = 0; t < TURNS; t++) {
  sink += inFunction(t % 3);

  const doubled = parMap(src, (x) => x * 2);
  sink += doubled[N - 1]!;

  parFor(0, N, (i) => {
    out[i] = src[i]! + 1;
  });
  sink += out[0]!;

  sink += parReduce(src, 0, (a, b) => a + b);
}

console.log("sink=" + sink);
