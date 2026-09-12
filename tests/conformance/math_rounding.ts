// `Math.trunc`, `Math.floor`, `Math.ceil` and `Math.round` at every edge of
// the double: the two zeros, the halves, the value just under a half, both
// sides of 2^52, and what is not finite. The first three are LLVM's own
// intrinsics and the fourth is built on `floor` in the runtime, and an
// inline word round-trip tried in their place was slower at the x86-64
// baseline and the same instruction above it, so this is what holds them.
const xs = [0, -0, 0.5, -0.5, 1.5, -1.5, 2.5, -2.5, 0.49999999999999994, -0.49999999999999994, 1e15 + 0.5, -1e15 - 0.5, 2 ** 52 + 0.5, 2 ** 52, -(2 ** 52), 2 ** 53 + 2, 1e300, -1e300, NaN, Infinity, -Infinity, 5e-324, -5e-324, 4503599627370495.5, -4503599627370495.5, 9007199254740991];
const out: string[] = [];
const show = (v: number) => (Object.is(v, -0) ? "-0" : String(v));
for (const x of xs) out.push(show(Math.trunc(x)) + "/" + show(Math.floor(x)) + "/" + show(Math.ceil(x)) + "/" + show(Math.round(x)));
console.log(out.join(" "));
let s = 0;
for (let i = 0; i < 2000; i++) { const v = i * 0.37 - 300; s += Math.floor(v) + Math.ceil(v) * 2 + Math.trunc(v) * 3 + Math.round(v) * 5; }
console.log(s, Math.floor(7.9), Math.ceil(-7.9), Math.trunc(-0.2));
