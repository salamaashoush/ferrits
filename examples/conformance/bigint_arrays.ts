// `BigInt64Array` and `BigUint64Array`, whose elements are not numbers.
//
// Eight bytes do not fit a double exactly, which is the whole reason the pair
// exists and the whole reason it needs its own everything: the load is a call
// that builds a counted value rather than a widening, the store is
// `BigInt.asIntN(64, v)` by another name, and every member that takes or
// answers an element is shadowed. What is not shadowed is everything that
// moves bytes without reading them, which is the shared surface's and works
// unchanged.
//
// Signedness is the reader's here as at every narrower width: the same eight
// bytes are -1 through one of these and 18446744073709551615 through the
// other, and that decides the order a sort puts them in and the digits a join
// writes.

const a = new BigInt64Array(4);
a[0] = 9007199254740993n;
a[1] = -1n;
a[2] = 18446744073709551615n;
console.log("read  ", a[0], a[1], a[2], a[3]);
console.log("shape ", a.length, a.byteLength, a.byteOffset, a.BYTES_PER_ELEMENT);

// The value past what a double holds is the point: 9007199254740993 is one
// more than `Number.MAX_SAFE_INTEGER` and reads back exactly.
const u = new BigUint64Array(2);
u[0] = -1n;
u[1] = 9007199254740993n;
console.log("signed", u[0], u[1]);

// A store wraps rather than refusing, which is what every other width does
// too.
const wrap = new BigInt64Array(2);
wrap[0] = 2n ** 64n;
wrap[1] = 2n ** 63n;
console.log("wrap  ", wrap[0], wrap[1]);

let total = 0n;
for (const v of a) {
  total = total + v;
}
console.log("iter  ", total, [...a].length);
console.log("at    ", a.at(0), a.at(-1), a.at(9));

// The members that take or answer an element, every one of which is the pair's
// own rather than the shared surface's.
const m = new BigInt64Array(4);
m[0] = 5n;
m[1] = 1n;
m[2] = 9n;
m[3] = 1n;
console.log("join  ", m.join(","), m.toString());
console.log("find  ", m.indexOf(1n), m.lastIndexOf(1n), m.includes(9n), m.includes(7n));
// A value no element could hold is in no array, which is what this compiler
// answers and is not something the two engines agree on: bun wraps the
// argument before it searches, so `m.indexOf(2n ** 64n + 5n)` finds the 5 at
// index 0 there and answers -1 under node. What is answered here is node's,
// and the gate can only hold what both engines say, so the case is not below.
console.log("sorted", m.toSorted().join(","), m.join(","));
console.log("filled", new BigInt64Array(2).fill(7n).join(","));
console.log("with  ", m.with(0, 42n).join(","), m.join(","));

// Unsigned sorts by the bits and signed by the value, which is the same eight
// bytes ordered two ways.
const order = new BigInt64Array(2);
order[0] = -1n;
order[1] = 1n;
const uorder = new BigUint64Array(2);
uorder[0] = -1n;
uorder[1] = 1n;
console.log("order ", order.toSorted().join(","), uorder.toSorted().join(","));

// The callback half, which is the shared loop with a counted element.
console.log("map   ", m.map((v) => v * 2n).join(","));
console.log("filter", m.filter((v) => v > 1n).join(","));
console.log("reduce", m.reduce((s, v) => s + v, 0n));
console.log("every ", m.every((v) => v > 0n), m.some((v) => v > 8n));
console.log("findLa", m.find((v) => v > 4n), m.findLast((v) => v < 4n));

// Everything that moves bytes without reading them, which is shared.
console.log("slice ", m.slice(1, 3).join(","), m.subarray(1, 3).length);
const target = new BigInt64Array(4);
target.set(m.subarray(0, 2), 1);
console.log("set   ", target.join(","));
m.reverse();
console.log("rev   ", m.join(","));

// Over a buffer, which is where the pair meets `DataView`: the same eight
// bytes read through both.
const buf = new ArrayBuffer(16);
const view = new BigInt64Array(buf);
const dv = new DataView(buf);
view[0] = -2n;
console.log("shared", dv.getBigInt64(0, true), dv.getBigUint64(0, true));
dv.setBigInt64(8, 1234567890123456789n, true);
console.log("back  ", view[1]);
// Big-endian is the default here and the machine's order is what the array
// reads, so the two disagree unless the flag says otherwise.
dv.setBigInt64(0, 1n);
console.log("endian", dv.getBigInt64(0), dv.getBigInt64(0, true));

console.log(new BigInt64Array(2), new BigUint64Array(1));
