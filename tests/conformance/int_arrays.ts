// tsc-diverges: TS2532 -- a constant index into an array literal is proved in
// range here and keeps the plain element type, where tsc
// --noUncheckedIndexedAccess always adds `undefined`.
// Array elements the representation fixpoint proved integral, so the payload
// is i64 and `%` is an instruction rather than a call into fmod. Nothing here
// may put a fractional number into an array, and nothing may reach one of the
// constructs that gives up on the whole program: those live in
// `float_arrays.ts`, and one of them here would silently make this file test
// the same path twice.

const a: number[] = [];
for (let i = 0; i < 12; i++) a.push(i * 7 - 30);
console.log(a.join(","));

let s = 0;
for (let i = 0; i < a.length; i++) s += a[i]! % 5;
console.log("mod:", s);

for (const x of a) s += x;
console.log("sum:", s);

console.log(a.indexOf(-2), a.lastIndexOf(-2), a.includes(19), a.includes(20));
console.log(a.slice(2, 5).join("|"), a.concat([100, 200]).length);

const st: number[] = [1, 2, 3];
st.push(4);
console.log(st.pop(), st.shift(), st.length);
const filled = [0, 0, 0, 0];
filled.fill(6);
console.log(filled.join(","));

// A store through an index, and a read-modify-write of one.
const rw = [10, 20, 30];
rw[1] = 25;
rw[2] += 5;
rw[0] *= 3;
console.log(rw.join(","));

// A computed zero keeps the sign a double gives it, which an integer payload
// has no room for: the subtraction that produces it stays in floating point.
const z = a[4]! - a[4]!;
console.log(z, 1 / z);

console.log([3, 1, 2].sort().join(","));
console.log([1, 2, 3].reverse().join(","));

// The payload seen through a `T | undefined` read and back.
const maybe: number | undefined = a[0];
console.log(maybe, a[99]);

// A rest parameter's payload is an array like any other.
function total(...xs: number[]): number {
  let t = 0;
  for (const x of xs) t += x;
  return t;
}
console.log(total(1, 2, 3), total());

// Nested arrays: the inner payload is integral, the outer holds pointers.
const grid: number[][] = [[1, 2], [3, 4]];
grid[0]![1] = 20;
console.log(grid[0]!.join(","), grid[1]!.join(","));

// Spreading one array into another copies a payload of the same shape.
const spread = [...st, ...rw];
console.log(spread.join(","));

// A callback that is not fusable still runs through the closure, whose ABI
// hands it a double: the body narrows once on entry, so the parameter is the
// same integer either way.
a.forEach((x, i) => { if (i === 3) console.log("at", i, x % 4); });
console.log(a.some((x) => x % 7 === 0), a.every((x) => x % 1 === 0));
console.log(a.find((x) => x > 0), a.findIndex((x) => x > 0));

// An accumulator that is not the element type, and one that is.
console.log(a.reduce((p, q) => p + q % 3, 0));
console.log(a.map((x) => x + 1).reduce((p, q) => p > q ? p : q, -999));

// `set` from a `number[]`, which is not the same payload the target has: a
// numeric array holds its elements at whichever width the representation
// chose, and reading eight-byte integers as doubles gave a denormal per
// element and wrote zeroes. From another typed array it is a copy at one
// width or a conversion at two.
const target = new Uint8Array(6);
target.set([1, 2, 3], 0);
console.log(target.join(","));
target.set([9, 8], 3);
console.log(target.join(","));
// Out of range wraps modulo the width, exactly as a store does.
const wrapped = new Uint8Array(4);
wrapped.set([255, 256, -1, 1.9], 0);
console.log(wrapped.join(","));
const wide = new Int32Array(4);
wide.set([70000, -70000], 1);
console.log(wide.join(","));
const narrowed = new Uint8Array(4);
narrowed.set(new Int32Array([300, 2]), 0);
console.log(narrowed.join(","));
