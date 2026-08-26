// irreconcilable: no flag reproduces the JavaScript answer here.
//
// Documents the one place the array representation diverges from JavaScript.
// A JavaScript array is sparse: storing past the end leaves holes, and reading
// one gives `undefined` rather than a value. The payload here is dense, so a
// hole is whatever `ts_array_ensure` zero-filled it with.
//
// That only shows for `number` and `boolean`. Every other element type is a
// pointer, and `undefined` is the null pointer, so a zeroed hole reads back as
// `undefined` and agrees with JavaScript for free. A number has no spare bit
// pattern: every one of the 2^64 is a value the program could have stored, so
// there is nowhere to put "no value". A boolean has the same problem in one
// byte.
//
// Filling an array front to back leaves no holes and is exact, which is what
// the loops everywhere else in this repository do.

const n: number[] = [];
n[2] = 9;
console.log("number :", n.length, n[0], n[2]);

const b: boolean[] = [];
b[2] = true;
console.log("boolean:", b.length, b[0], b[2]);

// The two that agree, and the reason they do.
const s: string[] = [];
s[2] = "x";
console.log("string :", s.length, s[0], s[2]);

class P { v: number = 1; }
const o: P[] = [];
o[2] = new P();
console.log("object :", o.length, o[0] === undefined, o[2] !== undefined);
