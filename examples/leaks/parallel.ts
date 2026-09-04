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
import {
  parMap,
  parFor,
  parReduce,
  parSum,
  parMin,
  parMax,
  parCount,
  parAny,
  parAll,
  parFindIndex,
  parFilter,
  parSort,
  join,
  scope,
} from "tsllvm:parallel";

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

// A `join` and a `scope`, whose closures the runtime holds rather than the
// caller's frame. `join`'s two live on the stack of the call and cannot
// outlive it; a `spawn`'s does outlive the call, so the scope takes a
// reference of its own and gives it back when the task is done. Getting that
// wrong is a use after free rather than a leak, and getting the *other* half
// wrong is this: a reference taken and never released, one closure a turn.
function forked(): number {
  const [a, b] = join(
    () => {
      out[0] = 1;
      return 2;
    },
    () => {
      out[1] = 3;
      return 4;
    },
  );
  let n = 0;
  scope((s) => {
    for (let k = 0; k < 4; k++) {
      s.spawn(() => {
        out[k + 2] = k;
      });
    }
  });
  for (let k = 0; k < 4; k++) n += out[k + 2]!;
  return a + b + n;
}

// An error raised on a pool thread and released on the one that started the
// call, which is the only value here that crosses a thread boundary and is not
// a number. Nothing counts it: the thread that made it hands the pointer over
// and lets its own local die, so a move that forgot to hand one over grows by
// an `Error` and its message a turn.
//
// Four ways one comes back, because they are four different holders. A slice's
// goes through the job, and `WIDE` is over `TS_PAR_MIN` so that the call
// really does split and the error really does cross. A `join`'s left half is
// raised off this thread and its right half through a task a thief may have
// run. A scope's comes off the task list, and a scope whose *body* threw never
// reaches the close at all: what waits for its tasks and frees them is the
// scope's release, on the way past.
const WIDE = 8192;
const wide = new Float64Array(WIDE);

function threw(): number {
  let n = 0;
  try {
    parFor(0, WIDE, (i) => {
      if (i === 9) throw new Error("slice " + i);
      wide[i] = i;
    });
  } catch (e) {
    n += e instanceof Error ? e.message.length : 0;
  }
  try {
    const [a, b] = join(
      () => {
        if (out[0]! >= 0) throw new Error("left half");
        return 1;
      },
      () => {
        if (out[1]! >= 0) throw new Error("right half");
        return 2;
      },
    );
    n += a + b;
  } catch (e) {
    n += e instanceof Error ? e.message.length : 0;
  }
  try {
    scope((s) => {
      for (let k = 0; k < 4; k++) {
        s.spawn(() => {
          if (k === 1) throw new Error("task " + k);
          out[k] = k;
        });
      }
    });
  } catch (e) {
    n += e instanceof Error ? e.message.length : 0;
  }
  try {
    scope((s) => {
      s.spawn(() => {
        out[0] = 1;
      });
      throw new Error("scope body");
    });
  } catch (e) {
    n += e instanceof Error ? e.message.length : 0;
  }
  return n;
}

// Built rather than written out: a literal lives in read-only memory with a
// count of zero and is never counted at all, so one would prove nothing.
const words: string[] = [];
for (let k = 0; k < 2; k++) words.push("w" + k + "-built");

let sink = 0;
for (let t = 0; t < TURNS; t++) {
  sink += inFunction(t % 3);
  sink += forked();
  sink += threw();

  // The folds and the filter, whose partials and output array the lowering
  // allocates and the program never sees. `parFilter` allocates three: the
  // counts, the offsets it turns them into, and the array it writes.
  sink += parSum(src) + parMin(src) + parMax(src);
  sink += parCount(src, (x) => x > 8);
  sink += parAny(src, (x) => x > 8) ? 1 : 0;
  sink += parAll(src, (x) => x > 0) ? 1 : 0;
  sink += parFindIndex(src, (x) => x > 8);
  sink += parFilter(src, (x) => x % 2 === 0).length;

  // A counted binding handed to the threads. Sharing is one way, so the first
  // turn does the store and every turn after it is a load and a branch; what
  // would show here is a reference the shared path takes and does not give
  // back, which is the half of the encoding that had never run.
  parFor(0, N, (i) => {
    out[i] = (words[i % 2] ?? "").length;
  });
  sink += out[1]!;

  const doubled = parMap(src, (x) => x * 2);
  sink += doubled[N - 1]!;

  // The same over counted elements, whose kernel reads and writes pointers.
  // Three references a turn: the array handed to the threads, the element the
  // body is given, and the string it makes and the calling thread releases. A
  // body that answers its own input is the fourth, which takes a reference to
  // a shared value and gives it back on another thread.
  sink += parMap(words, (w) => w + "!").length;
  // A sort, whose two scratch buffers are allocations the program never sees,
  // and a call whose minimum keeps it on this thread.
  sink += parSort(src)[0]!;
  sink += parReduce(src, 0, (a, b) => a + b, { minLen: 1000000 });
  sink += parMap(words, (w) => w)[0]!.length;

  parFor(0, N, (i) => {
    out[i] = src[i]! + 1;
  });
  sink += out[0]!;

  sink += parReduce(src, 0, (a, b) => a + b);
}

console.log("sink=" + sink);
