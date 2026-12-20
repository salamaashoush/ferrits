// The reference for `parallel.ts`. The same program with every parallel step
// written out as the loop it is, which is what node runs.
//
// A `parMap` over a pure body is a `map` that happens on several threads, and
// a `parReduce` over an associative step with its identity is a `reduce`: the
// answers have to agree element for element, and that agreement is the whole
// of what `ferrits:parallel` promises.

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

let whole = 0;
for (let i = 0; i < N; i++) whole = whole + src[i]!;
let most = -Infinity;
for (let i = 0; i < N; i++) most = most > src[i]! ? most : src[i]!;
console.log("sum " + whole + " max " + most);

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

let sumOf = 0;
for (let i = 0; i < N; i++) sumOf += src[i]!;
let minOf = Infinity;
let maxOf = -Infinity;
for (let i = 0; i < N; i++) {
  minOf = Math.min(minOf, src[i]!);
  maxOf = Math.max(maxOf, src[i]!);
}
console.log("sum " + sumOf + " min " + minOf + " max " + maxOf);

let over = 0;
for (let i = 0; i < N; i++) if (src[i]! > 2048) over++;
console.log("count " + over);

let anyEq = false;
let anyBig = false;
for (let i = 0; i < N; i++) {
  if (src[i]! === 4096) anyEq = true;
  if (src[i]! > 9999) anyBig = true;
}
console.log("any " + anyEq + " " + anyBig);

let allPos = true;
let allOver = true;
for (let i = 0; i < N; i++) {
  if (!(src[i]! > 0)) allPos = false;
  if (!(src[i]! > 1)) allOver = false;
}
console.log("all " + allPos + " " + allOver);

let firstBig = -1;
let firstNeg = -1;
for (let i = 0; i < N; i++) {
  if (firstBig < 0 && src[i]! > 4090) firstBig = i;
  if (firstNeg < 0 && src[i]! < 0) firstNeg = i;
}
console.log("find " + firstBig + " " + firstNeg);

let kept = 0;
for (let i = 0; i < N; i++) if (src[i]! % 2 === 1) kept++;
const odds = new Float64Array(kept);
let at = 0;
for (let i = 0; i < N; i++) if (src[i]! % 2 === 1) odds[at++] = src[i]!;
console.log("filter " + odds.length + " " + odds[0] + " " + odds[1] + " " + odds[odds.length - 1]);

const words: string[] = [];
for (let k = 0; k < 4; k++) words.push("word" + k + "-built");
const mark = "." + "end";

const lens = new Float64Array(N);
for (let i = 0; i < N; i++) {
  lens[i] = (words[i % 4] ?? "").length + mark.length;
}
let widths = 0;
for (let i = 0; i < N; i++) widths += lens[i]!;
console.log("shared " + widths + " " + words.join(",") + " " + mark);

const left = new Float64Array(N);
const right = new Float64Array(N);
const jumbled = new Float64Array(N);
for (let i = 0; i < N; i++) jumbled[i] = (i * 7919) % N;
const inOrder = jumbled.sort();
console.log("sort " + inOrder[0] + " " + inOrder[1] + " " + inOrder[N - 1] + " " + (inOrder === jumbled));

const tiny = new Float64Array(64);
for (let i = 0; i < 64; i++) tiny[i] = i;
let tinySum = 0;
for (let i = 0; i < 64; i++) tinySum += tiny[i]!;
console.log("split " + tinySum);
console.log("whole " + tinySum);

const shouted = words.map((w) => w.toUpperCase() + "!");
console.log("shout " + shouted.length + " " + shouted[0] + " " + shouted[3]);
console.log("same " + words.map((w) => w).join(","));

const ln = ((): number => {
  for (let i = 0; i < N; i++) left[i] = i * 2;
  return N;
})();
const rn = ((): number => {
  for (let i = 0; i < N; i++) right[i] = i * 3;
  return N * 2;
})();
console.log("join " + ln + " " + rn + " " + left[N - 1] + " " + right[N - 1]);

function total(from: number, to: number): number {
  if (to - from <= 64) {
    let s = 0;
    for (let i = from; i < to; i++) s += left[i]!;
    return s;
  }
  const mid = (from + to) >> 1;
  const a = total(from, mid);
  const b = total(mid, to);
  return a + b;
}
console.log("nested " + total(0, N));

const slots = new Float64Array(16);
for (let k = 0; k < 16; k++) {
  slots[k] = k * k;
}
console.log("scope " + slots.join(","));

console.log("width " + true);
