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
// `new Array(n)` is the same divergence written the other way round, and it is
// here rather than in its own file because it is the same missing bit pattern:
// the slots are the element type's zero where JavaScript leaves holes. What
// makes it worth having anyway is that the two ways a program actually uses it
// both agree: `new Array(n).fill(v)` fills every slot, and a loop that writes
// each index before reading it never sees one.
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

// The same, from a length rather than from a store past the end.
const sized = new Array<number>(3);
console.log("sized  :", sized.length, sized[0], sized.join(","));

// And the two spellings that agree with JavaScript exactly, which are the ones
// a program should be written with.
console.log("filled :", new Array<number>(3).fill(7).join(","));
const built = new Array<number>(3);
for (let i = 0; i < built.length; i++) built[i] = i * i;
console.log("written:", built.join(","));
const strs = new Array<string>(2);
console.log("strings:", strs.length, strs[0]);
