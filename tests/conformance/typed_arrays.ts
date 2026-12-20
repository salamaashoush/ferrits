// tsc-diverges: TS2532 -- `b[i] += 1` under an index this compiler proved
// inside the array keeps the plain element type. `tsc
// --noUncheckedIndexedAccess` has no such proof and always adds `undefined`,
// so it asks for a check that cannot fail.
// `Uint8Array`, the first typed array.
//
// Every byte-oriented API wants one in its signature: sockets, hashing,
// base64, and node's `Buffer`, which is a `Uint8Array` subclass. It is also
// the container the runtime needs least for: a `TsArray` already carries an
// element size and a typed array's elements are never counted, so allocating
// one is the ordinary array helper with a width of one and no element
// operations.
//
// Three rules differ from `Array` and all three are node's:
//
//   - The length is fixed. A store past the end is dropped rather than growing
//     the array, and the expression still answers the value that was assigned.
//   - A store truncates to the element width, which is what `ToUint8` does, so
//     300 reads back as 44 and 3.7 reads back as 3.
//   - The payload arrives zeroed, so a slot nobody wrote reads as 0 rather
//     than as a hole.
//
// A read outside the array is `undefined` under `noUncheckedIndexedAccess`,
// which is the same rule an `Array` follows here and needs nothing new.

function fill(b: Uint8Array, v: number): void {
  for (let i = 0; i < b.length; i++) b[i] = v;
}

function make(n: number, v: number): Uint8Array {
  const b = new Uint8Array(n);
  fill(b, v);
  return b;
}

function sum(b: Uint8Array): number {
  let total = 0;
  for (let i = 0; i < b.length; i++) total += b[i] ?? 0;
  return total;
}

const a = new Uint8Array(4);
console.log(a.length, a[0], a[3]);

// The store truncates and the expression does not: `a[0] = 300` answers 300
// and reads back as 44.
console.log(a[0] = 300);
console.log(a[0]);

a[1] = 3.7;
a[2] = 255;
a[3] = 256;
console.log(a[1], a[2], a[3]);

// Fixed length: the store is dropped, the length does not move, and reading
// there is undefined.
console.log(a[9] = 7);
console.log(a.length, a[9]);

console.log(sum(a));

const b = make(3, 65);
console.log(b.length, b[0], b[1], b[2]);
console.log(sum(b));

// One array does not alias another.
const c = new Uint8Array(3);
c[0] = 1;
console.log(b[0], c[0]);

// Negative indices are outside the array, so they read as undefined and their
// stores are dropped.
console.log(a[-1] = 9);
console.log(a[-1], a.length);

// A typed array is a value like any other: it goes into a container, comes
// back out, and compares by identity.
const held: Uint8Array[] = [b, c];
console.log(held.length, held[0] === b, held[1] === b);

// The methods, all of which are a memset, a memcpy or a memchr with the range
// clamped the way `Array.prototype.slice` clamps it. Each is one line of the
// table in `crates/ferrits/src/api/bytes.rs` and no code in the compiler.
const m = new Uint8Array(6);
m.fill(7);
console.log("filled:", m[0], m[5]);

// The store truncates here too, and a range fills only what it names.
m.fill(300, 1, 3);
console.log("ranged:", m[0], m[1], m[2], m[3]);

const src = new Uint8Array(3);
src.fill(9);
m.set(src, 2);
console.log("set:", m[1], m[2], m[3], m[4], m[5]);

const part = m.slice(1, 4);
console.log("slice:", part.length, part[0], part[1], part[2]);

// A negative bound counts back from the end.
const tail = m.slice(-2);
console.log("tail:", tail.length, tail[0], tail[1]);

// Searching answers an index or -1, and a value no byte can hold is in none.
console.log("indexOf:", m.indexOf(9), m.indexOf(200), m.indexOf(9, 4));
console.log("includes:", m.includes(9), m.includes(200));

// `fill` answers the array it filled, so it chains.
console.log("chained:", new Uint8Array(3).fill(4).slice(1).length);

// `at` is the one method here that is not a memset, a memcpy or a memchr: it
// answers `number | undefined`, so the range test is a branch and the answer
// is boxed on the branch that has one. A negative index counts back from the
// end, which is the whole difference from `m[i]`.
console.log("at:", m.at(0), m.at(5), m.at(-1), m.at(-6));

// Outside the array either way is undefined, and a fractional index truncates
// towards zero before the test, so `at(-1.9)` is `at(-1)`.
console.log("at out:", m.at(6), m.at(-7), m.at(1.9), m.at(-1.9));
console.log("at empty:", new Uint8Array(0).at(0), new Uint8Array(0).at(-1));

// `??` on the result reads as it does on any other `T | undefined`.
console.log("at coalesced:", (m.at(2) ?? -1) + (m.at(99) ?? -1));

// A typed array is iterable, and its element is a `number` whatever the width
// of the payload it came out of.
let walked = 0;
for (const v of m) walked = walked * 2 + v;
console.log("for-of:", walked);

for (const v of new Uint8Array(0)) console.log("unreachable", v);

// Spreading one builds a `number[]`, which is a different container with
// different elements rather than a view over the same bytes.
const spread: number[] = [...m];
console.log("spread:", spread.length, spread.join(","));
console.log("spread mixed:", [1, ...new Uint8Array(2), 2].join(","));

// Read, modify, write. The read is what makes this more than a store: outside
// the array it is `undefined`, so the arithmetic is on a NaN and the answer is
// one, and the store is dropped as any other out-of-range store is.
const rmw = new Uint8Array(4);
rmw[0] = 250;
rmw[1] = 1;
console.log("rmw:", rmw[0] += 1, rmw[0]);
console.log("wrapped:", rmw[0] += 10, rmw[0]);
console.log("minus:", rmw[1] -= 3, rmw[1]);
console.log("outside:", rmw[9] += 1, rmw[9], rmw.length);

for (let i = 0; i < rmw.length; i++) rmw[i] += 2;
console.log("stepped:", rmw.at(0), rmw.at(1), rmw.at(2), rmw.at(3));

// The value of a store is what was assigned, not what the payload kept: the
// store truncates and the expression does not.
console.log("fraction:", rmw[2] = 3.7, rmw[2]);
