// A loop whose range is computed, which is what every parallel kernel's slice
// looks like and what section 2a of `OPTIMIZATIONS.md` did not reach.
//
// `for (let i = from; i < to; i++) a[i]` is in range exactly when
// `from >= 0 && to <= a.length`, so the loop is emitted twice: once behind
// that one test with the accesses unchecked, and once as it always was. This
// file is the second copy's, every way the range can fall outside.
//
// The comparison is made in each bound's own representation rather than a
// common one. A `NaN` bound converted to an integer is poison, and an integer
// bound converted to a double rounds above 2^53; comparing where the value
// already lives has neither problem.
const N = 16;
const data = new Float64Array(N);
for (let i = 0; i < N; i++) data[i] = i + 1;

function run(from: number, to: number): string {
  const parts: string[] = [];
  for (let i = from; i < to; i++) {
    parts.push(String(data[i] ?? "-"));
  }
  return parts.length === 0 ? "(none)" : parts.join(",");
}

console.log("inside   " + run(2, 5));
console.log("whole    " + run(0, 16));
console.log("past     " + run(12, 20));
console.log("before   " + run(-3, 2));
console.log("empty    " + run(9, 9));
console.log("crossed  " + run(9, 3));
console.log("far      " + run(100, 104));
console.log("nan from " + run(NaN, 4));
console.log("nan to   " + run(0, NaN));
console.log("both nan " + run(NaN, NaN));

// A bound that moves under the loop, which is what stops the guard being taken
// at all: the test outside would have been answered about a value the body
// then changed.
let end = 4;
const seen: string[] = [];
for (let i = 0; i < end; i++) {
  seen.push(String(data[i] ?? "-"));
  end = end + 1;
  if (i > 8) break;
}
console.log("moving   " + seen.join(","));

// A store past the end of a typed array, which JavaScript drops rather than
// growing. The guard fails here, so this is the slow copy doing what it did.
const out = new Float64Array(4);
const lo = 0;
const hi = 8;
for (let i = lo; i < hi; i++) out[i] = i;
console.log("dropped  " + out.join(","));

// Two arrays under one range, where only one of them is long enough. The test
// names every array the body indexes, so one short array is the whole guard
// failing.
const short = new Float64Array(4);
const long = new Float64Array(N);
const a = 0;
const b = 8;
for (let i = a; i < b; i++) {
  long[i] = i;
  short[i] = i;
}
console.log("pair     " + long.join(",") + " | " + short.join(","));
export {};
