// tsc-diverges: TS2532 -- a constant index into an array literal is proved in
// range here and keeps the plain element type, where tsc
// --noUncheckedIndexedAccess always adds `undefined`.
// The other side of `int_arrays.ts`: every construct here demotes array
// elements back to doubles, for the whole program, because none of them can be
// proved integral. Getting any one of these wrong is a wrong answer rather
// than a slow one, so each is checked against what a real engine prints.

const frac = [0.5, 1.25, -2.75];
console.log(frac.join(","), frac[0]! + frac[1]!);

// A store of a fraction through an index, and a division into one.
const a = [1, 2, 3, 4];
a[0] = 0.5;
a[1] /= 4;
a[2] += 0.25;
console.log(a.join(","));

// `/` is never integer division, however integral the result looks.
console.log([4, 9].map((x) => x / 2).join(","));

// A callback the compiler cannot prove integral fills its output with doubles.
console.log([1, 2, 3].map((x) => x / 2).reduce((p, q) => p + q, 0));
console.log([1, 2, 3, 4].map((x) => x * 1.5).filter((x) => x > 2).join(","));

// push and fill of a fraction.
const p: number[] = [];
p.push(0.125);
p.push(1);
console.log(p.join(","), p.includes(0.125), p.indexOf(1));
const f = [0, 0, 0];
f.fill(1.5);
console.log(f.join(","));

// NaN and the infinities survive a round trip through the payload.
const odd = [NaN, Infinity, -Infinity, -0];
console.log(odd.join(","), odd[0]! !== odd[0]!, 1 / odd[3]!);

// A Map's values live in raw eight-byte slots the runtime fills as doubles,
// so snapshotting one into an array has to see them as doubles.
const m = new Map<string, number>();
m.set("a", 1); m.set("b", 2);
for (const v of m.values()) console.log("val", v);
console.log([...m.values()].join(","), [...m.keys()].join(","));

const set = new Set<number>();
set.add(3); set.add(1); set.add(2); set.add(3);
console.log([...set].join(","), set.size);
for (const v of set) console.log("set", v);

// Object.values reads fields whose representation is each field's own.
const rec = { x: 1, y: 2.5 };
console.log(Object.values(rec).join(","));

// A comparator reads the payload through a closure that takes doubles.
console.log([3, 1, 2].sort((x, y) => x - y).join(","));

// Past 2^53 a double no longer names every integer, so the fixpoint refuses
// to call the literal integral and the payload stays in floating point. The
// answer has to be the one a double gives, not the one an i64 would.
const big = [9007199254740993, -9007199254740993];
console.log(big[0]!, big[0]! - big[1]!);

// A callback named rather than written at the call site has other callers, so
// nothing here can prove what it returns: the array it fills is doubles.
const named = (x: number): number => x * 2;
console.log([1, 2, 3].map(named).join(","));
