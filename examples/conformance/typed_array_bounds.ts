// tsc-diverges: TS2532 -- `rmw[i] += 5` and `rmw[i]++` under an index this
// compiler proved inside the view keep the plain element type. `tsc
// --noUncheckedIndexedAccess` has no such proof and always adds `undefined`,
// so it asks for a check that cannot fail. That proof is the point of this
// file, so the divergence is the feature rather than an accident of it.
// Where a loop over a typed array may drop its bounds check, and where it may
// not.
//
// `const data = new Float64Array(N)` says `data.length === N` for as long as
// `data` exists, so `for (let i = 0; i < N; i++)` needs no test on either the
// read or the store. That is worth 2x on `benchmarks/threads/map_serial.ts`,
// the branch out of the loop body being the whole of what stops LLVM
// vectorising it, and every case below is one where the fact does not hold and
// the answer has to stay node's.
//
// Reading past the end of a view is `undefined` and writing past it is
// dropped: neither traps and neither grows anything, which is what makes a
// wrong proof here a wrong answer rather than a crash.
const N = 4;

// The proof itself. Both the read and the store are inside.
const a = new Float64Array(N);
for (let i = 0; i < N; i++) a[i] = i + 1;
let sum = 0;
for (let i = 0; i < N; i++) sum += a[i]!;
console.log("proved " + a.join(",") + " sum=" + sum);

// A second view built from the same bound is the same fact.
const b = new Float64Array(N);
for (let i = 0; i < N; i++) b[i] = a[i]! * 10;
console.log("second " + b.join(","));

// A bound that is a `const` and is not this array's length. The loop runs past
// the end and has to answer `undefined`.
const M = 6;
let past = "";
for (let i = 0; i < M; i++) past += String(a[i]) + ",";
console.log("past " + past);

// A shorter view written at the same index inside a loop the longer one
// bounds. The store outside it is dropped rather than growing anything.
const short = new Float64Array(2);
for (let i = 0; i < N; i++) short[i] = i * 100;
console.log("short " + short.join(",") + " len=" + short.length);

// A view over a buffer somebody else owns, whose length is the buffer's rather
// than anything written here.
const sab = new SharedArrayBuffer(16);
const over = new Float64Array(sab);
let seen = "";
for (let i = 0; i < N; i++) seen += String(over[i]) + ",";
console.log("over " + seen + "len=" + over.length);

// A bound that moves. Nothing may be proved about a `let`.
let moving = N;
moving = 7;
let moved = "";
for (let i = 0; i < moving; i++) moved += String(a[i]) + ",";
console.log("moving " + moved);

// A function body's facts are its own, and a zero-length view is the case
// where the loop never runs.
function fill(k: number): string {
  const n = k;
  const v = new Int32Array(n);
  for (let i = 0; i < n; i++) v[i] = i * 3;
  let s = "";
  for (let i = 0; i < n; i++) s += String(v[i]) + ",";
  return s;
}
console.log("fill " + fill(5) + "|" + fill(0) + "|");

// A compound store and an increment at a proved index, which take the same
// path as a plain one and answer what node answers outside the view.
const rmw = new Float64Array(N);
for (let i = 0; i < N; i++) {
  rmw[i] = i;
  rmw[i] += 5;
  rmw[i]++;
}
console.log("rmw " + rmw.join(","));
console.log("outside " + (rmw[9]! + 1) + " " + rmw.length);
