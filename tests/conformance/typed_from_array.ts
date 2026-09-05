// A typed array built from the values of a plain one, at every width.
//
// This is the case that had no example and answered zeros. The values cross as
// a `number[]`, and representation selection stores a `number` as an `i64`
// wherever nothing needs the fraction: reading one of those as a double gives
// a denormal, and truncating a denormal at any integer width is zero. So
// `new Uint8Array([1, 2, 255])` was three zeros, in every mode but
// `--strict-f64`, with nothing in the output to say so.
//
// What made it invisible is that it only happens when the source is a `number`
// array the compiler chose the integer representation for.
// `examples/conformance/typed_statics.ts` passes the same literal straight to
// `set`, where it never becomes a payload of its own, so it was right all
// along and this was not.
//
// Both spellings, because they are two lowerings of one operation: the
// constructor and the static.

const u8 = new Uint8Array([1, 2, 255]);
const u8c = new Uint8ClampedArray([-5, 100, 300]);
const i8 = new Int8Array([1, -1, 127, -128]);
const u16 = new Uint16Array([0, 65535, 65536]);
const i16 = new Int16Array([32767, -32768, 32768]);
const u32 = new Uint32Array([0, 4294967295]);
const i32 = new Int32Array([2147483647, -2147483648]);
const f32 = new Float32Array([1.5, -2.25, 0.1]);
const f64 = new Float64Array([1.5, -2.25, 0.1]);

console.log("u8  ", u8.join(","));
console.log("u8c ", u8c.join(","));
console.log("i8  ", i8.join(","));
console.log("u16 ", u16.join(","));
console.log("i16 ", i16.join(","));
console.log("u32 ", u32.join(","));
console.log("i32 ", i32.join(","));
console.log("f32 ", f32.join(","));
console.log("f64 ", f64.join(","));

// The static, which is the other lowering of the same operation.
console.log("from u8 ", Uint8Array.from([1, 2, 255]).join(","));
console.log("from i16", Int16Array.from([32767, -32768]).join(","));
console.log("from f64", Float64Array.from([1.5, -2.25]).join(","));

// Read back one element at a time as well as through `join`, because they are
// different paths: the first is a load at the width and the second walks the
// payload.
console.log("indexed ", u8[0], u8[1], u8[2], i32[0], f64[2]);
console.log("printed ", u8);

// A source that is a variable rather than a literal at the call, which is
// where the representation is decided independently of this expression.
const values = [7, 8, 9];
console.log("via name", new Uint8Array(values).join(","));

// And one whose values are past what the width holds, so the truncation is
// what is being compared rather than the copy.
const wide = [256, 257, -1];
console.log("wrapped ", new Uint8Array(wide).join(","));
