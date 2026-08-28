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
