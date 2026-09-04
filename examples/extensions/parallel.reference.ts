// The reference for `parallel.ts`. The same program with every parallel step
// written out as the loop it is, which is what node runs.
//
// A `parMap` over a pure body is a `map` that happens on several threads, and
// a `parReduce` over an associative step with its identity is a `reduce`: the
// answers have to agree element for element, and that agreement is the whole
// of what `tsllvm:parallel` promises.

const N = 4096;

const src = new Float64Array(N);
for (let i = 0; i < N; i++) src[i] = i + 1;

const roots = new Float64Array(N);
for (let i = 0; i < N; i++) roots[i] = Math.sqrt(src[i]!) * 2;
console.log("map " + Math.round(roots[0]! * 1000) + " " + Math.round(roots[N - 1]! * 1000));

const counts = new Int32Array(N);
for (let i = 0; i < N; i++) counts[i] = i;
const tripled = new Int32Array(N);
for (let i = 0; i < N; i++) tripled[i] = counts[i]! * 3;
console.log("int " + tripled[0] + " " + tripled[N - 1] + " " + tripled.length);

const out = new Float64Array(N);
for (let i = 0; i < N; i++) {
  out[i] = src[i]! * src[i]!;
}
console.log("for " + out[0] + " " + out[N - 1]);

let total = 0;
for (let i = 0; i < N; i++) total = total + src[i]!;
let most = -Infinity;
for (let i = 0; i < N; i++) most = most > src[i]! ? most : src[i]!;
console.log("sum " + total + " max " + most);

for (let i = 3; i < 3; i++) {
  out[i] = -1;
}
for (let i = 0; i < 1; i++) {
  out[i] = -2;
}
console.log("edges " + out[3] + " " + out[0]);

const few = new Float64Array(3);
few[0] = 1;
few[1] = 2;
few[2] = 3;
const fewOut = new Float64Array(3);
for (let i = 0; i < 3; i++) fewOut[i] = few[i]! * 10;
console.log("few " + fewOut.join(","));

function scaled(by: number): number {
  const local = new Float64Array(N);
  const into = new Float64Array(N);
  for (let i = 0; i < N; i++) local[i] = i;
  for (let i = 0; i < N; i++) {
    into[i] = local[i]! * by;
  }
  let sum = 0;
  for (let i = 0; i < N; i++) sum += into[i]!;
  return sum;
}
console.log("captured " + scaled(3) + " " + scaled(0.5));

console.log("width " + true);
