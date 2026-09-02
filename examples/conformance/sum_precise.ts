// `Math.sumPrecise`, which is ES2026 and which node 26.8.1 does not have.
//
// engine-lacks: node Math.sumPrecise
// tsc-diverges: TS2339
//
// tsc 7.0.2 has no `Math.sumPrecise` in any library it ships, not even
// `esnext`, so the member reads as missing there. `Iterator.zip` is in the same
// position and for the same reason: a finished proposal reaches the engines
// before it reaches the type definitions.
//
// V8 has not shipped it, so the comparison here is against bun 1.4.0 alone.
// That is the whole reason this is a file of its own rather than lines in
// `es2026.ts`: a member one engine is behind on cannot share a file with
// members every engine has, because the skip is per file.
//
// What it computes is the exactly-rounded sum, which is not what adding in a
// loop gives. Adding 1 to 1e308 rounds straight back to 1e308, so the 1 is
// gone before the subtraction that would have made it visible.
const cancelling = [1e308, 1, -1e308];
let naive = 0;
for (const x of cancelling) naive += x;
console.log("naive    ", naive);
console.log("precise  ", Math.sumPrecise(cancelling));

// Order does not change the answer, which is the property a loop does not
// have: the same three numbers added in a different order give a loop a
// different result and give this one the same result.
let reordered = 0;
for (const x of [1e308, -1e308, 1]) reordered += x;
console.log("loop     ", reordered);
console.log("reordered", Math.sumPrecise([1e308, -1e308, 1]));
console.log("shuffled ", Math.sumPrecise([1, -1e308, 1e308]));

// The small cases the specification pins: an empty list is a negative zero,
// and one element is that element.
console.log("empty    ", Math.sumPrecise([]));
console.log("one      ", Math.sumPrecise([42]));
console.log("negzero  ", Object.is(Math.sumPrecise([]), -0));

// Ordinary arithmetic, where the answer is the one a loop would also reach.
console.log("integers ", Math.sumPrecise([1, 2, 3, 4, 5]));
console.log("halves   ", Math.sumPrecise([0.5, 0.25, 0.125]));

// A tenth is not representable, so ten of them are not one. This is the case
// where a loop and an exact sum visibly disagree.
const tenths = [0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1];
let loop = 0;
for (const x of tenths) loop += x;
console.log("tenths   ", loop, Math.sumPrecise(tenths));

// The infinities and NaN, which propagate rather than cancelling.
console.log("infinity ", Math.sumPrecise([Infinity, 1]));
console.log("both     ", Math.sumPrecise([Infinity, -Infinity]));
console.log("nan      ", Math.sumPrecise([NaN, 1]));
