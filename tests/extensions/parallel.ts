// `ferrits:parallel`, whose three primitives answer what the serial loop
// answers and get there on every core.
//
// This is a construct JavaScript does not have, so it is paired with
// `parallel.reference.ts`: the same program with the loops written out, run
// under node, and `just conformance` requires the exit status and the output to agree.
// That is what pins the semantics against a real engine rather than against a
// golden file this repository wrote for itself.
//
// Two of the three deserve their spelling explained.
//
// `parReduce` is rayon's `reduce` and not JavaScript's. The slices are folded
// independently and their partials folded afterwards, so the combining step
// has to be associative and `init` has to be its identity. `Array.reduce`
// promises neither and promises an order besides, which is why this has a
// different name rather than the same one with a footnote.
//
// `parFor` hands the body an index rather than an element, which is the only
// one of the three that needs no array at all: what it writes into is whatever
// it reached, and here that is two views over the same allocation.
import {
  configure,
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
  width,
} from "ferrits:parallel";

// The pool's shape, settled before it starts. Three threads rather than this
// machine's count, so the output does not depend on what it is run on, and a
// name a profile can show. A `configure` after the first parallel call is too
// late and does nothing: the threads read all three when they are created.
configure({ threads: 3, name: "example" });

const N = 4096;

const src = new Float64Array(N);
for (let i = 0; i < N; i++) src[i] = i + 1;

// A map, whose output is a new array of the same width. The body is compiled
// into a thread entry point, so `Math.sqrt` here is the same instruction it is
// in a loop written out.
const roots = parMap(src, (x) => Math.sqrt(x) * 2);
console.log("map " + Math.round(roots[0]! * 1000) + " " + Math.round(roots[N - 1]! * 1000));

// The same over an `Int32Array`, whose elements are narrower than a double and
// which the result type follows: a member has one signature and there are
// thirteen widths, so which one this is, is a rule over the argument.
const counts = new Int32Array(N);
for (let i = 0; i < N; i++) counts[i] = i;
const tripled = parMap(counts, (x) => x * 3);
console.log("int " + tripled[0] + " " + tripled[N - 1] + " " + tripled.length);

// A loop over a range, writing an element per index. Every slice writes its
// own elements and no two write the same one, which is what makes this need no
// lock and no atomic.
const out = new Float64Array(N);
parFor(0, N, (i) => {
  out[i] = src[i]! * src[i]!;
});
console.log("for " + out[0] + " " + out[N - 1]);

// A fold. Both of these are associative with the identity written beside them,
// which is the contract; `+` with 0 and `max` with -Infinity.
const whole = parReduce(src, 0, (a, b) => a + b);
const most = parReduce(src, -Infinity, (a, b) => (a > b ? a : b));
console.log("sum " + whole + " max " + most);

// A range that is empty, and one of a single element: the first runs no slice
// at all and the second runs one.
parFor(3, 3, (i) => {
  out[i] = -1;
});
parFor(0, 1, (i) => {
  out[i] = -2;
});
console.log("edges " + out[3] + " " + out[0]);

// A map small enough that the pool is not worth waking, which runs on the
// calling thread and has to answer the same thing.
const few = new Float64Array(3);
few[0] = 1;
few[1] = 2;
few[2] = 3;
console.log("few " + parMap(few, (x) => x * 10).join(","));

// A body inside a function, over arrays declared inside it. These are
// captures rather than module bindings, so the closure's environment holds
// them and the body reads them out of it. That read used to take a reference,
// which several slices ran at once on one header, and `--tsan` is what
// reported it; the environment is borrowed now, the closure being alive for as
// long as the call runs.
function scaled(by: number): number {
  const local = new Float64Array(N);
  const into = new Float64Array(N);
  for (let i = 0; i < N; i++) local[i] = i;
  parFor(0, N, (i) => {
    into[i] = local[i]! * by;
  });
  let sum = 0;
  for (let i = 0; i < N; i++) sum += into[i]!;
  return sum;
}
console.log("captured " + scaled(3) + " " + scaled(0.5));

// The folds, whose step this compiler supplies rather than the program. Each
// is `parReduce` with an identity, so the kernel is arithmetic with no call
// per element and a slice that never ran costs nothing.
console.log("sum " + parSum(src) + " min " + parMin(src) + " max " + parMax(src));

// The four with a predicate. `parAny` and `parAll` stop as soon as their own
// answer is settled, which they may because a boolean does not say which slice
// settled it; `parFindIndex` answers the *lowest* index rather than any of
// them, so what it prints is the same twice.
console.log("count " + parCount(src, (x) => x > 2048));
console.log("any " + parAny(src, (x) => x === 4096) + " " + parAny(src, (x) => x > 9999));
console.log("all " + parAll(src, (x) => x > 0) + " " + parAll(src, (x) => x > 1));
console.log("find " + parFindIndex(src, (x) => x > 4090) + " " + parFindIndex(src, (x) => x < 0));

