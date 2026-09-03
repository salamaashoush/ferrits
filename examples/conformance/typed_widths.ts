// Every typed array width, and the three conversions each one has.
//
// A width decides more than how many bytes an element takes. It decides how a
// load widens the payload, which is a sign extension for the signed widths and
// a zero extension for the unsigned ones, so the same byte is 255 through a
// `Uint8Array` and -1 through an `Int8Array`. And it decides how a store
// narrows a `number` back, which is where all three answers live: the integer
// widths wrap, `Uint8ClampedArray` rounds half to even and then clamps, and
// the float widths round to the nearest representable value.
//
// The wrapping is written out at the boundary because the obvious lowering is
// wrong there. `fptosi` has no defined answer for a double outside an `i64`'s
// range, and JavaScript has one for every finite double: truncate toward zero,
// then reduce modulo two to the width. The two disagree at a width narrower
// than the range that goes wrong, which is why `2 ** 63 + 2 ** 11` is here.
//
// The `fill` lines are not a second test of the same thing. A store converts
// in the emitted code and `fill` converts in the runtime, so the two are
// separate implementations of one specification and this is what fails if
// they drift.

const i8 = new Int8Array(4);
i8[0] = 255;
i8[1] = -1;
i8[2] = 128;
i8[3] = -129;
console.log("i8    ", [...i8].join(" "));

const u8 = new Uint8Array(4);
u8[0] = 255;
u8[1] = -1;
u8[2] = 300;
u8[3] = 3.7;
console.log("u8    ", [...u8].join(" "));

// Round half to even, then clamp, so 2.5 goes down and 3.5 goes up and 254.5
// goes down because 254 is the even one.
const u8c = new Uint8ClampedArray(8);
u8c[0] = 3.7;
u8c[1] = 2.5;
u8c[2] = 3.5;
u8c[3] = -1;
u8c[4] = 300;
u8c[5] = NaN;
u8c[6] = 254.5;
u8c[7] = 0.5;
console.log("u8c   ", [...u8c].join(" "));

const i16 = new Int16Array(3);
i16[0] = 32768;
i16[1] = -32769;
i16[2] = 70000;
console.log("i16   ", [...i16].join(" "));

// The one the hardware conversion gets wrong. Every value here is past what an
// `i64` holds, and every answer is the low bits of the exact integer.
const u16 = new Uint16Array(4);
u16[0] = 65536;
u16[1] = -1;
u16[2] = Math.pow(2, 63) + Math.pow(2, 11);
u16[3] = 1e30;
console.log("u16   ", [...u16].join(" "));

const i32 = new Int32Array(4);
i32[0] = 2147483648;
i32[1] = -1;
i32[2] = 1e30;
i32[3] = Infinity;
console.log("i32   ", [...i32].join(" "));

const u32 = new Uint32Array(3);
u32[0] = 4294967296;
u32[1] = -1;
u32[2] = NaN;
console.log("u32   ", [...u32].join(" "));

// Not a wrapping at all: out of range is an infinity and the precision is the
// float's, so 0.1 reads back as the double nearest the float nearest 0.1.
const f32 = new Float32Array(4);
f32[0] = 0.1;
f32[1] = 1e40;
f32[2] = -1e40;
f32[3] = NaN;
console.log("f32   ", [...f32].join(" "));

// The narrowest width, whose precision is eleven significant bits: what a
// store rounds to and a load widens back from is the double nearest the half
// nearest the value, which `Math.f16round` answers on its own.
const f16 = new Float16Array(4);
f16[0] = 0.1;
f16[1] = 1e10;
f16[2] = -1e10;
f16[3] = NaN;
console.log("f16   ", [...f16].join(" "));

const f64 = new Float64Array(3);
f64[0] = 0.1;
f64[1] = 3.7;
f64[2] = -0;
console.log("f64   ", [...f64].join(" "));

// The runtime's half of every conversion above.
console.log("fill8 ", [...new Int8Array(2).fill(255)].join(" "));
console.log("fill8c", [...new Uint8ClampedArray(2).fill(3.5)].join(" "));
console.log("fill16", [...new Int16Array(2).fill(70000)].join(" "));
console.log("fill32", [...new Uint32Array(2).fill(-1)].join(" "));
console.log("fillf1", [...new Float16Array(2).fill(0.1)].join(" "));
console.log("fillf3", [...new Float32Array(2).fill(0.1)].join(" "));
console.log("fillf6", [...new Float64Array(2).fill(3.7)].join(" "));

// A range, and the clamping both ends of it get: negative counts back from the
// end and anything past an edge is that edge.
const ranged = new Int16Array(6);
ranged.fill(1, 2, 4);
ranged.fill(9, -1);
console.log("range ", [...ranged].join(" "));

// The element size reaching the methods that move bytes. Both of these were a
// byte's arithmetic and answered the wrong elements at every other width.
const src = new Int32Array(4);
src[0] = 1;
src[1] = 2;
src[2] = 3;
src[3] = 4;
console.log("slice ", [...src.slice(1, 3)].join(" "), src.slice(1, 3).length);

const dst = new Int16Array(4);
dst.set(new Int16Array(2).fill(7), 1);
console.log("set   ", [...dst].join(" "));

// `indexOf` is strict equality and `includes` is SameValueZero, and a `NaN` in
// a float array is the one value that tells them apart.
const nan = new Float64Array(3);
nan[0] = NaN;
nan[1] = 1.5;
nan[2] = -0;
console.log("find  ", nan.indexOf(NaN), nan.includes(NaN), nan.indexOf(0), nan.indexOf(1.5));

// The same signedness question the load answers, asked of the search: -1 is in
// an `Int8Array` of 255 and is in no `Uint8Array` at all.
const signed = new Int8Array(2);
signed[0] = 255;
signed[1] = 1;
const unsigned = new Uint8Array(2);
unsigned[0] = 255;
unsigned[1] = 1;
console.log("signed", signed.indexOf(-1), signed.indexOf(255), unsigned.indexOf(255));

// `at` folds a negative index back before the range test, which is the whole
// difference between it and a subscript.
const ends = new Float32Array(3);
ends[0] = 1.5;
ends[1] = 2.5;
ends[2] = 3.5;
console.log("at    ", ends.at(-1), ends.at(0), ends.at(9));

// Walking a float width has to bind a double. Both of these truncated every
// element while the loop variable was an integer.
let total = 0;
for (const v of ends) {
  total += v;
}
console.log("iter  ", total, [...ends].join(" "));

// Reading one element, compounding into another, and the pair of answers a
// compound assignment gives: the value stored is narrowed and the value the
// expression has is not.
const compound = new Int16Array(2);
compound[0] = 32767;
compound[0] += 1;
const answered = (compound[1] = 3.7);
console.log("compnd", compound[0], compound[1], answered);

// What `console.log` writes for one, which is the name and the length in front
// of the brackets and is not what it writes for an ordinary array. Every width
// spells its own name, so this is also where a `Prim` added to the table and
// left out of `name` would show.
//
// Only the short forms are here. Node and bun disagree on the rest of the
// layout: node aligns a `Uint8ClampedArray` into columns and bun does not,
// node writes `-0` where bun writes `0`, and the two break lines differently
// past a hundred elements. What this compiler answers is node's, which is what
// the contract says, and this gate can only hold the part they agree on.
console.log(new Uint8Array(3));
console.log(i16);
console.log(new Float32Array(2));
console.log(new Uint8Array(0), new Int8Array(1));
