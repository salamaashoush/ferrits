// `Float16Array`, which is ES2025 and was the last of that edition left here.
//
// A width rather than a type of its own, which is what every other typed array
// already is: the payload, the counting, the element operations and every
// member that moves bytes are shared, and what a width says is how many bytes
// one element takes and what a load and a store do at either end. So this is a
// row in `Prim` and its arms rather than the five a builtin type costs.
//
// What is its own is that no scalar type in the language is this narrow. A
// `number` is a double, so a load widens and a store rounds, both to nearest
// even, which is exactly what `Math.f16round` answers for the same value. That
// is where the precision goes: 0.1 stored and read back is 0.0999755859375,
// and anything past 65504 is an infinity.

const a = new Float16Array(4);
a[0] = 1.5;
a[1] = 0.1;
a[2] = 65504;
a[3] = 1e10;
console.log("held   ", a[0], a[1], a[2], a[3]);
console.log("rounds ", Math.f16round(0.1), a[1] === Math.f16round(0.1));
console.log("sizes  ", a.length, a.byteLength, Float16Array.BYTES_PER_ELEMENT);

// Negative zero, the subnormals and the smallest value the width holds, which
// are where a hand-written conversion goes wrong.
const edges = new Float16Array([-0, 6.103515625e-5, 5.960464477539063e-8, -65504, 1 / 0, 0 / 0]);
console.log("edges  ", edges.join(","));
console.log("signs  ", Object.is(edges[0], -0), 1 / (edges[0] as number));

// The shared surface, which a width inherits rather than declares.
const b = new Float16Array(6);
b.fill(2.5);
b.set([1, 2], 1);
console.log("filled ", b.join(","));
console.log("sliced ", b.slice(1, 4).join(","), b.subarray(2).length);
console.log("found  ", b.indexOf(2.5), b.includes(1), b.at(-1));
console.log("mapped ", b.map((x) => x * 2).join(","));
console.log("summed ", b.reduce((s, x) => s + x, 0));
console.log("statics", Float16Array.from([0.5, 1.5]).join(","), Float16Array.of(3.5).join(","));
console.log("spread ", [...Float16Array.of(1.5, 2.5)].length, Array.from(b).length);
console.log("printed", a);

// A view over someone else's bytes, and the same width read through a
// `DataView`, which is where `getFloat16` and `setFloat16` come in.
const buffer = new ArrayBuffer(12);
const view = new Float16Array(buffer, 2, 4);
view[0] = 7.5;
const dv = new DataView(buffer);
console.log("viewed ", view.byteOffset, view.length, dv.getFloat16(2));
dv.setFloat16(8, -0.1, true);
console.log("endian ", dv.getFloat16(8, true), dv.getUint16(8, true));