// `parFilter` keeps the order, which is what makes it two passes: a slice
// cannot know where its own output begins until every slice before it has
// counted.
const odds = parFilter(src, (x) => x % 2 === 1);
console.log("filter " + odds.length + " " + odds[0] + " " + odds[1] + " " + odds[odds.length - 1]);

// A body reading a counted module binding, which is the encoding's negative
// half in use. A string's count is a plain increment by design, so several
// slices touching one would lose an update; `parFor` hands the two bindings
// below to the threads before it starts, and from then on every count of them
// is atomic. It is one way only, and only the call site can do it: doing it
// from inside the body would be the slices racing to write the same word.
//
// The strings are built rather than written out, because a literal lives in
// read-only memory with a count of zero and is never counted at all.
const words: string[] = [];
for (let k = 0; k < 4; k++) words.push("word" + k + "-built");
const mark = "." + "end";

const lens = new Float64Array(N);
parFor(0, N, (i) => {
  lens[i] = (words[i % 4] ?? "").length + mark.length;
});
let widths = 0;
for (let i = 0; i < N; i++) widths += lens[i]!;
console.log("shared " + widths + " " + words.join(",") + " " + mark);

// A sort, which is rayon's `par_sort` and is the one member here whose answer
// does not depend on the pool's width at all: a sort has one answer. It is a
// merge sort whose halves are a `join` and whose merges are themselves split,
// because the merge at the top of the tree touches every element and doing it
// on one thread is what a plain parallel merge sort is bounded by.
const jumbled = new Float64Array(N);
for (let i = 0; i < N; i++) jumbled[i] = (i * 7919) % N;
const inOrder = parSort(jumbled);
console.log("sort " + inOrder[0] + " " + inOrder[1] + " " + inOrder[N - 1] + " " + (inOrder === jumbled));

// The smallest slice worth making, which the call may say and the pool has a
// default for. A body costing a microsecond an element wants a smaller one; a
// body costing a nanosecond wants a larger, and one large enough keeps the
// call on the thread that made it.
const tiny = new Float64Array(64);
for (let i = 0; i < 64; i++) tiny[i] = i;
console.log("split " + parReduce(tiny, 0, (a, b) => a + b, { minLen: 8 }));
console.log("whole " + parReduce(tiny, 0, (a, b) => a + b, { minLen: 1000000 }));

// A map over an array whose elements are counted, which is the other half of
// what the encoding's negative half unlocked: `parFor` could *read* a shared
// string and this *writes* them. The array is handed to the threads before the
// pool is woken, so every count of an element is atomic from then on; the
// output is fresh and each slice writes its own range, so the store into a
// slot releases the zero that was there.
//
// A body that answers one of its own inputs hands a shared string straight
// back out, and one that builds a string makes it on a pool thread and leaves
// the calling thread to release it.
const shouted = parMap(words, (w) => w.toUpperCase() + "!");
console.log("shout " + shouted.length + " " + shouted[0] + " " + shouted[3]);
console.log("same " + parMap(words, (w) => w).join(","));

// `join`, which is the fork-join primitive the three above could have been
// written on. Its two bodies run at once and its answer is a pair of what they
// answer, which a signature cannot spell and a rule over the arguments can.
const left = new Float64Array(N);
const right = new Float64Array(N);
const [ln, rn] = join(
  () => {
    for (let i = 0; i < N; i++) left[i] = i * 2;
    return N;
  },
  () => {
    for (let i = 0; i < N; i++) right[i] = i * 3;
    return N * 2;
  },
);
console.log("join " + ln + " " + rn + " " + left[N - 1] + " " + right[N - 1]);

// And nested, which is the shape `join` exists for and the static split cannot
// do: the halves are decided as the program runs. The tree is the program's
// rather than the pool's, so the answer is the same however many threads run
// it, which is what makes a floating-point fold reproducible here.
function total(from: number, to: number): number {
  if (to - from <= 64) {
    let s = 0;
    for (let i = from; i < to; i++) s += left[i]!;
    return s;
  }
  const mid = (from + to) >> 1;
  const [a, b] = join(() => total(from, mid), () => total(mid, to));
  return a + b;
}
console.log("nested " + total(0, N));

// A scope, which is `join` for a number of tasks not known while compiling.
// Leaving it waits for every one of them.
const slots = new Float64Array(16);
scope((s) => {
  for (let k = 0; k < 16; k++) {
    s.spawn(() => {
      slots[k] = k * k;
    });
  }
});
console.log("scope " + slots.join(","));

// The pool's width is a number the program may ask for. What it is depends on
// the machine, so what is printed is that it is one at least: the answer has
// to be the same under node, where the reference computes it serially.
console.log("width " + (width() >= 1));
