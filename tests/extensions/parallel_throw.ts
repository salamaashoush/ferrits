// A body that throws, which until now was a compile error naming the helper
// that could raise.
//
// An exception raised on a pool thread has no handler above it: it would walk
// out of the thread rather than out of the call. So every kernel and every
// thunk calls the body under a landing pad, the error stops on the thread that
// raised it, and the thread that started the call raises it again once every
// slice is in. It crosses as a move and needs no count either thread can
// touch: one thread made it, nobody else touches it, and the wait at the end
// of the call is a happens-before.
//
// Which error a call raises is the program's rather than the schedule's, and
// that is what pairs with a reference at all. A slice walks its own range
// upwards and the slices divide the range in order, so the lowest slice
// holding an error holds the element a serial loop would have stopped at.
// `join` raises its left half's and a `scope` its earliest task's, both for
// the same reason.
import {
  configure,
  parMap,
  parFor,
  parReduce,
  parFilter,
  join,
  scope,
} from "ferrits:parallel";

configure({ threads: 3, name: "throwing" });

const N = 8192;

const src = new Float64Array(N);
for (let i = 0; i < N; i++) src[i] = i;

function why(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

// The case the refusal made uncompilable, and the reason any of this exists.
// `!` on an element is `ts_null_assert`, which can throw, and a body that
// could throw was refused whole however ordinary it was.
const names: string[] = [];
for (let k = 0; k < 4; k++) names.push("name" + k + "!");
const lens = new Float64Array(N);
parFor(0, N, (i) => {
  lens[i] = names[i % 4]!.length;
});
console.log("lens " + lens[0] + " " + lens[N - 1]);

// Three indices raise and the call raises the lowest of them, which is the one
// a serial loop would have stopped at. Nothing reads `out` afterwards: the
// slices wrote whatever they reached before they stopped, and what the call
// answers is the throw.
const out = new Float64Array(N);
try {
  parFor(0, N, (i) => {
    if (i === 6000 || i === 4097 || i === 900) throw new Error("at " + i);
    out[i] = i * 2;
  });
  console.log("for did not throw");
} catch (e) {
  console.log("for " + why(e));
}

// A map, whose output array the lowering allocated and nothing now reads.
try {
  parMap(src, (x) => {
    if (x === 5000) throw new Error("map at " + x);
    return x * 2;
  });
  console.log("map did not throw");
} catch (e) {
  console.log("map " + why(e));
}

// A fold, whose partials are an array the program never sees.
try {
  parReduce(src, 0, (a, b) => {
    if (b === 33) throw new Error("reduce at " + b);
    return a + b;
  });
  console.log("reduce did not throw");
} catch (e) {
  console.log("reduce " + why(e));
}

// A filter, whose predicate the counting pass runs first: the second pass
// never starts, because the call the first one belongs to has already thrown.
try {
  parFilter(src, (x) => {
    if (x === 77) throw new Error("filter at " + x);
    return x % 2 === 0;
  });
  console.log("filter did not throw");
} catch (e) {
  console.log("filter " + why(e));
}

// Both halves of a `join` throw and the left one's is raised, which is what
// running them in order would have done. A half that threw does not stop the
// other: by the time this thread knows, a thief may already be running it, and
// the task lives on the frame's stack so returning early is not an option.
try {
  const [a, b] = join(
    () => {
      if (src[1]! < 5) throw new Error("left at " + src[1]);
      return 1;
    },
    () => {
      if (src[2]! < 5) throw new Error("right at " + src[2]);
      return 2;
    },
  );
  console.log("join " + a + " " + b);
} catch (e) {
  console.log("join " + why(e));
}

// Only the right half, which is the one that may have been stolen: its error
// comes back through the task rather than off this thread.
try {
  const [a, b] = join(
    () => src[3]!,
    () => {
      if (src[4]! < 5) throw new Error("right at " + src[4]);
      return 2;
    },
  );
  console.log("join " + a + " " + b);
} catch (e) {
  console.log("join " + why(e));
}

// And out of a leaf of a recursive `join`, which is the shape the fork-join
// half exists for: the error is raised at every level on its way up, and the
// tree is the program's so the answer does not follow the pool's width.
function total(from: number, to: number): number {
  if (to - from <= 64) {
    let s = 0;
    for (let i = from; i < to; i++) {
      if (src[i]! === 2222) throw new Error("leaf at " + i);
      s += src[i]!;
    }
    return s;
  }
  const mid = (from + to) >> 1;
  const [a, b] = join(() => total(from, mid), () => total(mid, to));
  return a + b;
}
try {
  console.log("nested " + total(0, N));
} catch (e) {
  console.log("nested " + why(e));
}

// A scope, where two tasks throw and the earliest-spawned one wins. Every task
// runs: leaving the scope waits for all of them whichever way it leaves.
const slots = new Float64Array(8);
try {
  scope((s) => {
    for (let k = 0; k < 8; k++) {
      s.spawn(() => {
        if (k === 5 || k === 2) throw new Error("task " + k);
        slots[k] = k + 1;
      });
    }
  });
  console.log("scope did not throw");
} catch (e) {
  console.log("scope " + why(e));
}
console.log("slots " + slots.join(","));

// The scope's own body throwing, which is the other way out of one. The close
// is on the way out and an exception takes a different way, so what waits for
// the tasks is the scope's release: a task holds a pointer into the frame that
// spawned it, and returning while one is still running is a use after free
// rather than a wrong answer.
const marks = new Float64Array(4);
try {
  scope((s) => {
    for (let k = 0; k < 4; k++) {
      s.spawn(() => {
        marks[k] = k + 1;
      });
    }
    throw new Error("scope body");
  });
  console.log("body did not throw");
} catch (e) {
  console.log("body " + why(e));
}
console.log("marks " + marks.join(","));

// A `finally` around a parallel call, which runs on the way past exactly as it
// does for any other throw.
let ran = "no";
try {
  parFor(0, N, (i) => {
    if (i === 4321) throw new Error("finally at " + i);
    out[i] = i;
  });
} catch (e) {
  console.log("finally " + why(e));
} finally {
  ran = "yes";
}
console.log("ran " + ran);
