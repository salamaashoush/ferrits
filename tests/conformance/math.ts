// Every `Math` member node has, against node.
//
// bun-diverges: JavaScriptCore has its own implementations of the
// transcendental functions and they disagree with V8's in the last bit on 33
// of these lines, `asin(0.5)` among them. node is the reference the contract
// names, so what this file pins is node; bun only has to keep differing.
//
// This exists because the surface was declared in two places that disagreed.
// `crates/ferrits/src/api/math.rs` said `log10` was an intrinsic and `infer.rs` had never
// heard of it, so the program below did not compile; `sign` was the other way
// round, declared and refused by the emitter. The table is the only list now
// and this is what holds it to that.
//
// The values matter as much as the names. Every function with a polynomial
// behind it is answered by the fdlibm V8 compiles rather than by this
// machine's `libm`, because the two disagree: measured as raw bits over the
// same 8400 values, `libm` differs from node on 62 of 225 for the functions
// that were missing here, and on `cos`, `exp` and `log10` for three that were
// already shipping. The vendored one differs on none.
//
// The edge cases are the other half. `Math.floor(NaN)` answered 0 and
// `Math.floor(Infinity)` answered 9223372036854775807, because the
// representation pass called those integers; `Math.round(-0.2)` answered +0
// and `Math.round(0.49999999999999994)` answered 1; and `Math.min(0, -0)`
// answered +0. None of those is a value a benchmark would reach.
const xs: number[] = [
  0.5, 1, 1.5, 2, 0.1, 0.7, 12.34, 100, 1e-8, 0.9999999, -0.5, -3.7,
  0.3333333333333333, 1e10, -1e-300, 7.25,
];

for (const x of xs) {
  console.log("sin " + Math.sin(x) + " cos " + Math.cos(x) + " tan " + Math.tan(x));
  console.log("asin " + Math.asin(x) + " acos " + Math.acos(x) + " atan " + Math.atan(x));
  console.log("sinh " + Math.sinh(x) + " cosh " + Math.cosh(x) + " tanh " + Math.tanh(x));
  console.log("asinh " + Math.asinh(x) + " acosh " + Math.acosh(x) + " atanh " + Math.atanh(x));
  console.log("cbrt " + Math.cbrt(x) + " exp " + Math.exp(x) + " expm1 " + Math.expm1(x));
  console.log("log " + Math.log(x) + " log1p " + Math.log1p(x));
  console.log("log2 " + Math.log2(x) + " log10 " + Math.log10(x));
  console.log("atan2 " + Math.atan2(x, 1.75) + " pow " + Math.pow(Math.abs(x), 2.5));
  console.log("hypot " + Math.hypot(x, 3) + " " + Math.hypot(x, 3, 4) + " " + Math.hypot(x, 1, 2, 3));
  console.log("fround " + Math.fround(x) + " f16round " + Math.f16round(x));
  console.log("clz32 " + Math.clz32(x) + " imul " + Math.imul(x, 3));
  console.log("floor " + Math.floor(x) + " ceil " + Math.ceil(x) + " trunc " + Math.trunc(x));
  console.log("round " + Math.round(x) + " sign " + Math.sign(x) + " abs " + Math.abs(x));
  console.log("sqrt " + Math.sqrt(Math.abs(x)) + " pow2 " + Math.pow(x, 2));
  console.log("min " + Math.min(x, 1, -2) + " max " + Math.max(x, 1, -2));
}

// The values a loop over ordinary numbers never reaches. `1 / v` is what tells
// the two zeros apart, since they print the same.
const edges: number[] = [0, -0, 0.5, -0.5, 0.49999999999999994, -0.49999999999999994,
                         1.5, 2.5, -1.5, -2.5, 4503599627370497, -4503599627370497];
for (const v of edges) {
  console.log("round " + Math.round(v) + " " + 1 / Math.round(v));
  console.log("sign " + Math.sign(v) + " " + 1 / Math.sign(v));
  console.log("floor " + Math.floor(v) + " " + 1 / Math.floor(v));
}

const nan = Number.NaN;
const inf = Number.POSITIVE_INFINITY;
console.log("nan floor " + Math.floor(nan) + " ceil " + Math.ceil(nan) + " round " + Math.round(nan));
console.log("nan sign " + Math.sign(nan) + " trunc " + Math.trunc(nan) + " abs " + Math.abs(nan));
console.log("inf floor " + Math.floor(inf) + " round " + Math.round(inf) + " trunc " + Math.trunc(-inf));
console.log("min " + Math.min() + " max " + Math.max() + " hypot " + Math.hypot());
console.log("min zero " + 1 / Math.min(0, -0) + " max zero " + 1 / Math.max(-0, 0));
console.log("min nan " + Math.min(1, nan) + " max nan " + Math.max(nan, 1));
console.log("hypot nan " + Math.hypot(nan, 1) + " inf " + Math.hypot(inf, nan));
console.log("clz " + Math.clz32(0) + " " + Math.clz32(1) + " " + Math.clz32(255) + " " + Math.clz32(-1));
console.log("imul " + Math.imul(2147483647, 2) + " " + Math.imul(-5, 12));
console.log("consts " + Math.PI + " " + Math.E + " " + Math.LN2 + " " + Math.LN10);
console.log("consts " + Math.LOG2E + " " + Math.LOG10E + " " + Math.SQRT2 + " " + Math.SQRT1_2);

// `random` has no fixed answer to compare, so what is checked is the range.
let inRange = 0;
for (let i = 0; i < 1000; i++) {
  const r = Math.random();
  if (r >= 0 && r < 1) inRange++;
}
console.log("random in range " + inRange);
